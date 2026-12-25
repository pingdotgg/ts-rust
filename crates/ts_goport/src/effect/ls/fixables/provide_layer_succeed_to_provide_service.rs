//! Port of Effect-TS/tsgo `internal/fixables/provide_layer_succeed_to_provide_service.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::provide_layer_succeed_to_provide_service::provided_layer;

pub static PROVIDE_LAYER_SUCCEED_TO_PROVIDE_SERVICE_FIX: Fixable = Fixable {
    error_codes: &[377124],
    fix_ids: &["provideLayerSucceedToProvideService_fix"],
    // The new call has no place for the type arguments of the layer.
    fix: Fix::Replace(|tp, step| {
        let (new, layer) = provided_layer(tp, step)?;
        (!layer.has_type_arguments()).then_some(new)
    }),
};
