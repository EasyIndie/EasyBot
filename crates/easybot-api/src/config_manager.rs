//! 配置管理器
//!
//! 提供线程安全的运行时配置存储（只读持有 + 运行时覆盖）。
//!
//! 自 RFC-0002 起配置变更需**审阅后重启**（`PUT /api/v1/config` 返回 409），
//! 因此这里不再保留历史的热重载实现（文件轮询 / `swap` / `config.changed` 事件）：
//! 配置在进程生命周期内视为不可变，读取方拿到的 `Arc` 永远有效。

use easybot_core::types::config::GatewayConfig;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 配置管理器
///
/// 包装 `GatewayConfig` 并提供线程安全的读取。
/// 使用 `Arc` 使得读取方在获取引用后不受其他读取方影响。
///
/// 所有加载路径（`new` / `new_shared`）都会自动应用运行时覆盖
/// （如 `EASYBOT_ADMIN_PASSWORD` 环境变量），确保 API 返回的配置
/// 始终反映实际运行值。
#[derive(Clone)]
pub struct ConfigManager {
    current: Arc<RwLock<Arc<GatewayConfig>>>,
}

impl ConfigManager {
    /// 将运行时环境变量覆盖应用到配置上
    ///
    /// 这些覆盖无法通过 YAML 的 `${VAR_NAME}` 替换实现，因为它们依赖于
    /// 特殊优先级（env var 无条件覆盖配置文件）或运行时上下文。
    ///
    /// **必须在绑定监听端口之前调用**（`bin/src/main.rs` 在 `load_config` 之后
    /// 直接调用一次），否则 `EASYBOT_PORT` 只会改「配置报告值」，实际监听仍是
    /// 配置文件里的端口 —— 二者不一致比不支持更糟。
    pub fn apply_runtime_overrides(config: &mut GatewayConfig) {
        // EASYBOT_ADMIN_PASSWORD 无条件覆盖 gateway.yaml 中的值
        if let Ok(password) = std::env::var("EASYBOT_ADMIN_PASSWORD")
            && !password.is_empty()
        {
            config.server.admin_password = password;
        }
        // EASYBOT_PORT：容器/本地开发常见的「换端口但不改配置文件」需求
        // （`EASYBOT_PORT=9090 easybot --dir …`；make ui 也用它选空闲端口）
        if let Ok(port) = std::env::var("EASYBOT_PORT")
            && let Ok(port) = port.trim().parse::<u16>()
            && port > 0
        {
            config.server.port = port;
        }
    }

    /// 创建新的配置管理器
    pub fn new(mut config: GatewayConfig) -> Self {
        Self::apply_runtime_overrides(&mut config);
        Self {
            current: Arc::new(RwLock::new(Arc::new(config))),
        }
    }

    /// 从已存在的 Arc 创建配置管理器（与 AppState 共享）
    pub fn new_shared(config: Arc<GatewayConfig>) -> Self {
        Self::new((*config).clone())
    }

    /// 获取当前配置的 Arc 引用
    pub async fn get(&self) -> Arc<GatewayConfig> {
        self.current.read().await.clone()
    }
}
