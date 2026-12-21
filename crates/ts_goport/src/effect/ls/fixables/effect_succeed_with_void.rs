// Go: internal/fixables/effect_succeed_with_void.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::effect_succeed_with_void::succeeds_with_void;

pub static EFFECT_SUCCEED_WITH_VOID_FIX: Fixable = Fixable {
    error_codes: &[377016],
    fix_ids: &["effectSucceedWithVoid_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        if succeeds_with_void(ctx.tp, call) && ctx.touches(call) {
            ctx.action("Replace with Effect.void", &mut |tracker| {
                let void = tracker.effect_method(module_of(call.expression()), "void");
                tracker.replace_by_new(call, void);
            });
        }
    }),
};
