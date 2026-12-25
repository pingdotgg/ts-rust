// Go: internal/rules/for_loop_push_to_for_each.go

use super::prelude::*;

/// ForLoopPushToForEach suggests using Effect.forEach instead of a loop that only
/// puts the result of an Effect for each value into a list.
// PORT: Go looks at all flows of the file. A loop has one call that can be the
// flow, so nothing asks for the other ones.
pub static FOR_LOOP_PUSH_TO_FOR_EACH: Rule = Rule {
    name: "forLoopPushToForEach",
    default_severity: Severity::Off,
    codes: &[377170],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ForOfStatement], |ctx, node| {
        if only_pushes_results(ctx.tp, node) {
            ctx.report_node(node, diag::Effect_forEach_expresses_this_for_of_loop_that_pushes_yielded_results_into_an_accumulator_more_directly_and_makes_ordering_and_concurrency_explicit_effect_forLoopPushToForEach, &[]);
        }
    }),
};

/// `loop_` is `for (const x of values) list.push(yield* f(x))` after
/// `const list = []`.
fn only_pushes_results(tp: &mut TypeParser<'_>, loop_: Node) -> bool {
    let mut body = loop_.statement();
    if body.kind() == SyntaxKind::Block && body.statements().len() == 1 {
        body = body.statements().at(0);
    }
    if body.kind() != SyntaxKind::ExpressionStatement {
        return false;
    }
    let Some((list, yielded)) = pushed_result(tp, body.expression()) else {
        return false;
    };
    let variables = loop_.initializer();
    if loop_.await_modifier().is_some()
        || variables.kind() != SyntaxKind::VariableDeclarationList
        || !is_var_const(variables)
    {
        return false;
    }
    let &[variable] = &variables.declarations().nodes()[..] else {
        return false;
    };
    let Some((name, between)) = empty_list_before(loop_, list.text()) else {
        return false;
    };
    if variable.initializer().is_some() || !tp.can_yield_effect(loop_) {
        return false;
    }
    let symbol = tp.get_symbol_at_location(name);
    if symbol.is_nil() || tp.get_symbol_at_location(list) != symbol {
        return false;
    }
    let others = [loop_.expression(), variable.name(), yielded];
    let mut others = others.iter().chain(&between);
    !others.any(|&node| tp.mentions(node, symbol)) && tp.is_effect_expression(yielded)
}

/// `call` is `list.push(yield* yielded)` for an array: `list` and `yielded`.
fn pushed_result(tp: &mut TypeParser<'_>, call: Node) -> Option<(Node, Node)> {
    if call.kind() != SyntaxKind::CallExpression || is_optional_chain(call) {
        return None;
    }
    let flow = tp.longest_piping_flow_at(call, false)?;
    let subject = flow.subject_node();
    let &[step] = &flow.transformations()[..] else {
        return None;
    };
    // In `pipe(x, list.push)` the function has no `this`.
    let push = step.callee();
    let list = module_of(push);
    let found = subject.kind() == SyntaxKind::YieldExpression
        && subject.asterisk_token().is_some()
        && subject.expression().is_some()
        && step.kind() == TransformationKind::Call
        && step.args().is_empty()
        && method_of(push).text() == "push"
        && list.kind() == SyntaxKind::Identifier
        && tp.is_native_array_method(push, "push");
    found.then(|| (list, subject.expression()))
}

/// The name in `const name = []` before `loop_`, and the declarations between the
/// two. Another statement cannot be between them.
// Go: rules/for_loop_push_to_for_each.go forLoopPushToForEachAccumulator
fn empty_list_before(loop_: Node, name: &str) -> Option<(Node, Vec<Node>)> {
    if loop_.parent().kind() != SyntaxKind::Block {
        return None;
    }
    let statements = loop_.parent().statements();
    let end = statements.iter().position(|statement| statement == loop_)?;
    for (start, statement) in statements[..end].iter().enumerate().rev() {
        if statement.kind() != SyntaxKind::VariableStatement {
            return None;
        }
        let list = statement.declaration_list();
        let declarations = list.declarations().nodes();
        let is_name = |node: Node| node.kind() == SyntaxKind::Identifier && node.text() == name;
        if !declarations.iter().any(|node| is_name(node.name())) {
            continue;
        }
        let &[declaration] = &declarations[..] else {
            return None;
        };
        let value = declaration.initializer();
        let is_empty = is_var_const(list)
            && value.kind() == SyntaxKind::ArrayLiteralExpression
            && value.elements().is_empty();
        return is_empty.then(|| (declaration.name(), statements[start + 1..end].to_vec()));
    }
    None
}
