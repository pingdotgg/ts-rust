//! Port of Effect-TS/tsgo `internal/fixables/catch_to_ignore.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_to_ignore::catch_to_ignore;

pub static CATCH_TO_IGNORE_FIX: Fixable = Fixable {
    error_codes: &[377099],
    fix_ids: &["catchToIgnore_fix"],
    fix: Fix::Replace(catch_to_ignore),
};
