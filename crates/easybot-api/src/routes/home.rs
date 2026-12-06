//! 主页 + 与「API 文档」相关的公共页面。
//!
//! 历史与取舍：首页曾经有一张「API 文档」卡片，直链 `/swagger`（utoipa 的 Swagger UI）。
//! CSP 收紧到 `script-src 'nonce-…' 'strict-dynamic'` 之后，Swagger UI 的
//! `<script src=...>`（无 nonce）一律不执行 → 点进去必然**白屏**。
//!
//! 现在：
//! - 人读的 API 文档放在**管理后台**（`/admin` → 「API 文档」标签页，已认证，
//!   用我们带 nonce 的自有 JS 渲染）；
//! - 首页只留「文档中心（/docs）」与「管理后台」两张卡片；
//! - `/swagger` 保留为一页说明，指引到管理后台（永远有内容，不再是白屏）。

use crate::AppState;
use axum::extract::{Extension, State};
use axum::response::Html;

/// GET / — 项目主页
pub async fn home_page(
    Extension(csp): Extension<crate::csp::CspNonce>,
    State(_state): State<AppState>,
) -> Html<String> {
    let html = include_str!("../../templates/gen/home.html")
        .replace("__VERSION__", env!("CARGO_PKG_VERSION"));
    // 主页目前没有内联脚本，但仍然 stamp：将来加脚本时不会因为漏 nonce 静默失效
    Html(csp.stamp(&html))
}

/// `GET /openapi.json`（`api.openapi_public: true`）：匿名可读的规格。
pub async fn openapi_spec() -> axum::Json<utoipa::openapi::OpenApi> {
    use utoipa::OpenApi as _;
    axum::Json(crate::openapi::ApiDoc::openapi())
}

/// `GET /swagger` — Swagger UI 已下线，说明它去哪了。
///
/// 返回 200 + 可读内容（不是 404 空响应）：用户点进来要能看懂发生了什么、下一步去哪。
pub async fn swagger_moved_page(Extension(csp): Extension<crate::csp::CspNonce>) -> Html<String> {
    let html = r#"<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>API 文档已移至管理后台 · EasyBot</title>
<style>
  :root { color-scheme: dark; }
  body {
    margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center;
    background: #0f0f1a; color: #e6edf3;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif;
  }
  .box { max-width: 640px; padding: 32px; }
  h1 { font-size: 20px; margin: 0 0 14px; }
  p { color: #949da8; line-height: 1.75; font-size: 14px; margin: 0 0 12px; }
  code { background: #11111e; border: 1px solid #21262d; border-radius: 5px; padding: 1px 5px; font-size: 13px; }
  a.cta {
    display: inline-flex; align-items: center; gap: 8px; margin-top: 8px;
    padding: 10px 16px; border-radius: 8px; text-decoration: none;
    background: #1f6feb; color: #fff; font-weight: 600; font-size: 14px;
  }
  a.cta:hover { background: #388bfd; }
  a { color: #58a6ff; }
</style></head><body><div class="box">
  <h1>API 文档已移至管理后台</h1>
  <p>Swagger UI 依赖无 nonce 的外链脚本，与本网关的 CSP（<code>script-src 'nonce-…' 'strict-dynamic'</code>）
  不兼容，加载出来只会是白屏，因此已下线。</p>
  <p>现在请登录管理后台，在顶部导航的「<strong>API 文档</strong>」页查看规范、搜索接口、复制 curl；
  该页需要有效的管理会话，匿名访问者拿不到接口清单。</p>
  <p>面向人类阅读的架构/配置说明仍在 <a href="/docs">文档中心</a>；
  面向自动化工具的规格文件：带 API Key 请求 <code>/openapi.json</code>。</p>
  <a class="cta" href="/admin">打开管理后台 →</a>
</div></body></html>"#;
    Html(csp.stamp(html))
}
