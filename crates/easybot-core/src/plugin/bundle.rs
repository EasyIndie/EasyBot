//! 全平台离线 Bundle（E4 / #264）
//!
//! **分发四概念分离**：插件逻辑包 / 单平台安装包 / **全平台离线 Bundle** / 市场索引与版本清单。
//!
//! Bundle 是**存储（无压缩）ZIP**（不引入新依赖），结构：
//!
//! ```text
//! bundle.json                 # 版本化清单（含逐平台产物 sha256/size/signature）
//! plugin.yaml                 # 插件清单（与已安装形态一致）
//! artifacts/<triple>/<entry>  # 各平台入口可执行文件
//! conformance.json            # 可选：Conformance 证据（E1）
//! docs/README.md              # 可选
//! ```
//!
//! 安全约束（§4）：
//! - 清单与产物摘要**一一对应**（多/少文件均拒绝）；
//! - 清单签名覆盖「发布者 + 公钥 + 逐平台摘要」；
//! - 解压只取当前平台；**zip-slip** 路径穿越防护；
//! - 离线安装**不绕过**发布者信任（走 `PublisherTrust`，撤销/轮换优先级同在线）。

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use super::signing::trust::PublisherTrust;
use super::signing::{SigningKey, encode_public_key, sign_artifact, verify_artifact};

/// Bundle 清单文件名
pub const BUNDLE_MANIFEST_FILE: &str = "bundle.json";
/// Bundle schema 版本
pub const BUNDLE_SCHEMA_VERSION: u32 = 1;

/// 单个平台产物
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleArtifact {
    /// 包内路径（`artifacts/<triple>/<entry>`）
    pub entry: String,
    /// 入口可执行文件名（安装后作为 `plugin.yaml` 的 `command`）
    pub command: String,
    /// 字节数
    pub size: u64,
    /// SHA256（十六进制小写）
    pub sha256: String,
    /// 对**产物字节本身**的 ed25519 签名（base64；与 `plugin.sig.json` 同义）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Bundle 清单（`bundle.json`）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    /// schema 版本
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    /// 插件名
    pub name: String,
    /// 版本
    pub version: String,
    /// 发布者
    pub publisher: String,
    /// 发布者公钥（base64）——信任判定仍以 `PublisherTrust` 为准（TLS/随包分发**不**建立信任）
    #[serde(rename = "publicKey")]
    pub public_key: String,
    /// 各平台产物（key = target triple）
    pub artifacts: BTreeMap<String, BundleArtifact>,
    /// 可选文档（包内路径）
    #[serde(default)]
    pub docs: Vec<String>,
    /// 可选示例（包内路径）
    #[serde(default)]
    pub examples: Vec<String>,
    /// 清单签名（base64，覆盖 `canonical_bytes()`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl BundleManifest {
    /// 规范字节串（固定字段顺序，**不含 signature**）——清单签名覆盖它
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let artifacts: Vec<serde_json::Value> = self
            .artifacts
            .iter()
            .map(|(triple, a)| {
                serde_json::json!({
                    "triple": triple,
                    "entry": a.entry,
                    "command": a.command,
                    "size": a.size,
                    "sha256": a.sha256,
                    "signature": a.signature,
                })
            })
            .collect();
        serde_json::to_string(&serde_json::json!({
            "schemaVersion": self.schema_version,
            "name": self.name,
            "version": self.version,
            "publisher": self.publisher,
            "publicKey": self.public_key,
            "artifacts": artifacts,
            "docs": self.docs,
            "examples": self.examples,
        }))
        .unwrap_or_default()
        .into_bytes()
    }

    /// 用发布者私钥签清单（`public_key` 必须与私钥对应）
    pub fn sign(&mut self, key: &SigningKey) {
        self.signature = Some(sign_artifact(&self.canonical_bytes(), key));
    }

    /// 验证清单签名（公钥来自清单自身；**信任判定由调用方另做**）
    pub fn verify_signature(&self) -> Result<(), BundleError> {
        let sig = self
            .signature
            .as_deref()
            .ok_or(BundleError::MissingSignature)?;
        verify_artifact(&self.canonical_bytes(), sig, &self.public_key)
            .map_err(|_| BundleError::BadManifestSignature)
    }

    /// 选定指定 target 的产物（缺失 → `UnsupportedPlatform`）
    pub fn select_artifact(&self, triple: &str) -> Result<&BundleArtifact, BundleError> {
        self.artifacts
            .get(triple)
            .ok_or_else(|| BundleError::UnsupportedPlatform(triple.to_string()))
    }
}

