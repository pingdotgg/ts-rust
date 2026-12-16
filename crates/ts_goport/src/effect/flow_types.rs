//! PERF, not in Go: a job keeps the flow types of its file for the Effect rules.
//!
//! The rules ask for the type of each node again when the file is checked, and
//! Go keeps no flow type of a reference. In a large function each of these walks
//! through the flow graph is long.

use crate::prelude::*;
use goport_cell::store_only::StoreOnly;

/// The walks of `get_flow_type_of_reference_ex` that a job does not have to do
/// again, by reference. Only in a store, for a program with Effect rules.
pub type FlowTypes = StoreOnly<FxHashMap<Node, KeptWalk>>;

/// The question of a walk and its answer.
#[derive(Clone, Copy, Debug)]
pub struct KeptWalk {
    declared_type: TypeId,
    initial_type: TypeId,
    flow_container: Node,
    flow_type: TypeId,
    /// How many instantiations it took.
    instantiations: u32,
}

impl Checker {
    /// `flow_walk` for a reference with its own flow node. It keeps the answer
    /// when a second walk must give the same one: it has read only final values,
    /// it has reported nothing, and nothing runs around it that can decide it
    /// (a loop, an inference, a contextual type).
    // An `auto` type is not kept: its parts are the types of expressions, and
    // each check of an expression can make a new one.
    #[inline(never)]
    pub(crate) fn flow_walk_once(
        &mut self,
        reference: Node,
        declared_type: TypeId,
        initial_type: TypeId,
        flow_container: Node,
        flow_node: FlowNodeId,
        assignment: Option<FlowNodeId>,
    ) -> TypeId {
        let is_alone = self.flow_loop_stack.is_empty()
            && self.inference_context_infos.is_empty()
            && self.contextual_infos.iter().all(|info| info.is_cache)
            && self.instantiation_stack.is_empty()
            && declared_type != self.auto_type
            && declared_type != self.auto_array_type;
        let kept = self.job.flow_types.get();
        let kept = kept.and_then(|kept| kept.get(&reference)).copied();
        let kept = kept.filter(|kept| {
            is_alone
                && kept.declared_type == declared_type
                && kept.initial_type == initial_type
                && kept.flow_container == flow_container
        });
        // A debug build walks again and compares.
        if let Some(kept) = kept
            && !cfg!(debug_assertions)
        {
            self.add_instantiations(kept.instantiations);
            return kept.flow_type;
        }
        let state = |c: &Self| (c.unfinished_reads(), c.job.changes());
        let (before, count) = (state(self), self.total_instantiation_count);
        let flow_type = self.flow_walk(
            reference,
            declared_type,
            initial_type,
            flow_container,
            flow_node,
            assignment,
        );
        debug_assert!(
            kept.is_none_or(|kept| kept.flow_type == flow_type),
            "a kept flow type"
        );
        if is_alone
            && state(self) == before
            && let Some(flow_types) = self.job.flow_types.get_mut()
        {
            let kept = KeptWalk {
                declared_type,
                initial_type,
                flow_container,
                flow_type,
                instantiations: self.total_instantiation_count - count,
            };
            flow_types.insert(lasting(reference), kept);
        }
        flow_type
    }
}
