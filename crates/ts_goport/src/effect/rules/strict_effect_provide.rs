// Go: internal/rules/strict_effect_provide.go

use super::prelude::*;

pub static STRICT_EFFECT_PROVIDE: Rule = Rule {
    name: "strictEffectProvide",
    default_severity: Severity::Off,
    codes: &[377032],
    only: None,
    check: Check::Popped(&[SyntaxKind::CallExpression], |ctx, call| {
        if call.arguments().is_empty()
            || !ctx.tp.is_effect_api(call.expression(), member!("provide"))
        {
            return;
        }
        let has_layer = call.arguments().into_iter().any(|argument| {
            let t = ctx.tp.get_type_at_location(argument);
            ctx.tp.layer_type(t).is_some()
        });
        if has_layer {
            ctx.report_node(call, diag::Effect_provide_with_a_Layer_should_only_be_used_at_application_entry_points_If_this_is_an_entry_point_you_can_safely_disable_this_diagnostic_Otherwise_using_Effect_provide_may_break_scope_lifetimes_Compose_all_layers_at_your_entry_point_and_provide_them_at_once_effect_strictEffectProvide, &[]);
        }
    }),
};
