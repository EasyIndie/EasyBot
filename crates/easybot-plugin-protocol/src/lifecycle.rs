//! 生命周期与消息收发的强类型 params/result（宿主与 SDK 共用）。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::message::ErrorKind;

/// `handshake` 的结果：插件自述。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandshakeResult {
    /// 插件实现的协议版本（单值；v1 风格，等价于区间 `[protocol, protocol]`）
    pub protocol: u32,
    /// 平台唯一标识（参与会话 key）。
    pub platform: String,
    /// 人类可读显示名。
    pub display_name: String,
    /// SDK 版本（信息字段）。
    pub sdk_version: u32,
    /// 能力声明（`CapabilityName` 的字符串形式）。
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 协议版本区间下界（v2 新增；旧插件不填 → 退化为 `[protocol, protocol]`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_min: Option<u32>,
    /// 协议版本区间上界（v2 新增）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_max: Option<u32>,
    /// 必需能力（v2 新增；缺失即拒绝加载）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_capabilities: Vec<String>,
    /// 可选能力（v2 新增；缺失可降级运行并记入协商结果）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional_capabilities: Vec<String>,
}

impl HandshakeResult {
    /// 插件声明的协议区间（缺省用 `protocol` 单值）
    pub fn protocol_range(&self) -> (u32, u32) {
        match (self.protocol_min, self.protocol_max) {
            (Some(min), Some(max)) => (min, max),
            (Some(min), None) => (min, self.protocol.max(min)),
            (None, Some(max)) => (self.protocol.min(max), max),
            (None, None) => (self.protocol, self.protocol),
        }
    }
}

/// 协议与能力协商结果（E2：可查询运行记录）
///
/// 保存宿主/插件各自的协议区间、最终协商版本、必需能力是否满足、可选能力的
/// 降级结果。宿主将其写入插件目录的握手缓存并供 API/UI 读取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NegotiationOutcome {
    /// 宿主支持的协议区间下界
    pub host_min: u32,
    /// 宿主支持的协议区间上界
    pub host_max: u32,
    /// 插件声明的协议区间下界
    pub plugin_min: u32,
    /// 插件声明的协议区间上界
    pub plugin_max: u32,
    /// 最终协商版本
    pub negotiated_protocol: u32,
    /// 宿主必需的能力（必须全部在插件已声明能力中出现）
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    /// 缺失的必需能力（非空 → 拒绝加载）
    #[serde(default)]
    pub missing_required: Vec<String>,
    /// 缺失的可选能力（降级运行，记入此列表）
    #[serde(default)]
    pub degraded_optional: Vec<String>,
}

impl NegotiationOutcome {
    /// 协商是否成功（协议有交集且必需能力全部满足）
    pub fn is_ok(&self) -> bool {
        self.missing_required.is_empty()
    }
}

/// 计算协议区间交集的最大版本（无交集 → `None`）
pub fn negotiate_protocol(
    host_min: u32,
    host_max: u32,
    plugin_min: u32,
    plugin_max: u32,
) -> Option<u32> {
    let lo = host_min.max(plugin_min);
    let hi = host_max.min(plugin_max);
    (lo <= hi).then_some(hi)
}

/// 插件实例身份（RFC-0002 多实例）。
///
/// 同一个插件可执行文件可被 spawn 为多个实例（每个 bot 一个进程）。
/// 插件应使用 `id` 作为任何**自有持久化命名空间**的前缀，并使用
/// `data_dir`（若提供）作为落盘目录，避免同一插件类型的多个实例互相覆盖状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceInfo {
    /// 路由身份（`bots.yaml` 的 `id`）；单实例部署下等于平台名。
    pub id: String,
    /// transport 类型（`handshake` 里自报的 platform）。
    pub platform: String,
    /// 该实例专属的可写目录（宿主已按 `bots.yaml` 的 `dataDir` 解析为绝对路径）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
}

/// `init` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitParams {
    /// 适配器配置（宿主 `AdapterConfig` 的序列化结果）。
    #[serde(default)]
    pub config: Value,
    /// 插件数据目录（宿主根据 `--dir` / `EASYBOT_HOME` 解析；供插件持久化凭据）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// 实例身份（多实例必需；旧宿主不发送 → `None`，插件应回退为单实例行为）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<InstanceInfo>,
}

/// `connect` 的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectOutcome {
    /// 是否成功。
    pub ok: bool,
    /// 失败原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 失败分类（宿主健康监测据此决定重试或停用）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<ErrorKind>,
}

impl ConnectOutcome {
    /// 成功。
    pub fn ok() -> Self {
        Self {
            ok: true,
            error: None,
            error_kind: None,
        }
    }

    /// 失败。
    pub fn failed(error: impl Into<String>, error_kind: Option<ErrorKind>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            error_kind,
        }
    }
}

/// `send` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendParams {
    /// 目标会话。
    pub chat_id: String,
    /// 文本内容。
    pub text: String,
    /// 解析模式（`markdown` / `html`，可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// 被回复消息 id（可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// `send` / 媒体发送的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendOutcome {
    /// 是否成功。
    pub success: bool,
    /// 平台消息 id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// 失败原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl SendOutcome {
    /// 成功。
    pub fn ok(message_id: Option<String>) -> Self {
        Self {
            success: true,
            message_id,
            error: None,
        }
    }

    /// 失败。
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            success: false,
            message_id: None,
            error: Some(error.into()),
        }
    }
}

