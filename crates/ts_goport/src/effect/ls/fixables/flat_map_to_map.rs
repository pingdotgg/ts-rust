//! Port of Effect-TS/tsgo `internal/fixables/flat_map_to_map.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::flat_map_to_map::flat_map_to_map;

pub static FLAT_MAP_TO_MAP_FIX: Fixable = Fixable {
    error_codes: &[377100],
    fix_ids: &["flatMapToMap_fix"],
    fix: Fix::Rename(flat_map_to_map),
};
