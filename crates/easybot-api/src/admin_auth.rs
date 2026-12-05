//! 管理后台密码（支持在 Web 上改密并持久化）。
//!
//! 设计：
//! - **默认**仍用配置/环境变量里的明文密码（`EASYBOT_ADMIN_PASSWORD` 或
//!   `gateway.yaml` 的 `server.adminPassword`）—— 兼容既有部署；
//! - 在管理后台改过密码后，读取 `{config_dir}/secrets/admin_password.hash`
//!   （Argon2id PHC 串，0600），**优先生效**；
//! - 明文密码永不落盘，改密接口要求先验证当前密码。

use std::path::{Path, PathBuf};

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};

/// 改密失败原因（映射为 400/403）。
#[derive(Debug)]
pub enum ChangePasswordError {
    /// 当前密码不正确。
    WrongPassword,
    /// 新密码不满足要求。
    Weak(String),
    /// 写入失败。
    Io(String),
}

impl std::fmt::Display for ChangePasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPassword => write!(f, "当前密码不正确"),
            Self::Weak(detail) => write!(f, "{detail}"),
            Self::Io(detail) => write!(f, "保存新密码失败：{detail}"),
        }
    }
}

/// 管理后台密码校验器。
pub struct AdminAuth {
    /// 启动配置里的明文密码（可能为空 = 管理后台未启用）。
    configured: String,
    /// 改密后写入的 PHC 串（文件优先）。
    stored_hash: std::sync::RwLock<Option<String>>,
    /// 哈希文件路径。
    hash_path: PathBuf,
}

impl AdminAuth {
    /// 从配置初始化：若存在哈希文件则优先使用（并忽略配置里的明文）。
    pub fn load(configured: String, hash_path: PathBuf) -> Self {
        let stored = std::fs::read_to_string(&hash_path)
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        if stored.is_some() {
            tracing::info!(
                path = %hash_path.display(),
                "admin password loaded from hash file (overrides config value)"
            );
        }
        Self {
            configured,
            stored_hash: std::sync::RwLock::new(stored),
            hash_path,
        }
    }

    /// 是否配置了任何形式的密码（都没有则管理后台不可登录）。
    pub fn is_configured(&self) -> bool {
        !self.configured.is_empty()
            || self
                .stored_hash
                .read()
                .map(|guard| guard.is_some())
                .unwrap_or(false)
    }

    /// 换一个哈希文件路径（启动流程在拿到真实 `--dir` / `EASYBOT_HOME` 后调用）。
    ///
    /// **保留**配置里的明文密码，只是改从新路径读哈希文件。
    pub fn relocate(&self, hash_path: PathBuf) -> Self {
        Self::load(self.configured.clone(), hash_path)
    }

    /// 密码来源（诊断/UI 展示用）：`file` = 页面改过，`config` = 配置/env。
    pub fn source(&self) -> &'static str {
        if self
            .stored_hash
            .read()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
        {
            "file"
        } else {
            "config"
        }
    }

    /// 校验候选密码。
    pub fn verify(&self, candidate: &str) -> bool {
        let stored = self.stored_hash.read().ok().and_then(|guard| guard.clone());
        if let Some(phc) = stored {
            return match PasswordHash::new(&phc) {
                Ok(parsed) => Argon2::default()
                    .verify_password(candidate.as_bytes(), &parsed)
                    .is_ok(),
                Err(error) => {
                    tracing::error!(%error, "stored admin password hash is malformed");
                    false
                }
            };
        }
        // 与旧行为一致：配置明文用**常数时间**比较
        constant_time_eq(candidate.as_bytes(), self.configured.as_bytes())
    }

    /// 修改密码：验证当前 → 哈希新密码 → 原子写文件（0600）→ 生效。
    pub fn change(&self, current: &str, new: &str) -> Result<(), ChangePasswordError> {
        if !self.verify(current) {
            return Err(ChangePasswordError::WrongPassword);
        }
        validate_new_password(new)?;

        // argon2 0.6：`hash_password` 内部用 getrandom 生成随机 salt（无需显式 salt）
        let phc = Argon2::default()
            .hash_password(new.as_bytes())
            .map_err(|error| ChangePasswordError::Io(error.to_string()))?
            .to_string();

        write_hash_file(&self.hash_path, &phc)
            .map_err(|error| ChangePasswordError::Io(error.to_string()))?;
        if let Ok(mut guard) = self.stored_hash.write() {
            *guard = Some(phc);
        }
        Ok(())
    }
}

/// 新密码规则：8–1024 字节、不能与用户名等平凡串相同。
fn validate_new_password(password: &str) -> Result<(), ChangePasswordError> {
    let len = password.len();
    if len < 8 {
        return Err(ChangePasswordError::Weak("新密码至少 8 个字符".to_string()));
    }
    if len > 1024 {
        return Err(ChangePasswordError::Weak(
            "新密码不能超过 1024 字节".to_string(),
        ));
    }
    if password.trim().is_empty() {
        return Err(ChangePasswordError::Weak("新密码不能为空".to_string()));
    }
    if password.eq_ignore_ascii_case("password") || password == "12345678" {
        return Err(ChangePasswordError::Weak(
            "新密码太常见，请换一个".to_string(),
        ));
    }
    Ok(())
}

/// 原子写哈希文件：目录 0700、文件 0600、先写 tmp 再 rename。
fn write_hash_file(path: &Path, phc: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_extension("tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        use std::io::Write;
        file.write_all(phc.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// 常数时间字节比较（防时序侧信道）。
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut result: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        result |= x ^ y;
    }
    result == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(dir: &str) -> AdminAuth {
        let root =
            std::env::temp_dir().join(format!("easybot-admin-auth-{dir}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        AdminAuth::load(
            "initial-pass".to_string(),
            root.join("secrets/admin_password.hash"),
        )
    }

    #[test]
    fn verifies_configured_password() {
        let auth = auth("verify");
        assert!(auth.verify("initial-pass"));
        assert!(!auth.verify("nope"));
        assert_eq!(auth.source(), "config");
    }

    #[test]
    fn rejects_wrong_current_password() {
        let auth = auth("wrong-current");
        let error = auth.change("bad", "brand-new-pass").unwrap_err();
        assert!(matches!(error, ChangePasswordError::WrongPassword));
    }

    #[test]
    fn rejects_weak_password() {
        let auth = auth("weak");
        assert!(matches!(
            auth.change("initial-pass", "short").unwrap_err(),
            ChangePasswordError::Weak(_)
        ));
    }

    #[test]
    fn change_persists_hash_and_overrides_config() {
        let auth = auth("change");
        auth.change("initial-pass", "brand-new-pass").unwrap();
        assert!(auth.verify("brand-new-pass"));
        assert!(!auth.verify("initial-pass"), "旧密码必须失效");
        assert_eq!(auth.source(), "file");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(auth.hash_path.clone()).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        // 重新加载（模拟重启）后仍然有效
        let reloaded = AdminAuth::load("initial-pass".to_string(), auth.hash_path.clone());
        assert!(reloaded.verify("brand-new-pass"));
        assert_eq!(reloaded.source(), "file");

        std::fs::remove_dir_all(auth.hash_path.parent().unwrap().parent().unwrap()).ok();
    }
}
