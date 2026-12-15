//! Go `ast/flow.go`: the nodes of the control flow graph.
//!
//! A flow node has only the words that its kind uses:
//!
//! | kind                                  | bytes | 4                | 8          | 12           | 16         |
//! |---------------------------------------|-------|------------------|------------|--------------|------------|
//! | unreachable, start                    | 8     | node             |            |              |            |
//! | branch label, loop label              | 8     | antecedents      |            |              |            |
//! | assignment, condition, call, mutation | 16    | node             | antecedent | notes        |            |
//! | switch clause                         | 24    | switch statement | antecedent | clause start | clause end |
//! | reduce label                          | 16    | target           | antecedent | antecedents  |            |
//!
//! As in Go, a field that the kind does not have reads as nil.
//!
//! PERF: Go's checker has maps from a flow node to what it found out about
//! it. Here a checker sets its own bit (`checker_bit`) in the flow node,
//! which a walk reads anyway. A bit only saves work: it can get lost when
//! two threads write the same flow node.

use crate::ast::Node;
use crate::flags::FlowFlags;
use goport_cell::heap::{Bump, owner};
use goport_cell::heap_struct;
use goport_cell::list::{List, Scalar};

heap_struct! {
    // Go: ast/flow.go:43 FlowNode
    /// Go `*ast.FlowNode`. A binder makes it in the memory of its file, or a
    /// checker in its own.
    pub struct FlowNodeId: (20) {
        flags, set_flags: FlowFlags = 0;
    }
}

const NODE: usize = 4;
const ANTECEDENTS: usize = 4;
const TARGET: usize = 4;
const ANTECEDENT: usize = 8;
const REDUCED: usize = 12;
const NOTES: usize = 12;
const CLAUSE_START: usize = 12;
const CLAUSE_END: usize = 16;

/// The bit of the checker with this number (from 1) in the flow nodes: one
/// that no Go flag has. Later checkers have none.
#[must_use]
pub fn checker_bit(number: u32) -> FlowFlags {
    FlowFlags(FlowFlags::SHARED.0.checked_shl(number).unwrap_or(0))
}

impl FlowNodeId {
    /// Go `&FlowNode{Flags: flags}` for a kind without an antecedent.
    #[must_use]
    pub fn new(heap: &Bump, flags: FlowFlags) -> Self {
        let flow = Self::of(heap.alloc_bytes(8));
        flow.set_flags(flags);
        flow
    }

    /// Go `&FlowNode{Flags: flags, Node: node, Antecedent: antecedent}`.
    #[must_use]
    pub fn new_ex(heap: &Bump, flags: FlowFlags, node: Node, antecedent: Self) -> Self {
        Self::with_bytes(heap, 16, flags, node, antecedent)
    }

    #[inline]
    fn with_bytes(
        heap: &Bump,
        bytes: usize,
        flags: FlowFlags,
        word: impl Scalar,
        antecedent: Self,
    ) -> Self {
        let flow = Self::of(heap.alloc_bytes(bytes));
        flow.set_flags(flags);
        Scalar::store(flow.bits(), NODE, word);
        Scalar::store(flow.bits(), ANTECEDENT, antecedent);
        flow
    }

    /// Go `flow.Node`, or the switch statement of a switch clause.
    #[inline(always)]
    #[must_use]
    pub fn node(self) -> Node {
        if self
            .flags()
            .intersects(FlowFlags::LABEL | FlowFlags::REDUCE_LABEL)
        {
            return Node::NIL;
        }
        Scalar::load(self.bits(), NODE)
    }

    /// Go `flow.Node = node` for a start.
    pub fn set_node(self, node: Node) {
        assert!(self.flags().intersects(FlowFlags::START), "not a start");
        Scalar::store(self.bits(), NODE, node);
    }

    /// Go `flow.Antecedent`.
    #[inline(always)]
    #[must_use]
    pub fn antecedent(self) -> Self {
        if self
            .flags()
            .intersects(FlowFlags::LABEL | FlowFlags::START | FlowFlags::UNREACHABLE)
        {
            return Self::NIL;
        }
        Scalar::load(self.bits(), ANTECEDENT)
    }

    /// Go `flow.Antecedent` of a kind that has one.
    // PERF: no second read of the flags.
    #[inline(always)]
    #[must_use]
    pub fn next(self) -> Self {
        debug_assert!(self.antecedent().is_some(), "no antecedent");
        Scalar::load(self.bits(), ANTECEDENT)
    }

