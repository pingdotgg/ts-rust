// Go: internal/fixables/unnecessary_fail_yieldable_error.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_fail_yieldable_error::yieldable_error;

pub static UNNECESSARY_FAIL_YIELDABLE_ERROR_FIX: Fixable = Fixable {
    error_codes: &[377019],
    fix_ids: &["unnecessaryFailYieldableError_fix"],
    fix: Fix::Nodes(&[SyntaxKind::YieldExpression], |ctx, node| {
        let error = yieldable_error(ctx.tp, node);
        if error.is_nil() || !ctx.touches(node) {
            return;
        }
        let (call, sf) = (node.expression(), ctx.source_file);
        ctx.action("Replace yield* Effect.fail with yield*", &mut |tracker| {
            tracker.delete_range(sf, TextRange::new(call.pos(), error.pos()));
            tracker.delete_range(sf, TextRange::new(error.end(), call.end()));
        });
    }),
};
