//! Port of Effect-TS/tsgo `internal/fixables/match_effect_to_map_both.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::match_effect_to_map_both::match_effect_to_map_both;

pub static MATCH_EFFECT_TO_MAP_BOTH_FIX: Fixable = Fixable {
    error_codes: &[377126],
    fix_ids: &["matchEffectToMapBoth_fix"],
    fix: Fix::Rename(match_effect_to_map_both),
};
