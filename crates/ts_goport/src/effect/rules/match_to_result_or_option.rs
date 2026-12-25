// Go: internal/rules/match_to_result_or_option.go

use super::prelude::*;

pub static MATCH_TO_RESULT_OR_OPTION: Rule = Rule {
    name: "matchToResultOrOption",
    default_severity: Severity::Suggestion,
    codes: &[377175],
    only: None,
    check: Check::NotPorted,
};
