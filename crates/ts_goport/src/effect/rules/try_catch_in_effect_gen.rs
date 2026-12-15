//! Port of Effect-TS/tsgo `internal/rules/try_catch_in_effect_gen.go`.

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

// TryCatchInEffectGen detects try/catch statements inside Effect generators
// and suggests using Effect's error handling mechanisms instead.
pub static TRY_CATCH_IN_EFFECT_GEN: Rule = Rule {
    name: "tryCatchInEffectGen",
    default_severity: Severity::Suggestion,
    codes: &[377012],
    run: run_try_catch_in_effect_gen,
};

fn run_try_catch_in_effect_gen(ctx: &mut RuleContext<'_, '_>) {
    fn visit(ctx: &mut RuleContext<'_, '_>, n: Node) {
        if n.kind() == SyntaxKind::TryStatement {
            if n.catch_clause().is_some() {
                check_try_catch_scope(ctx, n);
            }
        }
    }
    let sf = ctx.source_file;
    // PERF: Go walks the tree; the node order has the same nodes in the same
    // order.
    for &n in ctx.tp.node_order(sf).nodes() {
        visit(ctx, n);
    }
}

// checkTryCatchScope checks if the try statement is directly inside an Effect
// generator scope using FindEnclosingScopes.
fn check_try_catch_scope(ctx: &mut RuleContext<'_, '_>, try_node: Node) {
    if ctx
        .tp
        .get_effect_context_flags(try_node)
        .intersects(EffectContextFlags::CAN_YIELD_EFFECT)
    {
        ctx.report_node(try_node, diag::This_Effect_generator_contains_try_Slashcatch_in_this_context_error_handling_is_expressed_with_Effect_APIs_such_as_Effect_try_Effect_tryPromise_Effect_catch_Effect_catchTag_effect_tryCatchInEffectGen, &[]); return;
    }
}
