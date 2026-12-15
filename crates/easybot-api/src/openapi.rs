//! OpenAPI 规范文档
//!
//! 定义 EasyBot API 的 OpenAPI 3.1 规范，自动从路由处理函数和数据结构生成。
//! 通过 utoipa 的宏标注自动收集所有端点和类型定义。

use crate::routes;
use utoipa::openapi::Content;
use utoipa::openapi::SecurityRequirement;
use utoipa::openapi::path::Operation;
use utoipa::openapi::response::ResponseBuilder;
use utoipa::openapi::schema::Ref;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

/// OpenAPI 修改器：添加 Bearer Token 安全方案
struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "ApiKeyAuth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("eb_xxxx")
                        .description(Some(String::from(
                            "输入完整的 Bearer token，例如 `Bearer eb_xxxxxxxxxxxx`",
                        )))
                        .build(),
                ),
            );
        }
        let req = SecurityRequirement::new("ApiKeyAuth", Vec::<String>::new());
        openapi.security = Some(vec![req]);

        for path in ["/api/v1/health", "/api/v1/live", "/api/v1/ready"] {
            if let Some(operation) = openapi
                .paths
                .paths
                .get_mut(path)
                .and_then(|item| item.get.as_mut())
            {
                operation.security = Some(Vec::new());
            }
        }
        if let Some(operation) = openapi
            .paths
            .paths
            .get_mut("/admin/login")
            .and_then(|item| item.post.as_mut())
        {
            operation.security = Some(Vec::new());
        }
        if let Some(operation) = openapi
            .paths
            .paths
            .get_mut("/api/v1/ws")
            .and_then(|item| item.get.as_mut())
        {
            operation.security = Some(Vec::new());
        }

        fn add_standard_errors(operation: &mut Operation) {
            for (status, description) in [
                ("401", "Missing, invalid, expired, or revoked API key"),
                ("403", "API key lacks the required permission"),
                ("429", "Global, IP, or subject quota exceeded"),
                ("500", "Internal operation failed"),
                (
                    "503",
                    "Durable metering, quota, storage, or adapter unavailable",
                ),
            ] {
                operation
                    .responses
                    .responses
                    .entry(status.into())
                    .or_insert_with(|| {
                        ResponseBuilder::new()
                            .description(description)
                            .content(
                                "application/json",
                                Content::new(Some(Ref::from_schema_name("ApiErrorResponse"))),
                            )
                            .build()
                            .into()
                    });
            }
        }
        for item in openapi.paths.paths.values_mut() {
            for operation in [
                item.get.as_mut(),
                item.put.as_mut(),
                item.post.as_mut(),
                item.delete.as_mut(),
                item.patch.as_mut(),
            ]
            .into_iter()
            .flatten()
            {
                // None means this operation inherits the global Bearer scheme.
                if operation.security.is_none() {
                    add_standard_errors(operation);
                }
            }
        }
    }
}

