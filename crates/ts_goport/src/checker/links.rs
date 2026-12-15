//! The links of a checker: what it knows about each symbol and node. Port
//! of `checker/links.go` (tsgo#4329, ts#64711) and of the link stores of
//! `checker.go`.
//!
//! PORT: Go has a map from the symbol or node to a struct for each kind of
//! links. Here a struct is an object of the checker's heap, and `Links`
//! finds it in one of three ways:
//! - `ValueSymbolLinks` is a part of the symbol object. The first checker
//!   that asks for the links of a symbol takes them (`SymbolId::links_state`
//!   has its number). Another checker keeps a record of its own, as a Go
//!   checker has no links for a symbol of another checker;
//! - the symbol, type and signature of a node, and the type of a literal, are
//!   entries of four tables, by the id of the node (`Node::id`);
//! - each other struct is a `LinkRecord` in the chain of its symbol
//!   (`ValueSymbolLinks::extra`) or node (`Links::node_records`). A chain
//!   has one or two records.
//!
//! A `find_` method gives a nil handle when the struct does not exist, and
//! a nil handle reads as zeros. The other methods make the struct, as Go
//! `Get` does. All access is through the methods of `Checker` here. Only
//! the state of one checker, which checkers never share, goes out as a
//! reference (`source_file_links`, `symbol_container_links`).

use crate::checker::emit_resolver_p1::JSXLinks;
use crate::prelude::*;
use goport_cell::index::IndexTable;
use goport_cell::list::Word;
use std::sync::atomic::{AtomicU32, Ordering};

// ── Records ───────────────────────────────────────────────────────────

goport_cell::heap_struct! {
    /// The start of every `LinkRecord`.
    pub struct LinkChain: (8) {
        next, set_next: LinkChain = 0;
        kind, set_kind: u8 = 4;
        // Bytes 5 to 7 are for small fields of the record.
    }
}

/// A struct that hangs on a symbol or a node. Its first 8 bytes are a
/// `LinkChain`.
pub trait LinkRecord: Word {
    /// Tells the records of one chain apart. Not 0.
    const KIND: u8;
    const SIZE: usize;
}

macro_rules! link_records {
    ($($name:ident = $kind:literal,)*) => {$(
        impl LinkRecord for $name {
            const KIND: u8 = $kind;
            const SIZE: usize = $name::BYTES;
        }
    )*};
}

link_records! {
    // Of a symbol.
    ValueSymbolExtra = 1,
    DeferredSymbolLinks = 2,
    AliasSymbolLinks = 3,
    ModuleSymbolLinks = 4,
    ReverseMappedSymbolLinks = 5,
    LateBoundLinks = 6,
    ExportTypeLinks = 7,
    MembersAndExportsLinks = 8,
    TypeAliasLinks = 9,
    DeclaredTypeLinks = 10,
    SpreadLinks = 11,
    VarianceLinks = 12,
    MarkedAssignmentSymbolLinks = 13,
    ContainingSymbolPlace = 14,
    // Of a node.
    NodeLinks = 20,
    TypeNodeLinks = 21,
    SignatureLinks = 22,
    AssertionLinks = 23,
    ArrayLiteralLinks = 24,
    SwitchStatementLinks = 25,
    JsxElementLinks = 26,
    ComputedNameNodeLinks = 27,
    EnumMemberPlace = 28,
    SourceFilePlace = 29,
    JSXLinks = 30,
}

/// The record of type `T` in `chain`, or nil.
#[inline]
fn find<T: LinkRecord>(chain: LinkChain) -> T {
    // PERF: most symbols and nodes have no record, or one.
    let record = if chain.is_nil() || chain.kind() == T::KIND {
        chain
    } else {
        find_next(chain, T::KIND)
    };
    T::from_bits(record.bits())
}

#[inline(never)]
fn find_next(mut record: LinkChain, kind: u8) -> LinkChain {
    while record.is_some() && record.kind() != kind {
        record = record.next();
    }
    record
}

/// A new record of zeros before `next`.
#[inline(never)]
fn add(heap: &Bump, next: LinkChain, kind: u8, size: usize) -> LinkChain {
    let record = LinkChain::of(heap.alloc_bytes(size));
    record.set_next(next);
    record.set_kind(kind);
    record
}

/// `links.extra` gets a record of type `T` when it has none.
#[inline]
fn find_or_add<T: LinkRecord>(heap: &Bump, links: ValueSymbolLinks) -> T {
    let found: T = find(links.extra());
    if found.to_bits() != 0 {
        return found;
    }
    let record = add(heap, links.extra(), T::KIND, T::SIZE);
    links.set_extra(record);
    T::from_bits(record.bits())
}

