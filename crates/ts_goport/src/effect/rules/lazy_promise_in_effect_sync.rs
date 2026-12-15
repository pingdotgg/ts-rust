//! Port of Effect-TS/tsgo `internal/rules/lazy_promise_in_effect_sync.go`.

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

pub static LAZY_PROMISE_IN_EFFECT_SYNC: Rule = Rule {
    name: "lazyPromiseInEffectSync",
    default_severity: Severity::Warning,
    codes: &[377082],
    run: run_lazy_promise_in_effect_sync,
};

fn run_lazy_promise_in_effect_sync(ctx: &mut RuleContext<'_, '_>) {
    fn visit(ctx: &mut RuleContext<'_, '_>, node: Node) {
        if node.kind() == SyntaxKind::CallExpression {
            if ctx
                .tp
                .is_node_reference_to_effect_module_api(node.expression(), member!("sync"))
                && node.argument_list().is_some()
                && !node.arguments().is_empty()
            {
                let lazy_arg = node.arguments().get(0);
                let lazy_arg_type = ctx.tp.get_type_at_location(lazy_arg);
                if lazy_arg_type.is_some() && thunk_returns_promise(ctx.tp, lazy_arg_type) {
                    ctx.report_node(lazy_arg, diag::This_Effect_sync_thunk_returns_a_Promise_Use_Effect_promise_or_Effect_tryPromise_to_represent_async_work_effect_lazyPromiseInEffectSync, &[]);
                }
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

fn thunk_returns_promise(tp: &mut TypeParser<'_>, lazy_arg_type: TypeId) -> bool {
    for member in tp.unroll_union_members(lazy_arg_type) {
        for signature in tp
            .checker
            .get_signatures_of_type_exported(member, SignatureKind::CALL)
        {
            let return_type = tp.checker.get_return_type_of_signature_exported(signature);
            if tp.promise_type(return_type).is_some() {
                return true;
            }
        }
    }
    false
}
