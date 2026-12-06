//! Bot 实例管理（热生效 CRUD）：`bots.yaml` + `AdapterManager` 的事务化编排。
//!
//! 设计依据：`docs/other/rfc-0002-multi-bot-instances.md` §4.10。
//!
//! 语义：
//! - **文件是唯一真值**：每次变更先校验、写临时文件、`rename` 原子落位；
//! - **热生效**：创建后立即 `start()`（`connect()` 异步，状态可轮询）；
//! - **回滚**：写文件/启动任一步失败，内存模型与文件都回到操作前状态；
//! - **串行化**：内部 `Mutex` 保证并发 CRUD 不会产生竞态（与 `PluginManager` 一致）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::adapter::AdapterManager;
use crate::config::{BotConfig, BotsError, BotsFile};
use crate::types::adapter::{AdapterState, HealthStatus, ReconnectInfo};

/// Bot 管理错误。
#[derive(Debug, thiserror::Error)]
pub enum BotAdminError {
    /// 指定的 bot 不存在。
    #[error("bot '{0}' not found")]
    NotFound(String),

    /// 冲突（id 重复 / 凭据重复 / 平台未注册）。
    #[error("{0}")]
    Conflict(String),

    /// 校验失败（可一次性包含多条）。
    #[error("invalid bot configuration:\n- {}", .0.join("\n- "))]
    Invalid(Vec<String>),

    /// 适配器拒绝了该配置（如缺少必需凭据）——属于配置问题，API 映射为 400。
    #[error("{0}")]
    InitFailed(String),

    /// 持久化或适配器生命周期失败。
    #[error("{0}")]
    Backend(String),
}

impl From<BotsError> for BotAdminError {
    fn from(error: BotsError) -> Self {
        match error {
            BotsError::Invalid(issues) => BotAdminError::Invalid(issues),
            other => BotAdminError::Backend(other.to_string()),
        }
    }
}

/// 单个 bot 的对外视图：配置（凭据脱敏）+ 运行状态。
#[derive(Debug, Clone)]
pub struct BotView {
    /// 脱敏后的配置（`token`/`api_key` 为 `***`）。
    pub config: BotConfig,
    /// 适配器状态。
    pub state: AdapterState,
    /// 是否已连接。
    pub connected: bool,
    /// 传输层健康状态。
    pub health: Option<HealthStatus>,
    /// 最近一次错误。
    pub last_error: Option<String>,
    /// 重连/重试状态（健康监测器维护）。
    pub reconnect: ReconnectInfo,
    /// 实例级数据目录（绝对路径）。
    pub data_dir: PathBuf,
}

/// 清理候选原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupReason {
    /// `enabled: false`（保留配置但不启动）。
    Disabled,
    /// 从未配置凭据，且该平台需要凭据（微信走扫码，不算缺凭据）。
    MissingCredentials,
}

impl CleanupReason {
    /// 稳定的对外字符串（API/前端用）。
    pub fn as_str(self) -> &'static str {
        match self {
            CleanupReason::Disabled => "disabled",
            CleanupReason::MissingCredentials => "missing_credentials",
        }
    }
}

/// 一条清理候选。
#[derive(Debug, Clone)]
pub struct CleanupCandidate {
    pub id: String,
    pub platform: String,
    pub reason: CleanupReason,
}

/// 清理选项（默认两者都清理，且默认是 **dry-run**）。
#[derive(Debug, Clone, Copy)]
pub struct CleanupOptions {
    /// 删除 `enabled: false` 的实例。
    pub disabled: bool,
    /// 删除需要凭据但从未配置凭据的实例。
    pub missing_credentials: bool,
    /// 只统计不删除（默认 true：先给用户看清单再执行）。
    pub dry_run: bool,
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self {
            disabled: true,
            missing_credentials: true,
            dry_run: true,
        }
    }
}

