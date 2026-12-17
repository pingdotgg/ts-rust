//! The node of the syntax tree (Go `ast.Node`) and its lists.
//!
//! A node is an object of the heap (`goport_cell::heap`) and `Node` is its
//! handle. The object is a header and one 4-byte slot for each field of its
//! kind:
//!
//! ```text
//!  0  kind: u16, class: u8, `bool` fields: u8 (`NodeBits`)
//!  4  flags
//!  8  parent
//! 12  pos
//! 16  end
//! 20  id (`Node::id`), 0 before the first use
//! 24  the slots
//! ```
//!
//! Kinds with the same fields have the same *class*. The tables of
//! `ast_generated.rs` give, for each class, the offset of each field and the
//! children in Go's order. So the walks, `update`, `clone` and the visitor
//! are one loop each.
//!
//! A node of a parsed file and a node of a factory have this one form. The
//! memory that holds the node says which file it is in (`file_index`). The
//! binder writes its fields into the slots, as in Go.
//!
//! A read of nil, or of a field that the kind does not have, gives zero.
//!
//! PORT: `type_()` of a JSDocSignature gives its `Type` field, the return tag.
//! Go `Node.Type()` gives nil since ts#65499 (ast/ast.go:604).

use super::ast_generated::{
    CLASSES, END_FLOW_NODE, FLOW_NODE, FULL_SIGNATURE, LOCAL_SYMBOL, LOCALS, NAME_FIRST,
    NEXT_CONTAINER, REQUIRED, RETURN_FLOW_NODE, SYMBOL, TYPE_FIRST, WALK,
};
use super::file_version::with_freeable_file;
use crate::prelude::*;
use goport_cell::heap::{self, raw};
use goport_cell::heap_struct;
use goport_cell::ids::{IdBlock, Ids};
use goport_cell::known;
use goport_cell::list::{Scalar, Word};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The bytes before the slots of a node.
pub(super) const HEADER: usize = 24;
const CLASS: usize = 2;
const BITS: usize = 3;
const ID: usize = 20;

heap_struct! {
    // Go: ast/ast.go:179 Node
    /// Go `*ast.Node`, and every alias of it (`*ast.Expression`,
    /// `*ast.SourceFile`...). `==` compares the node, as a Go pointer.
    pub struct Node: (HEADER) {
        /// Go `node.Flags`: the flags of the parser and of the binder.
        flags, set_flags: NodeFlags = 4;
        /// Go `node.Parent`.
        parent, set_parent: Node = 8;
        /// Go `node.Loc.Pos()`.
        pos, set_pos: i32 = 12;
        /// Go `node.Loc.End()`.
        end, set_end: i32 = 16;
    }

    // Go: ast/ast.go:123 NodeList
    /// Go `*ast.NodeList`: a position, a count and the nodes. `==` compares
    /// the list, not its nodes. A list does not change after it is made.
    pub struct NodeList: (12) {
        pos, set_pos: i32 = 0;
        end, set_end: i32 = 4;
    }

    // Go: ast/ast.go:154 ModifierList
    /// Go `*ast.ModifierList`: a node list with its `ModifierFlags` after the
    /// nodes.
    pub struct ModifierList: (12) {
        pos, set_pos: i32 = 0;
        end, set_end: i32 = 4;
    }
}

/// The offset of the count of a list. The nodes come after it.
pub(super) const LIST_NODES: usize = 8;

/// The `file_index` of a node that is in no parsed file.
pub const SYNTHETIC_NODE_FILE: usize = 0xffff_fffe;

/// The bits that the binder adds to Go `node.Flags`, or removes.
pub const BINDER_ADDED_FLAGS: NodeFlags = NodeFlags::EXPORT_CONTEXT
    .union(NodeFlags::CONTAINS_THIS)
    .union(NodeFlags::REACHABILITY_AND_EMIT_FLAGS)
    .union(NodeFlags::UNREACHABLE)
    .union(NodeFlags::THIS_NODE_OR_ANY_SUB_NODES_HAS_ERROR);

/// The `bool` fields of a node (`ast_generated.rs`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct NodeBits(pub(super) u8);

impl NodeBits {
    pub(super) const NONE: Self = Self(0);

    pub(super) const fn when(self, set: bool) -> Self {
        if set { self } else { Self::NONE }
    }
}

// ── Header and slots ──────────────────────────────────────────────────

impl Node {
    /// Go `node.Kind`. `SyntaxKind::Unknown` for nil: code that needs Go's
    /// panic on nil must ask `is_nil` first.
    #[inline(always)]
    #[must_use]
    pub fn kind(self) -> SyntaxKind {
        let kind = SyntaxKind::load(self.bits(), 0);
        debug_assert!(kind.0 != heap::FREED as u16, "a read of a freed node");
        kind
    }

    /// `None` for nil.
    #[must_use]
    pub const fn get(self) -> Option<Self> {
        if self.is_nil() { None } else { Some(self) }
    }

    /// Go `node.Loc`.
    #[inline]
    #[must_use]
    pub fn loc(self) -> TextRange {
        TextRange::new(self.pos(), self.end())
    }

    #[inline(always)]
    pub(super) fn class_byte(self) -> u8 {
        let class = raw::load8(self.bits(), CLASS);
        debug_assert!(usize::from(class) < CLASSES, "a read of a freed node");
        class
    }

