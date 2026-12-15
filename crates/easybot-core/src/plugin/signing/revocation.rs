//! 撤销列表（E3 / #263）
//!
//! **签名元数据**：`generated_at` / `expires_at` / `sequence_number` / `records[]` / `signature`。
//!
//! **防回滚**（§4.4）：
//! - 宿主持久化已接受最高序号；新列表序号 **< 已接受** → 拒绝；
//! - **同序号但内容摘要不同** → 拒绝；
//! - **本地已确认的撤销记录不得因远端列表更新而恢复信任**（撤销单调，只增不减）。
//!
//! 离线过期策略按场景分级（官方/已信任第三方/普通离线/生产模式），见 `trust_policy`。

use serde::{Deserialize, Serialize};

use super::{SigningError, verify_artifact};

/// 撤销列表 schema 版本
pub const REVOCATION_SCHEMA_VERSION: u32 = 1;

/// 单条撤销记录
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevocationRecord {
    /// 发布者标识
    pub publisher: String,
    /// 被撤销的公钥指纹
    #[serde(rename = "keyFingerprint")]
    pub key_fingerprint: String,
    /// 撤销时间（RFC 3339）
    #[serde(rename = "revokedAt")]
    pub revoked_at: String,
    /// 原因
    #[serde(default)]
    pub reason: String,
}

/// 签名撤销列表
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevocationList {
    /// schema 版本
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    /// 生成时间（RFC 3339）
    #[serde(rename = "generatedAt")]
    pub generated_at: String,
    /// 过期时间（RFC 3339）
    #[serde(rename = "expiresAt")]
    pub expires_at: String,
    /// 单调递增序号
    #[serde(rename = "sequenceNumber")]
    pub sequence_number: u64,
    /// 撤销记录
    #[serde(default)]
    pub records: Vec<RevocationRecord>,
    /// 官方签名（base64，覆盖规范字节串）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signature: String,
}

impl RevocationList {
    /// 规范字节串（不含 `signature`）
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut records = self.records.clone();
        records.sort_by(|a, b| {
            (a.publisher.as_str(), a.key_fingerprint.as_str())
                .cmp(&(b.publisher.as_str(), b.key_fingerprint.as_str()))
        });
        let body = serde_json::to_string(&serde_json::json!({
            "schemaVersion": self.schema_version,
            "generatedAt": self.generated_at,
            "expiresAt": self.expires_at,
            "sequenceNumber": self.sequence_number,
            "records": records,
        }))
        .unwrap_or_default();
        body.into_bytes()
    }

    /// 内容摘要（SHA256 十六进制；用于同序号异内容检测）
    pub fn content_digest(&self) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(self.canonical_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// 签名（用官方私钥）
    pub fn sign(&mut self, key: &super::SigningKey) {
        self.signature = super::sign_artifact(&self.canonical_bytes(), key);
    }

    /// 验签（官方公钥）
    pub fn verify(&self, official_public_key_b64: &str) -> Result<(), RevocationError> {
        if self.schema_version != REVOCATION_SCHEMA_VERSION {
            return Err(RevocationError::UnsupportedVersion(self.schema_version));
        }
        verify_artifact(
            &self.canonical_bytes(),
            &self.signature,
            official_public_key_b64,
        )
        .map_err(|_: SigningError| RevocationError::BadSignature)
    }
}

/// 撤销存储（`{plugins_dir}/.revocations.json`）：本地确认记录 + 已应用远端列表
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RevocationStore {
    /// schema 版本
    #[serde(rename = "schemaVersion", default = "one")]
    pub schema_version: u32,
    /// 已接受的最高序号（防回滚）
    #[serde(rename = "acceptedSequence", default)]
    pub accepted_sequence: u64,
    /// 已接受序号对应的内容摘要（同序号异内容 → 拒绝）
    #[serde(
        rename = "acceptedDigest",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub accepted_digest: Option<String>,
    /// 已接受列表的生成时间（RFC 3339；#279）
    #[serde(
        rename = "generatedAt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub generated_at: Option<String>,
    /// 已接受列表的过期时间（RFC 3339；#279 过期策略）
    #[serde(rename = "expiresAt", default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// 已生效的撤销记录（本地 + 远端，单调并集）
    #[serde(default)]
    pub records: Vec<RevocationRecord>,
}

