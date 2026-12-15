// Go: internal/rules/effect_fn_iife.go

use super::prelude::*;

/// EffectFnIife detects a call of Effect.fn whose result is called in place.
pub static EFFECT_FN_IIFE: Rule = Rule {
    name: "effectFnIife",
    default_severity: Severity::Warning,
    codes: &[377011],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        let Some(made) = ctx.tp.effect_fn_call(node.expression()) else {
            return;
        };
        let module = if made.effect_module().kind() == SyntaxKind::Identifier {
            get_text_of_node(made.effect_module())
        } else {
            "Effect".to_string()
        };
        let mut hint = String::new();
        let trace = made.trace_expression();
        if trace.is_some() {
            let text = source_file_text(ctx.source_file);
            let trace = &text[trace.pos() as usize..trace.end() as usize];
            hint = format!(
                " with Effect.withSpan({trace}) piped in the end to maintain tracing spans"
            );
        }
        ctx.report_node(node, diag::X_0_1_returns_a_reusable_function_that_can_take_arguments_but_it_is_invoked_immediately_here_Effect_gen_represents_the_immediate_use_form_for_this_pattern_2_effect_effectFnIife, &[&module, made.method().as_str(), &hint]);
    }),
};
