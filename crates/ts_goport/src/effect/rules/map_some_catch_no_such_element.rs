// Go: internal/rules/map_some_catch_no_such_element.go

use super::prelude::*;

pub static MAP_SOME_CATCH_NO_SUCH_ELEMENT: Rule = Rule {
    name: "mapSomeCatchNoSuchElement",
    default_severity: Severity::Suggestion,
    codes: &[377167],
    only: Some(EffectMajorVersion::V4),
    check: Check::NotPorted,
};
