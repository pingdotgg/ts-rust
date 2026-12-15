//! Port of Effect-TS/tsgo `internal/fixables/unnecessary_fail_yieldable_error.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_fail_yieldable_error::analyze_unnecessary_fail_yieldable_error;

// Go: fixables/unnecessary_fail_yieldable_error.go:12 UnnecessaryFailYieldableErrorFix
pub static UNNECESSARY_FAIL_YIELDABLE_ERROR_FIX: Fixable = Fixable {
    error_codes: &[377019],
    fix_ids: &["unnecessaryFailYieldableError_fix"],
    fix: Fix::Nodes(
        &[SyntaxKind::YieldExpression],
        run_unnecessary_fail_yieldable_error_fix,
    ),
};

// Go: fixables/unnecessary_fail_yieldable_error.go:20 runUnnecessaryFailYieldableErrorFix
fn run_unnecessary_fail_yieldable_error_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_unnecessary_fail_yieldable_error(ctx.tp, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }

    ctx.action("Replace yield* Effect.fail with yield*", &mut |tracker| {
        tracker.delete_range(sf, TextRange::new(m.call_node.pos(), m.fail_argument.pos()));
        tracker.delete_range(sf, TextRange::new(m.fail_argument.end(), m.call_node.end()));
    });
}
