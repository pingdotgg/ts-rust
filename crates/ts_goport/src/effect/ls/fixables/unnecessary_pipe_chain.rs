//! Port of Effect-TS/tsgo `internal/fixables/unnecessary_pipe_chain.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_pipe_chain::pipe_of_pipe;

// Go: fixables/unnecessary_pipe_chain.go:13 UnnecessaryPipeChainFix
pub static UNNECESSARY_PIPE_CHAIN_FIX: Fixable = Fixable {
    error_codes: &[377015],
    fix_ids: &["unnecessaryPipeChain_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], join_pipes),
};

// Go: fixables/unnecessary_pipe_chain.go runUnnecessaryPipeChainFix
fn join_pipes(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let Some([outer, inner]) = pipe_of_pipe(ctx.tp, node) else {
        return;
    };
    if !ctx.touches(node) {
        return;
    }
    ctx.action("Rewrite as single pipe call", &mut |tracker| {
        let f = tracker.node_factory();
        let subject = f.deep_clone_node(inner.subject());
        let steps = inner.args().into_iter().chain(outer.args());
        let steps = steps.map(|step| f.deep_clone_node(step));
        let new = if inner.kind() == TransformationKind::Pipe {
            let args: Vec<Node> = std::iter::once(subject).chain(steps).collect();
            call(f, f.deep_clone_node(inner.node().expression()), &args)
        } else {
            call(f, access(f, subject, "pipe"), &steps.collect::<Vec<_>>())
        };
        tracker.replace_by_new(node, new);
    });
}
