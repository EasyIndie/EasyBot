//! 发布者密钥轮换声明（E3 / #263）
//!
//! **双重证明**：旧钥签署 + 新钥签署同一份声明，同时证明「旧钥授权」与
//! 「新钥持有」。声明字段固定顺序后做规范 JSON 字节串，双签名覆盖该字节串。
//!
//! 旧钥丢失 → 轮换链断开 → 必须走**显式重新信任**（不得凭自称的新钥接管身份）。

use serde::{Deserialize, Serialize};

use super::{SigningError, public_key_fingerprint, verify_artifact};

/// 轮换声明 schema 版本
pub const ROTATION_STATEMENT_VERSION: u32 = 1;

/// 轮换声明（旧钥 → 新钥）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotationStatement {
    /// 声明版本
    #[serde(rename = "statementVersion")]
    pub statement_version: u32,
    /// 发布者标识（身份不变）
    #[serde(rename = "publisherId")]
    pub publisher_id: String,
    /// 旧公钥指纹
    #[serde(rename = "oldFingerprint")]
    pub old_fingerprint: String,
    /// 新公钥指纹
    #[serde(rename = "newFingerprint")]
    pub new_fingerprint: String,
    /// 生效时间（RFC 3339）
    #[serde(rename = "effectiveAt")]
    pub effective_at: String,
    /// 旧钥签名（base64）
    #[serde(rename = "oldSignature")]
    pub old_signature: String,
    /// 新钥签名（base64）
    #[serde(rename = "newSignature")]
    pub new_signature: String,
}

impl RotationStatement {
    /// 规范字节串（固定字段顺序；**不含签名**）——双签名覆盖的就是这份字节
    pub fn canonical_bytes(&self) -> Vec<u8> {
        format!(
            "rotation\x00{}\x00{}\x00{}\x00{}\x00{}\x00{}",
            self.statement_version,
            self.publisher_id,
            self.old_fingerprint,
            self.new_fingerprint,
            self.effective_at,
            // 固定占位，确保字段数稳定
            ""
        )
        .into_bytes()
    }

    /// 构造并签署一份轮换声明（双签）
    pub fn create(
        publisher_id: &str,
        old_key: &super::SigningKey,
        new_key: &super::SigningKey,
        effective_at: &str,
    ) -> Self {
        let old_pub = super::encode_public_key(&old_key.verifying_key());
        let new_pub = super::encode_public_key(&new_key.verifying_key());
        let mut stmt = Self {
            statement_version: ROTATION_STATEMENT_VERSION,
            publisher_id: publisher_id.to_string(),
            old_fingerprint: public_key_fingerprint(&old_pub),
            new_fingerprint: public_key_fingerprint(&new_pub),
            effective_at: effective_at.to_string(),
            old_signature: String::new(),
            new_signature: String::new(),
        };
        let canonical = stmt.canonical_bytes();
        stmt.old_signature = super::sign_artifact(&canonical, old_key);
        stmt.new_signature = super::sign_artifact(&canonical, new_key);
        stmt
    }

    /// 验证双重证明（调用方已持有旧/新公钥）
    pub fn verify_with(
        &self,
        old_public_key_b64: &str,
        new_public_key_b64: &str,
    ) -> Result<(), RotationError> {
        if self.statement_version != ROTATION_STATEMENT_VERSION {
            return Err(RotationError::UnsupportedVersion(self.statement_version));
        }
        let old_fp = public_key_fingerprint(old_public_key_b64);
        let new_fp = public_key_fingerprint(new_public_key_b64);
        if self.old_fingerprint != old_fp {
            return Err(RotationError::FingerprintMismatch {
                field: "oldFingerprint",
            });
        }
        if self.new_fingerprint != new_fp {
            return Err(RotationError::FingerprintMismatch {
                field: "newFingerprint",
            });
        }
        let canonical = self.canonical_bytes();
        verify_artifact(&canonical, &self.old_signature, old_public_key_b64)
            .map_err(|_| RotationError::BadOldSignature)?;
        verify_artifact(&canonical, &self.new_signature, new_public_key_b64)
            .map_err(|_| RotationError::BadNewSignature)?;
        Ok(())
    }
}

/// 轮换验证失败原因
#[derive(Debug, thiserror::Error)]
pub enum RotationError {
    /// 声明版本不支持
    #[error("unsupported rotation statement version: {0}")]
    UnsupportedVersion(u32),
    /// 指纹不匹配
    #[error("rotation fingerprint mismatch: {field}")]
    FingerprintMismatch {
        /// 字段名
        field: &'static str,
    },
    /// 旧钥签名无效
    #[error("rotation statement: old key signature invalid")]
    BadOldSignature,
    /// 新钥签名无效
    #[error("rotation statement: new key signature invalid")]
    BadNewSignature,
    /// 底层签名错误
    #[error("rotation statement error: {0}")]
    Signing(#[from] SigningError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_proof_verifies() {
        let (old_sk, _) = super::super::generate_keypair();
        let (new_sk, _) = super::super::generate_keypair();
        let stmt = RotationStatement::create("pub-a", &old_sk, &new_sk, "2026-12-14T00:00:00Z");
        let old_pub = super::super::encode_public_key(&old_sk.verifying_key());
        let new_pub = super::super::encode_public_key(&new_sk.verifying_key());
        stmt.verify_with(&old_pub, &new_pub)
            .expect("dual proof valid");
    }

    #[test]
    fn missing_new_signature_is_rejected() {
        let (old_sk, _) = super::super::generate_keypair();
        let (new_sk, _) = super::super::generate_keypair();
        let mut stmt = RotationStatement::create("pub-a", &old_sk, &new_sk, "2026-12-14T00:00:00Z");
        stmt.new_signature = stmt.old_signature.clone();
        let old_pub = super::super::encode_public_key(&old_sk.verifying_key());
        let new_pub = super::super::encode_public_key(&new_sk.verifying_key());
        assert!(matches!(
            stmt.verify_with(&old_pub, &new_pub),
            Err(RotationError::BadNewSignature)
        ));
    }

    #[test]
    fn attacker_key_cannot_take_over_identity() {
        // 攻击者用自己的密钥伪造轮换，但旧钥签名不是旧钥签的 → 拒绝
        let (old_sk, _) = super::super::generate_keypair();
        let (attacker_sk, _) = super::super::generate_keypair();
        let (new_sk, _) = super::super::generate_keypair();
        let mut stmt = RotationStatement::create("pub-a", &old_sk, &new_sk, "t");
        // 篡改生效时间后不重签
        stmt.effective_at = "tampered".into();
        let old_pub = super::super::encode_public_key(&old_sk.verifying_key());
        let new_pub = super::super::encode_public_key(&new_sk.verifying_key());
        assert!(matches!(
            stmt.verify_with(&old_pub, &new_pub),
            Err(RotationError::BadOldSignature)
        ));
        // 用攻击者公钥校验声明指纹 → 不匹配
        let attacker_pub = super::super::encode_public_key(&attacker_sk.verifying_key());
        assert!(matches!(
            stmt.verify_with(&attacker_pub, &new_pub),
            Err(RotationError::FingerprintMismatch { .. })
        ));
    }
}
