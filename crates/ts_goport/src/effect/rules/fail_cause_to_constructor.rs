// Go: internal/rules/fail_cause_to_constructor.go

use super::prelude::*;
use super::suspend_fail_to_fail_sync::last_step_in_thunk;

/// FailCauseToConstructor suggests using Effect.fail or Effect.die instead of
/// Effect.failCause with a Cause.fail or a Cause.die, and the same for the form
/// with a function.
pub static FAIL_CAUSE_TO_CONSTRUCTOR: Rule = Rule {
    name: "failCauseToConstructor",
    default_severity: Severity::Suggestion,
    codes: &[377155],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some(names) = failure_of_one_cause(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_0_expresses_this_failure_directly_instead_of_wrapping_Cause_2_in_Effect_1_effect_failCauseToConstructor, &names);
        }
    }),
};

/// The function that does both, the function that `step` calls, and the one that
/// makes the cause.
fn failure_of_one_cause(tp: &mut TypeParser<'_>, step: Step) -> Option<[&'static str; 3]> {
    if let Some(before) = (step.index() as usize).checked_sub(1) {
        if step.has_type_arguments() || !tp.step_calls(step, 0, member!("failCause")) {
            return None;
        }
        let name = cause_made_by(tp, step.flow().transformations()[before])?;
        return Some([name, "failCause", name]);
    }
    let last = last_step_in_thunk(tp, step, member!("failCauseSync"))?;
    let name = cause_made_by(tp, last)?;
    let replacement = match name {
        "fail" => "failSync",
        // Effect 4 has no `dieSync`.
        _ if tp.supported_effect_version() == EffectMajorVersion::V4 => return None,
        _ => "dieSync",
    };
    Some([replacement, "failCauseSync", name])
}

/// `fail` for the step `Cause.fail`, `die` for `Cause.die`.
fn cause_made_by(tp: &mut TypeParser<'_>, step: Step) -> Option<&'static str> {
    if !step.args().is_empty() {
        return None;
    }
    if tp.is_cause_api(step.callee(), member!("fail")) {
        return Some("fail");
    }
    tp.is_cause_api(step.callee(), member!("die"))
        .then_some("die")
}
