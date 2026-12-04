//! Bot 实例配置（`{config_dir}/bots.yaml`）—— bot 定义的**唯一真值**。
//!
//! 设计依据：`docs/other/rfc-0002-multi-bot-instances.md`（D1 / D2 / D3）
//!
//! - **D1**：`bots.yaml` 是唯一来源；`gateway.yaml` 再出现 `adapters:` 即启动失败。
//! - **D2**：运行期**不做**任何凭据环境变量自动检测，只支持 YAML 内 `${VAR}` 显式引用。
//! - **D3**：`bot_id` 永不为 `'*'`（target 授权不允许通配 bot）。
//!
//! 文件形态（由管理界面全量生成，也可手编）：
//!
//! ```yaml
//! version: 1
//! bots:
//!   - id: telegram
//!     platform: telegram
//!     enabled: true
//!     token: ${TELEGRAM_BOT_TOKEN}
//!     dataDir: bots/telegram
//! ```

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// `bots.yaml` 文件名（位于配置根目录）。
pub const BOTS_FILE_NAME: &str = "bots.yaml";

/// 当前支持的 `bots.yaml` schema 版本。
pub const CURRENT_BOTS_VERSION: u32 = 1;

/// `bot_id` 最大长度。
///
/// 与 `easybot-api` 的 `MAX_PLATFORM_LENGTH`（32）保持一致：target 首段
/// 从「平台名」变为「bot_id」后，长度上限必须同步，否则解析会被拒。
pub const MAX_BOT_ID_LEN: usize = 32;

/// 单节点最多 bot 数（防御性上限；实际瓶颈见 RFC §6）。
pub const MAX_BOT_COUNT: usize = 1024;

/// 凭据脱敏后的占位符。
pub const REDACTED_SECRET: &str = "***";

/// 旧版凭据环境变量 → 平台映射。
///
/// **仅用于一次性迁移**（`easybot bots import`，D2 之后运行期不再读取这些变量）。
/// 生成的 `bots.yaml` 只写 `${VAR}` 引用，绝不把密钥值落盘。
pub const LEGACY_CREDENTIAL_VARS: &[(&str, &[&str])] = &[
    ("telegram", &["TELEGRAM_BOT_TOKEN"]),
    ("discord", &["DISCORD_BOT_TOKEN"]),
    ("feishu", &["FEISHU_APP_ID", "FEISHU_APP_SECRET"]),
    ("qq", &["QQ_APP_ID", "QQ_CLIENT_SECRET"]),
];

/// `bots.yaml` 处理错误。
#[derive(Debug, thiserror::Error)]
pub enum BotsError {
    /// 文件读写/权限检查失败。
    #[error("failed to access {path}: {source}")]
    Io {
        /// 出错路径。
        path: PathBuf,
        /// 底层 IO 错误。
        #[source]
        source: std::io::Error,
    },

    /// YAML 解析失败。
    #[error("failed to parse {path}: {message}")]
    Parse {
        /// 出错路径。
        path: PathBuf,
        /// 解析错误摘要（不含文件内容，避免泄露凭据）。
        message: String,
    },

    /// 文件版本高于本二进制支持的版本。
    #[error("bots.yaml version {found} is newer than supported version {supported}")]
    UnsupportedVersion {
        /// 文件中的版本。
        found: u32,
        /// 本二进制支持的版本。
        supported: u32,
    },

    /// 校验失败（一次性返回全部问题）。
    #[error("invalid bots configuration:\n- {}", .0.join("\n- "))]
    Invalid(Vec<String>),
}

