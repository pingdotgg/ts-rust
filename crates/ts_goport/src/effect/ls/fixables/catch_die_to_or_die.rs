//! Port of Effect-TS/tsgo `internal/fixables/catch_die_to_or_die.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_die_to_or_die::catch_die_to_or_die;

pub static CATCH_DIE_TO_OR_DIE_FIX: Fixable = Fixable {
    error_codes: &[377115],
    fix_ids: &["catchDieToOrDie_fix"],
    fix: Fix::Replace(|tp, step| {
        catch_die_to_or_die(tp, step).filter(|_| !step.has_type_arguments())
    }),
};
