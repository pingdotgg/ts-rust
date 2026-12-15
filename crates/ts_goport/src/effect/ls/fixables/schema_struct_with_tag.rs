//! Port of Effect-TS/tsgo `internal/fixables/schema_struct_with_tag.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::schema_struct_with_tag::analyze_schema_struct_with_tag;

// Go: fixables/schema_struct_with_tag.go:13 SchemaStructWithTagFix
pub static SCHEMA_STRUCT_WITH_TAG_FIX: Fixable = Fixable {
    error_codes: &[377036],
    fix_ids: &["schemaStructWithTag_fix"],
    fix: Fix::Popped(
        &[SyntaxKind::CallExpression],
        run_schema_struct_with_tag_fix,
    ),
};

// Go: fixables/schema_struct_with_tag.go:21 runSchemaStructWithTagFix
fn run_schema_struct_with_tag_fix(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(m) = analyze_schema_struct_with_tag(ctx.tp, ctx.source_file, node) else {
        return;
    };
    if !ctx.touches(m.at) {
        return;
    }

    let tag_value = &m.tag_value;
    let other_properties = &m.other_properties;
    let call_node = m.call_node;
    let schema_expr = m.schema_expr;

    ctx.action("Rewrite as Schema.TaggedStruct", &mut |tracker| {
        let f = tracker.node_factory();
        let schema_module = if schema_expr.is_some() {
            f.deep_clone_node(schema_expr)
        } else {
            f.new_identifier(find_module_identifier(sf, "Schema"))
        };
        let tagged_struct_access = access(f, schema_module, "TaggedStruct");

        let tag_literal = f.new_string_literal(tag_value, TokenFlags::NONE);

        let cloned_props: Vec<Node> = other_properties
            .iter()
            .map(|&prop| f.deep_clone_node(prop))
            .collect();
        let new_obj_literal =
            f.new_object_literal_expression(f.new_node_list(&cloned_props), false);

        let new_call = call(f, tagged_struct_access, &[tag_literal, new_obj_literal]);

        tracker.replace_by_new(call_node, new_call);
    });
}
