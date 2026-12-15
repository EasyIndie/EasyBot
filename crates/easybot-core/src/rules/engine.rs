//! Rules 执行引擎（E11 / #271）+ 不可变快照与热加载（E12 / #272）+ 命中日志（E13 / #273）
//!
//! 三类执行模型（冻结语义）：
//! - **Guard**：`MessageHook::guard` —— 同步决策（有界等待），`failPolicy: closed` 需宿主授权
//!   （`failPolicy: closed` + 发布者 ∈ `trustedPublishers`）；
//! - **Transform**：`MessageHook::transform` —— 串行改写，失败不丢消息；
//! - **Observe**：独立异步任务订阅 EventBus（默认观察**最终消息**），不影响主流程。
//!
//! **不可变快照**：`load_now()` 解析 → 校验 → 原子替换 `Arc<RulesSnapshot>` 并 `set_hooks`；
//! 单个规则包解析失败时**保留其上一个成功版本**（坏配置不中断管线）。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::schema::{Action, FailPolicy, PackMode, Rule, RuleDirection, RulesPack};
use super::validate::{RuleValidationError, parse_and_validate};
use crate::adapter::AdapterManager;
use crate::bus::EventBus;
use crate::pipeline::{
    FlowDirection, FlowMessage, HookDecision, MessageHook, MessagePipeline, TransformOutcome,
};
use crate::types::event::{GatewayEvent, event_types};
use crate::types::message::{OutboundMessage, ParseMode, SendTextParams};

/// 命中日志容量
pub const HIT_LOG_CAPACITY: usize = 500;
/// 热加载轮询间隔
pub const WATCH_INTERVAL: Duration = Duration::from_secs(2);

/// 一条规则命中记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HitRecord {
    /// 时间戳（epoch 毫秒）
    pub timestamp: i64,
    /// 规则包名
    pub pack: String,
    /// 规则 id
    pub rule: String,
    /// 动作类型
    pub action: String,
    /// 执行模式（guard/transform/observe）
    pub mode: String,
    /// 方向（inbound/outbound）
    pub direction: String,
    /// chat_id（若有）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// 结果（applied / blocked / skipped / error: ...）
    pub outcome: String,
}

/// 命中日志（有界环形缓冲）
#[derive(Debug, Default)]
pub struct HitLog {
    inner: std::sync::Mutex<std::collections::VecDeque<HitRecord>>,
}

impl HitLog {
    /// 追加一条（超过容量丢弃最旧）
    pub fn record(&self, hit: HitRecord) {
        let mut inner = self.inner.lock().unwrap();
        if inner.len() >= HIT_LOG_CAPACITY {
            inner.pop_front();
        }
        inner.push_back(hit);
    }

    /// 最近的命中（新 → 旧），最多 `limit` 条
    pub fn recent(&self, limit: usize) -> Vec<HitRecord> {
        let inner = self.inner.lock().unwrap();
        inner.iter().rev().take(limit).cloned().collect()
    }
}

/// 编译后的规则包（规则已按 priority 稳定排序）
#[derive(Debug, Clone)]
pub struct CompiledPack {
    /// 原始包
    pub pack: RulesPack,
    /// 规则按 `(priority, 声明序)` 排序
    pub rules: Vec<Rule>,
    /// fail-closed 是否被宿主授权（`closed` + 发布者在 trustedPublishers）
    pub fail_closed_authorized: bool,
    /// 来源文件
    pub source: PathBuf,
}

impl CompiledPack {
    /// 从已校验的包 + 授权集合编译
    pub fn compile(pack: RulesPack, source: PathBuf, trusted: &HashSet<String>) -> Self {
        let mut rules = pack.rules.clone();
        rules.sort_by_key(|r| r.priority);
        let authorized = pack.fail_policy == FailPolicy::Closed
            && pack
                .publisher
                .as_ref()
                .map(|p| trusted.contains(p))
                .unwrap_or(false);
        Self {
            pack,
            rules,
            fail_closed_authorized: authorized,
            source,
        }
    }

    /// 包键（`目录名/文件名`）
    pub fn key(&self, rules_dir: &Path) -> String {
        self.source
            .strip_prefix(rules_dir)
            .unwrap_or(&self.source)
            .display()
            .to_string()
    }
}

/// 不可变规则快照的元信息（API/UI 用）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SnapshotInfo {
    /// 快照版本号（每次成功加载递增）
    pub generation: u64,
    /// 已加载的规则包
    pub packs: Vec<PackInfo>,
    /// 解析/校验失败的包（保留上一个成功版本或跳过）
    pub errors: Vec<PackError>,
}

/// 包元信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackInfo {
    /// 来源路径（相对 rules 目录）
    pub source: String,
    /// 包名
    pub name: String,
    /// 版本
    pub version: String,
    /// 模式
    pub mode: String,
    /// 失败策略
    pub fail_policy: String,
    /// fail-closed 是否已授权
    pub fail_closed_authorized: bool,
    /// 规则数
    pub rules: usize,
    /// 预算（毫秒）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_ms: Option<u64>,
}

/// 包错误
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackError {
    /// 来源路径
    pub source: String,
    /// 错误信息
    pub message: String,
}

/// 规则执行钩子（每包一个；guard 与 transform 共用）
pub struct RulePackHook {
    compiled: Arc<CompiledPack>,
    name: String,
    hits: Arc<HitLog>,
    adapters: Option<Arc<AdapterManager>>,
}

