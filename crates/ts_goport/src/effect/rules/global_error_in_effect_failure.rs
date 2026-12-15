// Go: internal/rules/global_error_in_effect_failure.go

use super::prelude::*;

pub static GLOBAL_ERROR_IN_EFFECT_FAILURE: Rule = Rule {
    name: "globalErrorInEffectFailure",
    default_severity: Severity::Warning,
    codes: &[377023],
    only: None,
    check: Check::Nodes(&[SyntaxKind::NewExpression], |ctx, new| {
        let t = ctx.tp.get_type_at_location(new);
        if t.is_nil() || !ctx.tp.is_of_kind(t, EffectKind::Error) {
            return;
        }
        // The first Effect around the error has it as its failure.
        let mut node = new.parent();
        while node.is_some() {
            let t = ctx.tp.get_type_at_location(node);
            if let Some(effect) = ctx.tp.effect_type(t) {
                let mut errors = ctx.tp.unroll_union_members(effect.e).into_iter();
                if errors.any(|error| ctx.tp.is_of_kind(error, EffectKind::Error)) {
                    ctx.report_node(new, diag::Global_Error_loses_type_safety_as_untagged_errors_merge_together_in_the_Effect_failure_channel_Consider_using_a_tagged_error_and_optionally_wrapping_the_original_in_a_cause_property_effect_globalErrorInEffectFailure, &[]);
                }
                return;
            }
            node = node.parent();
        }
    }),
};
