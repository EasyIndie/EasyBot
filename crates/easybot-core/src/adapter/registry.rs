//! 适配器注册表
//!
//! 管理适配器工厂的注册与发现。
//! 内置适配器和插件适配器都通过注册表统一管理。

use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::types::BoxFuture;
use crate::types::adapter::*;

/// 适配器工厂
///
/// 接收配置，返回适配器实例。
pub type AdapterFactory = Arc<
    dyn Fn(AdapterConfig) -> BoxFuture<'static, Result<Box<dyn PlatformAdapter>, String>>
        + Send
        + Sync,
>;

/// 适配器注册表
///
/// 存储适配器工厂函数，支持动态注册和按名创建。
pub struct AdapterRegistry {
    factories: RwLock<HashMap<String, RegistryEntry>>,
}

struct RegistryEntry {
    factory: AdapterFactory,
    display_name: String,
}

impl AdapterRegistry {
    /// 创建注册表
    pub fn new() -> Self {
        Self {
            factories: RwLock::new(HashMap::new()),
        }
    }

    /// 注册适配器工厂
    ///
    /// 注册表按 **transport 类型**（如 `telegram`）索引；一个类型可对应
    /// `bots.yaml` 里的多个 bot 实例，实例身份由 `AdapterManager` 注入
    /// （`PlatformAdapter::set_instance`）。
    ///
    /// 注意：自 RFC-0002 D2 起，**不再有凭据环境变量自动检测** —— bot 是否启动
    /// 完全由 `bots.yaml` 的 `enabled` 决定。
    pub async fn register(&self, platform: &str, display_name: &str, factory: AdapterFactory) {
        let mut factories = self.factories.write().await;
        factories.insert(
            platform.to_string(),
            RegistryEntry {
                factory,
                display_name: display_name.to_string(),
            },
        );
    }

    /// 通过注册表创建适配器
    pub async fn create(
        &self,
        platform: &str,
        config: AdapterConfig,
    ) -> Result<Box<dyn PlatformAdapter>, String> {
        let factories = self.factories.read().await;
        let entry = factories
            .get(platform)
            .ok_or_else(|| format!("no factory registered for platform '{}'", platform))?;
        (entry.factory)(config).await
    }

    /// 检查平台是否有注册工厂
    pub async fn has_platform(&self, platform: &str) -> bool {
        let factories = self.factories.read().await;
        factories.contains_key(platform)
    }

    /// 注销平台工厂（插件卸载时调用）
    ///
    /// 返回该平台此前是否已注册。只移除工厂，不停止运行中的适配器——
    /// 停止由 `AdapterManager::stop()` 负责；停止后全局健康监测器不再迭代
    /// 该平台，无需单独清理。
    pub async fn unregister(&self, platform: &str) -> bool {
        let mut factories = self.factories.write().await;
        factories.remove(platform).is_some()
    }

    /// 列出所有已注册的平台
    pub async fn list_platforms(&self) -> Vec<(String, String)> {
        let factories = self.factories.read().await;
        factories
            .iter()
            .map(|(name, entry)| (name.clone(), entry.display_name.clone()))
            .collect()
    }
}

impl Default for AdapterRegistry {
    fn default() -> Self {
        Self::new()
    }
}