/// 验证通过的 Bundle（清单 + 解出的条目）
#[derive(Debug, Clone)]
pub struct VerifiedBundle {
    /// 清单
    pub manifest: BundleManifest,
    /// 条目：包内路径 → 字节
    pub entries: BTreeMap<String, Vec<u8>>,
}

impl VerifiedBundle {
    /// 取当前平台产物字节（只取当前平台，不落盘其它平台）
    pub fn artifact_bytes(&self, triple: &str) -> Result<&[u8], BundleError> {
        let art = self.manifest.select_artifact(triple)?;
        self.entries
            .get(&art.entry)
            .map(Vec::as_slice)
            .ok_or_else(|| BundleError::MissingEntry(art.entry.clone()))
    }
}

/// Bundle 错误
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BundleError {
    /// 清单缺失
    #[error("bundle manifest missing")]
    MissingManifest,
    /// 清单解析失败
    #[error("bundle manifest invalid: {0}")]
    InvalidManifest(String),
    /// schema 版本不支持
    #[error("unsupported bundle schema version: {0}")]
    UnsupportedSchema(u32),
    /// 清单未签名
    #[error("bundle manifest is not signed")]
    MissingSignature,
    /// 清单签名无效
    #[error("bundle manifest signature invalid")]
    BadManifestSignature,
    /// 发布者不受信任
    #[error("bundle publisher is not trusted")]
    UntrustedPublisher,
    /// 平台不支持
    #[error("bundle has no artifact for target: {0}")]
    UnsupportedPlatform(String),
    /// 条目缺失
    #[error("bundle entry missing: {0}")]
    MissingEntry(String),
    /// 摘要/大小不匹配
    #[error("bundle artifact digest/size mismatch: {0}")]
    DigestMismatch(String),
    /// 产物签名无效
    #[error("bundle artifact signature invalid: {0}")]
    BadArtifactSignature(String),
    /// 多出未列入清单的产物文件
    #[error("bundle has artifact files not listed in manifest: {0}")]
    UnexpectedArtifactFile(String),
    /// 路径穿越（zip-slip）
    #[error("bundle entry path is unsafe: {0}")]
    UnsafePath(String),
    /// ZIP 格式错误
    #[error("invalid zip: {0}")]
    InvalidZip(String),
    /// IO 错误
    #[error("bundle io error: {0}")]
    Io(String),
}