    /// The class, for the tables.
    #[inline(always)]
    pub(super) fn class(self) -> usize {
        usize::from(self.class_byte()) % CLASSES
    }

    pub(super) fn node_bits(self) -> NodeBits {
        NodeBits(raw::load8(self.bits(), BITS))
    }

    #[inline]
    pub(super) fn has_bit(self, bit: NodeBits) -> bool {
        self.node_bits().0 & bit.0 != 0
    }

    /// The field at `row[class]`.
    #[inline(always)]
    pub(super) fn row<T: Scalar>(self, row: &[u8; CLASSES]) -> T {
        let offset = row[self.class()];
        // The page of nil reads as zeros.
        T::load(
            if offset == 0 { 0 } else { self.bits() },
            usize::from(offset),
        )
    }

    /// The field at `offset` of `class`, for a field that one class has.
    // SIZE: a call in the module. It has about 430 of these reads.
    #[cfg_attr(not(target_family = "wasm"), inline(always))]
    #[cfg_attr(target_family = "wasm", inline(never))]
    pub(super) fn one<T: Scalar>(self, class: u8, offset: usize) -> T {
        T::load(
            if self.class_byte() == class {
                self.bits()
            } else {
                0
            },
            offset,
        )
    }

    pub(super) fn set_row<T: Scalar>(self, row: &[u8; CLASSES], value: T) {
        let offset = row[self.class()];
        if offset == 0 {
            no_field(self);
        }
        T::store(self.bits(), usize::from(offset), value);
    }

    pub(super) fn set_one<T: Scalar>(self, class: u8, offset: usize, value: T) {
        if self.class_byte() != class {
            no_field(self);
        }
        T::store(self.bits(), offset, value);
    }

    /// The word of slot `i`.
    #[inline(always)]
    pub(super) fn slot(self, i: usize) -> u32 {
        raw::load32(self.bits(), HEADER + 4 * i)
    }
}

/// Go dereferences a nil data pointer here.
#[cold]
#[inline(never)]
fn no_field(node: Node) -> ! {
    panic!("a {:?} node does not have this field", node.kind())
}

// ── Ids ───────────────────────────────────────────────────────────────

static NODE_IDS: Ids = Ids::new();

thread_local! {
    /// The ids for nodes that mostly link to a symbol, to a signature, and to
    /// a type, and for literals.
    // PERF: the links of a checker are in one table for each of the four
    // (`checker/links.rs`). With one block for all nodes, each table would
    // have memory for each id.
    static ID_BLOCKS: [IdBlock; BLOCKS] = const { [const { IdBlock::new((0, 0)) }; BLOCKS] };
}
const BLOCKS: usize = 4;

/// The number of the block for a node of this kind.
#[inline]
fn id_block(kind: SyntaxKind) -> usize {
    match kind {
        SyntaxKind::Identifier | SyntaxKind::PropertyAccessExpression => 0,
        SyntaxKind::CallExpression | SyntaxKind::NewExpression | SyntaxKind::Decorator => 1,
        SyntaxKind::StringLiteral
        | SyntaxKind::NoSubstitutionTemplateLiteral
        | SyntaxKind::NumericLiteral => 3,
        _ if is_function_like_kind(kind) => 1,
        _ => 2,
    }
}

impl Node {
    /// A number for this node that no other node has. The first call gives it.
    /// 0 for nil. Another node can get it when the memory of a freeable file
    /// goes (`FileIds`). No other node gets the number of a freed synthetic
    /// node: use it as the key of a side table that lives longer than these.
    #[inline]
    #[must_use]
    pub fn id(self) -> u32 {
        let id = self.known_id();
        if id == 0 && self.is_some() {
            return self.give_id();
        }
        id
    }

    #[cold]
    #[inline(never)]
    fn give_id(self) -> u32 {
        let of_file = with_freeable_file(self, |file| file.node_ids().give(self));
        of_file.unwrap_or_else(|| {
            ID_BLOCKS.with(|blocks| NODE_IDS.give(&blocks[id_block(self.kind())], self.bits(), ID))
        })
    }

    /// Gives this new node its id, because nearly all nodes at this place of
    /// the program get links. No other thread can see the node yet.
    // PERF: see `Ids::give_new`.
    #[inline]
    pub(crate) fn give_new_id(self) -> Node {
        ID_BLOCKS.with(|blocks| {
            NODE_IDS.give_new(&blocks[id_block(self.kind())], self.bits(), ID);
        });
        self
    }

    /// `id`, or 0 when nothing asked for it: then no side table has an entry
    /// for this node.
    #[inline(always)]
    #[must_use]
    pub fn known_id(self) -> u32 {
        raw::load32_shared(self.bits(), ID)
    }
}

/// The ids of the nodes of a file that can be freed (`file_version.rs`). They
/// are for other nodes when this is dropped, with the memory of the nodes. An
/// editor makes 50,000 for each edit of a large file, and the tables of a
/// checker are as long as the greatest id.
#[derive(Debug, Default)]
pub struct FileIds {
    /// As `ID_BLOCKS`.
    last: [IdBlock; BLOCKS],
    /// The first id of each run of the file.
    runs: Vec<u32>,
}