/// `send_media` 的参数。
///
/// 决策 D1=A：媒体**不内联**，宿主先把字节写入专用临时目录，这里只传路径；
/// 插件读取该路径后负责在成功后清理（或由宿主统一回收）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendMediaParams {
    /// 目标会话。
    pub chat_id: String,
    /// 本地文件路径（宿主创建的临时文件）。
    pub path: String,
    /// 媒体类型（`image` / `video` / `audio` / `document` / `sticker` / `animation`）。
    pub media_type: String,
    /// 文件名（可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// 附文（可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// 被回复消息 id（可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// `retry_transport` 的结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryTransportOutcome {
    /// 插件是否自行完成了轻量重启（`false` = 宿主应回退到完整 stop+start）。
    pub handled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip<T>(value: &T) -> T
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        let line = serde_json::to_string(value).unwrap();
        serde_json::from_str::<T>(&line).unwrap()
    }

    #[test]
    fn handshake_roundtrip() {
        let hs = HandshakeResult {
            protocol: 2,
            platform: "ipc-mock".into(),
            display_name: "IPC Mock".into(),
            sdk_version: 1,
            capabilities: vec!["messages.send".into()],
            protocol_min: Some(1),
            protocol_max: Some(2),
            required_capabilities: vec!["messages.send".into()],
            optional_capabilities: vec![],
        };
        assert_eq!(roundtrip(&hs), hs);
        assert_eq!(hs.protocol_range(), (1, 2));
    }

    #[test]
    fn protocol_range_negative_uses_equality() {
        let mut hs: HandshakeResult = serde_json::from_str(
            r#"{"protocol":1,"platform":"p","display_name":"d","sdk_version":1}"#,
        )
        .unwrap();
        assert_eq!(hs.protocol_range(), (1, 1));
        hs.protocol_min = Some(1);
        hs.protocol_max = None;
        assert_eq!(hs.protocol_range(), (1, 1));
        hs.protocol = 2;
        assert_eq!(hs.protocol_range(), (1, 2));
    }

    #[test]
    fn protocol_negotiation_picks_highest_common() {
        assert_eq!(negotiate_protocol(1, 2, 1, 1), Some(1));
        assert_eq!(negotiate_protocol(1, 2, 1, 2), Some(2));
        assert_eq!(negotiate_protocol(1, 2, 2, 3), Some(2));
        assert_eq!(negotiate_protocol(1, 2, 3, 3), None);
        assert_eq!(negotiate_protocol(1, 2, 1, 0), None);
    }

    #[test]
    fn handshake_defaults_capabilities_when_missing() {
        let hs: HandshakeResult = serde_json::from_str(
            r#"{"protocol":1,"platform":"p","display_name":"d","sdk_version":1}"#,
        )
        .unwrap();
        assert!(hs.capabilities.is_empty());
    }

    #[test]
    fn init_params_omits_home_when_none() {
        let p = InitParams {
            config: serde_json::json!({"enabled": true}),
            home: None,
            instance: None,
        };
        let line = serde_json::to_string(&p).unwrap();
        assert!(!line.contains("home"), "None 字段不应序列化: {line}");
        assert!(!line.contains("instance"), "None 字段不应序列化: {line}");
        assert_eq!(roundtrip(&p), p);
    }

    #[test]
    fn connect_outcome_variants() {
        assert!(roundtrip(&ConnectOutcome::ok()).ok);
        let f = ConnectOutcome::failed("nope", Some(ErrorKind::Permanent));
        let line = serde_json::to_string(&f).unwrap();
        assert!(line.contains("\"permanent\""));
        assert_eq!(roundtrip(&f), f);
    }

    #[test]
    fn send_params_and_outcome_roundtrip() {
        let p = SendParams {
            chat_id: "c1".into(),
            text: "hi".into(),
            parse_mode: Some("markdown".into()),
            reply_to: None,
        };
        assert_eq!(roundtrip(&p), p);

        let ok = SendOutcome::ok(Some("m1".into()));
        assert_eq!(roundtrip(&ok), ok);
        let failed = SendOutcome::failed("boom");
        assert_eq!(roundtrip(&failed), failed);
    }

    #[test]
    fn send_media_params_carries_path_not_bytes() {
        let p = SendMediaParams {
            chat_id: "c1".into(),
            path: "/tmp/easybot-media/abc.png".into(),
            media_type: "image".into(),
            filename: Some("abc.png".into()),
            caption: None,
            reply_to: None,
        };
        let line = serde_json::to_string(&p).unwrap();
        assert!(line.contains("/tmp/easybot-media/abc.png"));
        assert!(!line.contains("base64"), "D1=A：媒体不得内联 base64");
        assert_eq!(roundtrip(&p), p);
    }

    #[test]
    fn retry_transport_roundtrip() {
        assert_eq!(
            roundtrip(&RetryTransportOutcome { handled: true }),
            RetryTransportOutcome { handled: true }
        );
    }
}
