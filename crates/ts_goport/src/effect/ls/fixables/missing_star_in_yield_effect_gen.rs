//! Port of Effect-TS/tsgo `internal/fixables/missing_star_in_yield_effect_gen.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::missing_star_in_yield_effect_gen::effect_generator_without_star;

// Go: fixables/missing_star_in_yield_effect_gen.go:12 MissingStarInYieldEffectGenFix
pub static MISSING_STAR_IN_YIELD_EFFECT_GEN_FIX: Fixable = Fixable {
    error_codes: &[377008],
    fix_ids: &["missingStarInYieldEffectGen_fix"],
    fix: Fix::Nodes(&[SyntaxKind::YieldExpression], add_star),
};

// Go: fixables/missing_star_in_yield_effect_gen.go runMissingStarInYieldEffectGenFix
fn add_star(ctx: &mut ActionContext<'_, '_>, node: Node) {
    if effect_generator_without_star(ctx.tp, node).is_some() && ctx.touches(node) {
        yield_star(ctx, "Replace yield with yield*", node, node.expression());
    }
}

/// An action that puts `yield* expression` in the place of `node`.
pub(super) fn yield_star(
    ctx: &ActionContext<'_, '_>,
    description: &str,
    node: Node,
    expression: Node,
) {
    ctx.action(description, &mut |tracker| {
        let f = tracker.node_factory();
        let star = f.new_token(SyntaxKind::AsteriskToken);
        let new = f.new_yield_expression(star, f.deep_clone_node(expression));
        tracker.replace_by_new(node, new);
    });
}