/// The ids that a file takes at a time: a page of an `IndexTable`.
const RUN: u32 = 64;

/// The first ids of the runs that no file has.
static FREE_RUNS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn free_runs() -> MutexGuard<'static, Vec<u32>> {
    FREE_RUNS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FileIds {
    /// The id of `node`, as `Node::id`.
    fn give(&mut self, node: Node) -> u32 {
        self.with_block(node, |block| NODE_IDS.give(block, node.bits(), ID))
    }

    /// Gives a node of the parser its id.
    pub(super) fn give_new(&mut self, node: Node) {
        self.with_block(node, |block| NODE_IDS.give_new(block, node.bits(), ID));
    }

    #[inline]
    fn with_block<R>(&mut self, node: Node, give: impl FnOnce(&IdBlock) -> R) -> R {
        let block = &self.last[id_block(node.kind())];
        if block.get().1 != 0 {
            return give(block);
        }
        if let Some(run) = free_runs().pop() {
            block.set((run, RUN));
            self.runs.push(run);
            return give(block);
        }
        // `NODE_IDS` puts many runs in an empty block. The file keeps the first.
        let given = give(block);
        let (next, left) = block.get();
        let first = next - next % RUN;
        block.set((next, first + RUN - next));
        self.runs.push(first);
        free_runs().extend((first + RUN..next + left).step_by(RUN as usize));
        given
    }
}

impl Drop for FileIds {
    fn drop(&mut self) {
        if !self.runs.is_empty() {
            free_runs().append(&mut self.runs);
        }
    }
}

// Go: ast/utilities.go:24 GetNodeId
/// Go gives an id on the first call, so the values differ between runs with
/// threads. Nothing in the output depends on the order. A value shows only in
/// the text `(generated@N)` of a generated name that no printer has named
/// (`printer/factory.rs`), and there it is not the id of Go.
#[must_use]
pub fn get_node_id(node: Node) -> u64 {
    u64::from(node.id())
}

// ── The file of a node ────────────────────────────────────────────────

impl Node {
    /// The id of the parsed file that holds this node (`go_file`), or
    /// `SYNTHETIC_NODE_FILE` for a node of a factory.
    #[inline]
    #[must_use]
    pub fn file_index(self) -> usize {
        match heap::owner(self.bits()) {
            0 => SYNTHETIC_NODE_FILE,
            owner => owner as usize - 1,
        }
    }

    /// The published file that holds this node. The guard keeps a freeable
    /// file version while it lives (`go_file`).
    #[must_use]
    pub fn go_file(self) -> FileRef<SourceFile> {
        go_file(self.file_index())
    }
}

/// True for a node of a factory: it is in no parsed file.
#[inline]
#[must_use]
pub fn is_synthetic_node(node: Node) -> bool {
    node.is_some() && heap::owner(node.bits()) == 0
}

/// `node`, as the key or the value of a table that lives longer than one emit
/// or one to-string call. A debug build stops for a node that such a job made:
/// a later job uses its place again, and the table would give it the answer of
/// the old node. Ask with the parsed node (`EmitContext::most_original`).
#[inline(always)]
#[must_use]
pub fn lasting(node: Node) -> Node {
    debug_assert!(
        !heap::is_of_job(node.bits()),
        "a table keeps a {:?} that ends with its job",
        node.kind()
    );
    node
}

// ── Setters ───────────────────────────────────────────────────────────

/// Go `node.Parent = parent`.
#[inline]
pub fn set_node_parent(node: Node, parent: Node) {
    node.set_parent(parent);
}

/// Go `node.Loc = loc`.
#[inline]
pub fn set_node_loc(node: Node, loc: TextRange) {
    node.set_pos(loc.pos());
    node.set_end(loc.end());
}

/// Go `node.Flags = flags`.
#[inline]
pub fn set_node_flags(node: Node, flags: NodeFlags) {
    node.set_flags(flags);
}

/// Go `node.Flags |= flags`. No other thread can write the node.
#[inline]
pub fn add_node_flags(node: Node, flags: NodeFlags) {
    node.set_flags(node.flags() | flags);
}

/// Go `node.Kind = kind`, for a kind with the same fields.
pub fn set_node_kind(node: Node, kind: SyntaxKind) {
    assert_eq!(
        super::ast_generated::CLASS[usize::from(kind.0)],
        node.class_byte(),
        "{:?} and {kind:?} do not have the same fields",
        node.kind()
    );
    SyntaxKind::store(node.bits(), 0, kind);
}

// ── Binder fields ─────────────────────────────────────────────────────

impl Node {
    /// `set_flow_node` for an Identifier.
    // PERF: a third of all nodes are identifiers, so the offset is a constant.
    #[inline(always)]
    pub(crate) fn set_identifier_flow_node(self, flow: FlowNodeId) {
        const CLASS_OF: usize =
            super::ast_generated::CLASS[SyntaxKind::Identifier.0 as usize] as usize;
        const OFFSET: usize = FLOW_NODE[CLASS_OF] as usize;
        debug_assert_eq!(self.class(), CLASS_OF);
        FlowNodeId::store(self.bits(), OFFSET, flow);
    }

