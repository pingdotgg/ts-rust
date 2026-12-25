//! Port of Effect-TS/tsgo `internal/typeparser/pipeable.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    // Go: typeparser/pipeable.go TypeParser.PipeAcceptsFunctions
    /// The method `pipe` of `t` takes `count` functions. The one of a stream of Node
    /// takes another stream.
    pub fn pipe_accepts_functions(&mut self, t: TypeId, count: usize) -> bool {
        let pipe = self.get_type_of_property_by_name(t, "pipe");
        if pipe.is_nil() {
            return false;
        }
        let checker = &mut *self.checker;
        let signatures = checker.get_signatures_of_type(pipe, SignatureKind::CALL);
        signatures.iter().any(|&signature| {
            (signature.has_rest_parameter() || signature.parameters().len() >= count)
                && (0..count).all(|i| {
                    let checker = &mut *self.checker;
                    let mut t = checker.get_type_at_position_exported(signature, i as i32);
                    if t.is_some() && t.flags().intersects(TypeFlags::INSTANTIABLE) {
                        t = checker.get_base_constraint_of_type_exported(t);
                    }
                    self.is_callable(t)
                })
        })
    }

    // Go: typeparser/pipeable.go TypeParser.IsSafelyPipeableCallee
    /// IsSafelyPipeableCallee returns true if a callee expression can be safely
    /// extracted into a pipe argument without losing `this` context.
    /// This is used by the missedPipeableOpportunity rule to determine which
    /// call expressions can be converted to pipe style.
    pub fn is_safely_pipeable_callee(&mut self, callee: Node) -> bool {
        if callee.is_nil() {
            return false;
        }

        // Call expressions are safe - they return a value
        if is_call_expression(callee) {
            return true;
        }

        // Arrow functions are safe - no `this` binding
        if callee.kind() == SyntaxKind::ArrowFunction {
            return true;
        }

        // Function expressions are safe
        if callee.kind() == SyntaxKind::FunctionExpression {
            return true;
        }

        // Parenthesized expressions - check inner
        if callee.kind() == SyntaxKind::ParenthesizedExpression {
            return self.is_safely_pipeable_callee(callee.expression());
        }

        // Simple identifiers - check if it's a module/namespace or standalone function
        if is_identifier(callee) {
            let sym = self.get_symbol_at_location(callee);
            if sym.is_nil() {
                return false;
            }

            // Module/namespace imports are safe
            if sym.flags().intersects(
                SymbolFlags::MODULE | SymbolFlags::NAMESPACE | SymbolFlags::VALUE_MODULE,
            ) {
                return true;
            }

            // Check if the symbol's declaration is a function, variable, or import (not a method)
            if !sym.declarations().is_empty() {
                let decl = sym.declarations()[0];
                match decl.kind() {
                    SyntaxKind::FunctionDeclaration
                    | SyntaxKind::VariableDeclaration
                    | SyntaxKind::ImportSpecifier
                    | SyntaxKind::ImportClause
                    | SyntaxKind::NamespaceImport => return true,
                    _ => {}
                }
            }

            return false;
        }

        // Property access - check if subject is a module/namespace
        if is_property_access_expression(callee) {
            let subject = callee.expression();
            let sym = self.get_symbol_at_location(subject);
            if sym.is_nil() {
                return false;
            }

            // Check if subject is a module/namespace
            if sym.flags().intersects(
                SymbolFlags::MODULE | SymbolFlags::NAMESPACE | SymbolFlags::VALUE_MODULE,
            ) {
                return true;
            }

            // Check if the symbol's declaration indicates it's a module import
            if !sym.declarations().is_empty() {
                let decl = sym.declarations()[0];
                match decl.kind() {
                    SyntaxKind::NamespaceImport
                    | SyntaxKind::SourceFile
                    | SyntaxKind::ModuleDeclaration => return true,
                    _ => {}
                }
            }

            return false;
        }

        false
    }
}
