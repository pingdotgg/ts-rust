//! Port of Effect-TS/tsgo `internal/typeparser/expression_stability.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    /// IsExpressionValueStableAtLocation reports whether evaluating expression at
    /// location produces the same value as evaluating it at its original site.
    // Go: typeparser/expression_stability.go IsExpressionValueStableAtLocation
    pub fn is_expression_value_stable_at_location(
        &mut self,
        expression: Node,
        location: Node,
    ) -> bool {
        if expression.is_nil() || location.is_nil() {
            return false;
        }

        let expression = skip_parentheses(expression);
        if expression.is_nil() {
            return false;
        }

        match expression.kind() {
            SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::BigIntLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
            | SyntaxKind::TrueKeyword
            | SyntaxKind::FalseKeyword
            | SyntaxKind::NullKeyword => {
                return true;
            }
            // `-1` and `-1n`, and no other operator.
            SyntaxKind::PrefixUnaryExpression => {
                return expression.operator() == SyntaxKind::MinusToken
                    && matches!(
                        expression.operand().kind(),
                        SyntaxKind::NumericLiteral | SyntaxKind::BigIntLiteral
                    );
            }
            // Nothing can assign a member of an enum. The object must be the enum
            // itself.
            SyntaxKind::PropertyAccessExpression => {
                let object = expression.expression();
                if !is_entity_name_expression(object) {
                    return false;
                }
                let owner = self.get_symbol_at_location(object);
                let member = self.get_symbol_at_location(expression.name());
                if owner.is_nil()
                    || member.is_nil()
                    || !owner.flags().intersects(SymbolFlags::ENUM)
                    || !member.flags().intersects(SymbolFlags::ENUM_MEMBER)
                {
                    return false;
                }
                let declaration = member.value_declaration();
                return declaration.kind() == SyntaxKind::EnumMember
                    && self.is_declared_before(declaration.parent(), location);
            }
            SyntaxKind::Identifier => {
                let symbol = self.get_symbol_at_location(expression);
                if expression.text() == "undefined" {
                    return symbol.is_some()
                        && symbol
                            == self.checker.get_global_symbol_exported(
                                "undefined",
                                SymbolFlags::VALUE,
                                None,
                            );
                }
                if symbol.is_nil() || !self.checker.is_constant_variable(symbol) {
                    return false;
                }
                let declaration = symbol.value_declaration();
                // `declare const` has no initializer, but nothing can assign it.
                return declaration.kind() == SyntaxKind::VariableDeclaration
                    && (declaration.initializer().is_some()
                        || declaration.flags().intersects(NodeFlags::AMBIENT))
                    && self.is_declared_before(declaration, location);
            }
            _ => {}
        }

        false
    }

    /// The value of `declaration` is there when `location` runs. The checker alone
    /// also takes a later declaration for a use in the body of a function.
    // Go: typeparser/expression_stability.go isDeclaredBeforeLocation
    fn is_declared_before(&mut self, declaration: Node, location: Node) -> bool {
        declaration.is_some()
            && get_source_file_of_node(declaration) == get_source_file_of_node(location)
            && declaration.end() <= location.pos()
            && self
                .checker
                .is_block_scoped_name_declared_before_use(declaration, location)
    }
}
