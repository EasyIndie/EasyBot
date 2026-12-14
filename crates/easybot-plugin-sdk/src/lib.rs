//! # EasyBot 插件 SDK
//!
//! 编写 EasyBot **进程外插件**（独立可执行文件）所需的一切。
//!
//! ## 最小示例
//!
//! ```ignore
//! use easybot_plugin_sdk::prelude::*;
//!
//! #[derive(Default)]
//! struct MyAdapter;
//!
//! #[easybot_plugin_sdk::async_trait]
//! impl PlatformAdapter for MyAdapter {
//!     fn platform_name(&self) -> &str { "my-platform" }
//!     // ... 其余 trait 方法
//! }
//!
//! easybot_plugin_sdk::run_plugin!(MyAdapter, MyAdapter::default);
//! ```
//!
//! ## 运行方式
//!
//! 宿主把插件作为**子进程**启动，双方通过 stdin/stdout 逐行 JSON 协议
//! （`easybot-plugin-protocol`）通信：
//! `handshake → init → connect → send/事件回传 → shutdown`。
//!
//! 相比旧式 cdylib（`dlopen`）方式：插件崩溃不会拖垮宿主（进程隔离），
//! 且**静态链接的宿主也能加载插件**（静态二进制没有动态加载器，
//! 无法 `dlopen`）。
//!
//! ## 测试
//!
//! 依赖 `easybot-plugin-sdk = { features = ["testing"] }` 后可用：
//!
//! - `testing::PluginTestHost`——内存宿主（快，不启进程）；
//! - `testing::ProcessPluginTestHost`——进程外宿主（真实 stdio 协议）。
//!
//! 导出第三方适配器开发者需要的核心类型、trait 和运行时宏。
//! 插件开发者只需依赖此 crate 并调用 [`run_plugin!`] 即可。

// FFI 模块需要 unsafe（no_mangle, extern "C" 等），豁免 workspace lint

/// SDK 兼容性版本（**SDK Compatibility Version**，写入清单 `sdk_version`）。
///
/// 职责：记录插件用哪个 SDK 构建、安装期兼容范围校验、问题定位；
/// **不参与 IPC 运行时协商**（运行时只协商协议版本区间与能力）。
pub const SDK_COMPATIBILITY_VERSION: u32 = 1;

/// 旧名（v1）——保留为别名，语义等同于 [`SDK_COMPATIBILITY_VERSION`]。
pub const EASYBOT_PLUGIN_ABI_VERSION: u32 = SDK_COMPATIBILITY_VERSION;

// 进程外插件服务端运行时（`run_plugin!`）
pub mod runner;

/// 以**进程外插件**形式启动适配器（推荐方式）。
///
/// 插件 `main.rs` 只需：
/// ```ignore
/// fn main() { easybot_plugin_sdk::run_plugin!(MyAdapter, MyAdapter::new); }
/// ```
///
/// （旧式 `declare_plugin!` 的 cdylib 形态已废弃：Linux 静态宿主无法 dlopen。）
#[macro_export]
macro_rules! run_plugin {
    ($ty:ty, $ctor:expr) => {
        fn main() {
            let adapter: $ty = $ctor();
            $crate::runner::run_plugin(adapter);
        }
    };
}

// 测试宿主：`easybot-plugin-sdk = { ..., features = ["testing"] }` 时可用
#[cfg(feature = "testing")]
pub mod testing;

// 重新导出核心类型
pub use easybot_core::bus::EventBus;
pub use easybot_core::types::adapter::{
    AdapterConfig, AdapterRuntimeConfig, AdapterState, AdapterStatusSummary, BotInfo, Capability,
    CapabilityLimits, CapabilityName, ConnectErrorKind, ConnectResult, HealthReport, HealthStatus,
    InitResult, PlatformAdapter,
};
pub use easybot_core::types::event::{GatewayEvent, event_types};

pub use easybot_core::types::message::{
    CallbackEvent, ChatFilter, ChatInfo, ChatType, DeleteResult, EditMessageParams, EditResult,
    InboundMessage, MediaAttachment, MediaType, MentionInfo, MessageSender, MessageType,
    OutboundMessage, ParseMode, SendInteractiveParams, SendMediaParams, SendResult, SendTextParams,
    SenderRole,
};

pub use easybot_core::types::error::GatewayError;
pub use easybot_core::types::session::SessionSource;

pub use easybot_plugin_protocol::InstanceInfo;

/// 宿主在 `init` 时注入的实例身份（每个 bot 一个插件进程）。
///
/// 只有多实例部署（`bots.yaml` 中同一 platform 有多条）时才需要关心它；
/// 单实例部署下宿主仍会注入（`id == platform`）。
static INSTANCE: std::sync::OnceLock<InstanceInfo> = std::sync::OnceLock::new();

/// 本进程所属 bot 实例的路由身份（`bots.yaml` 的 `id`）。
///
/// 回退顺序：`init` 参数 → 环境变量 `EASYBOT_PLUGIN_INSTANCE_ID` → `None`（旧宿主）。
pub fn instance_id() -> Option<&'static str> {
    if let Some(instance) = INSTANCE.get() {
        return Some(instance.id.as_str());
    }
    // 环境变量是临时值，仅在 init 之前/旧宿主场景使用 → 泄漏一次换取 'static
    std::env::var("EASYBOT_PLUGIN_INSTANCE_ID")
        .ok()
        .map(|value| &*Box::leak(value.into_boxed_str()))
}

/// 本实例专属的可写数据目录（宿主按 `bots.yaml` 的 `dataDir` 解析）。
///
/// 插件应把**任何自有持久化状态**（凭据、游标、缓存）放在这里，而不是
/// 插件目录或共享的 `EASYBOT_HOME`，否则同一插件类型的多个实例会互相覆盖。
pub fn data_dir() -> Option<std::path::PathBuf> {
    if let Some(instance) = INSTANCE.get()
        && let Some(dir) = instance.data_dir.as_deref()
    {
        return Some(std::path::PathBuf::from(dir));
    }
    std::env::var("EASYBOT_PLUGIN_DATA_DIR")
        .ok()
        .map(std::path::PathBuf::from)
}

pub use async_trait::async_trait;

/// 插件开发者一站式导入
pub mod prelude {
    pub use crate::{
        AdapterConfig, AdapterRuntimeConfig, AdapterState, AdapterStatusSummary, BotInfo,
        CallbackEvent, Capability, CapabilityLimits, CapabilityName, ChatFilter, ChatInfo,
        ChatType, ConnectErrorKind, ConnectResult, DeleteResult, EASYBOT_PLUGIN_ABI_VERSION,
        EditMessageParams, EditResult, EventBus, GatewayError, GatewayEvent, HealthReport,
        HealthStatus, InboundMessage, InitResult, MediaAttachment, MediaType, MentionInfo,
        MessageSender, MessageType, OutboundMessage, ParseMode, PlatformAdapter,
        SendInteractiveParams, SendMediaParams, SendResult, SendTextParams, SenderRole,
        SessionSource, event_types,
    };
    pub use async_trait::async_trait;
}
