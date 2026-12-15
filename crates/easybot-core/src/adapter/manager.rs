//! 适配器管理器实现
#![allow(missing_docs)]
//!
//! 管理所有平台适配器的生命周期、健康轮询和状态查询。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::Weak;
use std::time::Instant;
use tokio::sync::RwLock;
use tokio::sync::broadcast;
use tokio::time::Duration;
use tracing::{debug, error, info, warn};

use crate::adapter::registry::AdapterRegistry;
use crate::bus::EventBus;
use crate::types::adapter::*;
use crate::types::error::GatewayError;
use crate::types::event::GatewayEvent;
use crate::types::event::event_types;

/// 实例统计快照（`bots.yaml` 为唯一真值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct InstanceSummary {
    /// 配置里存在的实例数（已删除的不计入）。
    pub configured: usize,
    /// 其中 `enabled: true` 的实例数。
    pub enabled: usize,
    /// 其中当前已连接的数量。
    pub connected: usize,
}

/// 适配器管理器
///
/// 负责适配器的创建、启动、停止、健康检查等生命周期管理。
///
/// **键的语义（RFC-0002）**：本结构体内所有以 `HashMap<String, _>` 表达的表
/// 都以 **`bot_id`**（路由身份）为键，历史命名中的 `platform` 参数指的是它，
/// 而不是 transport 类型。transport 类型（`telegram`/`discord`/…）只用于
/// 选择工厂，由 `resolve_transport()` 从 `bots` 模型解析。
pub struct AdapterManager {
    /// 适配器注册表
    registry: AdapterRegistry,
    /// 运行中的适配器实例（已连接）
    adapters: RwLock<HashMap<String, Box<dyn PlatformAdapter>>>,
    /// 每实例的「登录进度」单元格（在 `connect()` 之前创建，
    /// 因此扫码登录这种「连接过程中等待用户」的状态也能被查询）
    login_cells: RwLock<HashMap<String, Arc<std::sync::RwLock<Option<LoginChallenge>>>>>,
    /// 正在后台连接的适配器
    pending_connections: RwLock<HashSet<String>>,
    /// 适配器状态缓存
    statuses: RwLock<HashMap<String, AdapterStatusSummary>>,
    /// 事件总线（用于发布适配器生命周期事件）
    event_bus: Option<Arc<EventBus>>,
    /// Saved adapter configs, keyed by platform name.  Populated on every
    /// successful `start()` call so the health monitor can reconnect without
    /// external input.  Configs contain tokens — kept in memory only.
    ///
    /// **Semantics**: only platforms that were actually started (or attempted)
    /// live here — this map is the health monitor's "known platforms" list.
    /// A platform that was skipped at startup (explicit `enabled: false`, or
    /// credentials missing) MUST NOT appear here, otherwise the health monitor
    /// would treat it as "config exists but no instance" and resurrect it
    /// (see issue #226).
    configs: RwLock<HashMap<String, AdapterConfig>>,
    /// 当前 bot 模型（`bots.yaml` 的内存副本，唯一真值加载后的结果）。
    ///
    /// 供 `resolve_transport()` / `saved_config()` / Admin UI 读取；
    /// `enabled: false` 的条目也在这里，但不进入 [`Self::configs`]
    /// （后者是健康监控的"已知运行集合"，见 issue #226）。
    bots: RwLock<crate::config::BotsFile>,
    /// 配置根目录：用于解析 `bots.yaml` 的 `dataDir`（缺省 `{root}/bots/{id}`）。
    data_root: RwLock<Option<std::path::PathBuf>>,
    /// Last connect-failure classification per platform, written by the
    /// background connect task before the status cache is updated.  Read by
    /// `reconnect_adapter` so a transient connect failure is not misclassified
    /// as permanent from the flattened status string.  Cleared on success/stop.
    last_connect_error_kind: RwLock<HashMap<String, ConnectErrorKind>>,
    /// Reconnect/retry state per platform, synced by the health monitor for
    /// API/frontend display (transient vs permanent, retry count, next retry).
    /// Cleared on successful connect and on stop().
    reconnect_info: RwLock<HashMap<String, ReconnectInfo>>,
    /// Persisted cursor state per platform (e.g. Telegram getUpdates offset),
    /// captured when an adapter is stopped/replaced and restored before the
    /// next connect — avoids duplicate-message storms after adapter recreation.
    cursor_states: RwLock<HashMap<String, serde_json::Value>>,
    /// 当前正在进行的**完整重连**数量（健康监控有界并发；供 `/metrics` 暴露）。
    reconnect_inflight: std::sync::atomic::AtomicU32,
    /// Cancel sender for the health monitor background task.
    monitor_cancel_tx: RwLock<Option<broadcast::Sender<()>>>,
    /// Weak self-reference for background tasks.  Initialised by calling
    /// `init_self_ref()` after wrapping in `Arc`.
    self_weak: RwLock<Option<Weak<AdapterManager>>>,
}

mod reconnect;
use reconnect::*;

impl AdapterManager {
    /// 创建适配器管理器
    pub fn new() -> Self {
        Self {
            registry: AdapterRegistry::new(),
            adapters: RwLock::new(HashMap::new()),
            login_cells: RwLock::new(HashMap::new()),
            pending_connections: RwLock::new(HashSet::new()),
            statuses: RwLock::new(HashMap::new()),
            event_bus: None,
            configs: RwLock::new(HashMap::new()),
            bots: RwLock::new(crate::config::BotsFile::default()),
            data_root: RwLock::new(None),
            last_connect_error_kind: RwLock::new(HashMap::new()),
            reconnect_info: RwLock::new(HashMap::new()),
            cursor_states: RwLock::new(HashMap::new()),
            reconnect_inflight: std::sync::atomic::AtomicU32::new(0),
            monitor_cancel_tx: RwLock::new(None),
            self_weak: RwLock::new(None),
        }
    }

    /// 设置事件总线（用于发布生命周期事件）
    pub fn with_event_bus(mut self, event_bus: Arc<EventBus>) -> Self {
        self.event_bus = Some(event_bus);
        self
    }

    /// 设置配置根目录（用于解析 bot 的 `dataDir`；main 启动时注入）。
    pub fn with_data_root(mut self, root: std::path::PathBuf) -> Self {
        *self.data_root.get_mut() = Some(root);
        self
    }

    /// 用最新 bot 模型替换内存副本（启动加载 / Admin UI CRUD / 热启停后调用）。
    pub async fn set_bots(&self, bots: crate::config::BotsFile) {
        *self.bots.write().await = bots;
    }