impl MembersAndExportsLinks {
    /// Go `links[kind]`.
    #[must_use]
    pub fn table(self, kind: MembersOrExportsResolutionKind) -> SymbolTable {
        if kind == MembersOrExportsResolutionKind::RESOLVED_EXPORTS {
            self.exports()
        } else {
            self.members()
        }
    }

    pub fn set_table(self, kind: MembersOrExportsResolutionKind, table: SymbolTable) {
        if kind == MembersOrExportsResolutionKind::RESOLVED_EXPORTS {
            self.set_exports(table);
        } else {
            self.set_members(table);
        }
    }
}

impl ModuleSymbolLinks {
    /// Go `links.typeOnlyExportStarMap[name]`.
    #[must_use]
    pub fn type_only_export_star(self, name: TableKey<'_>) -> Node {
        let stars = self.type_only_export_star_map();
        match name.name() {
            // Few modules have one.
            Some(name) if stars.is_some() => stars.get(name.0).declaration(),
            _ => Node::NIL,
        }
    }
}

impl ValueSymbolLinks {
    // Go: checker/types.go:203 getNameType
    #[inline]
    #[must_use]
    pub fn name_type(self) -> TypeId {
        find::<ValueSymbolExtra>(self.extra()).name_type()
    }

    // Go: checker/types.go:196 getWriteType
    #[inline]
    #[must_use]
    pub fn write_type(self) -> TypeId {
        find::<ValueSymbolExtra>(self.extra()).write_type()
    }

    // Go: checker/types.go:210 getContainingType
    #[inline]
    #[must_use]
    pub fn containing_type(self) -> TypeId {
        find::<ValueSymbolExtra>(self.extra()).containing_type()
    }

    // Go: checker/types.go:227 setNameType
    pub fn set_name_type(self, heap: &Bump, t: TypeId) {
        if let Some(extra) = self.extra_for(heap, t) {
            extra.set_name_type(t);
        }
    }

    // Go: checker/types.go:217 setWriteType
    pub fn set_write_type(self, heap: &Bump, t: TypeId) {
        if let Some(extra) = self.extra_for(heap, t) {
            extra.set_write_type(t);
        }
    }

    // Go: checker/types.go:237 setContainingType
    pub fn set_containing_type(self, heap: &Bump, t: TypeId) {
        if let Some(extra) = self.extra_for(heap, t) {
            extra.set_containing_type(t);
        }
    }

    /// The extra record to write `t` to: none when it has no record and `t`
    /// is nil.
    fn extra_for(self, heap: &Bump, t: TypeId) -> Option<ValueSymbolExtra> {
        if t.is_some() {
            return Some(find_or_add(heap, self));
        }
        let extra: ValueSymbolExtra = find(self.extra());
        extra.is_some().then_some(extra)
    }
}

// ── Links ─────────────────────────────────────────────────────────────

// The state of `ValueSymbolLinks`: the number of its checker times
// `CHECKER`, and these bits.
const CHECKER: u32 = 1 << 6;
/// The symbol has its id (`Checker::value_symbol_links`).
const HAS_ID: u32 = 1 << 5;
/// Go `SymbolReferenceLinks.referenceKinds`. PORT: Go keeps all flags of
/// the references, but its readers only ask for these three groups.
const REFERENCE_KINDS: [(u32, SymbolFlags); 3] = [
    (1 << 2, SymbolFlags::VARIABLE),
    (1 << 3, SymbolFlags::TYPE_PARAMETER),
    (1 << 4, OTHER_REFERENCES),
];
const OTHER_REFERENCES: SymbolFlags =
    SymbolFlags(!(SymbolFlags::VARIABLE.0 | SymbolFlags::TYPE_PARAMETER.0));
/// `Checker::optional_parameter`, a `Tristate`.
const OPTIONAL_PARAMETER: u32 = 3;
/// The kinds of symbols that have a type for `Checker::get_type_of_symbol`.
pub(crate) const TYPED: SymbolFlags =
    SymbolFlags((SymbolFlags::VALUE.0 | SymbolFlags::ALIAS.0) & !SymbolFlags::OBJECT_LITERAL.0);

/// The number of the last checker. A number is not used again, so the links
/// of a dead checker stay with their symbols and no other checker reads them.
static LAST_CHECKER: AtomicU32 = AtomicU32::new(0);

