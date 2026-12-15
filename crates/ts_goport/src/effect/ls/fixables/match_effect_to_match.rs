//! Port of Effect-TS/tsgo `internal/fixables/match_effect_to_match.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::match_effect_to_match::match_effect_to_match;

pub static MATCH_EFFECT_TO_MATCH_FIX: Fixable = Fixable {
    error_codes: &[377125],
    fix_ids: &["matchEffectToMatch_fix"],
    fix: Fix::Rename(match_effect_to_match),
};
