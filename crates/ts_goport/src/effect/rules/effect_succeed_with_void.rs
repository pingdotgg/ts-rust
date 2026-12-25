// Go: internal/rules/effect_succeed_with_void.go, effect_succeed_with_undefined.go

use super::prelude::*;

pub static EFFECT_SUCCEED_WITH_VOID: Rule = Rule {
    name: "effectSucceedWithVoid",
    default_severity: Severity::Suggestion,
    codes: &[377016],
    only: None,
    check: Check::Steps(|ctx, step| {
        if succeeds_with_constant(ctx.tp, step) == Some("void") {
            ctx.report_node(step.callee(), diag::Effect_void_represents_the_same_outcome_as_Effect_succeed_undefined_or_Effect_succeed_void_0_effect_effectSucceedWithVoid, &[]);
        }
    }),
};

pub static EFFECT_SUCCEED_WITH_UNDEFINED: Rule = Rule {
    name: "effectSucceedWithUndefined",
    default_severity: Severity::Suggestion,
    codes: &[377162],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if succeeds_with_constant(ctx.tp, step) == Some("undefined") {
            ctx.report_node(step.callee(), diag::Effect_undefined_represents_the_same_outcome_as_Effect_succeed_undefined_or_Effect_succeed_void_0_effect_effectSucceedWithUndefined, &[]);
        }
    }),
};

/// `step` is `Effect.succeed` and the first step of a flow from `undefined` or
/// `void 0`. The constant of the Effect module with the same type, which depends
/// on the type that the code expects: `void` or `undefined`.
pub fn succeeds_with_constant(tp: &mut TypeParser<'_>, step: Step) -> Option<&'static str> {
    if step.index() != 0 || !step.args().is_empty() {
        return None;
    }
    let subject = skip_parentheses(step.flow().subject_node());
    if !is_void_expression(subject)
        // Another variable can have the name `undefined`.
        || subject.kind() == SyntaxKind::Identifier
            && !tp.is_expression_value_stable_at_location(subject, subject)
        || !tp.is_effect_api(unwrap_typed_expression(step.callee()), member!("succeed"))
    {
        return None;
    }
    let success = tp.strict_effect_type(step.out_type())?.a;
    if success.flags().intersects(TypeFlags::VOID) {
        return Some("void");
    }
    if !success.flags().intersects(TypeFlags::UNDEFINED) {
        return None;
    }
    let is_v4 = tp.supported_effect_version() == EffectMajorVersion::V4;
    Some(if is_v4 { "undefined" } else { "void" })
}

/// `undefined` or `void 0`
pub fn is_void_expression(node: Node) -> bool {
    let node = skip_parentheses(node);
    let operand = node.expression();
    match node.kind() {
        SyntaxKind::Identifier => is_identifier_named(node, "undefined"),
        SyntaxKind::VoidExpression => {
            operand.kind() == SyntaxKind::NumericLiteral && get_text_of_node(operand) == "0"
        }
        _ => false,
    }
}
