//! Go `ast.NodeFactory`: makes, updates and clones nodes and lists.
//!
//! `ast_generated.rs` has one `new_*` and one `update_*` for each kind. They
//! call `make` and `update` with the words of the slots. A node goes to the
//! memory of the factory: that of a parsed file (`NodeFactory::for_file`) or
//! of an emit (`NodeFactory::with_memory`), else to the memory of the thread
//! (`heaps.rs`).

use super::ast_generated::*;
use super::heaps;
use super::node::{FileIds, HEADER, LIST_NODES, NodeBits};
use super::source_file::set_factory_file;
use crate::frontend::parser::SourceFileParseOptions;
use crate::prelude::*;
use crate::printer::EmitContext;
use goport_cell::heap::raw;
use goport_cell::list::{List, Scalar, Str};
use std::cell::Cell;
use std::rc::Weak;
use std::sync::Arc;

// Go: ast/ast.go:70 NodeFactory
/// Go `ast.NodeFactory`.
#[derive(Default)]
pub struct NodeFactory {
    /// The emit context of this factory. Its `on_update` and `on_clone` are Go
    /// `ast.NodeFactoryHooks`: only the printer's `EmitContext` sets hooks.
    context: Option<Weak<EmitContext>>,
    node_count: Cell<usize>,
    text_count: Cell<usize>,
    /// The memory of the nodes. `None`: that of the thread.
    memory: Option<NodeMemory>,
    parse: Parse,
    /// Set by `set_print_owned`.
    print_owned: Cell<bool>,
}

/// Which nodes a factory makes.
#[derive(Default)]
enum Parse {
    #[default]
    Synthetic,
    /// Those of a parsed file (`NodeFactory::for_file`). The constructors set
    /// the parent of the children.
    File(FileLife),
    /// Those of a new version of an open file. Each one also gets its id at
    /// once.
    Edited(RefCell<FileIds>),
}

impl std::fmt::Debug for NodeFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeFactory")
            .field("has_context", &self.context.is_some())
            .field("node_count", &self.node_count)
            .finish_non_exhaustive()
    }
}

/// The word of a `TokenFlags` slot.
pub(super) fn token_flags_word(flags: TokenFlags) -> u32 {
    flags.bits().cast_unsigned()
}

impl NodeFactory {
    /// A factory of synthetic nodes.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    // Go: ast/ast.go:76 NewNodeFactory
    /// The factory of the emit context `context`.
    #[must_use]
    pub(crate) fn for_context(context: Weak<EmitContext>, memory: Option<NodeMemory>) -> Self {
        Self {
            context: Some(context),
            memory,
            ..Self::default()
        }
    }

    /// A factory of synthetic nodes that go to `memory`. They live as long
    /// as the factory, or as the `NodeMemory` that `memory().take()` gives.
    #[must_use]
    pub fn with_memory(memory: NodeMemory) -> Self {
        Self {
            memory: Some(memory),
            ..Self::default()
        }
    }

    /// The memory of `with_memory`.
    #[must_use]
    pub fn memory(&self) -> Option<&NodeMemory> {
        self.memory.as_ref()
    }

    /// The factory of the parser for file `file` (`new_file_id`). Its nodes
    /// are in the memory that `take_file_nodes` gives.
    #[must_use]
    pub fn for_file(file: usize, life: FileLife) -> Self {
        let owner = u32::try_from(file + 1).expect("a file id is below 2^32");
        Self {
            parse: match life {
                FileLife::Edited => Parse::Edited(RefCell::default()),
                _ => Parse::File(life),
            },
            ..Self::with_memory(NodeMemory::with_owner(owner))
        }
    }

    /// The memory of the nodes that a factory of `for_file` made, and their
    /// ids. After this the factory makes synthetic nodes.
    ///
    /// # Panics
    ///
    /// When the factory is not one of `for_file`, or on a second call.
    pub fn take_file_nodes(&mut self) -> FileNodes {
        let memory = self.memory.take().expect("a factory of a parsed file");
        let ids = match std::mem::take(&mut self.parse) {
            Parse::Edited(ids) => ids.into_inner(),
            _ => FileIds::default(),
        };
        (memory.nodes.take().freeze(), ids)
    }