/// 单个 bot 实例定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotConfig {
    /// 路由身份：会话命名空间、target 前段、授权粒度、数据目录名。
    ///
    /// `id == platform` 即「默认 bot」，用于保持单 bot 部署的 key/target 兼容。
    pub id: String,
    /// transport 类型（`telegram` / `discord` / `feishu` / `qq` / `wechat` / 插件名）。
    pub platform: String,
    /// 是否启动该实例（`false` = 保留配置但不启动）。
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 主凭据（Telegram/Discord bot token，飞书/QQ 的 secret，等）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// 从文件读取主凭据（**优先于 `token`**）：Docker secrets / K8s secret 挂载场景。
    ///
    /// 读取时校验：必须是普通文件（拒绝符号链接）、不得对 group/other 开放、
    /// 大小上限 64 KiB。`tokenFile` 本身不是秘密，只有被指向的文件是。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_file: Option<String>,
    /// 次凭据（如飞书/QQ 的 app id 走 extra 时可不填）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// 自定义 API 基础 URL（测试/代理场景）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// 平台特有参数（等价于旧 `AdapterConfig.extra`）。
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub extra: serde_json::Value,
    /// 实例级可写目录（相对配置根目录；缺省 `bots/{id}`）。
    ///
    /// 用于微信凭据/游标、插件状态等需要按实例隔离的磁盘状态（I3）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<String>,
    /// 标签（D3 的 C 方案预留：按标签批量授权；M1 不参与授权判定）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

fn default_enabled() -> bool {
    true
}

impl BotConfig {
    /// 转换为适配器配置（`AdapterConfig`）。
    ///
    /// 注意：**实例身份（`id`）与数据目录不进 `AdapterConfig`** —— 身份由
    /// `AdapterManager` 通过 `PlatformAdapter::set_instance` 注入，目录由
    /// manager 按配置根目录解析（RFC-0002 §4.2）。
    pub fn to_adapter_config(&self) -> crate::types::adapter::AdapterConfig {
        crate::types::adapter::AdapterConfig {
            enabled: Some(self.enabled),
            token: self.token.clone(),
            api_key: self.api_key.clone(),
            base_url: self.base_url.clone(),
            extra: if self.extra.is_null() {
                serde_json::Value::Object(serde_json::Map::new())
            } else {
                self.extra.clone()
            },
        }
    }

    /// 凭据指纹，用于「同一凭据被两个 bot 使用」检测。
    ///
    /// 按 `(platform, 主凭据)` 去重：不同平台共用同一串 token 无害，
    /// 同平台同 token 会导致 Telegram 409 / Discord 双 identify。
    fn credential_fingerprint(&self) -> Option<(&str, &str)> {
        let token = self
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())?;
        Some((self.platform.as_str(), token))
    }

    /// 脱敏副本（`/api/v1/bots` 等对外响应使用）。
    pub fn redacted(&self) -> Self {
        let mut clone = self.clone();
        clone.token = redact(self.token.as_deref());
        clone.api_key = redact(self.api_key.as_deref());
        clone
    }
}

fn redact(secret: Option<&str>) -> Option<String> {
    match secret.map(str::trim) {
        Some(value) if !value.is_empty() => Some(REDACTED_SECRET.to_string()),
        _ => None,
    }
}

/// `bots.yaml` 顶层结构。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotsFile {
    /// schema 版本（用于未来演进；高于 `CURRENT_BOTS_VERSION` 拒绝加载）。
    #[serde(default = "default_version")]
    pub version: u32,
    /// bot 列表。
    #[serde(default)]
    pub bots: Vec<BotConfig>,
}

fn default_version() -> u32 {
    CURRENT_BOTS_VERSION
}

impl Default for BotsFile {
    fn default() -> Self {
        Self {
            version: CURRENT_BOTS_VERSION,
            bots: Vec::new(),
        }
    }
}

impl BotsFile {
    /// 由 bot 列表构造（版本取当前版本）。
    pub fn new(bots: Vec<BotConfig>) -> Self {
        Self {
            version: CURRENT_BOTS_VERSION,
            bots,
        }
    }

