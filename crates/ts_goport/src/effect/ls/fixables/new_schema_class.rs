//! Port of Effect-TS/tsgo `internal/fixables/new_schema_class.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::new_schema_class::analyze_new_schema_class;

// Go: fixables/new_schema_class.go:12 NewSchemaClassFix
pub static NEW_SCHEMA_CLASS_FIX: Fixable = Fixable {
    error_codes: &[377094],
    fix_ids: &["newSchemaClass_fix"],
    fix: Fix::Nodes(&[SyntaxKind::NewExpression], run_new_schema_class_fix),
};

// Go: fixables/new_schema_class.go:20 runNewSchemaClassFix
fn run_new_schema_class_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_new_schema_class(ctx.tp, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }

    ctx.action("Replace with .make", &mut |tracker| {
        let f = tracker.node_factory();
        let cloned_class_expr = f.deep_clone_node(m.class_expr);
        let make_access = access(f, cloned_class_expr, "make");

        let cloned_args: Vec<Node> = m
            .arguments
            .iter()
            .map(|arg| f.deep_clone_node(arg))
            .collect();

        let replacement = call(f, make_access, &cloned_args);

        tracker.replace_by_new(m.new_node, replacement);
    });
}
