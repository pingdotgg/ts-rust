// Go: internal/rules/promise_race_in_effect.go

use super::prelude::*;

pub static PROMISE_RACE_IN_EFFECT: Rule = Rule {
    name: "promiseRaceInEffect",
    default_severity: Severity::Off,
    codes: &[377212, 377213],
    only: None,
    check: Check::NotPorted,
};
