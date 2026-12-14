//! 市场更新信息缓存（E6 / #266）
//!
//! `/api/v1/plugins` 列表必须**离线可用**（不能每次请求都打 GitHub API）。
//! 因此把「最新版本 / 渠道 / 支持平台 / 变更日志」写进插件目录的
//! `.update.json`；由 `PluginManager::refresh_update_cache()`（CLI/API 显式或
//! 安装/更新后）刷新。列表只读缓存，`has_update` 由本地版本与缓存比较得出。

use serde::{Deserialize, Serialize};

use super::registry::types::PluginChannel;

/// 更新缓存文件名
pub const UPDATE_CACHE_FILE: &str = ".update.json";

fn one() -> u32 {
    1
}

/// 插件更新信息缓存
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCache {
    /// schema 版本
    #[serde(rename = "schemaVersion", default = "one")]
    pub schema_version: u32,
    /// 市场最新稳定版本（按渠道选取）
    #[serde(rename = "latestVersion")]
    pub latest_version: String,
    /// 渠道
    pub channel: PluginChannel,
    /// 该版本实际发布的 target 平台（市场只展示实际发布）
    #[serde(default)]
    pub targets: Vec<String>,
    /// 该版本变更日志（可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changelog: Option<String>,
    /// 检查时间（epoch 毫秒）
    #[serde(rename = "checkedAt")]
    pub checked_at: i64,
}

impl UpdateCache {
    /// 从插件目录读取（缺失/损坏 → `None`）
    pub fn load(plugin_dir: &std::path::Path) -> Option<Self> {
        let text = std::fs::read_to_string(plugin_dir.join(UPDATE_CACHE_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// 写入插件目录（原子写）
    pub fn save(&self, plugin_dir: &std::path::Path) -> std::io::Result<()> {
        let path = plugin_dir.join(UPDATE_CACHE_FILE);
        let text = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        let tmp = plugin_dir.join(format!("{UPDATE_CACHE_FILE}.tmp"));
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    /// 本地版本是否有更新（语义化版本比较；解析失败时按不等比较）
    pub fn has_update_over(&self, local_version: &str) -> bool {
        match (
            semver::Version::parse(&self.latest_version),
            semver::Version::parse(local_version),
        ) {
            (Ok(latest), Ok(local)) => latest > local,
            _ => !self.latest_version.is_empty() && self.latest_version != local_version,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_update_semver() {
        let mut c = UpdateCache {
            schema_version: 1,
            latest_version: "1.2.0".into(),
            channel: PluginChannel::Stable,
            targets: vec![],
            changelog: None,
            checked_at: 0,
        };
        assert!(c.has_update_over("1.1.9"));
        assert!(!c.has_update_over("1.2.0"));
        assert!(!c.has_update_over("1.3.0"));
        c.latest_version = "".into();
        assert!(!c.has_update_over("1.0.0"));
    }

    #[test]
    fn roundtrip_on_disk() {
        let dir = std::env::temp_dir().join(format!("eb-update-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = UpdateCache {
            schema_version: 1,
            latest_version: "2.0.0".into(),
            channel: PluginChannel::Beta,
            targets: vec!["x86_64-unknown-linux-musl".into()],
            changelog: Some("- new".into()),
            checked_at: 42,
        };
        c.save(&dir).unwrap();
        let loaded = UpdateCache::load(&dir).expect("load");
        assert_eq!(loaded.latest_version, "2.0.0");
        assert_eq!(loaded.targets.len(), 1);
        assert_eq!(loaded.changelog.as_deref(), Some("- new"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
