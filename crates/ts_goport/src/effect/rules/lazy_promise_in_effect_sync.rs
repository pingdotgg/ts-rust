// Go: internal/rules/lazy_promise_in_effect_sync.go

use super::prelude::*;

pub static LAZY_PROMISE_IN_EFFECT_SYNC: Rule = Rule {
    name: "lazyPromiseInEffectSync",
    default_severity: Severity::Warning,
    codes: &[377082],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        if !ctx.tp.is_effect_api(call.expression(), member!("sync")) {
            return;
        }
        let thunk = call.arguments().at(0);
        let t = ctx.tp.get_type_at_location(thunk);
        if ctx.tp.member_returns(t, &mut |tp, returned| {
            tp.is_of_kind(returned, EffectKind::Promise)
        }) {
            ctx.report_node(thunk, diag::This_Effect_sync_thunk_returns_a_Promise_Use_Effect_promise_or_Effect_tryPromise_to_represent_async_work_effect_lazyPromiseInEffectSync, &[]);
        }
    }),
};
