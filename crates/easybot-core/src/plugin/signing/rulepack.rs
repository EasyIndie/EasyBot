//! 规则包签名（`kind: rules` 声明式规则包的完整性与发布者认证）
//!
//! 规则包没有可执行产物，签名对象是**规范化内容摘要**：
//!
//! 1. 收集包内 `plugin.yaml` 与 `rules/**/*.yaml`（按相对路径的字典序，路径用 `/` 分隔）；
//! 2. 对每个文件依次哈希 `rel_path` + `\0` + `file_bytes` + `\0`，得到 64 位小写 hex 摘要；
//! 3. 签名 = `ed25519(摘要的 ASCII 字节)`（与适配器插件同钥同算法）。
//!
//! 签名文件与适配器插件同放 `plugin.sig.json`，结构为 [`RulePackSignature`]。
//! 校验语义与适配器插件一致：签名有效只证明**作者与完整性**，是否可信仍由
//! `trustedPublishers` / `.trust` / 允许未信任策略决定；密钥撤销走同一撤销列表。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{SigningError, encode_public_key, sign_artifact, verify_artifact};

/// 规则包签名文件 schema 版本
pub const RULE_PACK_SIGNATURE_SCHEMA_VERSION: u32 = 1;

/// 规则包签名文件（`plugin.sig.json`，`kind: rules` 包）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulePackSignature {
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    /// 规则包名（必须与 `plugin.yaml` 的 name 一致）
    pub name: String,
    /// 规则包版本（必须与 `plugin.yaml` 的 version 一致）
    pub version: String,
    /// 发布者标识
    pub publisher: String,
    /// 规范化内容摘要（hex sha256，见模块文档）
    pub pack_digest: String,
    /// base64 编码的 ed25519 签名（覆盖 `pack_digest` 的 ASCII 字节）
    pub signature: String,
    /// base64 编码的验证公钥
    pub public_key: String,
}

