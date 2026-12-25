// Go: internal/rules/map_const_to_as.go

use super::prelude::*;

pub static MAP_CONST_TO_AS: Rule = Rule {
    name: "mapConstToAs",
    default_severity: Severity::Suggestion,
    codes: &[377152],
    only: None,
    check: Check::NotPorted,
};
