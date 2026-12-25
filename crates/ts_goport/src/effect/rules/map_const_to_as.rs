// Go: internal/rules/map_const_to_as.go

use super::effect_succeed_with_void::is_void_expression;
use super::prelude::*;

/// MapConstToAs suggests using Effect.as when an Effect.map callback ignores its
/// input and returns a constant.
pub static MAP_CONST_TO_AS: Rule = Rule {
    name: "mapConstToAs",
    default_severity: Severity::Suggestion,
    codes: &[377152],
    only: None,
    check: Check::Steps(|ctx, step| {
        if maps_to_constant(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_as_expresses_replacing_the_success_value_with_a_constant_directly_effect_mapConstToAs, &[]);
        }
    }),
};

fn maps_to_constant(tp: &mut TypeParser<'_>, step: Step) -> bool {
    let &[mapper] = &step.args()[..] else {
        return false;
    };
    let flags = LazyExpressionFlags::AT_MOST_ONE_PARAMETER;
    let Some(lazy) = parse_lazy_expression(mapper, flags) else {
        return false;
    };
    let value = skip_parentheses(lazy.expression);
    !step.has_type_arguments()
        && lazy.node.type_().is_nil()
        && can_ignore_parameters(&lazy.params)
        && !is_void_expression(value)
        && tp.is_effect_api(step.callee(), member!("map"))
        && tp.is_expression_value_stable_at_location(value, step.callee())
}