    // Go: binder/binder.go:2569 setFlowNode
    /// `set_flow_node`, but nothing for a kind without a flow node.
    pub(crate) fn try_set_flow_node(self, flow: FlowNodeId) {
        let offset = FLOW_NODE[self.class()];
        if offset != 0 {
            FlowNodeId::store(self.bits(), usize::from(offset), flow);
        }
    }
}

/// Sets the nodes of a file back as the parser left them: no symbols, tables
/// and flow nodes, and none of the flags of the binder. For a bind that is not
/// installed.
#[cold]
pub(crate) fn reset_binder_data(file: Node) {
    let mut nodes = vec![file];
    while let Some(node) = nodes.pop() {
        for row in [
            &SYMBOL,
            &LOCAL_SYMBOL,
            &LOCALS,
            &NEXT_CONTAINER,
            &FLOW_NODE,
            &END_FLOW_NODE,
            &RETURN_FLOW_NODE,
        ] {
            let offset = row[node.class()];
            if offset != 0 {
                raw::store32(node.bits(), usize::from(offset), 0);
            }
        }
        let mut flags = BINDER_ADDED_FLAGS;
        match node.kind() {
            SyntaxKind::CaseClause | SyntaxKind::DefaultClause => {
                node.set_fallthrough_flow_node(FlowNodeId::NIL);
            }
            // The parser has its own use for the other bits.
            SyntaxKind::Identifier => {
                flags = NodeFlags::UNREACHABLE | NodeFlags::THIS_NODE_OR_ANY_SUB_NODES_HAS_ERROR;
            }
            _ => {}
        }
        node.set_flags(node.flags().without(flags));
        node.each_child(|child| nodes.push(child));
    }
}

// ── Lists ─────────────────────────────────────────────────────────────

/// Go `[]*ast.Node`. It gives its nodes by value. A copy shares the nodes.
#[derive(Clone, Copy, Debug, Default)]
pub struct NodeSlice(List<Node>);

pub type NodeSliceIter = <List<Node> as IntoIterator>::IntoIter;

impl NodeSlice {
    pub const NIL: Self = Self(List::NIL);

    /// A slice in the memory of `heap`. `NodeFactory::new_node_slice` makes
    /// one in the memory of the factory.
    #[must_use]
    pub fn new(heap: &Bump, nodes: &[Node]) -> Self {
        Self(List::new(heap, nodes))
    }

    #[inline]
    #[must_use]
    pub fn len(self) -> usize {
        self.0.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// # Panics
    ///
    /// When `i` is not below the length, as Go.
    #[inline]
    #[must_use]
    pub fn get(self, i: usize) -> Node {
        self.0[i]
    }

    #[inline]
    #[must_use]
    pub fn first(self) -> Option<Node> {
        self.iter().next()
    }

    #[inline]
    #[must_use]
    pub fn last(self) -> Option<Node> {
        self.iter().next_back()
    }

    #[inline]
    #[must_use]
    pub fn iter(self) -> NodeSliceIter {
        self.0.into_iter()
    }

    #[must_use]
    pub fn to_vec(self) -> Vec<Node> {
        self.0.to_vec()
    }
}

impl std::ops::Deref for NodeSlice {
    type Target = [Node];
    #[inline]
    fn deref(&self) -> &[Node] {
        &self.0
    }
}

impl IntoIterator for NodeSlice {
    type Item = Node;
    type IntoIter = NodeSliceIter;
    #[inline]
    fn into_iter(self) -> NodeSliceIter {
        self.iter()
    }
}

impl NodeList {
    /// Go `list.Nodes`. Empty for nil.
    #[inline]
    #[must_use]
    pub fn nodes(self) -> NodeSlice {
        // Nil gives the empty list, which is after the nil object.
        NodeSlice(List::from_bits(heap::after(self.bits(), LIST_NODES)))
    }

    /// Go `list.Loc`.
    #[inline]
    #[must_use]
    pub fn loc(self) -> TextRange {
        TextRange::new(self.pos(), self.end())
    }

    /// Go `list.Loc = loc`.
    pub fn set_loc(self, loc: TextRange) {
        self.set_pos(loc.pos());
        self.set_end(loc.end());
    }

    // Go: ast.go:138 HasTrailingComma
    #[must_use]
    pub fn has_trailing_comma(self) -> bool {
        self.nodes()
            .last()
            .is_some_and(|last| last.end() < self.end())
    }

    /// Go `list.Nodes == nil` of a list that is not nil: the parser found no
    /// list (`NodeFactory::new_missing_node_list`).
    #[must_use]
    pub fn is_missing(self) -> bool {
        self.nodes().is_empty() && raw::load32(self.bits(), LIST_NODES + 4) != 0
    }
}

impl ModifierList {
    /// Go `&modifiers.NodeList`.
    #[inline]
    #[must_use]
    pub fn node_list(self) -> NodeList {
        NodeList::of(self.bits())
    }

    /// Go `modifiers.Nodes`. Empty for nil.
    #[inline]
    #[must_use]
    pub fn nodes(self) -> NodeSlice {
        self.node_list().nodes()
    }

    /// Go `modifiers.Loc`.
    #[inline]
    #[must_use]
    pub fn loc(self) -> TextRange {
        self.node_list().loc()
    }

