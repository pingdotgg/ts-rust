//! Port of Go `transformers/estransforms/exponentiation.go`.

use super::contract::{TransformOptions, TransformerBox, impl_transformer};
use crate::prelude::*;
use crate::printer::EmitContext;

// Go: transformers/estransforms/exponentiation.go:8 exponentiationTransformer
pub struct ExponentiationTransformer<'a> {
    emit_context: &'a EmitContext,
}

impl_transformer!(ExponentiationTransformer);

impl ExponentiationTransformer<'_> {
    // Go: transformers/estransforms/exponentiation.go:12 exponentiationTransformer.visit
    fn visit(&mut self, node: Node) -> Node {
        if !node
            .subtree_facts()
            .intersects(SubtreeFacts::SUBTREE_CONTAINS_EXPONENTIATION_OPERATOR)
        {
            return node;
        }
        match node.kind() {
            SyntaxKind::BinaryExpression => self.visit_binary_expression(node),
            _ => self.visit_each_child(node),
        }
    }

    // Go: transformers/estransforms/exponentiation.go:24 exponentiationTransformer.visitBinaryExpression
    fn visit_binary_expression(&mut self, node: Node) -> Node {
        match node.operator_token().kind() {
            SyntaxKind::AsteriskAsteriskEqualsToken => {
                self.visit_exponentiation_assignment_expression(node)
            }
            SyntaxKind::AsteriskAsteriskToken => self.visit_exponentiation_expression(node),
            _ => self.visit_each_child(node),
        }
    }

    // Go: transformers/estransforms/exponentiation.go:34 exponentiationTransformer.visitExponentiationAssignmentExpression
    fn visit_exponentiation_assignment_expression(&mut self, node: Node) -> Node {
        let left = skip_outer_expressions(
            self.visit_node(node.left()),
            OuterExpressionKinds::OEK_PARENTHESES
                | OuterExpressionKinds::OEK_PARTIALLY_EMITTED_EXPRESSIONS,
        );
        let right = self.visit_node(node.right());
        let ec = self.emit_context;
        let f = ec.factory();
        let target;
        let value;
        let mut expression_temp = Node::NIL;
        let mut obj_expr = Node::NIL;
        if is_access_expression(left) {
            expression_temp = left.expression();
            obj_expr = expression_temp;
            if expression_temp.kind() != SyntaxKind::SuperKeyword {
                expression_temp = f.new_temp_variable();
                ec.add_variable_declaration(expression_temp);
                obj_expr = f.new_assignment_expression(expression_temp, left.expression());
                set_node_loc(obj_expr, left.expression().loc());
            }
        }
        if is_element_access_expression(left) {
            // Transforms `a[x] **= b` into `(_a = a)[_x = x] = Math.pow(_a[_x], b)`
            let argument_expression_temp = f.new_temp_variable();
            ec.add_variable_declaration(argument_expression_temp);

            let access_expr =
                f.new_assignment_expression(argument_expression_temp, left.argument_expression());
            set_node_loc(access_expr, left.argument_expression().loc());

            target =
                f.new_element_access_expression(obj_expr, Node::NIL, access_expr, NodeFlags::NONE);

            value = f.new_element_access_expression(
                expression_temp,
                Node::NIL,
                argument_expression_temp,
                NodeFlags::NONE,
            );
            set_node_loc(value, left.loc());
        } else if is_property_access_expression(left) {
            // Transforms `a.x **= b` into `(_a = a).x = Math.pow(_a.x, b)`
            target =
                f.new_property_access_expression(obj_expr, Node::NIL, left.name(), NodeFlags::NONE);
            set_node_loc(target, left.loc());

            value = f.new_property_access_expression(
                expression_temp,
                Node::NIL,
                left.name(),
                NodeFlags::NONE,
            );
            set_node_loc(value, left.loc());
        } else {
            // Transforms `a **= b` into `a = Math.pow(a, b)`
            target = left;
            value = left;
        }

        let rhs = f.new_global_method_call("Math", "pow", &[value, right]);
        set_node_loc(rhs, node.loc());
        let result = f.new_assignment_expression(target, rhs);
        set_node_loc(result, node.loc());
        result
    }

    // Go: transformers/estransforms/exponentiation.go:79 exponentiationTransformer.visitExponentiationExpression
    fn visit_exponentiation_expression(&mut self, node: Node) -> Node {
        let left = self.visit_node(node.left());
        let right = self.visit_node(node.right());
        let ec = self.emit_context;
        let result = ec
            .factory()
            .new_global_method_call("Math", "pow", &[left, right]);
        set_node_loc(result, node.loc());
        result
    }
}

// Go: transformers/estransforms/exponentiation.go:87 newExponentiationTransformer
pub fn new_exponentiation_transformer<'a>(
    opts: &TransformOptions<'a>,
) -> Option<TransformerBox<'a>> {
    Some(Box::new(ExponentiationTransformer {
        emit_context: opts.context,
    }))
}
