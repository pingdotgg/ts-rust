// Go: internal/rules/suspend_fail_to_fail_sync.go

use super::prelude::*;

/// SuspendFailToFailSync suggests using Effect.failSync, or Effect.dieSync before
/// Effect 4, instead of Effect.suspend with a function that only fails.
pub static SUSPEND_FAIL_TO_FAIL_SYNC: Rule = Rule {
    name: "suspendFailToFailSync",
    default_severity: Severity::Suggestion,
    codes: &[377163],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some(names) = suspended_failure(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_0_builds_this_1_lazily_directly_instead_of_wrapping_Effect_2_in_Effect_suspend_effect_suspendFailToFailSync, &names);
        }
    }),
};

/// The function that does both, what it makes, and the function in the `suspend`.
fn suspended_failure(tp: &mut TypeParser<'_>, suspend: Step) -> Option<[&'static str; 3]> {
    let last = last_step_in_thunk(tp, suspend, member!("suspend"))?;
    if tp.step_calls(last, 0, member!("fail")) {
        return Some(["failSync", "error", "fail"]);
    }
    let has_die_sync = tp.supported_effect_version() != EffectMajorVersion::V4;
    (has_die_sync && tp.step_calls(last, 0, member!("die"))).then_some(["dieSync", "defect", "die"])
}

/// `step` is `Effect.member(() => x)`: the last step of the flow that `x` is.
/// None when `() => x` has a return type, which can be wider than the type of `x`.
pub fn last_step_in_thunk(
    tp: &mut TypeParser<'_>,
    step: Step,
    member: &ExportMember,
) -> Option<Step> {
    // A function is never the result of a step, so it is the start of a flow.
    if step.index() != 0 || step.has_type_arguments() {
        return None;
    }
    let thunk = parse_lazy_expression(step.flow().subject_node(), LazyExpressionFlags::THUNK)?;
    if !tp.step_calls(step, 0, member) || thunk.node.type_().is_some() {
        return None;
    }
    let flow = tp.longest_piping_flow_at(thunk.expression, true)?;
    flow.transformations().last().copied()
}
