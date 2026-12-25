//! Port of Effect-TS/tsgo `internal/fixables/missed_pipeable_opportunity.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::missed_pipeable_opportunity::{effect_before, pipeable_steps};
use std::ops::Range;

pub static MISSED_PIPEABLE_OPPORTUNITY_FIX: Fixable = Fixable {
    error_codes: &[377050],
    fix_ids: &["missedPipeableOpportunity_fix"],
    fix: Fix::File(|ctx| {
        for flow in ctx.tp.piping_flows(ctx.source_file, false) {
            let range = pipeable_steps(ctx.tp, ctx.options, flow);
            if let Some(range) = range.filter(|_| ctx.touches(flow.node())) {
                ctx.action("Convert to pipe style", &mut |tracker| {
                    let subject = effect_before(flow, range.start);
                    if subject.is_some() {
                        let new = pipe(tracker.node_factory(), flow, subject, &range);
                        tracker.replace_by_new(flow.node(), new);
                    }
                });
            }
        }
    }),
};

/// `subject.pipe(steps)` in the nested calls of the other steps.
fn pipe(f: &NodeFactory, flow: PipingFlow, subject: Node, range: &Range<usize>) -> Node {
    let steps = flow.transformations();
    let function = |step: Step| {
        let callee = f.deep_clone_node(step.callee());
        if step.args().is_empty() {
            return callee;
        }
        let arguments = step.args();
        let arguments = arguments.iter().map(|&node| f.deep_clone_node(node));
        call(f, callee, &arguments.collect::<Vec<_>>())
    };
    let piped = steps[range.clone()].iter().map(|&step| function(step));
    let piped: Vec<Node> = piped.collect();
    let mut new = call(f, access(f, f.deep_clone_node(subject), "pipe"), &piped);
    for &step in &steps[range.end..] {
        new = match step.kind() {
            TransformationKind::EffectFn | TransformationKind::EffectFnUntraced => continue,
            TransformationKind::Call => call(f, f.deep_clone_node(step.callee()), &[new]),
            TransformationKind::CallWithOptionals => {
                let others = step.args();
                let others = others.iter().map(|&node| f.deep_clone_node(node));
                let arguments: Vec<Node> = std::iter::once(new).chain(others).collect();
                call(f, f.deep_clone_node(step.callee()), &arguments)
            }
            _ => call(f, function(step), &[new]),
        };
    }
    new
}