impl RulePackHook {
    fn hit(
        &self,
        rule: &Rule,
        action: &Action,
        direction: FlowDirection,
        chat_id: Option<String>,
        outcome: impl Into<String>,
    ) {
        self.hits.record(HitRecord {
            timestamp: chrono::Utc::now().timestamp_millis(),
            pack: self.compiled.pack.name.clone(),
            rule: rule.id.clone(),
            action: action.kind().to_string(),
            mode: mode_str(self.compiled.pack.mode).to_string(),
            direction: direction.as_str().to_string(),
            chat_id,
            outcome: outcome.into(),
        });
    }
}

fn mode_str(m: PackMode) -> &'static str {
    match m {
        PackMode::Guard => "guard",
        PackMode::Transform => "transform",
        PackMode::Observe => "observe",
    }
}

/// 评估匹配条件（全部 AND）
pub fn matches_rule(rule: &Rule, msg: &FlowMessage) -> bool {
    let dir_ok = match rule.on {
        RuleDirection::Inbound => msg.direction == FlowDirection::Inbound,
        RuleDirection::Outbound => msg.direction == FlowDirection::Outbound,
    };
    if !dir_ok {
        return false;
    }
    let when = &rule.when;
    if !when.chat_types.is_empty() {
        match msg.chat_type() {
            Some(ct) if when.chat_types.iter().any(|x| x.eq_ignore_ascii_case(&ct)) => {}
            _ => return false,
        }
    }
    if !when.chat_ids.is_empty() {
        match msg.chat_id() {
            Some(c) if when.chat_ids.iter().any(|x| x == &c) => {}
            _ => return false,
        }
    }
    if !when.bot_ids.is_empty() {
        match msg.bot_id() {
            Some(b) if when.bot_ids.iter().any(|x| x == &b) => {}
            _ => return false,
        }
    }
    if !when.sender_ids.is_empty() {
        match msg.sender_id() {
            Some(s) if when.sender_ids.iter().any(|x| x == &s) => {}
            _ => return false,
        }
    }
    if !when.msg_types.is_empty() {
        match msg.msg_type() {
            Some(t) if when.msg_types.iter().any(|x| x.eq_ignore_ascii_case(&t)) => {}
            _ => return false,
        }
    }
    let text = msg.text().unwrap_or_default();
    if !when.text_contains_any.is_empty()
        && !when
            .text_contains_any
            .iter()
            .any(|k| !k.is_empty() && text.contains(k.as_str()))
    {
        return false;
    }
    if let Some(eq) = &when.text_equals
        && &text != eq
    {
        return false;
    }
    if let Some(prefix) = &when.text_prefix
        && !text.starts_with(prefix.as_str())
    {
        return false;
    }
    true
}

fn render_template(tpl: &str, msg: &FlowMessage) -> String {
    let text = msg.text().unwrap_or_default();
    tpl.replace("{text}", &text)
        .replace("{sender_id}", &msg.sender_id().unwrap_or_default())
        .replace("{chat_id}", &msg.chat_id().unwrap_or_default())
        .replace("{bot_id}", &msg.bot_id().unwrap_or_default())
        .replace("{platform}", &msg.source)
}

/// 在 payload 上写入文本（入站 `text` / 出站 `message.text`）
fn set_payload_text(msg: &mut FlowMessage, new_text: String) {
    match msg.direction {
        FlowDirection::Inbound => msg.payload["text"] = serde_json::Value::String(new_text),
        FlowDirection::Outbound => {
            // 文本发送：`message.text`；媒体/媒体组/交互式：顶层 `text`（#278）
            if msg
                .payload
                .get("message")
                .map(|m| m.is_object())
                .unwrap_or(false)
            {
                msg.payload["message"]["text"] = serde_json::Value::String(new_text);
            } else {
                msg.payload["text"] = serde_json::Value::String(new_text);
            }
        }
    }
}

#[async_trait]
impl MessageHook for RulePackHook {
    fn name(&self) -> &str {
        &self.name
    }

    fn priority(&self) -> i32 {
        self.compiled
            .rules
            .iter()
            .map(|r| r.priority)
            .min()
            .unwrap_or(0)
    }

    fn fail_closed(&self) -> bool {
        self.compiled.pack.fail_policy == FailPolicy::Closed
    }

    fn fail_closed_authorized(&self) -> bool {
        self.compiled.fail_closed_authorized
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(
            self.compiled
                .pack
                .budget_ms
                .unwrap_or(crate::pipeline::DEFAULT_HOOK_TIMEOUT_MS)
                .min(crate::pipeline::HOST_MAX_BUDGET_MS),
        )
    }

    async fn guard(&self, msg: &mut FlowMessage) -> HookDecision {
        for rule in &self.compiled.rules {
            if !matches_rule(rule, msg) {
                continue;
            }
            for action in &rule.actions {
                if let Action::Block { reason } = action {
                    self.hit(rule, action, msg.direction, msg.chat_id(), "blocked");
                    return HookDecision::Block {
                        reason: reason.clone(),
                    };
                }
            }
        }
        HookDecision::Allow
    }

