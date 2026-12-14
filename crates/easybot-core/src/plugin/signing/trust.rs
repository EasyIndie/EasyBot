//! 发布者信任存储
//!
//! `.trust` 文件（`{home}/plugins/.trust`）记录用户**显式**信任的发布者，
//! 对齐 VS Code 1.97 发布者信任对话框语义：
//!
//! - 首次安装非信任发布者的插件时需确认；CLI `--yes` 跳过确认但**不会**自动加入 `.trust`
//! - 显式 `easybot plugin trust <publisher>` 才加入
//! - 信任是**按发布者**而非按插件
//!
//! 信任决策 = 配置 `plugins.trusted_publishers`（内置 + 覆盖） ∪ 用户 `.trust` 文件。
//! 配置侧校验由 `PluginManager` 完成；本文件只负责用户级 `.trust` 状态的读写与匹配。

use super::{SigningError, public_key_fingerprint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

/// 发布者信任判定抽象
///
/// 供加载器与生产门禁校验"这把公钥是否代表受信任的发布者"。
/// 由调用方组合配置 `trusted_publishers` 与用户 `.trust` 实现
/// （`PluginManager` / 生产门禁提供组合实现）。
pub trait PublisherTrust {
    /// 发布者的这把公钥是否受信任
    fn is_trusted(&self, publisher: &str, public_key_b64: &str) -> bool;
}

impl PublisherTrust for TrustStore {
    fn is_trusted(&self, publisher: &str, public_key_b64: &str) -> bool {
        TrustStore::is_trusted(self, publisher, public_key_b64)
    }
}

/// 信任键状态（E3：多钥 + 状态）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyStatus {
    /// 生效（可验证安装）
    #[default]
    Active,
    /// 已撤销/轮换失效
    Revoked,
}

/// 单个信任条目（一把公钥）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustEntry {
    /// 发布者标识
    pub publisher: String,
    /// 发布者公钥指纹（base64 公钥前 16 字符，仅用于展示/旧数据兼容）
    #[serde(rename = "publicKeyFingerprint")]
    pub public_key_fingerprint: String,
    /// 完整公钥（base64）。有值时比对**完整公钥**；旧数据无此字段时回退指纹比对。
    #[serde(rename = "publicKey", default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// 该公钥的状态
    #[serde(default)]
    pub status: KeyStatus,
    /// 信任时间（RFC 3339）
    #[serde(rename = "trustedAt")]
    pub trusted_at: String,
}

impl TrustEntry {
    /// 该条目是否匹配给定公钥（优先完整公钥比对）
    pub fn matches_key(&self, public_key_b64: &str) -> bool {
        match &self.public_key {
            Some(k) => k == public_key_b64,
            None => self.public_key_fingerprint == public_key_fingerprint(public_key_b64),
        }
    }
}

/// 用户级信任存储（`{home}/plugins/.trust`）
///
/// **一发布者可多钥**（E3）：轮换期间新旧钥并存，旧钥可标记 `revoked`。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrustStore {
    pub publishers: Vec<TrustEntry>,
}

