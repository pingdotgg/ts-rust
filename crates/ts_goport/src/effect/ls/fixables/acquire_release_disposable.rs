//! Port of Effect-TS/tsgo `internal/fixables/acquire_release_disposable.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::acquire_release_disposable::is_acquire_release_disposable;

pub static ACQUIRE_RELEASE_DISPOSABLE_FIX: Fixable = Fixable {
    error_codes: &[377119],
    fix_ids: &["acquireReleaseDisposable_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        let callee = node.expression();
        if !is_acquire_release_disposable(ctx.tp, node)
            || !ctx.touches(callee)
            || !node.type_arguments().is_empty()
        {
            return;
        }
        ctx.action("Replace with Effect.acquireDisposable", &mut |tracker| {
            let module = if callee.question_dot_token().is_nil() {
                module_of(callee)
            } else {
                Node::NIL
            };
            let new_callee = tracker.effect_method(module, "acquireDisposable");
            let f = tracker.node_factory();
            let acquire = f.deep_clone_node(node.arguments().get(0));
            tracker.replace_by_new(node, call(f, new_callee, &[acquire]));
        });
    }),
};
