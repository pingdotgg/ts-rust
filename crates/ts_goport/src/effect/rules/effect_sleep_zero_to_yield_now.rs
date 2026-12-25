// Go: internal/rules/effect_sleep_zero_to_yield_now.go

use super::prelude::*;

pub static EFFECT_SLEEP_ZERO_TO_YIELD_NOW: Rule = Rule {
    name: "effectSleepZeroToYieldNow",
    default_severity: Severity::Suggestion,
    codes: &[377142],
    only: None,
    check: Check::NotPorted,
};