    /// Go `modifiers.ModifierFlags`. None for nil.
    #[inline]
    #[must_use]
    pub fn modifier_flags(self) -> ModifierFlags {
        ModifierFlags::load(self.bits(), LIST_NODES + 4 + 4 * self.nodes().len())
    }
}

// ── Children ──────────────────────────────────────────────────────────

/// A child field of a node (`Node::child_fields`).
#[derive(Clone, Copy, Debug)]
pub enum ChildField {
    Node(Node),
    /// Go `FullSignature`, which is no property of a node in the API.
    FullSignature(Node),
    List(NodeList),
    Modifiers(ModifierList),
    /// Go `[]*Node`.
    Slice(NodeSlice),
}

/// The children fields of a node in Go's order: the code of each field
/// (`hook`) and its word. A nil field is in it too.
#[derive(Clone)]
pub(super) struct ChildSlots {
    node: Node,
    walk: u64,
    next: usize,
}

/// The codes of `WALK`: how Go's `VisitEachChild` visits a field. The codes
/// from `LIST` on are lists.
pub(super) mod hook {
    pub(crate) const NODE: u32 = 1;
    pub(crate) const EMBEDDED_STATEMENT: u32 = 2;
    pub(crate) const ITERATION_BODY: u32 = 3;
    pub(crate) const FUNCTION_BODY: u32 = 4;
    pub(crate) const LIST: u32 = 8;
    pub(crate) const MODIFIERS: u32 = 9;
    pub(crate) const PARAMETERS: u32 = 10;
    pub(crate) const TOP_LEVEL_STATEMENTS: u32 = 11;
    /// Go `[]*Node`: `core.SameMap(slice, v.visitNode)`.
    pub(crate) const SLICE: u32 = 12;
}

impl Iterator for ChildSlots {
    type Item = (u32, u32);
    #[inline(always)]
    fn next(&mut self) -> Option<(u32, u32)> {
        if self.walk == 0 {
            return None;
        }
        let item = ((self.walk & 15) as u32, self.node.slot(self.next));
        self.walk >>= 4;
        self.next += 1;
        Some(item)
    }
}

/// The children of a node (`Node::iter_children`).
#[derive(Clone)]
pub struct Children {
    slots: ChildSlots,
    /// The rest of the current list.
    list: NodeSliceIter,
}

impl Iterator for Children {
    type Item = Node;
    fn next(&mut self) -> Option<Node> {
        loop {
            if let Some(node) = self.list.next() {
                return Some(node);
            }
            let (hook, word) = self.slots.next()?;
            if hook >= hook::LIST {
                self.list = NodeList::of(word).nodes().iter();
            } else if word != 0 {
                return Some(Node::of(word));
            }
        }
    }
}

impl Node {
    #[inline(always)]
    pub(super) fn child_slots(self) -> ChildSlots {
        ChildSlots {
            node: self,
            walk: WALK[self.class()],
            next: 0,
        }
    }

    /// Whether a visit must not remove the child in slot `i`.
    pub(super) fn is_required_child(self, i: usize) -> bool {
        let i = self.name_first_slot(i);
        REQUIRED[usize::from(self.kind().0) % REQUIRED.len()] >> i & 1 != 0
    }

    /// Slot `i`, where the name of a JSDoc parameter tag is before the type,
    /// also when the type is first in the text.
    fn name_first_slot(self, i: usize) -> usize {
        if self.class_byte() == TYPE_FIRST && (i == 1 || i == 2) {
            3 - i
        } else {
            i
        }
    }

    /// The child fields in the order of Go `VisitEachChild`, nil fields too.
    pub fn child_fields(self) -> impl Iterator<Item = ChildField> {
        self.fields(|i| i)
    }

    // Go: api/encoder/encoder.go:369 visitChildrenInEncodingOrder
    /// The child fields in the order of the property mask of the API encoder,
    /// nil fields too.
    pub fn child_fields_in_encoding_order(self) -> impl Iterator<Item = ChildField> {
        self.fields(move |i| self.name_first_slot(i))
    }

    /// The child fields. `order` gives the slot that comes at each place.
    fn fields(self, order: impl Fn(usize) -> usize) -> impl Iterator<Item = ChildField> {
        let full_signature = usize::from(FULL_SIGNATURE[self.class()]);
        self.child_slots().enumerate().map(move |(i, (hook, _))| {
            let i = order(i);
            let word = self.slot(i);
            match hook {
                hook::MODIFIERS => ChildField::Modifiers(ModifierList::of(word)),
                hook::SLICE => ChildField::Slice(NodeList::of(word).nodes()),
                hook::LIST.. => ChildField::List(NodeList::of(word)),
                _ if HEADER + 4 * i == full_signature => ChildField::FullSignature(Node::of(word)),
                _ => ChildField::Node(Node::of(word)),
            }
        })
    }

    // Go: ast_generated.go:8814 ForEachChild
    /// Calls `v` on each child in Go's order. Stops and returns true when `v`
    /// returns true.
    #[inline]
    pub fn for_each_child(self, mut v: impl FnMut(Node) -> bool) -> bool {
        for_each_child(self, &mut v)
    }

    /// The children, in the order of `for_each_child`.
    #[must_use]
    pub fn iter_children(self) -> Children {
        Children {
            slots: self.child_slots(),
            list: NodeSlice::NIL.iter(),
        }
    }

