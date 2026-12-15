// Go: internal/rules/prefer_schema_type_property.go

use super::prelude::*;

/// PreferSchemaTypeProperty suggests `typeof X.Type` instead of
/// `Schema.Schema.Type<typeof X>`.
pub static PREFER_SCHEMA_TYPE_PROPERTY: Rule = Rule {
    name: "preferSchemaTypeProperty",
    default_severity: Severity::Off,
    codes: &[377104],
    only: None,
    check: Check::Nodes(&[SyntaxKind::TypeReference], |ctx, node| {
        if schema_type_of(ctx.tp, node).is_some() {
            ctx.report_node(node, diag::Do_not_use_Schema_Schema_Type_typeof_X_to_extract_a_schema_s_type_Use_typeof_X_Type_instead_effect_preferSchemaTypeProperty, &[]);
        }
    }),
};

/// The name `X` of the type `Schema.Schema.Type<typeof X>`. Nil for another
/// type.
pub fn schema_type_of(tp: &mut TypeParser<'_>, node: Node) -> Node {
    let (name, args) = (node.type_name(), node.type_arguments());
    let query = args.get(0);
    if args.len() == 1
        && name.kind() == SyntaxKind::QualifiedName
        && name.right().text() == "Type"
        && name.left().kind() == SyntaxKind::QualifiedName
        && query.kind() == SyntaxKind::TypeQuery
        && query.type_arguments().is_empty()
        && tp.is_schema_api(name.left().right(), member!("Schema"))
    {
        query.expr_name()
    } else {
        Node::NIL
    }
}
