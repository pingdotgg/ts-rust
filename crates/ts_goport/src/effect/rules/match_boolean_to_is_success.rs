// Go: internal/rules/match_boolean_to_is_success.go

use super::prelude::*;

/// MatchBooleanToIsSuccess suggests using Effect.isSuccess or Effect.isFailure
/// when Effect.match or Effect.matchEager only gives `true` or `false`.
pub static MATCH_BOOLEAN_TO_IS_SUCCESS: Rule = Rule {
    name: "matchBooleanToIsSuccess",
    default_severity: Severity::Suggestion,
    codes: &[377173, 377174],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some((success, method)) = matches_to_boolean(ctx.tp, step) {
            let message = if success {
                diag::Effect_isSuccess_expresses_this_check_more_directly_than_Effect_0_folding_to_complementary_boolean_literals_effect_matchBooleanToIsSuccess
            } else {
                diag::Effect_isFailure_expresses_this_check_more_directly_than_Effect_0_folding_to_complementary_boolean_literals_effect_matchBooleanToIsSuccess
            };
            ctx.report_node(step.callee(), message, &[method]);
        }
    }),
};

/// What `step` gives for a success, and the name of the function that it calls,
/// when it gives the opposite for a failure.
fn matches_to_boolean(tp: &mut TypeParser<'_>, step: Step) -> Option<(bool, &'static str)> {
    let &[handlers] = &step.args()[..] else {
        return None;
    };
    let [success, failure] = ["onSuccess", "onFailure"]
        .map(|name| returned_boolean(object_literal_property_initializer(handlers, name)));
    let success = success?;
    if success == failure? {
        return None;
    }
    if tp.is_effect_api(step.callee(), member!("match")) {
        Some((success, "match"))
    } else if tp.is_effect_api(step.callee(), member!("matchEager")) {
        Some((success, "matchEager"))
    } else {
        None
    }
}

/// The `true` or `false` that a function without a use of its input returns.
// Go: rules/match_boolean_to_is_success.go booleanLiteralHandler
fn returned_boolean(handler: Node) -> Option<bool> {
    let lazy = parse_lazy_expression(handler, LazyExpressionFlags::AT_MOST_ONE_PARAMETER)?;
    if !can_ignore_parameters(&lazy.params) {
        return None;
    }
    match skip_parentheses(lazy.expression).kind() {
        SyntaxKind::TrueKeyword => Some(true),
        SyntaxKind::FalseKeyword => Some(false),
        _ => None,
    }
}
