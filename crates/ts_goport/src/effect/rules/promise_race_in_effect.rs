// Go: internal/rules/promise_race_in_effect.go

use super::prelude::*;
use super::promise_all_in_effect::tuple_has_any_length;

/// PromiseRaceInEffect reports `Promise.race` and `Promise.any` of a list of any
/// length in Effect code: nothing stops the promises that lose.
pub static PROMISE_RACE_IN_EFFECT: Rule = Rule {
    name: "promiseRaceInEffect",
    default_severity: Severity::Off,
    codes: &[377212, 377213],
    only: None,
    check: Check::AllSteps(|ctx, step| {
        let Some(method) = promise_race_of_list(ctx.tp, step) else {
            return;
        };
        let is_v4 = ctx.tp.supported_effect_version() == EffectMajorVersion::V4;
        let replacement = match method {
            "any" => "raceAll",
            _ if is_v4 => "raceAllFirst",
            // `raceFirst` has no form for a list.
            _ => {
                ctx.report_node(step.callee(), diag::This_Effect_code_races_promises_with_Promise_race_the_losing_promises_keep_running_and_are_not_interrupted_effect_promiseRaceInEffect, &[]);
                return;
            }
        };
        ctx.report_node(step.callee(), diag::This_Effect_code_races_promises_with_Promise_0_the_losing_promises_keep_running_and_are_not_interrupted_Use_Effect_1_over_Effect_values_instead_effect_promiseRaceInEffect, &[method, replacement]);
    }),
};

/// The name of the function when `step` is `Promise.race` or `Promise.any` in
/// Effect code, for a list that can have any length.
fn promise_race_of_list(tp: &mut TypeParser<'_>, step: Step) -> Option<&'static str> {
    let callee = step.callee();
    let in_effect = EffectContextFlags::IN_EFFECT;
    if !step.args().is_empty() || !tp.get_effect_context_flags(callee).intersects(in_effect) {
        return None;
    }
    let method = ["race", "any"]
        .into_iter()
        .find(|method| tp.is_global_member(callee, "Promise", method))?;
    is_list_of_any_length(tp, step.input_type()).then_some(method)
}

/// Each member of the union is an array, or a tuple with a part such as
/// `...string[]`. For a type variable its constraint counts.
// Go: rules/promise_race_in_effect.go promiseRaceInEffectIsVariableLengthList
fn is_list_of_any_length(tp: &mut TypeParser<'_>, t: TypeId) -> bool {
    all_constraint_members(tp, t, &mut |tp, member| {
        all_constraint_members(tp, member, &mut |tp, t| {
            !t.flags().intersects(TypeFlags::INSTANTIABLE)
                && (tp.checker.get_element_type_of_array_type(t).is_some()
                    || tp.checker.is_tuple_type(t) && tuple_has_any_length(t))
        })
    })
}

/// `t` or its constraint has members, and `test` holds for all of them.
// Go: rules/promise_race_in_effect.go promiseRaceInEffectConstraintMembers
fn all_constraint_members(
    tp: &mut TypeParser<'_>,
    mut t: TypeId,
    test: &mut dyn FnMut(&mut TypeParser<'_>, TypeId) -> bool,
) -> bool {
    if t.is_some() && t.flags().intersects(TypeFlags::INSTANTIABLE) {
        t = tp.checker.get_base_constraint_of_type(t);
    }
    let members = tp.unroll_union_members(t);
    !members.is_empty() && members.into_iter().all(|member| test(tp, member))
}