fn one() -> u32 {
    1
}

impl RevocationStore {
    /// 读取（缺失/损坏 → 空）
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// 写入（原子写）
    pub fn save(&self, path: &std::path::Path) -> Result<(), RevocationError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| RevocationError::Io(e.to_string()))?;
        std::fs::rename(tmp, path).map_err(|e| RevocationError::Io(e.to_string()))?;
        Ok(())
    }

    /// 本地确认一条撤销记录（**不可被远端更新恢复**）
    pub fn add_local(&mut self, record: RevocationRecord) {
        if !self.records.contains(&record) {
            self.records.push(record);
        }
    }

    /// 应用一份远端撤销列表（防回滚：序号单调 + 同序号异摘要拒绝；记录只增不减）
    pub fn apply_remote(&mut self, list: &RevocationList) -> Result<ApplyOutcome, RevocationError> {
        let digest = list.content_digest();
        match list.sequence_number.cmp(&self.accepted_sequence) {
            std::cmp::Ordering::Less => {
                return Err(RevocationError::RollbackDetected {
                    accepted: self.accepted_sequence,
                    got: list.sequence_number,
                });
            }
            std::cmp::Ordering::Equal => {
                if self.accepted_digest.is_some()
                    && self.accepted_digest.as_deref() != Some(digest.as_str())
                {
                    return Err(RevocationError::SameSequenceDifferentContent);
                }
                // 同序号同内容：幂等，但仍合并记录（保证单调）
                if self.accepted_digest.is_none() && self.accepted_sequence == 0 {
                    // 空列表首次应用
                }
            }
            std::cmp::Ordering::Greater => {
                self.accepted_sequence = list.sequence_number;
                self.accepted_digest = Some(digest.clone());
                self.generated_at = Some(list.generated_at.clone());
                self.expires_at = Some(list.expires_at.clone());
            }
        }
        let before = self.records.len();
        for r in &list.records {
            if !self.records.contains(r) {
                self.records.push(r.clone());
            }
        }
        Ok(ApplyOutcome {
            added: self.records.len() - before,
            accepted_sequence: self.accepted_sequence,
        })
    }

    /// 该发布者的这把公钥是否已撤销
    pub fn is_revoked(&self, publisher: &str, key_fingerprint: &str) -> bool {
        self.records
            .iter()
            .any(|r| r.publisher == publisher && r.key_fingerprint == key_fingerprint)
    }

    /// 当前已接受列表是否过期（无列表 → 不算过期；解析失败按过期处理，保守）
    pub fn is_stale(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        match &self.expires_at {
            None => false,
            Some(exp) => chrono::DateTime::parse_from_rfc3339(exp)
                .map(|t| now > t.with_timezone(&chrono::Utc))
                .unwrap_or(true),
        }
    }

    /// 是否已过 `expires_at`（RFC 3339 解析失败按过期处理，保守）
    pub fn is_expired(list: &RevocationList, now: chrono::DateTime<chrono::Utc>) -> bool {
        chrono::DateTime::parse_from_rfc3339(&list.expires_at)
            .map(|t| now > t.with_timezone(&chrono::Utc))
            .unwrap_or(true)
    }
}

/// 应用远端列表的结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// 新增记录数
    pub added: usize,
    /// 当前已接受序号
    pub accepted_sequence: u64,
}

