//! Port of Effect-TS/tsgo `internal/fixables/effect_map_void.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::effect_map_void::effect_map_void;

pub static EFFECT_MAP_VOID_FIX: Fixable = Fixable {
    error_codes: &[377018],
    fix_ids: &["effectMapVoid_fix"],
    fix: Fix::Replace(effect_map_void),
};
