//! Port of Effect-TS/tsgo `internal/typeparser/function_node.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

/// The kinds that the functions of this file take.
fn is_function_node_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::FunctionDeclaration
            | SyntaxKind::FunctionExpression
            | SyntaxKind::ArrowFunction
            | SyntaxKind::MethodDeclaration
    )
}

/// GetFunctionLikeName returns the name string from a function-like node.
/// Handles FunctionDeclaration, FunctionExpression, MethodDeclaration (with identifier name),
/// and falls back to checking the parent VariableDeclaration for arrow/expression functions.
// Go: typeparser/function_node.go GetFunctionLikeName
pub fn get_function_like_name(node: Node) -> String {
    let name = node.name();
    match node.kind() {
        SyntaxKind::FunctionDeclaration | SyntaxKind::FunctionExpression if name.is_some() => {
            return name.text().to_string();
        }
        SyntaxKind::MethodDeclaration if name.kind() == SyntaxKind::Identifier => {
            return name.text().to_string();
        }
        _ => {}
    }

    // Check parent variable declaration for arrow/expression functions
    let parent = node.parent();
    if parent.kind() == SyntaxKind::VariableDeclaration
        && parent.name().kind() == SyntaxKind::Identifier
    {
        return parent.name().text().to_string();
    }

    String::new()
}

/// GetFunctionLikeBody returns the body node from a function-like node.
/// Handles FunctionDeclaration, FunctionExpression, ArrowFunction, and MethodDeclaration.
// Go: typeparser/function_node.go GetFunctionLikeBody
pub fn get_function_like_body(node: Node) -> Node {
    if is_function_node_kind(node.kind()) {
        node.body()
    } else {
        Node::NIL
    }
}

/// GetFunctionLikeTypeParameters returns the type parameters NodeList from a function-like node.
/// Handles ArrowFunction, FunctionExpression, FunctionDeclaration, and MethodDeclaration.
// Go: typeparser/function_node.go GetFunctionLikeTypeParameters
pub fn get_function_like_type_parameters(node: Node) -> NodeList {
    if is_function_node_kind(node.kind()) {
        node.type_parameter_list()
    } else {
        NodeList::NIL
    }
}

/// GetFunctionLikeParameters returns the parameters NodeList from a function-like node.
/// Handles ArrowFunction, FunctionExpression, FunctionDeclaration, and MethodDeclaration.
// Go: typeparser/function_node.go GetFunctionLikeParameters
pub fn get_function_like_parameters(node: Node) -> NodeList {
    if is_function_node_kind(node.kind()) {
        node.parameter_list()
    } else {
        NodeList::NIL
    }
}
