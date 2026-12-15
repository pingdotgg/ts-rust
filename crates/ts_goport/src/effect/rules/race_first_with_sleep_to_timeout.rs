// Go: internal/rules/race_first_with_sleep_to_timeout.go

use super::prelude::*;

pub static RACE_FIRST_WITH_SLEEP_TO_TIMEOUT: Rule = Rule {
    name: "raceFirstWithSleepToTimeout",
    default_severity: Severity::Suggestion,
    codes: &[377121],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        let sides = if ctx.tp.is_effect_api(step.callee(), member!("raceFirst")) {
            if step.args().len() != 1 {
                return;
            }
            let before = &step.flow().transformations()[..step.index() as usize];
            [
                is_timer(ctx.tp, before),
                is_timer_at(ctx.tp, step.args().at(0)),
            ]
        } else if ctx.tp.is_effect_api(step.callee(), member!("raceAllFirst")) {
            let both = skip_parentheses(step.flow().subject_node());
            if both.kind() != SyntaxKind::ArrayLiteralExpression || both.elements().len() != 2 {
                return;
            }
            [
                is_timer_at(ctx.tp, both.elements().at(0)),
                is_timer_at(ctx.tp, both.elements().at(1)),
            ]
        } else {
            return;
        };
        if sides[0] != sides[1] {
            ctx.report_node(step.callee(), diag::This_Effect_first_completion_race_has_exactly_one_sleep_or_delay_based_timer_arm_Effect_timeoutOrElse_expresses_the_timeout_and_fallback_directly_effect_raceFirstWithSleepToTimeout, &[]);
        }
    }),
};

fn is_timer_at(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let flow = tp.longest_piping_flow_at(node, true);
    flow.is_some_and(|flow| is_timer(tp, &flow.transformations()))
}

/// The steps wait and then only change the result.
fn is_timer(tp: &mut TypeParser<'_>, steps: &[Step]) -> bool {
    static CHANGES: [ExportMember; 4] = [
        ExportMember::new("flatMap"),
        ExportMember::new("andThen"),
        ExportMember::new("as"),
        ExportMember::new("map"),
    ];
    for (i, step) in steps.iter().enumerate() {
        let is_sleep = tp.is_effect_api(step.callee(), member!("sleep"));
        if is_sleep || tp.is_effect_api(step.callee(), member!("delay")) {
            let mut after = steps[i + 1..].iter();
            return (i == 0 || !is_sleep)
                && after.all(|step| tp.is_one_of_effect(step.callee(), &CHANGES));
        }
    }
    false
}