    async fn transform(&self, msg: &mut FlowMessage) -> TransformOutcome {
        let mut changed = false;
        for rule in &self.compiled.rules {
            if !matches_rule(rule, msg) {
                continue;
            }
            for action in &rule.actions {
                match action {
                    Action::Rewrite { text } => {
                        let new_text = render_template(text, msg);
                        if new_text.trim().is_empty() {
                            self.hit(
                                rule,
                                action,
                                msg.direction,
                                msg.chat_id(),
                                "rejected: empty text",
                            );
                            return TransformOutcome::Rejected(
                                "rewrite produced empty text".into(),
                            );
                        }
                        set_payload_text(msg, new_text);
                        self.hit(rule, action, msg.direction, msg.chat_id(), "applied");
                        changed = true;
                    }
                    Action::SetMetadata { key, value } => {
                        if !msg.payload["metadata"].is_object() {
                            msg.payload["metadata"] = serde_json::json!({});
                        }
                        msg.payload["metadata"][key] = value.clone();
                        self.hit(rule, action, msg.direction, msg.chat_id(), "applied");
                        changed = true;
                    }
                    Action::Tag { name } => {
                        if !msg.payload["metadata"].is_object() {
                            msg.payload["metadata"] = serde_json::json!({});
                        }
                        let tags = msg.payload["metadata"]["tags"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let mut tags = tags;
                        tags.push(serde_json::Value::String(name.clone()));
                        msg.payload["metadata"]["tags"] = serde_json::Value::Array(tags);
                        self.hit(rule, action, msg.direction, msg.chat_id(), "applied");
                        changed = true;
                    }
                    Action::Reply { text } => {
                        let body = render_template(text, msg);
                        let Some(adapters) = &self.adapters else {
                            self.hit(
                                rule,
                                action,
                                msg.direction,
                                msg.chat_id(),
                                "skipped: no adapter manager",
                            );
                            continue;
                        };
                        let Some(chat_id) = msg.chat_id() else {
                            self.hit(
                                rule,
                                action,
                                msg.direction,
                                msg.chat_id(),
                                "skipped: no chat_id",
                            );
                            continue;
                        };
                        let platform = msg
                            .payload
                            .get("platform")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| msg.source.clone());
                        let params = SendTextParams {
                            chat_id: chat_id.clone(),
                            message: OutboundMessage {
                                text: body,
                                parse_mode: ParseMode::None,
                            },
                            reply_to: None,
                            metadata: None,
                        };
                        match adapters.send_message(&platform, params).await {
                            Ok(r) if r.success => {
                                self.hit(rule, action, msg.direction, msg.chat_id(), "applied");
                            }
                            Ok(r) => {
                                self.hit(
                                    rule,
                                    action,
                                    msg.direction,
                                    msg.chat_id(),
                                    format!("error: {}", r.error.unwrap_or_default()),
                                );
                            }
                            Err(e) => {
                                self.hit(
                                    rule,
                                    action,
                                    msg.direction,
                                    msg.chat_id(),
                                    format!("error: {e}"),
                                );
                            }
                        }
                    }
                    Action::Block { .. } | Action::Log { .. } => {}
                }
            }
        }
        if changed {
            TransformOutcome::Changed
        } else {
            TransformOutcome::Unchanged
        }
    }
}

#[derive(Default)]
/// 不可变快照
pub struct RulesSnapshot {
    /// 元信息
    pub info: SnapshotInfo,
    /// Guard hooks
    pub guards: Vec<Arc<dyn MessageHook>>,
    /// Transform hooks
    pub transforms: Vec<Arc<dyn MessageHook>>,
    /// Observe packs（异步任务用）
    pub observe: Vec<Arc<CompiledPack>>,
}

impl std::fmt::Debug for RulesSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RulesSnapshot")
            .field("info", &self.info)
            .finish()
    }
}

/// 规则引擎
pub struct RulesEngine {
    rules_dir: PathBuf,
    last_good: std::sync::Mutex<BTreeMap<String, CompiledPack>>,
    next_errors: std::sync::Mutex<Vec<PackError>>,
    snapshot: RwLock<Arc<RulesSnapshot>>,
    hits: Arc<HitLog>,
    pipeline: RwLock<Option<Arc<MessagePipeline>>>,
    bus: RwLock<Option<Arc<EventBus>>>,
    adapters: RwLock<Option<Arc<AdapterManager>>>,
    trusted_publishers: RwLock<HashSet<String>>,
    mtimes: std::sync::Mutex<BTreeMap<PathBuf, SystemTime>>,
    generation: AtomicU64,
}

impl RulesEngine {
    /// 创建引擎（`rules_dir` = `{plugins_dir}/rules`）
    pub fn new(rules_dir: impl Into<PathBuf>) -> Self {
        Self {
            rules_dir: rules_dir.into(),
            last_good: std::sync::Mutex::new(BTreeMap::new()),
            next_errors: std::sync::Mutex::new(Vec::new()),
            snapshot: RwLock::new(Arc::new(RulesSnapshot::default())),
            hits: Arc::new(HitLog::default()),
            pipeline: RwLock::new(None),
            bus: RwLock::new(None),
            adapters: RwLock::new(None),
            trusted_publishers: RwLock::new(HashSet::new()),
            mtimes: std::sync::Mutex::new(BTreeMap::new()),
            generation: AtomicU64::new(0),
        }
    }

    /// 规则目录
    pub fn rules_dir(&self) -> &Path {
        &self.rules_dir
    }

    /// 命中日志
    pub fn hits(&self) -> &Arc<HitLog> {
        &self.hits
    }

    /// 设置受信任发布者（`failPolicy: closed` 授权用）
    pub fn set_trusted_publishers(&self, publishers: impl IntoIterator<Item = String>) {
        let set: HashSet<String> = publishers.into_iter().collect();
        *self.trusted_publishers.write().unwrap() = set;
    }