    /// 当前正在进行的完整重连数量（0 = 空闲；持续 > 0 说明有 bot 在恢复中）。
    pub fn reconnect_inflight(&self) -> u32 {
        self.reconnect_inflight
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 该 bot 是否正在运行或正在连接（热更新的「先停后起」判断）。
    pub async fn is_active(&self, bot_id: &str) -> bool {
        self.adapters.read().await.contains_key(bot_id)
            || self.pending_connections.read().await.contains(bot_id)
    }

    /// 当前 bot 模型的只读快照。
    pub async fn bots(&self) -> crate::config::BotsFile {
        self.bots.read().await.clone()
    }

    /// 解析某个 `bot_id` 对应的 transport 类型。
    ///
    /// 顺序：`bots.yaml` 模型 → 注册表里存在同名平台（单 bot 兼容：`id == platform`）。
    pub async fn resolve_transport(&self, bot_id: &str) -> Option<String> {
        if let Some(bot) = self.bots.read().await.get(bot_id) {
            return Some(bot.platform.clone());
        }
        if self.registry.has_platform(bot_id).await {
            return Some(bot_id.to_string());
        }
        None
    }

    /// 把「target 首段」解析成 bot 实例 id（路由身份）。
    ///
    /// 首段的语义是 **bot id**，但历史上（RFC-0002 之前）它就是平台名，单 bot 部署
    /// 下两者相同。因此这里做**兼容解析**：
    ///
    /// | 首段 | 结果 |
    /// |---|---|
    /// | 已有实例（运行中或已配置） | 原样返回 |
    /// | 平台名 + 该平台**恰好 1 个**实例 | 解析为该实例 id（老脚本/老配置继续可用） |
    /// | 平台名 + 多个实例 | `Err`（有歧义，列出全部实例 id） |
    /// | 已注册平台但 0 个实例 | `Err`（提示先创建实例） |
    /// | 其它 | 返回 `None`，由调用方按「未知目标」处理 |
    ///
    /// 多实例时**不做猜测**：把同平台两个 bot 的消息投错地方比报错危险得多。
    pub async fn resolve_target_bot_id(&self, segment: &str) -> Result<Option<String>, String> {
        if self.adapters.read().await.contains_key(segment) {
            return Ok(Some(segment.to_string()));
        }
        let bots = self.bots.read().await;
        if bots.get(segment).is_some() {
            // 已配置但未运行 → 交给下游报「未连接」，这里不改写身份
            return Ok(Some(segment.to_string()));
        }
        let mut siblings: Vec<String> = bots
            .bots
            .iter()
            .filter(|bot| bot.platform == segment)
            .map(|bot| bot.id.clone())
            .collect();
        siblings.sort();
        match siblings.len() {
            0 => {
                drop(bots);
                if self.registry.has_platform(segment).await {
                    return Err(format!(
                        "平台 '{segment}' 还没有 bot 实例。请先在 Bots 页创建（POST /api/v1/bots），\
                         或把 target 首段改成已有实例的 bot id"
                    ));
                }
                Ok(None)
            }
            1 => {
                debug!(
                    "target segment '{}' resolved to the only instance '{}'",
                    segment, siblings[0]
                );
                Ok(Some(siblings[0].clone()))
            }
            _ => Err(format!(
                "'{segment}' 是平台名，该平台下有 {} 个实例：{}。\
                 target 首段必须写 bot id（例如 target=\"{}:<chatId>\"）—— 多实例时不做猜测",
                siblings.len(),
                siblings.join(", "),
                siblings[0]
            )),
        }
    }

    /// 解析某个 bot 的实例级数据目录（绝对路径）。
    ///
    /// `dataDir` 相对配置根目录；缺省 `{root}/bots/{bot_id}`。未注入根目录时
    /// 回退为相对路径 `bots/{bot_id}`（仅测试/嵌入式场景）。
    pub async fn instance_data_dir(&self, bot_id: &str) -> std::path::PathBuf {
        let configured = self
            .bots
            .read()
            .await
            .get(bot_id)
            .and_then(|bot| bot.data_dir.clone())
            .unwrap_or_else(|| format!("bots/{bot_id}"));
        let candidate = std::path::PathBuf::from(configured);
        if candidate.is_absolute() {
            return candidate;
        }
        match self.data_root.read().await.as_ref() {
            Some(root) => root.join(candidate),
            None => candidate,
        }
    }

    /// 获取适配器注册表引用
    pub fn registry(&self) -> &AdapterRegistry {
        &self.registry
    }

    /// Initialise the weak self-reference so background tasks can obtain
    /// `Arc<Self>`.  Must be called once after wrapping in `Arc`, e.g.:
    ///
    /// ```ignore
    /// let mgr = Arc::new(AdapterManager::new());
    /// AdapterManager::init_self_ref(&mgr);
    /// ```
    pub async fn init_self_ref(self: &Arc<Self>) {
        *self.self_weak.write().await = Some(Arc::downgrade(self));
    }

    /// Obtain an `Arc<Self>` from the weak self-reference set by
    /// [`init_self_ref`](Self::init_self_ref).  Returns an error if the
    /// weak ref was never set or the last strong reference has been dropped.
    async fn ensure_self_ref(&self) -> Result<Arc<Self>, GatewayError> {
        let guard = self.self_weak.read().await;
        guard.as_ref().and_then(|w| w.upgrade()).ok_or_else(|| {
            GatewayError::Internal(
                "AdapterManager self-ref not set; wrap in Arc and call init_self_ref()".into(),
            )
        })
    }

    /// 启动适配器（非阻塞）
    ///
    /// 执行 init() 后立即返回，connect() 在后台任务中执行。
    /// 调用者可通过 `get_status()` 轮询状态变化（Connecting → Connected / Failed）。
    ///
    /// 注意：必须先通过 `init_self_ref()` 初始化弱引用，否则返回错误。
    /// 启动适配器实例（非阻塞）
    ///
    /// `bot_id` 是路由身份（`bots.yaml` 的 `id`）；transport 类型由
    /// [`Self::resolve_transport`] 从 bot 模型解析（未配置时回退
    /// 「`bot_id` 即平台名」，保持单 bot 兼容）。
    pub async fn start(
        &self,
        bot_id: &str,
        mut config: AdapterConfig,
    ) -> Result<StartAdapterResult, GatewayError> {
        // 获取 Arc<Self> 用于后台任务
        let self_arc = self.ensure_self_ref().await?;

        // 解析 transport 类型（决定用哪个工厂）
        let transport = self.resolve_transport(bot_id).await.ok_or_else(|| {
            GatewayError::PlatformNotFound(format!(
                "bot '{bot_id}': no platform registered for this bot id"
            ))
        })?;

        // 通过注册表创建适配器实例
        let mut adapter = self
            .registry
            .create(&transport, config.clone())
            .await
            .map_err(|e| GatewayError::PlatformNotFound(format!("{bot_id} ({transport}): {e}")))?;

        // 每实例一个登录单元格：扫码登录发生在 connect() 内部，
        // 此时适配器还没进入 adapters map，宿主只能通过这个单元格查询进度。
        let login_cell = AdapterInstance::new_login_cell();
        {
            let mut cells = self.login_cells.write().await;
            cells.insert(bot_id.to_string(), login_cell.clone());
        }

        // 在 init 前注入实例身份：路由身份 + 实例级数据目录（RFC-0002 §4.2）
        adapter.set_instance(AdapterInstance {
            id: bot_id.to_string(),
            platform: transport.clone(),
            data_dir: self.instance_data_dir(bot_id).await,
            login: login_cell,
        });

        // 在 init 前获取名称（init 失败后仍需用它们更新状态缓存）
        let platform_name = adapter.platform_name().to_string();
        let display_name = adapter.display_name().to_string();
        // 路由身份（所有 map 的键）；与 transport 类型区分
        let bot_key = bot_id.to_string();
        let _ = &mut config;

        // 初始化（同步、快速）
        let init_result = adapter.init(config.clone()).await?;
        if !init_result.ok {
            let error_msg =
                crate::util::redact_secrets(&init_result.error.clone().unwrap_or_default());
            self.publish_adapter_error(&bot_key, &error_msg).await;
            // 更新状态为 Failed，使前端 /api/v1/adapters 能第一时间看到失败
            {
                let mut statuses = self.statuses.write().await;
                statuses.insert(
                    bot_key.clone(),
                    AdapterStatusSummary {
                        platform: platform_name.clone(),
                        bot_id: Some(bot_key.clone()),
                        display_name: display_name.clone(),
                        state: AdapterState::Failed,
                        connected: false,
                        health: None,
                        last_error: Some(error_msg.clone()),
                        uptime: None,
                        messages_in: 0,
                        messages_out: 0,
                    },
                );
            }
            return Ok(StartAdapterResult {
                ok: false,
                pending: false,
                platform: platform_name.clone(),
                error: init_result.error,
                bot_info: None,
            });
        }

        // 幂等：已在运行 / 正在连接时**不算失败**。
        //
        // `POST /bots/{id}/start` 的契约是幂等（前端「启动」按钮、运维脚本、健康监测
        // 重连都会重复调用），此前返回 `Internal("already running")` → HTTP 500，
        // 看起来像服务端故障。
        if self.adapters.read().await.contains_key(&bot_key) {
            debug!("Adapter '{}' already running; start is a no-op", bot_key);
            return Ok(StartAdapterResult {
                ok: true,
                pending: false,
                platform: platform_name.clone(),
                error: None,
                bot_info: None,
            });
        }
        if self.pending_connections.read().await.contains(&bot_key) {
            debug!("Adapter '{}' already connecting; start is a no-op", bot_key);
            return Ok(StartAdapterResult {
                ok: true,
                pending: true,
                platform: platform_name.clone(),
                error: None,
                bot_info: None,
            });
        }

        // 恢复上次停止/重连前持久化的游标状态（如 Telegram offset），
        // 避免适配器重建后重复拉取历史消息。
        if let Some(saved) = self.cursor_states.read().await.get(&bot_key).cloned() {
            adapter.restore_cursor_state(saved).await;
        }

        // 设置 Connecting 状态（get_status / list_statuses 立即可见）
        {
            let mut statuses = self.statuses.write().await;
            statuses.insert(
                bot_key.clone(),
                AdapterStatusSummary {
                    platform: platform_name.clone(),
                    bot_id: Some(bot_key.clone()),
                    display_name: display_name.clone(),
                    state: AdapterState::Connecting,
                    connected: false,
                    health: None,
                    last_error: None,
                    uptime: None,
                    messages_in: 0,
                    messages_out: 0,
                },
            );
        }

        // 记录 pending connection + 保存 config（health monitor 据此跳过 / 重连）
        {
            let mut pending = self.pending_connections.write().await;
            pending.insert(bot_key.clone());
        }
        {
            let mut configs = self.configs.write().await;
            configs.insert(bot_key.clone(), config.clone());
        }

        // 后台执行 connect()
        let pname = bot_key.clone();
        let platform_for_store = platform_name.clone();
        let config_for_store = config.clone();
        tokio::spawn(async move {
            let connect_result = adapter.connect().await;

            // 原子检查：是否已被 stop() 取消
            let was_pending = self_arc.pending_connections.write().await.remove(&pname);
            if !was_pending {
                // 已被 stop() 移除 → 丢弃适配器实例
                return;
            }

            match connect_result {
                Ok(cr) if cr.ok => {
                    // 清除旧的失败分类（连接成功，重连路径不应再读到它）
                    self_arc
                        .last_connect_error_kind
                        .write()
                        .await
                        .remove(&pname);
                    // 连接成功 → 清除重连/重试状态（前端不再显示重试信息）
                    self_arc.reconnect_info.write().await.remove(&pname);

                    // 存入 adapters map
                    let health_status = adapter.health_status();
                    self_arc
                        .adapters
                        .write()
                        .await
                        .insert(pname.clone(), adapter);

                    // 更新状态
                    let mut statuses = self_arc.statuses.write().await;
                    if let Some(status) = statuses.get_mut(&pname) {
                        status.state = AdapterState::Connected;
                        status.connected = true;
                        status.last_error = None;
                        status.uptime = Some(0);
                    }

                    // 确保 config 已保存（可能被 reconnect 清除又重设）
                    self_arc
                        .configs
                        .write()
                        .await
                        .insert(pname.clone(), config_for_store);

                    self_arc.publish_event(
                        event_types::ADAPTER_CONNECTED,
                        serde_json::json!({
                            "platform": &platform_for_store,
                            "botId": &pname,
                            "connected": true,
                            "health": health_status,
                        }),
                    );
                    info!("Adapter '{}' connected", pname);
                }
                _ => {
                    let error_msg = crate::util::redact_secrets(&match &connect_result {
                        Ok(cr) => cr
                            .error
                            .clone()
                            .unwrap_or_else(|| "Unknown error".to_string()),
                        Err(e) => e.to_string(),
                    });

                    // 记录失败分类（先写 kind 再写 status，保证 reconnect_adapter 能读到）：
                    // - Ok(cr)：适配器显式标记（Transient/Permanent）或 None（回退启发式）。
                    // - Err(e)：仅当带结构化瞬态信号（Transient/RequestTimeout/RateLimited）时记为
                    //   Transient，其余不记（None → 启发式），避免把未知错误错杀为永久。
                    let kind = match &connect_result {
                        Ok(cr) => cr.error_kind,
                        Err(e) if is_transient_error(e) => Some(ConnectErrorKind::Transient),
                        Err(_) => None,
                    };
                    if let Some(kind) = kind {
                        self_arc
                            .last_connect_error_kind
                            .write()
                            .await
                            .insert(pname.clone(), kind);
                    }

                    let mut statuses = self_arc.statuses.write().await;
                    if let Some(status) = statuses.get_mut(&pname) {
                        status.state = AdapterState::Failed;
                        status.connected = false;
                        status.last_error = Some(error_msg.clone());
                    }

                    // Keep config in place so the health monitor can retry
                    // reconnection. The 20-attempt cap in run_health_check
                    // prevents infinite retries; explicit stop() still removes it.

                    self_arc.publish_adapter_error(&pname, &error_msg).await;
                    // 凭据类（永久）失败由健康监测统一给结论（含如何修复），
                    // 这里只留一条 WARN 便于对照；瞬态失败仍然算 ERROR。
                    let permanent = matches!(kind, Some(ConnectErrorKind::Permanent))
                        || matches!(
                            classify_error(&GatewayError::Internal(error_msg.clone())),
                            ReconnectFailure::Permanent(_)
                        );
                    if permanent {
                        tracing::warn!("Adapter '{}' failed to connect: {}", pname, error_msg);
                    } else {
                        error!("Adapter '{}' failed to connect: {}", pname, error_msg);
                    }
                }
            }
        });

        Ok(StartAdapterResult {
            ok: true,
            pending: true,
            platform: platform_name.clone(),
            error: None,
            bot_info: None,
        })
    }

    /// 停止适配器
    ///
    /// 同时处理已连接和正在后台连接的适配器。
    /// 对于 pending 连接：从 pending_connections 移除，后台任务检测到后自动丢弃。
    /// 对于已连接适配器：从 HashMap 移除后执行断开操作。
    pub async fn stop(&self, platform: &str) -> Result<(), GatewayError> {
        // 清除 connect 失败分类（显式停止后不应再影响重连判定）
        self.last_connect_error_kind.write().await.remove(platform);
        // 丢弃登录进度（下次启动重新开始扫码流程）
        self.login_cells.write().await.remove(platform);
        // 清除重连/重试状态（显式停止后不再显示重试信息）
        self.reconnect_info.write().await.remove(platform);

        // 先检查 pending connection
        let was_pending = {
            let mut pending = self.pending_connections.write().await;
            pending.remove(platform)
        };

        if was_pending {
            // 从 configs 中移除，阻止 health monitor 重试
            {
                let mut configs = self.configs.write().await;
                configs.remove(platform);
            }
            // 更新状态缓存
            {
                let mut statuses = self.statuses.write().await;
                if let Some(status) = statuses.get_mut(platform) {
                    status.state = AdapterState::Stopped;
                    status.connected = false;
                }
            }
            let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
            self.publish_event(
                event_types::ADAPTER_DISCONNECTED,
                serde_json::json!({
                    "platform": platform_ty,
                    "botId": bot_id_v,
                    "connected": false,
                }),
            );
            info!("Adapter '{}' stopped (was pending)", platform);
            return Ok(());
        }

        // 已连接适配器：从 map 移除后再断开
        let adapter = {
            let mut adapters = self.adapters.write().await;
            adapters.remove(platform)
        };
        // Clear saved config since adapter is intentionally stopped
        {
            let mut configs = self.configs.write().await;
            configs.remove(platform);
        }
        if let Some(mut adapter) = adapter {
            if let Err(e) = adapter.disconnect().await {
                warn!("Error disconnecting adapter '{}': {}", platform, e);
            }
            // 持久化游标状态（如 Telegram offset），下次 start 时恢复
            if let Some(state) = adapter.cursor_state().await {
                self.cursor_states
                    .write()
                    .await
                    .insert(platform.to_string(), state);
            }
            // 更新状态缓存，否则 get_status 仍返回旧状态
            {
                let mut statuses = self.statuses.write().await;
                if let Some(status) = statuses.get_mut(platform) {
                    status.state = AdapterState::Stopped;
                    status.connected = false;
                }
            }
            let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
            self.publish_event(
                event_types::ADAPTER_DISCONNECTED,
                serde_json::json!({
                    "platform": platform_ty,
                    "botId": bot_id_v,
                    "connected": false,
                }),
            );
            info!("Adapter '{}' stopped", platform);
        }
        Ok(())
    }

    /// 出站管线（E10 / #278）：Guard/Transform + 发布 `message.outbound`（供 Observe）。
    ///
    /// 文本 / 媒体 / 媒体组 / 交互式消息共用；Guard 阻断 → [`GatewayError::Blocked`]；
    /// Transform 输出反序列化失败 → 保留原参数（不丢消息）。
    async fn apply_outbound_pipeline<T>(&self, platform: &str, params: T) -> Result<T, GatewayError>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let mut payload =
            serde_json::to_value(&params).map_err(|e| GatewayError::Internal(e.to_string()))?;
        if let Some(bus) = &self.event_bus {
            if let Some(pipeline) = bus.pipeline() {
                pipeline
                    .process_outbound_value(platform, &mut payload)
                    .await?;
            }
            // 出站 Observe 数据源（B3/#278）：Transform 后的最终参数
            bus.publish(GatewayEvent::new(
                event_types::MESSAGE_OUTBOUND,
                platform,
                payload.clone(),
            ));
        }
        match serde_json::from_value::<T>(payload) {
            Ok(updated) => Ok(updated),
            Err(e) => {
                tracing::warn!(error = %e, "outbound transform produced invalid params; keeping original");
                Ok(params)
            }
        }
    }

