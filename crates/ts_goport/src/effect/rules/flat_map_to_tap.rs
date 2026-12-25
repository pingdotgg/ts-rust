// Go: internal/rules/flat_map_to_tap.go

use super::prelude::*;

pub static FLAT_MAP_TO_TAP: Rule = Rule {
    name: "flatMapToTap",
    default_severity: Severity::Suggestion,
    codes: &[377144],
    only: None,
    check: Check::NotPorted,
};
