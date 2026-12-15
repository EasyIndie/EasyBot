//! Rules 校验器（E9 / #269）
//!
//! 两级校验：
//! 1. **YAML/Schema**：未知字段拒绝（`deny_unknown_fields`）、类型错误 → 带行/列定位；
//! 2. **语义**：模式-动作白名单、`failPolicy: closed` 仅 Guard 允许、优先级/预算范围、
//!    id 唯一、字段长度与空值检查。

use super::schema::{
    Action, BUDGET_MS_MAX, BUDGET_MS_MIN, FailPolicy, MAX_ACTIONS_PER_RULE, MAX_RULES_PER_PACK,
    PRIORITY_MAX, PRIORITY_MIN, PackMode, RULES_SCHEMA_VERSION, Rule, RulesPack,
};

/// 规则包校验错误（带文件/规则/字段定位）
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleValidationError {
    /// YAML 解析错误（含行/列）
    #[error("yaml parse error at line {line}, column {column}: {message}")]
    Yaml {
        /// 行（1-based）
        line: usize,
        /// 列（1-based）
        column: usize,
        /// 原因
        message: String,
    },
    /// 包级字段错误
    #[error("rules pack `{pack}` field `{field}`: {message}")]
    PackField {
        /// 包名（解析阶段可能为空）
        pack: String,
        /// 字段名
        field: String,
        /// 原因
        message: String,
    },
    /// 规则级字段错误
    #[error("rules pack `{pack}` rule `{rule}` field `{field}`: {message}")]
    RuleField {
        /// 包名
        pack: String,
        /// 规则 id
        rule: String,
        /// 字段名
        field: String,
        /// 原因
        message: String,
    },
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// 解析 YAML → [`RulesPack`]（schema 层；未知字段拒绝）
pub fn parse_pack_yaml(yaml: &str) -> Result<RulesPack, RuleValidationError> {
    serde_yaml::from_str::<RulesPack>(yaml).map_err(|e| {
        let loc = e.location();
        RuleValidationError::Yaml {
            line: loc.as_ref().map(|l| l.line()).unwrap_or(0),
            column: loc.as_ref().map(|l| l.column()).unwrap_or(0),
            message: e.to_string(),
        }
    })
}

fn pack_err(pack: &str, field: &str, message: impl Into<String>) -> RuleValidationError {
    RuleValidationError::PackField {
        pack: pack.to_string(),
        field: field.to_string(),
        message: message.into(),
    }
}

fn rule_err(
    pack: &str,
    rule: &str,
    field: &str,
    message: impl Into<String>,
) -> RuleValidationError {
    RuleValidationError::RuleField {
        pack: pack.to_string(),
        rule: rule.to_string(),
        field: field.to_string(),
        message: message.into(),
    }
}

fn validate_text(
    pack: &str,
    rule: &str,
    field: &str,
    value: &str,
    max: usize,
) -> Result<(), RuleValidationError> {
    if value.trim().is_empty() {
        return Err(rule_err(pack, rule, field, "must not be empty"));
    }
    if value.chars().count() > max {
        return Err(rule_err(pack, rule, field, format!("too long (>{max})")));
    }
    Ok(())
}

/// 校验动作（模式白名单 + 字段约束）
fn validate_action(pack: &str, rule: &Rule, action: &Action) -> Result<(), RuleValidationError> {
    let pack_mode = pack; // 仅为可读性
    let _ = pack_mode;
    match action {
        Action::Block { reason } => {
            validate_text(pack, &rule.id, "actions.block.reason", reason, 200)?;
        }
        Action::Rewrite { text } => {
            validate_text(pack, &rule.id, "actions.rewrite.text", text, 4096)?;
        }
        Action::SetMetadata { key, value } => {
            validate_text(pack, &rule.id, "actions.set_metadata.key", key, 64)?;
            if value.to_string().len() > 2048 {
                return Err(rule_err(
                    pack,
                    &rule.id,
                    "actions.set_metadata.value",
                    "value too large (>2048 bytes)",
                ));
            }
        }
        Action::Tag { name } => {
            validate_text(pack, &rule.id, "actions.tag.name", name, 64)?;
        }
        Action::Reply { text } => {
            validate_text(pack, &rule.id, "actions.reply.text", text, 4096)?;
        }
        Action::Log { message } => {
            if let Some(m) = message {
                validate_text(pack, &rule.id, "actions.log.message", m, 512)?;
            }
        }
    }
    Ok(())
}

/// 校验规则包语义（不读文件）
pub fn validate_pack(pack: &RulesPack) -> Result<(), RuleValidationError> {
    let name = pack.name.as_str();
    if !valid_id(name) {
        return Err(pack_err(
            name,
            "name",
            "must match [a-z0-9-_]{1,64} (lowercase)",
        ));
    }
    if semver::Version::parse(&pack.version).is_err() {
        return Err(pack_err(name, "version", "must be valid semver"));
    }
    if pack.rules_schema_version != RULES_SCHEMA_VERSION {
        return Err(pack_err(
            name,
            "rulesSchemaVersion",
            format!(
                "unsupported version {} (host supports {RULES_SCHEMA_VERSION})",
                pack.rules_schema_version
            ),
        ));
    }
    if let Some(b) = pack.budget_ms
        && !(BUDGET_MS_MIN..=BUDGET_MS_MAX).contains(&b)
    {
        return Err(pack_err(
            name,
            "budgetMs",
            format!("must be within {BUDGET_MS_MIN}..={BUDGET_MS_MAX}"),
        ));
    }
    if pack.fail_policy == FailPolicy::Closed && pack.mode != PackMode::Guard {
        return Err(pack_err(
            name,
            "failPolicy",
            "`closed` is only allowed for guard mode",
        ));
    }
    if pack.rules.is_empty() {
        return Err(pack_err(name, "rules", "must contain at least one rule"));
    }
    if pack.rules.len() > MAX_RULES_PER_PACK {
        return Err(pack_err(
            name,
            "rules",
            format!("too many rules (>{MAX_RULES_PER_PACK})"),
        ));
    }

    let mut seen_ids = std::collections::HashSet::new();
    for rule in &pack.rules {
        if !valid_id(&rule.id) {
            return Err(rule_err(
                name,
                &rule.id,
                "id",
                "must match [a-z0-9-_]{1,64} (lowercase)",
            ));
        }
        if !seen_ids.insert(rule.id.as_str()) {
            return Err(rule_err(name, &rule.id, "id", "duplicate rule id in pack"));
        }
        if !(PRIORITY_MIN..=PRIORITY_MAX).contains(&rule.priority) {
            return Err(rule_err(
                name,
                &rule.id,
                "priority",
                format!("must be within {PRIORITY_MIN}..={PRIORITY_MAX}"),
            ));
        }
        if rule.actions.is_empty() {
            return Err(rule_err(
                name,
                &rule.id,
                "actions",
                "must contain at least one action",
            ));
        }
        if rule.actions.len() > MAX_ACTIONS_PER_RULE {
            return Err(rule_err(
                name,
                &rule.id,
                "actions",
                format!("too many actions (>{MAX_ACTIONS_PER_RULE})"),
            ));
        }
        let when = &rule.when;
        for (field, list) in [
            ("when.chatTypes", &when.chat_types),
            ("when.chatIds", &when.chat_ids),
            ("when.botIds", &when.bot_ids),
            ("when.senderIds", &when.sender_ids),
            ("when.msgTypes", &when.msg_types),
            ("when.textContainsAny", &when.text_contains_any),
        ] {
            for item in list {
                if item.trim().is_empty() {
                    return Err(rule_err(name, &rule.id, field, "items must not be empty"));
                }
            }
        }
        if let Some(t) = &when.text_equals
            && t.is_empty()
        {
            return Err(rule_err(
                name,
                &rule.id,
                "when.textEquals",
                "must not be empty",
            ));
        }
        if let Some(p) = &when.text_prefix
            && p.is_empty()
        {
            return Err(rule_err(
                name,
                &rule.id,
                "when.textPrefix",
                "must not be empty",
            ));
        }

        // 模式白名单：动作必须与包 `mode` 一致
        for action in &rule.actions {
            let allowed = match pack.mode {
                PackMode::Guard => matches!(action, Action::Block { .. }),
                PackMode::Transform => matches!(
                    action,
                    Action::Rewrite { .. }
                        | Action::SetMetadata { .. }
                        | Action::Tag { .. }
                        | Action::Reply { .. }
                ),
                PackMode::Observe => matches!(action, Action::Log { .. }),
            };
            if !allowed {
                return Err(rule_err(
                    name,
                    &rule.id,
                    "actions",
                    format!(
                        "action `{}` is not allowed in `{}` mode",
                        action.kind(),
                        match pack.mode {
                            PackMode::Guard => "guard",
                            PackMode::Transform => "transform",
                            PackMode::Observe => "observe",
                        }
                    ),
                ));
            }
            // 回复只允许入站规则（避免出站回环）
            if matches!(action, Action::Reply { .. })
                && rule.on != super::schema::RuleDirection::Inbound
            {
                return Err(rule_err(
                    name,
                    &rule.id,
                    "actions.reply",
                    "`reply` is only allowed on inbound rules",
                ));
            }
            validate_action(name, rule, action)?;
        }
    }
    Ok(())
}

/// 解析 + 校验（推荐入口）
pub fn parse_and_validate(yaml: &str) -> Result<RulesPack, RuleValidationError> {
    let pack = parse_pack_yaml(yaml)?;
    validate_pack(&pack)?;
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto_reply_yaml() -> &'static str {
        r#"
name: auto-reply
version: 1.0.0
rulesSchemaVersion: 1
mode: transform
rules:
  - id: help
    on: inbound
    priority: 10
    when:
      textContainsAny: ["帮助", "help"]
    actions:
      - type: reply
        text: "输入 /help 查看帮助"
"#
    }

    #[test]
    fn valid_pack_passes() {
        let pack = parse_and_validate(auto_reply_yaml()).expect("valid");
        assert_eq!(pack.name, "auto-reply");
        assert_eq!(pack.mode, PackMode::Transform);
        assert_eq!(pack.rules.len(), 1);
    }

    #[test]
    fn unknown_field_is_rejected_with_location() {
        let yaml = r#"
name: x
version: 1.0.0
rules:
  - id: a
    actions:
      - type: log
    unknownField: 1
"#;
        let err = parse_pack_yaml(yaml).expect_err("unknown field must be rejected");
        match err {
            RuleValidationError::Yaml { line, message, .. } => {
                assert!(line > 0, "must carry line location");
                assert!(
                    message.contains("unknown") || message.contains("unknownField"),
                    "{message}"
                );
            }
            other => panic!("expected Yaml error, got {other:?}"),
        }
    }

    #[test]
    fn action_whitelist_by_mode() {
        // guard 模式只允许 block
        let yaml = r#"
name: g
version: 1.0.0
mode: guard
rules:
  - id: r1
    actions:
      - type: rewrite
        text: x
"#;
        let err = parse_and_validate(yaml).expect_err("rewrite not allowed in guard");
        assert!(
            err.to_string().contains("not allowed in `guard` mode"),
            "{err}"
        );

        // observe 只允许 log
        let yaml = r#"
name: o
version: 1.0.0
mode: observe
rules:
  - id: r1
    actions:
      - type: block
        reason: no
"#;
        assert!(parse_and_validate(yaml).is_err());
    }

    #[test]
    fn fail_closed_only_allowed_for_guard() {
        let yaml = r#"
name: t
version: 1.0.0
mode: transform
failPolicy: closed
rules:
  - id: r1
    actions:
      - type: tag
        name: x
"#;
        let err = parse_and_validate(yaml).expect_err("closed only for guard");
        assert!(err.to_string().contains("only allowed for guard"), "{err}");
    }

    #[test]
    fn unsupported_schema_version_is_rejected() {
        let yaml = r#"
name: t
version: 1.0.0
rulesSchemaVersion: 99
rules:
  - id: r1
    actions:
      - type: tag
        name: x
"#;
        let err = parse_and_validate(yaml).expect_err("schema version");
        assert!(err.to_string().contains("unsupported version"), "{err}");
    }

    #[test]
    fn duplicate_rule_ids_and_ranges_are_rejected() {
        let yaml = r#"
name: t
version: 1.0.0
mode: transform
rules:
  - id: dup
    actions:
      - type: tag
        name: a
  - id: dup
    actions:
      - type: tag
        name: b
"#;
        assert!(
            parse_and_validate(yaml)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );

        let yaml = r#"
name: t
version: 1.0.0
mode: transform
rules:
  - id: r1
    priority: 99999
    actions:
      - type: tag
        name: a
"#;
        assert!(
            parse_and_validate(yaml)
                .unwrap_err()
                .to_string()
                .contains("priority")
        );

        let yaml = r#"
name: t
version: 1.0.0
mode: transform
budgetMs: 999999
rules:
  - id: r1
    actions:
      - type: tag
        name: a
"#;
        assert!(
            parse_and_validate(yaml)
                .unwrap_err()
                .to_string()
                .contains("budgetMs")
        );
    }

    #[test]
    fn reply_not_allowed_on_outbound_rules() {
        let yaml = r#"
name: t
version: 1.0.0
mode: transform
rules:
  - id: r1
    on: outbound
    actions:
      - type: reply
        text: hi
"#;
        let err = parse_and_validate(yaml).expect_err("reply on outbound");
        assert!(err.to_string().contains("only allowed on inbound"), "{err}");
    }

    #[test]
    fn nested_rules_are_rejected() {
        // 不允许规则内部再嵌套规则（无递归）
        let yaml = r#"
name: t
version: 1.0.0
mode: transform
rules:
  - id: r1
    actions:
      - type: tag
        name: a
    rules:
      - id: nested
"#;
        assert!(parse_and_validate(yaml).is_err());
    }
}