    /// 接线（管线 / 事件总线 / 适配器管理器）
    pub fn attach(
        &self,
        pipeline: Arc<MessagePipeline>,
        bus: Arc<EventBus>,
        adapters: Option<Arc<AdapterManager>>,
    ) {
        *self.pipeline.write().unwrap() = Some(pipeline);
        *self.bus.write().unwrap() = Some(bus);
        *self.adapters.write().unwrap() = adapters;
    }

    /// 当前快照
    pub fn snapshot(&self) -> Arc<RulesSnapshot> {
        self.snapshot.read().unwrap().clone()
    }

    /// 当前快照元信息
    pub fn snapshot_info(&self) -> SnapshotInfo {
        self.snapshot().info.clone()
    }

    /// 发现规则文件：
    /// 1) `{plugins_dir}/rules/<pack>/rules/*.yaml`（旧/裸布局）
    /// 2) `{plugins_dir}/<pack>/rules/*.yaml` 且该目录 `plugin.yaml` 声明 `kind: rules`（A4：走插件管理安装）
    fn collect_yaml_files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        // 仅当 rules_dir 以 `rules` 结尾（约定的 {plugins_dir}/rules）时，
        // 才把父目录视为 plugins_dir 扫描插件布局 <pack>/rules；避免自定义目录/测试
        // 传入临时根目录时误扫整个系统临时目录里的规则包。
        if dir.file_name().and_then(|n| n.to_str()) == Some("rules")
            && let Some(plugins_dir) = dir.parent()
            && let Ok(entries) = std::fs::read_dir(plugins_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() || path == dir {
                    continue;
                }
                // 仅用 serde_yaml 读 kind/enabled 字段（不依赖 plugin-system 特性下的
                // plugin 模块，保证 easybot-core --no-default-features 可编译）
                let manifest = std::fs::read_to_string(path.join("plugin.yaml"))
                    .ok()
                    .and_then(|t| serde_yaml::from_str::<serde_json::Value>(&t).ok());
                let is_rules_pack = manifest
                    .as_ref()
                    .and_then(|v| v.get("kind"))
                    .and_then(|k| k.as_str())
                    .map(|k| k.eq_ignore_ascii_case("rules"))
                    .unwrap_or(false);
                // enabled=false 的规则包不加载（管理后台/CLI 启停回写 plugin.yaml）
                let enabled = manifest
                    .as_ref()
                    .and_then(|v| v.get("enabled"))
                    .and_then(|e| e.as_bool())
                    .unwrap_or(true);
                if is_rules_pack
                    && enabled
                    && let Ok(sub) = std::fs::read_dir(path.join("rules"))
                {
                    for f in sub.flatten() {
                        let p = f.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("yaml") {
                            out.push(p);
                        }
                    }
                }
            }
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            out.sort();
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // `<pack>/rules/*.yaml`
                let rules_sub = path.join("rules");
                if let Ok(sub) = std::fs::read_dir(&rules_sub) {
                    for f in sub.flatten() {
                        let p = f.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("yaml") {
                            out.push(p);
                        }
                    }
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                out.push(path);
            }
        }
        out.sort();
        out
    }

    /// 规则文件的展示/标识名：优先相对 `plugins_dir`（兼容旧布局 `rules/<pack>/...` 与
    /// 插件布局 `<pack>/rules/...`），避免把宿主绝对路径暴露到 Rules API / UI。
    fn display_source(&self, file: &Path) -> String {
        let relative = if let Some(plugins_dir) = self.rules_dir.parent()
            && let Ok(relative) = file.strip_prefix(plugins_dir)
        {
            relative
        } else {
            file.strip_prefix(&self.rules_dir).unwrap_or(file)
        };
        relative.display().to_string().replace('\\', "/")
    }

    /// 立即加载/重载（解析 → 校验 → 原子替换快照 / `set_hooks`）
    ///
    /// 单个包失败：**保留其上一个成功版本**（若曾成功），错误记入 `errors`；不影响其它包。
    pub fn load_now(&self) -> SnapshotInfo {
        let files = Self::collect_yaml_files(&self.rules_dir);
        let trusted = self.trusted_publishers.read().unwrap().clone();
        let mut last_good = self.last_good.lock().unwrap();
        let mut errors: Vec<PackError> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut new_mtimes = BTreeMap::new();

        for file in &files {
            let key = self.display_source(file);
            seen.insert(key.clone());
            if let Ok(meta) = std::fs::metadata(file)
                && let Ok(m) = meta.modified()
            {
                new_mtimes.insert(file.clone(), m);
            }
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) => {
                    errors.push(PackError {
                        source: key,
                        message: format!("read error: {e}"),
                    });
                    continue;
                }
            };
            match parse_and_validate(&text) {
                Ok(pack) => {
                    let compiled = CompiledPack::compile(pack, file.clone(), &trusted);
                    last_good.insert(key, compiled);
                }
                Err(e) => {
                    let msg = describe_validation_error(&e);
                    errors.push(PackError {
                        source: key,
                        message: msg,
                    });
                    // 保留上一个成功版本（若存在）
                }
            }
        }
        // 移除已从磁盘删除的包
        last_good.retain(|k, _| seen.contains(k));
        let compiled_all: Vec<CompiledPack> = last_good.values().cloned().collect();
        drop(last_good);

        let mut guards: Vec<Arc<dyn MessageHook>> = Vec::new();
        let mut transforms: Vec<Arc<dyn MessageHook>> = Vec::new();
        let mut observe: Vec<Arc<CompiledPack>> = Vec::new();
        let mut packs: Vec<PackInfo> = Vec::new();
        let adapters = self.adapters.read().unwrap().clone();
        for c in &compiled_all {
            let arc = Arc::new(c.clone());
            let info = PackInfo {
                source: self.display_source(&c.source),
                name: c.pack.name.clone(),
                version: c.pack.version.clone(),
                mode: mode_str(c.pack.mode).to_string(),
                fail_policy: match c.pack.fail_policy {
                    FailPolicy::Open => "open".to_string(),
                    FailPolicy::Closed => "closed".to_string(),
                },
                fail_closed_authorized: c.fail_closed_authorized,
                rules: c.rules.len(),
                budget_ms: c.pack.budget_ms,
            };
            packs.push(info);
            match c.pack.mode {
                PackMode::Guard => guards.push(Arc::new(RulePackHook {
                    compiled: arc.clone(),
                    name: format!("rules:{}", c.pack.name),
                    hits: self.hits.clone(),
                    adapters: adapters.clone(),
                })),
                PackMode::Transform => transforms.push(Arc::new(RulePackHook {
                    compiled: arc.clone(),
                    name: format!("rules:{}", c.pack.name),
                    hits: self.hits.clone(),
                    adapters: adapters.clone(),
                })),
                PackMode::Observe => observe.push(arc),
            }
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let info = SnapshotInfo {
            generation,
            packs,
            errors,
        };
        let snapshot = Arc::new(RulesSnapshot {
            info: info.clone(),
            guards: guards.clone(),
            transforms: transforms.clone(),
            observe,
        });
        *self.snapshot.write().unwrap() = snapshot;
        if let Some(pipeline) = self.pipeline.read().unwrap().clone() {
            pipeline.set_hooks(guards, transforms);
        }
        *self.mtimes.lock().unwrap() = new_mtimes;
        *self.next_errors.lock().unwrap() = info.errors.clone();
        info
    }

    /// 检测文件变化并在变化时重载；返回是否发生重载
    pub fn reload_if_changed(&self) -> bool {
        let files = Self::collect_yaml_files(&self.rules_dir);
        let prev = self.mtimes.lock().unwrap().clone();
        let mut changed = prev.len() != files.len();
        let mut now = BTreeMap::new();
        for f in &files {
            let m = std::fs::metadata(f).and_then(|md| md.modified()).ok();
            if let Some(m) = m {
                now.insert(f.clone(), m);
                if prev.get(f) != Some(&m) {
                    changed = true;
                }
            } else {
                changed = true;
            }
        }
        if !changed {
            for k in prev.keys() {
                if !now.contains_key(k) {
                    changed = true;
                    break;
                }
            }
        }
        if changed {
            self.load_now();
        }
        changed
    }

    /// 启动观察者任务（Observe 包：异步订阅 EventBus，默认观察**最终消息**）
    ///
    /// 同时启动热加载：文件系统事件（`notify`）去抖重载；watcher 不可用时回退
    /// [`WATCH_INTERVAL`] 轮询（两者都带 10min 兜底对账）。
    pub fn start(self: &Arc<Self>) {
        let Some(bus) = self.bus.read().unwrap().clone() else {
            tracing::warn!("rules engine start() called without event bus; observer not spawned");
            return;
        };
        // Observe 订阅：入站最终消息、阻断事件、出站最终参数（B3）
        let engine = self.clone();
        let mut inbound = bus.subscribe(event_types::MESSAGE_INBOUND);
        let mut blocked = bus.subscribe(event_types::MESSAGE_BLOCKED);
        let mut outbound = bus.subscribe(event_types::MESSAGE_OUTBOUND);
        tokio::spawn(async move {
            loop {
                let event = tokio::select! {
                    r = inbound.recv() => r,
                    r = blocked.recv() => r,
                    r = outbound.recv() => r,
                };
                match event {
                    Ok(event) => engine.run_observe(&event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(dropped = n, "rules observer lagged");
                    }
                    Err(_) => break,
                }
            }
        });

        let engine = self.clone();
        tokio::spawn(async move {
            use notify::{RecursiveMode, Watcher};

            // 文件系统事件（notify）：改动后 ~150ms 去抖即重载；
            // 监听失败（如网络盘不支持 inotify）自动回退 WATCH_INTERVAL 轮询。
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
            let watcher = {
                let tx = tx.clone();
                match notify::recommended_watcher(
                    move |res: Result<notify::Event, notify::Error>| {
                        if let Ok(event) = res {
                            let relevant = event.kind.is_create()
                                || event.kind.is_modify()
                                || event.kind.is_remove()
                                || matches!(
                                    event.kind,
                                    notify::EventKind::Any | notify::EventKind::Other
                                );
                            if relevant {
                                let _ = tx.send(());
                            }
                        }
                    },
                ) {
                    Ok(mut w) => {
                        let mut ok = false;
                        if let Some(plugins_dir) = engine.rules_dir.parent()
                            && plugins_dir.exists()
                        {
                            ok |= w.watch(plugins_dir, RecursiveMode::Recursive).is_ok();
                        }
                        if engine.rules_dir.exists() {
                            ok |= w.watch(&engine.rules_dir, RecursiveMode::Recursive).is_ok();
                        }
                        if ok {
                            Some(w)
                        } else {
                            tracing::warn!(
                                "rules watcher could not watch {}; falling back to polling",
                                engine.rules_dir.display()
                            );
                            None
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            "rules watcher unavailable; falling back to polling"
                        );
                        None
                    }
                }
            };
            drop(tx);

            match watcher {
                Some(_w) => {
                    // 兜底对账（10min）：事件丢失或平台不派发事件时仍能收敛
                    let mut reconcile = tokio::time::interval(Duration::from_secs(600));
                    reconcile.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    reconcile.tick().await;
                    loop {
                        tokio::select! {
                            ev = rx.recv() => {
                                if ev.is_none() {
                                    break;
                                }
                                // 合并去抖：连续 150ms 无新事件才重载
                                while tokio::time::timeout(
                                    Duration::from_millis(150),
                                    rx.recv(),
                                )
                                .await
                                .is_ok()
                                {}
                                let e = engine.clone();
                                let _ = tokio::task::spawn_blocking(move || e.reload_if_changed()).await;
                            }
                            _ = reconcile.tick() => {
                                let e = engine.clone();
                                let _ = tokio::task::spawn_blocking(move || e.reload_if_changed()).await;
                            }
                        }
                    }
                }
                None => {
                    let mut ticker = tokio::time::interval(WATCH_INTERVAL);
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        ticker.tick().await;
                        let e = engine.clone();
                        let _ = tokio::task::spawn_blocking(move || e.reload_if_changed()).await;
                    }
                }
            }
        });
    }

    /// 对单个事件执行 Observe 规则（记录命中日志）
    pub fn run_observe(&self, event: &GatewayEvent) {
        let snapshot = self.snapshot();
        if snapshot.observe.is_empty() {
            return;
        }
        // B3：Observe 数据语义 —— 默认观察最终消息；支持入站、出站（最终参数）与阻断事件
        let (direction, payload) = match event.event_type.as_str() {
            event_types::MESSAGE_OUTBOUND => (FlowDirection::Outbound, event.data.clone()),
            event_types::MESSAGE_BLOCKED => (
                FlowDirection::Inbound,
                event
                    .data
                    .get("payload")
                    .cloned()
                    .unwrap_or_else(|| event.data.clone()),
            ),
            _ => (FlowDirection::Inbound, event.data.clone()),
        };
        let mut msg = FlowMessage {
            direction,
            event_type: event.event_type.clone(),
            source: event.source.clone(),
            payload,
        };
        for pack in &snapshot.observe {
            for rule in &pack.rules {
                if !matches_rule(rule, &msg) {
                    continue;
                }
                for action in &rule.actions {
                    if let Action::Log { message } = action {
                        let text = message
                            .as_deref()
                            .map(|m| render_template(m, &msg))
                            .unwrap_or_else(|| {
                                format!(
                                    "[{}] {} matched (chat_id={})",
                                    pack.pack.name,
                                    rule.id,
                                    msg.chat_id().unwrap_or_default()
                                )
                            });
                        tracing::info!(pack = %pack.pack.name, rule = %rule.id, %text, "rules observe hit");
                        self.hits.record(HitRecord {
                            timestamp: chrono::Utc::now().timestamp_millis(),
                            pack: pack.pack.name.clone(),
                            rule: rule.id.clone(),
                            action: "log".to_string(),
                            mode: "observe".to_string(),
                            direction: direction.as_str().to_string(),
                            chat_id: msg.chat_id(),
                            outcome: "applied".to_string(),
                        });
                    }
                }
            }
        }
        let _ = &mut msg;
    }
}