    /// The new nodes of a to-string call of the checker go to the print
    /// memory of the thread: the end of the call frees them
    /// (`heaps::enter_print_scope`).
    pub fn set_print_owned(&self) {
        self.print_owned.set(true);
    }

    fn context(&self) -> Option<Rc<EmitContext>> {
        self.context.as_ref()?.upgrade()
    }

    // Go: ast.go:90 NodeCount
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.node_count.get()
    }

    // Go: ast.go:94 TextCount
    #[must_use]
    pub fn text_count(&self) -> usize {
        self.text_count.get()
    }

    /// Adds counts of nodes that another factory made for this one.
    pub(crate) fn add_counts(&self, nodes: usize, texts: usize) {
        add(&self.node_count, nodes);
        add(&self.text_count, texts);
    }

    #[inline]
    fn with_heap<R>(&self, f: impl FnOnce(&Bump) -> R) -> R {
        match &self.memory {
            Some(memory) => f(&memory.nodes),
            None => heaps::with_synthetic_heap(self.print_owned.get(), f),
        }
    }
}

fn add(count: &Cell<usize>, n: usize) {
    count.set(count.get().wrapping_add(n));
}

/// The kinds that a parse makes most. With the tokens they are 90% of the
/// nodes.
const fn is_frequent(kind: SyntaxKind) -> bool {
    use SyntaxKind as K;
    matches!(
        kind,
        K::Identifier
            | K::PropertyAccessExpression
            | K::StringLiteral
            | K::CallExpression
            | K::TypeReference
            | K::PropertyAssignment
            | K::ExpressionStatement
            | K::BinaryExpression
            | K::Parameter
            | K::VariableDeclaration
            | K::NumericLiteral
            | K::VariableDeclarationList
            | K::VariableStatement
            | K::Block
            | K::PropertySignature
            | K::ObjectLiteralExpression
            | K::LiteralType
            | K::ImportSpecifier
            | K::ArrayLiteralExpression
            | K::UnionType
            | K::ReturnStatement
            | K::ImportDeclaration
            | K::ImportClause
            | K::NamedImports
            | K::JsxAttribute
            | K::JsxExpression
            | K::QualifiedName
            | K::IfStatement
    )
}

/// A node with a header and empty slots.
#[inline(always)]
fn new_node(heap: &Bump, kind: SyntaxKind, class: u8, bits: NodeBits, flags: NodeFlags) -> Node {
    let slots = SLOTS[usize::from(class) % SLOTS.len()];
    let h = heap.alloc_bytes(HEADER + 4 * usize::from(slots));
    let head = u32::from(kind.0) | u32::from(class) << 16 | u32::from(bits.0) << 24;
    raw::store32(h, 0, head);
    let node = Node::of(h);
    node.set_flags(flags);
    set_node_loc(node, TextRange::undefined());
    node
}

// ── Make and update ───────────────────────────────────────────────────

impl NodeFactory {
    /// Go `make(ast.SymbolTable)` with one symbol, for the locals of a node
    /// of this factory. It is freed with the nodes.
    #[must_use]
    pub fn new_symbol_table(&self, name: &str, symbol: SymbolId) -> SymbolTable {
        self.with_heap(|heap| {
            let table = SymbolTable::new(heap);
            table.set(heap, name, symbol);
            table
        })
    }

    /// Counts a text (Go `f.textCount++`).
    pub(super) fn count_text(&self) {
        add(&self.text_count, 1);
    }

    /// `new_identifier` of an interned text.
    pub fn new_identifier_of(&self, text: Name) -> Node {
        self.count_text();
        self.make(SyntaxKind::Identifier, &[text.id()])
    }

    /// The word of a new text.
    pub(super) fn text(&self, text: &str) -> u32 {
        self.with_heap(|heap| heap.str(text)).bits()
    }

    /// The word of `text` for an update of `node`: Go compares the texts, so
    /// an equal text keeps its object.
    pub(super) fn same_text(&self, node: Node, text: &str) -> u32 {
        let old = node.literal_text();
        if old.as_str() == text {
            return old.bits();
        }
        self.text(text)
    }

    /// The word of a Go `[]*Node`.
    pub(super) fn raw_list(&self, nodes: &[Node]) -> u32 {
        if nodes.is_empty() {
            return 0;
        }
        self.new_node_list(nodes).bits()
    }

