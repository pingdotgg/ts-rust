// Go: internal/rules/floating_effect.go

use super::prelude::*;

/// FloatingEffect detects effects that are neither yielded nor assigned.
pub static FLOATING_EFFECT: Rule = Rule {
    name: "floatingEffect",
    default_severity: Severity::Error,
    codes: &[377001, 377058],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ExpressionStatement], |ctx, node| {
        let expression = node.expression();
        let Some(t) = floating_effect_type(ctx.tp, expression) else {
            return;
        };
        if ctx.tp.strict_is_effect_type(t) {
            ctx.report_node(expression, diag::This_Effect_value_is_neither_yielded_nor_used_in_an_assignment_effect_floatingEffect, &[]);
        } else {
            let name = ctx.tp.checker.type_to_string(t);
            ctx.report_node(expression, diag::This_Effect_able_0_value_is_neither_yielded_nor_assigned_to_a_variable_effect_floatingEffect, &[&name]);
        }
    }),
};

/// The type of an expression that makes an effect or a stream and is no
/// assignment.
pub fn floating_effect_type(tp: &mut TypeParser<'_>, expression: Node) -> Option<TypeId> {
    if expression.kind() == SyntaxKind::BinaryExpression
        && matches!(
            expression.operator_token().kind(),
            SyntaxKind::EqualsToken
                | SyntaxKind::QuestionQuestionEqualsToken
                | SyntaxKind::AmpersandAmpersandEqualsToken
                | SyntaxKind::BarBarEqualsToken
        )
    {
        return None;
    }
    let t = tp.get_type_at_location(expression);
    if t.is_nil() {
        return None;
    }
    let floats = if tp.is_of_kind(t, EffectKind::HasEffectId) {
        tp.is_effect_type(t)
            && !tp.is_of_kind(t, EffectKind::Fiber)
            && !tp.is_of_kind(t, EffectKind::EffectSubtype)
    } else {
        tp.stream_type(t).is_some()
    };
    floats.then_some(t)
}
