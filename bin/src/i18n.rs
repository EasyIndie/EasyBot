//! CLI 国际化（msgid 模式：中文原文即键，`bin/i18n/en-US.json` 存英文译文）。
//!
//! 优先级：`--lang` > `EASYBOT_LANG` > `zh-CN`（缺译回退中文原文）。
//! 只翻译**面向人类的输出/错误**；`--json` 输出与 `tracing` 日志保持稳定不翻译。
//! 文案用 `tr!("中文 {} 文案", arg)` 包裹；`i18n.rs` 的单测守门：
//! 1. 源码使用的 msgid ⊆ en-US 目录；2. 目录无僵尸键；3. 严禁未包裹的中文字面量。

use std::sync::OnceLock;

static LOCALE: OnceLock<String> = OnceLock::new();
const EN_US: &str = include_str!("../i18n/en-US.json");

/// 初始化 CLI 语言（进程启动时调用一次；重复调用忽略）。
pub fn init(lang: Option<&str>) {
    let chosen = lang
        .map(str::to_string)
        .or_else(|| std::env::var("EASYBOT_LANG").ok())
        .unwrap_or_else(|| "zh-CN".to_string());
    let _ = LOCALE.set(normalize(&chosen));
}

/// 规范化语言标签（en* → en-US，zh* → zh-CN，其它 → zh-CN）。
pub fn normalize(tag: &str) -> String {
    let lower = tag.trim().to_ascii_lowercase().replace('_', "-");
    if lower.starts_with("en") {
        "en-US".to_string()
    } else {
        "zh-CN".to_string()
    }
}

pub fn locale() -> &'static str {
    LOCALE.get().map(String::as_str).unwrap_or("zh-CN")
}

fn catalog() -> &'static serde_json::Map<String, serde_json::Value> {
    static CATALOG: OnceLock<serde_json::Map<String, serde_json::Value>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str::<serde_json::Value>(EN_US)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    })
}

/// 翻译一条 msgid，并按顺序替换 `{}` 占位符。
pub fn translate(key: &str, args: &[String]) -> String {
    let template = if locale() == "en-US" {
        catalog()
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(key)
            .to_string()
    } else {
        key.to_string()
    };
    fill(&template, args)
}

fn fill(template: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    for arg in args {
        if let Some(pos) = rest.find("{}") {
            out.push_str(&rest[..pos]);
            out.push_str(arg);
            rest = &rest[pos + 2..];
        } else {
            break;
        }
    }
    out.push_str(rest);
    out
}

/// CLI 文案宏：`tr!("中文")` / `tr!("中文 {}", value)`。
#[macro_export]
macro_rules! tr {
    ($key:literal) => {
        $crate::i18n::translate($key, &[])
    };
    ($key:literal, $($arg:expr),+ $(,)?) => {{
        let __args: Vec<String> = vec![$( ($arg).to_string() ),+];
        $crate::i18n::translate($key, &__args)
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const CLI_FILES: &[&str] = &["plugin_cli.rs", "doctor.rs", "bots_cli.rs"];

    /// 从一段 Rust 源码中提取：`tr!(` 之后的第一个字符串字面量 key，以及所有中文字面量。
    fn scan(source: &str) -> (Vec<String>, Vec<(usize, String)>) {
        let mut keys = Vec::new();
        let mut chinese = Vec::new();
        let chars: Vec<char> = source.chars().collect();
        let mut prefix = String::new();
        let mut i = 0usize;
        let mut lineno = 1usize;
        while i < chars.len() {
            let c = chars[i];
            if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
                // 跳过行注释，保留换行计数
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if c == '"' {
                let mut j = i + 1;
                let mut lit = String::new();
                while j < chars.len() {
                    let ch = chars[j];
                    if ch == '\\' && j + 1 < chars.len() {
                        let next = chars[j + 1];
                        match next {
                            'n' => lit.push('\n'),
                            't' => lit.push('\t'),
                            other => lit.push(other),
                        }
                        j += 2;
                        continue;
                    }
                    if ch == '"' {
                        break;
                    }
                    lit.push(ch);
                    j += 1;
                }
                let before_trim = prefix.trim_end();
                let is_tr_arg = before_trim.ends_with("tr!(");
                let has_cjk = lit.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
                if has_cjk {
                    chinese.push((lineno, lit.clone()));
                    if is_tr_arg {
                        keys.push(lit);
                    }
                }
                for ch in &chars[i..=j.min(chars.len() - 1)] {
                    if *ch == '\n' {
                        lineno += 1;
                    }
                }
                prefix.push_str(&chars[i..=j.min(chars.len() - 1)].iter().collect::<String>());
                i = j + 1;
                continue;
            }
            if c == '\n' {
                lineno += 1;
            }
            prefix.push(c);
            i += 1;
        }
        (keys, chinese)
    }

    fn catalog_keys() -> BTreeSet<String> {
        catalog().keys().cloned().collect()
    }

    #[test]
    fn cli_sources_only_use_wrapped_chinese_literals() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        for file in CLI_FILES {
            let src = std::fs::read_to_string(dir.join(file)).unwrap();
            let (_, chinese) = scan(&src);
            let (keys, _) = scan(&src);
            let key_set: BTreeSet<&String> = keys.iter().collect();
            for (lineno, lit) in chinese {
                if !key_set.contains(&lit) {
                    offenders.push(format!("{file}:{lineno}: {lit}"));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "CLI 中文文案必须用 tr!(...) 包裹：\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn catalog_covers_all_cli_keys_and_has_no_stale_entries() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut used = BTreeSet::new();
        for file in CLI_FILES {
            let src = std::fs::read_to_string(dir.join(file)).unwrap();
            let (keys, _) = scan(&src);
            used.extend(keys);
        }
        let catalog = catalog_keys();
        let missing: Vec<_> = used.difference(&catalog).cloned().collect();
        let stale: Vec<_> = catalog.difference(&used).cloned().collect();
        assert!(missing.is_empty(), "en-US 缺少译文：{missing:?}");
        assert!(
            stale.is_empty(),
            "en-US 存在源码中不存在的僵尸键：{stale:?}"
        );
    }

    #[test]
    fn translate_fills_placeholders_and_falls_back() {
        // 不依赖进程级 LOCALE：直接测试 fill + catalog 查表逻辑
        assert_eq!(
            fill("Installed {} v{}", &["demo".into(), "1.0.0".into()]),
            "Installed demo v1.0.0"
        );
        assert_eq!(fill("only {}", &[]), "only {}");
        assert_eq!(normalize("en"), "en-US");
        assert_eq!(normalize("zh_CN"), "zh-CN");
        assert_eq!(normalize("fr-FR"), "zh-CN");
    }
}
