// Go: internal/rules/for_loop_push_to_for_each.go

use super::prelude::*;

pub static FOR_LOOP_PUSH_TO_FOR_EACH: Rule = Rule {
    name: "forLoopPushToForEach",
    default_severity: Severity::Off,
    codes: &[377170],
    only: None,
    check: Check::NotPorted,
};
