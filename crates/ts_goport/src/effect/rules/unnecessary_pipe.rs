// Go: internal/rules/unnecessary_pipe.go

use super::prelude::*;

/// UnnecessaryPipe detects a pipe call without steps.
pub static UNNECESSARY_PIPE: Rule = Rule {
    name: "unnecessaryPipe",
    default_severity: Severity::Suggestion,
    codes: &[377013],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if subject_of_empty_pipe(ctx.tp, node).is_some() {
            ctx.report_node(
                node,
                diag::This_pipe_call_contains_no_arguments_effect_unnecessaryPipe,
                &[],
            );
        }
    }),
};

/// The `x` of `pipe(x)` or `x.pipe()`. Nil for another node.
pub fn subject_of_empty_pipe(tp: &mut TypeParser<'_>, node: Node) -> Node {
    let pipe = tp
        .parse_pipe_call(node)
        .filter(|pipe| pipe.args().is_empty());
    pipe.map_or(Node::NIL, |pipe| pipe.subject())
}
