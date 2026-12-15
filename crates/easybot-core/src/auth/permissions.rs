//! 权限管理
//!
//! 提供细粒度权限位标志和权限检查函数。
//! API Key 的 `permissions` 字段支持 `"*"` 通配符授予全部权限。

use crate::types::error::GatewayError;

/// 权限位标志
///
/// 每个受保护路由需要特定权限。`"*"` 通配符授予所有权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    /// 读取消息历史
    MessagesRead,
    /// 发送/编辑/删除消息
    MessagesSend,
    /// 查看适配器列表和状态
    AdaptersRead,
    /// 启动/停止适配器
    AdaptersManage,
    /// 读取配置
    ConfigRead,
    /// 修改配置（热重载）
    ConfigWrite,
    /// 查看会话列表和详情
    SessionsRead,
    /// 删除会话
    SessionsManage,
    /// 建立 WebSocket 连接
    WebSocketConnect,
    /// 管理 API Key（创建/列出/吊销）
    ApiKeysManage,
    /// 读取 Prometheus 指标
    MetricsRead,
    /// Read the management audit ledger
    AuditRead,
    /// Read the durable usage ledger for billing reconciliation
    BillingRead,
    /// Write normalized, idempotent events from a trusted payment bridge
    BillingWrite,
    /// Read application logs, which may contain customer metadata
    LogsRead,
    /// Read host resource and runtime information
    SystemRead,
    /// 查看已安装插件与市场目录
    PluginsRead,
    /// 安装/卸载/启停/信任插件
    PluginsManage,
}

/// 所有权限的规范名（= `Debug` 小写，`require_permission` 的匹配格式）。
pub fn all_permission_names() -> Vec<&'static str> {
    [
        Permission::MessagesRead,
        Permission::MessagesSend,
        Permission::AdaptersRead,
        Permission::AdaptersManage,
        Permission::ConfigRead,
        Permission::ConfigWrite,
        Permission::SessionsRead,
        Permission::SessionsManage,
        Permission::WebSocketConnect,
        Permission::ApiKeysManage,
        Permission::MetricsRead,
        Permission::AuditRead,
        Permission::BillingRead,
        Permission::BillingWrite,
        Permission::LogsRead,
        Permission::SystemRead,
        Permission::PluginsRead,
        Permission::PluginsManage,
    ]
    .iter()
    .map(|p| permission_canonical_name(*p))
    .collect()
}

/// 权限的规范名（`Debug` 小写）：`MessagesSend` → `messagessend`。
pub fn permission_canonical_name(permission: Permission) -> &'static str {
    match permission {
        Permission::MessagesRead => "messagesread",
        Permission::MessagesSend => "messagessend",
        Permission::AdaptersRead => "adaptersread",
        Permission::AdaptersManage => "adaptersmanage",
        Permission::ConfigRead => "configread",
        Permission::ConfigWrite => "configwrite",
        Permission::SessionsRead => "sessionsread",
        Permission::SessionsManage => "sessionsmanage",
        Permission::WebSocketConnect => "websocketconnect",
        Permission::ApiKeysManage => "apikeysmanage",
        Permission::MetricsRead => "metricsread",
        Permission::AuditRead => "auditread",
        Permission::BillingRead => "billingread",
        Permission::BillingWrite => "billingwrite",
        Permission::LogsRead => "logsread",
        Permission::SystemRead => "systemread",
        Permission::PluginsRead => "pluginsread",
        Permission::PluginsManage => "pluginsmanage",
    }
}

/// 解析用户输入的权限名（大小写/分隔符不敏感）：`messages:send` → `messagessend`。
///
/// `*` 原样返回（全部权限）。未知名字返回错误并列出候选，便于 CLI/UI 提示。
pub fn parse_permission_name(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed == "*" {
        return Ok("*".to_string());
    }
    let normalized: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if normalized.is_empty() {
        return Err("empty permission name".to_string());
    }
    if all_permission_names().contains(&normalized.as_str()) {
        return Ok(normalized);
    }
    Err(format!(
        "unknown permission '{input}' (valid: *) or {}",
        all_permission_names().join(", ")
    ))
}

/// 检查 AuthInfo 是否持有所需权限
///
/// `"*"` 通配符或对应的权限名称均视为授权通过。
/// 权限名称匹配不区分大小写。
pub fn require_permission(
    auth: &crate::auth::AuthInfo,
    required: Permission,
) -> Result<(), GatewayError> {
    let perm_name = format!("{:?}", required).to_lowercase();
    if auth.permissions.contains(&"*".to_string())
        || auth
            .permissions
            .iter()
            .any(|p| p.to_lowercase() == perm_name)
    {
        Ok(())
    } else {
        Err(GatewayError::localized(
            403,
            "FORBIDDEN",
            "permission_required",
            format!("Forbidden: missing permission {perm_name}"),
            serde_json::json!({ "perm": perm_name }),
        ))
    }
}

/// Whether this principal is an explicitly global administrator.
///
/// Target grants constrain ordinary caller subjects. A principal carrying the
/// existing all-permissions wildcard is the management plane itself and may
/// inspect or operate on every target without one grant row per ephemeral
/// admin-session key.
pub fn has_global_target_access(auth: &crate::auth::AuthInfo) -> bool {
    auth.permissions.iter().any(|permission| permission == "*")
}