// ────────────────────────────── ZIP（store，无压缩） ──────────────────────────────

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// 把（路径, 字节）列表写成 store-only ZIP
pub fn zip_write(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let offset = out.len() as u32;
        // Local file header
        out.write_all(&0x0403_4b50u32.to_le_bytes()).unwrap();
        out.write_all(&20u16.to_le_bytes()).unwrap(); // version needed
        out.write_all(&0x0800u16.to_le_bytes()).unwrap(); // UTF-8 flag
        out.write_all(&0u16.to_le_bytes()).unwrap(); // method = store
        out.write_all(&0u16.to_le_bytes()).unwrap(); // time
        out.write_all(&0u16.to_le_bytes()).unwrap(); // date
        out.write_all(&crc.to_le_bytes()).unwrap();
        out.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        out.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
        out.write_all(&(name_bytes.len() as u16).to_le_bytes())
            .unwrap();
        out.write_all(&0u16.to_le_bytes()).unwrap(); // extra len
        out.write_all(name_bytes).unwrap();
        out.write_all(data).unwrap();

        // Central directory header
        central.write_all(&0x0201_4b50u32.to_le_bytes()).unwrap();
        central.write_all(&20u16.to_le_bytes()).unwrap(); // version made by
        central.write_all(&20u16.to_le_bytes()).unwrap(); // version needed
        central.write_all(&0x0800u16.to_le_bytes()).unwrap();
        central.write_all(&0u16.to_le_bytes()).unwrap();
        central.write_all(&0u16.to_le_bytes()).unwrap();
        central.write_all(&0u16.to_le_bytes()).unwrap();
        central.write_all(&crc.to_le_bytes()).unwrap();
        central
            .write_all(&(data.len() as u32).to_le_bytes())
            .unwrap();
        central
            .write_all(&(data.len() as u32).to_le_bytes())
            .unwrap();
        central
            .write_all(&(name_bytes.len() as u16).to_le_bytes())
            .unwrap();
        central.write_all(&0u16.to_le_bytes()).unwrap(); // extra
        central.write_all(&0u16.to_le_bytes()).unwrap(); // comment
        central.write_all(&0u16.to_le_bytes()).unwrap(); // disk start
        central.write_all(&0u16.to_le_bytes()).unwrap(); // internal attr
        central.write_all(&0u32.to_le_bytes()).unwrap(); // external attr
        central.write_all(&offset.to_le_bytes()).unwrap();
        central.write_all(name_bytes).unwrap();
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    // EOCD
    out.write_all(&0x0605_4b50u32.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap(); // disk
    out.write_all(&0u16.to_le_bytes()).unwrap(); // cd disk
    out.write_all(&(entries.len() as u16).to_le_bytes())
        .unwrap();
    out.write_all(&(entries.len() as u16).to_le_bytes())
        .unwrap();
    out.write_all(&cd_size.to_le_bytes()).unwrap();
    out.write_all(&cd_offset.to_le_bytes()).unwrap();
    out.write_all(&0u16.to_le_bytes()).unwrap(); // comment len
    out
}

fn read_u16(c: &mut Cursor<&[u8]>) -> Result<u16, BundleError> {
    let mut b = [0u8; 2];
    c.read_exact(&mut b)
        .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32(c: &mut Cursor<&[u8]>) -> Result<u32, BundleError> {
    let mut b = [0u8; 4];
    c.read_exact(&mut b)
        .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
    Ok(u32::from_le_bytes(b))
}

/// 校验 zip 条目路径安全（zip-slip）：拒绝绝对路径、盘符、`..`、反斜杠转义
pub fn validate_entry_path(name: &str) -> Result<(), BundleError> {
    if name.is_empty() {
        return Err(BundleError::UnsafePath(name.to_string()));
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return Err(BundleError::UnsafePath(name.to_string()));
    }
    let normalized = name.replace('\\', "/");
    let path = Path::new(&normalized);
    if path.components().any(|c| {
        matches!(
            c,
            Component::Prefix(_) | Component::RootDir | Component::ParentDir
        )
    }) {
        return Err(BundleError::UnsafePath(name.to_string()));
    }
    // Windows 盘符（C:）也会被 Component::Prefix 捕获，但再显式拦一次
    if normalized.as_bytes().get(1) == Some(&b':') {
        return Err(BundleError::UnsafePath(name.to_string()));
    }
    Ok(())
}

/// 解析 store-only ZIP（支持 method 0，拒绝其它压缩方法）
pub fn zip_read(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, BundleError> {
    let len = bytes.len();
    if len < 22 {
        return Err(BundleError::InvalidZip("too short".into()));
    }
    let eocd_pos = (0..=len - 22)
        .rev()
        .find(|&i| bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .ok_or_else(|| BundleError::InvalidZip("EOCD not found".into()))?;
    let mut c = Cursor::new(&bytes[..]);
    c.seek(SeekFrom::Start(eocd_pos as u64))
        .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
    let _sig = read_u32(&mut c)?;
    let _disk = read_u16(&mut c)?;
    let _cd_disk = read_u16(&mut c)?;
    let _entries_disk = read_u16(&mut c)?;
    let entries_total = read_u16(&mut c)?;
    let _cd_size = read_u32(&mut c)?;
    let cd_offset = read_u32(&mut c)?;

    // 阶段 1：顺序读取中央目录（此时不能跳走去读本地文件头，否则读指针错位）
    struct CdEntry {
        name: String,
        local_offset: u32,
        comp_size: u32,
        crc: u32,
        method: u16,
    }
    let mut cd_entries: Vec<CdEntry> = Vec::with_capacity(entries_total as usize);
    c.seek(SeekFrom::Start(cd_offset as u64))
        .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
    for _ in 0..entries_total {
        let sig = read_u32(&mut c)?;
        if sig != 0x0201_4b50 {
            return Err(BundleError::InvalidZip(
                "bad central directory header".into(),
            ));
        }
        let _made_by = read_u16(&mut c)?;
        let _needed = read_u16(&mut c)?;
        let _flags = read_u16(&mut c)?;
        let method = read_u16(&mut c)?;
        let _time = read_u16(&mut c)?;
        let _date = read_u16(&mut c)?;
        let crc = read_u32(&mut c)?;
        let comp_size = read_u32(&mut c)?;
        let _uncomp_size = read_u32(&mut c)?;
        let name_len = read_u16(&mut c)? as usize;
        let extra_len = read_u16(&mut c)? as usize;
        let comment_len = read_u16(&mut c)? as usize;
        let _disk_start = read_u16(&mut c)?;
        let _internal = read_u16(&mut c)?;
        let _external = read_u32(&mut c)?;
        let local_offset = read_u32(&mut c)?;
        let mut name_buf = vec![0u8; name_len];
        c.read_exact(&mut name_buf)
            .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
        let name = String::from_utf8_lossy(&name_buf).into_owned();
        validate_entry_path(&name)?;
        if extra_len + comment_len > 0 {
            let mut skip = vec![0u8; extra_len + comment_len];
            c.read_exact(&mut skip)
                .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
        }
        cd_entries.push(CdEntry {
            name,
            local_offset,
            comp_size,
            crc,
            method,
        });
    }

    // 阶段 2：逐个读本地文件头 + 数据（store，无压缩）
    let mut out = BTreeMap::new();
    for cd in cd_entries {
        if cd.method != 0 {
            return Err(BundleError::InvalidZip(format!(
                "unsupported compression method {} for {}",
                cd.method, cd.name
            )));
        }
        let mut lc = Cursor::new(&bytes[..]);
        lc.seek(SeekFrom::Start(cd.local_offset as u64))
            .map_err(|e| BundleError::InvalidZip(e.to_string()))?;
        let lsig = read_u32(&mut lc)?;
        if lsig != 0x0403_4b50 {
            return Err(BundleError::InvalidZip("bad local header".into()));
        }
        let _ver = read_u16(&mut lc)?;
        let _flags = read_u16(&mut lc)?;
        let lmethod = read_u16(&mut lc)?;
        if lmethod != 0 {
            return Err(BundleError::InvalidZip(format!(
                "unsupported compression method {lmethod} for {}",
                cd.name
            )));
        }
        let _t = read_u16(&mut lc)?;
        let _d = read_u16(&mut lc)?;
        let lcrc = read_u32(&mut lc)?;
        let _lcomp = read_u32(&mut lc)?;
        let _luncomp = read_u32(&mut lc)?;
        let lname_len = read_u16(&mut lc)? as usize;
        let lextra_len = read_u16(&mut lc)? as usize;
        let data_start = cd.local_offset as usize + 30 + lname_len + lextra_len;
        let data_end = data_start
            .checked_add(cd.comp_size as usize)
            .ok_or_else(|| BundleError::InvalidZip("size overflow".into()))?;
        if data_end > bytes.len() {
            return Err(BundleError::InvalidZip("entry out of bounds".into()));
        }
        let data = bytes[data_start..data_end].to_vec();
        if crc32(&data) != lcrc || crc32(&data) != cd.crc {
            return Err(BundleError::InvalidZip(format!(
                "crc mismatch for {}",
                cd.name
            )));
        }
        out.insert(cd.name, data);
    }
    Ok(out)
}

// ────────────────────────────── 打包 / 验证 / 安装选择 ──────────────────────────────

fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// 写出 Bundle 字节（含清单签名）：`build_bundle(manifest, entries, key)`
pub fn build_bundle(
    mut manifest: BundleManifest,
    entries: Vec<(String, Vec<u8>)>,
    key: &SigningKey,
) -> Vec<u8> {
    manifest.schema_version = BUNDLE_SCHEMA_VERSION;
    manifest.public_key = encode_public_key(&key.verifying_key());
    manifest.sign(&key);
    let mut all = entries;
    all.push((
        BUNDLE_MANIFEST_FILE.to_string(),
        serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
    ));
    zip_write(&all)
}

/// 验证 Bundle 完整性（清单签名 + 逐产物摘要/大小/签名 + 无多出文件），**不做发布者信任判定**
///
/// 调用方负责发布者信任（离线也不绕过）；便于 `needs_trust` 一次性确认流程复用。
pub fn verify_bundle_integrity(bytes: &[u8]) -> Result<VerifiedBundle, BundleError> {
    let entries = zip_read(bytes)?;
    let manifest_bytes = entries
        .get(BUNDLE_MANIFEST_FILE)
        .ok_or(BundleError::MissingManifest)?;
    let manifest: BundleManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| BundleError::InvalidManifest(e.to_string()))?;
    if manifest.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(BundleError::UnsupportedSchema(manifest.schema_version));
    }
    // 1) 清单签名（完整性）——身份信任另判
    manifest.verify_signature()?;
    // 2) 产物 1:1 对应 + 摘要/大小 + 逐个产物签名
    let listed: std::collections::HashSet<&str> = manifest
        .artifacts
        .values()
        .map(|a| a.entry.as_str())
        .collect();
    for (name, _) in entries.iter() {
        if let Some(rest) = name.strip_prefix("artifacts/")
            && rest.contains('/')
            && !listed.contains(name.as_str())
        {
            return Err(BundleError::UnexpectedArtifactFile(name.clone()));
        }
    }
    for (triple, art) in manifest.artifacts.iter() {
        let data = entries
            .get(&art.entry)
            .ok_or_else(|| BundleError::MissingEntry(art.entry.clone()))?;
        if data.len() as u64 != art.size || sha256_hex(data) != art.sha256 {
            return Err(BundleError::DigestMismatch(format!(
                "{triple}: {}",
                art.entry
            )));
        }
        let sig = art.signature.as_deref().ok_or_else(|| {
            BundleError::BadArtifactSignature(format!("{triple}: missing signature"))
        })?;
        verify_artifact(data, sig, &manifest.public_key).map_err(|_| {
            BundleError::BadArtifactSignature(format!("{triple}: invalid signature"))
        })?;
    }
    Ok(VerifiedBundle { manifest, entries })
}

/// 验证 Bundle（完整性 + 发布者信任）
///
/// `trust` 决定发布者身份是否可信（**离线也不绕过**）。
pub fn verify_bundle(
    bytes: &[u8],
    trust: &dyn PublisherTrust,
) -> Result<VerifiedBundle, BundleError> {
    let verified = verify_bundle_integrity(bytes)?;
    if !trust.is_trusted(&verified.manifest.publisher, &verified.manifest.public_key) {
        return Err(BundleError::UntrustedPublisher);
    }
    Ok(verified)
}

/// 把已安装/已签名的插件目录打成 Bundle 字节（可用 `extras` 追加其它平台产物）
///
/// `extras`：`(triple, 该平台入口文件路径)`；未提供时只含当前平台。
pub fn pack_dir_with_artifacts(
    plugin_dir: &Path,
    publisher: &str,
    key: &SigningKey,
    default_triple: &str,
    extras: &[(String, std::path::PathBuf)],
) -> Result<Vec<u8>, BundleError> {
    let manifest_text = std::fs::read_to_string(plugin_dir.join("plugin.yaml"))
        .map_err(|e| BundleError::Io(format!("read plugin.yaml: {e}")))?;
    let pm: super::manifest::PluginManifest = serde_yaml::from_str(&manifest_text)
        .map_err(|e| BundleError::InvalidManifest(e.to_string()))?;
    let entry_path = pm
        .command_path(plugin_dir)
        .or_else(|_| pm.library_path(plugin_dir))
        .map_err(BundleError::InvalidManifest)?;
    let command = entry_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| BundleError::InvalidManifest("entry has no file name".into()))?;
    let bytes = std::fs::read(&entry_path).map_err(|e| BundleError::Io(e.to_string()))?;

    let mut manifest = BundleManifest {
        schema_version: BUNDLE_SCHEMA_VERSION,
        name: pm.name.clone(),
        version: pm.version.clone(),
        publisher: publisher.to_string(),
        public_key: encode_public_key(&key.verifying_key()),
        artifacts: BTreeMap::new(),
        docs: Vec::new(),
        examples: Vec::new(),
        signature: None,
    };
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut push_artifact = |triple: &str, command: &str, data: Vec<u8>| {
        let entry = format!("artifacts/{triple}/{command}");
        let sig = sign_artifact(&data, key);
        manifest.artifacts.insert(
            triple.to_string(),
            BundleArtifact {
                entry: entry.clone(),
                command: command.to_string(),
                size: data.len() as u64,
                sha256: sha256_hex(&data),
                signature: Some(sig),
            },
        );
        entries.push((entry, data));
    };
    push_artifact(default_triple, &command, bytes);
    for (triple, path) in extras {
        let data = std::fs::read(path)
            .map_err(|e| BundleError::Io(format!("read extra artifact: {e}")))?;
        let cmd = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| {
                BundleError::InvalidManifest("extra artifact has no file name".into())
            })?;
        push_artifact(triple, &cmd, data);
    }
    entries.push(("plugin.yaml".to_string(), manifest_text.into_bytes()));
    if let Ok(c) = std::fs::read(plugin_dir.join("conformance.json")) {
        entries.push(("conformance.json".to_string(), c));
    }
    if let Ok(r) = std::fs::read(plugin_dir.join("README.md")) {
        manifest.docs.push("docs/README.md".to_string());
        entries.push(("docs/README.md".to_string(), r));
    }
    Ok(build_bundle(manifest, entries, key))
}