impl RulePackSignature {
    /// 从磁盘读取 `plugin.sig.json`
    pub fn from_file(path: &Path) -> Result<Self, SigningError> {
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    /// 原子写入磁盘（temp + rename，防半写损坏）
    pub fn write_to(&self, path: &Path) -> Result<(), SigningError> {
        let text = serde_json::to_string_pretty(self)?;
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// 校验签名是否覆盖磁盘上规则包的当前内容
    ///
    /// 先比对规范化摘要（防「签名没变但规则被换」），再验证 ed25519 签名。
    pub fn verify_pack(&self, dir: &Path) -> Result<(), SigningError> {
        let digest = rules_pack_digest(dir)?;
        if digest != self.pack_digest {
            return Err(SigningError::VerificationFailed(format!(
                "rules pack digest mismatch (expected {}, got {})",
                self.pack_digest, digest
            )));
        }
        verify_artifact(digest.as_bytes(), &self.signature, &self.public_key)
    }
}

/// 收集参与摘要的文件：`plugin.yaml` + `rules/**/*.yaml`（相对路径字典序）
fn pack_files(dir: &Path) -> Result<Vec<(String, PathBuf)>, SigningError> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let manifest = dir.join("plugin.yaml");
    if !manifest.is_file() {
        return Err(SigningError::Other(format!(
            "rules pack manifest not found: {}",
            manifest.display()
        )));
    }
    files.push(("plugin.yaml".to_string(), manifest));

    let rules_dir = dir.join("rules");
    if !rules_dir.is_dir() {
        return Err(SigningError::Other(format!(
            "rules pack rules/ directory not found: {}",
            rules_dir.display()
        )));
    }
    collect_yaml(&rules_dir, &rules_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn collect_yaml(
    rules_dir: &Path,
    cur: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), SigningError> {
    let entries = std::fs::read_dir(cur)?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_yaml(rules_dir, &path, out)?;
            continue;
        }
        let is_yaml = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
            .unwrap_or(false);
        if !is_yaml {
            continue;
        }
        let rel = path
            .strip_prefix(rules_dir)
            .map_err(|e| SigningError::Other(e.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        out.push((format!("rules/{rel}"), path));
    }
    Ok(())
}

/// 计算规则包规范化内容摘要（hex sha256）
pub fn rules_pack_digest(dir: &Path) -> Result<String, SigningError> {
    let files = pack_files(dir)?;
    let mut hasher = Sha256::new();
    for (rel, path) in files {
        let bytes = std::fs::read(&path)?;
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update(&bytes);
        hasher.update([0u8]);
    }
    let out = hasher.finalize();
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// 用发布者私钥签名规则包，返回可写入 `plugin.sig.json` 的签名结构
pub fn sign_rules_pack(
    dir: &Path,
    name: &str,
    version: &str,
    publisher: &str,
    key: &super::SigningKey,
) -> Result<RulePackSignature, SigningError> {
    let digest = rules_pack_digest(dir)?;
    let signature = sign_artifact(digest.as_bytes(), key);
    Ok(RulePackSignature {
        schema_version: RULE_PACK_SIGNATURE_SCHEMA_VERSION,
        name: name.to_string(),
        version: version.to_string(),
        publisher: publisher.to_string(),
        pack_digest: digest,
        signature,
        public_key: encode_public_key(&key.verifying_key()),
    })
}

/// 把规则包打成 store-only ZIP（供离线分发 / 市场规则包制品）：
/// 包含 `plugin.yaml`、`rules/**/*.yaml` 及已存在的 `plugin.sig.json`。
/// 条目路径均为相对路径并以 `/` 分隔（与包内 `pack_files` 一致）。
pub fn build_rules_pack_zip(dir: &Path) -> Result<Vec<u8>, SigningError> {
    let files = pack_files(dir)?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for (rel, path) in files {
        entries.push((rel, std::fs::read(path)?));
    }
    let sig_path = dir.join("plugin.sig.json");
    if sig_path.is_file() {
        entries.push(("plugin.sig.json".to_string(), std::fs::read(sig_path)?));
    }
    Ok(crate::plugin::bundle::zip_write(&entries))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::signing::{generate_keypair, parse_signing_key};

    fn write_pack(dir: &Path, rule_text: &str) {
        std::fs::create_dir_all(dir.join("rules")).unwrap();
        std::fs::write(
            dir.join("plugin.yaml"),
            "name: p\nversion: 1.0.0\nkind: rules\nsdk_version: 1\n",
        )
        .unwrap();
        std::fs::write(dir.join("rules/r.yaml"), rule_text).unwrap();
    }

    #[test]
    fn digest_is_order_independent_and_content_sensitive() {
        let base = std::env::temp_dir().join(format!("rp-digest-{}", uuid::Uuid::new_v4()));
        write_pack(&base, "a: 1\n");
        let d1 = rules_pack_digest(&base).unwrap();
        std::fs::write(base.join("rules/other.yaml"), "b: 2\n").unwrap();
        let d2 = rules_pack_digest(&base).unwrap();
        assert_ne!(d1, d2, "adding a rule file must change the digest");
        std::fs::write(base.join("rules/r.yaml"), "a: 2\n").unwrap();
        let d3 = rules_pack_digest(&base).unwrap();
        assert_ne!(d2, d3, "changing rule content must change the digest");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sign_and_verify_roundtrip_and_tamper_detection() {
        let dir = std::env::temp_dir().join(format!("rp-sign-{}", uuid::Uuid::new_v4()));
        write_pack(
            &dir,
            "name: p\nversion: 1.0.0\nrulesSchemaVersion: 1\nmode: observe\nrules: []\n",
        );
        let (sk, _) = generate_keypair();
        let sig = sign_rules_pack(&dir, "p", "1.0.0", "pub", &sk).unwrap();
        sig.verify_pack(&dir).expect("valid signature");

        // 篡改规则内容 → 摘要不匹配
        std::fs::write(dir.join("rules/r.yaml"), "tampered: true\n").unwrap();
        assert!(sig.verify_pack(&dir).is_err());

        // 换公钥 → 验签失败
        let (sk2, _) = generate_keypair();
        let parsed = parse_signing_key(&crate::plugin::signing::encode_signing_key(&sk2)).unwrap();
        assert_eq!(parsed.to_bytes(), sk2.to_bytes());
        let mut bad = sig.clone();
        bad.public_key = encode_public_key(&sk2.verifying_key());
        assert!(bad.verify_pack(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
