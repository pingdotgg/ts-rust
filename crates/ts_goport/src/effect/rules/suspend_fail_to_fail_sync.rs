// Go: internal/rules/suspend_fail_to_fail_sync.go

use super::prelude::*;

pub static SUSPEND_FAIL_TO_FAIL_SYNC: Rule = Rule {
    name: "suspendFailToFailSync",
    default_severity: Severity::Suggestion,
    codes: &[377163],
    only: None,
    check: Check::NotPorted,
};
