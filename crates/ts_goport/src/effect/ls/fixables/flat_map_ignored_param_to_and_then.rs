//! Port of Effect-TS/tsgo `internal/fixables/flat_map_ignored_param_to_and_then.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::flat_map_ignored_param_to_and_then::flat_map_ignored_param_to_and_then;

pub static FLAT_MAP_IGNORED_PARAM_TO_AND_THEN_FIX: Fixable = Fixable {
    error_codes: &[377132],
    fix_ids: &["flatMapIgnoredParamToAndThen_fix"],
    fix: Fix::Rename(flat_map_ignored_param_to_and_then),
};
