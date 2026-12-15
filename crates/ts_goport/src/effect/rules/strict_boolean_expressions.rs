// Go: internal/rules/strict_boolean_expressions.go

use super::prelude::*;

pub static STRICT_BOOLEAN_EXPRESSIONS: Rule = Rule {
    name: "strictBooleanExpressions",
    default_severity: Severity::Off,
    codes: &[377029],
    only: None,
    check: Check::File(|ctx| {
        // The outer nodes come first.
        let order = ctx.tp.node_order(ctx.source_file);
        let mut todo: Vec<u32> = order.children(0).collect();
        let mut next = 0;
        while let Some(&i) = todo.get(next) {
            next += 1;
            todo.extend(order.children(i));
            let node = order.node(i);
            let conditions = match node.kind() {
                SyntaxKind::IfStatement | SyntaxKind::WhileStatement => {
                    [node.expression(), Node::NIL]
                }
                SyntaxKind::ConditionalExpression => [node.condition(), Node::NIL],
                _ if is_not(node) => [node.operand(), Node::NIL],
                _ if is_and_or(node) && is_condition(node) => [node.left(), node.right()],
                _ => continue,
            };
            for condition in conditions {
                check_condition(ctx, condition);
            }
        }
    }),
};

fn check_condition(ctx: &mut RuleContext<'_, '_>, node: Node) {
    let t = ctx.tp.get_type_at_location(node);
    if t.is_nil() {
        return;
    }
    let constraint = ctx.tp.checker.get_base_constraint_of_type_exported(t);
    let mut todo = vec![if constraint.is_some() { constraint } else { t }];
    let mut seen: Vec<String> = Vec::new();
    while let Some(t) = todo.pop() {
        if t.flags().intersects(TypeFlags::UNION) {
            todo.extend(ctx.tp.unroll_union_members(t));
            continue;
        }
        let good = TypeFlags::BOOLEAN | TypeFlags::BOOLEAN_LITERAL | TypeFlags::NEVER;
        if t.flags().intersects(good) {
            continue;
        }
        let name = ctx.tp.checker.type_to_string_exported(t);
        if !seen.contains(&name) {
            ctx.report_node(node, diag::Unexpected_0_type_in_condition_expected_strictly_a_boolean_instead_effect_strictBooleanExpressions, &[&name]);
            seen.push(name);
        }
    }
}

fn is_not(node: Node) -> bool {
    node.kind() == SyntaxKind::PrefixUnaryExpression
        && node.operator() == SyntaxKind::ExclamationToken
}

fn is_and_or(node: Node) -> bool {
    node.kind() == SyntaxKind::BinaryExpression
        && matches!(
            node.operator_token().kind(),
            SyntaxKind::BarBarToken | SyntaxKind::AmpersandAmpersandToken
        )
}

/// A condition uses the result of `a && b` or `a || b`.
fn is_condition(mut node: Node) -> bool {
    while is_and_or(node) {
        node = node.parent();
    }
    let kinds = [
        SyntaxKind::IfStatement,
        SyntaxKind::WhileStatement,
        SyntaxKind::ConditionalExpression,
    ];
    kinds.contains(&node.kind()) || is_not(node)
}
