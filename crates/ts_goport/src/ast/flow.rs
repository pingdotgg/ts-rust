//! Go `ast/flow.go`: the nodes of the control flow graph.
//!
//! A flow node has only the words that its kind uses:
//!
//! | kind                                  | bytes | 4                | 8          | 12           | 16         |
//! |---------------------------------------|-------|------------------|------------|--------------|------------|
//! | unreachable, start                    | 8     | node             |            |              |            |
//! | branch label, loop label              | 8     | antecedents      |            |              |            |
//! | assignment, call, mutation            | 16    | node             | antecedent | notes        |            |
//! | condition                             | 24    | node             | antecedent | notes        | checkers   |
//! | switch clause                         | 24    | switch statement | antecedent | clause start | clause end |
//! | reduce label                          | 16    | target           | antecedent | antecedents  |            |
//!
//! As in Go, a field that the kind does not have reads as nil.
//!
//! PERF: Go's checker has maps from a flow node to what it found out about
//! it. Here a checker sets its own bit (`checker_bit`) in the flow node,
//! which a walk reads anyway.

use crate::prelude::*;
use goport_cell::heap::{Bump, owner, raw};
use goport_cell::heap_struct;
use goport_cell::list::{List, Scalar};

heap_struct! {
    // Go: ast/flow.go:30 FlowNode
    /// Go `*ast.FlowNode`. A binder makes it in the memory of its file, or a
    /// checker in its own.
    pub struct FlowNodeId: (20) {
        flags, set_flags: FlowFlags = 0, bits;
    }
}

const FLAGS: usize = 0;
const NODE: usize = 4;
const ANTECEDENTS: usize = 4;
const TARGET: usize = 4;
const ANTECEDENT: usize = 8;
const REDUCED: usize = 12;
const NOTES: usize = 12;
const CHECKERS: usize = 16;
const CLAUSE_START: usize = 12;
const CLAUSE_END: usize = 16;

/// A set of names: one bit for each name. Two names can have the same bit, so
/// it only tells that a name is not in the set. Bit 0 is for what is no name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NameSet(u32);

impl NameSet {
    pub const ALL: Self = Self(!0);
    /// No name.
    pub const NONE: Self = Self(1);

    #[inline]
    #[must_use]
    pub fn with(self, name: Name) -> Self {
        let hash = name.id().wrapping_mul(0x9e37_79b9);
        Self(self.0 | 2 << ((u64::from(hash) * 31) >> 32))
    }