    /// True when the checker with this bit knows that the call at this flow
    /// node has no effects signature.
    #[inline(always)]
    #[must_use]
    pub fn has_no_effects(self, checker: FlowFlags) -> bool {
        debug_assert!(self.flags().intersects(FlowFlags::CALL), "not a call");
        <FlowFlags as Scalar>::load(self.bits(), NOTES).intersects(checker)
    }

    pub fn set_has_no_effects(self, checker: FlowFlags) {
        let checkers: FlowFlags = Scalar::load(self.bits(), NOTES);
        Scalar::store(self.bits(), NOTES, checkers | checker);
    }

    /// Go `flow.Antecedents`: a list in the order of the Go linked list.
    #[inline(always)]
    #[must_use]
    pub fn antecedents(self) -> List<Self> {
        if !self.flags().intersects(FlowFlags::LABEL) {
            return List::NIL;
        }
        Scalar::load(self.bits(), ANTECEDENTS)
    }

    /// Go `label.Antecedents = antecedents`.
    #[inline(always)]
    pub fn set_antecedents(self, antecedents: List<Self>) {
        debug_assert!(self.flags().intersects(FlowFlags::LABEL), "not a label");
        Scalar::store(self.bits(), ANTECEDENTS, antecedents);
    }

    /// The file whose binder made this flow node. None for one that a
    /// checker made.
    #[inline]
    #[must_use]
    pub fn file(self) -> Option<u32> {
        owner(self.bits()).checked_sub(1)
    }
}

/// Go `ast.FlowSwitchClauseData`. PORT: Go keeps it in `flow.Node`, here the
/// flow node has its fields.
#[derive(Clone, Copy, Debug)]
pub struct FlowSwitchClauseData {
    pub switch_statement: Node,
    /// Start index of case/default clause range.
    pub clause_start: i32,
    /// End index of case/default clause range.
    pub clause_end: i32,
}

impl FlowSwitchClauseData {
    // Go: ast/flow.go:67 IsEmpty
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.clause_start == self.clause_end
    }
}

/// Go `ast.FlowReduceLabelData`, as `FlowSwitchClauseData`.
#[derive(Clone, Copy, Debug)]
pub struct FlowReduceLabelData {
    /// Target label.
    pub target: FlowNodeId,
    /// Temporary antecedent list.
    pub antecedents: List<FlowNodeId>,
}

impl FlowNodeId {
    /// Go `&FlowNode{Flags: FlowFlagsSwitchClause, Node: NewFlowSwitchClauseData(...), Antecedent: antecedent}`.
    #[must_use]
    pub fn new_switch_clause(heap: &Bump, data: FlowSwitchClauseData, antecedent: Self) -> Self {
        let flags = FlowFlags::SWITCH_CLAUSE;
        let flow = Self::with_bytes(heap, 20, flags, data.switch_statement, antecedent);
        Scalar::store(flow.bits(), CLAUSE_START, data.clause_start);
        Scalar::store(flow.bits(), CLAUSE_END, data.clause_end);
        flow
    }

    /// Go `flow.Node.AsFlowSwitchClauseData()`.
    #[must_use]
    pub fn as_flow_switch_clause_data(self) -> FlowSwitchClauseData {
        assert!(
            self.flags().intersects(FlowFlags::SWITCH_CLAUSE),
            "not a switch clause"
        );
        FlowSwitchClauseData {
            switch_statement: self.node(),
            clause_start: Scalar::load(self.bits(), CLAUSE_START),
            clause_end: Scalar::load(self.bits(), CLAUSE_END),
        }
    }

    /// Go `&FlowNode{Flags: FlowFlagsReduceLabel, Node: NewFlowReduceLabelData(...), Antecedent: antecedent}`.
    #[must_use]
    pub fn new_reduce_label(heap: &Bump, data: FlowReduceLabelData, antecedent: Self) -> Self {
        let flow = Self::with_bytes(heap, 16, FlowFlags::REDUCE_LABEL, data.target, antecedent);
        Scalar::store(flow.bits(), REDUCED, data.antecedents);
        flow
    }

    /// Go `flow.Node.AsFlowReduceLabelData()`.
    #[must_use]
    pub fn as_flow_reduce_label_data(self) -> FlowReduceLabelData {
        assert!(
            self.flags().intersects(FlowFlags::REDUCE_LABEL),
            "not a reduce label"
        );
        FlowReduceLabelData {
            target: Scalar::load(self.bits(), TARGET),
            antecedents: Scalar::load(self.bits(), REDUCED),
        }
    }
}
