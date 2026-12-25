// Go: internal/rules/flat_map_identity_to_flatten.go

use super::prelude::*;

pub static FLAT_MAP_IDENTITY_TO_FLATTEN: Rule = Rule {
    name: "flatMapIdentityToFlatten",
    default_severity: Severity::Suggestion,
    codes: &[377151],
    only: None,
    check: Check::NotPorted,
};
