//! Port of Effect-TS/tsgo `internal/rules/global_fetch.go`.

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

pub static GLOBAL_FETCH: Rule = Rule {
    name: "globalFetch",
    default_severity: Severity::Off,
    codes: &[377061],
    run: run_global_fetch_rule,
};

fn run_global_fetch_rule(ctx: &mut RuleContext<'_, '_>) {
    run_global_fetch(ctx, false)
}

pub static GLOBAL_FETCH_IN_EFFECT: Rule = Rule {
    name: "globalFetchInEffect",
    default_severity: Severity::Off,
    codes: &[377063],
    run: run_global_fetch_in_effect,
};

fn run_global_fetch_in_effect(ctx: &mut RuleContext<'_, '_>) {
    run_global_fetch(ctx, true)
}

fn run_global_fetch(ctx: &mut RuleContext<'_, '_>, check_in_effect: bool) {
    let fetch_symbol =
        ctx.tp
            .checker
            .resolve_name_exported("fetch", Node::NIL, SymbolFlags::VALUE, false);
    if fetch_symbol.is_nil() {
        return;
    }

    let mut package_name = "effect/http";
    if ctx.tp.supported_effect_version() == EffectMajorVersion::V3 {
        package_name = "@effect/platform";
    }

    let mut message = diag::This_code_uses_the_global_fetch_function_HTTP_requests_are_represented_through_HttpClient_from_0_effect_globalFetch;
    if check_in_effect {
        message = diag::This_Effect_code_calls_the_global_fetch_function_HTTP_requests_in_Effect_code_are_represented_through_HttpClient_from_0_effect_globalFetchInEffect;
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        ctx: &mut RuleContext<'_, '_>,
        check_in_effect: bool,
        fetch_symbol: SymbolId,
        message: &'static crate::diagnostics::Message,
        package_name: &str,
        node: Node,
    ) {
        if node.kind() == SyntaxKind::CallExpression {
            let in_effect = ctx
                .tp
                .get_effect_context_flags(node)
                .intersects(EffectContextFlags::IN_EFFECT);
            if in_effect == check_in_effect {
                let sym = ctx.tp.get_symbol_at_location(node.expression());
                if ctx.tp.resolve_to_global_symbol(sym) == fetch_symbol {
                    ctx.report_node(node.expression(), message, &[&package_name]);
                }
            }
        }
    }
    let sf = ctx.source_file;
    // PERF: Go walks the tree; the node order has the same nodes in the same
    // order.
    for &n in ctx.tp.node_order(sf).nodes() {
        visit(
            ctx,
            check_in_effect,
            fetch_symbol,
            message,
            package_name,
            n,
        );
    }
}
