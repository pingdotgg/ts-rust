//! Port of Effect-TS/tsgo `internal/fixables/missing_return_yield_star.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::missing_return_yield_star::analyze_missing_return_yield_star;

// Go: fixables/missing_return_yield_star.go:14 MissingReturnYieldStarFix
/// MissingReturnYieldStarFix adds "return" before a yield* expression in Effect.gen when needed.
pub static MISSING_RETURN_YIELD_STAR_FIX: Fixable = Fixable {
    error_codes: &[377006],
    fix_ids: &["missingReturnYieldStar_fix"],
    fix: Fix::Nodes(&[SyntaxKind::ExpressionStatement], add_return),
};

// Go: fixables/missing_return_yield_star.go runMissingReturnYieldStarFix
fn add_return(ctx: &mut ActionContext<'_, '_>, statement: Node) {
    let sf = ctx.source_file;
    if !analyze_missing_return_yield_star(ctx.tp, statement).is_some_and(|m| ctx.touches(m.at)) {
        return;
    }
    ctx.action("Add return statement", &mut |tracker| {
        let f = tracker.node_factory();
        let new = f.new_return_statement(f.deep_clone_node(statement.expression()));
        tracker.replace_by_new(statement, new);
    });
}