/// The links of one checker (see the module doc).
pub struct Links {
    /// `ValueSymbolLinks::state` of a symbol of this checker that has its id.
    state: u32,
    ids: SymbolIdGenerator,
    /// The `ValueSymbolLinks` of each symbol whose own links another checker
    /// has (`other_index`). Their `id` is the state of the owner.
    others: IndexTable,
    /// Go `symbolNodeLinks`: `SymbolNodeLinks.resolvedSymbol`.
    node_symbols: IndexTable,
    /// Go `typeNodeLinks`: `TypeNodeLinks.resolvedType`.
    node_types: IndexTable,
    /// Go `signatureLinks`: `SignatureLinks.resolvedSignature`.
    node_signatures: IndexTable,
    /// The types of literals (`Checker::linked_literal_type`).
    node_literals: IndexTable,
    /// The `LinkChain` of each node.
    node_records: IndexTable,
    /// Links with data that Rust owns. A record of the symbol or node has
    /// their place (`place_in`).
    source_files: Vec<SourceFileLinks>,
    enum_members: Vec<EvaluatorResult>,
    containers: Vec<ContainingSymbolLinks>,
}

/// The index of `symbol` in `Links::others`. Nil has one too: 0 is no index.
// PERF: from the handle, so it needs no field and no hash. Two symbols never
// start in the same `SymbolId::BYTES`.
#[inline(always)]
fn other_index(symbol: SymbolId) -> u32 {
    symbol.bits() / const { goport_cell::heap::units(SymbolId::BYTES) } + 1
}

impl Default for Links {
    fn default() -> Self {
        let number = LAST_CHECKER.fetch_add(1, Ordering::Relaxed) + 1;
        assert!(number < u32::MAX / CHECKER, "too many checkers");
        Self {
            state: number * CHECKER + HAS_ID,
            ids: SymbolIdGenerator::default(),
            others: IndexTable::default(),
            node_symbols: IndexTable::default(),
            node_types: IndexTable::default(),
            node_signatures: IndexTable::default(),
            node_literals: IndexTable::default(),
            node_records: IndexTable::default(),
            source_files: Vec::new(),
            enum_members: Vec::new(),
            containers: Vec::new(),
        }
    }
}

impl Links {
    /// The number of the checker, from 1.
    pub(crate) fn number(&self) -> u32 {
        self.state / CHECKER
    }

    /// The links of `symbol`. Gives no id: Go's other stores have the
    /// pointer of the symbol as the key.
    #[inline]
    fn of(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = symbol.links();
        // The same number, with any bits.
        if links.state() ^ self.state < CHECKER {
            links
        } else {
            self.other(heap, symbol)
        }
    }

    /// Go `symbolLinkStore.Get` (`Checker::value_symbol_links`).
    #[inline]
    fn value(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = symbol.links();
        // PERF: one test for the number and `HAS_ID`.
        if links.state() ^ self.state < HAS_ID {
            links
        } else {
            self.other_value(heap, symbol)
        }
    }

    /// `of` for a symbol whose links this checker does not have.
    // PERF: a checker of `--fast` reads such a symbol as often as its own.
    #[inline(never)]
    fn other(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = self.find_other(symbol);
        if links.state() ^ self.state < CHECKER {
            links
        } else {
            self.take(heap, symbol)
        }
    }

    /// `value` for a symbol whose links this checker does not have, or that
    /// has no id.
    #[inline(never)]
    fn other_value(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = self.find_other(symbol);
        if links.state() ^ self.state < HAS_ID {
            links
        } else {
            self.first_value(heap, symbol)
        }
    }

    /// The record of `symbol` in `others`, or nil.
    #[inline(always)]
    fn find_other(&self, symbol: SymbolId) -> ValueSymbolLinks {
        let links = ValueSymbolLinks::of(self.others.get(other_index(symbol)));
        // Another owner: this memory was a symbol of a checker that is gone.
        if links.id() ^ symbol.links_state() < CHECKER {
            links
        } else {
            ValueSymbolLinks::NIL
        }
    }

    /// The first `of` for `symbol`: takes its links when no checker has
    /// them, else makes a record in `others`.
    #[cold]
    #[inline(never)]
    fn take(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let state = self.state - HAS_ID;
        if symbol.is_some()
            && symbol.links_state() == 0
            && symbol.publish_links_state(state) == state
        {
            return symbol.links();
        }
        // The nil symbol has links in Go too.
        let links = ValueSymbolLinks::alloc(heap);
        links.set_id(symbol.links_state());
        links.set_state(state);
        self.others.set(heap, other_index(symbol), links.bits());
        links
    }

    #[cold]
    #[inline(never)]
    fn first_value(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = self.of(heap, symbol);
        self.ids.get_symbol_id(symbol);
        links.set_state(links.state() | HAS_ID);
        links
    }

    /// `symbol` is a new symbol of this checker. PERF: `of` needs no
    /// compare-and-swap for it.
    #[inline]
    fn own(&self, symbol: SymbolId) {
        symbol.links().set_state(self.state - HAS_ID);
    }

