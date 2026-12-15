// Go: internal/rules/catch_die_to_or_die.go

use super::prelude::*;

/// CatchDieToOrDie suggests using Effect.orDie when a catch handler only gives
/// the failure to Effect.die.
pub static CATCH_DIE_TO_OR_DIE: Rule = Rule {
    name: "catchDieToOrDie",
    default_severity: Severity::Suggestion,
    codes: &[377115],
    only: None,
    check: Check::Steps(|ctx, step| {
        if catch_die_to_or_die(ctx.tp, step).is_some() {
            let old = catch_all_member(ctx.tp).name;
            ctx.report_node(step.callee(), diag::Effect_orDie_expresses_escalating_every_typed_failure_into_a_defect_more_directly_than_Effect_0_with_an_identity_forwarding_Effect_die_handler_effect_catchDieToOrDie, &[old]);
        }
    }),
};

pub fn catch_die_to_or_die(tp: &mut TypeParser<'_>, step: Step) -> Option<Replaced> {
    let catch = catch_all_member(tp);
    if !tp.step_calls(step, 1, catch) {
        return None;
    }
    let handler = tp.unwrap_identity_forwarder(step.args()[0]).0;
    if !tp.is_effect_api(handler, member!("die")) {
        return None;
    }
    let failure = tp.strict_effect_type(step.input_type())?.e;
    (failure.is_some() && !failure.flags().intersects(TypeFlags::NEVER)).then_some(Replaced {
        method: "orDie",
        arguments: Default::default(),
    })
}

/// The function that handles each failure.
fn catch_all_member(tp: &mut TypeParser<'_>) -> &'static ExportMember {
    if tp.supported_effect_version() == EffectMajorVersion::V4 {
        member!("catch")
    } else {
        member!("catchAll")
    }
}
