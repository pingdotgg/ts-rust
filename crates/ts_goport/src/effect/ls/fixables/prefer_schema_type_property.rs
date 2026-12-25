//! Port of Effect-TS/tsgo `internal/fixables/prefer_schema_type_property.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::prefer_schema_type_property::schema_type_of;

pub static PREFER_SCHEMA_TYPE_PROPERTY_FIX: Fixable = Fixable {
    error_codes: &[377104],
    fix_ids: &["preferSchemaTypeProperty_fix"],
    fix: Fix::Nodes(&[SyntaxKind::TypeReference], |ctx, node| {
        let schema = schema_type_of(ctx.tp, node);
        if schema.is_nil() || !ctx.touches(node) {
            return;
        }
        let property = node.type_name().right().text();
        let text = get_text_of_node(schema);
        let description = format!("Replace with 'typeof {text}.{property}'");
        ctx.action(&description, &mut |tracker| {
            let f = tracker.node_factory();
            let name = f.new_qualified_name(f.deep_clone_node(schema), f.new_identifier(property));
            tracker.replace(node, f.new_type_query_node(name, NodeList::NIL));
        });
    }),
};
