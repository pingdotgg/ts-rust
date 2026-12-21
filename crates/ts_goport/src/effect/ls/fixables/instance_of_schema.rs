//! Port of Effect-TS/tsgo `internal/fixables/instance_of_schema.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::instance_of_schema::is_instance_of_schema;

pub static INSTANCE_OF_SCHEMA_FIX: Fixable = Fixable {
    error_codes: &[377042],
    fix_ids: &["instanceOfSchema_fix"],
    fix: Fix::Popped(&[SyntaxKind::BinaryExpression], |ctx, node| {
        if !is_instance_of_schema(ctx.tp, node) || !ctx.touches(node) {
            return;
        }
        let sf = ctx.source_file;
        ctx.action("Replace with Schema.is", &mut |tracker| {
            let f = tracker.node_factory();
            let schema = f.new_identifier(find_module_identifier(sf, "Schema"));
            let is_schema = call(
                f,
                access(f, schema, "is"),
                &[f.deep_clone_node(node.right())],
            );
            let new = call(f, is_schema, &[f.deep_clone_node(node.left())]);
            tracker.replace_by_new(node, new);
        });
    }),
};
