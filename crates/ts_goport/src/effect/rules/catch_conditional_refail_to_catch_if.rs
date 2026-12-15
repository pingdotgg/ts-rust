// Go: internal/rules/catch_conditional_refail_to_catch_if.go

use super::prelude::*;

/// CatchConditionalRefailToCatchIf suggests using Effect.catchIf or
/// Effect.catchCauseIf when a handler fails again for some errors.
pub static CATCH_CONDITIONAL_REFAIL_TO_CATCH_IF: Rule = Rule {
    name: "catchConditionalRefailToCatchIf",
    default_severity: Severity::Suggestion,
    codes: &[377116],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        let catch = member!("catch");
        let names = if refails_on_condition(ctx.tp, step, catch, member!("fail")) {
            ["catch", "fail", "catchIf"]
        } else if refails_on_condition(ctx.tp, step, member!("catchCause"), member!("failCause")) {
            ["catchCause", "failCause", "catchCauseIf"]
        } else {
            return;
        };
        ctx.report_node(step.callee(), diag::Effect_2_expresses_selective_recovery_more_directly_than_Effect_0_with_a_conditional_Effect_1_passthrough_effect_catchConditionalRefailToCatchIf, &names);
    }),
};

fn refails_on_condition(
    tp: &mut TypeParser<'_>,
    step: Step,
    catch: &ExportMember,
    fail: &ExportMember,
) -> bool {
    if !tp.step_calls(step, 1, catch) || tp.strict_effect_type(step.input_type()).is_none() {
        return false;
    }
    let Some(handler) = parse_returning_dispatch(step.args()[0]) else {
        return false;
    };
    let (&[parameter], &[branch]) = (&*handler.params, &*handler.dispatch.branches) else {
        return false;
    };
    let (result, fallback) = (branch.result, handler.dispatch.fallback);
    let symbol = tp.unassigned_parameter(parameter);
    if symbol.is_nil() || fallback.is_nil() {
        return false;
    }
    let by_tag = branch.tag().is_some() && has_tag_of(tp, branch.tag_subject, symbol);
    if !by_tag && !tests_parameter(tp, branch.subject, symbol) {
        return false;
    }
    let refails = is_refail(tp, result, fail, symbol);
    if refails == is_refail(tp, fallback, fail, symbol) {
        return false;
    }
    // Another rule suggests Effect.catchTag for this one.
    let is_catch_tag = by_tag
        && !refails
        && catch.name == "catch"
        && tp.is_name_of(unwrap_expression(branch.tag_subject), symbol);
    !is_catch_tag && tp.is_effect_expression(if refails { fallback } else { result })
}

/// `node` is `root` or a property in it, and its type has a `_tag`.
fn has_tag_of(tp: &mut TypeParser<'_>, node: Node, root: SymbolId) -> bool {
    let mut object = unwrap_expression(node);
    while module_of(object).is_some() {
        object = unwrap_expression(module_of(object));
    }
    let symbol = tp.get_symbol_at_location(object);
    let checker = &mut tp.checker;
    if symbol.is_nil()
        || checker
            .get_symbol_if_same_reference(symbol, root)
            .is_nil()
    {
        return false;
    }
    let owner = tp.get_type_at_location(unwrap_expression(node));
    if owner.is_nil() {
        return false;
    }
    let mut owners = vec![owner];
    owners.extend(tp.unroll_union_members(owner));
    let checker = &mut tp.checker;
    owners
        .into_iter()
        .any(|t| t.is_some() && checker.get_property_of_type_exported(t, "_tag").is_some())
}

/// `node` is `Effect.fail(error)`.
fn is_refail(
    tp: &mut TypeParser<'_>,
    node: Node,
    fail: &ExportMember,
    symbol: SymbolId,
) -> bool {
    let call = skip_parentheses(node);
    call.arguments().len() == 1
        && tp.is_effect_api(call.expression(), fail)
        && tp.refers_to(call.arguments().get(0), symbol)
}

/// The condition reads the parameter in a call, in a property or in a
/// comparison.
fn tests_parameter(tp: &mut TypeParser<'_>, node: Node, symbol: SymbolId) -> bool {
    let node = unwrap_expression(node);
    match node.kind() {
        SyntaxKind::CallExpression
        | SyntaxKind::PropertyAccessExpression
        | SyntaxKind::ElementAccessExpression
        | SyntaxKind::TypeOfExpression => tp.mentions(node, symbol),
        SyntaxKind::PrefixUnaryExpression => {
            node.operator() == SyntaxKind::ExclamationToken
                && tests_parameter(tp, node.operand(), symbol)
        }
        SyntaxKind::BinaryExpression => match node.operator_token().kind() {
            SyntaxKind::AmpersandAmpersandToken | SyntaxKind::BarBarToken => {
                tests_parameter(tp, node.left(), symbol)
                    || tests_parameter(tp, node.right(), symbol)
            }
            SyntaxKind::InstanceOfKeyword => tp.mentions(node.left(), symbol),
            SyntaxKind::InKeyword => tp.mentions(node.right(), symbol),
            SyntaxKind::EqualsEqualsToken
            | SyntaxKind::EqualsEqualsEqualsToken
            | SyntaxKind::ExclamationEqualsToken
            | SyntaxKind::ExclamationEqualsEqualsToken
            | SyntaxKind::LessThanToken
            | SyntaxKind::LessThanEqualsToken
            | SyntaxKind::GreaterThanToken
            | SyntaxKind::GreaterThanEqualsToken => tp.mentions(node, symbol),
            _ => false,
        },
        _ => false,
    }
}
