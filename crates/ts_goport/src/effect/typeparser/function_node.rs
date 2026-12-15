//! Port of Effect-TS/tsgo `internal/typeparser/function_node.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

/// GetFunctionLikeName returns the name string from a function-like node.
/// Handles FunctionDeclaration, FunctionExpression, MethodDeclaration (with identifier name),
/// and falls back to checking the parent VariableDeclaration for arrow/expression functions.
// Go: typeparser/function_node.go GetFunctionLikeName
pub fn get_function_like_name(node: Node) -> String {
    match node.kind() {
        SyntaxKind::FunctionDeclaration => {
            if node.name().is_some() {
                return node.name().text().to_string();
            }
        }
        SyntaxKind::FunctionExpression => {
            if node.name().is_some() {
                return node.name().text().to_string();
            }
        }
        SyntaxKind::MethodDeclaration => {
            if node.name().is_some() && node.name().kind() == SyntaxKind::Identifier {
                return node.name().text().to_string();
            }
        }
        _ => {}
    }

    // Check parent variable declaration for arrow/expression functions
    if node.parent().is_some() && node.parent().kind() == SyntaxKind::VariableDeclaration {
        let vd = node.parent();
        if vd.name().is_some() && vd.name().kind() == SyntaxKind::Identifier {
            return vd.name().text().to_string();
        }
    }

    String::new()
}

/// GetFunctionLikeBody returns the body node from a function-like node.
/// Handles FunctionDeclaration, FunctionExpression, ArrowFunction, and MethodDeclaration.
// Go: typeparser/function_node.go GetFunctionLikeBody
pub fn get_function_like_body(node: Node) -> Node {
    match node.kind() {
        SyntaxKind::FunctionDeclaration => {
            if node.body().is_some() {
                return node.body();
            }
        }
        SyntaxKind::FunctionExpression => {
            if node.body().is_some() {
                return node.body();
            }
        }
        SyntaxKind::ArrowFunction => {
            if node.body().is_some() {
                return node.body();
            }
        }
        SyntaxKind::MethodDeclaration => {
            if node.body().is_some() {
                return node.body();
            }
        }
        _ => {}
    }
    Node::NIL
}

/// GetFunctionLikeTypeParameters returns the type parameters NodeList from a function-like node.
/// Handles ArrowFunction, FunctionExpression, FunctionDeclaration, and MethodDeclaration.
// Go: typeparser/function_node.go GetFunctionLikeTypeParameters
pub fn get_function_like_type_parameters(node: Node) -> NodeList {
    match node.kind() {
        SyntaxKind::ArrowFunction => node.type_parameter_list(),
        SyntaxKind::FunctionExpression => node.type_parameter_list(),
        SyntaxKind::FunctionDeclaration => node.type_parameter_list(),
        SyntaxKind::MethodDeclaration => node.type_parameter_list(),
        _ => NodeList::NIL,
    }
}

/// GetFunctionLikeParameters returns the parameters NodeList from a function-like node.
/// Handles ArrowFunction, FunctionExpression, FunctionDeclaration, and MethodDeclaration.
// Go: typeparser/function_node.go GetFunctionLikeParameters
pub fn get_function_like_parameters(node: Node) -> NodeList {
    match node.kind() {
        SyntaxKind::ArrowFunction => node.parameter_list(),
        SyntaxKind::FunctionExpression => node.parameter_list(),
        SyntaxKind::FunctionDeclaration => node.parameter_list(),
        SyntaxKind::MethodDeclaration => node.parameter_list(),
        _ => NodeList::NIL,
    }
}
