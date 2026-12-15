// Go: internal/fixables/sync_to_succeed.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::sync_to_succeed::constant_thunk;

pub static SYNC_TO_SUCCEED_FIX: Fixable = Fixable {
    error_codes: &[377103],
    fix_ids: &["syncToSucceed_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let callee = call.expression();
        if let Some(lazy) = constant_thunk(ctx.tp, call)
            && ctx.touches(callee)
        {
            ctx.action("Replace with Effect.succeed", &mut |tracker| {
                tracker.rename_effect_method(callee, "succeed");
                tracker.replace(lazy.node, lazy.expression);
            });
        }
    }),
};
