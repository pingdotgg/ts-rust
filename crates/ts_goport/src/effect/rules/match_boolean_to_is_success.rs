// Go: internal/rules/match_boolean_to_is_success.go

use super::prelude::*;

pub static MATCH_BOOLEAN_TO_IS_SUCCESS: Rule = Rule {
    name: "matchBooleanToIsSuccess",
    default_severity: Severity::Suggestion,
    codes: &[377173, 377174],
    only: None,
    check: Check::NotPorted,
};
