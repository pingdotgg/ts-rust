// Go: internal/rules/prefer_schema_type_property.go

use super::prelude::*;

/// PreferSchemaTypeProperty suggests `typeof X.Type` instead of
/// `Schema.Schema.Type<typeof X>`, and the same for the other types of a schema.
pub static PREFER_SCHEMA_TYPE_PROPERTY: Rule = Rule {
    name: "preferSchemaTypeProperty",
    default_severity: Severity::Off,
    codes: &[377104],
    only: None,
    check: Check::Nodes(&[SyntaxKind::TypeReference], |ctx, node| {
        if schema_type_of(ctx.tp, node).is_some() {
            let name = node.type_name();
            ctx.report_node(
                node,
                diag::Do_not_use_0_typeof_X_Use_typeof_X_1_instead_effect_preferSchemaTypeProperty,
                &[&get_text_of_node(name), name.right().text()],
            );
        }
    }),
};

/// The name `X` of the type `Schema.Schema.Type<typeof X>`. Nil for another
/// type.
pub fn schema_type_of(tp: &mut TypeParser<'_>, node: Node) -> Node {
    let (name, args) = (node.type_name(), node.type_arguments());
    let query = args.at(0);
    let mut namespace = name.left();
    if namespace.kind() == SyntaxKind::QualifiedName {
        namespace = namespace.right();
    }
    // An `extends` or `implements` can not have `typeof X.Type`.
    if args.len() != 1
        || name.kind() != SyntaxKind::QualifiedName
        || is_heritage_clause(node.parent())
        || namespace.kind() != SyntaxKind::Identifier
        || query.kind() != SyntaxKind::TypeQuery
        || !query.type_arguments().is_empty()
    {
        return Node::NIL;
    }
    // Where Effect has the type: `Encoded` is in `Schema` before version 4 and in
    // `Codec` since then.
    let namespaces: &[&ExportMember] = match name.right().text() {
        "Type" | "Context" => &[member!("Schema")],
        "Encoded" => &[member!("Schema"), member!("Codec")],
        "DecodingServices" | "EncodingServices" => &[member!("Codec")],
        _ => &[],
    };
    if namespaces
        .iter()
        .any(|member| tp.is_schema_api(namespace, member))
    {
        query.expr_name()
    } else {
        Node::NIL
    }
}