    /// 从磁盘加载并校验。
    ///
    /// 顺序：安全检查（非常规文件/权限）→ 读取 → `${VAR}` 替换 → 解析 → 校验。
    pub fn load(path: &Path) -> Result<Self, BotsError> {
        let metadata = std::fs::symlink_metadata(path).map_err(|source| BotsError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(BotsError::Io {
                path: path.to_path_buf(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "bots.yaml must be a regular file, not a symlink",
                ),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(BotsError::Io {
                    path: path.to_path_buf(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "bots.yaml must not grant group or other permissions (chmod 600)",
                    ),
                });
            }
        }

        let content = std::fs::read_to_string(path).map_err(|source| BotsError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        // 原始文件里出现字面量凭据（非 ${VAR}）时给出一次提示：bots.yaml 虽是 0600，
        // 但明文 token 会进备份/工单/截图，推荐改用 ${VAR} 或 tokenFile。
        warn_literal_secrets(path, &content);

        let resolved =
            crate::config::resolve_env_vars_with(&content, |name| std::env::var(name).ok());
        let mut file = Self::parse_resolved(path, &resolved)?;
        file.resolve_token_files()?;
        file.validate()?;
        Ok(file)
    }

    /// 解析已做 `${VAR}` 替换的内容并校验（便于测试注入解析器）。
    pub fn parse_resolved(path: &Path, content: &str) -> Result<Self, BotsError> {
        let mut file: BotsFile =
            serde_yaml::from_str(content).map_err(|error| BotsError::Parse {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;
        if file.version > CURRENT_BOTS_VERSION {
            return Err(BotsError::UnsupportedVersion {
                found: file.version,
                supported: CURRENT_BOTS_VERSION,
            });
        }
        file.normalize_empty_credentials();
        Ok(file)
    }

    /// 把替换后变成空串的凭据还原为 `None`（`${VAR}` 未设置时会变成空串）。
    fn normalize_empty_credentials(&mut self) {
        for bot in &mut self.bots {
            for slot in [&mut bot.token, &mut bot.api_key] {
                if slot.as_deref().is_some_and(|v| v.trim().is_empty()) {
                    *slot = None;
                }
            }
        }
    }

    /// 把 `tokenFile` 的内容读入 `token`（先做安全校验）。
    ///
    /// 只读一次、不写回文件：`bots.yaml` 里永远保留的是路径引用。
    pub fn resolve_token_files(&mut self) -> Result<(), BotsError> {
        for bot in &mut self.bots {
            let Some(path) = bot.token_file.as_deref().map(str::trim) else {
                continue;
            };
            if path.is_empty() {
                bot.token_file = None;
                continue;
            }
            let secret = read_secret_file(Path::new(path)).map_err(|detail| BotsError::Io {
                path: PathBuf::from(path),
                source: std::io::Error::new(std::io::ErrorKind::InvalidData, detail),
            })?;
            bot.token = Some(secret);
        }
        Ok(())
    }

    /// 全量校验（一次性收集所有问题，便于 UI/日志一次说清）。
    pub fn validate(&self) -> Result<(), BotsError> {
        let mut errors = Vec::new();

        if self.bots.len() > MAX_BOT_COUNT {
            errors.push(format!(
                "too many bots: {} (limit {MAX_BOT_COUNT})",
                self.bots.len()
            ));
        }

        // 唯一性按**大小写不敏感**判定：避免 `Telegram` / `telegram` 两个实例
        // 在会话 key、target 前缀、授权粒度上造成难以排查的混淆。
        let mut seen_ids: std::collections::HashMap<String, &str> =
            std::collections::HashMap::new();
        let mut seen_credentials: std::collections::HashMap<(&str, &str), &str> =
            std::collections::HashMap::new();

        for bot in &self.bots {
            let canonical = bot.id.to_ascii_lowercase();
            if let Some(previous) = seen_ids.insert(canonical, bot.id.as_str()) {
                errors.push(format!(
                    "duplicate bot id '{}' (already used as '{}': ids are case-insensitive)",
                    bot.id, previous
                ));
            }
            if let Err(message) = validate_identifier("id", &bot.id, MAX_BOT_ID_LEN) {
                errors.push(message);
            }
            // 小写强制：bot_id 参与会话 key / target 前缀 / 指标 label / 授权粒度，
            // 大小写混用会让人以为「同一个 bot」却路由到不同实例。
            if bot.id.chars().any(|c| c.is_ascii_uppercase()) {
                errors.push(format!(
                    "bot id '{}' must be lowercase (only [a-z0-9_-]); \
                     it is used as session key prefix and target prefix",
                    bot.id
                ));
            }
            if let Err(message) = validate_identifier("platform", &bot.platform, MAX_BOT_ID_LEN) {
                errors.push(message);
            }
            if let Some(file) = bot.token_file.as_deref()
                && Path::new(file)
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                errors.push(format!(
                    "bot '{}' tokenFile must not contain '..': {file}",
                    bot.id
                ));
            }
            if let Some(dir) = bot.data_dir.as_deref() {
                let candidate = Path::new(dir);
                if candidate
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    errors.push(format!(
                        "bot '{}' dataDir must not contain '..': {dir}",
                        bot.id
                    ));
                }
            }
            if let Some(fingerprint) = bot.credential_fingerprint()
                && let Some(owner) = seen_credentials.insert(fingerprint, bot.id.as_str())
            {
                errors.push(format!(
                    "bots '{}' and '{}' share the same {} credential (platform tokens must be unique)",
                    owner, bot.id, bot.platform
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(BotsError::Invalid(errors))
        }
    }

    /// 按 id 查找。
    pub fn get(&self, id: &str) -> Option<&BotConfig> {
        self.bots.iter().find(|bot| bot.id == id)
    }

    /// 按 id 查找（可变）。
    pub fn get_mut(&mut self, id: &str) -> Option<&mut BotConfig> {
        self.bots.iter_mut().find(|bot| bot.id == id)
    }

    /// 需要启动的 bot（`enabled == true`）。
    pub fn enabled(&self) -> impl Iterator<Item = &BotConfig> {
        self.bots.iter().filter(|bot| bot.enabled)
    }

    /// 脱敏副本（对外响应）。
    pub fn redacted(&self) -> Self {
        Self {
            version: self.version,
            bots: self.bots.iter().map(BotConfig::redacted).collect(),
        }
    }

    /// 序列化为 YAML（含头部说明；**写入真实凭据**，不可直接返回给 API）。
    pub fn to_yaml(&self) -> Result<String, BotsError> {
        let body = serde_yaml::to_string(self).map_err(|error| BotsError::Parse {
            path: PathBuf::from(BOTS_FILE_NAME),
            message: format!("failed to serialize: {error}"),
        })?;
        Ok(format!(
            "# EasyBot bot 实例配置（唯一真值）\n\
             # 由管理界面或 `easybot bots` 命令维护；权限必须为 0600。\n\
             # 文档：docs/other/rfc-0002-multi-bot-instances.md\n{body}"
        ))
    }

    /// 原子写入（校验 → `.tmp`(0600) → `rename`）。
    ///
    /// 失败时源文件保持不变，调用方负责把内存状态回滚到操作前（D2 热生效语义）。
    pub fn save(&self, path: &Path) -> Result<(), BotsError> {
        self.validate()?;
        let yaml = self.to_yaml()?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| BotsError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        let tmp = tmp_path(path);
        let write_result = (|| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            use std::io::Write;
            file.write_all(yaml.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(source) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(BotsError::Io { path: tmp, source });
        }

        if let Err(source) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(BotsError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
        Ok(())
    }

    /// 从旧版 `gateway.yaml` 的 `adapters:` 平台列表生成 `bots.yaml` 内容（一次性迁移）。
    ///
    /// 只写 `${VAR}` **引用**，绝不写入密钥值；未知平台生成无凭据条目并提示手填。
    pub fn import_legacy<P>(platforms: impl IntoIterator<Item = P>) -> Self
    where
        P: AsRef<str>,
    {
        let mut bots: Vec<BotConfig> = Vec::new();
        for platform in platforms {
            let platform = platform.as_ref().trim().to_ascii_lowercase();
            if platform.is_empty() || bots.iter().any(|b| b.platform == platform) {
                continue;
            }
            let token = LEGACY_CREDENTIAL_VARS
                .iter()
                .find(|(name, _)| *name == platform)
                .and_then(|(_, vars)| vars.last())
                .map(|var| format!("${{{var}}}"));
            bots.push(BotConfig {
                id: platform.clone(),
                platform: platform.clone(),
                enabled: true,
                token,
                token_file: None,
                api_key: None,
                base_url: None,
                extra: serde_json::Value::Null,
                data_dir: Some(format!("bots/{platform}")),
                tags: Vec::new(),
            });
        }
        Self::new(bots)
    }
}

/// 标识符校验（`id` / `platform` 共用规则）：非空、长度、字符集。
fn validate_identifier(field: &str, value: &str, max_len: usize) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("bot {field} must not be empty"));
    }
    if value.len() > max_len {
        return Err(format!(
            "bot {field} '{}' exceeds {max_len} characters",
            value
        ));
    }
    if value == "*" {
        return Err(format!(
            "bot {field} must not be '*' (wildcard bots are forbidden, D3)"
        ));
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "bot {field} '{}' must match [A-Za-z0-9_-] (no ':'/space/path separators)",
            value
        ));
    }
    Ok(())
}

fn tmp_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| BOTS_FILE_NAME.to_string());
    path.with_file_name(format!("{file_name}.tmp"))
}