/// 清理结果。
#[derive(Debug, Clone)]
pub struct CleanupReport {
    /// 命中的实例（dry-run 时 = 将要删除的）。
    pub candidates: Vec<CleanupCandidate>,
    /// 实际删除的数量（dry-run 时恒为 0）。
    pub removed: usize,
}

/// 在 `extra` 上设置/删除一个字符串键（保留其它键）。
fn set_extra_string(extra: &mut serde_json::Value, key: &str, value: &str) {
    if !extra.is_object() {
        *extra = serde_json::Value::Object(serde_json::Map::new());
    }
    let Some(map) = extra.as_object_mut() else {
        return;
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        map.remove(key);
    } else {
        map.insert(
            key.to_string(),
            serde_json::Value::String(trimmed.to_string()),
        );
    }
    if map.is_empty() {
        *extra = serde_json::Value::Null;
    }
}

/// 该平台是否必须有凭据才能启动（微信用扫码登录，不需要预置凭据）。
fn platform_requires_credentials(platform: &str) -> bool {
    !matches!(platform, "wechat")
}

/// 更新时的局部变更（`None` = 保持不变）。
#[derive(Debug, Clone, Default)]
pub struct BotPatch {
    pub platform: Option<String>,
    pub enabled: Option<bool>,
    /// `Some(v)` 覆盖；配合 [`BotPatch::clear_token`] 清空。
    pub token: Option<String>,
    /// `Some(v)` 覆盖 tokenFile（优先级高于 token）。
    pub token_file: Option<String>,
    pub clear_token: bool,
    pub api_key: Option<String>,
    pub clear_api_key: bool,
    pub base_url: Option<String>,
    pub extra: Option<serde_json::Value>,
    /// 平台标识（`extra.app_id`）：`Some("")` = 删除该键；只动这一个键，不影响其它 extra。
    pub app_id: Option<String>,
    pub data_dir: Option<String>,
    pub tags: Option<Vec<String>>,
}

/// Bot 管理器（`bots.yaml` + 适配器生命周期的唯一入口）。
pub struct BotAdmin {
    bots_file: PathBuf,
    manager: Arc<AdapterManager>,
    lock: Mutex<()>,
}

impl BotAdmin {
    /// 创建实例。`bots_file` 为 `{config_dir}/bots.yaml`。
    pub fn new(bots_file: PathBuf, manager: Arc<AdapterManager>) -> Self {
        Self {
            bots_file,
            manager,
            lock: Mutex::new(()),
        }
    }

    /// `bots.yaml` 路径（诊断/测试用）。
    pub fn bots_file(&self) -> &Path {
        &self.bots_file
    }