    /// The name of the target `node` of an assignment. `ALL` when Go's
    /// checker does more with the target than to compare its name.
    fn of_target(node: Node) -> Self {
        let name = match node.kind() {
            // `for (const x in y)` also narrows `y`.
            SyntaxKind::VariableDeclaration
                if node.parent().parent().kind() == SyntaxKind::ForInStatement =>
            {
                return Self::ALL;
            }
            SyntaxKind::VariableDeclaration
            | SyntaxKind::BindingElement
            | SyntaxKind::PropertyAccessExpression => node.name(),
            // Go resolves an identifier.
            _ => return Self::ALL,
        };
        match name.kind() {
            SyntaxKind::Identifier | SyntaxKind::PrivateIdentifier => {
                Self(0).with(name.text_name())
            }
            _ => Self::ALL,
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// The references that a condition can narrow, or that Go does more with than
/// to compare them (`Checker::passes_condition`). A reference counts with its
/// root and its first property, so `x.a.b` is `x.a`. Two of them can have the
/// same bit, so a set only tells that a reference is not in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mentions(u32);

impl Mentions {
    /// The reference that no condition leaves alone.
    pub const ALL: Self = Self(!0);
    /// Every condition has this one: it is only in `ALL`.
    const SOME: Self = Self(1);
    /// All accesses: Go resolves the key of an element access.
    pub const ACCESS: Self = Self(2);
    /// Go inlines an alias (`const ok = x > 1`) for a constant reference.
    pub const ALIAS: Self = Self(4);

    #[inline]
    fn hash(key: u32) -> Self {
        let hash = u64::from(key.wrapping_mul(0x9e37_79b9));
        Self(8 << ((hash * 29) >> 32))
    }

    /// The reference `root`. `this` is the empty name.
    #[inline]
    #[must_use]
    pub fn root(root: Name) -> Self {
        Self::hash(root.id())
    }

    /// Every access that starts with `root`.
    #[inline]
    #[must_use]
    pub fn inside(root: Name) -> Self {
        Self::hash(!root.id())
    }

    /// Every access that starts with `root.first`.
    #[inline]
    #[must_use]
    pub fn property(root: Name, first: Name) -> Self {
        Self::hash(root.id().rotate_left(16) ^ first.id())
    }

    /// Another set for the same references: as the object of a discriminant.
    /// Go narrows `x` by `x.kind` only when its type is a union.
    #[inline]
    #[must_use]
    pub fn objects(self) -> Self {
        // Turns the bits of the hash, and keeps the 3 others.
        Self(self.0 & 7 | (self.0 & !7) << 11 | self.0 >> 18 & !7)
    }

    #[inline(always)]
    #[must_use]
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl std::ops::BitOr for Mentions {
    type Output = Self;

    #[inline(always)]
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// The bit of the checker with this number (from 1) in the flow nodes: one
/// that no Go flag has. Later checkers have none.
#[must_use]
pub fn checker_bit(number: u32) -> FlowFlags {
    FlowFlags(FlowFlags::NON_NULLISH.0.checked_shl(number).unwrap_or(0))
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
        if flags.intersects(FlowFlags::CONDITION) {
            let flow = Self::with_bytes(heap, 24, flags, node, antecedent);
            Scalar::store(flow.bits(), NOTES, Mentions::SOME.0);
            return flow;
        }
        let flow = Self::with_bytes(heap, 16, flags, node, antecedent);
        if flags.intersects(FlowFlags::ASSIGNMENT) {
            Scalar::store(flow.bits(), NOTES, NameSet::of_target(node).0);
        }
        flow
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

    /// Go `c.flowNodeReachable[flow] = reachable` of the checker with this
    /// bit, for a flow node that has the bit when it is reachable.
    pub fn set_reachable(self, checker: FlowFlags, reachable: bool) {
        if reachable {
            raw::or32(self.bits(), FLAGS, checker.0);
        } else if self.flags().intersects(checker) {
            raw::clear32(self.bits(), FLAGS, checker.0);
        }
    }

    /// The name of the target of the assignment at this flow node.
    // PERF: a walk passes most assignments without a read of their nodes.
    #[inline(always)]
    #[must_use]
    pub fn assigned_name(self) -> NameSet {
        debug_assert!(self.flags().intersects(FlowFlags::ASSIGNMENT));
        NameSet(Scalar::load(self.bits(), NOTES))
    }

    /// True when the checker with this bit knows that the call at this flow
    /// node has no effects signature, or one that says nothing about the
    /// arguments and returns.
    #[inline(always)]
    #[must_use]
    pub fn has_no_effects(self, checker: FlowFlags) -> bool {
        debug_assert!(self.flags().intersects(FlowFlags::CALL), "not a call");
        FlowFlags::load_shared(self.bits(), NOTES).intersects(checker)
    }

    /// A walk finds the answer again without it, so this bit can get lost
    /// when two threads write the flow node.
    pub fn set_has_no_effects(self, checker: FlowFlags) {
        let checkers = FlowFlags::load_shared(self.bits(), NOTES);
        FlowFlags::store_shared(self.bits(), NOTES, checkers | checker);
    }

    /// The references of `f` that the condition at this flow node mentions: all
    /// of them while the checker with this bit has not read the condition.
    #[inline(always)]
    #[must_use]
    pub fn mentions(self, checker: FlowFlags, f: Mentions) -> Mentions {
        if self.has_mentions(checker) {
            Mentions(raw::load32_shared(self.bits(), NOTES) & f.0)
        } else {
            f
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn has_mentions(self, checker: FlowFlags) -> bool {
        debug_assert!(self.flags().intersects(FlowFlags::CONDITION));
        // Acquire: who finds the bit reads the mentions of `set_mentions`.
        FlowFlags(raw::load32_acquire(self.bits(), CHECKERS)).intersects(checker)
    }

    pub fn set_mentions(self, checker: FlowFlags, mentions: Mentions) {
        raw::or32(self.bits(), NOTES, mentions.0);
        raw::or32(self.bits(), CHECKERS, checker.0);
    }

    /// Go `flow.Antecedents`: a list in the order of the Go linked list.
    #[inline(always)]
    #[must_use]
    pub fn antecedents(self) -> Grow<Self> {
        if !self.flags().intersects(FlowFlags::LABEL) {
            return List::NIL;
        }
        Scalar::load(self.bits(), ANTECEDENTS)
    }

    /// Go `label.Antecedents = antecedents`.
    #[inline(always)]
    pub fn set_antecedents(self, antecedents: Grow<Self>) {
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
    // Go: ast/flow.go:68 IsEmpty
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
    pub antecedents: Grow<FlowNodeId>,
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
