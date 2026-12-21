// Go: internal/rules/effect_succeed_with_void.go

use super::prelude::*;

pub static EFFECT_SUCCEED_WITH_VOID: Rule = Rule {
    name: "effectSucceedWithVoid",
    default_severity: Severity::Suggestion,
    codes: &[377016],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        if succeeds_with_void(ctx.tp, call) {
            ctx.report_node(call, diag::Effect_void_represents_the_same_outcome_as_Effect_succeed_undefined_or_Effect_succeed_void_0_effect_effectSucceedWithVoid, &[]);
        }
    }),
};

/// `Effect.succeed(undefined)`
pub fn succeeds_with_void(tp: &mut TypeParser<'_>, call: Node) -> bool {
    is_void_expression(call.arguments().at(0))
        && tp.is_effect_api(call.expression(), member!("succeed"))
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
