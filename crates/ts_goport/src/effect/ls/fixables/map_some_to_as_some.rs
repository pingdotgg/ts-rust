//! Port of Effect-TS/tsgo `internal/fixables/map_some_to_as_some.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::map_some_to_as_some::map_some_to_as_some;

pub static MAP_SOME_TO_AS_SOME_FIX: Fixable = Fixable {
    error_codes: &[377114],
    fix_ids: &["mapSomeToAsSome_fix"],
    fix: Fix::Replace(map_some_to_as_some),
};