    /// `for_each_child` that also gives each list to `lists` before its
    /// nodes, with true for a modifier list. For the parity tool `astdump`.
    pub fn for_each_child_and_lists(
        self,
        v: &mut dyn FnMut(Node) -> bool,
        lists: &mut dyn FnMut(NodeList, bool),
    ) -> bool {
        self.child_slots().any(|(hook, word)| {
            if hook < hook::LIST {
                return word != 0 && v(Node::of(word));
            }
            let list = NodeList::of(word);
            if list.is_some() && hook != hook::SLICE {
                lists(list, hook == hook::MODIFIERS);
            }
            list.nodes().iter().any(&mut *v)
        })
    }

    /// `for_each_child` for the loops that run on all nodes: it compiles into
    /// the caller. `v` can not stop it.
    #[inline(always)]
    pub(crate) fn each_child(self, mut v: impl FnMut(Node)) {
        for (hook, word) in self.child_slots() {
            if word == 0 {
            } else if hook < hook::LIST {
                v(Node::of(word));
            } else {
                for child in NodeList::of(word).nodes() {
                    v(child);
                }
            }
        }
    }

    // Go: parser.go overrideParentInImmediateChildren
    /// Sets the parent of the children. The parser calls it for each node
    /// that it finishes.
    pub fn set_parent_of_children(self) {
        self.each_child(|child| child.set_parent(self));
    }

    /// Sets the parent of the children in `word`, a slot that `WALK` has
    /// `hook` for.
    #[inline(always)]
    pub(super) fn adopt(self, hook: u32, word: u32) {
        if hook == 0 || word == 0 {
        } else if hook < hook::LIST {
            Node::of(word).set_parent(self);
        } else {
            for child in NodeList::of(word).nodes() {
                child.set_parent(self);
            }
        }
    }
}

fn for_each_child(node: Node, v: &mut dyn FnMut(Node) -> bool) -> bool {
    for (hook, word) in node.child_slots() {
        if word == 0 {
        } else if hook < hook::LIST {
            if v(Node::of(word)) {
                return true;
            }
        } else {
            for child in NodeList::of(word).nodes() {
                if v(child) {
                    return true;
                }
            }
        }
    }
    false
}

// ── Fields with a rule ────────────────────────────────────────────────

impl Node {
    // Go: ast.go:248 Text
    // PORT: Go has a method for each kind and panics for the others. Here
    // they give "".
    #[must_use]
    pub fn text(self) -> &'static str {
        match self.kind() {
            SyntaxKind::Identifier | SyntaxKind::PrivateIdentifier => self.name_text().as_str(),
            SyntaxKind::MetaProperty => self.name().text(),
            SyntaxKind::JsxNamespacedName => {
                let text = format!("{}:{}", self.namespace().text(), self.name().text());
                Name::from(text).as_str()
            }
            // Go joins the parts of a JSDoc text on each call. The factory
            // joined them.
            _ => self.literal_text().as_str(),
        }
    }

    /// `Name::from(self.text())`.
    #[inline]
    #[must_use]
    pub fn text_name(self) -> Name {
        let name = self.name_text();
        if name.is_empty() {
            return Name::from(self.text());
        }
        name
    }

    /// Go `node.Text() == name`.
    #[inline]
    #[must_use]
    pub fn text_is(self, name: &Name) -> bool {
        let own = self.name_text();
        if own.is_empty() {
            return self.text() == name.as_str();
        }
        own == *name
    }

    /// Go `scanner.GetIdentifierToken(node.Text()) != ast.KindIdentifier` of an
    /// Identifier. The keywords are the first names of `known_names.in`, so
    /// this does not read the text.
    #[inline]
    #[must_use]
    pub fn text_is_keyword(self) -> bool {
        let (first, last) = (known!("abstract").bits(), known!("of").bits());
        (first..=last).contains(&self.name_text().0.bits())
    }

