//! 插件能力三轴证据模型（E1 / #261）
//!
//! 冻结语义（`docs/other/plugin-ecosystem-plan-v4.2.md` §3.3）：
//!
//! - **声明**（`declared`）属于插件发布元数据（握手 `capabilities`）；
//! - **Conformance 证据** 是**独立产物**（`conformance.json`），可以是
//!   `official`（可验证测试记录/可信 CI）或 `author`（作者自测，**不作为官方通过**）；
//! - **Runtime 验证** 是宿主本地运行记录（`.evidence.json`），**绑定实际运行环境**
//!   （插件版本 + 文件摘要、宿主版本及兼容范围、OS/架构、实际授权权限、探测器版本）。
//!
//! 三轴**独立存储**，由 Host/Marketplace 聚合展示；**不合并成单一布尔**。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::types::adapter::CapabilityName;

/// 能力证据模型版本（探测/记录格式变更时递增）
pub const CAPABILITY_MODEL_VERSION: &str = "1";

/// 协议/能力协商结果（重导出，供 API/UI 使用）
pub use easybot_plugin_protocol::NegotiationOutcome;

/// 能力规范名（小写下划线和别名解析见 [`parse_capability`]）
pub fn capability_key(name: &CapabilityName) -> &'static str {
    match name {
        CapabilityName::Text => "text",
        CapabilityName::Image => "image",
        CapabilityName::Audio => "audio",
        CapabilityName::Video => "video",
        CapabilityName::Document => "document",
        CapabilityName::Interactive => "interactive",
        CapabilityName::Streaming => "streaming",
        CapabilityName::Voice => "voice",
        CapabilityName::Markdown => "markdown",
        CapabilityName::Html => "html",
        CapabilityName::CodeBlock => "code_block",
        CapabilityName::Thread => "thread",
        CapabilityName::Topic => "topic",
        CapabilityName::Group => "group",
        CapabilityName::ChatList => "chat_list",
        CapabilityName::MessageEdit => "message_edit",
        CapabilityName::MessageDelete => "message_delete",
        CapabilityName::TypingIndicator => "typing_indicator",
    }
}

/// 解析能力字符串 → [`CapabilityName`]
///
/// 接受：规范小写名（`message_edit`）、serde 变体名（`MessageEdit`）、
/// 以及协议文档中的点号别名（`messages.send` / `message.send` → `Text`）。
/// 未知名称返回 `None`（调用方记录为"未识别能力"，不视为已验证）。
pub fn parse_capability(raw: &str) -> Option<CapabilityName> {
    let key = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    let alias = key.replace('.', "_");
    match alias.as_str() {
        "text" | "messages_send" | "message_send" => Some(CapabilityName::Text),
        "image" | "media_image" => Some(CapabilityName::Image),
        "audio" => Some(CapabilityName::Audio),
        "video" => Some(CapabilityName::Video),
        "document" | "file" | "media_document" => Some(CapabilityName::Document),
        "interactive" | "keyboard" => Some(CapabilityName::Interactive),
        "streaming" => Some(CapabilityName::Streaming),
        "voice" => Some(CapabilityName::Voice),
        "markdown" => Some(CapabilityName::Markdown),
        "html" => Some(CapabilityName::Html),
        "codeblock" | "code_block" => Some(CapabilityName::CodeBlock),
        "thread" => Some(CapabilityName::Thread),
        "topic" => Some(CapabilityName::Topic),
        "group" => Some(CapabilityName::Group),
        "chatlist" | "chat_list" => Some(CapabilityName::ChatList),
        "messageedit" | "message_edit" => Some(CapabilityName::MessageEdit),
        "messagedelete" | "message_delete" => Some(CapabilityName::MessageDelete),
        "typingindicator" | "typing_indicator" => Some(CapabilityName::TypingIndicator),
        _ => None,
    }
}

/// 从能力字符串列表中抽取已识别的能力（去重、保序），同时返回未识别字符串
pub fn parse_capabilities(raw: &[String]) -> (Vec<CapabilityName>, Vec<String>) {
    let mut known: Vec<CapabilityName> = Vec::new();
    let mut unknown = Vec::new();
    for item in raw {
        match parse_capability(item) {
            Some(c) => {
                if !known.contains(&c) {
                    known.push(c);
                }
            }
            None => unknown.push(item.clone()),
        }
    }
    (known, unknown)
}

