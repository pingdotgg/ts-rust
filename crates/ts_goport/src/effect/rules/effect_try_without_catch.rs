// Go: internal/rules/effect_try_without_catch.go

use super::prelude::*;

pub static EFFECT_TRY_WITHOUT_CATCH: Rule = Rule {
    name: "effectTryWithoutCatch",
    default_severity: Severity::Off,
    codes: &[377169],
    only: None,
    check: Check::NotPorted,
};