    /// The word of `nodes` for an update of `node`, whose first slot has the
    /// old nodes (Go `core.Same`).
    pub(super) fn same_raw_list(&self, node: Node, nodes: &[Node]) -> u32 {
        let old = NodeList::of(node.slot(0));
        if old.nodes().iter().eq(nodes.iter().copied()) {
            return old.bits();
        }
        self.raw_list(nodes)
    }

    // Go: ast.go:85 newNode
    /// A node of `kind` whose first slots are `slots`.
    #[inline(always)]
    pub(super) fn make<const N: usize>(&self, kind: SyntaxKind, slots: &[u32; N]) -> Node {
        self.make_with(kind, NodeBits::NONE, NodeFlags::NONE, slots)
    }

    #[inline(always)]
    pub(super) fn make_with<const N: usize>(
        &self,
        kind: SyntaxKind,
        bits: NodeBits,
        flags: NodeFlags,
        slots: &[u32; N],
    ) -> Node {
        self.make_as(kind, CLASS[usize::from(kind.0)], bits, flags, slots)
    }

    /// A new node. A node of the parser gets its parent links here, in one
    /// step with its fields: Go's `finishNode` sets them just after this.
    // PERF: for the most frequent kinds the size, the walk and the loop are
    // constants: a node is a few stores in a row. With that for all kinds
    // the constructors were 70 KB of code.
    #[inline(always)]
    fn make_as<const N: usize>(
        &self,
        kind: SyntaxKind,
        class: u8,
        bits: NodeBits,
        flags: NodeFlags,
        slots: &[u32; N],
    ) -> Node {
        if N != 0 && !is_frequent(kind) {
            return self.make_class(kind, class, bits, flags, slots);
        }
        match &self.memory {
            Some(memory) if matches!(self.parse, Parse::File(_)) => {
                self.make_linked(&memory.nodes, kind, class, bits, flags, slots)
            }
            _ => self.make_class(kind, class, bits, flags, slots),
        }
    }

    /// A node of a parsed file, with the parent links of its children.
    #[inline(always)]
    fn make_linked(
        &self,
        heap: &Bump,
        kind: SyntaxKind,
        class: u8,
        bits: NodeBits,
        flags: NodeFlags,
        slots: &[u32],
    ) -> Node {
        let node = new_node(heap, kind, class, bits, flags);
        let mut walk = WALK[usize::from(class) % WALK.len()];
        for (i, &word) in slots.iter().enumerate() {
            raw::store32(node.bits(), HEADER + 4 * i, word);
            node.adopt((walk & 15) as u32, word);
            walk >>= 4;
        }
        add(&self.node_count, 1);
        node
    }

    /// True when the constructors set the parent of the children.
    #[inline(always)]
    #[must_use]
    pub fn sets_parents(&self) -> bool {
        !matches!(self.parse, Parse::Synthetic)
    }

    /// True for a file whose nodes can have the ids of the thread
    /// (`Node::give_new_id`).
    #[inline(always)]
    #[must_use]
    pub fn is_static_file(&self) -> bool {
        matches!(self.parse, Parse::File(FileLife::Static))
    }

    #[inline(never)]
    fn make_class(
        &self,
        kind: SyntaxKind,
        class: u8,
        bits: NodeBits,
        flags: NodeFlags,
        slots: &[u32],
    ) -> Node {
        if let (Some(memory), true) = (&self.memory, self.sets_parents()) {
            // A factory of a parsed file has no hooks.
            let node = self.make_linked(&memory.nodes, kind, class, bits, flags, slots);
            if let Parse::Edited(ids) = &self.parse
                && kind != SyntaxKind::SourceFile
            {
                ids.borrow_mut().give_new(node);
            }
            return node;
        }
        let node = self.with_heap(|heap| new_node(heap, kind, class, bits, flags));
        for (i, &word) in slots.iter().enumerate() {
            raw::store32(node.bits(), HEADER + 4 * i, word);
        }
        if self.print_owned.get() {
            heaps::note_print_node(node);
        }
        add(&self.node_count, 1);
        if self.context.is_some() {
            // Go: printer/emitcontext.go:50 onCreate
            add_node_flags(node, NodeFlags::SYNTHESIZED);
        }
        node
    }

