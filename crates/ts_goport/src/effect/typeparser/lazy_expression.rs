//! Port of Effect-TS/tsgo `internal/typeparser/lazy_expression.go`.

use crate::effect::typeparser::*;
use crate::flags_macros::go_flags;
use crate::prelude::*;

/// ParsedLazyExpression represents a parsed arrow function or function expression
/// with its inner expression extracted.
// Go: typeparser/lazy_expression.go ParsedLazyExpression
#[derive(Clone, Copy)]
pub struct ParsedLazyExpression {
    /// The original ArrowFunction or FunctionExpression node
    pub node: Node,
    /// Parameter declarations (empty when parsed with thunk=true)
    pub params: NodeSlice,
    /// The function body as written (Expression or Block)
    pub body: Node,
    /// The inner expression (return value)
    pub expression: Node,
}

// LazyExpressionFlags controls which function shapes ParseLazyExpression accepts.
// PORT: Go assigns `1 << iota` from the second const, so the values are
// 0, 2, 4, 8 and so on, kept here.
// Go: typeparser/lazy_expression.go LazyExpressionFlags
go_flags!(LazyExpressionFlags, u8 {
    NONE = 0;
    /// LazyExpressionThunk requires a function with no parameters.
    THUNK = 1 << 1;
    /// LazyExpressionAllowAsync additionally accepts async functions.
    ALLOW_ASYNC = 1 << 2;
    /// LazyExpressionAllowGenerator additionally accepts generator functions.
    ALLOW_GENERATOR = 1 << 3;
    /// Statements before the `return` at the end, which is the only one of the
    /// function.
    MULTI_STATEMENT = 1 << 4;
    /// Generic functions too.
    TYPE_PARAMETERS = 1 << 5;
    /// Not more than one parameter. `this` counts.
    AT_MOST_ONE_PARAMETER = 1 << 6;
    AT_LEAST_ONE_PARAMETER = 1 << 7;
});

/// What the function `node` returns when its body is one expression. Nil for
/// another node. Go: `ParseLazyExpression(node, flags).Expression`.
#[must_use]
pub fn lazy_expression(node: Node, flags: LazyExpressionFlags) -> Node {
    parse_lazy_expression(node, flags).map_or(Node::NIL, |lazy| lazy.expression)
}

/// ParseLazyExpression parses an arrow function or function expression, extracting its inner expression.
/// By default, only synchronous, non-generator, non-generic functions are accepted.
/// Returns nil if the node is not a valid lazy expression.
// Go: typeparser/lazy_expression.go ParseLazyExpression
pub fn parse_lazy_expression(
    node: Node,
    flags: LazyExpressionFlags,
) -> Option<ParsedLazyExpression> {
    let node = skip_parentheses(node);
    if node.is_nil() {
        return None;
    }
    if !flags.intersects(LazyExpressionFlags::ALLOW_ASYNC)
        && get_combined_modifier_flags(node).intersects(ModifierFlags::ASYNC)
    {
        return None;
    }

    let type_params: NodeList;
    let params: NodeList;
    let body: Node;

    match node.kind() {
        SyntaxKind::ArrowFunction => {
            type_params = node.type_parameter_list();
            params = node.parameter_list();
            body = node.body();
        }
        SyntaxKind::FunctionExpression => {
            if node.asterisk_token().is_some()
                && !flags.intersects(LazyExpressionFlags::ALLOW_GENERATOR)
            {
                return None;
            }
            type_params = node.type_parameter_list();
            params = node.parameter_list();
            body = node.body();
        }
        _ => return None,
    }

    // Reject functions with type parameters unless they are allowed.
    if !flags.intersects(LazyExpressionFlags::TYPE_PARAMETERS)
        && !type_params.is_nil()
        && !type_params.nodes().is_empty()
    {
        return None;
    }

    // Thunks must not declare parameters.
    if flags.intersects(LazyExpressionFlags::THUNK)
        && !params.is_nil()
        && !params.nodes().is_empty()
    {
        return None;
    }

    if body.is_nil() {
        return None;
    }

    let count = params.nodes().len();
    if flags.intersects(LazyExpressionFlags::AT_MOST_ONE_PARAMETER) && count > 1
        || flags.intersects(LazyExpressionFlags::AT_LEAST_ONE_PARAMETER) && count == 0
    {
        return None;
    }

    // Extract the inner expression
    let expr: Node;
    if body.kind() == SyntaxKind::Block {
        let many = flags.intersects(LazyExpressionFlags::MULTI_STATEMENT);
        let statements = body.statements();
        let stmt = statements.last().unwrap_or_default();
        if stmt.kind() != SyntaxKind::ReturnStatement || !many && statements.len() != 1 {
            return None;
        }
        if many && for_each_return_statement(body, |other| other != stmt) {
            return None;
        }
        let return_expr = stmt.expression();
        if return_expr.is_nil() {
            return None;
        }
        expr = return_expr;
    } else {
        // Expression body (arrow function only)
        expr = body;
    }

    Some(ParsedLazyExpression {
        node,
        params: params.nodes(),
        body,
        expression: expr,
    })
}