    /// 发送消息（通过适配器读锁）
    ///
    /// **出站 Guard/Transform（E10）**：在调用适配器之前先经消息管线处理；
    /// 被 Guard 阻断 → 返回 [`GatewayError::Blocked`]，不发往平台。
    pub async fn send_message(
        &self,
        platform: &str,
        params: crate::types::message::SendTextParams,
    ) -> Result<crate::types::message::SendResult, GatewayError> {
        let params = self.apply_outbound_pipeline(platform, params).await?;
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.send(params).await
    }

    /// 发送媒体消息（#278：过出站 Guard/Transform）
    pub async fn send_media(
        &self,
        platform: &str,
        params: crate::types::message::SendMediaParams,
    ) -> Result<crate::types::message::SendResult, GatewayError> {
        let params = self.apply_outbound_pipeline(platform, params).await?;
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.send_media(params).await
    }

    /// 发送媒体组 / 相册（多图；#278：过出站 Guard/Transform）
    pub async fn send_media_group(
        &self,
        platform: &str,
        params: crate::types::message::SendMediaGroupParams,
    ) -> Result<crate::types::message::SendResult, GatewayError> {
        let params = self.apply_outbound_pipeline(platform, params).await?;
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.send_media_group(params).await
    }

    /// 发送交互式消息（含行内键盘；#278：过出站 Guard/Transform）
    pub async fn send_interactive(
        &self,
        platform: &str,
        params: crate::types::message::SendInteractiveParams,
    ) -> Result<crate::types::message::SendResult, GatewayError> {
        let params = self.apply_outbound_pipeline(platform, params).await?;
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.send_interactive(params).await
    }