    // Go: ast.go:102 updateNode
    /// `node`, when its fields are `slots`. Else a new node with these
    /// fields and the flags and the position of `node`.
    pub(super) fn update(&self, node: Node, slots: &[u32]) -> Node {
        self.update_with(node, node.node_bits(), node.flags(), slots)
    }

    #[inline(never)]
    pub(super) fn update_with(
        &self,
        node: Node,
        bits: NodeBits,
        flags: NodeFlags,
        slots: &[u32],
    ) -> Node {
        let same = node.node_bits() == bits
            && node.flags() == flags
            && slots
                .iter()
                .enumerate()
                .all(|(i, &word)| node.slot(i) == word);
        if same {
            return node;
        }
        self.updated(node, node.class_byte(), bits, slots)
    }

    /// `update` for a kind that has a text.
    pub(super) fn update_text(&self, node: Node, slots: &[u32]) -> Node {
        let updated = self.update(node, slots);
        if updated != node {
            self.count_text();
        }
        updated
    }

    /// A new node of the kind of `node`, with other fields.
    fn updated(&self, node: Node, class: u8, bits: NodeBits, slots: &[u32]) -> Node {
        let updated = self.make_class(node.kind(), class, bits, NodeFlags::NONE, slots);
        self.update_node(updated, node)
    }

    /// A new node of the kind of `node`, with `slots`, all fields that a
    /// constructor sets.
    pub(super) fn copy_with(&self, node: Node, slots: &[u32]) -> Node {
        if has_text(node) {
            self.count_text();
        }
        self.updated(node, node.class_byte(), node.node_bits(), slots)
    }

    // Go: ast_generated.go Clone
    /// Go `node.Clone(f)`: a copy with the same children. The fields of the
    /// binder are not in it.
    #[must_use]
    pub fn clone_node(&self, node: Node) -> Node {
        if node.is_nil() {
            return node;
        }
        let copy = if is_source_file(node) {
            let copy =
                self.new_source_file_from(node, node.statement_list(), node.end_of_file_token());
            self.update_node(copy, node)
        } else {
            self.copy_with(node, NodeSlots::of(node).words())
        };
        if let Some(context) = self.context() {
            context.on_clone(copy, node);
        }
        copy
    }

    // Go: ast/ast.go:102 updateNode
    /// Copies `Flags` and `Loc` from `original` to a new `updated` node and
    /// runs the `OnUpdate` hook.
    fn update_node(&self, updated: Node, original: Node) -> Node {
        if updated != original {
            updated.set_flags(original.flags());
            set_node_loc(updated, original.loc());
            if let Some(context) = self.context() {
                context.on_update(updated, original);
            }
        }
        updated
    }
}

/// The fields of a node that its constructor sets.
pub(super) struct NodeSlots {
    words: [u32; 16],
    len: usize,
}

impl NodeSlots {
    pub(super) fn of(node: Node) -> Self {
        let mut slots = Self {
            words: [0; 16],
            len: usize::from(PARAMS[node.class()]),
        };
        for (i, word) in slots.words().iter_mut().enumerate() {
            *word = node.slot(i);
        }
        slots
    }

    pub(super) fn words(&mut self) -> &mut [u32] {
        &mut self.words[..self.len]
    }

    /// Sets a field, when the kind of `node` has it. `field` is its table in
    /// `ast_generated.rs`.
    fn set(&mut self, node: Node, field: &[u8; CLASSES], word: u32) {
        if let Some(offset) = usize::from(field[node.class()]).checked_sub(HEADER) {
            self.words[offset / 4] = word;
        }
    }

    /// No type parameters, type arguments, type and full signature, and no
    /// `?` or `!` after the name.
    pub(super) fn remove_types(&mut self, node: Node) {
        for field in [
            &POSTFIX_TOKEN,
            &TYPE_PARAMETER_LIST,
            &TYPE_ARGUMENT_LIST,
            &TYPE,
            &FULL_SIGNATURE,
        ] {
            self.set(node, field, 0);
        }
    }
}

