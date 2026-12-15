// Go: internal/rules/catch_all_to_map_error.go

use super::catch_to_or_else_succeed::{catch_method_name, caught_with};
use super::prelude::*;

/// CatchAllToMapError suggests using Effect.mapError instead of Effect.catch +
/// Effect.fail when the catch handler only wraps the error.
pub static CATCH_ALL_TO_MAP_ERROR: Rule = Rule {
    name: "catchAllToMapError",
    default_severity: Severity::Suggestion,
    codes: &[377010],
    only: None,
    check: Check::Steps(|ctx, step| {
        if catch_all_to_map_error(ctx.tp, step).is_some() {
            let name = catch_method_name(step.callee());
            ctx.report_node(step.callee(), diag::Effect_mapError_expresses_the_same_error_type_transformation_more_directly_than_Effect_0_followed_by_Effect_fail_effect_catchAllToMapError, &[name]);
        }
    }),
};

/// The `Effect.fail(x)` that the handler returns, and `x`.
pub fn catch_all_to_map_error(tp: &mut TypeParser<'_>, step: Step) -> Option<(Node, Node)> {
    let call = caught_with(tp, step, LazyExpressionFlags::NONE);
    let argument = tp.argument_of(call, member!("fail"));
    argument.is_some().then_some((call, argument))
}
