//! 内置角色模板（RBAC-lite，第五类 Phase 3）
//!
//! 「角色」是创建 API Key 时的**权限集合模板**：服务端单一真值，CLI/API/管理后台共用。
//! 角色在创建时展开写入 `api_keys.permissions` 并记录 `api_keys.role`（回显/轮换保留），
//! 鉴权仍在 `required_permission()`（per-Key 权限列表），不引入多用户登录体系。

use serde::Serialize;

/// 角色定义（名称 + 说明 + 权限集合）
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RoleInfo {
    /// 角色名（小写 ASCII，如 `admin` / `operator` / `developer` / `viewer`）
    pub name: &'static str,
    /// 说明（ASCII，供 API/CLI/UI 展示）
    pub description: &'static str,
    /// 展开后的权限名列表（`["*"]` 表示全部权限）
    pub permissions: Vec<&'static str>,
}

/// 内置角色表（顺序即展示顺序：权限从大到小）
pub const BUILTIN_ROLES: &[(&str, &str, &[&str])] = &[
    ("admin", "Full access (equivalent to *)", &["*"]),
    (
        "operator",
        "Day-to-day operations: messages, sessions, bots and read-only plugins/system",
        &[
            "messagesread",
            "messagessend",
            "sessionsread",
            "sessionsmanage",
            "adaptersread",
            "adaptersmanage",
            "websocketconnect",
            "pluginsread",
            "systemread",
        ],
    ),
    (
        "developer",
        "Integration work: read/send messages and read adapters/sessions",
        &[
            "messagesread",
            "messagessend",
            "sessionsread",
            "adaptersread",
            "websocketconnect",
        ],
    ),
    (
        "viewer",
        "Read-only access to messages, sessions, adapters and system info",
        &[
            "messagesread",
            "sessionsread",
            "adaptersread",
            "systemread",
            "websocketconnect",
        ],
    ),
];

/// 全部内置角色的信息列表（`/api-key-types` 返回）
pub fn list_roles() -> Vec<RoleInfo> {
    BUILTIN_ROLES
        .iter()
        .map(|(name, description, perms)| RoleInfo {
            name,
            description,
            permissions: perms.to_vec(),
        })
        .collect()
}

/// 角色名 → 权限集合；未知角色返回 `None`
pub fn role_permissions(name: &str) -> Option<Vec<String>> {
    let normalized = name.trim().to_ascii_lowercase();
    BUILTIN_ROLES
        .iter()
        .find(|(role, _, _)| *role == normalized)
        .map(|(_, _, perms)| perms.iter().map(|p| (*p).to_string()).collect())
}

/// 角色名是否合法
pub fn is_known_role(name: &str) -> bool {
    role_permissions(name).is_some()
}

/// 全部内置角色名
pub fn role_names() -> Vec<&'static str> {
    BUILTIN_ROLES.iter().map(|(name, _, _)| *name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_known_and_permission_sets_are_valid() {
        let valid: Vec<String> = {
            let mut names: Vec<String> = crate::auth::permissions::all_permission_names()
                .into_iter()
                .map(String::from)
                .collect();
            names.push("*".to_string());
            names
        };
        for role in role_names() {
            let perms = role_permissions(role).unwrap_or_else(|| panic!("role {role}"));
            assert!(
                !perms.is_empty(),
                "role {role} must grant at least one permission"
            );
            for p in perms {
                assert!(
                    valid.contains(&p),
                    "role {role} grants unknown permission {p}"
                );
            }
        }
        assert_eq!(role_permissions("ADMIN").unwrap(), vec!["*".to_string()]);
        assert!(role_permissions("nope").is_none());
    }
}
