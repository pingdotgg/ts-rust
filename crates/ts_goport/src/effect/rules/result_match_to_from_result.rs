// Go: internal/rules/result_match_to_from_result.go

use super::prelude::*;

pub static RESULT_MATCH_TO_FROM_RESULT: Rule = Rule {
    name: "resultMatchToFromResult",
    default_severity: Severity::Suggestion,
    codes: &[377165],
    only: Some(EffectMajorVersion::V4),
    check: Check::NotPorted,
};