impl NodeFactory {
    // Go: ast/ast_generated.go UpdateFunctionDeclaration, UpdateFunctionExpression,
    // UpdateArrowFunction, UpdateMethodDeclaration, UpdateConstructorDeclaration,
    // UpdateGetAccessorDeclaration, UpdateSetAccessorDeclaration
    /// The update of a function-like node after its types are erased: no type
    /// parameters, no type, no full signature and no postfix token. The
    /// asterisk or the name is not used for a kind that has none.
    pub fn update_function_like(
        &self,
        node: Node,
        modifiers: ModifierList,
        asterisk_token: Node,
        name: Node,
        parameters: NodeList,
        body: Node,
    ) -> Node {
        let mut slots = NodeSlots::of(node);
        slots.remove_types(node);
        slots.set(node, &MODIFIERS, modifiers.bits());
        slots.set(node, &ASTERISK_TOKEN, asterisk_token.bits());
        slots.set(node, &NAME, name.bits());
        slots.set(node, &PARAMETER_LIST, parameters.bits());
        slots.set(node, &BODY, body.bits());
        self.update(node, slots.words())
    }

    // Go: ast/ast_generated.go UpdateClassDeclaration, UpdateClassExpression
    /// The update of a class. The two kinds have the same fields.
    pub fn update_class_like(
        &self,
        node: Node,
        modifiers: ModifierList,
        name: Node,
        type_parameters: NodeList,
        heritage_clauses: NodeList,
        members: NodeList,
    ) -> Node {
        self.update_class_declaration(
            node,
            modifiers,
            name,
            type_parameters,
            heritage_clauses,
            members,
        )
    }

    /// `node` with other modifiers.
    pub(super) fn update_modifiers(&self, node: Node, modifiers: ModifierList) -> Node {
        let mut slots = NodeSlots::of(node);
        slots.set(node, &MODIFIERS, modifiers.bits());
        self.update(node, slots.words())
    }
}

/// The constructor of the kind of `node` counts a text.
fn has_text(node: Node) -> bool {
    LITERAL_TEXT[node.class()] != 0
        || matches!(
            node.kind(),
            SyntaxKind::Identifier | SyntaxKind::PrivateIdentifier
        )
}

// ── Lists ─────────────────────────────────────────────────────────────

impl NodeFactory {
    /// A list object. `last` is the word after the nodes, for a list that
    /// has one.
    fn make_list(&self, nodes: &[Node], loc: TextRange, last: Option<u32>) -> NodeList {
        let end = LIST_NODES + 4 + 4 * nodes.len();
        let h = self.with_heap(|heap| heap.alloc_bytes(end + 4 * usize::from(last.is_some())));
        let list = NodeList::of(h);
        list.set_pos(loc.pos());
        list.set_end(loc.end());
        let count = u32::try_from(nodes.len()).expect("a list is below 2^32 nodes");
        raw::store32(h, LIST_NODES, count);
        for (i, &node) in nodes.iter().enumerate() {
            Node::store(h, LIST_NODES + 4 + 4 * i, node);
        }
        if let Some(word) = last {
            raw::store32(h, end, word);
        }
        list
    }

    // Go: ast.go:128 NewNodeList
    #[must_use]
    pub fn new_node_list(&self, nodes: &[Node]) -> NodeList {
        self.new_node_list_with_loc(nodes, TextRange::undefined())
    }

    /// `new_node_list` and Go `list.Loc = loc`.
    #[must_use]
    pub fn new_node_list_with_loc(&self, nodes: &[Node], loc: TextRange) -> NodeList {
        self.make_list(nodes, loc, None)
    }

    /// Go `NewNodeList(nil)` at `loc`: the parser found no list
    /// (`NodeList::is_missing`).
    #[must_use]
    pub fn new_missing_node_list(&self, loc: TextRange) -> NodeList {
        self.make_list(&[], loc, Some(1))
    }

    // Go: ast.go:159 NewModifierList
    #[must_use]
    pub fn new_modifier_list(&self, nodes: &[Node]) -> ModifierList {
        self.new_modifier_list_with_loc(nodes, TextRange::undefined())
    }