    /// Go `symbolLinkStore.Get` of a new symbol of this checker, with an id
    /// of `ids`.
    #[inline]
    fn own_value(&self, symbol: SymbolId, id: u32) -> ValueSymbolLinks {
        let links = symbol.links();
        links.set_id(id);
        links.set_state(self.state);
        links
    }
}

// ── The stores of a checker ───────────────────────────────────────────

/// Go `c.<name>.Get(symbol)` and, for a reader, `find_<name>`.
macro_rules! symbol_records {
    ($($(#[$meta:meta])* $get:ident, $find:ident: $record:ty;)*) => {
        impl Checker {$(
            $(#[$meta])*
            pub fn $get(&self, symbol: SymbolId) -> $record {
                find_or_add(&self.heap, self.links.of(&self.heap, symbol))
            }
            #[inline]
            pub fn $find(&self, symbol: SymbolId) -> $record {
                find(self.links.of(&self.heap, symbol).extra())
            }
        )*}
    };
}

symbol_records! {
    /// PORT: in one record with the extra fields of `ValueSymbolLinks`.
    mapped_symbol_links, find_mapped_symbol_links: ValueSymbolExtra;
    deferred_symbol_links, find_deferred_symbol_links: DeferredSymbolLinks;
    alias_symbol_links, find_alias_symbol_links: AliasSymbolLinks;
    module_symbol_links, find_module_symbol_links: ModuleSymbolLinks;
    reverse_mapped_symbol_links, find_reverse_mapped_symbol_links: ReverseMappedSymbolLinks;
    late_bound_links, find_late_bound_links: LateBoundLinks;
    export_type_links, find_export_type_links: ExportTypeLinks;
    members_and_exports_links, find_members_and_exports_links: MembersAndExportsLinks;
    type_alias_links, find_type_alias_links: TypeAliasLinks;
    declared_type_links, find_declared_type_links: DeclaredTypeLinks;
    spread_links, find_spread_links: SpreadLinks;
    variance_links, find_variance_links: VarianceLinks;
    marked_assignment_symbol_links, find_marked_assignment_symbol_links:
        MarkedAssignmentSymbolLinks;
}

/// As `symbol_records!`, for nodes.
macro_rules! node_records {
    ($($(#[$meta:meta])* $get:ident, $find:ident: $record:ty;)*) => {
        impl Checker {$(
            $(#[$meta])*
            pub fn $get(&mut self, node: Node) -> $record {
                self.node_record(node)
            }
            #[inline]
            pub fn $find(&self, node: Node) -> $record {
                find(self.node_chain(node))
            }
        )*}
    };
}

node_records! {
    node_links, find_node_links: NodeLinks;
    /// Not `resolvedType`: see `linked_type`.
    type_node_links, find_type_node_links: TypeNodeLinks;
    /// Not `resolvedSignature`: see `linked_signature`.
    signature_links, find_signature_links: SignatureLinks;
    assertion_links, find_assertion_links: AssertionLinks;
    array_literal_links, find_array_literal_links: ArrayLiteralLinks;
    switch_statement_links, find_switch_statement_links: SwitchStatementLinks;
    jsx_element_links, find_jsx_element_links: JsxElementLinks;
    computed_name_links, find_computed_name_links: ComputedNameNodeLinks;
    /// Go `EmitResolverLinks.jsxLinks`.
    jsx_links, find_jsx_links: JSXLinks;
}

impl Checker {
    // Go: checker/links.go:42 symbolLinkStore
    /// Go `valueSymbolLinks.Get(symbol)`. Go keys this store by the symbol's
    /// id, so each `Get`, `TryGet` and `Has` gives a symbol that has no id a
    /// block id of the store's generator first (`SymbolIdGenerator`,
    /// `BLOCK_ID_OFFSET` + n). Only the explicit `ast.GetSymbolId` calls give
    /// global ids. A late-bound name holds the id of its unique symbol
    /// (`__@k@<id>`, Go `getESSymbolLikeTypeForNode`): the node builder
    /// counts the length of that name toward truncation, and
    /// `compare_symbols` compares such names as text. So call this where Go
    /// reads the store, in Go's order, also when only the id is needed.
    #[inline]
    pub fn value_symbol_links(&self, symbol: SymbolId) -> ValueSymbolLinks {
        self.links.value(&self.heap, symbol)
    }

    /// The type of `symbol` when a short test finds it: the links in the
    /// symbol are those of this checker, and have the type.
    #[inline(always)]
    pub fn known_type_of_symbol(&self, symbol: SymbolId) -> Option<TypeId> {
        let links = symbol.links();
        if links.state() ^ self.links.state >= HAS_ID || !symbol.flags().intersects(TYPED) {
            return None;
        }
        let t = links.resolved_type();
        t.is_some().then_some(t)
    }

    /// `value_symbol_links` that gives no id: for a read that Go does not
    /// make, or that Go makes after another one of the same symbol.
    #[inline]
    pub fn value_symbol_links_without_id(&self, symbol: SymbolId) -> ValueSymbolLinks {
        self.links.of(&self.heap, symbol)
    }

    /// Go `valueSymbolLinks.Get` of a symbol that this checker made just now.
    #[inline]
    pub(crate) fn new_value_symbol_links(&self, symbol: SymbolId) -> ValueSymbolLinks {
        self.new_value_symbol_links_with_id(symbol, self.take_symbol_id())
    }

    /// `new_value_symbol_links` with an id that `take_symbol_id` gave.
    #[inline]
    pub(crate) fn new_value_symbol_links_with_id(
        &self,
        symbol: SymbolId,
        id: u32,
    ) -> ValueSymbolLinks {
        self.links.own_value(symbol, id)
    }

    /// The id that the next new symbol gets. For a symbol that is made later
    /// than in Go: call this where Go makes it.
    #[inline]
    pub(crate) fn take_symbol_id(&self) -> u32 {
        self.links.ids.next_id()
    }

    /// `take_symbol_id` for `n` symbols (`SymbolIdGenerator::next_ids`).
    #[inline]
    pub(crate) fn take_symbol_ids(&self, n: u32, add: impl FnMut(u32, u32)) {
        self.links.ids.next_ids(n, add);
    }

    /// Notes that `symbol` is a new symbol of this checker.
    #[inline]
    pub(crate) fn own_symbol(&self, symbol: SymbolId) {
        self.links.own(symbol);
    }

    /// Go `symbolReferenceLinks.Get(symbol).referenceKinds`.
    #[must_use]
    pub fn reference_kinds(&self, symbol: SymbolId) -> SymbolFlags {
        let state = self.links.of(&self.heap, symbol).state();
        let mut kinds = SymbolFlags::NONE;
        for (bit, flags) in REFERENCE_KINDS {
            if state & bit != 0 {
                kinds |= flags;
            }
        }
        kinds
    }

    /// Go `symbolReferenceLinks.Get(symbol).referenceKinds |= meaning`.
    pub fn add_reference_kinds(&self, symbol: SymbolId, meaning: SymbolFlags) {
        let links = self.links.of(&self.heap, symbol);
        let mut state = links.state();
        for (bit, flags) in REFERENCE_KINDS {
            if meaning.intersects(flags) {
                state |= bit;
            }
        }
        links.set_state(state);
    }

    /// PORT: no Go counterpart. The memo of
    /// `parameter_declaration_is_optional`.
    #[inline]
    pub(crate) fn optional_parameter(&self, symbol: SymbolId) -> Tristate {
        match self.links.of(&self.heap, symbol).state() & OPTIONAL_PARAMETER {
            0 => Tristate::Unknown,
            1 => Tristate::False,
            _ => Tristate::True,
        }
    }

    pub(crate) fn set_optional_parameter(&self, symbol: SymbolId, value: Tristate) {
        let links = self.links.of(&self.heap, symbol);
        links.set_state(links.state() & !OPTIONAL_PARAMETER | value as u32);
    }

    /// Go `nodeLinks.Get(node).flags |= flags`.
    pub fn add_node_check_flags(&mut self, node: Node, flags: NodeCheckFlags) {
        let links = self.node_links(node);
        links.set_flags(links.flags() | flags);
    }

    // Go: checker/links.go:16 nodeLinkStore
    // PORT: Go gives each node of a read an id (`NodeIdGenerator`). Here only
    // a write does: no node id reaches output. Nil has no links.
    /// Go `symbolNodeLinks.Get(node).resolvedSymbol`: the symbol that the
    /// node refers to, or nil.
    // Who finds no symbol gets it and links it, or reports an error. So a
    // missing symbol is no `lazy::touch`. Each check of a name links one.
    #[inline]
    pub fn linked_symbol(&self, node: Node) -> SymbolId {
        SymbolId::of(self.links.node_symbols.get(node.known_id()))
    }

    pub fn link_symbol(&mut self, node: Node, symbol: SymbolId) {
        lazy::overwrites(self.linked_symbol(node), symbol);
        self.links
            .node_symbols
            .set(&self.heap, node.id(), symbol.bits());
    }

    /// Go `typeNodeLinks.Get(node).resolvedType`.
    #[inline]
    pub fn linked_type(&self, node: Node) -> TypeId {
        lazy::seen(TypeId::of(self.links.node_types.get(node.known_id())))
    }

    pub fn link_type(&mut self, node: Node, t: TypeId) {
        lazy::replaces(self.linked_type(node), t);
        self.links.node_types.set(&self.heap, node.id(), t.bits());
    }

    /// Go `signatureLinks.Get(node).resolvedSignature`.
    #[inline]
    pub fn linked_signature(&self, node: Node) -> SignatureId {
        let signature = SignatureId::of(self.links.node_signatures.get(node.known_id()));
        // The marker of a resolution that runs now is no value.
        if signature.is_nil() || signature == self.resolving_signature {
            lazy::touch();
        }
        signature
    }

    pub fn link_signature(&mut self, node: Node, signature: SignatureId) {
        let old = self.linked_signature(node);
        if old != self.resolving_signature {
            lazy::replaces(old, signature);
        }
        self.links
            .node_signatures
            .set(&self.heap, node.id(), signature.bits());
    }

    /// The type of a string or numeric literal expression, or nil.
    // PERF: a literal is checked about 4 times, and Go looks up its text each
    // time.
    #[inline]
    pub fn linked_literal_type(&self, node: Node) -> TypeId {
        TypeId::of(self.links.node_literals.get(node.known_id()))
    }

    pub fn link_literal_type(&mut self, node: Node, t: TypeId) {
        self.links
            .node_literals
            .set(&self.heap, node.id(), t.bits());
    }

    #[inline]
    fn node_chain(&self, node: Node) -> LinkChain {
        LinkChain::of(self.links.node_records.get(node.known_id()))
    }

    #[inline]
    fn node_record<T: LinkRecord>(&mut self, node: Node) -> T {
        let found: T = find(self.node_chain(node));
        if found.to_bits() != 0 {
            return found;
        }
        T::from_bits(self.add_node_record(node, T::KIND, T::SIZE).bits())
    }

    #[inline(never)]
    fn add_node_record(&mut self, node: Node, kind: u8, size: usize) -> LinkChain {
        let record = add(&self.heap, self.node_chain(node), kind, size);
        self.links
            .node_records
            .set(&self.heap, node.id(), record.bits());
        record
    }

    /// Go `sourceFileLinks.Get(file)`.
    pub fn source_file_links(&mut self, file: Node) -> &mut SourceFileLinks {
        let place: SourceFilePlace = self.node_record(file);
        place_in(&mut self.links.source_files, place.place(), |new| {
            place.set_place(new);
        })
    }

    /// Go `sourceFileLinks.TryGet(file)`.
    #[must_use]
    pub fn find_source_file_links(&self, file: Node) -> Option<&SourceFileLinks> {
        let place = find::<SourceFilePlace>(self.node_chain(file)).place();
        self.links
            .source_files
            .get((place as usize).checked_sub(1)?)
    }

    /// Go `enumMemberLinks.Get(member).value`.
    #[must_use]
    pub fn enum_member_value(&self, member: Node) -> EvaluatorResult {
        let place = find::<EnumMemberPlace>(self.node_chain(member)).place();
        match place {
            0 => EvaluatorResult::default(),
            _ => self.links.enum_members[place as usize - 1].clone(),
        }
    }

    pub fn set_enum_member_value(&mut self, member: Node, value: EvaluatorResult) {
        let place: EnumMemberPlace = self.node_record(member);
        *place_in(&mut self.links.enum_members, place.place(), |new| {
            place.set_place(new);
        }) = value;
    }

    /// Go `symbolContainerLinks.Get(symbol)`.
    pub fn symbol_container_links(&mut self, symbol: SymbolId) -> &mut ContainingSymbolLinks {
        let place: ContainingSymbolPlace =
            find_or_add(&self.heap, self.links.of(&self.heap, symbol));
        place_in(&mut self.links.containers, place.place(), |new| {
            place.set_place(new);
        })
    }
}

/// The element of `list` with this place (from 1), or a new one for place 0.
fn place_in<T: Default>(list: &mut Vec<T>, place: u32, set_place: impl FnOnce(u32)) -> &mut T {
    let mut place = place as usize;
    if place == 0 {
        list.push(T::default());
        place = list.len();
        set_place(place as u32);
    }
    &mut list[place - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbols<const N: usize>(heap: &Bump) -> [SymbolId; N] {
        std::array::from_fn(|_| SymbolId::new(heap, SymbolFlags::NONE, "s"))
    }

    /// Each read that Go makes gives the symbol an id once. At the Go pin
    /// (ts#64711) that id is a block id of the checker's generator, not a
    /// global id. A symbol with a global id keeps it. A read that Go does
    /// not make gives none. A second checker takes another block.
    #[test]
    fn each_go_read_gives_the_symbol_its_id_once() {
        let heap = Bump::new();
        let [first, second, new, memo, global, other] = symbols(&heap);
        let links = Links::default();
        links.value(&heap, first);
        links.value(&heap, second);
        links.value(&heap, first);
        links.own_value(new, links.ids.next_id());
        links.of(&heap, memo);
        assert_eq!(memo.go_id(), 0, "the memo read gave none");
        let explicit = get_symbol_id(global);
        assert!((1..BLOCK_ID_OFFSET).contains(&explicit), "an explicit call");
        links.value(&heap, global);
        assert_eq!(get_symbol_id(global), explicit);
        links.value(&heap, memo);
        let id = get_symbol_id(first);
        assert!(id >= BLOCK_ID_OFFSET && (id - BLOCK_ID_OFFSET).is_multiple_of(256));
        assert_eq!(
            [second, new, memo].map(get_symbol_id),
            [id + 1, id + 2, id + 3],
            "block ids in read order"
        );
        let checker = Links::default();
        checker.value(&heap, first);
        checker.value(&heap, other);
        assert_eq!(get_symbol_id(first), id);
        let other = get_symbol_id(other);
        assert!(other > BLOCK_ID_OFFSET && (other - BLOCK_ID_OFFSET).is_multiple_of(256));
        assert_ne!(other, id);
        // The text of a block id has 15 digits (late-bound names).
        assert_eq!(BLOCK_ID_OFFSET.to_string(), "281474976710656");
    }

    /// Each checker has its own links of a symbol, also of nil. The record
    /// of a symbol that is gone is not read for a new symbol in its memory.
    #[test]
    fn two_checkers_have_their_own_links_of_a_symbol() {
        let heap = Bump::new();
        let [a, b] = symbols(&heap);
        let checkers = [Links::default(), Links::default()];
        let t = |i: usize| TypeId::of(i as u32 + 7);
        for (i, links) in checkers.iter().enumerate() {
            for symbol in [a, b, SymbolId::NIL] {
                assert!(links.of(&heap, symbol).resolved_type().is_nil());
                links.of(&heap, symbol).set_resolved_type(t(i));
            }
        }
        for (i, links) in checkers.iter().enumerate() {
            for symbol in [a, b, SymbolId::NIL] {
                assert_eq!(links.of(&heap, symbol).resolved_type(), t(i));
            }
        }
        assert_eq!(a.links().resolved_type(), t(0), "the first checker");
        // As a new symbol that a third checker made in the memory of `a`.
        a.links().set_state(0);
        Links::default().own(a);
        assert!(checkers[1].of(&heap, a).resolved_type().is_nil());
        assert_eq!(checkers[1].of(&heap, b).resolved_type(), t(1));
    }

    /// The records of one symbol: each kind has its own, `find` makes none,
    /// and a nil extra field makes none.
    #[test]
    fn a_chain_has_one_record_of_each_kind() {
        let heap = Bump::new();
        let [symbol] = symbols(&heap);
        let links = Links::default().of(&heap, symbol);
        links.set_name_type(&heap, TypeId::NIL);
        assert!(links.extra().is_nil());
        assert!(find::<LateBoundLinks>(links.extra()).is_nil());
        links.set_name_type(&heap, TypeId::of(7));
        let late: LateBoundLinks = find_or_add(&heap, links);
        late.set_late_symbol(symbol);
        links.set_write_type(&heap, TypeId::of(8));
        assert_eq!(find::<LateBoundLinks>(links.extra()), late);
        assert_eq!(find_or_add::<LateBoundLinks>(&heap, links), late);
        assert_eq!(late.late_symbol(), symbol);
        assert_eq!(
            [
                links.name_type(),
                links.write_type(),
                links.containing_type()
            ],
            [7, 8, 0].map(TypeId::of)
        );
        links.set_name_type(&heap, TypeId::NIL);
        assert!(links.name_type().is_nil());
        assert!(find::<SpreadLinks>(links.extra()).is_nil());
    }

    /// The TS2322 message texts of `a.ts` (`source`) with `options`, in a
    /// program loaded on a new thread, with and without `singleThreaded`.
    fn messages(name: &str, options: &str, source: &str) -> [Vec<String>; 2] {
        [false, true].map(|single_threaded| {
            let dir = std::env::temp_dir().join(format!(
                "goport-link-ids-{name}-{single_threaded}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("a.ts"), source).unwrap();
            let config = dir.join("tsconfig.json");
            std::fs::write(
                &config,
                format!(
                    r#"{{ "compilerOptions": {{ "strict": true, "noEmit": true, "types": [],
                         "singleThreaded": {single_threaded}, {options} }}, "files": ["a.ts"] }}"#
                ),
            )
            .unwrap();
            let messages = std::thread::spawn(move || {
                let program = crate::program::try_load_version(&config.to_string_lossy(), |_| {})
                    .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
                let scope = crate::core::enter_program(Some(program));
                let messages: Vec<String> = program
                    .source_files()
                    .filter(|file| file.info.file_name().ends_with("/a.ts"))
                    .flat_map(|file| crate::program::get_semantic_diagnostics(file.root))
                    .map(|d| crate::program::format_diagnostic(&d))
                    .collect();
                drop(scope);
                crate::program::release_program(program);
                messages
            })
            .join()
            .unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            messages
        })
    }

    /// linkids1 (ts#64711): the links of a unique symbol give it a block
    /// id, so its late-bound name (`__@k1@<id>`) has 15 digits, and the
    /// node builder counts that length toward truncation. Go at the pin
    /// prints these texts with and without `--singleThreaded`; with global
    /// ids (Go fed0bf24149f) it printed more members.
    #[test]
    fn late_bound_names_hold_block_ids() {
        let keys: Vec<String> = (1..=12).map(|i| format!("k{i}")).collect();
        let mut source: String = keys
            .iter()
            .map(|k| format!("declare const {k}: unique symbol;\n"))
            .collect();
        let members: Vec<String> = keys.iter().map(|k| format!("[{k}]: number; ")).collect();
        source += &format!(
            "declare const o: {{ {}}};\nconst x: string = o;\n",
            members.concat()
        );
        let lib = r#""target": "es2022", "lib": ["es2022"]"#;
        for messages in messages("trunc", lib, &source) {
            assert!(
                messages.len() == 1
                    && messages[0].contains(
                        "Type '{ [k1]: number; [k2]: number; [k3]: number; [k4]: number; \
                         [k5]: number; [k6]: number; ... 5 more ...; [k12]: number; }' \
                         is not assignable to type 'string'."
                    ),
                "{messages:?}"
            );
        }
        let props: Vec<String> = (1..=12).map(|i| format!("p{i}: number; ")).collect();
        let source = format!(
            "declare const o: {{ [Symbol.iterator](): Iterator<number>; \
             [Symbol.asyncIterator](): AsyncIterator<number>; \
             [Symbol.hasInstance](v: unknown): boolean; [Symbol.toPrimitive](h: string): number; \
             {}}};\nconst x: string = o;\n",
            props.concat()
        );
        for messages in messages("iter", lib, &source) {
            assert!(
                messages.len() == 1
                    && messages[0].contains(
                        "Type '{ [Symbol.iterator](): Iterator<number, any, any>; \
                         [Symbol.asyncIterator](): AsyncIterator<number, any, any>; \
                         ... 13 more ...; p12: number; }' is not assignable to type 'string'."
                    ),
                "{messages:?}"
            );
        }
    }

    /// linkids1 (go-note-check case mapord): the members of a mapped type
    /// over unique symbols have no declaration and are named
    /// `__@k@<id>`, so `compare_symbols` orders them by the text of their
    /// ids. Block ids all have 15 digits, so the text order is the read
    /// order: Go at the pin prints 0 to 13. With global ids ("10" < "5")
    /// Go fed0bf24149f printed 5 to 13, then 0 to 4.
    #[test]
    fn mapped_members_over_unique_symbols_keep_read_order() {
        let mut source = String::new();
        for global in [
            "Array<T>",
            "Boolean",
            "Function",
            "CallableFunction",
            "NewableFunction",
            "IArguments",
            "Number",
            "Object",
            "RegExp",
            "String",
            "Symbol",
        ] {
            source += &format!("interface {global} {{}}\n");
        }
        for i in 0..14 {
            source += &format!("namespace N{i} {{ export declare const k: unique symbol; }}\n");
        }
        let keys: Vec<String> = (0..14).map(|i| format!("typeof N{i}.k")).collect();
        let value: String = (0..14)
            .map(|i| format!("P extends typeof N{i}.k ? {i} : "))
            .collect();
        source += &format!(
            "declare const m: {{ [P in {}]: {value}never }};\nconst x: string = m;\n",
            keys.join(" | ")
        );
        let members: String = (0..14).map(|i| format!("[k]: {i}; ")).collect();
        let expected = format!("Type '{{ {members}}}' is not assignable to type 'string'.");
        let options = r#""noLib": true, "noErrorTruncation": true"#;
        for messages in messages("mapord", options, &source) {
            assert!(
                messages.len() == 1 && messages[0].contains(&expected),
                "{messages:?}"
            );
        }
    }
}
