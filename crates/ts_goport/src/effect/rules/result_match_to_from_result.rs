// Go: internal/rules/result_match_to_from_result.go

use super::prelude::*;

/// ResultMatchToFromResult suggests using Effect.fromResult when code makes an
/// effect of a Result by hand.
pub static RESULT_MATCH_TO_FROM_RESULT: Rule = Rule {
    name: "resultMatchToFromResult",
    default_severity: Severity::Suggestion,
    codes: &[377165],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if is_result_match(ctx.tp, step) || is_guard(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_fromResult_expresses_this_Result_to_Effect_conversion_more_directly_than_Result_match_or_a_Result_guard_conditional_effect_resultMatchToFromResult, &[]);
        }
    }),
};

/// `Result.match({ onFailure: Effect.fail, onSuccess: Effect.succeed })`
fn is_result_match(tp: &mut TypeParser<'_>, step: Step) -> bool {
    let &[handlers] = &step.args()[..] else {
        return false;
    };
    let handlers = skip_parentheses(handlers);
    if step.has_type_arguments()
        || handlers.kind() != SyntaxKind::ObjectLiteralExpression
        || handlers.properties().len() != 2
    {
        return false;
    }
    let [failure, success] =
        ["onFailure", "onSuccess"].map(|name| object_literal_property_initializer(handlers, name));
    if failure.is_nil() || success.is_nil() || !tp.is_result_api(step.callee(), member!("match")) {
        return false;
    }
    let mut forwards_to = |handler: Node, member: &ExportMember| {
        let (target, type_arguments, _) = tp.unwrap_identity_forwarder(handler);
        type_arguments.nodes().is_empty() && tp.is_effect_api(target, member)
    };
    forwards_to(success, member!("succeed")) && forwards_to(failure, member!("fail"))
}

/// `step` is the test in `Result.isSuccess(r) ? Effect.succeed(r.success) :
/// Effect.fail(r.failure)`, or the same with `Result.isFailure`.
fn is_guard(tp: &mut TypeParser<'_>, step: Step) -> bool {
    let flow = step.flow();
    let result = flow.subject_node();
    if flow.transformations().len() != 1
        || !step.args().is_empty()
        || result.kind() != SyntaxKind::Identifier
    {
        return false;
    }
    let conditional = flow.node().parent();
    let is_condition = conditional.kind() == SyntaxKind::ConditionalExpression
        && conditional.condition() == flow.node();
    if !is_condition {
        return false;
    }
    let (success, failure) = if tp.is_result_api(step.callee(), member!("isSuccess")) {
        (conditional.when_true(), conditional.when_false())
    } else if tp.is_result_api(step.callee(), member!("isFailure")) {
        (conditional.when_false(), conditional.when_true())
    } else {
        return false;
    };
    let symbol = tp.get_symbol_at_location(result);
    lifts(tp, success, member!("succeed"), symbol, "success")
        && lifts(tp, failure, member!("fail"), symbol, "failure")
}

/// `node` is a flow from the `property` of `result` with the only step
/// `Effect.member`.
// Go: rules/result_match_to_from_result.go isResultMemberLift
fn lifts(
    tp: &mut TypeParser<'_>,
    node: Node,
    member: &ExportMember,
    result: SymbolId,
    property: &str,
) -> bool {
    let Some(flow) = tp.longest_piping_flow_at(node, false) else {
        return false;
    };
    let &[step] = &flow.transformations()[..] else {
        return false;
    };
    let value = skip_parentheses(flow.subject_node());
    value.kind() == SyntaxKind::PropertyAccessExpression
        && value.question_dot_token().is_nil()
        && is_identifier_named(value.name(), property)
        && tp.refers_to(value.expression(), result)
        && !step.has_type_arguments()
        && tp.step_calls(step, 0, member)
}