    // Go: ast.go:362 RawText
    #[must_use]
    pub fn raw_text(self) -> &'static str {
        self.raw_text_str().as_str()
    }

    // Go: ast.go:579 CanHaveStatements
    #[must_use]
    pub fn can_have_statements(self) -> bool {
        matches!(
            self.kind(),
            SyntaxKind::SourceFile
                | SyntaxKind::Block
                | SyntaxKind::ModuleBlock
                | SyntaxKind::CaseClause
                | SyntaxKind::DefaultClause
        )
    }

    // Go: ast.go:202 Parameters
    #[inline]
    #[must_use]
    pub fn parameters(self) -> NodeSlice {
        self.parameter_list().nodes()
    }

    // Go: ast.go:462 Arguments
    #[inline]
    #[must_use]
    pub fn arguments(self) -> NodeSlice {
        self.argument_list().nodes()
    }

    // Go: ast.go:494 TypeArguments
    #[inline]
    #[must_use]
    pub fn type_arguments(self) -> NodeSlice {
        self.type_argument_list().nodes()
    }

    // Go: ast.go:523 TypeParameters
    #[inline]
    #[must_use]
    pub fn type_parameters(self) -> NodeSlice {
        self.type_parameter_list().nodes()
    }

    // Go: ast.go:549 Members
    #[inline]
    #[must_use]
    pub fn members(self) -> NodeSlice {
        self.member_list().nodes()
    }

    // Go: ast.go:571 Statements
    #[inline]
    #[must_use]
    pub fn statements(self) -> NodeSlice {
        self.statement_list().nodes()
    }

    // Go: ast.go:1013 Properties
    #[inline]
    #[must_use]
    pub fn properties(self) -> NodeSlice {
        self.property_list().nodes()
    }

    // Go: ast.go:1037 Elements
    #[inline]
    #[must_use]
    pub fn elements(self) -> NodeSlice {
        self.element_list().nodes()
    }

    // Go: ast.go:871 CommentList
    #[inline]
    #[must_use]
    pub fn comment_list(self) -> NodeList {
        self.comment()
    }

    // Go: ast.go:921 Comments
    #[must_use]
    pub fn comments(self) -> NodeSlice {
        self.comment().nodes()
    }

    // Go: ast.go:588 ModifierFlags
    #[inline]
    #[must_use]
    pub fn modifier_flags(self) -> ModifierFlags {
        self.modifiers().modifier_flags()
    }

    // Go: ast.go:596 ModifierNodes
    #[inline]
    #[must_use]
    pub fn modifier_nodes(self) -> NodeSlice {
        self.modifiers().nodes()
    }

    // Go: ast.go:205 Decorators
    #[must_use]
    pub fn decorators(self) -> Vec<Node> {
        if !self.modifier_flags().intersects(ModifierFlags::DECORATOR) {
            return Vec::new();
        }
        self.modifier_nodes()
            .iter()
            .filter(|&modifier| is_decorator(modifier))
            .collect()
    }

    // Go: ast.go:846 PropertyNameOrName
    #[must_use]
    pub fn property_name_or_name(self) -> Node {
        let name = self.property_name();
        if name.is_nil() {
            return self.name();
        }
        name
    }

    // Go: ast.go:854 IsTypeOnly
    #[must_use]
    pub fn is_type_only(self) -> bool {
        self.has_type_only_bit()
            || (self.kind() == SyntaxKind::ImportClause
                && self.phase_modifier() == SyntaxKind::TypeKeyword)
    }

    // Go: ast.go:1069 QuestionToken
    #[must_use]
    pub fn question_token(self) -> Node {
        let own = self.own_question_token();
        if own.is_some() {
            return own;
        }
        let postfix = self.postfix_token();
        if postfix.kind() == SyntaxKind::QuestionToken {
            postfix
        } else {
            Node::NIL
        }
    }

    /// Go `AsJSDocParameterOrPropertyTag().IsNameFirst`: the name comes before
    /// the type.
    #[must_use]
    pub fn is_name_first(self) -> bool {
        self.class_byte() == NAME_FIRST
    }

    // Go: ast.go:1133 Contains
    /// Reports whether `self` contains `descendant`, from the parent links.
    ///
    /// # Panics
    ///
    /// When a node other than a source file has no parent.
    #[must_use]
    pub fn contains(self, mut descendant: Node) -> bool {
        while descendant.is_some() {
            if descendant == self {
                return true;
            }
            let parent = descendant.parent();
            if parent.is_nil() && !is_source_file(descendant) {
                panic!("descendant is not parented");
            }
            descendant = parent;
        }
        false
    }
}

/// Go `node.DeclarationData() != nil`.
#[must_use]
pub fn is_declaration_node(node: Node) -> bool {
    super::ast_generated::SYMBOL[node.class()] != 0
}

/// Go `node.FunctionLikeData() != nil`.
#[must_use]
pub fn has_function_like_data(node: Node) -> bool {
    FULL_SIGNATURE[node.class()] != 0
}

