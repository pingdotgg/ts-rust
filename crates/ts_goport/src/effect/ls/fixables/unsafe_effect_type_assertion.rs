//! Port of Effect-TS/tsgo `internal/fixables/unsafe_effect_type_assertion.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unsafe_effect_type_assertion::{ASSERTIONS, narrowed_channels};

pub static UNSAFE_EFFECT_TYPE_ASSERTION_FIX: Fixable = Fixable {
    error_codes: &[377075],
    fix_ids: &["unsafeEffectTypeAssertion_fix"],
    fix: Fix::Popped(ASSERTIONS, |ctx, node| {
        if !narrowed_channels(ctx.tp, node).is_empty() && ctx.touches(node) {
            ctx.action("Remove the unsafe assertion", &mut |tracker| {
                tracker.replace(node, node.expression());
            });
        }
    }),
};