    /// 读取当前模型（文件不存在时为空模型）。
    async fn load_model(&self) -> Result<BotsFile, BotAdminError> {
        match BotsFile::load(&self.bots_file) {
            Ok(file) => Ok(file),
            Err(BotsError::Io { ref source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(BotsFile::default())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// 把模型写回文件并同步到 manager。
    async fn persist(&self, model: &BotsFile) -> Result<(), BotAdminError> {
        model.save(&self.bots_file)?;
        self.manager.set_bots(model.clone()).await;
        Ok(())
    }

    /// 列表（脱敏 + 状态），支持平台过滤与分页。返回 `(items, total)`。
    pub async fn list(
        &self,
        platform: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<BotView>, usize), BotAdminError> {
        let model = self.load_model().await?;
        let mut views = Vec::new();
        for bot in model.bots.iter() {
            if let Some(filter) = platform
                && !bot.platform.eq_ignore_ascii_case(filter)
            {
                continue;
            }
            views.push(self.view_of(bot).await);
        }
        let total = views.len();
        let page = views
            .into_iter()
            .skip(offset)
            .take(limit.clamp(1, 500))
            .collect();
        Ok((page, total))
    }

    /// 单个 bot 的视图。
    pub async fn get(&self, id: &str) -> Result<BotView, BotAdminError> {
        let model = self.load_model().await?;
        let bot = model
            .get(id)
            .ok_or_else(|| BotAdminError::NotFound(id.to_string()))?;
        Ok(self.view_of(bot).await)
    }

    async fn view_of(&self, bot: &BotConfig) -> BotView {
        let status = self.manager.get_status(&bot.id).await;
        let reconnect = self.manager.get_reconnect_info(&bot.id).await;
        BotView {
            config: bot.redacted(),
            state: status
                .as_ref()
                .map(|s| s.state.clone())
                .unwrap_or(AdapterState::Stopped),
            connected: status.as_ref().is_some_and(|s| s.connected),
            health: status.as_ref().and_then(|s| s.health.clone()),
            last_error: status.and_then(|s| s.last_error),
            reconnect,
            data_dir: self.manager.instance_data_dir(&bot.id).await,
        }
    }

    /// 创建 bot：校验 → 写文件 → 同步模型 → 启动；启动（init）失败则回滚。
    pub async fn create(&self, bot: BotConfig) -> Result<BotView, BotAdminError> {
        let _guard = self.lock.lock().await;
        let mut model = self.load_model().await?;

        // 大小写不敏感查重：`Telegram` 与 `telegram` 视为同一个 id（见 BotsFile::validate）
        if let Some(existing) = model
            .bots
            .iter()
            .find(|b| b.id.eq_ignore_ascii_case(&bot.id))
        {
            return Err(BotAdminError::Conflict(format!(
                "bot '{}' already exists as '{}' (ids are case-insensitive)",
                bot.id, existing.id
            )));
        }
        if !self.manager.registry().has_platform(&bot.platform).await {
            return Err(BotAdminError::Conflict(format!(
                "platform '{}' is not registered (built-in support not compiled in, or plugin not loaded)",
                bot.platform
            )));
        }

        let previous = model.clone();
        let mut bot = bot;
        model.bots.push(bot.clone());

        // 明文凭据落成独立密钥文件（0600），`bots.yaml` 只留 `tokenFile`：
        // 用户不需要理解 `${VAR}`，配置文件也能安全备份/截图。
        self.materialize(&mut model)
            .await
            .map_err(|error| BotAdminError::Invalid(vec![error.to_string()]))?;
        // 物化后以文件版本为准（token 已搬进 secrets/）
        if let Some(stored) = model.get(&bot.id) {
            bot = stored.clone();
        }

        // 校验（id 唯一/凭据唯一/字符集）在 save() 内部执行，失败即不改文件
        self.persist(&model).await.map_err(|error| {
            // 内存模型已被 persist 更新过 → 回滚到操作前
            let _ = self.remove_managed_secret(&bot.id);
            BotAdminError::Invalid(vec![error.to_string()])
        })?;

        if bot.enabled
            && let Err(error) = self.start_locked(&bot.id).await
        {
            // 回滚文件 + 模型 + 适配器
            let _ = self.manager.stop(&bot.id).await;
            let _ = previous.save(&self.bots_file);
            self.manager.set_bots(previous).await;
            return Err(error);
        }

        Ok(self.view_of(&bot).await)
    }

    /// 更新 bot：运行中先停 → 写文件 → 重启；任一步失败回滚。
    pub async fn update(&self, id: &str, patch: BotPatch) -> Result<BotView, BotAdminError> {
        let _guard = self.lock.lock().await;
        let mut model = self.load_model().await?;
        let previous = model.clone();

        let Some(bot) = model.get_mut(id) else {
            return Err(BotAdminError::NotFound(id.to_string()));
        };
        if let Some(platform) = patch.platform.as_deref() {
            if !self.manager.registry().has_platform(platform).await {
                return Err(BotAdminError::Conflict(format!(
                    "platform '{platform}' is not registered"
                )));
            }
            bot.platform = platform.to_string();
        }
        if let Some(enabled) = patch.enabled {
            bot.enabled = enabled;
        }
        if patch.clear_token {
            bot.token = None;
            bot.token_file = None;
        } else {
            if let Some(token) = patch.token {
                bot.token = Some(token);
                // 显式给出 token 时清掉文件引用，避免旧 tokenFile 覆盖新 token
                bot.token_file = None;
            }
            if let Some(file) = patch.token_file {
                bot.token_file = Some(file);
            }
        }
        if patch.clear_api_key {
            bot.api_key = None;
        } else if let Some(api_key) = patch.api_key {
            bot.api_key = Some(api_key);
        }
        if let Some(base_url) = patch.base_url {
            bot.base_url = Some(base_url);
        }
        if let Some(extra) = patch.extra {
            bot.extra = extra;
        }
        if let Some(app_id) = patch.app_id {
            set_extra_string(&mut bot.extra, "app_id", &app_id);
        }
        if let Some(data_dir) = patch.data_dir {
            bot.data_dir = Some(data_dir);
        }
        if let Some(tags) = patch.tags {
            bot.tags = tags;
        }
        let desired = bot.clone();

        // 明文 token → secrets/ 文件（`${VAR}` 引用保持原样）
        self.materialize(&mut model)
            .await
            .map_err(|error| BotAdminError::Invalid(vec![error.to_string()]))?;
        // 物化后以文件版本为准：否则返回的视图里仍是「明文 token、无 tokenFile」，
        // 会被 `token_source()` 判成 `inline`（界面就会误报「凭据在配置内」）。
        let desired = model.get(id).cloned().unwrap_or(desired);
        if patch.clear_token {
            // 只删自己托管的那份（用户的 tokenFile 不碰）
            if previous.get(id).is_some_and(|bot| bot.has_managed_secret()) {
                let _ = self.remove_managed_secret(id);
            }
        }

        // 运行中：先停，改完再起（失败则恢复旧配置并重启）
        let was_running = self.manager.is_active(id).await;
        if was_running {
            self.manager.stop(id).await.map_err(|error| {
                BotAdminError::Backend(format!("failed to stop bot '{id}': {error}"))
            })?;
        }

        self.persist(&model)
            .await
            .map_err(|error| BotAdminError::Invalid(vec![error.to_string()]))?;

        if desired.enabled
            && let Err(error) = self.start_locked(id).await
        {
            let _ = self.manager.stop(id).await;
            let _ = previous.save(&self.bots_file);
            self.manager.set_bots(previous).await;
            return Err(error);
        }

        Ok(self.view_of(&desired).await)
    }

    /// 托管密钥目录（`{config_dir}/secrets`）。
    fn secrets_dir(&self) -> PathBuf {
        self.bots_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(crate::config::SECRETS_DIR)
    }

    /// 托管密钥文件路径。
    fn managed_secret_file(&self, id: &str) -> PathBuf {
        self.secrets_dir().join(format!("bot-{id}.token"))
    }

    /// 把字面量凭据搬进 `secrets/`（幂等；`${VAR}` 引用保持原样）。
    async fn materialize(&self, model: &mut BotsFile) -> Result<(), BotsError> {
        model.materialize_secrets(&self.bots_file).map(|_| ())
    }

    /// 删除托管密钥文件（不存在视为成功）。
    fn remove_managed_secret(&self, id: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.managed_secret_file(id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// 修复实例：重读文件（含手改的凭据）→ 停止 → 重新初始化并连接。
    ///
    /// 用于「运行态卡住 / 改完凭据没生效 / 永久失败后想再试一次」的场景，
    /// 等价于 CLI 的停+起，但会先重新加载磁盘配置并顺带清理托管密钥的权限问题。
    /// 失败时返回带原因的 `InitFailed`（前端直接显示给用户）。
    pub async fn repair(&self, id: &str) -> Result<BotView, BotAdminError> {
        let _guard = self.lock.lock().await;
        let model = self.load_model().await?;
        let bot = model
            .get(id)
            .ok_or_else(|| BotAdminError::NotFound(id.to_string()))?
            .clone();

        // 先停（幂等），再按磁盘上的最新配置重新初始化
        let _ = self.manager.stop(id).await;
        if !bot.enabled {
            return Ok(self.view_of(&bot).await);
        }
        self.start_locked(id).await
    }

    /// 清理实例：默认 dry-run，只返回候选清单。
    ///
    /// 只处理「确定无用」的两类（不做启发式猜测）：
    /// - `enabled: false`：保留着但从不启动；
    /// - 需要凭据的平台却从未配置凭据（微信扫码登录，不算）。
    pub async fn cleanup(&self, options: CleanupOptions) -> Result<CleanupReport, BotAdminError> {
        let _guard = self.lock.lock().await;
        let mut model = self.load_model().await?;

        let mut candidates = Vec::new();
        for bot in &model.bots {
            let reason = if options.disabled && !bot.enabled {
                Some(CleanupReason::Disabled)
            } else if options.missing_credentials
                && platform_requires_credentials(&bot.platform)
                && bot.token.is_none()
                && bot.token_file.is_none()
            {
                Some(CleanupReason::MissingCredentials)
            } else {
                None
            };
            if let Some(reason) = reason {
                candidates.push(CleanupCandidate {
                    id: bot.id.clone(),
                    platform: bot.platform.clone(),
                    reason,
                });
            }
        }

        if options.dry_run || candidates.is_empty() {
            return Ok(CleanupReport {
                candidates,
                removed: 0,
            });
        }

        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        let previous = model.clone();
        for id in &ids {
            let managed = model.get(id).is_some_and(|bot| bot.has_managed_secret());
            let _ = self.manager.stop(id).await;
            if managed {
                let _ = self.remove_managed_secret(id);
            }
        }
        model.bots.retain(|bot| !ids.contains(&bot.id.as_str()));
        if let Err(error) = self.persist(&model).await {
            self.manager.set_bots(previous).await;
            return Err(BotAdminError::Backend(error.to_string()));
        }
        Ok(CleanupReport {
            removed: ids.len(),
            candidates,
        })
    }

    /// 删除 bot：停止实例 → 从文件/模型移除。会话与消息按 TTL 保留（不级联删除）。
    pub async fn delete(&self, id: &str) -> Result<(), BotAdminError> {
        let _guard = self.lock.lock().await;
        let mut model = self.load_model().await?;
        if model.get(id).is_none() {
            return Err(BotAdminError::NotFound(id.to_string()));
        }
        let previous = model.clone();

        // 1) 断开连接（失败也要继续清理：残留连接比文件残留更危险）
        let _ = self.manager.stop(id).await;
        // 2) 清空管理器里的运行期痕迹：`stop()` 只把状态改成 Stopped，
        //    `configs`（含凭据）/`cursor_states`/登录单元格等仍会留着 —— 不清掉
        //    健康监控会把已删除的实例「复活」，`/health` 也会把它算进总数。
        self.manager.purge_bot_state(id).await;
        model.bots.retain(|bot| bot.id != id);
        // 3) 删托管密钥（用户自带的 tokenFile 不动：那是他们自己的文件）
        let managed = previous.get(id).is_some_and(|bot| bot.has_managed_secret());
        if managed {
            let _ = self.remove_managed_secret(id);
        }
        // 4) 删实例数据目录（`bots/<id>` 或配置里的 dataDir）——
        //    插件/适配器会把游标、媒体缓存、扫码会话落在那里，留着就是敏感信息残留。
        let removed_dir = self.remove_instance_data_dir(id, &previous);
        if let Err(error) = self.persist(&model).await {
            // 恢复模型，避免"文件没改但内存少了"的错位
            self.manager.set_bots(previous).await;
            return Err(BotAdminError::Backend(error.to_string()));
        }
        tracing::info!(
            bot = id,
            managed_secret_removed = managed,
            data_dir_removed = removed_dir,
            "bot deleted; runtime state, secret and data directory purged"
        );
        Ok(())
    }

    /// 删除实例级数据目录（`bots/<id>` 或配置的 `dataDir`）。
    ///
    /// 安全约束：只删**配置根目录之下**、且至少两层的目录（`bots/<id>`），
    /// 拒绝删除 `/`、`.`、配置根目录本身或越界路径 —— 一个手写错的
    /// `dataDir: .` 不应该把整个配置目录抹掉。
    fn remove_instance_data_dir(&self, id: &str, model: &BotsFile) -> bool {
        let configured = model
            .get(id)
            .and_then(|bot| bot.data_dir.clone())
            .unwrap_or_else(|| format!("bots/{id}"));
        let root = self
            .bots_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let relative = Path::new(&configured);
        if relative.is_absolute() {
            // 绝对路径不受配置根保护 → 不删（避免误删系统目录）；只记日志。
            tracing::warn!(
                bot = id,
                dir = %relative.display(),
                "bot dataDir is absolute; leaving it in place (delete it manually if intended)"
            );
            return false;
        }
        let mut depth = 0usize;
        for component in relative.components() {
            match component {
                std::path::Component::Normal(_) => depth += 1,
                _ => {
                    tracing::warn!(
                        bot = id,
                        dir = %relative.display(),
                        "refusing to delete bot dataDir containing '..' or root components"
                    );
                    return false;
                }
            }
        }
        if depth < 2 {
            tracing::warn!(
                bot = id,
                dir = %relative.display(),
                "refusing to delete top-level bot dataDir (expected something like bots/<id>)"
            );
            return false;
        }
        let target = root.join(relative);
        if !target.exists() {
            return false;
        }
        match std::fs::remove_dir_all(&target) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(bot = id, dir = %target.display(), %error, "failed to remove bot data directory");
                false
            }
        }
    }

    /// 启动某个 bot（幂等：已在运行时直接返回视图）。
    pub async fn start(&self, id: &str) -> Result<BotView, BotAdminError> {
        let _guard = self.lock.lock().await;
        let view = self.start_locked(id).await?;
        Ok(view)
    }

    async fn start_locked(&self, id: &str) -> Result<BotView, BotAdminError> {
        let model = self.load_model().await?;
        let bot = model
            .get(id)
            .ok_or_else(|| BotAdminError::NotFound(id.to_string()))?
            .clone();
        if !self.manager.registry().has_platform(&bot.platform).await {
            return Err(BotAdminError::Conflict(format!(
                "platform '{}' is not registered",
                bot.platform
            )));
        }
        let config = bot.to_adapter_config();
        let started = self
            .manager
            .start(&bot.id, config)
            .await
            .map_err(|error| match error {
                // 平台已确认注册，却报 PlatformNotFound → 工厂内部 `init()` 拒绝了配置
                // （典型：缺少必须的凭据）。这是用户的配置问题，不是服务端故障。
                crate::types::error::GatewayError::PlatformNotFound(message) => {
                    BotAdminError::InitFailed(message)
                }
                other => BotAdminError::Backend(other.to_string()),
            })?;
        if !started.ok {
            return Err(BotAdminError::InitFailed(started.error.unwrap_or_else(
                || "adapter rejected the configuration".to_string(),
            )));
        }
        Ok(self.view_of(&bot).await)
    }

    /// 停止某个 bot（配置保留，`enabled` 不变）。
    pub async fn stop(&self, id: &str) -> Result<BotView, BotAdminError> {
        let _guard = self.lock.lock().await;
        let model = self.load_model().await?;
        let bot = model
            .get(id)
            .ok_or_else(|| BotAdminError::NotFound(id.to_string()))?
            .clone();
        self.manager
            .stop(&bot.id)
            .await
            .map_err(|error| BotAdminError::Backend(error.to_string()))?;
        Ok(self.view_of(&bot).await)
    }
}