    /// `new_modifier_list` and Go `list.Loc = loc`.
    #[must_use]
    pub fn new_modifier_list_with_loc(&self, nodes: &[Node], loc: TextRange) -> ModifierList {
        let flags = modifiers_to_flags(nodes).bits();
        ModifierList::of(self.make_list(nodes, loc, Some(flags)).bits())
    }

    /// Go `[]*Node` in the memory of this factory.
    #[must_use]
    pub fn new_node_slice(&self, nodes: &[Node]) -> NodeSlice {
        self.with_heap(|heap| NodeSlice::new(heap, nodes))
    }

    /// `Nodes::push` of a list.
    #[inline(never)]
    fn append(&self, list: Grow<Node>, node: Node) -> Grow<Node> {
        self.with_heap(|heap| list.push(heap, node))
    }

    /// `Nodes::extend` of a list.
    #[inline(never)]
    fn append_all(&self, list: Grow<Node>, nodes: &[Node]) -> Grow<Node> {
        self.with_heap(|heap| nodes.iter().fold(list, |list, &node| list.push(heap, node)))
    }
}

/// Go `[]*ast.Node` that `append` grows. The nodes are in the memory of the
/// factory that `push` gets, so nothing is freed with the value: a `Vec`
/// costs more code in each function that has one.
///
/// It is not `Clone`: a copy would see the nodes of a later `push`.
#[derive(Debug, Default)]
pub struct Nodes(Grow<Node>);

impl Nodes {
    #[must_use]
    pub const fn new() -> Self {
        Self(List::NIL)
    }

    /// Go `[]*ast.Node{...}`, and Go `slices.Clone`.
    #[must_use]
    pub fn of(f: &NodeFactory, nodes: &[Node]) -> Self {
        Self(f.append_all(List::NIL, nodes))
    }

    /// Go `core.Filter`.
    #[must_use]
    pub fn filter(f: &NodeFactory, nodes: &[Node], keep: &mut dyn FnMut(Node) -> bool) -> Self {
        let mut kept = Self::new();
        for &node in nodes {
            if keep(node) {
                kept.push(f, node);
            }
        }
        kept
    }

    /// Go `nodes = append(nodes, node)`.
    #[inline(always)]
    pub fn push(&mut self, f: &NodeFactory, node: Node) {
        self.0 = f.append(self.0, node);
    }

    /// Go `if node != nil { nodes = append(nodes, node) }`.
    pub fn push_some(&mut self, f: &NodeFactory, node: Node) {
        if node.is_some() {
            self.push(f, node);
        }
    }

    /// The result of the visit of one node of a list: a SyntaxList gives its
    /// children, and nil gives nothing.
    pub fn push_visited(&mut self, f: &NodeFactory, visited: Node) {
        if visited.kind() == SyntaxKind::SyntaxList {
            self.extend(f, &visited.syntax_children());
        } else {
            self.push_some(f, visited);
        }
    }

    /// Go `nodes = append(nodes, more...)`.
    #[inline(always)]
    pub fn extend(&mut self, f: &NodeFactory, more: &[Node]) {
        self.0 = f.append_all(self.0, more);
    }

    /// Go `slices.Insert(nodes, 0, node)`.
    pub fn push_front(&mut self, f: &NodeFactory, node: Node) {
        let mut nodes = Self::of(f, &[node]);
        nodes.extend(f, self);
        *self = nodes;
    }

    /// Go `nodes = nodes[:0]`.
    pub fn clear(&mut self) {
        *self = Self::new();
    }
}

impl std::ops::Deref for Nodes {
    type Target = [Node];
    #[inline]
    fn deref(&self) -> &[Node] {
        &self.0
    }
}

