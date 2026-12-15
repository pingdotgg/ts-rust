// Go: internal/rules/missing_star_in_yield_effect_gen.go

use super::prelude::*;

/// MissingStarInYieldEffectGen detects `yield` of an Effect without the star.
pub static MISSING_STAR_IN_YIELD_EFFECT_GEN: Rule = Rule {
    name: "missingStarInYieldEffectGen",
    default_severity: Severity::Error,
    codes: &[377007, 377008],
    only: None,
    check: Check::Nodes(&[SyntaxKind::YieldExpression], |ctx, node| {
        let generator = effect_generator_without_star(ctx.tp, node);
        if generator.is_some() {
            let related = ctx.related(
                generator,
                diag::Inside_this_Effect_generator_effect_missingStarInYieldEffectGen,
                &[],
            );
            ctx.report_related(ctx.get_error_range(node), diag::This_uses_yield_for_an_Effect_value_yield_Asterisk_is_the_Effect_aware_form_in_this_context_effect_missingStarInYieldEffectGen, &[], vec![related]);
        }
    }),
};

/// The Effect generator in which `yield` has no star. Nil for another `yield`.
pub fn effect_generator_without_star(tp: &mut TypeParser<'_>, node: Node) -> Node {
    if node.expression().is_some()
        && node.asterisk_token().is_nil()
        && tp
            .get_effect_context_flags(node)
            .intersects(EffectContextFlags::CAN_YIELD_EFFECT)
    {
        tp.get_effect_yield_generator_function(node)
    } else {
        Node::NIL
    }
}
