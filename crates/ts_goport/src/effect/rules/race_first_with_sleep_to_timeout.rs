//! Port of Effect-TS/tsgo `internal/rules/race_first_with_sleep_to_timeout.go`.

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

/// RaceFirstWithSleepToTimeout suggests timeoutOrElse when one side of an
/// Effect first-completion race is a hand-rolled timer arm.
// Go: rules/race_first_with_sleep_to_timeout.go RaceFirstWithSleepToTimeout
pub static RACE_FIRST_WITH_SLEEP_TO_TIMEOUT: Rule = Rule {
    name: "raceFirstWithSleepToTimeout",
    default_severity: Severity::Suggestion,
    codes: &[377121],
    run: run_race_first_with_sleep_to_timeout,
};

fn run_race_first_with_sleep_to_timeout(ctx: &mut RuleContext<'_, '_>) -> Vec<Diagnostic> {
    let matches = analyze_race_first_with_sleep_to_timeout(ctx.tp, ctx.source_file);
    let mut diagnostics = Vec::with_capacity(matches.len());
    for m in &matches {
        diagnostics.push(ctx.new_diagnostic(
            m.source_file,
            m.location,
            diag::This_Effect_first_completion_race_has_exactly_one_sleep_or_delay_based_timer_arm_Effect_timeoutOrElse_expresses_the_timeout_and_fallback_directly_effect_raceFirstWithSleepToTimeout,
            Vec::new(),
            vec![],
        ));
    }
    diagnostics
}

// Go: rules/race_first_with_sleep_to_timeout.go RaceFirstWithSleepToTimeoutMatch
#[derive(Clone, Debug)]
pub struct RaceFirstWithSleepToTimeoutMatch {
    pub source_file: Node,
    pub location: TextRange,
}

/// AnalyzeRaceFirstWithSleepToTimeout finds Effect.raceFirst calls, and
/// two-element literal Effect.raceAllFirst calls, with exactly one timer arm.
// PORT: Go also returns nil for a nil `tp` or checker; the port has neither.
// Go: rules/race_first_with_sleep_to_timeout.go AnalyzeRaceFirstWithSleepToTimeout
pub fn analyze_race_first_with_sleep_to_timeout(
    tp: &mut TypeParser<'_>,
    sf: Node,
) -> Vec<RaceFirstWithSleepToTimeoutMatch> {
    if sf.is_nil() || tp.supported_effect_version() != EffectMajorVersion::V4 {
        return Vec::new();
    }

    let mut matches: Vec<RaceFirstWithSleepToTimeoutMatch> = Vec::new();
    let flows = tp.piping_flows(sf, true);
    for flow in flows {
        for i in 0..flow.transformations().len() {
            let transformation = flow.transformations()[i];
            if transformation.callee().is_nil() {
                continue;
            }

            let left;
            let right;
            if tp
                .is_node_reference_to_effect_module_api(transformation.callee(), member!("raceFirst"))
            {
                // An onWinner option has observable behavior that timeoutOrElse
                // cannot carry over, so only match the two-arm form.
                if transformation.args().len() != 1 {
                    continue;
                }
                left = Some(flow.copy_prefix(&tp.checker.heap, i));
                right = tp.longest_piping_flow_at(transformation.args()[0], true);
            } else if tp.is_node_reference_to_effect_module_api(
                transformation.callee(),
                member!("raceAllFirst"),
            ) {
                if flow.subject_node().is_nil() {
                    continue;
                }
                let array = skip_parentheses(flow.subject_node());
                if array.is_nil()
                    || array.kind() != SyntaxKind::ArrayLiteralExpression
                    || array.elements().len() != 2
                {
                    continue;
                }
                left = tp.longest_piping_flow_at(array.elements().get(0), true);
                right = tp.longest_piping_flow_at(array.elements().get(1), true);
            } else {
                continue;
            }

            if is_race_first_timer_flow(tp, left)
                == is_race_first_timer_flow(tp, right)
            {
                continue;
            }
            matches.push(RaceFirstWithSleepToTimeoutMatch {
                source_file: sf,
                location: get_error_range_for_node(sf, transformation.callee()),
            });
        }
    }
    matches
}

// Go: rules/race_first_with_sleep_to_timeout.go isRaceFirstTimerFlow
fn is_race_first_timer_flow(tp: &mut TypeParser<'_>, flow: Option<PartialPipingFlow>) -> bool {
    let Some(flow) = flow else {
        return false;
    };
    if flow.transformations().is_empty() {
        return false;
    }

    for i in 0..flow.transformations().len() {
        let transformation = flow.transformations()[i];
        if transformation.callee().is_nil() {
            continue;
        }
        if tp.is_node_reference_to_effect_module_api(transformation.callee(), member!("sleep")) {
            return i == 0 && timer_trailing_transformations(tp, &flow.transformations()[i + 1..]);
        }
        if tp.is_node_reference_to_effect_module_api(transformation.callee(), member!("delay")) {
            return timer_trailing_transformations(tp, &flow.transformations()[i + 1..]);
        }
    }
    false
}

// Go: rules/race_first_with_sleep_to_timeout.go timerTrailingTransformations
fn timer_trailing_transformations(
    tp: &mut TypeParser<'_>,
    transformations: &[PipingFlowTransformation],
) -> bool {
    for t in transformations {
        let callee = t.callee();
        if callee.is_nil()
            || !tp.is_node_reference_to_effect_module_api(callee, member!("flatMap"))
                && !tp.is_node_reference_to_effect_module_api(callee, member!("andThen"))
                && !tp.is_node_reference_to_effect_module_api(callee, member!("as"))
                && !tp.is_node_reference_to_effect_module_api(callee, member!("map"))
        {
            return false;
        }
    }
    true
}
