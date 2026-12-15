//! Port of Effect-TS/tsgo `internal/fixables/provide_layer_succeed_to_provide_service.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::provide_layer_succeed_to_provide_service::provide_layer_succeed_to_provide_service;

pub static PROVIDE_LAYER_SUCCEED_TO_PROVIDE_SERVICE_FIX: Fixable = Fixable {
    error_codes: &[377124],
    fix_ids: &["provideLayerSucceedToProvideService_fix"],
    fix: Fix::Replace(provide_layer_succeed_to_provide_service),
};