/// 把已安装/已签名的插件目录打成当前平台 Bundle 字节（CLI `plugin pack` 用）
///
/// 读取 `plugin.yaml`、入口可执行文件与 `plugin.sig.json`；`key` 用于签清单与产物。
pub fn pack_dir(
    plugin_dir: &Path,
    publisher: &str,
    key: &SigningKey,
    triple: &str,
) -> Result<Vec<u8>, BundleError> {
    pack_dir_with_artifacts(plugin_dir, publisher, key, triple, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::signing::generate_keypair;
    use crate::plugin::signing::trust::TrustStore;

    struct StoreTrust(TrustStore);
    impl PublisherTrust for StoreTrust {
        fn is_trusted(&self, publisher: &str, key: &str) -> bool {
            self.0.is_trusted(publisher, key)
        }
    }

    fn make_bundle() -> (Vec<u8>, TrustStore, String) {
        let (sk, _) = generate_keypair();
        let pk = encode_public_key(&sk.verifying_key());
        let mut store = TrustStore::default();
        store.add("pub-a", &pk);
        let bytes = b"binary-content".to_vec();
        let sig = sign_artifact(&bytes, &sk);
        let mut manifest = BundleManifest {
            schema_version: 1,
            name: "demo".into(),
            version: "1.0.0".into(),
            publisher: "pub-a".into(),
            public_key: pk,
            artifacts: BTreeMap::new(),
            docs: vec![],
            examples: vec![],
            signature: None,
        };
        let entry = "artifacts/x86_64-unknown-linux-musl/demo".to_string();
        manifest.artifacts.insert(
            "x86_64-unknown-linux-musl".into(),
            BundleArtifact {
                entry: entry.clone(),
                command: "demo".into(),
                size: bytes.len() as u64,
                sha256: sha256_hex(&bytes),
                signature: Some(sig),
            },
        );
        let bundle = build_bundle(
            manifest,
            vec![
                (entry, bytes),
                ("plugin.yaml".into(), b"name: demo".to_vec()),
            ],
            &sk,
        );
        (bundle, store, "x86_64-unknown-linux-musl".into())
    }

    #[test]
    fn roundtrip_verify_and_select_target() {
        let (bundle, store, triple) = make_bundle();
        let verified = verify_bundle(&bundle, &StoreTrust(store)).expect("verified");
        assert_eq!(verified.manifest.name, "demo");
        assert_eq!(verified.artifact_bytes(&triple).unwrap(), b"binary-content");
        // 未发布平台 → 明确错误
        assert_eq!(
            verified
                .manifest
                .select_artifact("aarch64-apple-darwin")
                .unwrap_err(),
            BundleError::UnsupportedPlatform("aarch64-apple-darwin".into())
        );
    }

    #[test]
    fn untrusted_publisher_is_rejected_even_if_signature_valid() {
        let (bundle, _store, _) = make_bundle();
        let empty = TrustStore::default();
        assert_eq!(
            verify_bundle(&bundle, &StoreTrust(empty)).unwrap_err(),
            BundleError::UntrustedPublisher
        );
    }

    #[test]
    fn tampered_artifact_digest_is_rejected() {
        let (bundle, store, _) = make_bundle();
        // 直接改 zip 里的产物字节（同长度替换）→ 摘要不匹配
        let mut bytes = bundle.clone();
        let pos = bytes
            .windows(14)
            .position(|w| w == b"binary-content")
            .expect("payload present");
        bytes[pos..pos + 14].copy_from_slice(b"tampered-conte");
        let err = verify_bundle(&bytes, &StoreTrust(store)).unwrap_err();
        assert!(matches!(
            err,
            BundleError::DigestMismatch(_)
                | BundleError::BadArtifactSignature(_)
                | BundleError::InvalidZip(_)
        ));
    }

    #[test]
    fn zip_slip_entries_are_rejected() {
        for bad in [
            "../evil",
            "/abs/path",
            "C:\\windows\\evil",
            "a/../../evil",
            "\\\\server\\share\\x",
        ] {
            assert!(validate_entry_path(bad).is_err(), "must reject {bad}");
        }
        for ok in [
            "bundle.json",
            "artifacts/x86_64-unknown-linux-musl/demo",
            "docs/README.md",
        ] {
            assert!(validate_entry_path(ok).is_ok(), "must accept {ok}");
        }
        // 打包进恶意路径后解析 → 拒绝
        let zip = zip_write(&[("../evil".into(), b"x".to_vec())]);
        assert!(matches!(zip_read(&zip), Err(BundleError::UnsafePath(_))));
    }

    #[test]
    fn unexpected_extra_artifact_file_is_rejected() {
        let (sk, _) = generate_keypair();
        let pk = encode_public_key(&sk.verifying_key());
        let mut store = TrustStore::default();
        store.add("pub-a", &pk);
        let data = b"bin".to_vec();
        let sig = sign_artifact(&data, &sk);
        let mut manifest = BundleManifest {
            schema_version: 1,
            name: "demo".into(),
            version: "1".into(),
            publisher: "pub-a".into(),
            public_key: pk,
            artifacts: BTreeMap::new(),
            docs: vec![],
            examples: vec![],
            signature: None,
        };
        manifest.artifacts.insert(
            "t".into(),
            BundleArtifact {
                entry: "artifacts/t/demo".into(),
                command: "demo".into(),
                size: data.len() as u64,
                sha256: sha256_hex(&data),
                signature: Some(sig),
            },
        );
        let bundle = build_bundle(
            manifest,
            vec![
                ("artifacts/t/demo".into(), data),
                ("artifacts/other/platform/evil".into(), b"evil".to_vec()),
            ],
            &sk,
        );
        assert_eq!(
            verify_bundle(&bundle, &StoreTrust(store)).unwrap_err(),
            BundleError::UnexpectedArtifactFile("artifacts/other/platform/evil".into())
        );
    }

    #[test]
    fn tampered_manifest_signature_is_rejected() {
        let (bundle, store, _) = make_bundle();
        let mut entries = zip_read(&bundle).unwrap();
        let m: BundleManifest =
            serde_json::from_slice(entries.get(BUNDLE_MANIFEST_FILE).unwrap()).unwrap();
        let mut tampered = m.clone();
        tampered.version = "9.9.9".into();
        entries.insert(
            BUNDLE_MANIFEST_FILE.to_string(),
            serde_json::to_vec(&tampered).unwrap(),
        );
        let rebuilt: Vec<(String, Vec<u8>)> = entries.into_iter().collect();
        let bytes = zip_write(&rebuilt);
        assert_eq!(
            verify_bundle(&bytes, &StoreTrust(store)).unwrap_err(),
            BundleError::BadManifestSignature
        );
    }
}
