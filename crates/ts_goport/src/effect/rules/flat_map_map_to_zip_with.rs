// Go: internal/rules/flat_map_map_to_zip_with.go

use super::prelude::*;

/// FlatMapMapToZipWith suggests using Effect.zipWith when an Effect.flatMap
/// callback maps another effect that does not need the parameter.
pub static FLAT_MAP_MAP_TO_ZIP_WITH: Rule = Rule {
    name: "flatMapMapToZipWith",
    default_severity: Severity::Suggestion,
    codes: &[377218],
    only: None,
    check: Check::Steps(|ctx, step| {
        if zips(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_zipWith_combines_these_two_independent_effects_directly_instead_of_Effect_flatMap_nesting_an_Effect_map_over_an_effect_that_does_not_use_the_outer_result_effect_flatMapMapToZipWith, &[]);
        }
    }),
};

fn zips(tp: &mut TypeParser<'_>, step: Step) -> Option<()> {
    if is_optional_chain(step.callee()) || !tp.step_calls(step, 1, member!("flatMap")) {
        return None;
    }
    let outer = parse_lazy_expression(step.args()[0], LazyExpressionFlags::TYPE_PARAMETERS)?;
    let &[parameter] = &outer.params[..] else {
        return None;
    };
    if !takes_one_value(parameter) {
        return None;
    }
    let returned = skip_parentheses(outer.expression);
    let flow = tp.longest_piping_flow_at(returned, false)?;
    let &last = flow.transformations().last()?;
    if is_optional_chain(last.callee()) || !tp.step_calls(last, 1, member!("map")) {
        return None;
    }
    let flags = LazyExpressionFlags::TYPE_PARAMETERS | LazyExpressionFlags::AT_MOST_ONE_PARAMETER;
    let mapper = parse_lazy_expression(last.args()[0], flags)?;
    if !mapper.params.iter().all(takes_one_value) {
        return None;
    }
    // Each name of the outer function is in the inner one, so the effect before
    // it can run without the outer one.
    let mut is_used = false;
    for (_, symbol) in outer.node.locals().iter() {
        for name in tp.references_to_symbol(returned, symbol) {
            if name.pos() < mapper.node.pos() || name.end() > mapper.node.end() {
                return None;
            }
            is_used = true;
        }
    }
    if !is_used || tp.uses_function_own_bindings(outer.node, returned) {
        return None;
    }
    // Only the outer value comes out: that is no combination of two.
    if parameter.name().kind() == SyntaxKind::Identifier {
        let symbol = tp.get_symbol_at_location(parameter.name());
        if tp.refers_to(mapper.expression, symbol) {
            return None;
        }
    }
    tp.strict_effect_type(step.input_type())?;
    tp.strict_effect_type(last.input_type())?;
    Some(())
}

/// The parameter is a name or a pattern, without `...` and without a default
/// value.
// Go: rules/flat_map_map_to_zip_with.go flatMapMapToZipWithPlainParameter
fn takes_one_value(parameter: Node) -> bool {
    parameter.name().is_some()
        && parameter.dot_dot_dot_token().is_nil()
        && parameter.initializer().is_nil()
}