/// 生成 EasyBot API 的 OpenAPI 文档定义
///
/// 用宏共享公共部分（info/paths/schemas/tags），并按 feature 追加插件路径
/// （`routes::plugins` 模块本身 cfg-gated，无法在单个 `#[openapi]` 内条件引用）。
/// 调用语法：`openapi_attrs! { paths(<插件路径>...) schemas(<插件 schema>...) }`，两组均允许为空。
macro_rules! openapi_attrs {
    (paths($($ppath:path),*) schemas($($pschema:path),*)) => {
        #[derive(OpenApi)]
        #[openapi(
            info(
                title = "EasyBot API",
                description = "EasyBot 即时通信网关服务 API\n\n\
                    EasyBot 是一个独立的 IM 网关服务，连接多个即时通信平台（Telegram、Discord 等），\n\
                    对外提供统一的 REST API 和 WebSocket 实时事件推送。\n\n\
                    ## 目标格式\n\
                    所有涉及消息发送的接口，目标格式为 `platform:chatId`，例如 `telegram:123456789`。\n\n\
                    ## 认证\n\
                    除 health/live/ready 与管理员密码登录外，REST API 请求需要携带 API Key。\n\
                    WebSocket 在连接后的第一条应用消息中发送 API Key，不使用 HTTP Bearer 握手。\n\
                    认证方式：在 HTTP Header 中添加 `Authorization: Bearer <api-key>`。\n\
                    在 Swagger UI 中点击右上角的 **Authorize** 按钮，输入 API Key（如 `eb_xxxxxxxx`）即可。",
                version = env!("CARGO_PKG_VERSION"),
                license(name = "GPL-3.0"),
            ),
            modifiers(&SecurityAddon),
            servers((url = "/", description = "Current origin (HTTPS in production)")),
            paths(
                routes::health::health_check,
                routes::health::live,
                routes::health::ready,
                routes::adapters::start_adapter,
                routes::adapters::stop_adapter,
                routes::adapters::adapter_status,
                routes::bots::list_bot_platforms,
                routes::bots::list_bots,
                routes::bots::create_bot,
                routes::bots::get_bot,
                routes::bots::repair_bot,
                routes::bots::get_bot_login,
                routes::bots::cleanup_bots,
                routes::bots::update_bot,
                routes::bots::delete_bot,
                routes::bots::start_bot,
                routes::bots::stop_bot,
                routes::messages::send_message,
                routes::messages::batch_send,
                routes::messages::answer_callback,
                routes::messages::list_deliveries,
                routes::messages::reconcile_delivery,
                routes::messages::edit_message,
                routes::messages::delete_message,
                routes::messages::message_history,
                routes::sessions::list_sessions,
                routes::sessions::get_session,
                routes::sessions::update_session,
                routes::sessions::delete_session,
                routes::sessions::batch_delete_sessions,
                routes::sessions::export_session_data,
                routes::chats::list_chats,
                routes::chats::get_chat,
                routes::config::get_config,
                routes::config::update_config,
                routes::ws::ws_handler,
                // Admin — API Key 管理
                routes::admin::list_api_keys,
                routes::admin::create_api_key,
                routes::admin::revoke_api_key,
                routes::admin::rotate_api_key,
                routes::admin::list_rotation_transitions,
                routes::admin::reconcile_rotation_transition,
                routes::admin::purge_api_key,
                // 调试 = 服务端模拟（不需要明文 Key）
                routes::apikey_debug::debug_api_key,
                routes::admin::list_api_key_types,
                routes::admin::list_audit_events,
                routes::admin::list_usage,
                routes::admin::list_target_grants,
                routes::admin::create_target_grant,
                routes::admin::delete_target_grant,
                routes::billing::create_billing_event,
                routes::billing::list_billing_events,
                routes::admin::admin_login,
                routes::admin::admin_logout,
                routes::admin::change_admin_password,
                // System
                routes::system::system_info,
                // Version update check
                routes::update::update_check,
                // Logs
                routes::logs::log_entries,
                // Rules（声明式规则包，E13）
                routes::rules::list_rules,
                routes::rules::list_rule_hits,
                routes::rules::reload_rules,
                // Plugins（plugin-system 特性）
                $($ppath,)*
            ),
            components(
                schemas(
                    // Admin — API Keys
                    routes::admin::ApiKeyResponse,
                    routes::admin::CreateApiKeyRequest,
                    routes::admin::CreateApiKeyResponse,
                    routes::admin::RotateApiKeyRequest,
                    routes::admin::ReconcileRotationRequest,
                    routes::admin::RotationReconcileResponse,
                    easybot_core::auth::ApiKeyRotationTransition,
                    routes::admin::RevokeResponse,
                    routes::admin::ApiKeyTypesResponse,
                    routes::admin::AuditEventsResponse,
                    easybot_core::auth::AuditEvent,
                    routes::admin::UsageQuery,
                    routes::admin::UsageResponse,
                    easybot_core::auth::UsageRecord,
                    easybot_core::auth::TargetGrant,
                    routes::admin::CreateTargetGrantRequest,
                    routes::admin::DeleteTargetGrantResponse,
                    routes::billing::CreateBillingEventRequest,
                    routes::billing::BillingEventWriteResponse,
                    routes::billing::BillingEventQuery,
                    routes::billing::BillingEventsResponse,
                    easybot_core::auth::BillingEvent,
                    routes::admin::LoginRequest,
                    routes::admin::ChangeAdminPasswordRequest,
                    routes::admin::ChangeAdminPasswordResponse,
                    routes::admin::LoginResponse,
                    // Health
                    routes::health::HealthResponse,
                    routes::health::AdapterSummary,
                    routes::health::SessionSummary,
                    routes::health::ProbeResponse,
                    routes::health::ReadinessResponse,
                    // Adapters
                    routes::bots::BotPlatformsResponse,
                    routes::bots::BotLoginResponse,
                    routes::bots::CleanupBotsRequest,
                    routes::bots::CleanupBotsResponse,
                    routes::bots::CleanupCandidateItem,
                    routes::bots::BotPlatformItem,
                    // Messages
                    routes::messages::SendMessageRequest,
                    routes::messages::BatchSendRequest,
                    routes::messages::EditMessageRequest,
                    routes::messages::DeleteMessageRequest,
                    routes::messages::MessageHistoryParams,
                    routes::messages::MessageHistoryResponse,
                    // Core types (API-facing)
                    easybot_core::types::message::InboundMessage,
                    easybot_core::types::message::OutboundMessage,
                    easybot_core::types::message::SendTextParams,
                    easybot_core::types::message::SendMediaParams,
                    easybot_core::types::message::SendInteractiveParams,
                    easybot_core::types::message::EditMessageParams,
                    easybot_core::types::message::SendResult,
                    easybot_core::types::message::EditResult,
                    easybot_core::types::message::DeleteResult,
                    easybot_core::types::message::ChatType,
                    easybot_core::types::message::ParseMode,
                    easybot_core::types::message::MessageSender,
                    easybot_core::types::message::MessageType,
                    easybot_core::types::message::MentionInfo,
                    easybot_core::types::message::SenderRole,
                    easybot_core::types::message::MediaAttachment,
                    easybot_core::types::message::MediaType,
                    easybot_core::types::message::CommandData,
                    easybot_core::types::message::CallbackData,
                    easybot_core::types::message::MessageReference,
                    easybot_core::types::message::InlineKeyboard,
                    easybot_core::types::message::KeyboardRow,
                    easybot_core::types::message::Button,
                    easybot_core::types::message::CallbackEvent,
                    easybot_core::types::message::ChatInfo,
                    easybot_core::types::message::ChatFilter,
                    // Session
                    easybot_core::types::session::Session,
                    easybot_core::types::session::SessionSource,
                    easybot_core::types::session::ResetPolicy,
                    routes::sessions::UpdateSessionRequest,
                    routes::sessions::BatchDeleteRequest,
                    routes::sessions::BatchDeleteResponse,
                    // API Key 调试（服务端模拟，响应不含密钥材料）
                    routes::apikey_debug::DebugRequest,
                    routes::apikey_debug::DebugResponse,
                    routes::apikey_debug::DebugCheck,
                    routes::apikey_debug::DebugKeyView,
                    // Adapter
                    easybot_core::types::adapter::AdapterConfig,
                    easybot_core::types::adapter::AdapterStatusSummary,
                    easybot_core::types::adapter::AdapterState,
                    easybot_core::types::adapter::Capability,
                    easybot_core::types::adapter::CapabilityName,
                    easybot_core::types::adapter::CapabilityLimits,
                    easybot_core::types::adapter::HealthStatus,
                    easybot_core::types::adapter::HealthReport,
                    easybot_core::types::adapter::BotInfo,
                    easybot_core::types::adapter::AdapterRuntimeConfig,
                    // Config
                    easybot_core::types::config::GatewayConfig,
                    easybot_core::types::config::ServerConfig,
                    easybot_core::types::config::ApiConfig,
                    easybot_core::types::config::WebSocketConfig,
                    easybot_core::types::config::StorageConfig,
                    easybot_core::types::config::LoggingConfig,
                    easybot_core::types::config::TlsConfig,
                    easybot_core::types::config::WebhookConfig,
                    // Event
                    easybot_core::types::event::GatewayEvent,
                    easybot_core::types::event::EventMetadata,
                    // Error
                    easybot_core::types::error::ApiErrorResponse,
                    easybot_core::types::error::ApiErrorDetail,
                    // Update check
                    routes::update::UpdateCheckResponse,
                    // Logs
                    routes::logs::LogQuery,
                    // Rules
                    routes::rules::RulePackItem,
                    routes::rules::RulePackErrorItem,
                    routes::rules::RulesResponse,
                    routes::rules::RuleHitItem,
                    routes::rules::RuleHitsResponse,
                    routes::rules::RuleHitsQuery,
                    // Plugins（plugin-system 特性）
                    $($pschema,)*
                )
            ),
            tags(
                (name = "Health", description = "服务健康检查"),
                (name = "Adapters", description = "按 transport 类型启停/查询（脚本与诊断用；实例管理见 Bots）"),
                (name = "Messages", description = "消息发送与管理"),
                (name = "Sessions", description = "会话管理"),
                (name = "Chats", description = "聊天信息查询"),
                (name = "Config", description = "网关配置管理"),
                (name = "WebSocket", description = "WebSocket 实时事件推送"),
                (name = "API Keys", description = "API Key 管理（创建/列出/吊销/删除）"),
                (name = "System", description = "系统信息查询"),
                (name = "Logs", description = "日志查询"),
                (name = "Admin", description = "管理后台登录"),
                (name = "Plugins", description = "插件管理（安装/卸载/启停/市场目录）"),
                (name = "Rules", description = "声明式规则包（Guard/Transform/Observe）与命中日志"),
            )
        )]
        pub struct ApiDoc;
    };
}

