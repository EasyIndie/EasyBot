//! 主页路由

use axum::extract::Extension;
use axum::response::Html;

/// GET / — 项目主页
pub async fn home_page(Extension(csp): Extension<crate::csp::CspNonce>) -> Html<String> {
    let html = include_str!("../../templates/gen/home.html")
        .replace("__VERSION__", env!("CARGO_PKG_VERSION"));
    // 主页目前没有内联脚本，但仍然 stamp：将来加脚本时不会因为漏 nonce 静默失效
    Html(csp.stamp(&html))
}
