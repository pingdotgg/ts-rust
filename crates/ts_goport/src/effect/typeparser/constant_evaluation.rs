//! Port of Effect-TS/tsgo `internal/typeparser/constant_evaluation.go`.

use crate::effect::typeparser::*;
use crate::evaluator::evaluate_expression;
use crate::prelude::*;

impl TypeParser<'_> {
    /// EvaluateConstantExpression evaluates the subset of JavaScript expressions
    /// that can be resolved statically without executing user code.
    // Go: typeparser/constant_evaluation.go EvaluateConstantExpression
    pub fn evaluate_constant_expression(&mut self, node: Node, location: Node) -> EvaluatorResult {
        if node.is_nil() {
            return new_result(None, false, false, false);
        }
        let location = if location.is_nil() { node } else { location };

        let number_symbol =
            self.checker
                .get_global_symbol_exported("Number", SymbolFlags::VALUE, None);
        evaluate_constant(
            &mut *self.checker,
            self.program,
            number_symbol,
            node,
            location,
        )
    }

    /// EvaluateConstantNumber evaluates a statically resolvable JavaScript numeric
    /// expression without executing user code.
    // Go: typeparser/constant_evaluation.go EvaluateConstantNumber
    pub fn evaluate_constant_number(&mut self, node: Node, location: Node) -> (f64, bool) {
        let result = self.evaluate_constant_expression(node, location);
        match result.value {
            Some(LiteralValue::Number(number)) => (number.0, true),
            _ => (0.0, false),
        }
    }
}

// PORT: Go `EvaluateConstantExpression` makes this function as a closure that
// refers to itself.
fn evaluate_constant(
    checker: &mut Checker,
    program: &'static GoProgram,
    number_symbol: SymbolId,
    expr: Node,
    location: Node,
) -> EvaluatorResult {
    let evaluate_entity = |checker: &mut Checker, entity: Node, entity_location: Node| {
        let mut receiver = Node::NIL;
        let mut property_name: &str = "";
        match entity.kind() {
            SyntaxKind::PropertyAccessExpression => {
                receiver = entity.expression();
                property_name = entity.name().text();
            }
            SyntaxKind::ElementAccessExpression => {
                if is_string_literal_like(entity.argument_expression()) {
                    receiver = entity.expression();
                    property_name = entity.argument_expression().text();
                }
            }
            _ => {}
        }

        if number_symbol.is_some()
            && receiver.is_some()
            && TypeParser::new(program, &mut *checker).get_symbol_at_location(receiver)
                == number_symbol
        {
            match property_name {
                "POSITIVE_INFINITY" => {
                    return new_result(
                        Some(LiteralValue::Number(crate::jsnum::infinity(1))),
                        false,
                        false,
                        false,
                    );
                }
                "NEGATIVE_INFINITY" => {
                    return new_result(
                        Some(LiteralValue::Number(crate::jsnum::infinity(-1))),
                        false,
                        false,
                        false,
                    );
                }
                "NaN" => {
                    return new_result(
                        Some(LiteralValue::Number(crate::jsnum::nan())),
                        false,
                        false,
                        false,
                    );
                }
                _ => {}
            }
        }

        let result = checker.evaluate_entity(entity, entity_location);
        if result.value.is_some() || entity.kind() != SyntaxKind::Identifier {
            return result;
        }

        let symbol = TypeParser::new(program, &mut *checker).get_symbol_at_location(entity);
        if symbol.is_nil() || !checker.is_constant_variable(symbol) {
            return result;
        }
        let declaration = symbol.value_declaration();
        if declaration.is_nil()
            || !is_variable_declaration(declaration)
            || declaration.type_().is_some()
            || declaration.initializer().is_nil()
            || entity_location.is_some()
                && (declaration == entity_location
                    || !checker
                        .is_block_scoped_name_declared_before_use(declaration, entity_location))
        {
            return result;
        }

        let constant = evaluate_constant(
            checker,
            program,
            number_symbol,
            declaration.initializer(),
            declaration,
        );
        let mut resolved_other_files = constant.resolved_other_files;
        if entity_location.is_some()
            && get_source_file_of_node(entity_location) != get_source_file_of_node(declaration)
        {
            resolved_other_files = true;
        }
        new_result(
            constant.value,
            constant.is_syntactically_string,
            resolved_other_files,
            true,
        )
    };
    evaluate_expression(checker, &evaluate_entity, expr, location)
}