#[cfg(feature = "plugin-system")]
openapi_attrs! {
    paths(
        routes::plugins::list_plugins,
        routes::plugins::catalog_plugins,
        routes::plugins::install_plugin,
        routes::plugins::uninstall_plugin,
        routes::plugins::enable_plugin,
        routes::plugins::disable_plugin,
        routes::plugins::check_update,
        routes::plugins::get_revocations,
        routes::plugins::refresh_revocations
    )
    schemas(
        routes::plugins::PluginsListResponse,
        routes::plugins::PluginItem,
        routes::plugins::CatalogResponse,
        routes::plugins::CatalogItem,
        routes::plugins::CatalogQuery,
        routes::plugins::PluginInstallRequest,
        routes::plugins::PluginInstallResponse,
        routes::plugins::CapabilityEvidenceItem,
        routes::plugins::NegotiationItem,
        routes::plugins::CheckUpdateItem,
        routes::plugins::CheckUpdateResponse,
        routes::plugins::RevocationStatusResponse,
        routes::plugins::RevocationRefreshResponse
    )
}

#[cfg(not(feature = "plugin-system"))]
openapi_attrs! { paths() schemas() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_requirements_match_router_authentication() {
        let document = ApiDoc::openapi();
        assert!(document.security.as_ref().is_some_and(|s| !s.is_empty()));
        for path in ["/api/v1/health", "/api/v1/live", "/api/v1/ready"] {
            let operation = document.paths.paths[path].get.as_ref().unwrap();
            assert_eq!(operation.security.as_ref().map(Vec::len), Some(0), "{path}");
        }
        assert_eq!(
            document.paths.paths["/admin/login"]
                .post
                .as_ref()
                .unwrap()
                .security
                .as_ref()
                .map(Vec::len),
            Some(0)
        );
        assert_eq!(
            document.paths.paths["/api/v1/ws"]
                .get
                .as_ref()
                .unwrap()
                .security
                .as_ref()
                .map(Vec::len),
            Some(0)
        );
        assert!(
            document.paths.paths["/api/v1/messages"]
                .get
                .as_ref()
                .unwrap()
                .security
                .is_none()
        );
        let message_responses = &document.paths.paths["/api/v1/messages"]
            .get
            .as_ref()
            .unwrap()
            .responses
            .responses;
        for status in ["401", "403", "429", "500", "503"] {
            assert!(message_responses.contains_key(status), "missing {status}");
        }
        let health_responses = &document.paths.paths["/api/v1/health"]
            .get
            .as_ref()
            .unwrap()
            .responses
            .responses;
        assert!(!health_responses.contains_key("401"));
        assert_eq!(document.servers.as_ref().unwrap()[0].url, "/");
    }

    /// 完整契约快照仅在 `plugin-system` 特性下断言（该模式下 OpenAPI 含 6 条
    /// `/api/v1/plugins*` 路径）；未启用特性时文档是其子集（38 条基础路径），
    /// 由 `security_requirements_match_router_authentication` 覆盖。
    #[cfg(feature = "plugin-system")]
    #[test]
    fn openapi_v1_contract_snapshot() {
        insta::assert_json_snapshot!("openapi_v1_contract", ApiDoc::openapi());
    }
}
