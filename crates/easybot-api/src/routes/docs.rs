//! 文档页路由
//!
//! docs.html 由 build.rs 构建脚本在编译时自动生成。

use axum::extract::Extension;
use axum::response::Html;

/// GET /docs — 项目文档
pub async fn docs_page(Extension(csp): Extension<crate::csp::CspNonce>) -> Html<String> {
    Html(csp.stamp(include_str!("../../templates/gen/docs.html")))
}
