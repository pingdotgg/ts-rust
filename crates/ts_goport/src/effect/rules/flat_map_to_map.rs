// Go: internal/rules/flat_map_to_map.go

use super::prelude::*;

/// FlatMapToMap suggests using Effect.map when an Effect.flatMap callback only
/// wraps its result with Effect.succeed.
pub static FLAT_MAP_TO_MAP: Rule = Rule {
    name: "flatMapToMap",
    default_severity: Severity::Suggestion,
    codes: &[377100],
    only: None,
    check: Check::Steps(|ctx, step| {
        if flat_map_to_map(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_map_expresses_this_success_value_transformation_more_directly_than_Effect_flatMap_followed_by_Effect_succeed_effect_flatMapToMap, &[]);
        }
    }),
};

pub fn flat_map_to_map(tp: &mut TypeParser<'_>, step: Step) -> Option<Renamed> {
    let &callback = step.args().first()?;
    if !tp.is_effect_api(step.callee(), member!("flatMap")) {
        return None;
    }
    let call = lazy_expression(callback, LazyExpressionFlags::NONE);
    if call.arguments().len() != 1 {
        return None;
    }
    let argument = tp.argument_of(call, member!("succeed"));
    argument.is_some().then_some(Renamed {
        method: "map",
        parts: [(call, argument), Default::default()],
    })
}
