//! # EasyBot 进程外插件协议
//!
//! 宿主与插件进程之间通过 **stdin/stdout 逐行 JSON** 通信（不依赖 dlopen）。
//! 本 crate 定义双方共享的报文类型、方法名与生命周期数据结构。
//!
//! ## 报文形态
//!
//! ```text
//! 宿主 → 插件（请求）: {"id":1,"method":"send","params":{...}}
//! 插件 → 宿主（成功）: {"id":1,"ok":true,"result":{...}}
//! 插件 → 宿主（失败）: {"id":1,"ok":false,"error":{"message":"…","kind":"transient"}}
//! 插件 → 宿主（通知）: {"method":"event","params":{...}}       // 无 id
//! ```
//!
//! 设计约束：错误分类 [`ErrorKind`] 与宿主健康监测的 `GatewayError` 分类对齐，
//! 便于上层复用既有的"瞬态重试 / 永久停用"逻辑。

#![deny(missing_docs)]

mod lifecycle;
mod message;

pub use lifecycle::*;
pub use message::*;

/// 当前协议版本。握手时由插件回传，宿主按**区间协商**选择共同最高版本。
///
/// v1 内向后兼容的新增（插件可忽略）：`InitParams.instance`（多实例身份）。
/// v2 新增（向后兼容）：`protocol_min`/`protocol_max` 区间、必需/可选能力协商。
pub const PROTOCOL_VERSION: u32 = 2;

/// 宿主支持的最低协议版本（区间协商用）
pub const PROTOCOL_MIN: u32 = 1;

/// 宿主支持的最高协议版本（= [`PROTOCOL_VERSION`]）
pub const PROTOCOL_MAX: u32 = PROTOCOL_VERSION;

/// 宿主**必需**的能力（插件必须声明，否则拒绝加载；仅对显式声明能力的 v2+ 插件生效）
pub const HOST_REQUIRED_CAPABILITIES: &[&str] = &["messages.send"];