    /// 应答按钮回调（关闭按钮加载态）
    pub async fn answer_callback_query(
        &self,
        platform: &str,
        params: crate::types::message::AnswerCallbackParams,
    ) -> Result<(), GatewayError> {
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.answer_callback_query(params).await
    }

    /// 编辑消息
    pub async fn edit_message(
        &self,
        platform: &str,
        params: crate::types::message::EditMessageParams,
    ) -> Result<crate::types::message::EditResult, GatewayError> {
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.edit_message(params).await
    }

    /// 删除消息
    pub async fn delete_message(
        &self,
        platform: &str,
        chat_id: &str,
        message_id: &str,
    ) -> Result<crate::types::message::DeleteResult, GatewayError> {
        let adapters = self.adapters.read().await;
        let adapter = adapters
            .get(platform)
            .ok_or_else(|| GatewayError::AdapterNotConnected(platform.to_string()))?;
        adapter.delete_message(chat_id, message_id).await
    }

    /// 获取单个适配器状态（优先实时查询，已停止适配器回退缓存）
    /// 读取某个 bot 的适配器配置（用于插件热启用 / Admin UI / 诊断）。
    ///
    /// 优先返回运行中的实际配置（已注入凭据），其次回退到 `bots.yaml` 模型
    /// （含 `enabled: false` 的条目）。
    pub async fn saved_config(&self, bot_id: &str) -> Option<AdapterConfig> {
        if let Some(config) = self.configs.read().await.get(bot_id) {
            return Some(config.clone());
        }
        self.bots
            .read()
            .await
            .get(bot_id)
            .map(|bot| bot.to_adapter_config())
    }

    pub async fn get_status(&self, platform: &str) -> Option<AdapterStatusSummary> {
        // 检查 pending connection（状态已在 start() 中写入 statuses）
        if self.pending_connections.read().await.contains(platform) {
            return self.statuses.read().await.get(platform).cloned();
        }
        // 检查已连接适配器（实时状态）
        let adapters = self.adapters.read().await;
        if let Some(adapter) = adapters.get(platform) {
            return Some(adapter.status_summary());
        }
        // 已停止/失败的适配器 — 回退到状态缓存
        self.statuses.read().await.get(platform).cloned()
    }

    /// 富化会话来源信息
    ///
    /// 通过适配器提供的 enrich_source 方法补充会话中的用户名、角色等信息。
    /// 如果适配器未连接或 enrich_source 返回 None，则返回 None。
    pub async fn enrich_session(
        &self,
        platform: &str,
        source: &crate::types::session::SessionSource,
    ) -> Option<crate::types::session::SessionSource> {
        let adapters = self.adapters.read().await;
        let adapter = adapters.get(platform)?;
        adapter.enrich_source(source).await
    }

    /// 列出所有适配器状态
    pub async fn list_statuses(&self) -> Vec<AdapterStatusSummary> {
        // 先从已连接适配器收集实时状态（读锁，不阻塞 statuses 的其他读取）
        let fresh_statuses: Vec<AdapterStatusSummary> = {
            let adapters = self.adapters.read().await;
            adapters
                .iter()
                .map(|(bot_id, adapter)| {
                    let mut summary = adapter.status_summary();
                    // 适配器可能未实现 set_instance → 用 map 键补齐路由身份
                    if summary.bot_id.is_none() {
                        summary.bot_id = Some(bot_id.clone());
                    }
                    summary
                })
                .collect()
        };

        // 合并到缓存时获取写锁。保留缓存中的终止状态（Failed/Stopped），
        // 避免健康监测器设置的永久失败状态被适配器自身报告覆盖。
        let mut statuses = self.statuses.write().await;
        for s in &fresh_statuses {
            let key = s.bot_id.clone().unwrap_or_else(|| s.platform.clone());
            let should_update = match statuses.get(&key) {
                Some(cached)
                    if cached.state == AdapterState::Failed
                        || cached.state == AdapterState::Stopped =>
                {
                    // 健康监测器已将适配器标记为终止状态，不要用 live adapter
                    // 的 self-report 覆盖（可能在 transport retry 永久失败后
                    // adapter 实例尚未从 adapters map 中移除）
                    false
                }
                _ => true,
            };
            if should_update {
                statuses.insert(key, s.clone());
            }
        }
        // 只返回**当前模型里仍然存在**的实例。
        //
        // `statuses` 是个缓存：`stop()` 会把条目改成 Stopped 而不是移除（健康监控需要
        // 「已停止但仍在配置里」的语义）。于是删除 bot 后缓存里会留下孤儿条目，
        // `/health` 的 `adapters.total`、Metrics 的「实例状态」就会一直算上已删除的实例。
        // 这里以 `bots` 模型（bots.yaml）为唯一真值过滤，孤儿条目直接丢弃。
        let configured: HashSet<String> = self
            .bots
            .read()
            .await
            .bots
            .iter()
            .map(|b| b.id.clone())
            .collect();
        let running: HashSet<String> = {
            let adapters = self.adapters.read().await;
            let pending = self.pending_connections.read().await;
            adapters
                .keys()
                .chain(pending.iter())
                .cloned()
                .collect::<HashSet<_>>()
        };
        // 模型为空（嵌入式用法 / 测试里直接 start()）时不过滤：
        // 那时没有 bots.yaml 可依据，过滤会把一切状态都吞掉。
        if configured.is_empty() {
            return statuses.values().cloned().collect();
        }
        statuses
            .iter()
            .filter(|(key, _)| configured.contains(*key) || running.contains(*key))
            .map(|(_, status)| status.clone())
            .collect()
    }

