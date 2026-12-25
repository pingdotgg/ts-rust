// Go: internal/rules/prefer_schema_tagged_error.go

use super::prelude::*;

pub static PREFER_SCHEMA_TAGGED_ERROR: Rule = Rule {
    name: "preferSchemaTaggedError",
    default_severity: Severity::Off,
    codes: &[377139],
    only: None,
    check: Check::NotPorted,
};
