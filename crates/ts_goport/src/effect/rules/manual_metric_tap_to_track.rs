// Go: internal/rules/manual_metric_tap_to_track.go

use super::prelude::*;

/// ManualMetricTapToTrack suggests using Effect.trackSuccesses and the ones like
/// it instead of an Effect.tap that only updates a metric.
pub static MANUAL_METRIC_TAP_TO_TRACK: Rule = Rule {
    name: "manualMetricTapToTrack",
    default_severity: Severity::Suggestion,
    codes: &[377154],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if let Some(names) = tap_that_tracks(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_0_expresses_recording_a_metric_on_every_1_directly_effect_manualMetricTapToTrack, &names);
        }
    }),
};

/// The function that does the same as `step`, and what it records.
fn tap_that_tracks(tp: &mut TypeParser<'_>, step: Step) -> Option<[&'static str; 2]> {
    if step.args().len() != 1 || step.has_type_arguments() {
        return None;
    }
    let argument = step.args()[0];
    let lazy = parse_lazy_expression(argument, LazyExpressionFlags::NONE);
    if let Some(lazy) = lazy {
        if lazy.params.iter().any(is_this_parameter) {
            return None;
        }
        let [metric, input] = metric_update(tp, lazy.expression)?;
        // The function reads the metric each time it runs, and the replacement
        // one time.
        if !tp.is_expression_value_stable_at_location(metric, step.callee()) {
            return None;
        }
        // Another input goes into an arrow function with the same parameters.
        let is_parameter = match lazy.params[..] {
            [parameter] if is_plain_parameter(parameter) => {
                let symbol = tp.get_symbol_at_location(parameter.name());
                tp.refers_to(input, symbol)
            }
            _ => false,
        };
        let mut moved = lazy.params.iter().chain([input]);
        if !is_parameter && moved.any(|node| tp.uses_function_own_bindings(lazy.node, node)) {
            return None;
        }
    } else {
        metric_update(tp, argument)?;
    }
    if tp.is_effect_api(step.callee(), member!("tap")) {
        return Some(["trackSuccesses", "success"]);
    }
    // Only `tap` can have an Effect in place of a function.
    lazy?;
    if tp.is_effect_api(step.callee(), member!("tapError")) {
        return Some(["trackErrors", "error"]);
    }
    tp.is_effect_api(step.callee(), member!("tapDefect"))
        .then_some(["trackDefects", "defect"])
}

/// The arguments of the call `Metric.update(metric, input)`.
// Go: rules/manual_metric_tap_to_track.go metricUpdateCall
fn metric_update(tp: &mut TypeParser<'_>, node: Node) -> Option<[Node; 2]> {
    let call = call_in(node);
    let &[metric, input] = &call.arguments()[..] else {
        return None;
    };
    let found = call.question_dot_token().is_nil()
        && call.type_arguments().is_empty()
        && metric.kind() != SyntaxKind::SpreadElement
        && input.kind() != SyntaxKind::SpreadElement
        && tp.is_metric_api(call.expression(), member!("update"));
    found.then_some([metric, input])
}
