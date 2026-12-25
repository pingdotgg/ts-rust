// Go: internal/rules/flat_map_provide_service_to_provide_service_effect.go

use super::prelude::*;

pub static FLAT_MAP_PROVIDE_SERVICE_TO_PROVIDE_SERVICE_EFFECT: Rule = Rule {
    name: "flatMapProvideServiceToProvideServiceEffect",
    default_severity: Severity::Suggestion,
    codes: &[377194],
    only: None,
    check: Check::NotPorted,
};
