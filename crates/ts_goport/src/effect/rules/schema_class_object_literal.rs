// Go: internal/rules/schema_class_object_literal.go

use super::prelude::*;

pub static SCHEMA_CLASS_OBJECT_LITERAL: Rule = Rule {
    name: "schemaClassObjectLiteral",
    default_severity: Severity::Warning,
    codes: &[377149],
    only: None,
    check: Check::NotPorted,
};
