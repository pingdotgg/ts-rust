// Go: internal/fixables/missing_return_yield_star.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::missing_return_yield_star::last_yield;

pub static MISSING_RETURN_YIELD_STAR_FIX: Fixable = Fixable {
    error_codes: &[377006],
    fix_ids: &["missingReturnYieldStar_fix"],
    fix: Fix::Nodes(&[SyntaxKind::ExpressionStatement], |ctx, statement| {
        let node = last_yield(ctx.tp, statement);
        if node.is_some() && ctx.touches(node) {
            ctx.action("Add return statement", &mut |tracker| {
                let f = tracker.node_factory();
                let new = f.new_return_statement(f.deep_clone_node(statement.expression()));
                tracker.replace_by_new(statement, new);
            });
        }
    }),
};