#[cfg(test)]
mod example_pack_tests {
    use super::*;

    /// E9 验收：6 类场景的示例规则包全部通过校验器
    #[test]
    fn six_example_packs_validate() {
        let files = [
            ("auto-reply.yaml", "auto-reply"),
            ("sensitive-words.yaml", "sensitive-words"),
            ("keyword-routing.yaml", "keyword-routing"),
            ("group-welcome.yaml", "group-welcome"),
            ("command-alias.yaml", "command-alias"),
            ("message-filter.yaml", "message-filter"),
        ];
        for (file, expected_name) in files {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/rules/scenarios")
                .join(file);
            let yaml = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            let pack = parse_and_validate(&yaml).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(pack.name, expected_name);
            assert!(!pack.rules.is_empty());
        }
    }

    #[test]
    fn repository_examples_are_valid_and_rule_plugin_covers_all_modes() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest_dir.join("../../examples");
        let fixture = manifest_dir.join("../../tests/fixtures/rule-plugin");
        let mut modes = std::collections::BTreeSet::new();
        for (dir, record_modes) in [
            (root.join("rules/scenarios"), false),
            (fixture.join("rules"), true),
        ] {
            let entries =
                std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            let mut count = 0;
            for entry in entries.flatten() {
                if entry.path().extension().and_then(|e| e.to_str()) != Some("yaml") {
                    continue;
                }
                count += 1;
                let text = std::fs::read_to_string(entry.path()).unwrap();
                let pack = parse_and_validate(&text)
                    .unwrap_or_else(|e| panic!("{} must validate: {e}", entry.path().display()));
                if record_modes {
                    modes.insert(format!("{:?}", pack.mode).to_lowercase());
                }
            }
            assert!(count > 0, "{} must contain YAML examples", dir.display());
        }
        assert!(modes.contains("guard"));
        assert!(modes.contains("transform"));
        assert!(modes.contains("observe"));
    }
}
