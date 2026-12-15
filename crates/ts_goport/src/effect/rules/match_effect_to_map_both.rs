// Go: internal/rules/match_effect_to_map_both.go

use super::match_effect_to_match::handler_values;
use super::prelude::*;

/// MatchEffectToMapBoth suggests using Effect.mapBoth when the handlers of an
/// Effect.matchEffect only return Effect.fail and Effect.succeed.
pub static MATCH_EFFECT_TO_MAP_BOTH: Rule = Rule {
    name: "matchEffectToMapBoth",
    default_severity: Severity::Suggestion,
    codes: &[377126],
    only: None,
    check: Check::Steps(|ctx, step| {
        if match_effect_to_map_both(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_mapBoth_expresses_these_failure_and_success_transformations_more_directly_than_Effect_matchEffect_effect_matchEffectToMapBoth, &[]);
        }
    }),
};

pub fn match_effect_to_map_both(tp: &mut TypeParser<'_>, step: Step) -> Option<Renamed> {
    if !tp.step_calls(step, 1, member!("matchEffect")) {
        return None;
    }
    let parts = handler_values(tp, step, [member!("fail"), member!("succeed")])?;
    let method = "mapBoth";
    Some(Renamed { method, parts })
}
