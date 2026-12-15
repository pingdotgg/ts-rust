//! Port of Effect-TS/tsgo `internal/fixables/catch_to_or_else_succeed.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_to_or_else_succeed::catch_to_or_else_succeed;

pub static CATCH_TO_OR_ELSE_SUCCEED_FIX: Fixable = Fixable {
    error_codes: &[377095],
    fix_ids: &["catchToOrElseSucceed_fix"],
    fix: Fix::Rename(catch_to_or_else_succeed),
};