impl fmt::Display for BotsFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "BotsFile(v{}, {} bots: {:?})",
            self.version,
            self.bots.len(),
            self.bots.iter().map(|b| b.id.as_str()).collect::<Vec<_>>()
        )
    }
}

/// 读取密钥文件（与 `*_FILE` 环境变量同一套安全检查）。
fn read_secret_file(path: &Path) -> Result<String, String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{} must be a regular file, not a symlink",
            path.display()
        ));
    }
    if metadata.len() > 64 * 1024 {
        return Err(format!(
            "{} exceeds the 64 KiB secret size limit",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(format!(
                "{} must not grant group or other permissions (chmod 600)",
                path.display()
            ));
        }
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(format!("{} is empty", path.display()));
    }
    Ok(trimmed.to_string())
}

/// 提示原始 `bots.yaml` 中的字面量凭据（仅提示，不阻断：0600 文件仍是有效选择）。
fn warn_literal_secrets(path: &Path, raw: &str) {
    let mut literal = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if !(trimmed.starts_with("token:") || trimmed.starts_with("apiKey:")) {
            continue;
        }
        let value = trimmed
            .split_once(':')
            .map(|(_, v)| v.trim())
            .unwrap_or_default();
        if value.is_empty() || value.starts_with("${") || value == "\"\"" {
            continue;
        }
        literal.push(trimmed.split(':').next().unwrap_or("token").to_string());
    }
    if !literal.is_empty() {
        tracing::warn!(
            path = %path.display(),
            fields = ?literal,
            "bots.yaml contains literal credentials; prefer ${{VAR}} or tokenFile: so secrets \
             stay out of backups/screenshots"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(id: &str, platform: &str, token: Option<&str>) -> BotConfig {
        BotConfig {
            id: id.to_string(),
            platform: platform.to_string(),
            enabled: true,
            token: token.map(str::to_string),
            token_file: None,
            api_key: None,
            base_url: None,
            extra: serde_json::Value::Null,
            data_dir: None,
            tags: Vec::new(),
        }
    }

    fn path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("easybot-bots-{}-{name}", uuid::Uuid::now_v7()))
    }

    #[test]
    fn parses_minimal_file_with_defaults() {
        let yaml = "bots:\n  - id: telegram\n    platform: telegram\n";
        let file = BotsFile::parse_resolved(Path::new("bots.yaml"), yaml).unwrap();
        assert_eq!(file.version, CURRENT_BOTS_VERSION);
        assert_eq!(file.bots.len(), 1);
        assert!(file.bots[0].enabled);
        assert!(file.bots[0].token.is_none());
    }

    #[test]
    fn rejects_unknown_fields_to_catch_typos() {
        let yaml = "bots:\n  - id: telegram\n    platform: telegram\n    tokne: abc\n";
        let error = BotsFile::parse_resolved(Path::new("bots.yaml"), yaml).unwrap_err();
        assert!(matches!(error, BotsError::Parse { .. }), "got {error:?}");
    }

    #[test]
    fn rejects_newer_version() {
        let yaml = "version: 99\nbots: []\n";
        let error = BotsFile::parse_resolved(Path::new("bots.yaml"), yaml).unwrap_err();
        assert!(matches!(
            error,
            BotsError::UnsupportedVersion { found: 99, .. }
        ));
    }

    #[test]
    fn rejects_bad_identifiers() {
        for (id, expect) in [
            ("", "must not be empty"),
            ("*", "wildcard"),
            ("has space", "[A-Za-z0-9_-]"),
            ("has:colon", "[A-Za-z0-9_-]"),
            ("../escape", "[A-Za-z0-9_-]"),
        ] {
            let file = BotsFile::new(vec![bot(id, "telegram", None)]);
            let error = file.validate().unwrap_err().to_string();
            assert!(error.contains(expect), "id={id:?} got {error}");
        }

        let long_id = "a".repeat(MAX_BOT_ID_LEN + 1);
        let file = BotsFile::new(vec![bot(&long_id, "telegram", None)]);
        assert!(file.validate().unwrap_err().to_string().contains("exceeds"));
    }

    #[test]
    fn rejects_uppercase_ids() {
        let yaml = r#"
version: 1
bots:
  - id: Telegram-Work
    platform: telegram
    token: abc
"#;
        let file: BotsFile = serde_yaml::from_str(yaml).unwrap();
        let error = file.validate().unwrap_err().to_string();
        assert!(error.contains("must be lowercase"), "got {error}");
    }

    #[test]
    fn duplicate_ids_are_case_insensitive() {
        let yaml = r#"
version: 1
bots:
  - id: telegram
    platform: telegram
    token: aaa
  - id: TELEGRAM
    platform: telegram
    token: bbb
"#;
        let file: BotsFile = serde_yaml::from_str(yaml).unwrap();
        let error = file.validate().unwrap_err().to_string();
        assert!(error.contains("case-insensitive"), "got {error}");
    }

    #[test]
    fn rejects_duplicate_ids() {
        let file = BotsFile::new(vec![
            bot("telegram", "telegram", None),
            bot("telegram", "discord", None),
        ]);
        let error = file.validate().unwrap_err().to_string();
        assert!(error.contains("duplicate bot id"), "got {error}");
    }

    #[test]
    fn rejects_shared_platform_credential() {
        let file = BotsFile::new(vec![
            bot("telegram-a", "telegram", Some("same-token")),
            bot("telegram-b", "telegram", Some("same-token")),
        ]);
        let error = file.validate().unwrap_err().to_string();
        assert!(
            error.contains("share the same telegram credential"),
            "got {error}"
        );

        // 不同平台共用同一字符串无害
        let ok = BotsFile::new(vec![
            bot("telegram", "telegram", Some("same-token")),
            bot("discord", "discord", Some("same-token")),
        ]);
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn rejects_data_dir_with_parent_component() {
        let mut cfg = bot("telegram", "telegram", None);
        cfg.data_dir = Some("bots/../../etc".to_string());
        let error = BotsFile::new(vec![cfg]).validate().unwrap_err().to_string();
        assert!(error.contains("must not contain '..'"), "got {error}");
    }

    #[test]
    fn env_reference_resolves_and_empty_becomes_none() {
        let yaml = "bots:\n  - id: telegram\n    platform: telegram\n    token: ${MISSING_TOKEN}\n";
        let resolved = crate::config::resolve_env_vars_with(yaml, |_| None);
        let file = BotsFile::parse_resolved(Path::new("bots.yaml"), &resolved).unwrap();
        assert_eq!(file.bots[0].token, None);
    }

    #[test]
    fn redaction_hides_secrets_but_keeps_presence() {
        let file = BotsFile::new(vec![bot("telegram", "telegram", Some("secret-token"))]);
        let redacted = file.redacted();
        assert_eq!(redacted.bots[0].token.as_deref(), Some(REDACTED_SECRET));
        // 序列化后不应出现明文
        let yaml = redacted.to_yaml().unwrap();
        assert!(!yaml.contains("secret-token"), "yaml leaked secret: {yaml}");
    }

    #[test]
    fn save_and_load_roundtrip_is_atomic_and_private() {
        let dir = path("roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join(BOTS_FILE_NAME);

        let file = BotsFile::new(vec![bot("telegram", "telegram", Some("tok"))]);
        file.save(&file_path).unwrap();

        assert!(file_path.is_file());
        assert!(
            !tmp_path(&file_path).exists(),
            "temp file must be renamed away"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "bots.yaml must be 0600");
        }

        let loaded = BotsFile::load(&file_path).unwrap();
        assert_eq!(loaded, file);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_rejects_invalid_config_and_leaves_no_temp() {
        let dir = path("invalid");
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join(BOTS_FILE_NAME);
        let file = BotsFile::new(vec![bot("*", "telegram", None)]);

        assert!(file.save(&file_path).is_err());
        assert!(!file_path.exists());
        assert!(!tmp_path(&file_path).exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn load_rejects_group_readable_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = path("perms");
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join(BOTS_FILE_NAME);
        BotsFile::new(vec![bot("telegram", "telegram", None)])
            .save(&file_path)
            .unwrap();
        std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let error = BotsFile::load(&file_path).unwrap_err().to_string();
        assert!(error.contains("chmod 600"), "got {error}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn import_legacy_writes_env_references_not_secrets() {
        let file = BotsFile::import_legacy(["telegram", "wechat", "telegram"]);
        assert_eq!(file.bots.len(), 2, "duplicates collapsed");
        assert_eq!(file.bots[0].id, "telegram");
        assert_eq!(file.bots[0].token.as_deref(), Some("${TELEGRAM_BOT_TOKEN}"));
        assert_eq!(file.bots[1].platform, "wechat");
        assert_eq!(file.bots[1].token, None);

        let yaml = file.to_yaml().unwrap();
        assert!(yaml.contains("${TELEGRAM_BOT_TOKEN}"));
    }
}

#[cfg(test)]
mod token_file_tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easybot-tokenfile-{}-{name}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn write_secret(path: &Path, content: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, content).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    /// tokenFile（Docker secrets 场景）优先于 token，且必须是 0600 普通文件。
    #[cfg(unix)]
    #[test]
    fn token_file_is_read_and_replaces_token() {
        let root = dir("read");
        let secret = root.join("telegram-token");
        write_secret(&secret, "123:SECRET\n");

        let bots_file = root.join("bots.yaml");
        let yaml = format!(
            "bots:\n  - id: telegram\n    platform: telegram\n    tokenFile: {}\n",
            secret.display()
        );
        std::fs::write(&bots_file, yaml).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bots_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }

        let file = BotsFile::load(&bots_file).unwrap();
        assert_eq!(file.bots[0].token.as_deref(), Some("123:SECRET"));
        assert!(file.bots[0].token_file.is_some());

        std::fs::remove_dir_all(&root).ok();
    }

    /// 过于宽松的密钥文件权限必须被拒绝（防 group/other 读取）。
    #[cfg(unix)]
    #[test]
    fn token_file_rejects_group_readable_file() {
        use std::os::unix::fs::PermissionsExt;
        let root = dir("perm");
        let secret = root.join("token");
        std::fs::write(&secret, "x").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();

        let bots_file = root.join("bots.yaml");
        std::fs::write(
            &bots_file,
            format!(
                "bots:\n  - id: t\n    platform: telegram\n    tokenFile: {}\n",
                secret.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bots_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error = BotsFile::load(&bots_file).unwrap_err().to_string();
        assert!(error.contains("chmod 600"), "got {error}");

        std::fs::remove_dir_all(&root).ok();
    }

    /// 符号链接必须被拒绝（避免指向任意文件）。
    #[cfg(unix)]
    #[test]
    fn token_file_rejects_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let root = dir("symlink");
        let real = root.join("real");
        std::fs::write(&real, "x").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let bots_file = root.join("bots.yaml");
        std::fs::write(
            &bots_file,
            format!(
                "bots:\n  - id: t\n    platform: telegram\n    tokenFile: {}\n",
                link.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bots_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error = BotsFile::load(&bots_file).unwrap_err().to_string();
        assert!(error.contains("symlink"), "got {error}");

        std::fs::remove_dir_all(&root).ok();
    }
}