/// 把已识别能力转成 [`crate::types::adapter::Capability`] 列表（默认 supported=true）
pub fn to_capability_list(names: &[CapabilityName]) -> Vec<crate::types::adapter::Capability> {
    names
        .iter()
        .map(|n| crate::types::adapter::Capability {
            name: n.clone(),
            supported: true,
            limits: None,
        })
        .collect()
}

/// Conformance 测试结论（单能力）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConformanceStatus {
    /// 通过
    Passed,
    /// 失败
    Failed,
    /// 未测试
    #[default]
    Untested,
}

/// Conformance 证据来源分级
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConformanceSource {
    /// 官方/可信 CI 的可验证测试记录（唯一允许展示"Conformance 通过"的来源）
    Official,
    /// 作者自测（仅供参考）
    Author,
    /// 无证据
    #[default]
    None,
}

/// 宿主运行时探测结论（单能力）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeStatus {
    /// 运行时验证通过
    Verified,
    /// 运行时探测失败
    Failed,
    /// 未探测
    #[default]
    Unknown,
}

/// 按能力维度的三轴证据（聚合展示用）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityEvidence {
    /// 能力规范名
    pub name: String,
    /// 插件声明（握手）
    pub declared: bool,
    /// Conformance 结论
    pub conformance: ConformanceStatus,
    /// Conformance 证据来源
    pub conformance_source: ConformanceSource,
    /// Runtime 结论
    pub runtime: RuntimeStatus,
    /// Runtime 证据时间（epoch 毫秒）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_verified_at: Option<i64>,
}

/// 单个能力的 conformance 结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConformanceResult {
    /// 能力名（`parse_capability` 可解析的任意形式）
    pub capability: String,
    /// 结论
    pub status: ConformanceStatus,
}

/// Conformance 证据文档（独立产物 `conformance.json`）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConformanceEvidenceDoc {
    /// 文档 schema 版本
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    /// 插件名
    pub plugin: String,
    /// 插件版本（证据只对该版本有效）
    pub version: String,
    /// conformance 版本（证据只对该版本有效）
    #[serde(rename = "conformanceVersion")]
    pub conformance_version: String,
    /// 证据来源
    pub source: ConformanceSource,
    /// 按能力的结果
    #[serde(default)]
    pub results: Vec<ConformanceResult>,
}

/// 单个能力的 runtime 验证结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeResult {
    /// 能力名（`parse_capability` 可解析的任意形式）
    pub capability: String,
    /// 结论
    pub status: RuntimeStatus,
}

/// Runtime 验证记录（宿主本地；绑定实际运行环境）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeEvidenceRecord {
    /// 插件名
    pub plugin: String,
    /// 插件版本
    #[serde(rename = "pluginVersion")]
    pub plugin_version: String,
    /// 插件可执行文件摘要（SHA256 十六进制）——同版本不同文件不得复用
    #[serde(rename = "pluginDigest", default)]
    pub plugin_digest: String,
    /// 宿主版本（兼容范围按 major.minor 复用）
    #[serde(rename = "hostVersion")]
    pub host_version: String,
    /// 操作系统
    pub os: String,
    /// CPU 架构
    pub arch: String,
    /// 实际授予的权限集合（排序后比较）
    #[serde(default)]
    pub permissions: Vec<String>,
    /// 能力探测器版本
    #[serde(rename = "probeVersion")]
    pub probe_version: String,
    /// 验证时间（epoch 毫秒）
    #[serde(rename = "verifiedAt")]
    pub verified_at: i64,
    /// 按能力的结果
    #[serde(default)]
    pub results: Vec<RuntimeResult>,
}

/// Runtime 证据存储（`{plugins_dir}/.evidence.json`）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeEvidenceDoc {
    /// 文档 schema 版本
    #[serde(rename = "schemaVersion", default = "one")]
    pub schema_version: u32,
    /// 记录
    #[serde(default)]
    pub records: Vec<RuntimeEvidenceRecord>,
}

fn one() -> u32 {
    1
}

/// 运行时环境标识（用于证据绑定与复用判断）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeEnv {
    /// 宿主版本
    pub host_version: String,
    /// OS
    pub os: String,
    /// 架构
    pub arch: String,
    /// 实际授予权限（排序）
    pub permissions: Vec<String>,
    /// 能力探测器版本
    pub probe_version: String,
}

