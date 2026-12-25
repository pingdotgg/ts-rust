// Go: internal/rules/missed_pipeable_opportunity.go

use super::prelude::*;
use std::ops::Range;

/// MissedPipeableOpportunity detects nested calls that can be a pipe.
pub static MISSED_PIPEABLE_OPPORTUNITY: Rule = Rule {
    name: "missedPipeableOpportunity",
    default_severity: Severity::Off,
    codes: &[377050],
    only: None,
    check: Check::File(|ctx| {
        let sf = ctx.source_file;
        for flow in ctx.tp.piping_flows(sf, false) {
            if let Some(steps) = pipeable_steps(ctx.tp, ctx.options, flow) {
                let subject = effect_before(flow, steps.start);
                let subject = if subject.is_some() {
                    get_source_text_of_node_from_source_file(sf, subject, false)
                } else {
                    String::new()
                };
                ctx.report_node(flow.node(), diag::This_nested_call_structure_has_a_pipeable_form_0_pipe_represents_the_same_call_sequence_in_pipe_style_and_may_be_easier_to_read_effect_missedPipeableOpportunity, &[subject.trim()]);
            }
        }
    }),
};

/// The first steps of the flow that can be the steps of a pipe, when enough of
/// them are nested calls now.
pub fn pipeable_steps(
    tp: &mut TypeParser<'_>,
    options: &ResolvedEffectPluginOptions<'_>,
    flow: PipingFlow,
) -> Option<Range<usize>> {
    let steps = flow.transformations();
    let needed = options.pipeable_min_arg_count();
    let result = steps.last()?.out_type();
    if (steps.len() as i64) < needed || tp.is_callable(result) {
        return None;
    }
    let mut start = 0;
    while start <= steps.len() {
        let first = (start..=steps.len()).find(|&i| {
            let t = if i == 0 {
                flow.subject_type()
            } else {
                steps[i - 1].out_type()
            };
            t.is_some() && tp.is_pipeable_type(t)
        })?;
        let mut end = first;
        let mut nested = 0;
        while end < steps.len()
            && steps[end].kind() != TransformationKind::CallWithOptionals
            && tp.is_safely_pipeable_callee(steps[end].callee())
        {
            nested += i64::from(steps[end].kind() == TransformationKind::Call);
            end += 1;
        }
        if nested >= needed {
            return Some(first..end);
        }
        start = end + 1;
    }
    None
}

/// The effect that goes into the step `index` of the flow. Nil when a later step
/// is no nested call.
pub fn effect_before(flow: PipingFlow, index: usize) -> Node {
    if index == 0 {
        return flow.subject_node();
    }
    let mut node = flow.node();
    for step in flow.transformations().iter().skip(index) {
        if !matches!(
            step.kind(),
            TransformationKind::Call | TransformationKind::CallWithOptionals
        ) {
            return Node::NIL;
        }
        node = node.arguments().at(0);
    }
    node
}
