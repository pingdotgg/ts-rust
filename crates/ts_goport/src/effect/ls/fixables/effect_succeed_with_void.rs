// Go: internal/fixables/effect_succeed_with_void.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::effect_succeed_with_void::succeeds_with_constant;

pub static EFFECT_SUCCEED_WITH_VOID_FIX: Fixable = Fixable {
    error_codes: &[377016],
    fix_ids: &["effectSucceedWithVoid_fix"],
    // PORT: only for `Effect.succeed(undefined)`, not for a step of a `pipe`.
    fix: Fix::Steps(|ctx, step| {
        let call = step_call(step);
        if step.kind() == TransformationKind::Call
            && call.is_some()
            && succeeds_with_constant(ctx.tp, step) == Some("void")
            && ctx.touches(step.callee())
        {
            ctx.action("Replace with Effect.void", &mut |tracker| {
                let void = tracker.effect_method(step.module(), "void");
                tracker.replace_by_new(call, void);
            });
        }
    }),
};
