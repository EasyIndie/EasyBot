//! 安装信任判定优先级（E3 / #263）
//!
//! 固定顺序（§4.3）：
//! 1. 命中撤销列表 → **拒绝**
//! 2. 发布者身份不可信 → 拒绝
//! 3. 签名或摘要不匹配 → 拒绝
//! 4. 密钥轮换链不可信 → 拒绝
//! 5. 撤销列表过期 → 按离线分级策略处理
//! 6. 其余满足 → 允许
//!
//! 生产模式策略优先于普通离线安装策略；管理员可显式调整策略，
//! **但不能覆盖本地已确认的撤销记录**（第 1 条永远先行）。

/// 安装信任失败原因（顺序即优先级）
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TrustFailure {
    /// 命中撤销列表
    #[error("publisher key is revoked")]
    Revoked,
    /// 发布者不可信（未显式信任 / 未知发布者）
    #[error("publisher is not trusted")]
    UntrustedPublisher,
    /// 签名或摘要不匹配
    #[error("signature or artifact digest mismatch")]
    BadSignatureOrDigest,
    /// 密钥轮换链不可信
    #[error("key rotation chain is not trusted")]
    UntrustedRotationChain,
    /// 撤销列表过期（生产模式默认拒绝）
    #[error("revocation list is stale")]
    StaleRevocationList,
}

/// 插件来源分类（离线分级用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginOrigin {
    /// 官方插件（宿主内置公钥）
    Official,
    /// 已信任第三方（原可信公钥/已信任发布者）
    TrustedThirdParty,
    /// 普通/未知来源
    Ordinary,
}

/// 离线过期时的处理等级
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfflineGrade {
    /// 允许安装但提示"撤销状态未验证"
    AllowWithWarning,
    /// 拒绝（生产模式默认）
    Deny,
}

/// 安装信任判定输入
#[derive(Debug, Clone, Copy)]
pub struct InstallTrustInput {
    /// 该发布者 + 公钥是否受信任
    pub publisher_trusted: bool,
    /// 该发布者 + 公钥是否已撤销
    pub revoked: bool,
    /// 签名与产物摘要是否通过
    pub signature_ok: bool,
    /// 密钥轮换链是否可信（无轮换 = true）
    pub rotation_ok: bool,
    /// 撤销列表是否过期/陈旧
    pub revocation_list_stale: bool,
    /// 生产模式
    pub production_mode: bool,
    /// 管理员显式允许在过期列表下安装（不能覆盖已确认撤销）
    pub allow_stale_offline: bool,
    /// 来源分类
    pub origin: PluginOrigin,
}

/// 判定安装信任（固定优先级）
pub fn evaluate_install_trust(input: &InstallTrustInput) -> Result<(), TrustFailure> {
    if input.revoked {
        return Err(TrustFailure::Revoked);
    }
    if !input.publisher_trusted {
        return Err(TrustFailure::UntrustedPublisher);
    }
    if !input.signature_ok {
        return Err(TrustFailure::BadSignatureOrDigest);
    }
    if !input.rotation_ok {
        return Err(TrustFailure::UntrustedRotationChain);
    }
    if input.revocation_list_stale && grade_stale_offline(input) == OfflineGrade::Deny {
        return Err(TrustFailure::StaleRevocationList);
    }
    Ok(())
}

/// 撤销列表过期时的离线分级（生产模式策略优先于普通离线安装策略）
pub fn grade_stale_offline(input: &InstallTrustInput) -> OfflineGrade {
    if input.allow_stale_offline && !input.production_mode {
        return OfflineGrade::AllowWithWarning;
    }
    if input.production_mode {
        return OfflineGrade::Deny;
    }
    match input.origin {
        PluginOrigin::Official | PluginOrigin::TrustedThirdParty | PluginOrigin::Ordinary => {
            OfflineGrade::AllowWithWarning
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_input() -> InstallTrustInput {
        InstallTrustInput {
            publisher_trusted: true,
            revoked: false,
            signature_ok: true,
            rotation_ok: true,
            revocation_list_stale: false,
            production_mode: false,
            allow_stale_offline: false,
            origin: PluginOrigin::TrustedThirdParty,
        }
    }

    #[test]
    fn priority_order_is_fixed() {
        // 撤销优先于一切
        let mut i = ok_input();
        i.revoked = true;
        i.publisher_trusted = false;
        i.signature_ok = false;
        assert_eq!(evaluate_install_trust(&i), Err(TrustFailure::Revoked));

        // 不可信优先于签名
        let mut i = ok_input();
        i.publisher_trusted = false;
        i.signature_ok = false;
        assert_eq!(
            evaluate_install_trust(&i),
            Err(TrustFailure::UntrustedPublisher)
        );

        // 签名优先于轮换链
        let mut i = ok_input();
        i.signature_ok = false;
        i.rotation_ok = false;
        assert_eq!(
            evaluate_install_trust(&i),
            Err(TrustFailure::BadSignatureOrDigest)
        );

        // 轮换链优先于列表过期
        let mut i = ok_input();
        i.rotation_ok = false;
        i.revocation_list_stale = true;
        assert_eq!(
            evaluate_install_trust(&i),
            Err(TrustFailure::UntrustedRotationChain)
        );
    }

    #[test]
    fn expired_list_denied_in_production_allowed_offline() {
        let mut i = ok_input();
        i.revocation_list_stale = true;
        assert_eq!(evaluate_install_trust(&i), Ok(()));

        i.production_mode = true;
        assert_eq!(
            evaluate_install_trust(&i),
            Err(TrustFailure::StaleRevocationList)
        );

        // 管理员显式调整策略：生产模式下仍不可降级（生产优先）
        i.allow_stale_offline = true;
        assert_eq!(
            evaluate_install_trust(&i),
            Err(TrustFailure::StaleRevocationList)
        );

        // 非生产 + 显式允许 → 允许（带警告）
        i.production_mode = false;
        assert_eq!(evaluate_install_trust(&i), Ok(()));
    }

    #[test]
    fn revoked_beats_admin_override() {
        let mut i = ok_input();
        i.revoked = true;
        i.allow_stale_offline = true;
        assert_eq!(evaluate_install_trust(&i), Err(TrustFailure::Revoked));
    }
}
