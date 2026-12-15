// Go: internal/rules/new_promise.go

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

pub static NEW_PROMISE: Rule = Rule {
    name: "newPromise",
    default_severity: Severity::Off,
    codes: &[377080],
    run: run_new_promise,
};

fn run_new_promise(ctx: &mut RuleContext<'_, '_>) {
    let promise_symbol =
        ctx.tp
            .checker
            .resolve_name_exported("Promise", Node::NIL, SymbolFlags::VALUE, false);
    if promise_symbol.is_nil() {
        return;
    }

    fn visit(
        ctx: &mut RuleContext<'_, '_>,
        promise_symbol: SymbolId,
        node: Node,
    ) {
        if node.kind() == SyntaxKind::NewExpression {
            let sym = ctx.tp.get_symbol_at_location(node.expression());
            if ctx.tp.resolve_to_global_symbol(sym) == promise_symbol {
                ctx.report_node(node, diag::This_code_constructs_new_Promise_prefer_Effect_APIs_such_as_Effect_async_Effect_promise_or_Effect_tryPromise_instead_of_manual_Promise_construction_effect_newPromise, &[]);
            }
        }
    }
    let sf = ctx.source_file;
    // PERF: Go walks the tree; the node order has the same nodes in the same
    // order.
    for &n in ctx.tp.node_order(sf).nodes() {
        visit(ctx, promise_symbol, n);
    }
}
