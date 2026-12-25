// Go: internal/rules/timeout_catch_tag_to_timeout_or_else.go

use super::prelude::*;
use super::result_dispatch::{catch_handler_ignores_error, catch_handler_returns_none};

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
    // The type arguments of `timeout` stay the same, so only the fix refuses them.
    if tag.kind() != SyntaxKind::StringLiteral
        || tag.text() != "TimeoutError"
        || steps[start + 1..=end]
            .iter()
            .any(|step| step.has_type_arguments())
        || !catch_handler_ignores_error(tp, handler)
        || option && !catch_handler_returns_none(tp, handler)
    {
        return None;
    }
    let input = tp.strict_effect_type(timeout.input_type())?;
    if !timeout_error_excluded(tp, input.e) {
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

/// Each member of the type has a `_tag` that is not `TimeoutError`.
fn timeout_error_excluded(tp: &mut TypeParser<'_>, error_type: TypeId) -> bool {
    if error_type.is_nil() {
        return false;
    }
    if error_type.flags().intersects(TypeFlags::NEVER) {
        return true;
    }
    let mut members = tp.unroll_union_members(error_type).into_iter();
    members.all(|member| has_only_tags(tp, member, &|tag| tag != "TimeoutError"))
}

/// `t` has a `_tag`, each value of it is a text, and `test` holds for all of them.
pub fn has_only_tags(tp: &mut TypeParser<'_>, t: TypeId, test: &dyn Fn(&str) -> bool) -> bool {
    let tag = tp.get_type_of_property_by_name(t, "_tag");
    let values = tp.unroll_union_members(tag);
    !values.is_empty()
        && values.iter().all(|value| {
            value.flags().intersects(TypeFlags::STRING_LITERAL)
                && matches!(value.as_literal_type().literal_value(),
                    Some(LiteralValue::String(text)) if test(&text))
        })
}
