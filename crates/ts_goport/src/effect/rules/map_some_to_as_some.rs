// Go: internal/rules/map_some_to_as_some.go

use super::prelude::*;

/// MapSomeToAsSome suggests using Effect.asSome instead of Effect.map with
/// Option.some.
pub static MAP_SOME_TO_AS_SOME: Rule = Rule {
    name: "mapSomeToAsSome",
    default_severity: Severity::Suggestion,
    codes: &[377114],
    only: None,
    check: Check::Steps(|ctx, step| {
        if map_some_to_as_some(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::Effect_asSome_expresses_wrapping_the_success_value_in_Option_some_directly_effect_mapSomeToAsSome, &[]);
        }
    }),
};

pub fn map_some_to_as_some(tp: &mut TypeParser<'_>, step: Step) -> Option<Replaced> {
    if !tp.step_calls(step, 1, member!("map")) || step.has_type_arguments() {
        return None;
    }
    let (mapper, type_arguments, parameter) = tp.unwrap_identity_forwarder(step.args()[0]);
    let plain = type_arguments.nodes().is_empty()
        && parameter.question_token().is_nil()
        && parameter.type_().is_nil();
    (plain && tp.is_option_api(mapper, member!("some"))).then_some(Replaced {
        method: "asSome",
        arguments: Default::default(),
    })
}
