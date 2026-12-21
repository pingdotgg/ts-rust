// Go: internal/rules/catch_refail_to_tap_error.go

use super::prelude::*;

/// CatchRefailToTapError suggests using Effect.tapError when a catch handler
/// does something and fails with the same error again.
pub static CATCH_REFAIL_TO_TAP_ERROR: Rule = Rule {
    name: "catchRefailToTapError",
    default_severity: Severity::Suggestion,
    codes: &[377133],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if ctx.tp.step_calls(step, 1, member!("catch"))
            && let Some(input) = ctx.tp.strict_effect_type(step.input_type())
            && input.e.is_some()
            && !input.e.flags().intersects(TypeFlags::NEVER)
            && refails_with_its_error(ctx.tp, step.args()[0])
        {
            ctx.report_node(step.callee(), diag::Use_Effect_tapError_to_observe_the_error_and_preserve_the_original_failure_without_having_to_re_fail_it_effect_catchRefailToTapError, &[]);
        }
    }),
};

/// `handler` is `(error) => effect.pipe(Effect.andThen(Effect.fail(error)))` or
/// the same with Effect.flatMap.
fn refails_with_its_error(tp: &mut TypeParser<'_>, handler: Node) -> bool {
    let Some(lazy) = parse_lazy_expression(handler, LazyExpressionFlags::NONE) else {
        return false;
    };
    if lazy.params.len() != 1 {
        return false;
    }
    let error = tp.unassigned_parameter(lazy.params[0]);
    if error.is_nil() {
        return false;
    }
    let Some(flow) = tp.longest_piping_flow_at(lazy.expression, false) else {
        return false;
    };
    let Some(&step) = flow.transformations().last() else {
        return false;
    };
    if step.args().len() != 1 || tp.strict_effect_type(step.input_type()).is_none() {
        return false;
    }
    let mut refail = lazy_expression(step.args()[0], LazyExpressionFlags::THUNK);
    if tp.is_effect_api(step.callee(), member!("andThen")) {
        if refail.is_nil() {
            refail = step.args()[0];
        }
    } else if !tp.is_effect_api(step.callee(), member!("flatMap")) {
        return false;
    }
    let Some(flow) = tp.longest_piping_flow_at(refail, false) else {
        return false;
    };
    let &[fail] = &*flow.transformations() else {
        return false;
    };
    let failed = skip_parentheses(flow.subject_node());
    failed.kind() == SyntaxKind::Identifier
        && tp.get_symbol_at_location(failed) == error
        && tp.step_calls(fail, 0, member!("fail"))
}
