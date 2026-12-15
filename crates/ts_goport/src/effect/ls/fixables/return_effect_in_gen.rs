//! Port of Effect-TS/tsgo `internal/fixables/return_effect_in_gen.go`.

use super::missing_star_in_yield_effect_gen::yield_star;
use crate::effect::ls::prelude::*;
use crate::effect::rules::return_effect_in_gen::returns_effect_in_gen;

pub static RETURN_EFFECT_IN_GEN_FIX: Fixable = Fixable {
    error_codes: &[377014],
    fix_ids: &["returnEffectInGen_fix"],
    fix: Fix::Nodes(&[SyntaxKind::ReturnStatement], |ctx, node| {
        if ctx.touches(node) && returns_effect_in_gen(ctx.tp, node) {
            let returned = node.expression();
            yield_star(ctx, "Add yield* statement", returned, returned);
        }
    }),
};