impl IntoIterator for Nodes {
    type Item = Node;
    type IntoIter = NodeSliceIter;
    #[inline]
    fn into_iter(self) -> NodeSliceIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Nodes {
    type Item = &'a Node;
    type IntoIter = std::slice::Iter<'a, Node>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

// ── Constructors that are not generated ───────────────────────────────

impl NodeFactory {
    // Go: ast/ast.go:2446 NewSourceFile
    /// A SourceFile node of a synthetic tree. For a parsed file see
    /// `new_parsed_source_file`.
    pub fn new_source_file(
        &self,
        parse_options: &SourceFileParseOptions,
        text: impl Into<FileText>,
        statements: NodeList,
        end_of_file_token: Node,
    ) -> Node {
        let node = self.new_parsed_source_file(statements, end_of_file_token);
        let info = SourceFileInfo {
            parse_options: parse_options.clone(),
            text: text.into(),
            ..SourceFileInfo::default()
        };
        self.set_source_file(node, Arc::new(info), Node::NIL);
        node
    }

    /// The SourceFile node of a parsed file. `register_source_file` gives it
    /// the data of the file.
    pub fn new_parsed_source_file(&self, statements: NodeList, end_of_file_token: Node) -> Node {
        self.make(
            SyntaxKind::SourceFile,
            &[statements.bits(), end_of_file_token.bits()],
        )
    }

    fn set_source_file(&self, node: Node, info: Arc<SourceFileInfo>, original: Node) {
        debug_assert!(is_synthetic_node(node), "a parsed file has its own data");
        set_factory_file(node, info, original);
        match &self.memory {
            Some(memory) => memory.note_factory_file(node),
            None => heaps::note_factory_file(node),
        }
    }

    /// Go `f.NewSourceFile(node.parseOptions, node.text, statements,
    /// endOfFileToken)` and `updated.copyFrom(node)`.
    #[must_use]
    pub fn new_source_file_from(
        &self,
        node: Node,
        statements: NodeList,
        end_of_file_token: Node,
    ) -> Node {
        let updated = self.new_parsed_source_file(statements, end_of_file_token);
        let info = Arc::clone(&source_file(node).info);
        self.set_source_file(updated, info, node);
        updated.set_flags(node.flags());
        updated
    }

    // Go: ast/ast.go:2549 UpdateSourceFile
    #[must_use]
    pub fn update_source_file(
        &self,
        node: Node,
        statements: NodeList,
        end_of_file_token: Node,
    ) -> Node {
        if statements == node.statement_list() && end_of_file_token == node.end_of_file_token() {
            return node;
        }
        let updated = self.new_source_file_from(node, statements, end_of_file_token);
        self.update_node(updated, node)
    }

    // Go: ast/ast.go:3042 NewCommentRange
    #[must_use]
    pub fn new_comment_range(
        &self,
        kind: SyntaxKind,
        pos: i32,
        end: i32,
        has_trailing_new_line: bool,
    ) -> CommentRange {
        CommentRange {
            text_range: TextRange::new(pos, end),
            kind,
            has_trailing_new_line,
        }
    }

    // Go: ast/ast.go:1599 NewModifier
    pub fn new_modifier(&self, kind: SyntaxKind) -> Node {
        self.new_token(kind)
    }

    // Go: ast/ast_generated.go:2333 NewJSTypeAliasDeclaration
    pub fn new_js_type_alias_declaration(
        &self,
        modifiers: ModifierList,
        name: Node,
        type_parameters: NodeList,
        type_node: Node,
    ) -> Node {
        self.make(
            SyntaxKind::JsTypeAliasDeclaration,
            &[
                modifiers.bits(),
                name.bits(),
                type_parameters.bits(),
                type_node.bits(),
            ],
        )
    }

    // Go: ast/ast_generated.go:2595 NewJSImportDeclaration
    pub fn new_js_import_declaration(
        &self,
        modifiers: ModifierList,
        import_clause: Node,
        module_specifier: Node,
        attributes: Node,
    ) -> Node {
        self.make(
            SyntaxKind::JsImportDeclaration,
            &[
                modifiers.bits(),
                import_clause.bits(),
                module_specifier.bits(),
                attributes.bits(),
            ],
        )
    }

    // Go: ast/ast_generated.go:8718 NewJSDocParameterOrPropertyTag
    #[allow(clippy::too_many_arguments)]
    pub fn new_js_doc_parameter_or_property_tag(
        &self,
        kind: SyntaxKind,
        tag_name: Node,
        name: Node,
        is_bracketed: bool,
        type_expression: Node,
        is_name_first: bool,
        comment: NodeList,
    ) -> Node {
        // The slots are the children in Go's order.
        let (class, first, second) = if is_name_first {
            (NAME_FIRST, name, type_expression)
        } else {
            (TYPE_FIRST, type_expression, name)
        };
        self.make_as(
            kind,
            class,
            NodeBits::IS_BRACKETED.when(is_bracketed),
            NodeFlags::NONE,
            &[tag_name.bits(), first.bits(), second.bits(), comment.bits()],
        )
    }
}

/// Go `node.AsImportAttributes().Attributes`.
///
/// # Panics
///
/// For another kind, as Go. `Node::attribute_list` gives nil.
pub(crate) fn import_attributes_list(node: Node) -> NodeList {
    assert!(
        node.kind() == SyntaxKind::ImportAttributes,
        "AsImportAttributes called on {:?}",
        node.kind()
    );
    node.attribute_list()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_nodes_read_like_go_nodes() {
        let f = NodeFactory::new();
        let this = f.new_keyword_expression(SyntaxKind::ThisKeyword);
        let name = f.new_identifier("x");
        let access = f.new_property_access_expression(
            this,
            Node::NIL,
            name,
            NodeFlags::OPTIONAL_CHAIN | NodeFlags::SYNTHESIZED,
        );

        // Go `newNode`: undefined loc, nil parent, and only OptionalChain kept.
        assert_eq!(access.kind(), SyntaxKind::PropertyAccessExpression);
        assert_eq!(access.flags(), NodeFlags::OPTIONAL_CHAIN);
        assert_eq!(access.loc(), TextRange::undefined());
        assert!(access.parent().is_nil());
        // Children keep their identity, like Go pointers.
        assert_eq!(access.expression(), this);
        assert_eq!(access.name(), name);
        assert_eq!(name.text(), "x");

        // Go field writes after creation.
        set_node_parent(this, access);
        assert_eq!(this.parent(), access);
        set_node_loc(access, TextRange::new(3, 7));
        assert_eq!(access.pos(), 3);

        let sig =
            f.new_index_signature_declaration(ModifierList::NIL, f.new_node_list(&[]), Node::NIL);
        assert!(sig.type_().is_nil());
        assert_eq!(f.node_count(), 4);
        assert_eq!(f.text_count(), 1);
    }

    #[test]
    fn literal_flags_are_masked_like_go() {
        let f = NodeFactory::new();
        let s = f.new_string_literal("a", TokenFlags(-1));
        assert_eq!(s.token_flags(), TokenFlags::STRING_LITERAL_FLAGS);
        let list = f.new_node_list(&[s]);
        assert_eq!(list.loc(), TextRange::undefined());
        assert_eq!(list.nodes().get(0), s);
    }

    /// Go `updateNode`: the same fields give the old node. Other fields give
    /// a node with the flags and range of the old one.
    #[test]
    fn an_update_makes_a_node_only_for_a_change() {
        let f = NodeFactory::new();
        let (x, y) = (f.new_identifier("x"), f.new_identifier("y"));
        let old = f.new_parenthesized_expression(x);
        set_node_loc(old, TextRange::new(1, 4));
        set_node_flags(old, NodeFlags::AWAIT_CONTEXT);
        assert_eq!(f.update_parenthesized_expression(old, x), old);
        let new = f.update_parenthesized_expression(old, y);
        assert!(new != old && new.expression() == y && old.expression() == x);
        assert_eq!((new.loc(), new.flags()), (old.loc(), old.flags()));
        // An update of an empty text list compares the texts.
        let link = f.new_js_doc_link(x, "a");
        assert_eq!(f.update_js_doc_link(link, x, "a"), link);
        assert_ne!(f.update_js_doc_link(link, x, "b"), link);
    }

    /// A factory SourceFile has its own data, as in Go: a write to it does
    /// not change the file that it comes from.
    #[test]
    fn a_factory_source_file_has_its_own_data() {
        let f = NodeFactory::new();
        let root = node::tests::parse("export const a = 1;");
        let new = f.update_source_file(root, f.new_node_list(&[]), root.end_of_file_token());
        assert_ne!(new, root);
        assert_eq!(source_file_file_name(new), "/a.tsx");
        assert_eq!(&*source_file_text(new), "export const a = 1;");
        update_source_file_info(new, |info| info.is_declaration_file = true);
        assert!(source_file_info(new).is_declaration_file);
        assert!(!source_file_info(root).is_declaration_file);
        assert_eq!(source_file_ecma_line_map(new).to_vec(), vec![0]);
    }
}
