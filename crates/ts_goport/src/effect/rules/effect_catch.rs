// Go: internal/rules/global_error_in_effect_catch.go,
// unknown_in_effect_catch.go

use super::prelude::*;

pub static GLOBAL_ERROR_IN_EFFECT_CATCH: Rule = Rule {
    name: "globalErrorInEffectCatch",
    default_severity: Severity::Warning,
    codes: &[377022],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        if catch_returns(ctx.tp, call, |tp, t| tp.is_of_kind(t, EffectKind::Error)) {
            let text = get_text_of_node(call.expression());
            ctx.report_node(call.expression(), diag::The_catch_callback_in_0_returns_the_global_Error_type_Untagged_errors_merge_together_in_the_Effect_error_channel_and_lose_type_level_distinction_a_tagged_error_preserves_that_distinction_and_can_wrap_the_original_error_in_a_cause_property_effect_globalErrorInEffectCatch, &[&text]);
        }
    }),
};

pub static UNKNOWN_IN_EFFECT_CATCH: Rule = Rule {
    name: "unknownInEffectCatch",
    default_severity: Severity::Warning,
    codes: &[377021],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let is_untyped =
            |_: &mut TypeParser<'_>, t: TypeId| t.flags().intersects(TypeFlags::ANY_OR_UNKNOWN);
        if catch_returns(ctx.tp, call, is_untyped) {
            let text = get_text_of_node(call.expression());
            ctx.report_node(call.expression(), diag::The_catch_callback_in_0_returns_unknown_so_the_Effect_error_type_stays_untyped_A_specific_typed_error_preserves_error_channel_information_for_example_by_narrowing_the_value_or_wrapping_it_in_Data_TaggedError_effect_unknownInEffectCatch, &[&text]);
        }
    }),
};

/// `call` is `Effect.tryPromise({ try, catch })` or so, and `test` holds for
/// what `catch` returns.
fn catch_returns(
    tp: &mut TypeParser<'_>,
    call: Node,
    test: fn(&mut TypeParser<'_>, TypeId) -> bool,
) -> bool {
    static MAKERS: [ExportMember; 4] = [
        ExportMember::new("tryPromise"),
        ExportMember::new("try"),
        ExportMember::new("tryMap"),
        ExportMember::new("tryMapPromise"),
    ];
    if !tp.is_one_of_effect(call.expression(), &MAKERS) {
        return false;
    }
    let signature = tp.checker.get_resolved_signature_exported(call);
    if signature.is_nil() || signature.parameters().is_empty() {
        return false;
    }
    let parameter = signature.parameters()[0];
    let options = tp.checker.get_type_of_symbol_at_location(parameter, call);
    tp.unroll_union_members(options).into_iter().any(|options| {
        let catch = tp.type_of_property(options, "catch", call);
        let returned = tp.first_return_type(catch);
        returned.is_some() && test(tp, returned)
    })
}
