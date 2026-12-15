// Go: internal/rules/timeout_catch_tag_to_timeout_or_else.go

use super::prefer_succeed_some_or_none::is_option_none_call;
use super::prelude::*;

/// TimeoutCatchTagToTimeoutOrElse suggests using Effect.timeoutOrElse or
/// Effect.timeoutOption when a catch only handles the timeout.
pub static TIMEOUT_CATCH_TAG_TO_TIMEOUT_OR_ELSE: Rule = Rule {
    name: "timeoutCatchTagToTimeoutOrElse",
    default_severity: Severity::Suggestion,
    codes: &[377127],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if let Some((catch, method)) = timeout_with_catch_tag(ctx.tp, step) {
            ctx.report_node(catch.callee(), diag::Use_Effect_0_to_handle_this_timeout_directly_effect_timeoutCatchTagToTimeoutOrElse, &[method]);
        }
    }),
};

/// `timeout` is the step `Effect.timeout`. The later step
/// `Effect.catchTag("TimeoutError", handler)`, and the function that does both.
pub fn timeout_with_catch_tag(
    tp: &mut TypeParser<'_>,
    timeout: Step,
) -> Option<(Step, &'static str)> {
    if !tp.step_calls(timeout, 1, member!("timeout")) {
        return None;
    }
    let (steps, start) = (timeout.flow().transformations(), timeout.index() as usize);
    let mut end = start + 1;
    let option = steps
        .get(end)
        .is_some_and(|&step| timeout_as_some(tp, step));
    if option {
        end += 1;
    }
    let &catch = steps.get(end)?;
    if !tp.step_calls(catch, 2, member!("catchTag")) {
        return None;
    }
    let tag = skip_parentheses(catch.args()[0]);
    let handler = skip_parentheses(catch.args()[1]);
    if tag.kind() != SyntaxKind::StringLiteral
        || tag.text() != "TimeoutError"
        || !timeout_ignores_error(tp, handler)
        || option && !timeout_returns_none(tp, handler)
    {
        return None;
    }
    let input = tp.strict_effect_type(timeout.input_type())?;
    if !timeout_error_excluded(tp, input.e)
        || steps[start..=end]
            .iter()
            .any(|step| step.has_type_arguments())
    {
        return None;
    }
    let method = if option {
        "timeoutOption"
    } else {
        "timeoutOrElse"
    };
    Some((catch, method))
}

fn timeout_as_some(tp: &mut TypeParser<'_>, step: Step) -> bool {
    tp.step_calls(step, 0, member!("asSome"))
        || tp.step_calls(step, 1, member!("map"))
            && tp.is_option_api(step.args()[0], member!("some"))
}

fn timeout_returns_none(tp: &mut TypeParser<'_>, handler: Node) -> bool {
    let returned = lazy_expression(handler, LazyExpressionFlags::NONE);
    let Some(flow) = tp.longest_piping_flow_at(returned, false) else {
        return false;
    };
    match &*flow.transformations() {
        [] => tp.is_effect_api(flow.subject_node(), member!("succeedNone")),
        &[step] => {
            is_option_none_call(tp, flow.subject_node())
                && !step.has_type_arguments()
                && tp.step_calls(step, 0, member!("succeed"))
        }
        _ => false,
    }
}

/// Each member of the type has a `_tag` that is not `TimeoutError`.
fn timeout_error_excluded(tp: &mut TypeParser<'_>, error_type: TypeId) -> bool {
    if error_type.is_nil() {
        return false;
    }
    if error_type.flags().intersects(TypeFlags::NEVER) {
        return true;
    }
    tp.unroll_union_members(error_type)
        .into_iter()
        .all(|member| {
            let checker = &mut tp.checker;
            let tag = checker.get_type_of_property_of_type_exported(member, "_tag");
            tag.is_some()
                && tp.unroll_union_members(tag).iter().all(|value| {
                    value.flags().intersects(TypeFlags::STRING_LITERAL)
                        && matches!(value.as_literal_type().literal_value(),
                        Some(LiteralValue::String(text)) if text != "TimeoutError")
                })
        })
}

/// `handler` is an arrow function that does not read its parameter.
fn timeout_ignores_error(tp: &mut TypeParser<'_>, handler: Node) -> bool {
    let parameters = handler.parameters();
    if handler.kind() != SyntaxKind::ArrowFunction
        || get_combined_modifier_flags(handler).intersects(ModifierFlags::ASYNC)
        || !handler.type_parameters().is_empty()
        || parameters.len() > 1
    {
        return false;
    }
    if parameters.is_empty() {
        return true;
    }
    if !is_plain_parameter(parameters.at(0)) {
        return false;
    }
    let symbol = tp.get_symbol_at_location(parameters.at(0).name());
    symbol.is_some()
        && !uses_parameter(tp, symbol, handler.body())
        && !uses_parameter(tp, symbol, handler.type_())
}

fn uses_parameter(tp: &mut TypeParser<'_>, symbol: SymbolId, node: Node) -> bool {
    match node.kind() {
        SyntaxKind::ShorthandPropertyAssignment
            if tp.checker.get_shorthand_assignment_value_symbol(node) == symbol =>
        {
            true
        }
        SyntaxKind::Identifier if tp.get_symbol_at_location(node) == symbol => true,
        _ => node.is_some() && node.for_each_child(|child| uses_parameter(tp, symbol, child)),
    }
}
