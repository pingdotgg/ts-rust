//! Port of Effect-TS/tsgo `internal/fixables/prefer_succeed_some_or_none.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::prefer_succeed_some_or_none::prefer_succeed_some_or_none;

pub static PREFER_SUCCEED_SOME_OR_NONE_FIX: Fixable = Fixable {
    error_codes: &[377117],
    fix_ids: &["preferSucceedSomeOrNone_fix"],
    fix: Fix::Steps(|ctx, step| {
        let Some(m) = prefer_succeed_some_or_none(ctx.tp, step) else {
            return;
        };
        let can_fix = matches!(
            step.kind(),
            TransformationKind::Call | TransformationKind::Pipe | TransformationKind::Pipeable
        );
        if !can_fix || m.value.is_nil() && m.method == "succeedSome" {
            return;
        }
        ctx.change_step(step, m.method, &mut |tracker| {
            let mut new = tracker.effect_method(module_of(step.callee()), m.method);
            let f = tracker.node_factory();
            if m.value.is_some() {
                let mut types = NodeList::NIL;
                if !m.type_arguments.nodes().is_empty() {
                    let nodes = m.type_arguments.nodes().iter();
                    let nodes: Vec<Node> = nodes.map(|node| f.deep_clone_node(node)).collect();
                    types = f.new_node_list(&nodes);
                }
                let value = f.new_node_list(&[f.deep_clone_node(m.value)]);
                new = f.new_call_expression(new, Node::NIL, types, value, NodeFlags::NONE);
            }
            let count = step.index() as usize + 1;
            tracker.replace_piping_flow_prefix(ctx.source_file, step.flow(), count, new);
        });
    }),
};
