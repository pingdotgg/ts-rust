//! Port of Effect-TS/tsgo `internal/fixables/unnecessary_typeof_type.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_typeof_type::analyze_unnecessary_typeof_type;

// Go: fixables/unnecessary_typeof_type.go:11 UnnecessaryTypeofTypeFix
pub static UNNECESSARY_TYPEOF_TYPE_FIX: Fixable = Fixable {
    error_codes: &[377090],
    fix_ids: &["unnecessaryTypeofType_fix"],
    fix: Fix::Nodes(&[SyntaxKind::TypeQuery], run_unnecessary_typeof_type_fix),
};

// Go: fixables/unnecessary_typeof_type.go:19 runUnnecessaryTypeofTypeFix
fn run_unnecessary_typeof_type_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_unnecessary_typeof_type(ctx.tp, ctx.source_file, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }

    let description = format!("Replace with '{}'", m.replacement_text);
    ctx.action(&description, &mut |tracker| {
        let new_node = tracker.node_factory().deep_clone_node(m.inner_entity_name);
        tracker.replace(m.query_node, new_node);
    });
}