    /// 删除实例后清空它在管理器里的全部运行期痕迹。
    ///
    /// `stop()` 只断开连接并把状态改成 Stopped（健康监控要靠它判断「配了但没起」），
    /// 但 **bot 被删除**时这些条目必须彻底消失，否则：
    /// - `/health.adapters.total` 把已删除的实例算进去（用户看到 `9/20` 却只有 7 个 bot）；
    /// - Metrics 的「实例状态」一直显示已删除的实例；
    /// - 健康监控可能把已删除的实例「复活」（`configs` 里还留着一份凭据）。
    pub async fn purge_bot_state(&self, bot_id: &str) {
        self.adapters.write().await.remove(bot_id);
        self.pending_connections.write().await.remove(bot_id);
        self.statuses.write().await.remove(bot_id);
        self.configs.write().await.remove(bot_id);
        self.login_cells.write().await.remove(bot_id);
        self.reconnect_info.write().await.remove(bot_id);
        self.last_connect_error_kind.write().await.remove(bot_id);
        self.cursor_states.write().await.remove(bot_id);
    }

    /// 实例统计：**唯一真值 = `bots.yaml`**。
    ///
    /// - `configured`：配置里存在的实例数（已删除的不再计入）；
    /// - `enabled`：其中 `enabled: true` 的数量（关闭的实例不该算进「在线」分母）；
    /// - `connected`：其中当前已连接的数量。
    ///
    /// `/health`、`/ready`、`/metrics` 与管理后台的「bot 在线」都从这里取数，
    /// 避免「Overview 一个数、Metrics 另一个数」（它们此前一个数 statuses 缓存、
    /// 一个数 gauge 序列）。
    pub async fn instance_summary(&self) -> InstanceSummary {
        let statuses = self.list_statuses().await;
        let model = self.bots.read().await;
        let configured = model.bots.len();
        let enabled = model.bots.iter().filter(|bot| bot.enabled).count();
        let connected = statuses.iter().filter(|status| status.connected).count();
        InstanceSummary {
            configured,
            enabled,
            connected,
        }
    }

    /// 按 bot 模型启动所有 `enabled` 的实例（`bots.yaml` 是唯一真值）。
    ///
    /// 与旧实现的区别（RFC-0002 D2）：**不再有凭据环境变量自动检测** ——
    /// 未在 `bots.yaml` 声明的 bot 一律不启动；`enabled: false` 的条目
    /// 只保留在模型中（可由 Admin UI 一键启动），不参与健康监控。
    ///
    /// 失败原因会带上 bot id 与 transport 类型，便于多实例场景定位。
    pub async fn start_all(&self, bots: &crate::config::BotsFile) -> StartAllResult {
        // 保存模型副本：`resolve_transport` / `saved_config` / Admin UI 都读它
        self.set_bots(bots.clone()).await;

        let mut succeeded = Vec::new();
        let mut failed = Vec::new();

        for bot in &bots.bots {
            if !bot.enabled {
                info!(
                    "Skipping bot '{}' ({}) — disabled in bots.yaml",
                    bot.id, bot.platform
                );
                continue;
            }
            if !self.registry.has_platform(&bot.platform).await {
                let reason = format!(
                    "platform '{}' is not registered (adapter feature disabled or plugin not loaded)",
                    bot.platform
                );
                warn!("Cannot start bot '{}': {}", bot.id, reason);
                failed.push((bot.id.clone(), reason));
                continue;
            }
            let config = bot.to_adapter_config();
            match self.start(&bot.id, config).await {
                Ok(r) if r.ok => succeeded.push(bot.id.clone()),
                Ok(r) => failed.push((bot.id.clone(), r.error.unwrap_or_default())),
                Err(e) => failed.push((bot.id.clone(), e.to_string())),
            }
        }

        StartAllResult { succeeded, failed }
    }

    /// 停止所有适配器
    ///
    /// 取消所有 pending connection 后，一次性取出已连接适配器再逐个断开。
    /// 某个实例当前的登录挑战（目前只有微信扫码），无挑战返回 `None`。
    ///
    /// 先读共享单元格（`connect()` 期间就可用），再回退到适配器自身上报
    /// （插件等无法访问单元格的实现）。
    pub async fn login_challenge(&self, bot_id: &str) -> Option<LoginChallenge> {
        if let Some(cell) = self.login_cells.read().await.get(bot_id).cloned()
            && let Ok(guard) = cell.read()
            && let Some(challenge) = guard.clone()
        {
            return Some(challenge);
        }
        let adapters = self.adapters.read().await;
        adapters.get(bot_id).and_then(|a| a.login_challenge())
    }

    pub async fn stop_all(&self) {
        // Stop health monitor first so it doesn't try to reconnect
        // adapters while we're shutting them down.
        self.stop_health_monitor().await;

        // 取消所有 pending connection（后台任务检测到后自动丢弃）
        {
            let mut pending = self.pending_connections.write().await;
            pending.clear();
        }

        let adapters: Vec<(String, Box<dyn PlatformAdapter>)> = {
            let mut locked = self.adapters.write().await;
            locked.drain().collect()
        };
        // Clear all saved configs (running set); bot model 保留（重启轮询会重建）
        {
            let mut configs = self.configs.write().await;
            configs.clear();
        }
        for (name, mut adapter) in adapters {
            if let Err(e) = adapter.disconnect().await {
                warn!("Error disconnecting adapter '{}': {}", name, e);
            }
            if let Some(state) = adapter.cursor_state().await {
                self.cursor_states.write().await.insert(name.clone(), state);
            }
            let (platform_ty, bot_id_v) = self.identity_fields(&name).await;
            self.publish_event(
                event_types::ADAPTER_DISCONNECTED,
                serde_json::json!({
                    "platform": platform_ty,
                    "botId": bot_id_v,
                    "connected": false,
                }),
            );
            info!("Adapter '{}' disconnected", name);
        }
    }

    /// 检查是否有任何适配器已连接
    pub async fn has_connected(&self) -> bool {
        let adapters = self.adapters.read().await;
        adapters.values().any(|a| a.is_connected())
    }

