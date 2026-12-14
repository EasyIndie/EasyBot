//! Rules 声明式 DSL Schema（E8 / #268，Phase 2 契约）
//!
//! **受限 DSL**（不做任意 YAML 表达式求值）；7 项约束（见
//! `docs/other/plugin-ecosystem-plan-v4.2.md` §6）：
//! 触发条件与匹配范围 / 优先级与执行顺序 / 动作类型与白名单参数 / 冲突处理 /
//! 循环与递归限制 / 超时与预算 / 命中记录与调试。
//!
//! 规则包目录：`{plugins_dir}/rules/<pack>/{plugin.yaml, rules/*.yaml}`。
//! 每个 YAML 文件是一个 [`RulesPack`]；`mode` 决定该包作为
//! Guard / Transform / Observe 哪一类执行模型（三类执行模型独立，不互相嵌套）。

use serde::{Deserialize, Serialize};

/// 当前 Rules schema 版本
pub const RULES_SCHEMA_VERSION: u32 = 1;

/// 单包最大规则数
pub const MAX_RULES_PER_PACK: usize = 500;
/// 单规则最大动作数
pub const MAX_ACTIONS_PER_RULE: usize = 8;
/// 优先级范围
pub const PRIORITY_MIN: i32 = -1000;
/// 优先级范围
pub const PRIORITY_MAX: i32 = 1000;
/// 预算下限（毫秒）
pub const BUDGET_MS_MIN: u64 = 1;
/// 预算上限（毫秒，与管线宿主上限一致）
pub const BUDGET_MS_MAX: u64 = 2000;

/// 规则包执行模式（三类执行模型）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PackMode {
    /// 守卫：可阻断（有界等待；失败策略由 `failPolicy` + 宿主授权决定）
    Guard,
    /// 改写：串行改写消息，失败不丢消息
    #[default]
    Transform,
    /// 观察：纯异步，不影响主流程
    Observe,
}

/// 失败策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FailPolicy {
    /// 失败放行（默认）
    #[default]
    Open,
    /// 失败阻断（**仅 Guard 模式允许**；且须宿主授权：官方/受信任发布者）
    Closed,
}

/// 消息方向（触发范围）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RuleDirection {
    /// 入站
    #[default]
    Inbound,
    /// 出站
    Outbound,
}

/// 规则包（一个 `rules/*.yaml` 文件）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RulesPack {
    /// 规则包名（`[a-z0-9-_]{1,64}`）
    pub name: String,
    /// 版本（semver）
    pub version: String,
    /// Rules schema 版本（必须为 [`RULES_SCHEMA_VERSION`]）
    #[serde(default = "default_schema_version")]
    pub rules_schema_version: u32,
    /// 执行模式
    #[serde(default)]
    pub mode: PackMode,
    /// 失败策略
    #[serde(default)]
    pub fail_policy: FailPolicy,
    /// 单条消息预算（毫秒；缺省用管线默认）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_ms: Option<u64>,
    /// 发布者（`failPolicy: closed` 授权判断用；官方/受信任发布者才授权）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// 规则列表（扁平，不允许嵌套 → 无递归）
    pub rules: Vec<Rule>,
}

fn default_schema_version() -> u32 {
    RULES_SCHEMA_VERSION
}

/// 单条规则
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    /// 规则 id（包内唯一，`[a-z0-9-_]{1,64}`）
    pub id: String,
    /// 描述（调试/命中日志用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 匹配方向（默认入站）
    #[serde(default)]
    pub on: RuleDirection,
    /// 优先级（小者先执行；同级按声明顺序）
    #[serde(default)]
    pub priority: i32,
    /// 匹配条件（全部 AND；空 = 匹配该方向全部消息）
    #[serde(default)]
    pub when: MatchCondition,
    /// 动作列表（顺序执行；`mode` 决定允许的动作白名单）
    pub actions: Vec<Action>,
}

/// 匹配条件（全部 AND；Vec 为空表示不约束）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchCondition {
    /// 仅匹配这些 chat_type（`private` / `group` / `channel` / `thread`）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat_types: Vec<String>,
    /// 仅匹配这些 chat_id
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat_ids: Vec<String>,
    /// 仅匹配这些 bot_id
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_ids: Vec<String>,
    /// 仅匹配这些 sender_id
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sender_ids: Vec<String>,
    /// 仅匹配这些 msg_type（`text` / `image` / ...）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub msg_types: Vec<String>,
    /// 文本包含任一关键词
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_contains_any: Vec<String>,
    /// 文本完全等于
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_equals: Option<String>,
    /// 文本以某前缀开头（命令别名/命令触发用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_prefix: Option<String>,
}

/// 动作（`type` 标签 + 白名单参数）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// 阻断消息（仅 `guard` 模式允许）
    Block {
        /// 阻断原因
        reason: String,
    },
    /// 改写文本（仅 `transform` 模式）（支持 `{text}` / `{sender_id}` / `{chat_id}` 占位符）
    Rewrite {
        /// 新文本（模板）
        text: String,
    },
    /// 设置 metadata 键（仅 `transform` 模式）
    SetMetadata {
        /// 键
        key: String,
        /// 值
        value: serde_json::Value,
    },
    /// 给消息打标签（仅 `transform` 模式；写入 `metadata.tags`）
    Tag {
        /// 标签名
        name: String,
    },
    /// 发送回复消息（仅 `transform` 模式、仅入站规则；经 `AdapterManager::send_message`）
    Reply {
        /// 回复文本（模板）
        text: String,
    },
    /// 记录命中日志（仅 `observe` 模式）
    Log {
        /// 日志文本（模板；缺省记录摘要）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}

impl Action {
    /// 动作类型名（命中日志/UI 用）
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Block { .. } => "block",
            Action::Rewrite { .. } => "rewrite",
            Action::SetMetadata { .. } => "set_metadata",
            Action::Tag { .. } => "tag",
            Action::Reply { .. } => "reply",
            Action::Log { .. } => "log",
        }
    }
}