/// 撤销相关错误
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RevocationError {
    /// schema 版本不支持
    #[error("unsupported revocation list schema version: {0}")]
    UnsupportedVersion(u32),
    /// 签名无效
    #[error("revocation list signature invalid")]
    BadSignature,
    /// 检测到回滚（序号下降）
    #[error("revocation list rollback detected: accepted {accepted}, got {got}")]
    RollbackDetected {
        /// 已接受最高序号
        accepted: u64,
        /// 本次列表序号
        got: u64,
    },
    /// 同序号但内容不同
    #[error("revocation list same sequence number but different content")]
    SameSequenceDifferentContent,
    /// IO 错误
    #[error("revocation store io error: {0}")]
    Io(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(seq: u64, records: Vec<RevocationRecord>) -> RevocationList {
        RevocationList {
            schema_version: 1,
            generated_at: "2026-12-01T00:00:00Z".into(),
            expires_at: "2027-12-01T00:00:00Z".into(),
            sequence_number: seq,
            records,
            signature: String::new(),
        }
    }

    fn rec(publisher: &str, fp: &str) -> RevocationRecord {
        RevocationRecord {
            publisher: publisher.into(),
            key_fingerprint: fp.into(),
            revoked_at: "2026-12-01T00:00:00Z".into(),
            reason: "leak".into(),
        }
    }

    #[test]
    fn monotonic_apply_and_revoke_lookup() {
        let mut store = RevocationStore::default();
        store
            .apply_remote(&list(1, vec![rec("pub-a", "fp1")]))
            .unwrap();
        assert!(store.is_revoked("pub-a", "fp1"));
        assert_eq!(store.accepted_sequence, 1);
    }

    #[test]
    fn rollback_is_rejected() {
        let mut store = RevocationStore::default();
        store.apply_remote(&list(5, vec![])).unwrap();
        let err = store.apply_remote(&list(4, vec![])).expect_err("rollback");
        assert_eq!(
            err,
            RevocationError::RollbackDetected {
                accepted: 5,
                got: 4
            }
        );
    }

    #[test]
    fn same_sequence_different_content_is_rejected() {
        let mut store = RevocationStore::default();
        store
            .apply_remote(&list(3, vec![rec("pub-a", "fp1")]))
            .unwrap();
        let err = store
            .apply_remote(&list(3, vec![rec("pub-a", "fp2")]))
            .expect_err("same seq different content");
        assert_eq!(err, RevocationError::SameSequenceDifferentContent);
    }

    #[test]
    fn same_sequence_same_content_is_idempotent() {
        let mut store = RevocationStore::default();
        let l = list(3, vec![rec("pub-a", "fp1")]);
        store.apply_remote(&l).unwrap();
        assert_eq!(store.apply_remote(&l).unwrap().added, 0);
    }

    #[test]
    fn local_revocation_cannot_be_resurrected_by_remote_update() {
        let mut store = RevocationStore::default();
        store.add_local(rec("pub-a", "local-fp"));
        // 远端更新了更高序号但未 Listing 该记录 → 本地记录仍保留
        store
            .apply_remote(&list(9, vec![rec("pub-b", "fp2")]))
            .unwrap();
        assert!(store.is_revoked("pub-a", "local-fp"));
        assert!(store.is_revoked("pub-b", "fp2"));
    }

    #[test]
    fn store_tracks_expiry_and_stale() {
        let mut store = RevocationStore::default();
        assert!(!store.is_stale(chrono::Utc::now()), "no list → not stale");
        store.apply_remote(&list(1, vec![])).unwrap();
        assert!(!store.is_stale(chrono::Utc::now()), "expires 2027 → fresh");
        assert_eq!(store.accepted_sequence, 1);
        let mut stale = list(2, vec![]);
        stale.expires_at = "2000-01-01T00:00:00Z".into();
        store.apply_remote(&stale).unwrap();
        assert!(store.is_stale(chrono::Utc::now()), "expired list → stale");
        // 同序号不同内容仍拒绝（防回滚不受 stale 影响）
        let mut same_seq_diff = list(2, vec![rec("p", "f")]);
        same_seq_diff.expires_at = "2000-01-01T00:00:00Z".into();
        assert_eq!(
            store.apply_remote(&same_seq_diff),
            Err(RevocationError::SameSequenceDifferentContent)
        );
    }

    #[test]
    fn signature_verification_and_expiry() {
        let (sk, vk) = super::super::generate_keypair();
        let pk = super::super::encode_public_key(&vk);
        let mut l = list(1, vec![rec("pub-a", "fp1")]);
        l.sign(&sk);
        l.verify(&pk).expect("valid signature");
        // 篡改内容 → 验签失败
        let mut bad = l.clone();
        bad.records.push(rec("pub-x", "fpx"));
        assert_eq!(bad.verify(&pk), Err(RevocationError::BadSignature));
        // 过期判断
        let now = chrono::Utc::now();
        assert!(!RevocationStore::is_expired(&l, now));
        let mut expired = l.clone();
        expired.expires_at = "2000-01-01T00:00:00Z".into();
        assert!(RevocationStore::is_expired(&expired, now));
    }
}
