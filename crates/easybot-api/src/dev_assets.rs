//! 开发期「热模板」：`/admin` 直接从 `templates/` 组装，改 JS/CSS 后刷新即生效。
//!
//! 为什么需要它：`admin.html` 由 `build.rs` 在编译期把
//! `admin_layout.html` + `js/*.js` + `css/*.css` 拼成一个文件，再 `include_str!`
//! 进二进制。这意味着**改一行 JS 也要 `cargo build`**（还要等链接），
//! 实际开发时只能「改完部署再看」，反馈循环极长。
//!
//! 开启方式（仅 debug 构建生效）：
//!
//! ```bash
//! EASYBOT_DEV_ASSETS=1 easybot --dir /tmp/dev
//! ```
//!
//! 行为：
//! - `GET /admin` 每次请求都重新读盘、重新拼接（`Cache-Control: no-store`）
//! - 页面尾部注入一个轮询脚本，`GET /admin/_dev/revision` 变化时自动刷新浏览器
//! - 拼接结果与 `build.rs` 产物**逐字节一致**（`render_admin(false)` 与
//!   `include_str!("../templates/gen/admin.html")` 相等，由单元测试守住），
//!   因此不存在「本地看着对、编译进二进制后不一样」的漂移
//!
//! 生产构建里这个模块整体不参与（`#[cfg(debug_assertions)]`）。

use std::path::PathBuf;

/// 项目内 `crates/easybot-api/` 目录（编译期记录，运行时用于读模板）
fn template_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates")
}

/// 是否启用开发期热模板
pub fn enabled() -> bool {
    if !cfg!(debug_assertions) {
        return false;
    }
    matches!(
        std::env::var("EASYBOT_DEV_ASSETS").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes")
    )
}

/// 把 PNG 转成 data URI（与 `build.rs::png_to_data_uri` 同义）
///
/// 自带极简 base64：`base64` 只是本 crate 的 **build-dependency**（`build.rs` 用），
/// 不想为一个只在 debug 生效的函数把它拉进运行时依赖图。
fn png_to_data_uri(path: &std::path::Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => format!("data:image/png;base64,{}", base64_encode(&bytes)),
        Err(_) => String::new(),
    }
}

/// 标准 base64 编码（带 `=` 填充，仅供开发期内联图片用）
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// 按 `build.rs` 的规则组装 `admin.html`
///
/// `inject_reload` 为 true 时追加浏览器自动刷新脚本（仅开发期）。
pub fn render_admin(inject_reload: bool) -> Result<String, String> {
    let root = template_root();
    let layout_path = root.join("admin_layout.html");
    let mut layout = std::fs::read_to_string(&layout_path)
        .map_err(|e| format!("读取 {} 失败: {e}", layout_path.display()))?;

    // 设计 token + 页面样式
    let tokens = std::fs::read_to_string(root.join("css/tokens.css")).unwrap_or_default();
    let admin_css = std::fs::read_to_string(root.join("css/admin.css")).unwrap_or_default();

    // JS 模块按文件名排序拼接（与 build.rs 一致）
    let js_dir = root.join("js");
    let mut js_files: Vec<PathBuf> = std::fs::read_dir(&js_dir)
        .map_err(|e| format!("读取 {} 失败: {e}", js_dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "js"))
        .collect();
    js_files.sort();
    let mut admin_js = String::new();
    for path in js_files {
        if let Ok(s) = std::fs::read_to_string(&path) {
            admin_js.push_str(&s);
            admin_js.push('\n');
        }
    }

    let css = format!("{tokens}\n{admin_css}");
    layout = layout
        .replace("__ADMIN_CSS__", &css)
        .replace("__I18N_DATA__", &build_i18n_bundle(&root))
        .replace("__ADMIN_JS__", &admin_js)
        .replace("__FAVICON__", &png_to_data_uri(&root.join("favicon.png")))
        .replace(
            "__LOGO_SMALL__",
            &png_to_data_uri(&root.join("logo-small.png")),
        )
        .replace("__LOGO__", &png_to_data_uri(&root.join("logo.png")))
        // 与 build.rs 保持一致：登录门面页脚显示版本号
        .replace("__VERSION__", env!("CARGO_PKG_VERSION"));

    if inject_reload {
        let reload = r#"<script nonce="__CSP_NONCE__">
/* EasyBot dev assets: 轮询 revision，源码变更后自动刷新 */
(function () {
  let current = '';
  let stopped = false;
  const timer = setInterval(function () {
    if (stopped) return;
    fetch('/admin/_dev/revision', { cache: 'no-store' })
      .then(function (r) {
        // 服务器未启用 dev assets（404）时停止轮询：避免旧开发页在新实例上每秒刷 404
        if (r.status === 404) { stopped = true; clearInterval(timer); return null; }
        return r.ok ? r.text() : null;
      })
      .then(function (rev) {
        if (!rev) return;
        if (current && rev !== current) location.reload();
        current = rev;
      })
      .catch(function () {});
  }, 1000);
})();
</script>
</body>"#;
        layout = layout.replace("</body>", reload);
    }

    Ok(layout)
}