impl RuntimeEnv {
    /// 当前进程环境
    pub fn current(permissions: Vec<String>) -> Self {
        let mut permissions = permissions;
        permissions.sort();
        Self {
            host_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            permissions,
            probe_version: CAPABILITY_MODEL_VERSION.to_string(),
        }
    }
}

/// 宿主版本兼容范围：忽略 patch（`0.0.52` 与 `0.0.53` 复用证据，`0.1.0` 不复用）
fn host_compatible(a: &str, b: &str) -> bool {
    fn major_minor(v: &str) -> (u64, u64) {
        let mut it = v.split('.');
        let major = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let minor = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        (major, minor)
    }
    major_minor(a) == major_minor(b)
}

impl RuntimeEvidenceRecord {
    /// 该记录是否可用于当前环境（版本/摘要/OS/架构/权限/探测器 + 宿主兼容范围）
    pub fn usable_for(&self, plugin_digest: &str, env: &RuntimeEnv) -> bool {
        self.plugin_digest == plugin_digest
            && host_compatible(&self.host_version, &env.host_version)
            && self.os == env.os
            && self.arch == env.arch
            && self.permissions == env.permissions
            && self.probe_version == env.probe_version
    }
}

/// 读取插件目录的 conformance 证据（缺失/损坏 → `None`）
pub fn load_conformance_evidence(plugin_dir: &Path) -> Option<ConformanceEvidenceDoc> {
    let text = std::fs::read_to_string(plugin_dir.join("conformance.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// 证据存储路径
pub fn evidence_store_path(plugins_dir: &Path) -> PathBuf {
    plugins_dir.join(".evidence.json")
}

/// 读取 runtime 证据存储（缺失/损坏 → 空）
pub fn load_runtime_evidence(plugins_dir: &Path) -> RuntimeEvidenceDoc {
    std::fs::read_to_string(evidence_store_path(plugins_dir))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// 写入 runtime 证据（原子写）
pub fn save_runtime_evidence(plugins_dir: &Path, doc: &RuntimeEvidenceDoc) -> std::io::Result<()> {
    let path = evidence_store_path(plugins_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".into());
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

/// 查找可用于当前环境的 runtime 记录
pub fn find_runtime_record<'a>(
    doc: &'a RuntimeEvidenceDoc,
    plugin: &str,
    plugin_version: &str,
    plugin_digest: &str,
    env: &RuntimeEnv,
) -> Option<&'a RuntimeEvidenceRecord> {
    doc.records.iter().find(|r| {
        r.plugin == plugin && r.plugin_version == plugin_version && r.usable_for(plugin_digest, env)
    })
}

/// 写入/替换一条 runtime 记录（同键替换，保留其他记录）
pub fn upsert_runtime_record(doc: &mut RuntimeEvidenceDoc, record: RuntimeEvidenceRecord) {
    doc.records.retain(|r| {
        !(r.plugin == record.plugin
            && r.plugin_version == record.plugin_version
            && r.plugin_digest == record.plugin_digest
            && r.os == record.os
            && r.arch == record.arch
            && r.permissions == record.permissions
            && r.probe_version == record.probe_version)
    });
    doc.records.push(record);
    // 有界：仅保留最近 256 条
    if doc.records.len() > 256 {
        let cut = doc.records.len() - 256;
        doc.records.drain(0..cut);
    }
}

/// 聚合三轴证据（按能力维度；未声明能力也会出现在结果里以展示失败/未测）
pub fn merge_capability_evidence(
    declared: &[String],
    conformance: Option<&ConformanceEvidenceDoc>,
    runtime: Option<&RuntimeEvidenceRecord>,
) -> Vec<CapabilityEvidence> {
    let (declared_names, unknown) = parse_capabilities(declared);

    // 收集所有出现过的能力名（声明 / conformance / runtime）
    let mut order: Vec<String> = Vec::new();
    let push = |k: String, order: &mut Vec<String>| {
        if !order.contains(&k) {
            order.push(k);
        }
    };
    for c in &declared_names {
        push(capability_key(c).to_string(), &mut order);
    }
    for u in &unknown {
        push(u.to_ascii_lowercase(), &mut order);
    }
    if let Some(doc) = conformance {
        for r in &doc.results {
            if let Some(c) = parse_capability(&r.capability) {
                push(capability_key(&c).to_string(), &mut order);
            } else {
                push(r.capability.to_ascii_lowercase(), &mut order);
            }
        }
    }
    if let Some(rec) = runtime {
        for r in &rec.results {
            if let Some(c) = parse_capability(&r.capability) {
                push(capability_key(&c).to_string(), &mut order);
            } else {
                push(r.capability.to_ascii_lowercase(), &mut order);
            }
        }
    }

    let conf_map: HashMap<String, ConformanceStatus> = conformance
        .map(|doc| {
            doc.results
                .iter()
                .map(|r| {
                    let key = parse_capability(&r.capability)
                        .map(|c| capability_key(&c).to_string())
                        .unwrap_or_else(|| r.capability.to_ascii_lowercase());
                    (key, r.status)
                })
                .collect()
        })
        .unwrap_or_default();
    let runtime_map: HashMap<String, RuntimeStatus> = runtime
        .map(|rec| {
            rec.results
                .iter()
                .map(|r| {
                    let key = parse_capability(&r.capability)
                        .map(|c| capability_key(&c).to_string())
                        .unwrap_or_else(|| r.capability.to_ascii_lowercase());
                    (key, r.status)
                })
                .collect()
        })
        .unwrap_or_default();

    let declared_keys: Vec<String> = declared_names
        .iter()
        .map(|c| capability_key(c).to_string())
        .chain(unknown.iter().map(|u| u.to_ascii_lowercase()))
        .collect();

    order
        .into_iter()
        .map(|key| CapabilityEvidence {
            declared: declared_keys.contains(&key),
            conformance: conf_map.get(&key).copied().unwrap_or_default(),
            conformance_source: conformance.map(|d| d.source).unwrap_or_default(),
            runtime: runtime_map.get(&key).copied().unwrap_or_default(),
            runtime_verified_at: runtime.map(|r| r.verified_at),
            name: key,
        })
        .collect()
}

/// 握手缓存（插件目录 `.handshake.json`）：列表/UI **无需 spawn 进程**即可展示能力与协商结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandshakeCache {
    /// 缓存 schema 版本
    #[serde(rename = "schemaVersion", default = "one")]
    pub schema_version: u32,
    /// 插件名（manifest name）
    pub plugin: String,
    /// 握手自述的平台名
    pub platform: String,
    /// 显示名
    #[serde(rename = "displayName")]
    pub display_name: String,
    /// 声明能力（原始字符串）
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 必需能力
    #[serde(rename = "requiredCapabilities", default)]
    pub required_capabilities: Vec<String>,
    /// 可选能力
    #[serde(rename = "optionalCapabilities", default)]
    pub optional_capabilities: Vec<String>,
    /// 协商结果
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negotiation: Option<NegotiationOutcome>,
    /// 缓存时间（epoch 毫秒）
    #[serde(rename = "cachedAt")]
    pub cached_at: i64,
}

impl HandshakeCache {
    /// 从插件目录读取
    pub fn load(plugin_dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(plugin_dir.join(".handshake.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// 写入插件目录（原子写）
    pub fn save(&self, plugin_dir: &Path) -> std::io::Result<()> {
        let path = plugin_dir.join(".handshake.json");
        let text = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        let tmp = plugin_dir.join(".handshake.json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_capability_accepts_aliases_and_variants() {
        assert_eq!(
            parse_capability("message_edit"),
            Some(CapabilityName::MessageEdit)
        );
        assert_eq!(
            parse_capability("MessageEdit"),
            Some(CapabilityName::MessageEdit)
        );
        assert_eq!(
            parse_capability("MESSAGE-DELETE"),
            Some(CapabilityName::MessageDelete)
        );
        assert_eq!(
            parse_capability("messages.send"),
            Some(CapabilityName::Text)
        );
        assert_eq!(
            parse_capability("typing_indicator"),
            Some(CapabilityName::TypingIndicator)
        );
        assert_eq!(parse_capability("nonsense"), None);
    }

    #[test]
    fn parse_capabilities_dedups_and_reports_unknown() {
        let (known, unknown) = parse_capabilities(&[
            "message_edit".into(),
            "MessageEdit".into(),
            "weird_cap".into(),
        ]);
        assert_eq!(known, vec![CapabilityName::MessageEdit]);
        assert_eq!(unknown, vec!["weird_cap".to_string()]);
    }

    #[test]
    fn evidence_merges_three_axes_per_capability() {
        let declared = vec!["message_edit".to_string(), "text".to_string()];
        let conf = ConformanceEvidenceDoc {
            schema_version: 1,
            plugin: "p".into(),
            version: "1.2.0".into(),
            conformance_version: "1".into(),
            source: ConformanceSource::Official,
            results: vec![
                ConformanceResult {
                    capability: "message_edit".into(),
                    status: ConformanceStatus::Passed,
                },
                ConformanceResult {
                    capability: "text".into(),
                    status: ConformanceStatus::Passed,
                },
            ],
        };
        let runtime = RuntimeEvidenceRecord {
            plugin: "p".into(),
            plugin_version: "1.2.0".into(),
            plugin_digest: "abc".into(),
            host_version: "0.0.52".into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            permissions: vec!["network".into()],
            probe_version: CAPABILITY_MODEL_VERSION.into(),
            verified_at: 1,
            results: vec![
                RuntimeResult {
                    capability: "text".into(),
                    status: RuntimeStatus::Verified,
                },
                RuntimeResult {
                    capability: "message_edit".into(),
                    status: RuntimeStatus::Failed,
                },
            ],
        };
        let merged = merge_capability_evidence(&declared, Some(&conf), Some(&runtime));
        let edit = merged.iter().find(|e| e.name == "message_edit").unwrap();
        assert!(edit.declared);
        assert_eq!(edit.conformance, ConformanceStatus::Passed);
        assert_eq!(edit.conformance_source, ConformanceSource::Official);
        assert_eq!(edit.runtime, RuntimeStatus::Failed);
        let text = merged.iter().find(|e| e.name == "text").unwrap();
        assert_eq!(text.runtime, RuntimeStatus::Verified);
    }

    #[test]
    fn runtime_record_binds_to_env_and_digest() {
        let env = RuntimeEnv::current(vec!["network".into()]);
        let rec = RuntimeEvidenceRecord {
            plugin: "p".into(),
            plugin_version: "1.0.0".into(),
            plugin_digest: "deadbeef".into(),
            host_version: "0.0.52".into(),
            os: env.os.clone(),
            arch: env.arch.clone(),
            permissions: env.permissions.clone(),
            probe_version: env.probe_version.clone(),
            verified_at: 42,
            results: vec![],
        };
        assert!(rec.usable_for("deadbeef", &env));
        // 同版本号不同文件摘要 → 不得复用
        assert!(!rec.usable_for("otherdigest", &env));
        // 权限集合变化 → 不复用
        let env2 = RuntimeEnv::current(vec![]);
        assert!(!rec.usable_for("deadbeef", &env2));
        // 宿主 patch 变化 → 仍可复用（兼容范围）
        let mut rec2 = rec.clone();
        rec2.host_version = "0.0.53".into();
        assert!(rec2.usable_for("deadbeef", &env));
        // 宿主 minor 变化 → 不复用
        rec2.host_version = "0.2.0".into();
        assert!(!rec2.usable_for("deadbeef", &env));
    }

    #[test]
    fn evidence_store_roundtrip_and_upsert() {
        let dir = std::env::temp_dir().join(format!("eb-evidence-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut doc = RuntimeEvidenceDoc::default();
        let rec = RuntimeEvidenceRecord {
            plugin: "p".into(),
            plugin_version: "1.0.0".into(),
            plugin_digest: "d".into(),
            host_version: "0.0.52".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            permissions: vec![],
            probe_version: "1".into(),
            verified_at: 7,
            results: vec![],
        };
        upsert_runtime_record(&mut doc, rec.clone());
        upsert_runtime_record(
            &mut doc,
            RuntimeEvidenceRecord {
                verified_at: 8,
                ..rec
            },
        );
        assert_eq!(doc.records.len(), 1);
        assert_eq!(doc.records[0].verified_at, 8);
        save_runtime_evidence(&dir, &doc).unwrap();
        let loaded = load_runtime_evidence(&dir);
        assert_eq!(loaded.records.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
