// Go: internal/rules/on_exit_failure_to_on_error.go

use super::prelude::*;

pub static ON_EXIT_FAILURE_TO_ON_ERROR: Rule = Rule {
    name: "onExitFailureToOnError",
    default_severity: Severity::Suggestion,
    codes: &[377184],
    only: None,
    check: Check::NotPorted,
};