/// 组装语言目录的 `<script>` 内容（与 `build.rs::build_i18n_bundle` 逐字节一致）
///
/// 之所以重复实现：`build.rs` 是独立的编译单元，无法被运行期代码复用。
/// 两份一旦漂移，`dev_assembly_matches_build_output` 会立刻失败（这正是它存在的意义）。
fn build_i18n_bundle(root: &std::path::Path) -> String {
    const DEFAULT_LOCALE: &str = "zh-CN";

    let i18n_dir = root.join("i18n");
    let mut locales: Vec<String> = std::fs::read_dir(&i18n_dir)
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

/// 模板版本指纹（文件长度 + 修改时间），用于浏览器自动刷新
pub fn revision() -> String {
    use std::hash::{Hash, Hasher};

    let root = template_root();
    let mut files: Vec<PathBuf> = vec![
        root.join("admin_layout.html"),
        root.join("css/tokens.css"),
        root.join("css/admin.css"),
    ];
    if let Ok(entries) = std::fs::read_dir(root.join("js")) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|ext| ext == "js") {
                files.push(p);
            }
        }
    }
    // 语言目录改了也要让开发期页面自动刷新
    if let Ok(entries) = std::fs::read_dir(root.join("i18n")) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|ext| ext == "json") {
                files.push(p);
            }
        }
    }
    files.sort();

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for path in files {
        path.to_string_lossy().hash(&mut hasher);
        if let Ok(meta) = std::fs::metadata(&path) {
            meta.len().hash(&mut hasher);
            if let Ok(modified) = meta.modified()
                && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                dur.as_millis().hash(&mut hasher);
            }
        }
    }
    format!("{:x}", hasher.finish())
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    /// 守住「开发期热模板」与 `build.rs` 产物逐字节一致：否则本地看着对、
    /// 编译进二进制的却是另一份，等于白调。
    #[test]
    fn dev_assembly_matches_build_output() {
        let dev = render_admin(false).expect("dev 组装失败");
        let built = include_str!("../templates/gen/admin.html");
        if dev != built {
            // 给出可定位的差异提示，而不是一整行 dump
            let dev_len = dev.len();
            let built_len = built.len();
            let first_diff = dev
                .bytes()
                .zip(built.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(usize::min(dev_len, built_len));
            panic!(
                "dev/built 产物不一致（dev {dev_len} B vs built {built_len} B，首个差异字节 @ {first_diff}）；\
                 若刚改过模板，请先 `cargo build` 让 build.rs 重新生成 gen/admin.html"
            );
        }
    }

    #[test]
    fn revision_is_stable_within_same_sources() {
        assert_eq!(revision(), revision());
    }

    /// 语言目录是原样内联进 `<script>` 的：必须不能提前闭合脚本、不能带
    /// JS 的行分隔符（U+2028/U+2029），否则译文里一句 `</script>` 就能破页。
    /// 同时确认两种语言都真的进了产物（目录目录拼错的话这里会发现）。
    #[test]
    fn i18n_bundle_is_script_safe() {
        let bundle = build_i18n_bundle(&template_root());
        assert!(
            bundle.starts_with("window.EASYBOT_I18N"),
            "bundle 应以 window.EASYBOT_I18N 开头"
        );
        assert!(
            !bundle.contains("</script"),
            "语言目录里出现了能提前闭合 <script> 的片段"
        );
        assert!(!bundle.contains('\u{2028}') && !bundle.contains('\u{2029}'));
        assert!(bundle.contains("\"zh-CN\""), "缺少 zh-CN 目录");
        assert!(bundle.contains("\"en-US\""), "缺少 en-US 目录");
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff, 0xfe, 0xfd]), "//79");
    }
}
