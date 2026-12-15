//! 构建脚本：自动生成文档页及前端模板
//!
//! 扫描项目根目录 `docs/` 中的 `.md` 文件，按文件名前缀数字排序，
//! 使用 pulldown-cmark 转为 HTML，注入到 `docs_layout.html` 模板中，
//! 输出 `templates/gen/docs.html`。
//!
//! 同时处理 admin.html（admin_layout.html + js + css）与 docs.html。
//!
//! 所有生成产物统一输出到 `templates/gen/` 目录，该目录已在 .gitignore 中排除。
//!
//! 新增/修改/删除 `docs/` 下的 `.md` 文件后，重新运行 `cargo build` 即可自动更新。

use base64::Engine;
use pulldown_cmark::{Options, Parser, html};
use std::path::Path;

fn main() {
    // Cargo 对 build.rs 的设置：CARGO_MANIFEST_DIR = 包根目录（crates/easybot-api/）
    let manifest_dir_str = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let manifest_dir = Path::new(&manifest_dir_str);
    let gen_dir = manifest_dir.join("templates/gen");
    let docs_dir = manifest_dir.join("../../docs");
    let template_path = manifest_dir.join("templates/docs_layout.html");
    let output_path = gen_dir.join("docs.html");
    let hljs_js_path = manifest_dir.join("templates/vendor/highlight.min.js");
    let hljs_css_path = manifest_dir.join("templates/vendor/atom-one-dark.min.css");

    // 确保 gen/ 输出目录存在
    std::fs::create_dir_all(&gen_dir).ok();

    // 告知 Cargo 在内容变更时重新运行 build.rs
    println!("cargo::rerun-if-changed={}", docs_dir.display());
    println!("cargo::rerun-if-changed={}", template_path.display());
    println!("cargo::rerun-if-changed={}", hljs_js_path.display());
    println!("cargo::rerun-if-changed={}", hljs_css_path.display());

    // 读取 highlight.js vendor 文件
    let hljs_js = if hljs_js_path.exists() {
        std::fs::read_to_string(&hljs_js_path).unwrap_or_default()
    } else {
        String::new()
    };
    let hljs_css = if hljs_css_path.exists() {
        std::fs::read_to_string(&hljs_css_path).unwrap_or_default()
    } else {
        String::new()
    };

    // 读取设计 token（admin/docs 两页共用的单一来源）
    let tokens_css_path = manifest_dir.join("templates/css/tokens.css");
    println!("cargo::rerun-if-changed={}", tokens_css_path.display());
    let tokens_css = std::fs::read_to_string(&tokens_css_path).unwrap_or_default();

    // 文档正文多语言：默认语言 zh-CN 来自 docs/*.md；其它语言放在 docs/<locale>/*.md。
    // 语言列表来自 templates/i18n/*.json（新增语言 = 放一个目录文件 + 翻译文档，零代码改动）。
    let i18n_dir_for_docs = manifest_dir.join("templates/i18n");
    let mut doc_locales: Vec<String> = std::fs::read_dir(&i18n_dir_for_docs)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                .filter_map(|e| {
                    e.path()
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_string)
                })
                .filter(|locale| locale != "zh-CN")
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    doc_locales.sort();
    for locale in &doc_locales {
        let dir = docs_dir.join(locale);
        if dir.exists() {
            println!("cargo::rerun-if-changed={}", dir.display());
        }
    }

    // 收集并排序 .md 文件
    let docs_dir = docs_dir.canonicalize().unwrap_or(docs_dir);
    if !docs_dir.exists() || std::fs::read_dir(&docs_dir).map_or(true, |mut d| d.next().is_none()) {
        // docs 目录不存在或为空时生成一个占位页面，继续执行后续的 admin 生成
        let fallback = generate_fallback(&template_path);
        std::fs::write(&output_path, fallback).unwrap();
    } else {
        let mut entries: Vec<_> = std::fs::read_dir(&docs_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "md"))
            .collect();

        if entries.is_empty() {
            let fallback = generate_fallback(&template_path);
            std::fs::write(&output_path, fallback).unwrap();
        } else {
            entries.sort_by_key(|e| e.file_name());

            // 解析每个文件：提取标题 + 转 HTML
            let mut sidebar_items = String::new();
            let mut doc_sections = String::new();

            for entry in &entries {
                let path = entry.path();
                let file_name = entry.file_name().to_string_lossy().to_string();
                let content = std::fs::read_to_string(&path).unwrap();

                let title = extract_title(&content, &file_name);
                // 用文件名（去掉 .md）作为锚点 ID
                let id = file_name.trim_end_matches(".md");
                // 去掉第一个 # 标题行（已被提取为标题），避免页面重复展示
                let content_without_h1 = strip_first_h1(&content);
                let html_content = md_to_html(&content_without_h1);

                sidebar_items.push_str(&format!(
                    "<a href=\"#{id}\" data-doc-link=\"{id}\">{}</a>\n",
                    escape_html(&title)
                ));
                // 默认语言（zh-CN）+ 各翻译语言变体；JS 按当前界面语言切换并回退中文
                let mut variants = format!(
                    "<div class=\"doc-locale\" data-doc-locale=\"zh-CN\"><h2>{}</h2>{}</div>",
                    escape_html(&title),
                    html_content
                );
                for locale in &doc_locales {
                    let translated_path = entries_dir_join(&path, locale, &file_name);
                    if let Some(translated) = translated_path
                        && let Ok(t_content) = std::fs::read_to_string(&translated)
                    {
                        let t_title = extract_title(&t_content, &file_name);
                        let t_html = md_to_html(&strip_first_h1(&t_content));
                        variants.push_str(&format!(
                            "<div class=\"doc-locale\" data-doc-locale=\"{locale}\" hidden><h2>{}</h2>{}</div>",
                            escape_html(&t_title),
                            t_html
                        ));
                    }
                }
                doc_sections.push_str(&format!(
                    "<section id=\"{id}\" data-doc=\"{id}\">{variants}</section>\n"
                ));
            }

            // 注入模板
            let template = if template_path.exists() {
                std::fs::read_to_string(&template_path).unwrap()
            } else {
                generate_default_template()
            };

            let result = process_includes(&template, manifest_dir)
                .replace("__SIDEBAR_ITEMS__", &sidebar_items)
                .replace("__DOCS_CONTENT__", &doc_sections)
                .replace("__HLJS_CSS__", &hljs_css)
                .replace("__HLJS_JS__", &hljs_js);

            std::fs::write(&output_path, &result).unwrap();
        }
    }

    // ── 读取 favicon/logo 并 base64 编码 ──
    let favicon_path = manifest_dir.join("templates/favicon.png");
    let logo_path = manifest_dir.join("templates/logo.png");
    let logo_small_path = manifest_dir.join("templates/logo-small.png");

    println!("cargo::rerun-if-changed={}", favicon_path.display());
    println!("cargo::rerun-if-changed={}", logo_path.display());
    println!("cargo::rerun-if-changed={}", logo_small_path.display());

    let favicon_data = png_to_data_uri(&favicon_path);
    let logo_data = png_to_data_uri(&logo_path);
    let logo_small_data = png_to_data_uri(&logo_small_path);

    // 首页（`/`）现在直接渲染管理后台：未登录是登录框、登录后是仪表盘。
    // 落地页模板 `home_layout.html` 已删除，不再生成 `home.html`。

    // ── 管理后台：拼接 JS/CSS 模块生成 admin.html ──
    let admin_layout_path = manifest_dir.join("templates/admin_layout.html");
    let admin_output_path = gen_dir.join("admin.html");
    let js_dir = manifest_dir.join("templates/js");
    let css_dir = manifest_dir.join("templates/css");

    println!("cargo::rerun-if-changed={}", admin_layout_path.display());
    println!("cargo::rerun-if-changed={}", js_dir.display());
    println!("cargo::rerun-if-changed={}", css_dir.display());

    let admin_css = format!(
        "{}\n{}",
        tokens_css,
        std::fs::read_to_string(css_dir.join("admin.css")).unwrap_or_default()
    );

    // 读取 JS：按文件名排序拼接 js/ 下所有 .js（00- 前缀保证 utils 在最前）
    let mut js_files: Vec<_> = std::fs::read_dir(&js_dir)
        .map(|rd| rd.filter_map(|e| e.ok()).collect::<Vec<_>>())
        .unwrap_or_default();
    js_files.retain(|e| e.path().extension().is_some_and(|ext| ext == "js"));
    js_files.sort_by_key(|e| e.file_name());
    let admin_js = js_files.iter().fold(String::new(), |mut acc, e| {
        if let Ok(s) = std::fs::read_to_string(e.path()) {
            acc.push_str(&s);
            acc.push('\n');
        }
        acc
    });

    // ── 国际化目录（templates/i18n/*.json → 内联到页面） ──
    let i18n_dir = manifest_dir.join("templates/i18n");
    println!("cargo::rerun-if-changed={}", i18n_dir.display());
    let i18n_bundle = build_i18n_bundle(&i18n_dir);
    let i18n_runtime = std::fs::read_to_string(js_dir.join("00-i18n.js")).unwrap_or_default();

    if admin_layout_path.exists() {
        let layout = std::fs::read_to_string(&admin_layout_path).unwrap();
        let layout = process_includes(&layout, manifest_dir);
        let admin_html = layout
            .replace("__ADMIN_CSS__", &admin_css)
            .replace("__I18N_DATA__", &i18n_bundle)
            .replace("__ADMIN_JS__", &admin_js)
            .replace("__FAVICON__", &favicon_data)
            .replace("__LOGO_SMALL__", &logo_small_data)
            .replace("__LOGO__", &logo_data)
            // 登录门面页脚显示版本（原来只有落地页有，落地页已并入管理后台）
            .replace("__VERSION__", env!("CARGO_PKG_VERSION"));
        std::fs::write(&admin_output_path, admin_html).unwrap();
    }

    // ── 文档页：注入 favicon / 设计 token（占位页 fallback 同样经此覆盖） ──
    if output_path.exists() {
        let docs_html = std::fs::read_to_string(&output_path).unwrap();
        let docs_html = docs_html
            .replace("__I18N_DATA__", &i18n_bundle)
            // 文档页只带 i18n 运行时（不含管理后台的整套 JS）
            .replace("__I18N_JS__", &i18n_runtime)
            .replace("__FAVICON__", &favicon_data)
            .replace("__TOKENS_CSS__", &tokens_css)
            .replace("__HLJS_CSS__", &hljs_css)
            .replace("__HLJS_JS__", &hljs_js);
        std::fs::write(&output_path, docs_html).unwrap();
    }

    // 构建完成，不输出额外消息避免 cargo:warning 干扰
}

