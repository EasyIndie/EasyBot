//! 核心层轻量国际化（msgid 模式：中文原文即键，`i18n/adapters-en-US.json` 存英文译文）。
//!
//! 用途：**适配器发给终端用户的消息**（受众语言 ≠ 管理界面语言，配置在 `bots.yaml`
//! 的每 bot `locale` 字段，经 `BotConfig::to_adapter_config()` 注入 `extra.locale`）。
//! 管理后台/CLI/API 错误各有自己的目录（前端 `templates/i18n`、CLI `bin/i18n`），
//! 三者互不复用（见 `docs/21 i18n.md`「尚未覆盖」）。

use std::sync::OnceLock;

const DEFAULT_LOCALE: &str = "zh-CN";
const EN_US: &str = include_str!("../i18n/adapters-en-US.json");

/// 规范化语言标签（`en*` → `en-US`，`zh*` → `zh-CN`；未知返回 `None`）。
pub fn normalize_locale(tag: &str) -> Option<&'static str> {
    let lower = tag.trim().to_ascii_lowercase().replace('_', "-");
    if lower.starts_with("en") {
        Some("en-US")
    } else if lower.starts_with("zh") {
        Some("zh-CN")
    } else {
        None
    }
}

/// 从 `extra.locale` 读取并规范化（缺失/非法回退默认语言 zh-CN）。
pub fn locale_from_extra(extra: &serde_json::Value) -> &'static str {
    extra
        .get("locale")
        .and_then(|v| v.as_str())
        .and_then(normalize_locale)
        .unwrap_or(DEFAULT_LOCALE)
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

/// 翻译一条 msgid（缺译回退中文原文）。
pub fn tr(locale: &str, key: &str) -> String {
    if normalize_locale(locale) == Some("en-US") {
        if let Some(value) = catalog().get(key).and_then(|v| v.as_str()) {
            return value.to_string();
        }
    }
    key.to_string()
}

/// 翻译并按顺序替换 `{}` 占位符。
pub fn tr_args(locale: &str, key: &str, args: &[&str]) -> String {
    let template = tr(locale, key);
    let mut out = String::with_capacity(template.len());
    let mut rest = template.as_str();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_normalization_and_fallback() {
        assert_eq!(normalize_locale("en"), Some("en-US"));
        assert_eq!(normalize_locale("en_GB"), Some("en-US"));
        assert_eq!(normalize_locale("zh-CN"), Some("zh-CN"));
        assert_eq!(normalize_locale("fr-FR"), None);

        assert_eq!(tr("zh-CN", "群聊"), "群聊");
        assert_eq!(tr("en-US", "群聊"), "group chat");
        // 缺译回退中文原文
        assert_eq!(tr("en-US", "不存在的键"), "不存在的键");
        assert_eq!(
            tr_args(
                "en-US",
                "QQ {}不支持编辑消息（仅支持撤回）",
                &["group chat"]
            ),
            "QQ group chat does not support editing messages (recall only)"
        );
        // 目录里每条 key 的 {} 数量与英文一致（防变量丢失）
        for (k, v) in catalog() {
            let key_slots = k.matches("{}").count();
            let val_slots = v.as_str().map(|s| s.matches("{}").count()).unwrap_or(0);
            assert_eq!(key_slots, val_slots, "placeholder mismatch for {k}");
        }
        let _ = locale_from_extra(&serde_json::json!({"locale": "en-US"}));
        assert_eq!(
            locale_from_extra(&serde_json::json!({"locale": "en-US"})),
            "en-US"
        );
        assert_eq!(locale_from_extra(&serde_json::Value::Null), "zh-CN");
    }
}
