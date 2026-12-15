//! Port of Effect-TS/tsgo `internal/fixables/catch_tag_to_catch_reason.go`.

use super::catch_all_tag_dispatch_to_catch_tag::catch_by_tag;
use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_tag_to_catch_reason::catch_tag_with_reasons;

pub static CATCH_TAG_TO_CATCH_REASON_FIX: Fixable = Fixable {
    error_codes: &[377110],
    fix_ids: &["catchTagToCatchReason_fix"],
    fix: Fix::Steps(|ctx, step| {
        let Some((method, handler)) = catch_tag_with_reasons(ctx.tp, step) else {
            return;
        };
        let tag = unwrap_expression(step.args()[0]);
        if ctx.touches(step.callee()) && method == "catchTag" && handler.can_fix(ctx.tp) {
            ctx.action(
                "Replace with Effect.catchReason or Effect.catchReasons",
                &mut |tracker| {
                    let methods = ["catchReason", "catchReasons"];
                    catch_by_tag(tracker, step, methods, tag, &handler.branches);
                },
            );
        }
    }),
};
