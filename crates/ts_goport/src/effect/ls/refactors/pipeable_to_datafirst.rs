//! Port of Effect-TS/tsgo `internal/refactors/pipeable_to_datafirst.go`.

use crate::effect::ls::prelude::*;

/// `pipe(x, f(a))` becomes `f(x, a)`.
pub static PIPEABLE_TO_DATAFIRST: Refactor = Refactor {
    kind: "pipeableToDatafirst",
    run: |ctx| {
        for node in ctx.enclosing() {
            let Some(pipe) = ctx.tp.parse_pipe_call(node) else {
                continue;
            };
            let callee = node.expression();
            if pipe.kind() != TransformationKind::Pipe
                || callee.pos() > ctx.span.end()
                || callee.end() < ctx.span.pos()
            {
                continue;
            }
            let steps = pipe.args().into_iter();
            let steps = steps.map(|step| (step, has_data_first(ctx.tp, step)));
            let steps: Vec<(Node, bool)> = steps.collect();
            if steps.iter().any(|step| step.1)
                && ctx.action("Rewrite to datafirst", &mut |tracker| {
                    let new = nested_calls(tracker.node_factory(), pipe.subject(), &steps);
                    tracker.replace_by_new(node, new);
                })
            {
                return;
            }
        }
    },
};

/// The function of the step can take the subject as a first argument.
fn has_data_first(tp: &mut TypeParser<'_>, step: Node) -> bool {
    if step.kind() != SyntaxKind::CallExpression {
        return false;
    }
    let t = tp.get_type_at_location(step.expression());
    let count = step.arguments().len() + 1;
    t.is_some()
        && tp
            .checker
            .get_signatures_of_type(t, SignatureKind::CALL)
            .iter()
            .any(|signature| signature.parameters().len() == count)
}

/// Steps that have no data-first form stay in a `pipe`.
fn nested_calls(f: &NodeFactory, subject: Node, steps: &[(Node, bool)]) -> Node {
    let mut new = f.deep_clone_node(subject);
    for &(step, has_data_first) in steps {
        let is_pipe = new.kind() == SyntaxKind::CallExpression
            && new.expression().kind() == SyntaxKind::Identifier
            && new.expression().text() == "pipe";
        let mut arguments = if is_pipe && !has_data_first {
            new.arguments().to_vec()
        } else {
            vec![new]
        };
        let callee = if has_data_first {
            let own = step.arguments();
            arguments.extend(own.iter().map(|node| f.deep_clone_node(node)));
            f.deep_clone_node(step.expression())
        } else {
            arguments.push(f.deep_clone_node(step));
            f.new_identifier("pipe")
        };
        new = call(f, callee, &arguments);
    }
    new
}
