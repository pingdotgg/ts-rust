// Go: internal/rules/class_self_mismatch.go

use super::prelude::*;

/// ClassSelfMismatch detects a Self type argument that is not the class.
pub static CLASS_SELF_MISMATCH: Rule = Rule {
    name: "classSelfMismatch",
    default_severity: Severity::Error,
    codes: &[377046],
    only: None,
    check: Check::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        if let Some((node, _)) = wrong_self_type(ctx.tp, class) {
            let name = get_text_of_node(class.name());
            ctx.report_node(
                node,
                diag::The_Self_type_parameter_for_this_class_should_be_0_effect_classSelfMismatch,
                &[&name],
            );
        }
    }),
};

/// The Self type argument of the class, and its text, when it is not the name
/// of the class.
pub fn wrong_self_type(tp: &mut TypeParser<'_>, class: Node) -> Option<(Node, String)> {
    if class.name().is_nil() {
        return None;
    }
    let makers = [
        &EFFECT_SERVICE,
        &CONTEXT_SERVICE,
        &CONTEXT_TAG,
        &EFFECT_TAG,
        &SCHEMA_CLASS,
        &SCHEMA_TAGGED_CLASS,
        &SCHEMA_TAGGED_ERROR,
        &SCHEMA_TAGGED_REQUEST,
        &SCHEMA_REQUEST_CLASS,
        &SQL_MODEL_CLASS,
        &MODEL_CLASS,
    ];
    let parent = makers
        .into_iter()
        .find_map(|maker| tp.class_parent(class, maker))?;
    let node = parent.self_type;
    let name = if node.kind() == SyntaxKind::TypeReference {
        node.type_name()
    } else {
        Node::NIL
    };
    let actual = match name.kind() {
        SyntaxKind::Identifier => name.text().to_string(),
        SyntaxKind::QualifiedName => name.right().text().to_string(),
        _ => {
            let text = source_file_text(get_source_file_of_node(class));
            text[node.pos() as usize..node.end() as usize].to_string()
        }
    };
    (actual != get_text_of_node(class.name())).then_some((node, actual))
}
