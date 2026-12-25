// Go: internal/rules/flat_map_identity_to_flatten.go

use super::prelude::*;

/// FlatMapIdentityToFlatten suggests using Effect.flatten when an Effect.flatMap
/// callback only returns its parameter.
pub static FLAT_MAP_IDENTITY_TO_FLATTEN: Rule = Rule {
    name: "flatMapIdentityToFlatten",
    default_severity: Severity::Suggestion,
    codes: &[377151],
    only: None,
    check: Check::Steps(|ctx, step| {
        if flattens(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_flatten_expresses_this_unwrapping_more_directly_than_Effect_flatMap_with_an_identity_callback_effect_flatMapIdentityToFlatten, &[]);
        }
    }),
};

fn flattens(tp: &mut TypeParser<'_>, step: Step) -> bool {
    if !step.type_arguments().is_nil()
        || is_optional_chain(step.callee())
        || !tp.step_calls(step, 1, member!("flatMap"))
        || !is_identity(tp, step.args()[0])
    {
        return false;
    }
    let Some(outer) = tp.effect_type(step.input_type()) else {
        return false;
    };
    !outer
        .a
        .flags()
        .intersects(TypeFlags::ANY | TypeFlags::NEVER)
        && tp.is_effect_type(outer.a)
}

/// `callback` is the `identity` of Effect itself, or a function that returns its
/// parameter and says no types.
fn is_identity(tp: &mut TypeParser<'_>, callback: Node) -> bool {
    let callback = skip_parentheses(callback);
    if tp.is_direct_function_api(callback, member!("identity")) {
        return true;
    }
    let Some(lazy) = parse_lazy_expression(callback, LazyExpressionFlags::NONE) else {
        return false;
    };
    let &[parameter] = &lazy.params[..] else {
        return false;
    };
    if lazy.node.type_().is_some()
        || !is_plain_parameter(parameter)
        || parameter.type_().is_some()
        || parameter.question_token().is_some()
    {
        return false;
    }
    let symbol = tp.get_symbol_at_location(parameter.name());
    tp.refers_to(lazy.expression, symbol)
}
