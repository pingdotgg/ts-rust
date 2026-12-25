//! Port of Effect-TS/tsgo `internal/typeparser/object_literal.go`.

use crate::prelude::*;

/// The value that the property `name` of an object literal has for sure. The
/// literal can have parentheses and types around it. Nil when the last member
/// with this name is no assignment, or when a spread or a computed name after it
/// can set the property too.
// Go: typeparser/object_literal.go ObjectLiteralProperty, ObjectLiteralPropertyInitializer
#[must_use]
pub fn object_literal_property_initializer(node: Node, name: &str) -> Node {
    let mut value = Node::NIL;
    let node = skip_outer_expressions(node, OuterExpressionKinds::OEK_ALL);
    if node.kind() != SyntaxKind::ObjectLiteralExpression {
        return value;
    }
    for property in node.properties() {
        let property_name = property.name();
        if property.kind() == SyntaxKind::SpreadAssignment {
            value = Node::NIL;
        } else if property_name.is_some() {
            match try_get_text_of_property_name(property_name) {
                (_, false) => value = Node::NIL,
                (text, true) if text == name => {
                    value = if property.kind() == SyntaxKind::PropertyAssignment {
                        property.initializer()
                    } else {
                        Node::NIL
                    };
                }
                _ => {}
            }
        }
    }
    value
}
