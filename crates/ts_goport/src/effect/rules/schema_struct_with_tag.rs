// Go: internal/rules/schema_struct_with_tag.go

use super::prelude::*;

pub static SCHEMA_STRUCT_WITH_TAG: Rule = Rule {
    name: "schemaStructWithTag",
    default_severity: Severity::Suggestion,
    codes: &[377036],
    only: None,
    check: Check::Popped(&[SyntaxKind::CallExpression], |ctx, call| {
        if tag_of_struct(ctx.tp, call).is_some() {
            ctx.report_node(call, diag::This_Schema_Struct_includes_a_tag_field_Schema_TaggedStruct_is_the_tagged_struct_form_for_this_pattern_and_makes_the_tag_optional_in_the_constructor_effect_schemaStructWithTag, &[]);
        }
    }),
};

/// The property `_tag: Schema.Literal("Tag")` in `Schema.Struct({ .. })`.
pub fn tag_of_struct(tp: &mut TypeParser<'_>, call: Node) -> Node {
    let fields = call.arguments().at(0);
    if fields.kind() != SyntaxKind::ObjectLiteralExpression
        || call.arguments().len() != 1
        || !tp.is_schema_api(call.expression(), member!("Struct"))
    {
        return Node::NIL;
    }
    let tag = fields.properties().into_iter().find(|field| {
        field.kind() == SyntaxKind::PropertyAssignment
            && field.name().kind() == SyntaxKind::Identifier
            && get_text_of_node(field.name()) == "_tag"
    });
    let tag = tag.unwrap_or_default();
    let literal = tag.initializer();
    let is_text = literal.kind() == SyntaxKind::CallExpression
        && literal.arguments().len() == 1
        && literal.arguments().at(0).kind() == SyntaxKind::StringLiteral
        && tp.is_schema_api(literal.expression(), member!("Literal"));
    if is_text { tag } else { Node::NIL }
}
