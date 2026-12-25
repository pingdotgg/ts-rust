// Go: internal/rules/fail_cause_to_constructor.go

use super::prelude::*;

pub static FAIL_CAUSE_TO_CONSTRUCTOR: Rule = Rule {
    name: "failCauseToConstructor",
    default_severity: Severity::Suggestion,
    codes: &[377155],
    only: None,
    check: Check::NotPorted,
};
