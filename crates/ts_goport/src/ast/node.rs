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

use super::ast_generated::{CLASSES, NAME_FIRST, WALK};
use crate::prelude::*;
use goport_cell::heap::{self, raw};
use goport_cell::heap_struct;
use goport_cell::ids::{IdBlock, Ids};
use goport_cell::list::{Scalar, Word};

/// The bytes before the slots of a node.
pub(super) const HEADER: usize = 24;
const CLASS: usize = 2;
const BITS: usize = 3;
const ID: usize = 20;

heap_struct! {
    // Go: ast/ast.go:177 Node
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

    // Go: ast/ast.go:119 NodeList
    /// Go `*ast.NodeList`: a position, a count and the nodes. `==` compares
    /// the list, not its nodes. A list does not change after it is made.
    pub struct NodeList: (12) {
        pos, set_pos: i32 = 0;
        end, set_end: i32 = 4;
    }

    // Go: ast/ast.go:148 ModifierList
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
        SyntaxKind::load(self.bits(), 0)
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

    /// Go `node.Flags & mask`, for flags that the binder does not add.
    #[inline]
    #[must_use]
    pub fn parser_flags(self, mask: NodeFlags) -> NodeFlags {
        debug_assert!(!mask.intersects(BINDER_ADDED_FLAGS));
        self.flags() & mask
    }

    #[inline(always)]
    pub(super) fn class_byte(self) -> u8 {
        raw::load8(self.bits(), CLASS)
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
    #[inline(always)]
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
    static ID_BLOCK: IdBlock = const { IdBlock::new((0, 0)) };
}

impl Node {
    /// A number for this node that no other node of the process gets, also
    /// after this one is freed. The first call gives it. 0 for nil. Use it as
    /// the key of a side table that can live longer than the node.
    #[inline]
    #[must_use]
    pub fn id(self) -> u32 {
        let id = self.known_id();
        if id == 0 && self.is_some() {
            return ID_BLOCK.with(|block| NODE_IDS.give(block, self.bits(), ID));
        }
        id
    }

    /// `id`, or 0 when nothing asked for it: then no side table has an entry
    /// for this node.
    #[inline(always)]
    #[must_use]
    pub fn known_id(self) -> u32 {
        raw::load32(self.bits(), ID)
    }
}

// Go: ast/utilities.go:24 GetNodeId
/// Go gives an id on the first call, so the values differ between runs with
/// threads. Nothing in the output depends on a value or on the order.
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
    pub(crate) const NODES: u32 = 8;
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

impl Node {
    #[inline(always)]
    pub(super) fn child_slots(self) -> ChildSlots {
        ChildSlots {
            node: self,
            walk: WALK[self.class()],
            next: 0,
        }
    }

    // Go: ast_generated.go:8769 ForEachChild
    /// Calls `v` on each child in Go's order. Stops and returns true when `v`
    /// returns true.
    #[inline]
    pub fn for_each_child(self, mut v: impl FnMut(Node) -> bool) -> bool {
        for_each_child(self, &mut v)
    }

    /// The children, in the order of `for_each_child`.
    #[must_use]
    pub fn iter_children(self) -> std::vec::IntoIter<Node> {
        let mut children = Vec::new();
        self.for_each_child(|child| {
            children.push(child);
            false
        });
        children.into_iter()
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

    // Go: parser.go overrideParentInImmediateChildren
    /// Sets the parent of the children. The parser calls it for each node
    /// that it finishes.
    pub fn set_parent_of_children(self) {
        for (hook, word) in self.child_slots() {
            if word == 0 {
            } else if hook < hook::LIST {
                Node::of(word).set_parent(self);
            } else {
                for child in NodeList::of(word).nodes() {
                    child.set_parent(self);
                }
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
    // Go: ast.go:225 Text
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

    /// Go `scanner.GetIdentifierToken(node.Text()) != ast.KindIdentifier`:
    /// the text is a keyword.
    #[must_use]
    pub fn text_is_keyword(self) -> bool {
        get_identifier_token(self.text()) != SyntaxKind::Identifier
    }

    // Go: ast.go:361 RawText
    #[must_use]
    pub fn raw_text(self) -> &'static str {
        self.raw_text_str().as_str()
    }

    // Go: ast.go:578 CanHaveStatements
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

    // Go: ast.go:200 Parameters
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

    // Go: ast.go:490 TypeArguments
    #[inline]
    #[must_use]
    pub fn type_arguments(self) -> NodeSlice {
        self.type_argument_list().nodes()
    }

    // Go: ast.go:530 TypeParameters
    #[inline]
    #[must_use]
    pub fn type_parameters(self) -> NodeSlice {
        self.type_parameter_list().nodes()
    }

    // Go: ast.go:556 Members
    #[inline]
    #[must_use]
    pub fn members(self) -> NodeSlice {
        self.member_list().nodes()
    }

    // Go: ast.go:570 Statements
    #[inline]
    #[must_use]
    pub fn statements(self) -> NodeSlice {
        self.statement_list().nodes()
    }

    // Go: ast.go:1010 Properties
    #[inline]
    #[must_use]
    pub fn properties(self) -> NodeSlice {
        self.property_list().nodes()
    }

    // Go: ast.go:1030 Elements
    #[inline]
    #[must_use]
    pub fn elements(self) -> NodeSlice {
        self.element_list().nodes()
    }

    // Go: ast.go:870 CommentList
    #[inline]
    #[must_use]
    pub fn comment_list(self) -> NodeList {
        self.comment()
    }

    // Go: ast.go:920 Comments
    #[must_use]
    pub fn comments(self) -> NodeSlice {
        self.comment().nodes()
    }

    // Go: ast.go:587 ModifierFlags
    #[inline]
    #[must_use]
    pub fn modifier_flags(self) -> ModifierFlags {
        self.modifiers().modifier_flags()
    }

    // Go: ast.go:595 ModifierNodes
    #[inline]
    #[must_use]
    pub fn modifier_nodes(self) -> NodeSlice {
        self.modifiers().nodes()
    }

    // Go: ast.go:603 Decorators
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

    // Go: ast.go:845 PropertyNameOrName
    #[must_use]
    pub fn property_name_or_name(self) -> Node {
        let name = self.property_name();
        if name.is_nil() {
            return self.name();
        }
        name
    }

    // Go: ast.go:853 IsTypeOnly
    #[must_use]
    pub fn is_type_only(self) -> bool {
        self.has_type_only_bit()
            || (self.kind() == SyntaxKind::ImportClause
                && self.phase_modifier() == SyntaxKind::TypeKeyword)
    }

    // Go: ast.go:1068 QuestionToken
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

    // Go: ast.go:1132 Contains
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

/// Go `node.LocalsContainerData() != nil`.
#[must_use]
pub fn is_locals_container(node: Node) -> bool {
    super::ast_generated::LOCALS[node.class()] != 0
}
