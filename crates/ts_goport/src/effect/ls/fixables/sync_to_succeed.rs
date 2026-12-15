//! Port of Effect-TS/tsgo `internal/fixables/sync_to_succeed.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::sync_to_succeed::analyze_sync_to_succeed;

// Go: fixables/sync_to_succeed.go:11 SyncToSucceedFix
pub static SYNC_TO_SUCCEED_FIX: Fixable = Fixable {
    error_codes: &[377103],
    fix_ids: &["syncToSucceed_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], run_sync_to_succeed_fix),
};

// Go: fixables/sync_to_succeed.go:21 runSyncToSucceedFix
fn run_sync_to_succeed_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let Some(m) = analyze_sync_to_succeed(ctx.tp, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }
    if m.callee.is_nil() {
        return;
    }

    let sf = ctx.source_file;
    ctx.action("Replace with Effect.succeed", &mut |tracker| {
        tracker.rename_effect_method(m.callee, "succeed");
        tracker.replace(m.thunk, m.constant_value);
    });
}
