// Go: internal/rules/lazy_promise_in_effect_sync.go

use super::prelude::*;

pub static LAZY_PROMISE_IN_EFFECT_SYNC: Rule = Rule {
    name: "lazyPromiseInEffectSync",
    default_severity: Severity::Warning,
    codes: &[377082],
    only: None,
    check: Check::File(|ctx| {
        for flow in ctx.tp.piping_flows(ctx.source_file, false) {
            for step in flow.transformations() {
                if !ctx.tp.step_calls(step, 0, member!("sync"))
                    || !ctx
                        .tp
                        .member_returns(step.input_type(), &mut |tp, returned| {
                            tp.is_of_kind(returned, EffectKind::Promise)
                        })
                {
                    continue;
                }
                // `pipe(make, Effect.sync)` has a function before the step, but
                // `pipe(x, f, Effect.sync)` has none to show.
                let thunk = flow.transformation_input_node(step.index() as usize);
                let at = if thunk.is_some() {
                    thunk
                } else {
                    step.callee()
                };
                ctx.report_node(at, diag::This_Effect_sync_thunk_returns_a_Promise_Use_Effect_promise_or_Effect_tryPromise_to_represent_async_work_effect_lazyPromiseInEffectSync, &[]);
            }
        }
    }),
};