impl TrustStore {
    /// 从磁盘加载；文件不存在或损坏时返回空存储（幂等）
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// 原子写回磁盘（temp + rename，防半写损坏）
    pub fn save(&self, path: &Path) -> Result<(), SigningError> {
        let text = serde_json::to_string_pretty(self)?;
        let tmp = std::path::PathBuf::from(format!("{}.tmp", path.display()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// 该发布者的**这把公钥**是否受信任（且未被撤销）
    pub fn is_trusted(&self, publisher: &str, public_key_b64: &str) -> bool {
        self.publishers.iter().any(|e| {
            e.publisher == publisher
                && e.status == KeyStatus::Active
                && e.matches_key(public_key_b64)
        })
    }

    /// 该公钥是否已被撤销（不论是否信任过）
    pub fn is_revoked(&self, publisher: &str, public_key_b64: &str) -> bool {
        self.publishers.iter().any(|e| {
            e.publisher == publisher
                && e.status == KeyStatus::Revoked
                && e.matches_key(public_key_b64)
        })
    }

    /// 是否已信任该发布者（不考虑公钥——用于 UI 展示与首次提示判断）
    pub fn is_publisher_known(&self, publisher: &str) -> bool {
        self.publishers.iter().any(|e| e.publisher == publisher)
    }

    /// 添加（或激活）一把发布者公钥；**同一发布者的其他公钥保留**（多钥并存）
    pub fn add(&mut self, publisher: &str, public_key_b64: &str) {
        if let Some(entry) = self
            .publishers
            .iter_mut()
            .find(|e| e.publisher == publisher && e.matches_key(public_key_b64))
        {
            entry.public_key = Some(public_key_b64.to_string());
            entry.status = KeyStatus::Active;
            return;
        }
        self.publishers.push(TrustEntry {
            publisher: publisher.to_string(),
            public_key_fingerprint: public_key_fingerprint(public_key_b64),
            public_key: Some(public_key_b64.to_string()),
            status: KeyStatus::Active,
            trusted_at: chrono::Utc::now().to_rfc3339(),
        });
    }

    /// 应用密钥轮换：新钥加入并生效，旧钥标记为已撤销（双重证明须由调用方验过）
    pub fn apply_rotation(
        &mut self,
        publisher: &str,
        old_public_key_b64: &str,
        new_public_key_b64: &str,
    ) {
        for entry in self.publishers.iter_mut() {
            if entry.publisher == publisher && entry.matches_key(old_public_key_b64) {
                entry.status = KeyStatus::Revoked;
            }
        }
        self.add(publisher, new_public_key_b64);
    }

    /// 撤销某把公钥（保留条目，不再受信任）
    pub fn revoke(&mut self, publisher: &str, public_key_b64: &str) {
        for entry in self.publishers.iter_mut() {
            if entry.publisher == publisher && entry.matches_key(public_key_b64) {
                entry.status = KeyStatus::Revoked;
            }
        }
    }

    /// 移除发布者的所有密钥
    pub fn remove(&mut self, publisher: &str) {
        self.publishers.retain(|e| e.publisher != publisher);
    }
}

/// 组合信任判定：配置 `plugins.trusted_publishers`（内置 + 覆盖）∪ 用户 `.trust`。
///
/// 加载器在同步 `verify_signature` 上下文中调用，故用 `std::sync::RwLock`
/// 读用户 `.trust`（tokio RwLock 的 blocking 读取在 async 上下文会 panic）。
#[derive(Clone, Default)]
pub struct CompositePublisherTrust {
    /// 用户级 `.trust` 状态（由 `PluginManager` 持有并维护）
    store: Arc<RwLock<TrustStore>>,
    /// 配置 `plugins.trusted_publishers`：发布者 → 公钥 base64
    configured: HashMap<String, String>,
}

impl CompositePublisherTrust {
    pub fn new(store: Arc<RwLock<TrustStore>>, configured: HashMap<String, String>) -> Self {
        Self { store, configured }
    }
}

impl PublisherTrust for CompositePublisherTrust {
    fn is_trusted(&self, publisher: &str, public_key_b64: &str) -> bool {
        // 撤销优先（E3）：本地已确认撤销的公钥永不受信任
        if self
            .store
            .read()
            .map(|s| s.is_revoked(publisher, public_key_b64))
            .unwrap_or(false)
        {
            return false;
        }
        // 配置侧：精确公钥匹配（内置默认列表 + 用户配置覆盖）
        if self
            .configured
            .get(publisher)
            .map(|k| k == public_key_b64)
            .unwrap_or(false)
        {
            return true;
        }
        // 用户侧 `.trust`
        self.store
            .read()
            .map(|s| s.is_trusted(publisher, public_key_b64))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_trust_add_and_check() {
        let mut store = TrustStore::default();
        let (_, verifying) = super::super::generate_keypair();
        let pk = super::super::encode_public_key(&verifying);

        assert!(!store.is_trusted("pub-a", &pk));
        store.add("pub-a", &pk);
        assert!(store.is_trusted("pub-a", &pk));
        assert!(!store.is_trusted("pub-b", &pk), "publisher must match");
    }

    #[test]
    fn test_add_keeps_multiple_keys_per_publisher() {
        let mut store = TrustStore::default();
        let (_, v1) = super::super::generate_keypair();
        let (_, v2) = super::super::generate_keypair();
        let k1 = super::super::encode_public_key(&v1);
        let k2 = super::super::encode_public_key(&v2);
        store.add("pub-a", &k1);
        store.add("pub-a", &k2);

        assert_eq!(store.publishers.len(), 2, "multi-key must coexist");
        assert!(store.is_trusted("pub-a", &k1));
        assert!(store.is_trusted("pub-a", &k2));
    }

    #[test]
    fn test_full_key_comparison_and_legacy_fingerprint_fallback() {
        let mut store = TrustStore::default();
        let (_, v1) = super::super::generate_keypair();
        let k1 = super::super::encode_public_key(&v1);
        store.add("pub-a", &k1);
        // 同前缀但不同完整公钥不得受信任
        let mut same_prefix = k1.clone();
        same_prefix.push_str("tampered");
        assert!(!store.is_trusted("pub-a", &same_prefix));
        // 旧数据（无 publicKey 字段）回退指纹比对
        let legacy = TrustStore {
            publishers: vec![TrustEntry {
                publisher: "pub-a".into(),
                public_key_fingerprint: public_key_fingerprint(&k1),
                public_key: None,
                status: KeyStatus::Active,
                trusted_at: String::new(),
            }],
        };
        assert!(legacy.is_trusted("pub-a", &k1));
    }

    #[test]
    fn test_rotation_revokes_old_key_and_activates_new() {
        let mut store = TrustStore::default();
        let (_, old) = super::super::generate_keypair();
        let (_, new) = super::super::generate_keypair();
        let old_k = super::super::encode_public_key(&old);
        let new_k = super::super::encode_public_key(&new);
        store.add("pub-a", &old_k);
        store.apply_rotation("pub-a", &old_k, &new_k);
        assert!(!store.is_trusted("pub-a", &old_k));
        assert!(store.is_revoked("pub-a", &old_k));
        assert!(store.is_trusted("pub-a", &new_k));
    }

    #[test]
    fn test_remove() {
        let mut store = TrustStore::default();
        let (_, verifying) = super::super::generate_keypair();
        let pk = super::super::encode_public_key(&verifying);
        store.add("pub-a", &pk);
        store.remove("pub-a");
        assert!(!store.is_publisher_known("pub-a"));
    }

    #[test]
    fn test_save_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("trust-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".trust");

        let (_, verifying) = super::super::generate_keypair();
        let pk = super::super::encode_public_key(&verifying);
        let mut store = TrustStore::default();
        store.add("pub-a", &pk);
        store.save(&path).unwrap();

        let loaded = TrustStore::load(&path);
        assert!(loaded.is_trusted("pub-a", &pk));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_load_missing_returns_empty() {
        let store = TrustStore::load(Path::new("/nonexistent/.trust"));
        assert!(store.publishers.is_empty());
    }
}
