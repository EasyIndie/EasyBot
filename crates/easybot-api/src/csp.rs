//! CSP nonce（issue #242）
//!
//! 页面脚本全部由 `build.rs` 内联进单个 HTML（见 `templates/gen/*.html`），
//! 因此不能简单去掉 `script-src 'unsafe-inline'` —— 改成**每次响应生成 nonce**：
//!
//! 1. `security_headers_middleware` 生成 nonce，放进请求 extensions 并写入 CSP 头；
//! 2. 页面 handler 用 [`stamp`] 把 HTML 里的占位符替换成同一个 nonce。
//!
//! 这样既没有 `unsafe-inline`（XSS 无法执行注入的 `<script>`/`on*=`），
//! 也不必把内联脚本拆成外部文件（保留单文件交付与本地热模板）。
//!
//! 失败方向：若 handler 忘记 stamp，占位符与头部 nonce 不匹配 → 浏览器**拒绝执行**
//! 脚本（fail closed），并有单测断言响应里不残留占位符。

/// 布局文件里的 nonce 占位符（`<script nonce="__CSP_NONCE__">`）。
pub const NONCE_PLACEHOLDER: &str = "__CSP_NONCE__";

/// 请求扩展：本次响应的 CSP nonce。
#[derive(Clone, Debug)]
pub struct CspNonce(pub String);

impl CspNonce {
    /// 生成一个不可预测的 nonce（128 bit，base64url 无填充）。
    pub fn generate() -> Self {
        Self(nonce())
    }

    /// 把 HTML 里的占位符替换成这个 nonce。
    pub fn stamp(&self, html: &str) -> String {
        stamp(html, &self.0)
    }
}

/// 生成本次响应用的 nonce。
///
/// 用 UUID v4（122 bit 随机）而不是时间戳/计数器：nonce 可预测就等于没有 nonce。
pub fn nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// 替换 HTML 里的 nonce 占位符。
pub fn stamp(html: &str, nonce: &str) -> String {
    if html.contains(NONCE_PLACEHOLDER) {
        html.replace(NONCE_PLACEHOLDER, nonce)
    } else {
        html.to_string()
    }
}

/// 构造 CSP 头（含本次 nonce）。
///
/// 说明：
/// - `script-src` 只有 `'nonce-…'` + `'strict-dynamic'`，**没有** `'unsafe-inline'`
///   也没有任何外部域（此前白名单里残留了一个页面根本没用的第三方统计域）；
/// - `style-src` 保留 `'unsafe-inline'`（模板里大量 `style="…"` 属性，CSS 注入危害小）；
/// - `object-src 'none'` / `base-uri 'self'` / `form-action 'self'` 收紧默认面。
pub fn policy(nonce: &str) -> String {
    format!(
        "default-src 'self'; \
         script-src 'nonce-{nonce}' 'strict-dynamic'; \
         style-src 'self' 'unsafe-inline'; \
         connect-src 'self' ws: wss:; \
         img-src 'self' data:; \
         font-src 'self' data:; \
         object-src 'none'; \
         base-uri 'self'; \
         form-action 'self'; \
         frame-ancestors 'none';"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonces_are_unique_and_long_enough() {
        let a = nonce();
        let b = nonce();
        assert_ne!(a, b);
        assert!(a.len() >= 32, "nonce too short: {a}");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn stamp_replaces_every_placeholder() {
        let html =
            r#"<script nonce="__CSP_NONCE__"></script><script nonce="__CSP_NONCE__"></script>"#;
        let out = stamp(html, "abc123");
        assert!(!out.contains(NONCE_PLACEHOLDER));
        assert_eq!(out.matches("abc123").count(), 2);
    }

    #[test]
    fn policy_has_no_inline_script_and_no_external_hosts() {
        let csp = policy("n0nce");
        let script_src = csp
            .split(';')
            .map(str::trim)
            .find(|directive| directive.starts_with("script-src"))
            .expect("script-src directive must exist");
        assert!(script_src.contains("'nonce-n0nce'"), "{script_src}");
        assert!(!script_src.contains("unsafe-inline"), "{script_src}");
        assert!(
            !script_src.contains("http://") && !script_src.contains("https://"),
            "script-src must not allowlist any external host: {script_src}"
        );
    }
}
