//! Port of Effect-TS/tsgo `internal/fixables/effect_succeed_with_void.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::effect_succeed_with_void::analyze_effect_succeed_with_void;

// Go: fixables/effect_succeed_with_void.go:12 EffectSucceedWithVoidFix
pub static EFFECT_SUCCEED_WITH_VOID_FIX: Fixable = Fixable {
    error_codes: &[377016],
    fix_ids: &["effectSucceedWithVoid_fix"],
    fix: Fix::Nodes(
        &[SyntaxKind::CallExpression],
        run_effect_succeed_with_void_fix,
    ),
};

// Go: fixables/effect_succeed_with_void.go:20 runEffectSucceedWithVoidFix
fn run_effect_succeed_with_void_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_effect_succeed_with_void(ctx.tp, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }
    ctx.action("Replace with Effect.void", &mut |tracker| {
        let replacement_node = tracker.effect_method(m.effect_module_node, "void");
        tracker.replace_by_new(m.call_node, replacement_node);
    });
}
