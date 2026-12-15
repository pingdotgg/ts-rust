//! Port of Effect-TS/tsgo `internal/fixables/catch_all_to_map_error.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_all_to_map_error::catch_all_to_map_error;

pub static CATCH_ALL_TO_MAP_ERROR_FIX: Fixable = Fixable {
    error_codes: &[377010],
    fix_ids: &["catchAllToMapError_fix"],
    fix: Fix::Steps(|ctx, step| {
        if let Some((call, argument)) = catch_all_to_map_error(ctx.tp, step) {
            ctx.change_step(step, "mapError", &mut |tracker| {
                tracker.rename_effect_method(step.callee(), "mapError");
                tracker.keep_part(call, argument);
            });
        }
    }),
};
