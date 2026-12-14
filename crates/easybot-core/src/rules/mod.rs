//! 声明式规则包（Rules）契约与运行时（Epic #260 / E8–E9 契约、E11–E13 运行时）
//!
//! - [`schema`]：Rules Manifest + DSL Schema（`rulesSchemaVersion`、mode、failPolicy、规则/动作/匹配条件）；
//! - [`validate`]：两级校验（YAML/Schema 定位 + 语义/白名单/范围）；
//! - [`engine`]：Guard / Transform / Observe 三类执行模型、不可变快照热加载、命中日志。
//!
//! 规则包目录：`{plugins_dir}/rules/<pack>/{plugin.yaml, rules/*.yaml}`。

pub mod engine;
pub mod schema;
pub mod validate;

pub use engine::{HitLog, HitRecord, RulesEngine, SnapshotInfo};
pub use schema::{Action, FailPolicy, PackMode, Rule, RuleDirection, RulesPack};
pub use validate::{RuleValidationError, parse_and_validate, parse_pack_yaml, validate_pack};
