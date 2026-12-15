//! Port of Effect-TS/tsgo `internal/typeparser/returning_dispatch.go` and
//! `result_dispatch.go`: functions that only select what they return, with
//! `if`, `switch` or a conditional expression.

use crate::effect::typeparser::unwrap_expression;
use crate::prelude::*;

/// One result, and the condition that selects it.
#[derive(Clone, Copy, Debug)]
pub struct DispatchBranch {
    /// The test, or the expression of the `switch`.
    pub subject: Node,
    /// The value of the `case`. Nil for a test.
    pub value: Node,
    /// `x` and `"A"` when the condition is `x._tag === "A"`.
    pub tag_subject: Node,
    pub tag_value: Node,
    pub result: Node,
}

/// The branches in the order of the source, and the result when none of them
/// applies. Nil: there is none.
#[derive(Clone, Debug)]
pub struct ResultDispatch {
    pub node: Node,
    pub branches: Vec<DispatchBranch>,
    pub fallback: Node,
}

/// A function with a dispatch as its whole body.
#[derive(Clone, Debug)]
pub struct ReturningDispatch {
    pub node: Node,
    pub params: NodeSlice,
    pub body: Node,
    pub dispatch: ResultDispatch,
}

impl DispatchBranch {
    /// The text `A` when the condition is `x._tag === "A"`.
    #[must_use]
    pub fn tag(&self) -> Option<&'static str> {
        let value = unwrap_expression(self.tag_value);
        is_string_literal(value).then(|| value.text())
    }
}

// Go: typeparser/returning_dispatch.go ParseReturningDispatch
#[must_use]
pub fn parse_returning_dispatch(node: Node) -> Option<ReturningDispatch> {
    let node = unwrap_expression(node);
    if !matches!(
        node.kind(),
        SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
    ) || !node.type_parameters().is_empty()
    {
        return None;
    }
    Some(ReturningDispatch {
        node,
        params: node.parameters(),
        body: node.body(),
        dispatch: parse_result_dispatch(node.body())?,
    })
}

// Go: typeparser/returning_dispatch.go ParseResultDispatch
#[must_use]
pub fn parse_result_dispatch(node: Node) -> Option<ResultDispatch> {
    let mut dispatch = ResultDispatch {
        node,
        branches: Vec::new(),
        fallback: Node::NIL,
    };
    let body = unwrap_expression(node);
    let parsed = if body.kind() == SyntaxKind::Block {
        dispatch.add_statements(&body.statements())
    } else {
        dispatch.add_conditional(body)
    };
    (parsed && !dispatch.branches.is_empty()).then_some(dispatch)
}

/// Each `add` function returns false for syntax that is no dispatch.
impl ResultDispatch {
    fn add_test(&mut self, test: Node, result: Node) {
        let (tag_subject, tag_value) = parse_tag_match(test);
        self.branches.push(DispatchBranch {
            subject: test,
            value: Node::NIL,
            tag_subject,
            tag_value,
            result,
        });
    }

    /// `a ? x : b ? y : z`
    fn add_conditional(&mut self, node: Node) -> bool {
        let mut node = unwrap_expression(node);
        while node.kind() == SyntaxKind::ConditionalExpression {
            if unwrap_expression(node.when_true()).kind() == SyntaxKind::ConditionalExpression {
                return false;
            }
            self.add_test(node.condition(), node.when_true());
            self.fallback = node.when_false();
            node = unwrap_expression(node.when_false());
        }
        true
    }

    fn add_statements(&mut self, statements: &[Node]) -> bool {
        let Some((&last, before)) = statements.split_last() else {
            return false;
        };
        let mut tests = statements;
        match last.kind() {
            SyntaxKind::SwitchStatement if before.is_empty() => return self.add_switch(last),
            SyntaxKind::ReturnStatement if before.is_empty() => {
                return self.add_conditional(last.expression());
            }
            SyntaxKind::ReturnStatement => {
                self.fallback = last.expression();
                tests = before;
                if self.fallback.is_nil() {
                    return false;
                }
            }
            _ => {}
        }
        // `if`s one after the other. Only a single one can have an `else`.
        tests
            .iter()
            .all(|&statement| self.add_if(statement, before.is_empty()))
    }

    fn add_if(&mut self, mut node: Node, can_have_else: bool) -> bool {
        loop {
            let result = returned_by(node.then_statement());
            if node.kind() != SyntaxKind::IfStatement || result.is_nil() {
                return false;
            }
            self.add_test(node.expression(), result);
            node = node.else_statement();
            if node.is_nil() || !can_have_else {
                return node.is_nil();
            }
            if node.kind() != SyntaxKind::IfStatement {
                self.fallback = returned_by(node);
                return self.fallback.is_some();
            }
        }
    }

    fn add_switch(&mut self, node: Node) -> bool {
        let clauses = node.case_block().clauses().nodes();
        for (i, clause) in clauses.iter().enumerate() {
            let result = only_return(&clause.statements());
            if result.is_nil() {
                return false;
            }
            if clause.kind() == SyntaxKind::DefaultClause {
                self.fallback = result;
                if i != clauses.len() - 1 {
                    return false;
                }
                continue;
            }
            let (subject, value) = (node.expression(), clause.expression());
            let tag_subject = tagged(subject);
            self.branches.push(DispatchBranch {
                subject,
                value,
                tag_subject,
                tag_value: if tag_subject.is_some() {
                    value
                } else {
                    Node::NIL
                },
                result,
            });
        }
        true
    }
}

// Go: typeparser/returning_dispatch.go ParseTagMatch
/// `x` and `"A"` of the test `x._tag === "A"`. Nil for another test.
#[must_use]
pub fn parse_tag_match(node: Node) -> (Node, Node) {
    let test = unwrap_expression(node);
    if matches!(
        test.operator_token().kind(),
        SyntaxKind::EqualsEqualsToken | SyntaxKind::EqualsEqualsEqualsToken
    ) {
        for (object, value) in [(test.left(), test.right()), (test.right(), test.left())] {
            let subject = tagged(object);
            if subject.is_some() {
                return (subject, unwrap_expression(value));
            }
        }
    }
    (Node::NIL, Node::NIL)
}

/// The `x` of `x._tag`.
fn tagged(node: Node) -> Node {
    let node = unwrap_expression(node);
    if node.kind() == SyntaxKind::PropertyAccessExpression && node.name().text() == "_tag" {
        unwrap_expression(node.expression())
    } else {
        Node::NIL
    }
}

/// What `return x` or `{ return x }` gives.
fn returned_by(statement: Node) -> Node {
    match statement.kind() {
        SyntaxKind::ReturnStatement => statement.expression(),
        SyntaxKind::Block => only_return(&statement.statements()),
        _ => Node::NIL,
    }
}

fn only_return(statements: &[Node]) -> Node {
    match statements {
        [statement] if statement.kind() == SyntaxKind::ReturnStatement => statement.expression(),
        _ => Node::NIL,
    }
}
