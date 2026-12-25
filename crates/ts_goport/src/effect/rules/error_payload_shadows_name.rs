// Go: internal/rules/error_payload_shadows_name.go

use super::prelude::*;

/// ErrorPayloadShadowsName detects a field `name` of an error class, which hides
/// the name of the error.
pub static ERROR_PAYLOAD_SHADOWS_NAME: Rule = Rule {
    name: "errorPayloadShadowsName",
    default_severity: Severity::Suggestion,
    codes: &[377145],
    only: None,
    check: Check::Nodes(
        &[SyntaxKind::ClassDeclaration, SyntaxKind::ClassExpression],
        |ctx, class| {
            let (fields, error_name) = payload(ctx.tp, class);
            let fields = match fields.kind() {
                SyntaxKind::TypeLiteral => fields.members(),
                SyntaxKind::ObjectLiteralExpression => fields.properties(),
                _ => return,
            };
            for field in fields {
                let is_field = matches!(
                    field.kind(),
                    SyntaxKind::PropertySignature
                        | SyntaxKind::PropertyAssignment
                        | SyntaxKind::ShorthandPropertyAssignment
                );
                let name = field.name();
                if is_field
                    && name.is_some()
                    && get_text_of_property_name(name) == "name"
                    && !has_value(ctx.tp, field, error_name)
                {
                    ctx.report_node(name, diag::The_payload_field_name_shadows_this_error_s_own_name_so_logs_and_String_error_show_the_field_value_instead_of_the_error_type_Consider_renaming_it_effect_errorPayloadShadowsName, &[]);
                }
            }
        },
    ),
};

/// The fields of an error class and the text that is its name. Nil ones are not
/// there.
// Go: errorPayloadFields
fn payload(tp: &mut TypeParser<'_>, class: Node) -> (Node, Node) {
    if let Some(parent) = tp.class_parent(class, &DATA_TAGGED_ERROR) {
        return (parent.fields_type, parent.key);
    }
    if let Some(parent) = tp.class_parent(class, &DATA_ERROR) {
        return (parent.fields_type, Node::NIL);
    }
    // A Schema class without a name is none for Go.
    if class.name().is_nil() {
        return Default::default();
    }
    if let Some(parent) = tp.class_parent(class, &SCHEMA_TAGGED_ERROR) {
        let has_key =
            parent.key.is_some() && tp.supported_effect_version() == EffectMajorVersion::V4;
        let name = if has_key { parent.key } else { parent.tag };
        return (parent.options, name);
    }
    let parent = tp.class_parent(class, &SCHEMA_ERROR);
    parent.map_or_else(Default::default, |parent| (parent.options, parent.key))
}

/// The field can only have the value `text`: `name: "A"` in a type, or
/// `name: Schema.Literal("A")`.
// Go: errorPayloadNameMatchesErrorName
fn has_value(tp: &mut TypeParser<'_>, field: Node, text: Node) -> bool {
    static CONSTANTS: [ExportMember; 3] = [
        ExportMember::new("Literal"),
        ExportMember::new("tag"),
        ExportMember::new("tagDefaultOmit"),
    ];
    if text.is_nil() {
        return false;
    }
    let value = match field.kind() {
        SyntaxKind::PropertySignature => field.type_().literal(),
        SyntaxKind::PropertyAssignment => {
            let call = field.initializer();
            let is_constant = call.kind() == SyntaxKind::CallExpression
                && call.arguments().len() == 1
                && CONSTANTS
                    .iter()
                    .any(|constant| tp.is_schema_api(call.expression(), constant));
            if !is_constant {
                return false;
            }
            call.arguments().at(0)
        }
        _ => return false,
    };
    is_string_literal(value) && value.text() == text.text()
}
