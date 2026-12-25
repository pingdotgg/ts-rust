// Go: internal/rules/effect_in_failure.go, promise_in_effect_success.go

use super::prelude::*;

/// PromiseInEffectSuccess reports Effect values that silently contain promises.
pub static PROMISE_IN_EFFECT_SUCCESS: Rule = Rule {
    name: "promiseInEffectSuccess",
    default_severity: Severity::Warning,
    codes: &[377108],
    only: None,
    check: Check::Innermost {
        // The class that a class extends is a value.
        skips: |node| {
            is_type_node(node) && !is_expression_with_type_arguments_in_class_extends_clause(node)
        },
        ends: |node| is_function_like(node) || is_type_node(node),
        check: |ctx, node| {
            if !is_expression(node)
                || is_type_node(node)
                || is_declaration_name(node)
                || type_equivalent_node(node).is_some()
                || !ctx.tp.node_could_be_strict_effect(node)
            {
                return false;
            }
            let mut t = TypeId::NIL;
            if node.kind() == SyntaxKind::CallExpression {
                t = ctx.tp.type_of_call(node);
            }
            if t.is_nil() {
                t = ctx.tp.get_type_at_location(node);
            }
            let is_lost = gives_promise(ctx.tp, t)
                && !is_promise_declared_around(ctx.tp, node)
                && !has_promise_type_argument(ctx.tp, node)
                && !(node.kind() == SyntaxKind::CallExpression
                    && ctx.tp.is_effect_api(node.expression(), member!("sync")));
            if is_lost {
                ctx.report_node(node, diag::The_Effect_success_channel_contains_a_Promise_that_is_not_awaited_Use_Effect_promise_or_Effect_tryPromise_to_represent_async_work_effect_promiseInEffectSuccess, &[]);
            }
            is_lost
        },
    },
};

pub static EFFECT_IN_FAILURE: Rule = Rule {
    name: "effectInFailure",
    default_severity: Severity::Warning,
    codes: &[377054],
    only: None,
    check: Check::Innermost {
        skips: |_| false,
        ends: |_| false,
        check: |ctx, node| {
            if type_equivalent_node(node).is_some() || !ctx.tp.node_could_be_strict_effect(node) {
                return false;
            }
            let t = ctx.tp.get_type_at_location(node);
            let Some(effect) = ctx.tp.strict_effect_type(t) else {
                return false;
            };
            let failure = ctx.tp.first_effect_of(effect.e);
            if failure.is_some() {
                let text = ctx.tp.checker.type_to_string_exported(failure);
                ctx.report_node(node, diag::The_error_channel_contains_an_Effect_0_Putting_Effect_computations_in_the_failure_channel_is_not_intended_keep_only_failure_types_there_effect_effectInFailure, &[&text]);
            }
            failure.is_some()
        },
    },
};

/// `t` is an Effect that succeeds with a promise.
fn gives_promise(tp: &mut TypeParser<'_>, t: TypeId) -> bool {
    let Some(effect) = tp.strict_effect_type(t) else {
        return false;
    };
    let mut members = tp.unroll_union_members(effect.a).into_iter();
    members.any(|member| tp.is_of_kind(member, EffectKind::Promise))
}

fn is_promise_type(tp: &mut TypeParser<'_>, annotation: Node) -> bool {
    let t = tp.get_type_at_location(annotation);
    gives_promise(tp, t)
}

/// A type that somebody wrote around `node` has the promise.
fn is_promise_declared_around(tp: &mut TypeParser<'_>, mut node: Node) -> bool {
    while node.is_some() {
        match node.kind() {
            SyntaxKind::VariableDeclaration
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::Parameter => return is_promise_type(tp, node.type_()),
            SyntaxKind::AsExpression | SyntaxKind::SatisfiesExpression => {
                if is_promise_type(tp, node.type_()) {
                    return true;
                }
            }
            SyntaxKind::ArrowFunction if node.body().kind() != SyntaxKind::Block => {
                return is_promise_declared_for_result(tp, node);
            }
            SyntaxKind::ArrowFunction
            | SyntaxKind::FunctionExpression
            | SyntaxKind::FunctionDeclaration
            | SyntaxKind::MethodDeclaration => return false,
            SyntaxKind::ReturnStatement => {
                let function = get_containing_function(node);
                return function.is_some() && is_promise_declared_for_result(tp, function);
            }
            _ => {}
        }
        node = node.parent();
    }
    false
}

/// The return type of the function, or the type of the variable that the
/// function is the value of, has the promise.
fn is_promise_declared_for_result(tp: &mut TypeParser<'_>, function: Node) -> bool {
    if is_promise_type(tp, function.type_()) {
        return true;
    }
    let mut parent = function.parent();
    while parent.kind() == SyntaxKind::ParenthesizedExpression {
        parent = parent.parent();
    }
    let t = tp.get_type_at_location(parent.type_());
    tp.member_returns(t, &mut |tp, returned| gives_promise(tp, returned))
}

/// `Effect.succeed<Promise<A>>(..)`: the code says that it wants the promise.
fn has_promise_type_argument(tp: &mut TypeParser<'_>, node: Node) -> bool {
    static MAKERS: [ExportMember; 4] = [
        ExportMember::new("succeed"),
        ExportMember::new("as"),
        ExportMember::new("map"),
        ExportMember::new("zipWith"),
    ];
    let Some(flow) = tp.longest_piping_flow_at(node, true) else {
        return false;
    };
    let steps = flow.transformations();
    let Some(last) = steps.last() else {
        return false;
    };
    let is_pipe = matches!(
        last.kind(),
        TransformationKind::Pipe | TransformationKind::Pipeable
    );
    let first = if is_pipe { 0 } else { steps.len() - 1 };
    steps[first..].iter().any(|step| {
        let mut callee = skip_parentheses(step.callee());
        if callee.kind() == SyntaxKind::CallExpression {
            callee = callee.expression();
        }
        step.has_type_arguments() && tp.is_one_of_effect(callee, &MAKERS)
    })
}
