//! 文档正文多语言（第五类 Phase 6/I4）：构建产物包含 zh-CN + en-US 变体与回退提示。
const DOCS_HTML: &str = include_str!("../templates/gen/docs.html");

#[test]
fn docs_page_contains_locale_variants_and_fallback_notice() {
    // 已翻译文档（docs/en-US/）同时产出两个语言变体，en-US 默认 hidden
    assert!(DOCS_HTML.contains(r#"data-doc-locale="zh-CN""#));
    assert!(DOCS_HTML.contains(r#"data-doc-locale="en-US" hidden"#));
    assert!(
        DOCS_HTML.contains("Privacy and Data Subject Request Runbook"),
        "translated doc title must be embedded"
    );
    assert!(DOCS_HTML.contains("Internationalization (zh-CN / en-US)"));

    // 未翻译文档只有 zh-CN 变体（运行时回退中文并显示提示）
    let untranslated = DOCS_HTML
        .split(r#"<section id="01 user-guide" data-doc="01 user-guide">"#)
        .nth(1)
        .expect("01 user-guide section");
    let section_end = untranslated
        .find("</section>")
        .unwrap_or(untranslated.len());
    assert!(
        !untranslated[..section_end].contains(r#"data-doc-locale="en-US""#),
        "untranslated doc must not have an en-US variant"
    );

    // 页面含回退提示元素与切换脚本
    assert!(DOCS_HTML.contains(r#"id="doc-fallback-notice""#));
    assert!(DOCS_HTML.contains("此文档暂无当前语言版本，显示中文原文。"));
    assert!(DOCS_HTML.contains("applyDocsLocale"));
}
