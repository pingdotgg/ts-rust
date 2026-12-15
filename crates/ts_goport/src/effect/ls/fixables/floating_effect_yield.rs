//! Port of Effect-TS/tsgo `internal/fixables/floating_effect_yield.go`.

use super::missing_star_in_yield_effect_gen::yield_star;
use crate::effect::ls::prelude::*;
use crate::effect::rules::floating_effect::floating_effect_type;

pub static FLOATING_EFFECT_YIELD_FIX: Fixable = Fixable {
    error_codes: &[377001, 377058],
    fix_ids: &["floatingEffectYield_fix"],
    fix: Fix::Nodes(&[SyntaxKind::ExpressionStatement], |ctx, node| {
        let expression = node.expression();
        let Some(t) = floating_effect_type(ctx.tp, expression) else {
            return;
        };
        let flags = ctx.tp.get_effect_context_flags(expression);
        if ctx.touches(expression)
            && flags.intersects(EffectContextFlags::CAN_YIELD_EFFECT)
            && ctx.tp.effect_yieldable_type(t).is_some()
        {
            yield_star(ctx, "Add yield* statement", expression, expression);
        }
    }),
};
