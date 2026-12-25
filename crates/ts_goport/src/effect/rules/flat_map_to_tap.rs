// Go: internal/rules/flat_map_to_tap.go

use super::prelude::*;

/// FlatMapToTap suggests using Effect.tap when a callback of Effect.flatMap or
/// Effect.andThen runs an effect and gives its parameter again.
pub static FLAT_MAP_TO_TAP: Rule = Rule {
    name: "flatMapToTap",
    default_severity: Severity::Suggestion,
    codes: &[377144],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some((callee, method)) = observes(ctx.tp, step) {
            ctx.report_node(callee, diag::Effect_tap_expresses_this_observation_more_directly_than_Effect_0_with_a_manual_re_yield_effect_flatMapToTap, &[method]);
        }
    }),
};

/// The function that `step` calls and its name, when its callback gives back the
/// value that it got.
fn observes(tp: &mut TypeParser<'_>, step: Step) -> Option<(Node, &'static str)> {
    let mut callee = step.callee();
    let mut argument = step.args().at(0);
    let mut count = step.args().len();
    let is_call = step.kind() == TransformationKind::Call;
    // The flows do not know `Effect.andThen(f)(x)` as a step with `f`.
    if is_call
        && callee.kind() == SyntaxKind::CallExpression
        && callee.arguments().len() == 1
        && callee.type_argument_list().is_nil()
        && tp.is_effect_api(callee.expression(), member!("andThen"))
    {
        (argument, count) = (callee.arguments().at(0), 1);
        callee = callee.expression();
    }
    if count != 1 || !step.type_arguments().is_nil() || is_optional_chain(callee) {
        return None;
    }
    let method = if tp.is_effect_api(callee, member!("flatMap")) {
        "flatMap"
    } else if tp.is_effect_api(callee, member!("andThen")) {
        "andThen"
    } else {
        return None;
    };
    let callback = parse_lazy_expression(argument, LazyExpressionFlags::MULTI_STATEMENT)?;
    let &[parameter] = &callback.params[..] else {
        return None;
    };
    if callback.node.type_().is_some()
        || !is_plain_parameter(parameter)
        || is_call && parameter.type_().is_some()
    {
        return None;
    }
    let input = tp.strict_effect_type(step.input_type())?;
    let output = tp.strict_effect_type(step.out_type())?;
    if input.a != output.a {
        return None;
    }
    let symbol = tp.unassigned_parameter(parameter);
    if symbol.is_nil() || symbol.declarations().len() != 1 {
        return None;
    }
    let returned = tp.longest_piping_flow_at(callback.expression, false)?;
    let &last = returned.transformations().last()?;
    if is_optional_chain(last.callee())
        || last.args().len() != 1
        || tp.strict_effect_type(last.input_type()).is_none()
    {
        return None;
    }
    let mut value = last.args()[0];
    if !tp.is_effect_api(last.callee(), member!("as")) {
        if !tp.is_effect_api(last.callee(), member!("map")) {
            return None;
        }
        let mapper = parse_lazy_expression(value, LazyExpressionFlags::AT_MOST_ONE_PARAMETER)?;
        if !mapper.params.iter().all(is_plain_parameter) {
            return None;
        }
        value = mapper.expression;
    }
    tp.refers_to(value, symbol).then_some((callee, method))
}
