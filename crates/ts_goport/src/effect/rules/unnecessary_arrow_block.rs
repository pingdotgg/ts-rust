// Go: internal/rules/unnecessary_arrow_block.go

use super::prelude::*;

/// UnnecessaryArrowBlock suggests a concise body when the block of an arrow
/// function only returns an expression.
pub static UNNECESSARY_ARROW_BLOCK: Rule = Rule {
    name: "unnecessaryArrowBlock",
    default_severity: Severity::Off,
    codes: &[377084],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ArrowFunction], |ctx, node| {
        if only_returned(node).is_some() {
            ctx.report_node(node.body(), diag::This_arrow_function_block_only_returns_an_expression_and_can_use_a_concise_body_effect_unnecessaryArrowBlock, &[]);
        }
    }),
};

/// The expression that the block of `function` returns, when it does nothing
/// else. Nil for another function.
#[must_use]
pub fn only_returned(function: Node) -> Node {
    let body = function.body();
    if body.kind() != SyntaxKind::Block || body.statements().len() != 1 {
        return Node::NIL;
    }
    let statement = body.statements().get(0);
    if statement.kind() != SyntaxKind::ReturnStatement {
        return Node::NIL;
    }
    statement.expression()
}