/// 组装语言目录的 `<script>` 内容（`window.EASYBOT_I18N = {...}`）
///
/// 不解 JSON 是有意的：目录文件原样内联（只做 `</` → `<\/` 与
/// U+2028/U+2029 转义，防止脚本被字符串截断）。语法错误由
/// `templates/tests/i18n.test.js` 在 CI 里 `JSON.parse` 拦住，
/// 从而不给 build.rs 增加 `serde_json` 构建依赖。
///
/// 排序：默认语言（源码语言，`zh-CN`）在前，其余按文件名，保证下拉顺序稳定。
/// 新增语言只需往 `templates/i18n/` 放一个 `<BCP-47>.json`。
fn build_i18n_bundle(i18n_dir: &Path) -> String {
    const DEFAULT_LOCALE: &str = "zh-CN";

    let mut locales: Vec<String> = std::fs::read_dir(i18n_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                .filter_map(|e| {
                    e.path()
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    locales.sort();
    locales.sort_by_key(|l| (*l != DEFAULT_LOCALE, l.clone()));

    if !locales.iter().any(|l| l == DEFAULT_LOCALE) {
        locales.insert(0, DEFAULT_LOCALE.to_string());
    }

    let mut entries = String::new();
    for locale in &locales {
        let raw = std::fs::read_to_string(i18n_dir.join(format!("{locale}.json")))
            .unwrap_or_else(|_| "{}".to_string());
        let safe = raw
            .replace("</", "<\\/")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        entries.push_str(&format!("    {locale:?}: {safe},\n"));
    }

    let list = locales
        .iter()
        .map(|l| format!("{l:?}"))
        .collect::<Vec<_>>()
        .join(", ");

    format!(
        "window.EASYBOT_I18N = {{\n  defaultLocale: {DEFAULT_LOCALE:?},\n  locales: [{list}],\n  messages: {{\n{entries}  }}\n}};"
    )
}

/// 读取 PNG 文件并返回 base64 data URI
fn png_to_data_uri(path: &Path) -> String {
    if !path.exists() {
        return String::new();
    }
    let data = std::fs::read(path).unwrap_or_default();
    if data.is_empty() {
        return String::new();
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
    format!("data:image/png;base64,{}", b64)
}

/// 去掉 markdown 中开头的 `# ` 标题行（及其后的空行），避免与包装的 `<h2>` 重复
fn strip_first_h1(content: &str) -> String {
    let mut lines = content.lines();
    // 跳过第一个 # 标题行
    if lines.next().is_some_and(|l| l.starts_with("# ")) {
        // 跳过紧随标题的空行
        let mut result = String::new();
        let mut past_blank = false;
        for line in lines {
            if !past_blank && line.trim().is_empty() {
                continue;
            }
            past_blank = true;
            result.push_str(line);
            result.push('\n');
        }
        return result;
    }
    content.to_string()
}

/// 提取 Markdown 文件的标题
fn extract_title(content: &str, file_name: &str) -> String {
    // 取第一个 # 标题
    if let Some(line) = content.lines().next()
        && let Some(title) = line.strip_prefix("# ")
    {
        return title.to_string();
    }
    // 无标题时从文件名生成：去掉数字前缀和 .md
    file_name
        .trim_end_matches(".md")
        .split('-')
        .skip(1)
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// 返回翻译文档路径：`docs/<locale>/<file_name>`（不存在返回 None）
fn entries_dir_join(
    default_doc_path: &Path,
    locale: &str,
    file_name: &str,
) -> Option<std::path::PathBuf> {
    let docs_root = default_doc_path.parent()?;
    let candidate = docs_root.join(locale).join(file_name);
    candidate.is_file().then_some(candidate)
}

/// 最小 HTML 转义（标题进入属性/标签文本）
fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 处理 {% include "filename" %} 模板指令
fn process_includes(template: &str, base_dir: &Path) -> String {
    let re = regex::Regex::new(r#"\{%\s*include\s*"([^"]+)"\s*%\}"#).unwrap();
    re.replace_all(template, |caps: &regex::Captures| {
        let filename = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let path = base_dir.join(filename);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|_| format!("<!-- include not found: {} -->", filename))
    })
    .to_string()
}

/// 将 Markdown 转为 HTML（启用 GFM 表格等扩展）
fn md_to_html(md: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(md, options);
    let mut html_output = String::new();
    html::push_html(&mut html_output, parser);
    html_output
}

/// 生成默认模板（当模板文件不存在时的后备方案）
fn generate_default_template() -> String {
    r#"<!DOCTYPE html>
<html lang="zh-CN">
<head><meta charset="UTF-8"><title>EasyBot 文档</title>
<style>
body { background:#0f0f1a; color:#c9d1d9; font-family:system-ui,sans-serif; margin:0; }
.header { background:#161822; padding:12px 24px; border-bottom:1px solid #30363d; }
.header h1 { color:#58a6ff; font-size:18px; margin:0; }
.layout { display:flex; }
.sidebar { width:240px; background:#161822; border-right:1px solid #30363d; padding:16px 0; }
.sidebar a { display:block; padding:8px 20px; color:#8b949e; text-decoration:none; font-size:14px; border-left:3px solid transparent; }
.sidebar a:hover { color:#c9d1d9; background:#1c1e2e; }
.content { flex:1; padding:32px 48px; max-width:900px; }
.content h2 { color:#e6edf3; border-bottom:1px solid #21262d; padding-bottom:8px; }
.content h3 { color:#e6edf3; }
.content p { line-height:1.7; }
.content code { background:#1c1e2e; padding:2px 6px; border-radius:4px; font-family:monospace; }
.content pre { background:#161822; border:1px solid #30363d; border-radius:8px; padding:16px; overflow-x:auto; }
.content table { width:100%; border-collapse:collapse; }
.content table th, td { border:1px solid #30363d; padding:8px 12px; text-align:left; }
.content table th { background:#161822; }
.content a { color:#58a6ff; }
@media (max-width:768px) { .layout { flex-direction:column; } .sidebar { width:100%; } }
</style></head>
<body>
<div class="header"><h1>EasyBot 文档</h1></div>
<div class="layout">
  <nav class="sidebar">__SIDEBAR_ITEMS__</nav>
  <main class="content">__DOCS_CONTENT__</main>
</div>
</body></html>
"#.to_string()
}

/// 生成占位页面（docs 不存在或为空时）
fn generate_fallback(template_path: &Path) -> String {
    let template = if template_path.exists() {
        std::fs::read_to_string(template_path).unwrap()
    } else {
        generate_default_template()
    };

    template
        .replace("__SIDEBAR_ITEMS__", "<a href=\"#placeholder\">概述</a>\n")
        .replace(
            "__DOCS_CONTENT__",
            "<section id=\"placeholder\"><h2>文档目录为空</h2>\
             <p>请将 Markdown 文档放入项目根目录的 <code>docs/</code> 文件夹中。</p>\
             <p>文件命名约定：<code>01-章节名.md</code>、<code>02-章节名.md</code> ...</p>\
             <p>重新编译后文档页将自动生成。</p></section>\n",
        )
}
