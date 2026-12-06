//! 主页路由

use crate::AppState;
use axum::extract::{Extension, State};
use axum::response::Html;

/// 内联 SVG：代码图标（`</>`），与卡片里其它图标同一描边风格
const CODE_ICON: &str = r#"<svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>"#;

/// GET / — 项目主页
///
/// 「API 文档」卡片以前是硬链接 `/swagger`，但自 #240 起 Swagger UI 默认**不挂载**
/// （`api.openapiPublic: false`）——未挂载时那个路径是 404 空响应，用户点进去看到白屏。
/// 现在按配置渲染：开启时给 Swagger 入口，未开启时给一张说明卡（附开启方法）。
pub async fn home_page(
    Extension(csp): Extension<crate::csp::CspNonce>,
    State(state): State<AppState>,
) -> Html<String> {
    let swagger_card = if state.config.api.openapi_public {
        format!(
            r#"<a href="/swagger" class="card">
      <div class="card-icon">{CODE_ICON}</div>
      <h3>API 文档（Swagger）</h3>
      <p>OpenAPI 在线浏览与调试</p>
    </a>"#
        )
    } else {
        // 不渲染成可点击链接：点进去只会白屏。说明怎么开启，并给出永远可用的 /docs
        format!(
            r#"<a href="/docs" class="card">
      <div class="card-icon">{CODE_ICON}</div>
      <h3>API 文档</h3>
      <p>OpenAPI 规格与路由说明（Swagger UI 默认关闭：在 gateway.yaml 设置
      <code>api.openapiPublic: true</code> 后可用 <code>/swagger</code>）</p>
    </a>"#
        )
    };
    let html = include_str!("../../templates/gen/home.html")
        .replace("__SWAGGER_CARD__", &swagger_card)
        .replace("__VERSION__", env!("CARGO_PKG_VERSION"));
    // 主页目前没有内联脚本，但仍然 stamp：将来加脚本时不会因为漏 nonce 静默失效
    Html(csp.stamp(&html))
}

/// `GET /swagger` 未挂载时的说明页（HTTP 404，但有可读内容）。
pub fn swagger_disabled_page() -> (axum::http::StatusCode, Html<String>) {
    let html = r#"<!DOCTYPE html>
<html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Swagger UI 未开启 · EasyBot</title>
<style>
  body { background:#0f0f1a; color:#e6edf3; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif;
         margin:0; display:flex; align-items:center; justify-content:center; min-height:100vh; }
  .box { max-width:620px; padding:32px; }
  h1 { font-size:20px; margin:0 0 12px; }
  p { color:#949da8; line-height:1.7; font-size:14px; }
  code { background:#11111e; border:1px solid #21262d; border-radius:5px; padding:1px 5px; font-size:13px; }
  a { color:#58a6ff; }
  pre { background:#11111e; border:1px solid #21262d; border-radius:6px; padding:12px; overflow-x:auto; font-size:12px; }
</style></head><body><div class="box">
  <h1>Swagger UI 未开启</h1>
  <p>为避免把全部管理接口暴露给扫描器，<code>/swagger</code> 与匿名可读的
  <code>/openapi.json</code> 默认关闭（公开规格等于公开攻击面）。</p>
  <p>需要在线调试时，在 <code>gateway.yaml</code> 里显式开启并重启：</p>
  <pre>api:
  openapiPublic: true</pre>
  <p>只想看文档？<a href="/docs">文档中心</a> 永远可用。</p>
  <p>用 API Key 取规格（不需要开 openapiPublic）：<br>
  <code>curl -H "Authorization: Bearer &lt;key&gt;" /api/v1/openapi.json</code></p>
</div></body></html>"#;
    (axum::http::StatusCode::NOT_FOUND, Html(html.to_string()))
}
