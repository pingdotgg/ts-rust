// Go: internal/rules/error_payload_shadows_name.go

use super::prelude::*;

pub static ERROR_PAYLOAD_SHADOWS_NAME: Rule = Rule {
    name: "errorPayloadShadowsName",
    default_severity: Severity::Suggestion,
    codes: &[377145],
    only: None,
    check: Check::NotPorted,
};
