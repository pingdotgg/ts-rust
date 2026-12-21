// Go: internal/fixables/prefer_unsafe_constructor.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::prefer_unsafe_constructor::unsafe_constructor;

pub static PREFER_UNSAFE_CONSTRUCTOR_FIX: Fixable = Fixable {
    error_codes: &[377109],
    fix_ids: &["preferUnsafeConstructor_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let Some(found) = unsafe_constructor(ctx.tp, call) else {
            return;
        };
        let (inner, sf) = (found.inner, ctx.source_file);
        if inner.expression().kind() != SyntaxKind::PropertyAccessExpression || !ctx.touches(call) {
            return;
        }
        ctx.action(&format!("Replace with {}", found.callee), &mut |tracker| {
            let start = |node| get_token_pos_of_node(node, sf, false);
            tracker.delete_range(sf, TextRange::new(start(call), start(inner)));
            let name = tracker.node_factory().new_identifier(found.new_name);
            tracker.replace(found.name, name);
            tracker.delete_range(sf, TextRange::new(inner.end(), call.end()));
        });
    }),
};
