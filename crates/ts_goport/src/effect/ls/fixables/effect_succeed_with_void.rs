// Go: internal/fixables/effect_succeed_with_void.go, effect_succeed_with_undefined.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::effect_succeed_with_void::succeeds_with_constant;

pub static EFFECT_SUCCEED_WITH_VOID_FIX: Fixable = Fixable {
    error_codes: &[377016],
    fix_ids: &["effectSucceedWithVoid_fix"],
    fix: Fix::Steps(|ctx, step| use_constant(ctx, step, "void")),
};

pub static EFFECT_SUCCEED_WITH_UNDEFINED_FIX: Fixable = Fixable {
    error_codes: &[377162],
    fix_ids: &["effectSucceedWithUndefined_fix"],
    fix: Fix::Steps(|ctx, step| use_constant(ctx, step, "undefined")),
};

/// `Effect.void` or `Effect.undefined` in place of `Effect.succeed(undefined)`.
// PORT: not for a step of a `pipe`.
fn use_constant(ctx: &mut ActionContext<'_, '_>, step: Step, constant: &'static str) {
    let call = step_call(step);
    if step.kind() == TransformationKind::Call
        && call.is_some()
        && succeeds_with_constant(ctx.tp, step) == Some(constant)
        && ctx.touches(step.callee())
    {
        ctx.action(&format!("Replace with Effect.{constant}"), &mut |tracker| {
            let member = tracker.effect_method(step.module(), constant);
            tracker.replace_by_new(call, member);
        });
    }
}
