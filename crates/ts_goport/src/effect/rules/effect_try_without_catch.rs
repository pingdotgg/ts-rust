// Go: internal/rules/effect_try_without_catch.go

use super::prelude::*;

/// EffectTryWithoutCatch reports Effect.try and Effect.tryPromise with only a
/// function: they fail with an error that says nothing.
pub static EFFECT_TRY_WITHOUT_CATCH: Rule = Rule {
    name: "effectTryWithoutCatch",
    default_severity: Severity::Off,
    codes: &[377169],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some((method, error)) = try_without_catch(ctx.tp, step) {
            let error = ctx.tp.type_text(error);
            ctx.report_node(step.callee(), diag::Effect_0_is_called_without_a_catch_handler_so_failures_surface_as_the_generic_1_The_object_form_try_catch_maps_the_cause_to_a_typed_domain_specific_error_effect_effectTryWithoutCatch, &[method, error]);
        }
    }),
};

/// The name of the function, and the type of the error.
fn try_without_catch(tp: &mut TypeParser<'_>, step: Step) -> Option<(&'static str, TypeId)> {
    let method = if tp.step_calls(step, 0, member!("try")) {
        "try"
    } else if tp.step_calls(step, 0, member!("tryPromise")) {
        "tryPromise"
    } else {
        return None;
    };
    // The object `{ try, catch }` has no call signature. `any` can be one or the
    // other.
    let input = step.input_type();
    if input.is_nil() || input.flags().intersects(TypeFlags::ANY) || !tp.is_callable(input) {
        return None;
    }
    let error = tp.strict_effect_type(step.out_type())?.e;
    error.is_some().then_some((method, error))
}
