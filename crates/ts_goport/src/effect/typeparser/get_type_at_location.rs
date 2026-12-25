// Go: internal/typeparser/get_type_at_location.go

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    /// GetTypeAtLocation wraps checker.GetTypeAtLocation with node-kind and JSX safety guards.
    /// It returns nil when the node is nil, not an expression/type-node/declaration,
    /// an import clause, a JSX tag name, or a JSX attribute name. It also recovers
    /// from checker panics (e.g. nil symbol dereferences on certain declaration
    /// nodes) and returns nil.
    pub fn get_type_at_location(&mut self, node: Node) -> TypeId {
        if node.is_nil() {
            return TypeId::NIL;
        }

        // Go `Cached(&tp.links.TypeAtLocation, node, ..)`.
        if let Some(cached) = self.links().type_at_location.try_get(node) {
            return cached;
        }
        if !is_type_at_location_candidate(node) {
            return TypeId::NIL;
        }
        // The check of the file has given this expression a type.
        let t = self.checker.checked_type(node);
        if t.is_some() {
            return t;
        }
        let t = self.ask_type_at_location(node);
        self.links().type_at_location.set(node, t);
        t
    }

    fn ask_type_at_location(&mut self, node: Node) -> TypeId {
        // The checker treats a never-typed spread as array-like when it checks the
        // enclosing array literal or call, but checking the spread element on its
        // own reports TS2488 as a side effect.
        if node.kind() == SyntaxKind::SpreadElement {
            let t = self.get_type_at_location(node.expression());
            if t.is_some() && t.flags().intersects(TypeFlags::NEVER) {
                return t;
            }
        }

        // Go: defer func() { if r := recover(); r != nil { result = nil } }()
        self.ask_checker(|c| c.get_type_at_location(node))
    }
}

/// isTypeAtLocationCandidate reports whether GetTypeAtLocation may ask the
/// checker for the type of node.
fn is_type_at_location_candidate(node: Node) -> bool {
    if node.parent().is_some() {
        if is_jsx_tag_name(node) {
            return false;
        }

        if is_jsx_attribute(node.parent()) && node.parent().name() == node {
            return false;
        }
    }

    if !is_expression(node) && !is_type_node(node) && !is_declaration(node) {
        return false;
    }

    // ImportClause passes the IsDeclaration check above, but a clause without a
    // default binding (import { A } from "x", import * as ns from "x") declares
    // no symbol itself, and checker.GetTypeAtLocation panics dereferencing the
    // nil symbol. The clause type is never useful to rules: its bindings are
    // visited as separate nodes and carry the actual types.
    if node.kind() == SyntaxKind::ImportClause {
        return false;
    }

    // Tagged templates pass interpolation values directly to the tag function;
    // they do not stringify them. Asking the checker for the type of the inner
    // TemplateExpression forces a normally unreachable checking path that can
    // emit TS2731 for symbol-typed interpolations as a side effect.
    if node.kind() == SyntaxKind::TemplateExpression
        && node.parent().is_some()
        && is_tagged_template_expression(node.parent())
    {
        return false;
    }

    // A meta property used as a call callee (import.defer(...)) has no type of
    // its own and the checker debug-asserts when asked (checkMetaProperty); the
    // enclosing call expression carries the meaningful type.
    if node.kind() == SyntaxKind::MetaProperty
        && node.parent().is_some()
        && is_call_expression(node.parent())
        && node.parent().expression() == node
    {
        return false;
    }

    if is_inside_type_only_heritage_expression(node) {
        return false;
    }

    true
}

/// isInsideTypeOnlyHeritageExpression reports whether node is an
/// ExpressionWithTypeArguments or one of its identifier/property-access
/// sub-expressions inside a type-only heritage clause. The checker can
/// mis-resolve these as value expressions and emit bogus diagnostics.
pub fn is_inside_type_only_heritage_expression(node: Node) -> bool {
    if node.kind() == SyntaxKind::ExpressionWithTypeArguments {
        return is_type_only_heritage_clause(node.parent());
    }

    if node.kind() != SyntaxKind::Identifier && node.kind() != SyntaxKind::PropertyAccessExpression
    {
        return false;
    }

    let mut n = node.parent();
    while n.is_some() {
        match n.kind() {
            SyntaxKind::PropertyAccessExpression => {
                n = n.parent();
                continue;
            }
            SyntaxKind::ExpressionWithTypeArguments => {
                return is_type_only_heritage_clause(n.parent());
            }
            _ => return false,
        }
    }

    false
}

pub fn is_type_only_heritage_clause(node: Node) -> bool {
    if node.is_nil() || !is_heritage_clause(node) {
        return false;
    }

    let container = node.parent();
    if container.is_nil() {
        return false;
    }

    if container.kind() == SyntaxKind::InterfaceDeclaration {
        return true;
    }

    is_class_like(container) && node.token() == SyntaxKind::ImplementsKeyword
}