/// 把校验错误转成可读字符串（带定位）
pub fn describe_validation_error(e: &RuleValidationError) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::event::GatewayEvent;

    pub(super) fn tmp_rules_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "eb-rules-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(super) fn write_pack(dir: &Path, pack: &str, file: &str, yaml: &str) {
        let pack_dir = dir.join(pack).join("rules");
        std::fs::create_dir_all(&pack_dir).unwrap();
        std::fs::write(pack_dir.join(file), yaml).unwrap();
    }

    pub(super) fn inbound_event(text: &str) -> GatewayEvent {
        GatewayEvent::new(
            event_types::MESSAGE_INBOUND,
            "test",
            serde_json::json!({
                "id": "m1",
                "platform": "test",
                "bot_id": "test",
                "msg_type": "text",
                "text": text,
                "sender": {"id": "u1"},
                "chat_id": "c1",
                "chat_type": "group",
                "timestamp": 0,
            }),
        )
    }

    const GUARD_PACK: &str = r#"
name: sensitive
version: 1.0.0
rulesSchemaVersion: 1
mode: guard
failPolicy: closed
publisher: EasyIndie
rules:
  - id: block-badwords
    on: inbound
    priority: 1
    when:
      textContainsAny: ["badword"]
    actions:
      - type: block
        reason: "sensitive word"
