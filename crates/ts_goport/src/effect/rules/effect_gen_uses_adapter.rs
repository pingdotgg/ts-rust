// Go: internal/rules/effect_gen_uses_adapter.go

use super::prelude::*;

pub static EFFECT_GEN_USES_ADAPTER: Rule = Rule {
    name: "effectGenUsesAdapter",
    default_severity: Severity::Warning,
    codes: &[377027],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let Some(found) = ctx.tp.effect_gen_call(call) else {
            return;
        };
        let adapter = found.generator_function().parameters().at(0);
        if adapter.is_some() {
            ctx.report_node(adapter, diag::The_adapter_of_Effect_gen_is_not_required_anymore_it_is_now_just_an_alias_of_pipe_effect_effectGenUsesAdapter, &[]);
        }
    }),
};