    /// Start the background health monitoring loop.
    ///
    /// Spawns a tokio task that periodically checks every running adapter's
    /// health and triggers reconnect when unhealthy.  The task is cancelled
    /// when `stop_all()` or `stop_health_monitor()` is called.
    ///
    /// Must be called with an `Arc<Self>` because the spawned task holds a
    /// clone of the Arc.
    pub async fn start_health_monitor(self: &Arc<Self>, interval: Duration) {
        let (cancel_tx, mut cancel_rx) = broadcast::channel(1);
        {
            let mut tx = self.monitor_cancel_tx.write().await;
            *tx = Some(cancel_tx);
        }

        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            mgr.health_monitor_loop(interval, &mut cancel_rx).await;
        });

        info!("Health monitor started (interval: {:?})", interval);
    }

    /// Stop the health monitoring loop (no-op if not running).
    pub async fn stop_health_monitor(&self) {
        if let Some(tx) = self.monitor_cancel_tx.write().await.take() {
            let _ = tx.send(());
            info!("Health monitor stop signal sent");
        }
    }

    /// Internal: the health monitor's main loop.
    async fn health_monitor_loop(
        self: Arc<Self>,
        interval: Duration,
        cancel_rx: &mut broadcast::Receiver<()>,
    ) {
        let mut ticker = tokio::time::interval(interval);
        ticker.tick().await; // skip the immediate first tick

        // Per-platform reconnect state (exclusive to this task, no lock needed)
        let mut reconnect_state: HashMap<String, ReconnectState> = HashMap::new();

        loop {
            tokio::select! {
                _ = cancel_rx.recv() => {
                    info!("Health monitor stopped");
                    break;
                }
                _ = ticker.tick() => {
                    self.run_health_check(&mut reconnect_state).await;
                }
            }
        }
    }

    /// Internal: one iteration of the health check.
    async fn run_health_check(&self, reconnect_state: &mut HashMap<String, ReconnectState>) {
        // 先收集所有已知平台（只 clone 轻量的 String key，避免全量 config clone）。
        //
        // `configs` 只包含**实际启动过**（或尝试过启动）的平台：
        // - `start()` 成功后写入（含 connect 失败待重试的）；
        // - `stop()` 显式停止时移除，阻止健康监控再次拉起。
        // 配置文件里声明但启动时被跳过的平台（显式 `enabled: false`、凭据缺失）
        // 只在 `declared_configs` 里，不参与健康检查 —— 否则会被
        // `needs_reconnect = true`（“有配置、无实例”）重新拉起（issue #226）。
        let platforms: Vec<String> = { self.configs.read().await.keys().cloned().collect() };

        // 需要「完整重连」的实例：本轮循环只收集，循环结束后统一有界并发执行。
        // 这样单个 bot 的 2s 排空 + 最多 60s 等连接不会阻塞其余 bot 的恢复判定。
        let mut full_reconnects: Vec<(String, AdapterConfig)> = Vec::new();

        for platform in &platforms {
            let state = reconnect_state.entry(platform.clone()).or_default();

            // Sync retry state to the API-visible layer each tick (covers the
            // backoff/cooldown countdown refresh even when the loop `continue`s).
            self.sync_reconnect_info(platform, state).await;

            // Respect backoff window
            if let Some(until) = state.backoff_until
                && Instant::now() < until
            {
                continue;
            }

            // Skip pending connections — they are already being handled
            if self.pending_connections.read().await.contains(platform) {
                continue;
            }

            // Check current adapter health.
            // Only trigger reconnect on Down (task appears dead).
            // Degraded means the task is alive but the message stream is
            // idle (e.g., no events during quiet periods). The frontend
            // displays Degraded, but no recovery is needed — the state
            // resolves naturally when messages start flowing again.
            let needs_reconnect = {
                let adapters = self.adapters.read().await;
                match adapters.get(platform) {
                    Some(adapter) => {
                        let health = adapter.health().await;
                        health.status == HealthStatus::Down
                    }
                    None => {
                        // Adapter was removed but config still exists — treat as unhealthy
                        true
                    }
                }
            };

            // Permanent failure guard: if the flag is set, check whether the
            // adapter has been manually restarted and is now healthy again.
            // This handles the case where a user stops and restarts an adapter
            // after a permanent failure — the flag lives in this task-local
            // HashMap and is not reset by stop()/start().
            if state.permanent_failure {
                let is_healthy_now = {
                    let adapters = self.adapters.read().await;
                    match adapters.get(platform) {
                        Some(a) => {
                            let h = a.health().await;
                            h.status == HealthStatus::Healthy
                        }
                        None => false,
                    }
                };
                if is_healthy_now {
                    state.permanent_failure = false;
                    // Fall through to run the normal health check.
                } else {
                    continue;
                }
            }

            // Slow retry guard for transient failures that exhausted the normal budget.
            if state.total_failures >= MAX_TOTAL_RECONNECT_ATTEMPTS
                && let Some(until) = state.backoff_until
                && Instant::now() < until
            {
                continue; // still cooling down
            }

            if needs_reconnect {
                // Check if the adapter instance still exists in the running map.
                let adapter_exists = self.adapters.read().await.contains_key(platform);

                // ── Tier 1: Transport-only retry (adapter exists, no re-auth) ──
                //
                // Adapters that need network-auth in connect() (Telegram, Discord,
                // Feishu) override retry_transport() to return Ok(true) and restart
                // just the background task without re-authentication.
                //
                // Adapters with built-in retry loops (QQ, WeChat) use the default
                // Ok(false) and fall through to Tier 2. During transient failures
                // their heartbeat stays fresh (beat on retry), so the health monitor
                // won't reach this code path. When heartbeat goes stale the internal
                // loop has exited — full reconnect is the correct recovery.
                if adapter_exists && state.transport_retries < MAX_TRANSPORT_RETRIES {
                    // Update status to Reconnecting so the admin panel reflects recovery in progress
                    {
                        let mut statuses = self.statuses.write().await;
                        if let Some(status) = statuses.get_mut(platform) {
                            status.state = AdapterState::Reconnecting;
                            status.connected = false;
                        }
                    }

                    // Publish reconnecting event so frontend can update in real-time
                    {
                        let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                        self.publish_event(
                            event_types::ADAPTER_RECONNECTING,
                            serde_json::json!({"platform": platform_ty, "botId": bot_id_v}),
                        );
                    }

                    match self.retry_transport(platform).await {
                        Ok(true) => {
                            // Transport restart succeeded — adapter is healthy again.
                            state.transport_retries += 1;
                            state.backoff_until = Some(Instant::now() + TRANSPORT_RETRY_BACKOFF);
                            // NOTE: do NOT reset total_failures — transport retries
                            // are cheap; we still want to track overall instability.
                            // Restore Connected status and publish event so the frontend
                            // reflects the recovery in real-time.
                            let health_status = {
                                let adapters = self.adapters.read().await;
                                adapters.get(platform.as_str()).map(|a| a.health_status())
                            };
                            {
                                let mut statuses = self.statuses.write().await;
                                if let Some(status) = statuses.get_mut(platform) {
                                    status.state = AdapterState::Connected;
                                    status.connected = true;
                                }
                            }
                            {
                                let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                                self.publish_event(
                                    event_types::ADAPTER_RECONNECTED,
                                    serde_json::json!({
                                        "platform": platform_ty,
                                        "botId": bot_id_v,
                                        "connected": true,
                                        "health": health_status,
                                    }),
                                );
                            }
                            info!(
                                "Transport retry succeeded for '{}' (attempt {}/{})",
                                platform, state.transport_retries, MAX_TRANSPORT_RETRIES
                            );
                            self.sync_reconnect_info(platform, state).await;
                            continue;
                        }
                        Ok(false) => {
                            // Adapter doesn't support transport-only restart —
                            // fall through to full reconnect below.
                            info!(
                                "Adapter '{}' does not support transport retry, \
                                 falling back to full reconnect",
                                platform
                            );
                        }
                        Err(e) => {
                            // Transport retry failed — classify the error.
                            let failure = classify_error(&e);
                            match failure {
                                ReconnectFailure::Permanent(msg) => {
                                    error!(
                                        "Permanent failure during transport retry for '{}': {}",
                                        platform, msg
                                    );
                                    state.permanent_failure = true;
                                    // Remove the adapter from the running map and
                                    // disconnect it — preventing background tasks
                                    // from continuing to run after a permanent failure
                                    // (unlike Tier 2 full reconnect which calls stop()
                                    // → disconnect() through reconnect_adapter).
                                    if let Some(mut adapter) =
                                        self.adapters.write().await.remove(platform.as_str())
                                    {
                                        let _ = adapter.disconnect().await;
                                        if let Some(state) = adapter.cursor_state().await {
                                            self.cursor_states
                                                .write()
                                                .await
                                                .insert(platform.clone(), state);
                                        }
                                    }
                                    self.set_status_failed(platform, &msg).await;
                                    {
                                        let (platform_ty, bot_id_v) =
                                            self.identity_fields(platform).await;
                                        self.publish_event(
                                            event_types::ADAPTER_RECONNECT_FAILED,
                                            serde_json::json!({
                                                "platform": platform_ty,
                                                "botId": bot_id_v,
                                                "error": &msg,
                                            }),
                                        );
                                    }
                                    self.sync_reconnect_info(platform, state).await;
                                    continue;
                                }
                                ReconnectFailure::Transient(msg) => {
                                    state.transport_retries += 1;
                                    state.backoff_until =
                                        Some(Instant::now() + TRANSPORT_RETRY_BACKOFF);
                                    warn!(
                                        "Transport retry failed for '{}' ({}/{}): {} — \
                                         next transport retry in {:?}",
                                        platform,
                                        state.transport_retries,
                                        MAX_TRANSPORT_RETRIES,
                                        msg,
                                        TRANSPORT_RETRY_BACKOFF,
                                    );
                                    self.sync_reconnect_info(platform, state).await;
                                    continue;
                                }
                            }
                        }
                    }
                }

                // ── Tier 2: Full reconnect (stop + start with re-auth) ──
                // Update status to Reconnecting
                {
                    let mut statuses = self.statuses.write().await;
                    if let Some(status) = statuses.get_mut(platform) {
                        status.state = AdapterState::Reconnecting;
                        status.connected = false;
                    }
                }

                // 收集配置，稍后并发重连（见本函数末尾的批次执行）
                if let Some(config) = self.configs.read().await.get(platform).cloned() {
                    full_reconnects.push((platform.clone(), config));
                }
            } else {
                // All healthy — reset transient counters with hysteresis
                if state.was_healthy {
                    // Two consecutive healthy checks → fully reset
                    state.consecutive_failures = 0;
                    state.transport_retries = 0;
                    state.backoff_until = None;
                }
                state.was_healthy = true;
            }

            // Sync retry state after any mutation this tick (Tier 2 permanent /
            // transient / success, or healthy-reset) so the API reflects it
            // immediately rather than waiting for the next tick.
            self.sync_reconnect_info(platform, state).await;
        }

        self.run_full_reconnects_batch(full_reconnects, reconnect_state)
            .await;
    }

    /// 有界并发执行一批「完整重连」，并把结果写回各平台的 [`ReconnectState`]。
    ///
    /// 并发上限见 [`MAX_CONCURRENT_RECONNECTS`]：故障恢复时间从 O(N)×单次重连
    /// 降为 ceil(N / 8)×单次重连；状态迁移仍在单任务内串行应用，避免
    /// `reconnect_state` 的并发写。
    async fn run_full_reconnects_batch(
        &self,
        batch: Vec<(String, AdapterConfig)>,
        reconnect_state: &mut HashMap<String, ReconnectState>,
    ) {
        if batch.is_empty() {
            return;
        }

        use futures::StreamExt as _;

        let total = batch.len();
        if total > MAX_CONCURRENT_RECONNECTS {
            warn!(
                "{} adapters need a full reconnect; running at most {} concurrently",
                total, MAX_CONCURRENT_RECONNECTS
            );
        }
        self.reconnect_inflight
            .store(total as u32, std::sync::atomic::Ordering::Relaxed);
        info!(
            "Running {} full reconnect(s) with concurrency {}",
            total, MAX_CONCURRENT_RECONNECTS
        );

        let results: Vec<(String, Result<(), GatewayError>)> =
            futures::stream::iter(batch.into_iter().map(|(platform, config)| async move {
                let result = self.do_full_reconnect(&platform, config).await;
                (platform, result)
            }))
            .buffer_unordered(MAX_CONCURRENT_RECONNECTS)
            .collect()
            .await;

        self.reconnect_inflight
            .store(0, std::sync::atomic::Ordering::Relaxed);

        for (platform, result) in results {
            let state = reconnect_state.entry(platform.clone()).or_default();
            match result {
                Ok(()) => {
                    state.consecutive_failures = 0;
                    state.total_failures = 0;
                    state.transport_retries = 0;
                    state.backoff_until = None;
                    state.permanent_failure = false;
                    info!("Full reconnect succeeded for '{}'", platform);
                }
                Err(e) => match classify_error(&e) {
                    ReconnectFailure::Permanent(msg) => {
                        // Auth failure — stop retrying immediately.
                        // 这是「凭据类永久失败」唯一的一条 ERROR：给出结论 + 修复方法，
                        // 不要只报错不指路（用户看日志时最需要知道下一步做什么）。
                        error!(
                            "Permanent failure for '{}': {} — adapter disabled. 更新凭据后从「Bots」页点「重新初始化」，或执行 `easybot bots set {} --token ...`（离线）+ `--hot` 热生效。",
                            platform, msg, platform
                        );
                        state.permanent_failure = true;
                        self.set_status_failed(&platform, &msg).await;
                    }
                    ReconnectFailure::Transient(_msg) => {
                        state.consecutive_failures += 1;
                        state.total_failures += 1;

                        let delay = if state.total_failures > MAX_TOTAL_RECONNECT_ATTEMPTS {
                            Duration::from_secs(1800) // 30-min slow retry
                        } else {
                            compute_backoff(state.consecutive_failures)
                        };
                        state.backoff_until = Some(Instant::now() + delay);

                        let attempt_label = if state.total_failures > MAX_TOTAL_RECONNECT_ATTEMPTS {
                            format!(
                                "slow retry #{} (every 30min)",
                                state.total_failures - MAX_TOTAL_RECONNECT_ATTEMPTS
                            )
                        } else {
                            format!(
                                "attempt {}/{}",
                                state.total_failures, MAX_TOTAL_RECONNECT_ATTEMPTS
                            )
                        };
                        warn!(
                            "Reconnect failed for '{}' ({}): {} — next retry in {:?}",
                            platform, attempt_label, e, delay,
                        );
                    }
                },
            }
            self.sync_reconnect_info(&platform, state).await;
        }
    }

    /// Stop + start an adapter with the given config.  Publishes lifecycle events.
    ///
    /// `start()` 现在是非阻塞的（connect 在后台执行），此方法通过轮询状态
    /// 最多等待 60 秒等待连接完成，以保持 reconnection 的语义不变。
    async fn reconnect_adapter(
        &self,
        platform: &str,
        config: AdapterConfig,
    ) -> Result<(), GatewayError> {
        // Publish reconnecting event
        {
            let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
            self.publish_event(
                event_types::ADAPTER_RECONNECTING,
                serde_json::json!({"platform": platform_ty, "botId": bot_id_v}),
            );
        }
        info!("Reconnecting adapter '{}'...", platform);

        // Step 1: stop (this removes from pending or adapters + disconnects)
        let _ = self.stop(platform).await;

        // Brief pause to let OS-level resources (sockets, TLS sessions) drain
        tokio::time::sleep(Duration::from_secs(2)).await;

        // Step 2: start (non-blocking — connect runs in background)
        match self.start(platform, config).await {
            Ok(result) if result.ok => {
                // Step 3: wait for connection to complete (max 60s, with exponential backoff)
                info!("Waiting for adapter '{}' to connect...", platform);
                let deadline = Instant::now() + Duration::from_secs(60);
                let mut poll_delay = Duration::from_millis(100);
                while Instant::now() < deadline {
                    // Check if no longer pending (completed or failed)
                    if !self.pending_connections.read().await.contains(platform)
                        && let Some(status) = self.get_status(platform).await
                    {
                        if status.state == AdapterState::Connected {
                            {
                                let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                                self.publish_event(
                                    event_types::ADAPTER_RECONNECTED,
                                    serde_json::json!({
                                        "platform": platform_ty,
                                        "botId": bot_id_v,
                                        "connected": true,
                                        "health": status.health,
                                    }),
                                );
                            }
                            info!("Reconnect succeeded for '{}'", platform);
                            return Ok(());
                        }
                        if status.state == AdapterState::Failed {
                            let err = status.last_error.unwrap_or_default();
                            {
                                let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                                self.publish_event(
                                    event_types::ADAPTER_RECONNECT_FAILED,
                                    serde_json::json!({"platform": platform_ty, "botId": bot_id_v, "error": &err}),
                                );
                            }
                            // 透传结构化分类：瞬态失败返回 Transient 变体，
                            // 使 classify_error 结构化命中 → 退避重试（而非永久停用）。
                            return Err(
                                match self
                                    .last_connect_error_kind
                                    .read()
                                    .await
                                    .get(platform)
                                    .copied()
                                {
                                    Some(ConnectErrorKind::Transient) => {
                                        GatewayError::Transient(err)
                                    }
                                    Some(ConnectErrorKind::Permanent) => {
                                        GatewayError::AuthFailed(err)
                                    }
                                    None => GatewayError::Internal(err),
                                },
                            );
                        }
                    }
                    tokio::time::sleep(poll_delay).await;
                    poll_delay = (poll_delay * 2).min(Duration::from_secs(5));
                }
                // Timeout
                let err = format!("Reconnect timeout for '{}'", platform);
                {
                    let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                    self.publish_event(
                        event_types::ADAPTER_RECONNECT_FAILED,
                        serde_json::json!({"platform": platform_ty, "botId": bot_id_v, "error": &err}),
                    );
                }
                Err(GatewayError::Internal(err))
            }
            Ok(result) => {
                // start() returned ok:false — init failed
                let err = result.error.unwrap_or_else(|| "unknown error".to_string());
                {
                    let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                    self.publish_event(
                        event_types::ADAPTER_RECONNECT_FAILED,
                        serde_json::json!({"platform": platform_ty, "botId": bot_id_v, "error": &err}),
                    );
                }
                Err(GatewayError::Internal(err))
            }
            Err(e) => {
                {
                    let (platform_ty, bot_id_v) = self.identity_fields(platform).await;
                    self.publish_event(
                        event_types::ADAPTER_RECONNECT_FAILED,
                        serde_json::json!({"platform": platform_ty, "botId": bot_id_v, "error": e.to_string()}),
                    );
                }
                Err(e)
            }
        }
    }

    /// Transport-only restart: delegates to the adapter's `retry_transport()`.
    ///
    /// This is a lightweight operation that cancels and restarts the background
    /// transport task without re-authentication. It is intended for transient
    /// network disruptions (WiFi drop, etc.).
    async fn retry_transport(&self, platform: &str) -> Result<bool, GatewayError> {
        let mut adapters = self.adapters.write().await;
        if let Some(adapter) = adapters.get_mut(platform) {
            adapter.retry_transport().await
        } else {
            Err(GatewayError::AdapterNotConnected(platform.to_string()))
        }
    }

    /// Full reconnect (stop + start with re-auth).
    ///
    /// Delegates to the existing [`reconnect_adapter`] which handles the full
    /// lifecycle, including publishing events.
    async fn do_full_reconnect(
        &self,
        platform: &str,
        config: AdapterConfig,
    ) -> Result<(), GatewayError> {
        self.reconnect_adapter(platform, config).await
    }

    /// Mark an adapter as permanently failed in the status cache.
    ///
    /// Uses in-place mutation to preserve accumulated message counters
    /// and uptime from the existing cache entry.  If no entry exists, a
    /// new one is created with default (zero) counters.
    async fn set_status_failed(&self, platform: &str, error_msg: &str) {
        let error_msg = crate::util::redact_secrets(error_msg);
        let error_msg = error_msg.as_str();
        let mut statuses = self.statuses.write().await;
        if let Some(status) = statuses.get_mut(platform) {
            // In-place mutation preserves messages_in, messages_out,
            // uptime, and display_name from the existing cache entry.
            status.state = AdapterState::Failed;
            status.connected = false;
            status.health = Some(HealthStatus::Down);
            status.last_error = Some(error_msg.to_string());
        } else {
            // No existing entry — create one with defaults.
            statuses.insert(
                platform.to_string(),
                AdapterStatusSummary {
                    platform: platform.to_string(),
                    bot_id: Some(platform.to_string()),
                    display_name: platform.to_string(),
                    state: AdapterState::Failed,
                    connected: false,
                    health: Some(HealthStatus::Down),
                    last_error: Some(error_msg.to_string()),
                    uptime: None,
                    messages_in: 0,
                    messages_out: 0,
                },
            );
        }
        self.publish_adapter_error(platform, error_msg).await;
    }

    /// Snapshot the reconnect/retry state for a platform (defaults when unknown).
    pub async fn get_reconnect_info(&self, platform: &str) -> ReconnectInfo {
        self.reconnect_info
            .read()
            .await
            .get(platform)
            .cloned()
            .unwrap_or_default()
    }

    /// Sync the health monitor's per-platform reconnect state into the API-visible
    /// layer so the frontend can distinguish auto-recovering from permanent
    /// failures and show retry progress.
    async fn sync_reconnect_info(&self, platform: &str, state: &ReconnectState) {
        self.reconnect_info.write().await.insert(
            platform.to_string(),
            ReconnectInfo {
                permanent_failure: state.permanent_failure,
                retry_attempt: state.consecutive_failures,
                next_retry_in_ms: state.backoff_until.map(|until| {
                    until
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(u64::MAX as u128) as u64
                }),
            },
        );
    }

    /// 发布事件到 EventBus
    fn publish_event(&self, event_type: &str, data: serde_json::Value) {
        if let Some(ref bus) = self.event_bus {
            bus.publish(GatewayEvent::new(event_type, "adapter_manager", data));
        }
    }

    /// 发布适配器错误事件
    /// 发布适配器错误事件。
    ///
    /// `bot_id` 是路由身份；`platform` 字段同时给出 transport 类型，
    /// 供指标/前端按类型聚合（RFC-0002 §4.9）。
    /// 事件载荷的身份字段：`platform` = transport 类型，`botId` = 路由身份。
    async fn identity_fields(&self, bot_id: &str) -> (String, String) {
        let platform = self
            .resolve_transport(bot_id)
            .await
            .unwrap_or_else(|| bot_id.to_string());
        (platform, bot_id.to_string())
    }

    async fn publish_adapter_error(&self, bot_id: &str, error: &str) {
        // SECURITY: 适配器错误里可能带完整 URL（Telegram 的 bot token 在路径里），
        // 统一脱敏后再进日志 / 事件 / 状态缓存。
        let error = crate::util::redact_secrets(error);
        let error = error.as_str();
        // 这是一条**事件通知**（同时进 `/api/v1/logs` 与 WS），不是处置点：
        // 永久失败时健康监测会再给出唯一一条可执行的 ERROR，这里用 WARN 避免
        // 同一次故障刷出三条 ERROR 让人分不清该看哪条。
        tracing::warn!("Adapter '{}' error: {}", bot_id, error);
        let (platform_ty, bot_id_v) = self.identity_fields(bot_id).await;
        self.publish_event(
            event_types::ADAPTER_ERROR,
            serde_json::json!({
                "platform": platform_ty,
                "botId": bot_id_v,
                "error": error,
            }),
        );
    }
}

impl Default for AdapterManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;

/// 启动适配器结果
///
/// `ok: true` 表示 init 成功、连接已发起（后台进行中）。
/// `pending: true` 表示连接尚未完成（正在后台执行）。
/// 调用者可通过轮询 `get_status()` 等待状态变为 Connected 或 Failed。
#[derive(Debug)]
pub struct StartAdapterResult {
    pub ok: bool,
    pub pending: bool,
    pub platform: String,
    pub error: Option<String>,
    pub bot_info: Option<BotInfo>,
}

/// 启动所有适配器结果
#[derive(Debug)]
pub struct StartAllResult {
    pub succeeded: Vec<String>,
    pub failed: Vec<(String, String)>,
}
