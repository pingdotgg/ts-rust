// Go: internal/rules/unnecessary_pipe_chain.go

use super::prelude::*;

/// UnnecessaryPipeChain detects pipe calls that can be one pipe call.
pub static UNNECESSARY_PIPE_CHAIN: Rule = Rule {
    name: "unnecessaryPipeChain",
    default_severity: Severity::Suggestion,
    codes: &[377015],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if pipe_of_pipe(ctx.tp, node).is_some() {
            ctx.report_node(node, diag::This_expression_contains_chained_pipe_calls_that_can_be_simplified_to_a_single_pipe_call_effect_unnecessaryPipeChain, &[]);
        }
    }),
};

/// The outer and the inner pipe call, when one call can have all the steps.
pub fn pipe_of_pipe(tp: &mut TypeParser<'_>, node: Node) -> Option<[Applied; 2]> {
    let outer = tp.parse_pipe_call(node)?;
    let inner = tp.parse_pipe_call(outer.subject())?;
    let has_spread = |args: List<Node>| {
        let mut args = args.into_iter();
        args.any(|arg| arg.kind() == SyntaxKind::SpreadElement)
    };
    if has_spread(inner.args()) || has_spread(outer.args()) {
        return None;
    }
    let subject = usize::from(inner.kind() == TransformationKind::Pipe);
    let count = (subject + inner.args().len() + outer.args().len()) as i32;
    let callee = tp.get_type_at_location(inner.node().expression());
    let signatures = tp
        .checker
        .get_signatures_of_type_exported(callee, SignatureKind::CALL);
    let accepts = signatures.iter().any(|signature| {
        count >= signature.min_argument_count()
            && (signature.has_rest_parameter() || count <= signature.parameters().len() as i32)
    });
    accepts.then_some([outer, inner])
}
