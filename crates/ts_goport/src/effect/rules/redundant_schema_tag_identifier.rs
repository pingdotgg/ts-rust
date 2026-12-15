// Go: internal/rules/redundant_schema_tag_identifier.go

use super::prelude::*;

/// RedundantSchemaTagIdentifier detects an identifier of a tagged Schema class
/// that is equal to its tag.
pub static REDUNDANT_SCHEMA_TAG_IDENTIFIER: Rule = Rule {
    name: "redundantSchemaTagIdentifier",
    default_severity: Severity::Suggestion,
    codes: &[377045],
    only: None,
    check: Check::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let key = redundant_identifier(ctx.tp, class);
        if key.is_some() {
            ctx.report_node(key, diag::Identifier_0_is_redundant_since_it_equals_the_tag_value_effect_redundantSchemaTagIdentifier, &[key.text()]);
        }
    }),
};

/// The identifier of the class. Nil when it is no redundant one.
pub fn redundant_identifier(tp: &mut TypeParser<'_>, class: Node) -> Node {
    if class.name().is_nil() {
        return Node::NIL;
    }
    let makers = [
        &SCHEMA_TAGGED_CLASS,
        &SCHEMA_TAGGED_ERROR,
        &SCHEMA_TAGGED_REQUEST,
    ];
    let parent = makers
        .into_iter()
        .find_map(|maker| tp.class_parent(class, maker));
    let same = |parent: &ClassParent| {
        parent.key.is_some() && parent.tag.is_some() && parent.key.text() == parent.tag.text()
    };
    parent.filter(same).map_or(Node::NIL, |parent| parent.key)
}