"#;

    const TRANSFORM_PACK: &str = r#"
name: keyword-routing
version: 1.0.0
rulesSchemaVersion: 1
mode: transform
rules:
  - id: tag-vip
    on: inbound
    priority: 5
    when:
      textContainsAny: ["vip"]
    actions:
      - type: tag
        name: vip
"#;

    #[tokio::test]
    async fn guard_blocks_and_transform_tags_and_hits_recorded() {
        let dir = tmp_rules_dir("e2e");
        write_pack(&dir, "sensitive", "sensitive.yaml", GUARD_PACK);
        write_pack(&dir, "keyword-routing", "routing.yaml", TRANSFORM_PACK);

        let engine = Arc::new(RulesEngine::new(&dir));
        engine.set_trusted_publishers(["EasyIndie".to_string()]);
        let pipeline = Arc::new(MessagePipeline::new());
        let bus = Arc::new(EventBus::new());
        bus.set_pipeline(pipeline.clone());
        engine.attach(pipeline.clone(), bus.clone(), None);
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 2, "packs: {:?}", info.errors);
        assert!(info.errors.is_empty(), "{:?}", info.errors);

        // 阻断
        let mut rx = bus.subscribe(event_types::MESSAGE_INBOUND);
        bus.publish_inbound(inbound_event("hello badword")).await;
        assert!(rx.try_recv().is_err(), "blocked message must not pass");
        let hits = engine.hits().recent(10);
        assert!(hits.iter().any(|h| h.pack == "sensitive"
            && h.rule == "block-badwords"
            && h.outcome == "blocked"));

        // 改写（打标签）
        bus.publish_inbound(inbound_event("vip user")).await;
        let ev = rx.try_recv().expect("event passed");
        assert_eq!(ev.data["metadata"]["tags"][0], "vip");
        let hits = engine.hits().recent(10);
        assert!(
            hits.iter().any(|h| h.pack == "keyword-routing"
                && h.rule == "tag-vip"
                && h.outcome == "applied")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fail_closed_requires_publisher_authorization() {
        let dir = tmp_rules_dir("auth");
        write_pack(&dir, "sensitive", "sensitive.yaml", GUARD_PACK);
        let engine = Arc::new(RulesEngine::new(&dir));
        // 未授信 → 未授权 fail-closed
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1);
        assert!(!info.packs[0].fail_closed_authorized);

        engine.set_trusted_publishers(["EasyIndie".to_string()]);
        let info = engine.load_now();
        assert!(info.packs[0].fail_closed_authorized);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_config_keeps_previous_snapshot() {
        let dir = tmp_rules_dir("bad");
        write_pack(&dir, "sensitive", "sensitive.yaml", GUARD_PACK);
        let engine = Arc::new(RulesEngine::new(&dir));
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1);
        assert_eq!(engine.snapshot_info().generation, 1);

        // 写坏配置（未知字段）→ 重载失败，保留上一个成功版本
        write_pack(
            &dir,
            "sensitive",
            "sensitive.yaml",
            "name: sensitive\nversion: 1.0.0\nbogus: 1\n",
        );
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1, "last-good pack kept");
        assert!(!info.errors.is_empty(), "error recorded");
        assert!(
            engine.snapshot().guards.len() == 1,
            "previous snapshot still active"
        );

        // 删除包 → 快照移除
        let _ = std::fs::remove_dir_all(dir.join("sensitive"));
        let info = engine.load_now();
        assert!(info.packs.is_empty());
        assert!(engine.snapshot().guards.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hit_log_is_bounded() {
        let log = HitLog::default();
        for i in 0..(HIT_LOG_CAPACITY + 50) {
            log.record(HitRecord {
                timestamp: i as i64,
                pack: "p".into(),
                rule: "r".into(),
                action: "tag".into(),
                mode: "transform".into(),
                direction: "inbound".into(),
                chat_id: None,
                outcome: "applied".into(),
            });
        }
        let recent = log.recent(1000);
        assert_eq!(recent.len(), HIT_LOG_CAPACITY);
        assert_eq!(
            recent[0].timestamp,
            (HIT_LOG_CAPACITY + 49) as i64,
            "newest first"
        );
    }

    #[test]
    fn observe_rules_record_hits_without_blocking() {
        let dir = tmp_rules_dir("observe");
        write_pack(
            &dir,
            "audit",
            "audit.yaml",
            r#"
name: audit
version: 1.0.0
rulesSchemaVersion: 1
mode: observe
rules:
  - id: log-all
    on: inbound
    actions:
      - type: log
        message: "saw {text}"
"#,
        );
        let engine = RulesEngine::new(&dir);
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1);
        assert_eq!(engine.snapshot().observe.len(), 1);
        engine.run_observe(&inbound_event("hello"));
        let hits = engine.hits().recent(5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].pack, "audit");
        assert_eq!(hits[0].mode, "observe");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rewrite_empty_text_is_rejected_by_validator() {
        let dir = tmp_rules_dir("reject");
        write_pack(
            &dir,
            "rewriter",
            "rewrite.yaml",
            r#"
name: rewriter
version: 1.0.0
rulesSchemaVersion: 1
mode: transform
rules:
  - id: twist
    on: inbound
    when:
      textEquals: "x"
    actions:
      - type: rewrite
        text: ""
"#,
        );
        // 校验期就应拒绝空 text（validate_text 拒绝空字符串）
        let pack = std::fs::read_to_string(dir.join("rewriter/rules/rewrite.yaml")).unwrap();
        assert!(parse_and_validate(&pack).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod outbound_tests {
    use super::tests::{tmp_rules_dir as tmp_rules_dir_pub, write_pack as write_pack_pub};
    use super::*;
    use crate::types::message::{OutboundMessage, ParseMode, SendTextParams};

    #[tokio::test]
    async fn outbound_transform_rule_rewrites_params() {
        let dir = tmp_rules_dir_pub("outbound");
        write_pack_pub(
            &dir,
            "outbound-tag",
            "o.yaml",
            r#"
name: outbound-tag
version: 1.0.0
rulesSchemaVersion: 1
mode: transform
rules:
  - id: suffix
    on: outbound
    priority: 1
    when:
      textContainsAny: ["secret"]
    actions:
      - type: rewrite
        text: "[redacted]"
"#,
        );
        let engine = Arc::new(RulesEngine::new(&dir));
        let pipeline = Arc::new(MessagePipeline::new());
        let bus = Arc::new(EventBus::new());
        bus.set_pipeline(pipeline.clone());
        engine.attach(pipeline.clone(), bus.clone(), None);
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1, "{:?}", info.errors);

        let mut params = SendTextParams {
            chat_id: "c1".into(),
            message: OutboundMessage {
                text: "my secret value".into(),
                parse_mode: ParseMode::None,
            },
            reply_to: None,
            metadata: None,
        };
        pipeline
            .process_outbound("test", &mut params)
            .await
            .unwrap();
        assert_eq!(params.message.text, "[redacted]");
        let hits = engine.hits().recent(5);
        assert!(
            hits.iter()
                .any(|h| h.rule == "suffix" && h.direction == "outbound")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn outbound_media_caption_rewritten_by_rules() {
        let dir = tmp_rules_dir_pub("outbound-media");
        write_pack_pub(
            &dir,
            "media-tag",
            "m.yaml",
            r#"
name: media-tag
version: 1.0.0
rulesSchemaVersion: 1
mode: transform
rules:
  - id: censor
    on: outbound
    when:
      textContainsAny: ["secret"]
    actions:
      - type: rewrite
        text: "[redacted]"
"#,
        );
        let engine = Arc::new(RulesEngine::new(&dir));
        let pipeline = Arc::new(MessagePipeline::new());
        let bus = Arc::new(EventBus::new());
        bus.set_pipeline(pipeline.clone());
        engine.attach(pipeline.clone(), bus.clone(), None);
        assert_eq!(engine.load_now().packs.len(), 1);

        let mut media = serde_json::json!({
            "chat_id": "c1",
            "media": { "media_type": "image", "mime_type": "image/png" },
            "text": "my secret caption",
        });
        pipeline
            .process_outbound_value("test", &mut media)
            .await
            .unwrap();
        assert_eq!(media["text"], "[redacted]");
        let hits = engine.hits().recent(5);
        assert!(
            hits.iter()
                .any(|h| h.rule == "censor" && h.direction == "outbound")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn observe_receives_outbound_and_blocked_events() {
        let dir = tmp_rules_dir_pub("observe-b3");
        write_pack_pub(
            &dir,
            "audit",
            "audit.yaml",
            r#"
name: audit
version: 1.0.0
rulesSchemaVersion: 1
mode: observe
rules:
  - id: log-out
    on: outbound
    actions:
      - type: log
        message: "out {text}"
  - id: log-in
    on: inbound
    actions:
      - type: log
"#,
        );
        let engine = RulesEngine::new(&dir);
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1, "{:?}", info.errors);

        // 出站事件
        let out = GatewayEvent::new(
            event_types::MESSAGE_OUTBOUND,
            "test",
            serde_json::json!({"chat_id": "c1", "message": {"text": "hello", "parse_mode": "none"}}),
        );
        engine.run_observe(&out);
        // 阻断事件（payload 嵌套在 payload 字段）
        let blocked = GatewayEvent::new(
            event_types::MESSAGE_BLOCKED,
            "test",
            serde_json::json!({"reason": "x", "hook": "h", "payload": {"text": "bad", "chat_id": "c2"}}),
        );
        engine.run_observe(&blocked);
        let hits = engine.hits().recent(10);
        assert!(
            hits.iter()
                .any(|h| h.rule == "log-out" && h.direction == "outbound"),
            "{hits:?}"
        );
        assert!(
            hits.iter()
                .any(|h| h.rule == "log-in" && h.chat_id.as_deref() == Some("c2")),
            "{hits:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rule_pack_enabled_false_is_not_loaded() {
        let dir = std::env::temp_dir().join(format!("rules-enabled-{}", uuid::Uuid::new_v4()));
        let plugins_dir = dir.join("plugins");
        let pack = plugins_dir.join("gated");
        std::fs::create_dir_all(pack.join("rules")).unwrap();
        std::fs::write(
            pack.join("plugin.yaml"),
            "name: gated\nversion: 1.0.0\nkind: rules\nsdk_version: 1\nenabled: false\n",
        )
        .unwrap();
        std::fs::write(
            pack.join("rules/x.yaml"),
            "name: gated\nversion: 1.0.0\nrulesSchemaVersion: 1\nmode: observe\nrules:\n  - id: r1\n    actions:\n      - type: log\n",
        )
        .unwrap();
        let engine = RulesEngine::new(plugins_dir.join("rules"));
        let info = engine.load_now();
        assert!(
            info.packs.is_empty(),
            "disabled pack must not load: {:?}",
            info.packs
        );
        assert!(info.errors.is_empty(), "{:?}", info.errors);

        // 管理后台/CLI 启用后（回写 plugin.yaml enabled: true）重新加载
        std::fs::write(
            pack.join("plugin.yaml"),
            "name: gated\nversion: 1.0.0\nkind: rules\nsdk_version: 1\nenabled: true\n",
        )
        .unwrap();
        let info = engine.load_now();
        assert_eq!(info.packs.len(), 1, "{:?}", info.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
