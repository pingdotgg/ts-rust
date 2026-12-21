// Go: internal/fixables/schema_struct_with_tag.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::schema_struct_with_tag::tag_of_struct;

pub static SCHEMA_STRUCT_WITH_TAG_FIX: Fixable = Fixable {
    error_codes: &[377036],
    fix_ids: &["schemaStructWithTag_fix"],
    fix: Fix::Popped(&[SyntaxKind::CallExpression], |ctx, node| {
        let tag = tag_of_struct(ctx.tp, node);
        if tag.is_nil() || !ctx.touches(node) {
            return;
        }
        let sf = ctx.source_file;
        ctx.action("Rewrite as Schema.TaggedStruct", &mut |tracker| {
            let f = tracker.node_factory();
            let schema = match module_of(node.expression()) {
                Node::NIL => f.new_identifier(find_module_identifier(sf, "Schema")),
                module => f.deep_clone_node(module),
            };
            let text = tag.initializer().arguments().at(0).text();
            let fields = node.arguments().at(0).properties().into_iter();
            let fields = copies(f, fields.filter(|&field| field != tag));
            let fields = f.new_object_literal_expression(f.new_node_list(&fields), false);
            let arguments = [f.new_string_literal(text, TokenFlags::NONE), fields];
            tracker.replace_by_new(node, call(f, access(f, schema, "TaggedStruct"), &arguments));
        });
    }),
};
