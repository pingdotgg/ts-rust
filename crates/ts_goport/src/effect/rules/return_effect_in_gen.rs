// Go: internal/rules/return_effect_in_gen.go

use super::prelude::*;

/// ReturnEffectInGen detects a return of an Effect in an Effect generator.
pub static RETURN_EFFECT_IN_GEN: Rule = Rule {
    name: "returnEffectInGen",
    default_severity: Severity::Suggestion,
    codes: &[377014],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ReturnStatement], |ctx, node| {
        if returns_effect_in_gen(ctx.tp, node) {
            ctx.report_node(node, diag::This_generator_returns_an_Effect_able_value_directly_which_produces_a_nested_Effect_Effect_If_the_intended_result_is_the_inner_Effect_value_return_yield_Asterisk_represents_that_form_effect_returnEffectInGen, &[]);
        }
    }),
};

pub fn returns_effect_in_gen(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let returned = node.expression();
    if returned.is_nil()
        || returned.kind() == SyntaxKind::YieldExpression
        || !tp
            .get_effect_context_flags(node)
            .intersects(EffectContextFlags::CAN_YIELD_EFFECT)
    {
        return false;
    }
    let t = tp.get_type_at_location(returned);
    t.is_some() && tp.strict_is_effect_type(t)
}
