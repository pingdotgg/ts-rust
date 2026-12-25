//! Port of Effect-TS/tsgo `internal/typeparser/returning_dispatch.go` and
//! `result_dispatch.go`: functions that only select what they return, with
//! `if`, `switch` or a conditional expression.

use crate::effect::typeparser::{NodeAt, TypeParser, member, unwrap_expression};
use crate::prelude::*;

/// One result, and the condition that selects it.
#[derive(Clone, Copy, Debug)]
pub struct DispatchBranch {
    /// The test, or the expression of the `switch`.
    pub subject: Node,
    /// The value of the `case`. Nil for a test.
    pub value: Node,
    /// `x` and `"A"` when the condition is `x._tag === "A"` or
    /// `Predicate.isTagged(x, "A")`.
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
    /// The text `A` when the condition is that `x._tag` is `"A"`.
    #[must_use]
    pub fn tag(&self) -> Option<&'static str> {
        let value = unwrap_expression(self.tag_value);
        is_string_literal(value).then(|| value.text())
    }
}

impl TypeParser<'_> {
    /// `with_type_parameters`: also for a generic function.
    // Go: typeparser/returning_dispatch.go ParseReturningDispatch,
    // ParseReturningDispatchAllowingTypeParameters
    pub fn parse_returning_dispatch(
        &mut self,
        node: Node,
        with_type_parameters: bool,
    ) -> Option<ReturningDispatch> {
        let node = unwrap_expression(node);
        if !matches!(
            node.kind(),
            SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
        ) || !with_type_parameters && !node.type_parameters().is_empty()
        {
            return None;
        }
        Some(ReturningDispatch {
            node,
            params: node.parameters(),
            body: node.body(),
            dispatch: self.parse_result_dispatch(node.body())?,
        })
    }

    // Go: typeparser/returning_dispatch.go ParseResultDispatch
    pub fn parse_result_dispatch(&mut self, node: Node) -> Option<ResultDispatch> {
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
        if !parsed || dispatch.branches.is_empty() {
            return None;
        }
        // After the syntax, as only `Predicate.isTagged` asks the checker.
        for branch in &mut dispatch.branches {
            (branch.tag_subject, branch.tag_value) = if branch.value.is_nil() {
                self.parse_tag_match(branch.subject)
            } else {
                match tagged(branch.subject) {
                    Node::NIL => (Node::NIL, Node::NIL),
                    subject => (subject, branch.value),
                }
            };
        }
        Some(dispatch)
    }

    /// `x` and `"A"` of the test `x._tag === "A"`, `Predicate.isTagged(x, "A")` or
    /// `Predicate.isTagged("A")(x)`. Nil for another test.
    // Go: typeparser/returning_dispatch.go ParseTagMatch
    pub fn parse_tag_match(&mut self, node: Node) -> (Node, Node) {
        let test = unwrap_expression(node);
        if test.kind() == SyntaxKind::BinaryExpression {
            return tag_equality(test);
        }
        let (callee, arguments) = plain_call(test);
        if arguments.len() == 2 && self.is_predicate_api(callee, member!("isTagged")) {
            return (
                unwrap_expression(arguments.at(0)),
                unwrap_expression(arguments.at(1)),
            );
        }
        if arguments.len() == 1 {
            let (function, tags) = plain_call(callee);
            if tags.len() == 1 && self.is_predicate_api(function, member!("isTagged")) {
                return (
                    unwrap_expression(arguments.at(0)),
                    unwrap_expression(tags.at(0)),
                );
            }
        }
        (Node::NIL, Node::NIL)
    }
}

/// Each `add` function returns false for syntax that is no dispatch.
impl ResultDispatch {
    fn add_branch(&mut self, subject: Node, value: Node, result: Node) {
        self.branches.push(DispatchBranch {
            subject,
            value,
            tag_subject: Node::NIL,
            tag_value: Node::NIL,
            result,
        });
    }

    fn add_test(&mut self, test: Node, result: Node) {
        self.add_branch(test, Node::NIL, result);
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
        for clause in node.case_block().clauses().nodes() {
            let result = only_return(&clause.statements());
            if result.is_nil() {
                return false;
            }
            if clause.kind() == SyntaxKind::DefaultClause {
                if self.fallback.is_some() {
                    return false;
                }
                self.fallback = result;
                continue;
            }
            self.add_branch(node.expression(), clause.expression(), result);
        }
        true
    }
}

// Go: typeparser/returning_dispatch.go parseTagEqualityMatch
fn tag_equality(test: Node) -> (Node, Node) {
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

/// The function and the arguments of a call without `?.` and `...`. Nil for
/// another node.
// Go: typeparser/returning_dispatch.go resultDispatchCall
fn plain_call(node: Node) -> (Node, NodeSlice) {
    let callee = unwrap_expression(node.expression());
    let arguments = node.arguments();
    let has_spread = |argument| unwrap_expression(argument).kind() == SyntaxKind::SpreadElement;
    if node.kind() != SyntaxKind::CallExpression
        || is_optional_chain(node)
        || callee.is_nil()
        || is_optional_chain(callee)
        || arguments.iter().any(has_spread)
    {
        return (Node::NIL, NodeSlice::NIL);
    }
    (callee, arguments)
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
