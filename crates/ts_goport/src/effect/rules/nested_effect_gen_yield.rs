// Go: internal/rules/nested_effect_gen_yield.go

use super::prelude::*;

pub static NESTED_EFFECT_GEN_YIELD: Rule = Rule {
    name: "nestedEffectGenYield",
    default_severity: Severity::Off,
    codes: &[377083],
    only: None,
    check: Check::Nodes(&[SyntaxKind::YieldExpression], |ctx, node| {
        let inner = node.expression();
        if node.asterisk_token().is_some()
            && ctx.tp.can_yield_effect(node)
            && ctx.tp.effect_gen_call(inner).is_some()
        {
            ctx.report_node(inner, diag::This_yield_Asterisk_is_applied_to_a_nested_Effect_gen_that_can_be_inlined_in_the_parent_Effect_generator_context_effect_nestedEffectGenYield, &[]);
        }
    }),
};