/// Go `node.LocalsContainerData() != nil`.
#[must_use]
pub fn is_locals_container(node: Node) -> bool {
    super::ast_generated::LOCALS[node.class()] != 0
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};

    /// Source text with most syntax kinds.
    pub(in crate::ast) const SOURCE: &str = "@dec export abstract class C<T extends object = {}> extends B implements I {\n\
        ;  #p?: T; static { debugger; } constructor(private a: number) { super(); }\n\
        get g(): this { return this; } set g(v) {} [k: string]: any; m?<U>(...r: U[]): void;\n\
        }\n\
        interface I { (x: number): string; new (): I; readonly [P in keyof T]-?: T[P] }\n\
        type M<T> = { [P in keyof T as `k${string & P}`]+?: T[P] extends infer U ? U : never };\n\
        type F = typeof import('m', { with: { a: 'b' } }).x | (new () => unknown) & [a: 1, b?: 2, ...c: 3[]];\n\
        enum E { A = 1 << 2, B }\n\
        declare module 'm' { export = x; }\n\
        namespace N.M { export import Q = N.Q; }\n\
        import d, { a as b, type c } from 'm';\n\
        label: for (const [a, , ...b] of x) { if (a) continue label; else break; }\n\
        switch (x) { case 1: throw new Error(); default: }\n\
        try { using r = f(); } catch ({ e = 1 }) { } finally { }\n\
        async function* g() { yield* await x!; return void delete o[1]?.[2]; }\n\
        const o = { a, b: 1, ...c, ['d']: 2, m() {}, get x() { return 1; } } satisfies O as const;\n\
        let t = tag<string>`a${1}b${2}c` + /re/g.source + 1n + (x, y++) - ~!x + (-x) ** 2;\n\
        const j = <A b='c' {...d}><></>{e}<F.G /></A>;\n\
        /** @param a text */ function h(this: Window, a: unknown): asserts a is string {}\n";

    pub(in crate::ast) fn parse(text: &'static str) -> Node {
        let options = SourceFileParseOptions {
            file_name: "/a.tsx".to_string(),
            ..Default::default()
        };
        parse_source_file(&options, text, ScriptKind::TSX).root
    }

    pub(in crate::ast) fn collect(node: Node, out: &mut Vec<Node>) {
        out.push(node);
        node.for_each_child(|child| {
            collect(child, out);
            false
        });
    }

    /// Go `(*Node)(nil).SubtreeFacts()` dereferences nil.
    #[test]
    fn subtree_facts_of_nil_is_a_nil_dereference() {
        let payload = std::panic::catch_unwind(|| Node::NIL.subtree_facts()).expect_err("a panic");
        let panic = payload.downcast::<crate::core::GoPanic>().ok();
        assert_eq!(panic.expect("a panic of Go").fault_address, Some(0x0));
    }

    /// Go caches `SubtreeFacts()` only in nodes of a `CompositeBase` type
    /// (`ast.go:1602`). The other nodes compute the same facts on each call.
    #[test]
    fn subtree_facts_are_cached_only_for_composite_kinds() {
        let root = parse(SOURCE);
        assert!(
            root.subtree_facts()
                .intersects(SubtreeFacts::SUBTREE_CONTAINS_DECORATORS)
        );
        let mut nodes = Vec::new();
        collect(root, &mut nodes);
        let (mut cached, mut computed) = (0, 0);
        for n in nodes {
            let facts = n.subtree_facts();
            assert_eq!(n.subtree_facts(), facts, "{:?}", n.kind());
            let offset = usize::from(super::super::ast_generated::KNOWN_FACTS[n.class()]);
            if offset == 0 {
                computed += 1;
            } else {
                let kept = SubtreeFacts::load(n.bits(), offset);
                assert_eq!(kept, facts | SubtreeFacts::COMPUTED, "{:?}", n.kind());
                cached += 1;
            }
        }
        assert!(cached > 100 && computed > 100, "{cached} {computed}");
    }

    /// Every walk visits the same children, in the order of their positions
    /// for a parsed node, and each child has the node as its parent.
    #[test]
    fn all_walks_visit_the_same_children() {
        let mut nodes = Vec::new();
        collect(parse(SOURCE), &mut nodes);
        assert!(nodes.len() > 300, "{}", nodes.len());
        for n in nodes {
            let mut children = Vec::new();
            n.for_each_child(|child| {
                children.push(child);
                false
            });
            assert_eq!(n.iter_children().collect::<Vec<_>>(), children);
            let mut with_lists = Vec::new();
            n.for_each_child_and_lists(
                &mut |child| {
                    with_lists.push(child);
                    false
                },
                &mut |list, _| assert!(list.is_some()),
            );
            assert_eq!(with_lists, children);
            for &child in &children {
                assert_eq!(child.parent(), n, "{:?} in {:?}", child.kind(), n.kind());
            }
            // Go stops at the first `true`.
            let mut count = 0;
            let stopped = n.for_each_child(|_| {
                count += 1;
                true
            });
            assert_eq!((stopped, count), (!children.is_empty(), i32::from(stopped)));
        }
    }

    /// A field that a kind does not have reads as Go's zero value.
    #[test]
    fn a_field_of_another_kind_is_nil() {
        let f = NodeFactory::new();
        let name = f.new_identifier("x");
        assert!(name.expression().is_nil() && name.statement_list().is_nil());
        assert!(name.modifiers().is_nil() && name.operator_token().kind() == SyntaxKind::Unknown);
        assert!(Node::NIL.expression().is_nil() && Node::NIL.parent().is_nil());
        assert_eq!(Node::NIL.kind(), SyntaxKind::Unknown);
        assert_eq!(Node::NIL.text(), "");
    }

    #[test]
    fn a_missing_list_is_not_an_empty_list() {
        let f = NodeFactory::new();
        let loc = TextRange::new(3, 3);
        let (empty, missing) = (
            f.new_node_list_with_loc(&[], loc),
            f.new_missing_node_list(loc),
        );
        assert!(!empty.is_missing() && missing.is_missing());
        assert!(missing.is_some() && missing.nodes().is_empty() && missing.loc() == loc);
        let x = f.new_identifier("x");
        set_node_loc(x, TextRange::new(3, 4));
        assert!(
            f.new_node_list_with_loc(&[x], TextRange::new(3, 5))
                .has_trailing_comma()
        );
        assert!(
            !f.new_node_list_with_loc(&[x], TextRange::new(3, 4))
                .has_trailing_comma()
        );
        let modifiers = f.new_modifier_list(&[
            f.new_modifier(SyntaxKind::ExportKeyword),
            f.new_modifier(SyntaxKind::AsyncKeyword),
        ]);
        assert_eq!(
            modifiers.modifier_flags(),
            ModifierFlags::EXPORT | ModifierFlags::ASYNC
        );
    }
}
