// Go: internal/rules/on_exit_failure_to_on_error.go

use super::option_match_to_from_option::is_synchronous_function;
use super::prelude::*;

/// OnExitFailureToOnError suggests using Effect.onError when an Effect.onExit
/// callback does nothing for a success.
pub static ON_EXIT_FAILURE_TO_ON_ERROR: Rule = Rule {
    name: "onExitFailureToOnError",
    default_severity: Severity::Suggestion,
    codes: &[377184],
    only: None,
    check: Check::Steps(|ctx, step| {
        if is_only_for_failure(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_onError_expresses_this_failure_only_Effect_onExit_callback_more_directly_effect_onExitFailureToOnError, &[]);
        }
    }),
};

fn is_only_for_failure(tp: &mut TypeParser<'_>, step: Step) -> Option<()> {
    let &[callback] = &step.args()[..] else {
        return None;
    };
    let callback = skip_parentheses(callback);
    if !is_synchronous_function(callback) || !tp.is_effect_api(step.callee(), member!("onExit")) {
        return None;
    }
    let returning = tp.parse_returning_dispatch(callback, true)?;
    let fallback = returning.dispatch.fallback;
    let (&[parameter], &[branch]) = (&returning.params[..], &returning.dispatch.branches[..])
    else {
        return None;
    };
    let exit = tp.unassigned_parameter(parameter);
    if exit.is_nil() || fallback.is_nil() {
        return None;
    }
    let is_failure = if branch.value.is_nil() {
        tests_failure(tp, branch.subject, exit)?
    } else if tp.is_name_of(unwrap_expression(branch.tag_subject), exit) {
        is_failure_tag(branch.tag()?)?
    } else {
        return None;
    };
    let for_success = if is_failure { fallback } else { branch.result };
    tp.is_effect_api(skip_parentheses(for_success), member!("void"))
        .then_some(())
}

/// Whether `test` is true for a failure. None for a test of something else than
/// the outcome of `exit`.
// Go: rules/on_exit_failure_to_on_error.go decodeOnExitFailurePredicate
fn tests_failure(tp: &mut TypeParser<'_>, test: Node, exit: SymbolId) -> Option<bool> {
    let test = unwrap_expression(test);
    match test.kind() {
        SyntaxKind::PrefixUnaryExpression if test.operator() == SyntaxKind::ExclamationToken => {
            Some(!tests_failure(tp, test.operand(), exit)?)
        }
        SyntaxKind::BinaryExpression
            if test.operator_token().kind() == SyntaxKind::EqualsEqualsEqualsToken =>
        {
            match unwrap_expression(test.right()).kind() {
                SyntaxKind::TrueKeyword => return tests_failure(tp, test.left(), exit),
                SyntaxKind::FalseKeyword => {
                    return Some(!tests_failure(tp, test.left(), exit)?);
                }
                _ => {}
            }
            let (subject, value) = tp.parse_tag_match(test);
            let value = unwrap_expression(value);
            if !is_string_literal(value) || !tp.is_name_of(unwrap_expression(subject), exit) {
                return None;
            }
            is_failure_tag(value.text())
        }
        SyntaxKind::CallExpression => {
            let flow = tp.longest_piping_flow_at(test, false)?;
            let &[step] = &flow.transformations()[..] else {
                return None;
            };
            if !tp.is_name_of(unwrap_expression(flow.subject_node()), exit)
                || !step.args().is_empty()
            {
                return None;
            }
            if tp.is_exit_api(step.callee(), member!("isFailure")) {
                Some(true)
            } else {
                tp.is_exit_api(step.callee(), member!("isSuccess"))
                    .then_some(false)
            }
        }
        _ => None,
    }
}

fn is_failure_tag(tag: &str) -> Option<bool> {
    match tag {
        "Failure" => Some(true),
        "Success" => Some(false),
        _ => None,
    }
}
