// Go: internal/rules/flat_map_ignored_param_to_and_then.go

use super::prelude::*;

/// FlatMapIgnoredParamToAndThen suggests using Effect.andThen when an
/// Effect.flatMap callback has no parameter and returns a stable value.
pub static FLAT_MAP_IGNORED_PARAM_TO_AND_THEN: Rule = Rule {
    name: "flatMapIgnoredParamToAndThen",
    default_severity: Severity::Suggestion,
    codes: &[377132],
    only: None,
    check: Check::Steps(|ctx, step| {
        if flat_map_ignored_param_to_and_then(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_andThen_expresses_this_sequencing_more_directly_than_Effect_flatMap_with_a_zero_parameter_callback_effect_flatMapIgnoredParamToAndThen, &[]);
        }
    }),
};

pub fn flat_map_ignored_param_to_and_then(
    tp: &mut TypeParser<'_>,
    step: Step,
) -> Option<Renamed> {
    if !tp.step_calls(step, 1, member!("flatMap")) {
        return None;
    }
    let callback = parse_lazy_expression(step.args()[0], LazyExpressionFlags::THUNK)?;
    if !tp.is_expression_value_stable_at_location(callback.expression, step.callee()) {
        return None;
    }
    let t = tp.get_type_at_location(callback.expression);
    tp.effect_type(t)?;
    Some(Renamed {
        method: "andThen",
        parts: [(callback.node, callback.expression), Default::default()],
    })
}
