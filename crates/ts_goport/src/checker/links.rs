//! The links of a checker: what it knows about each symbol and node. Port
//! of `checker/links.go` (tsgo#4329, ts#64711) and of the link stores of
//! `checker.go`.
//!
//! PORT: Go has a map from the symbol or node to a struct for each kind of
//! links. Here a struct is an object of the checker's heap, and `Links`
//! finds it in one of three ways:
//! - `ValueSymbolLinks` is a part of the symbol object. The first owner that
//!   asks for the links of a symbol takes them (`SymbolId::links_state` has
//!   its number). Another owner keeps a record of its own, as a Go checker
//!   has no links for a symbol of another checker;
//! - the symbol, type and signature of a node, and the type of a literal, are
//!   entries of four tables, by the id of the node (`Node::id`);
//! - each other struct is a `LinkRecord` in the chain of its symbol
//!   (`ValueSymbolLinks::extra`) or node (`Links::node_records`). A chain
//!   has one or two records.
//!
//! A `find_` method gives a nil handle when the struct does not exist, and
//! a nil handle reads as zeros. The other methods make the struct, as Go
//! `Get` does. All access is through the methods of `Checker` here.
//! `SourceFileLinks` is in `checker/file_job.rs`.
//!
//! The owner of links is a checker, or all checkers of a store together
//! (`Links::share`). These get one struct for each symbol and node: a new
//! record goes into its chain with a compare-and-swap, and so does the owner
//! into the symbol. Bits of a word of flags go in one by one (`or32`).

use crate::checker::emit_resolver_p1::JSXLinks;
use crate::checker::type_objects::LiteralKind;
use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::index::IndexTable;
use goport_cell::list::Word;
use goport_cell::writers::allow;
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
    // Of a node.
    NodeLinks = 20,
    TypeNodeLinks = 21,
    SignatureLinks = 22,
    ArrayLiteralLinks = 24,
    SwitchStatementLinks = 25,
    JsxElementLinks = 26,
    ComputedNameNodeLinks = 27,
    EnumMemberLinks = 28,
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

/// The record of type `T` in the chain that starts at `first`, made when it
/// has none. `shared`: other threads can make records in this chain now.
#[inline]
fn find_or_add<T: LinkRecord>(heap: &Bump, first: Fact<LinkChain>, shared: bool) -> T {
    let found: T = find(first.plain());
    if found.to_bits() != 0 {
        return found;
    }
    T::from_bits(add(heap, first, T::KIND, T::SIZE, shared).bits())
}

/// The first record of its kind: zeros at the front of the chain.
#[inline(never)]
fn add(heap: &Bump, first: Fact<LinkChain>, kind: u8, size: usize, shared: bool) -> LinkChain {
    let record = LinkChain::of(heap.alloc_bytes(size));
    record.set_kind(kind);
    if shared {
        return add_shared(first, record);
    }
    record.set_next(first.plain());
    first.init(record);
    record
}

/// Puts `record` at the front, or gives back the one of its kind that another
/// thread put there.
#[inline(never)]
fn add_shared(first: Fact<LinkChain>, record: LinkChain) -> LinkChain {
    let mut next = first.plain();
    loop {
        // The caller looked for it, but before the read of `next`.
        let found = find_next(next, record.kind());
        if found.is_some() {
            return found;
        }
        record.set_next(next);
        let before = first.replace(next, record);
        if before == next {
            return record;
        }
        next = before;
    }
}

impl MembersAndExportsLinks {
    /// Go `links[kind]`.
    #[must_use]
    pub fn table(self, kind: MembersOrExportsResolutionKind) -> Fact<SymbolTable> {
        if kind == MembersOrExportsResolutionKind::RESOLVED_EXPORTS {
            self.exports()
        } else {
            self.members()
        }
    }
}

impl ValueSymbolLinks {
    // Go: checker/types.go:203 getNameType
    #[inline]
    #[must_use]
    pub fn name_type(self) -> TypeId {
        find::<ValueSymbolExtra>(self.extra().plain()).name_type()
    }

    // Go: checker/types.go:196 getWriteType
    #[inline]
    #[must_use]
    pub fn write_type(self) -> Fact<TypeId> {
        find::<ValueSymbolExtra>(self.extra().plain()).write_type()
    }

    /// `write_type` for a writer.
    #[must_use]
    pub fn new_write_type(self, heap: &Bump) -> Fact<TypeId> {
        // PERF: such symbols are rare, so this does not ask who is here.
        find_or_add::<ValueSymbolExtra>(heap, self.extra(), true).write_type()
    }

    // Go: checker/types.go:210 getContainingType
    #[inline]
    #[must_use]
    pub fn containing_type(self) -> TypeId {
        find::<ValueSymbolExtra>(self.extra().plain()).containing_type()
    }

    // Go: checker/types.go:227 setNameType
    /// For a symbol that only this checker has.
    pub fn set_name_type(self, heap: &Bump, t: TypeId) {
        if let Some(extra) = self.extra_for(heap, t) {
            extra.set_name_type(t);
        }
    }

    // Go: checker/types.go:237 setContainingType
    /// For a symbol that only this checker has.
    pub fn set_containing_type(self, heap: &Bump, t: TypeId) {
        if let Some(extra) = self.extra_for(heap, t) {
            extra.set_containing_type(t);
        }
    }

    /// The extra record to write `t` to: none when it has no record and `t`
    /// is nil.
    fn extra_for(self, heap: &Bump, t: TypeId) -> Option<ValueSymbolExtra> {
        if t.is_some() {
            return Some(find_or_add(heap, self.extra(), false));
        }
        let extra: ValueSymbolExtra = find(self.extra().plain());
        extra.is_some().then_some(extra)
    }
}

// ── Links ─────────────────────────────────────────────────────────────

// The state of `ValueSymbolLinks`: the number of its owner times `CHECKER`,
// and these bits.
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

/// The number of the last owner. A number is not used again, so the links of
/// a dead checker stay with their symbols and no other checker reads them.
static LAST_CHECKER: AtomicU32 = AtomicU32::new(0);

/// The links that a checker sees (see the module doc).
pub struct Links {
    /// `ValueSymbolLinks::state` of a symbol of this owner that has its id.
    state: u32,
    /// The ids of Go `valueSymbolLinks`.
    ids: SymbolIdGenerator,
    /// The ids of Go `mergedSymbols` (`Checker::get_merged_symbol`).
    pub(super) merged_ids: SymbolIdGenerator,
    /// The links of each symbol whose own links another owner has
    /// (`other_index`). Their `id` is the state of that owner.
    others: IndexTable<ValueSymbolLinks>,
    /// Go `symbolNodeLinks`: `SymbolNodeLinks.resolvedSymbol`.
    pub(super) node_symbols: IndexTable<SymbolId>,
    /// Go `typeNodeLinks`: `TypeNodeLinks.resolvedType`.
    pub(super) node_types: IndexTable<TypeId>,
    /// Go `signatureLinks`: `SignatureLinks.resolvedSignature`.
    pub(super) node_signatures: IndexTable<SignatureId>,
    /// The types of literals (`Checker::linked_literal_type`).
    node_literals: IndexTable<TypeId>,
    node_records: IndexTable<LinkChain>,
    /// Go `symbolContainerLinks`: what the printer of this checker has found.
    containers: FxHashMap<SymbolId, ContainingSymbolLinks>,
    /// Each symbol whose links the checker has, for `recheck_facts`.
    #[cfg(debug_assertions)]
    pub(super) symbols: std::cell::RefCell<Vec<SymbolId>>,
}

/// The index of `symbol` in `Links::others`. Nil has one too: 0 is no index.
// PERF: from the handle, so it needs no field and no hash. Two symbols never
// start in the same `SymbolId::BYTES`.
#[inline(always)]
fn other_index(symbol: SymbolId) -> u32 {
    symbol.bits() / const { goport_cell::heap::units(SymbolId::BYTES) } + 1
}

/// `IndexTable::shared` or `IndexTable::default`.
fn index_table<T: Word>(shared: bool) -> IndexTable<T> {
    if shared {
        IndexTable::shared()
    } else {
        IndexTable::default()
    }
}

impl Links {
    /// The links of a new owner. `shared`: for all checkers of a store.
    pub fn new(shared: bool) -> Self {
        let number = LAST_CHECKER.fetch_add(1, Ordering::Relaxed) + 1;
        assert!(number < u32::MAX / CHECKER, "too many checkers");
        Self {
            state: number * CHECKER + HAS_ID,
            ids: SymbolIdGenerator::new(shared),
            merged_ids: SymbolIdGenerator::new(true),
            others: index_table(shared),
            node_symbols: index_table(shared),
            node_types: index_table(shared),
            node_signatures: index_table(shared),
            node_literals: index_table(shared),
            node_records: index_table(shared),
            containers: FxHashMap::default(),
            #[cfg(debug_assertions)]
            symbols: std::cell::RefCell::default(),
        }
    }

    /// The same links for another checker of the store. It takes the ids of
    /// new symbols from blocks of its own.
    #[must_use]
    pub fn share(&self) -> Self {
        Self {
            state: self.state,
            ids: SymbolIdGenerator::new(true),
            merged_ids: SymbolIdGenerator::new(true),
            others: self.others.share(),
            node_symbols: self.node_symbols.share(),
            node_types: self.node_types.share(),
            node_signatures: self.node_signatures.share(),
            node_literals: self.node_literals.share(),
            node_records: self.node_records.share(),
            containers: FxHashMap::default(),
            #[cfg(debug_assertions)]
            symbols: std::cell::RefCell::new(self.symbols.take()),
        }
    }

    /// True when other threads have these links too.
    #[inline]
    pub(super) fn is_shared(&self) -> bool {
        self.node_records.is_shared()
    }

    /// Sets bits of a word of flags.
    // PERF: a checker that works alone needs no locked instruction, which
    // waits for all stores before it.
    #[inline]
    fn add_bits<T: Word>(&self, word: Fact<T>, bits: T) {
        let (old, new) = (word.plain().to_bits(), bits.to_bits());
        if old & new == new {
            return;
        }
        if self.is_shared() {
            word.add_bits(bits);
        } else {
            word.init(T::from_bits(old | new));
        }
    }

    /// The number of the owner, from 1.
    pub(crate) fn number(&self) -> u32 {
        self.state / CHECKER
    }

    /// The links of `symbol`. Gives no id: Go's other stores have the
    /// pointer of the symbol as the key.
    #[inline]
    fn of(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = symbol.links();
        // The same number, with any bits.
        if links.state().plain() ^ self.state < CHECKER {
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
        if links.state().plain() ^ self.state < HAS_ID {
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
        if links.state().plain() ^ self.state < CHECKER {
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
        if links.state().plain() ^ self.state < HAS_ID {
            links
        } else {
            self.first_value(heap, symbol)
        }
    }

    /// The record of `symbol` in `others`, or nil.
    #[inline(always)]
    fn find_other(&self, symbol: SymbolId) -> ValueSymbolLinks {
        let owner = symbol.links_state();
        // PERF: the first use of a symbol.
        if owner == 0 && symbol.is_some() {
            return ValueSymbolLinks::NIL;
        }
        let links = self.others.find(other_index(symbol)).plain();
        // Another owner: this memory was a symbol of a checker that is gone.
        if links.id() ^ owner < CHECKER {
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
        #[cfg(debug_assertions)]
        self.note(symbol);
        let state = self.state - HAS_ID;
        let mut owner = symbol.links_state();
        if symbol.is_some() && owner == 0 {
            owner = symbol.publish_links_state(state);
        }
        // Another checker of the store can have been faster.
        if owner ^ state < CHECKER {
            return symbol.links();
        }
        // The nil symbol has links in Go too.
        let links = ValueSymbolLinks::alloc(heap);
        links.set_id(owner);
        links.state().init(state);
        let entry = self.others.make(heap, other_index(symbol));
        if !self.is_shared() {
            entry.init(links);
            return links;
        }
        // Nil, or the record of a symbol that is gone.
        let old = entry.plain();
        let known = self.find_other(symbol);
        if known.is_some() {
            return known;
        }
        let before = entry.replace(old, links);
        if before == old { links } else { before }
    }

    #[cold]
    #[inline(never)]
    fn first_value(&self, heap: &Bump, symbol: SymbolId) -> ValueSymbolLinks {
        let links = self.of(heap, symbol);
        self.ids.give_id(symbol);
        self.add_bits(links.state(), HAS_ID);
        links
    }

    #[cfg(debug_assertions)]
    fn note(&self, symbol: SymbolId) {
        if super::recheck::settings().is_some() && symbol.is_some() {
            self.symbols.borrow_mut().push(symbol);
        }
    }

    /// `symbol` is a new symbol of this checker. PERF: `of` needs no
    /// compare-and-swap for it.
    #[inline]
    fn own(&self, symbol: SymbolId) {
        #[cfg(debug_assertions)]
        self.note(symbol);
        symbol.links().state().init(self.state - HAS_ID);
    }

    /// Go `symbolLinkStore.Get` of a new symbol of this checker, with an id
    /// of `ids`.
    #[inline]
    fn own_value(&self, symbol: SymbolId, id: u32) -> ValueSymbolLinks {
        #[cfg(debug_assertions)]
        self.note(symbol);
        let links = symbol.links();
        links.set_id(id);
        links.state().init(self.state);
        links
    }

    fn symbol_record<T: LinkRecord>(&self, heap: &Bump, symbol: SymbolId) -> T {
        find_or_add(heap, self.of(heap, symbol).extra(), self.is_shared())
    }

    #[inline]
    fn node_chain(&self, node: Node) -> LinkChain {
        self.node_records.find(node.known_id()).plain()
    }

    #[inline]
    fn node_record<T: LinkRecord>(&self, heap: &Bump, node: Node) -> T {
        let found: T = find(self.node_chain(node));
        if found.to_bits() != 0 {
            return found;
        }
        T::from_bits(self.add_node_record(heap, node, T::KIND, T::SIZE).bits())
    }

    #[inline(never)]
    fn add_node_record(&self, heap: &Bump, node: Node, kind: u8, size: usize) -> LinkChain {
        let first = self.node_records.make(heap, node.id());
        add(heap, first, kind, size, self.is_shared())
    }

    /// Go `links.lastAssignmentPos = pos`. The assignments to a symbol come
    /// in the order of their positions.
    pub(super) fn mark_last_assignment(&self, links: MarkedAssignmentSymbolLinks, pos: i32) {
        let (word, pos) = (links.last_pos(), pos as u32);
        if !self.is_shared() {
            return word.init(pos);
        }
        // Another checker of the store can walk over the same function now,
        // and can be further.
        let mut last = word.plain();
        while last < pos {
            let before = word.replace(last, pos);
            if before == last {
                break;
            }
            last = before;
        }
    }
}

// ── The stores of a checker ───────────────────────────────────────────

/// Go `c.<name>.Get(symbol)` and, for a reader, `find_<name>`.
macro_rules! symbol_records {
    ($($(#[$meta:meta])* $get:ident, $find:ident: $record:ty;)*) => {
        impl Checker {$(
            $(#[$meta])*
            pub fn $get(&self, symbol: SymbolId) -> $record {
                self.links.symbol_record(&self.heap, symbol)
            }
            #[inline]
            pub fn $find(&self, symbol: SymbolId) -> $record {
                find(self.links.of(&self.heap, symbol).extra().plain())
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
            pub fn $get(&self, node: Node) -> $record {
                self.links.node_record(&self.heap, node)
            }
            #[inline]
            pub fn $find(&self, node: Node) -> $record {
                find(self.links.node_chain(node))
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
    array_literal_links, find_array_literal_links: ArrayLiteralLinks;
    switch_statement_links, find_switch_statement_links: SwitchStatementLinks;
    jsx_element_links, find_jsx_element_links: JsxElementLinks;
    computed_name_links, find_computed_name_links: ComputedNameNodeLinks;
    /// Go `EmitResolverLinks.jsxLinks`.
    jsx_links, find_jsx_links: JSXLinks;
    enum_member_links, find_enum_member_links: EnumMemberLinks;
}

// Fast paths for the facts that are read most. `None`: look again with the
// full read. PERF: they have no call, so a function that is only such a read
// and a call of its slow part needs no stack frame.
impl Checker {
    /// `get(value_symbol_links(symbol).resolved_type())`.
    #[inline(always)]
    pub(crate) fn known_type_of_symbol(&self, symbol: SymbolId) -> Option<TypeId> {
        let links = symbol.links();
        if links.state().plain() ^ self.links.state < HAS_ID {
            links.resolved_type().ready()
        } else {
            None
        }
    }

    /// `get(alias_symbol_links(symbol).alias_target())`.
    #[inline(always)]
    pub(crate) fn known_alias_target(&self, symbol: SymbolId) -> Option<SymbolId> {
        let links = symbol.links();
        if links.state().plain() ^ self.links.state >= CHECKER {
            return None;
        }
        let first = links.extra().plain();
        if first.kind() != AliasSymbolLinks::KIND {
            return None;
        }
        AliasSymbolLinks::from_bits(first.bits())
            .alias_target()
            .ready()
    }

    /// `linked_symbol(node)`.
    #[inline(always)]
    pub(crate) fn known_symbol_of_node(&self, node: Node) -> Option<SymbolId> {
        self.links.node_symbols.find_near(node.known_id()).ready()
    }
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
        let state = self.links.of(&self.heap, symbol).state().plain();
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
        let mut bits = 0;
        for (bit, flags) in REFERENCE_KINDS {
            if meaning.intersects(flags) {
                bits |= bit;
            }
        }
        let links = self.links.of(&self.heap, symbol);
        self.links.add_bits(links.state(), bits);
    }

    /// PORT: no Go counterpart. The memo of
    /// `parameter_declaration_is_optional`.
    #[inline]
    pub(crate) fn optional_parameter(&self, symbol: SymbolId) -> Tristate {
        let state = self.links.of(&self.heap, symbol).state().plain();
        match state & OPTIONAL_PARAMETER {
            0 => Tristate::Unknown,
            1 => Tristate::False,
            _ => Tristate::True,
        }
    }

    /// When it is still unknown. Each caller finds the same value.
    pub(crate) fn set_optional_parameter(&self, symbol: SymbolId, value: Tristate) {
        let links = self.links.of(&self.heap, symbol);
        self.links.add_bits(links.state(), value as u32);
    }

    /// Go `nodeLinks.Get(node).flags |= flags`.
    pub fn add_node_check_flags(&self, node: Node, flags: NodeCheckFlags) {
        let links = self.node_links(node);
        self.links.add_bits(links.flag_bits(), flags);
    }

    // Go: checker/links.go:16 nodeLinkStore
    // PORT: Go gives each node of a read an id (`NodeIdGenerator`). Here only
    // a node that gets links has one: no node id reaches output. Nil has no
    // links.

    /// The type of a string, numeric or bigint literal expression, or nil.
    // PERF: a literal is checked about 4 times, and Go looks up its text each
    // time.
    #[inline]
    pub fn linked_literal_type(&self, node: Node) -> TypeId {
        self.links.node_literals.find(node.known_id()).plain()
    }

    /// Each checker of a store finds the same type.
    pub fn link_literal_type(&self, node: Node, t: TypeId) {
        let entry = self.links.node_literals.make(&self.heap, node.id());
        allow(|| entry.init(t));
    }

    /// Go `enumMemberLinks.Get(member).value`.
    #[must_use]
    pub fn enum_member_value(&self, member: Node) -> EvaluatorResult {
        let value = self.get(self.find_enum_member_links(member).value());
        EvaluatorResult {
            value: match value.kind() {
                LiteralKind::String => Some(LiteralValue::String(value.text())),
                LiteralKind::Number => Some(LiteralValue::Number(value.number())),
                _ => None,
            },
            is_syntactically_string: value.is_syntactically_string(),
            resolved_other_files: value.resolved_other_files(),
            has_external_references: value.has_external_references(),
        }
    }

    pub fn set_enum_member_value(&mut self, member: Node, result: &EvaluatorResult) {
        let value = EnumMemberValue::alloc(&self.heap);
        match result.value {
            None => {}
            Some(LiteralValue::String(text)) => {
                value.set_kind(LiteralKind::String);
                value.set_text(text);
            }
            Some(LiteralValue::Number(number)) => {
                value.set_kind(LiteralKind::Number);
                value.set_number(number);
            }
            Some(_) => unreachable!("an enum member is a string or a number"),
        }
        value.set_is_syntactically_string(result.is_syntactically_string);
        value.set_resolved_other_files(result.resolved_other_files);
        value.set_has_external_references(result.has_external_references);
        let slot = self.enum_member_links(member).value();
        let _ = self.set(slot, value);
    }

    /// Go `symbolContainerLinks.Get(symbol)`.
    pub fn symbol_container_links(&mut self, symbol: SymbolId) -> &mut ContainingSymbolLinks {
        self.links.containers.entry(symbol).or_default()
    }
}

impl MarkedAssignmentSymbolLinks {
    #[inline]
    #[must_use]
    pub fn last_assignment_pos(self) -> i32 {
        self.last_pos().plain() as i32
    }
}

impl NodeLinks {
    /// Set of flags specific to Node.
    #[inline]
    #[must_use]
    pub fn flags(self) -> NodeCheckFlags {
        self.flag_bits().plain()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::tables::tests::{THREADS, threads};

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
        let links = Links::new(false);
        links.value(&heap, first);
        links.value(&heap, second);
        links.value(&heap, first);
        links.own_value(new, links.ids.next_id());
        links.of(&heap, memo);
        assert_eq!(memo.go_id(), 0, "the memo read gave none");
        let explicit = symbol_number(global);
        assert!((1..BLOCK_ID_OFFSET).contains(&explicit), "an explicit call");
        links.value(&heap, global);
        assert_eq!(symbol_number(global), explicit);
        links.value(&heap, memo);
        let id = symbol_number(first);
        assert!(id >= BLOCK_ID_OFFSET && (id - BLOCK_ID_OFFSET).is_multiple_of(256));
        assert_eq!(
            [second, new, memo].map(symbol_number),
            [id + 1, id + 2, id + 3],
            "block ids in read order"
        );
        let checker = Links::new(false);
        checker.value(&heap, first);
        checker.value(&heap, other);
        assert_eq!(symbol_number(first), id);
        let other = symbol_number(other);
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
        let checkers = [false, true].map(Links::new);
        let t = |i: usize| TypeId::of(i as u32 + 7);
        for (i, links) in checkers.iter().enumerate() {
            for symbol in [a, b, SymbolId::NIL] {
                let resolved_type = links.of(&heap, symbol).resolved_type();
                assert!(resolved_type.published().is_nil());
                resolved_type.init(t(i));
            }
        }
        for (i, links) in checkers.iter().enumerate() {
            for symbol in [a, b, SymbolId::NIL] {
                let resolved_type = links.of(&heap, symbol).resolved_type();
                assert_eq!(resolved_type.published(), t(i));
            }
        }
        let first = a.links().resolved_type();
        assert_eq!(first.published(), t(0), "the first checker");
        // As a new symbol that a third checker made in the memory of `a`.
        a.links().state().init(0);
        Links::new(false).own(a);
        let second = |symbol| checkers[1].of(&heap, symbol).resolved_type().published();
        assert!(second(a).is_nil());
        assert_eq!(second(b), t(1));
    }

    /// The records of one symbol: each kind has its own, `find` makes none,
    /// and a nil extra field makes none.
    #[test]
    fn a_chain_has_one_record_of_each_kind() {
        let heap = Bump::new();
        let [symbol] = symbols(&heap);
        let links = Links::new(false).of(&heap, symbol);
        links.set_name_type(&heap, TypeId::NIL);
        assert!(links.extra().plain().is_nil());
        assert!(find::<LateBoundLinks>(links.extra().plain()).is_nil());
        links.set_name_type(&heap, TypeId::of(7));
        let late: LateBoundLinks = find_or_add(&heap, links.extra(), false);
        late.late_symbol().init(symbol);
        links.new_write_type(&heap).init(TypeId::of(8));
        assert_eq!(find::<LateBoundLinks>(links.extra().plain()), late);
        assert_eq!(
            find_or_add::<LateBoundLinks>(&heap, links.extra(), true),
            late
        );
        assert_eq!(late.late_symbol().published(), symbol);
        assert_eq!(
            [
                links.name_type(),
                links.write_type().published(),
                links.containing_type()
            ],
            [7, 8, 0].map(TypeId::of)
        );
        links.set_name_type(&heap, TypeId::NIL);
        assert!(links.name_type().is_nil());
        assert!(find::<SpreadLinks>(links.extra().plain()).is_nil());
    }

    /// Many threads use the links of one store. Each symbol and each node has
    /// one struct of each kind, one id, and all bits that somebody set.
    #[test]
    fn checkers_of_a_store_have_the_same_links() {
        const COUNT: usize = if cfg!(miri) { 20 } else { 2000 };
        let heap = Bump::new();
        let factory = NodeFactory::new();
        let new_symbol = |_| SymbolId::new(&heap, SymbolFlags::NONE, "s");
        let mut symbols: Vec<SymbolId> = (0..COUNT).map(new_symbol).collect();
        // Another checker has the links of some symbols.
        let other = Links::new(false);
        for &symbol in symbols.iter().step_by(7) {
            other.value(&heap, symbol);
        }
        symbols.push(SymbolId::NIL);
        let new_node = |_| factory.new_token(SyntaxKind::DotToken);
        let nodes: Vec<Node> = (0..COUNT).map(new_node).collect();
        let store = Links::new(true);
        let kinds = REFERENCE_KINDS.map(|(bit, _)| bit);
        let shares: Vec<Links> = (0..THREADS).map(|_| store.share()).collect();
        let shares = std::sync::Mutex::new(shares);
        let results = threads(|thread, heap| {
            let links = shares.lock().unwrap().pop().unwrap();
            let thread = thread as usize;
            let mut found = vec![[0; 6]; COUNT + 1];
            for i in 0..=COUNT {
                // Each second thread goes the other way.
                let i = if thread % 2 == 0 { i } else { COUNT - i };
                let symbol = symbols[i];
                let records = &mut found[i];
                for step in 0..3 {
                    // The threads make the records in another order.
                    match (thread + step) % 3 {
                        // Go panics when nil gets an id.
                        0 if symbol.is_nil() => {}
                        0 => records[0] = links.value(heap, symbol).bits(),
                        1 => {
                            let alias: AliasSymbolLinks = links.symbol_record(heap, symbol);
                            records[1] = alias.bits();
                        }
                        _ => {
                            let late: LateBoundLinks = links.symbol_record(heap, symbol);
                            records[2] = late.bits();
                        }
                    }
                }
                links.add_bits(links.of(heap, symbol).state(), kinds[thread % 3]);
                let marks: MarkedAssignmentSymbolLinks = links.symbol_record(heap, symbol);
                links.mark_last_assignment(marks, (thread * 10 + i) as i32);
                if let Some(&node) = nodes.get(i) {
                    let node_links: NodeLinks = links.node_record(heap, node);
                    links.add_bits(node_links.flag_bits(), NodeCheckFlags(1 << thread));
                    let signature: SignatureLinks = links.node_record(heap, node);
                    records[3] = node_links.bits();
                    records[4] = signature.bits();
                    let t = TypeId::of((i * 8 + thread) as u32 + 1);
                    let entry = links.node_types.make(heap, node.id());
                    records[5] = entry.publish(t).bits();
                }
            }
            found
        });
        let first = &results[0].0;
        for (found, _) in &results {
            assert!(found == first, "a thread has other records");
        }
        let is_unique = |mut numbers: Vec<u32>| {
            let len = numbers.len();
            numbers.sort_unstable();
            numbers.dedup();
            numbers.len() == len && numbers[0] != 0
        };
        let (nil, some) = first.split_last().unwrap();
        let records = some.iter().flat_map(|records| records[..5].to_vec());
        assert!(is_unique(records.chain(nil[1..3].to_vec()).collect()));
        let mut ids = Vec::new();
        for (i, &symbol) in symbols.iter().enumerate() {
            let links = store.of(&heap, symbol);
            let mut bits = kinds.iter().sum::<u32>();
            if symbol.is_some() {
                assert_eq!(links.bits(), first[i][0]);
                bits += HAS_ID;
                ids.push(symbol.go_id());
            }
            assert_eq!(links.state().plain() % CHECKER, bits);
            let marks: MarkedAssignmentSymbolLinks = store.symbol_record(&heap, symbol);
            assert_eq!(marks.last_assignment_pos() as usize, 70 + i);
        }
        assert!(is_unique(ids));
        for (i, &node) in nodes.iter().enumerate() {
            let node_links: NodeLinks = find(store.node_chain(node));
            assert_eq!(node_links.flags(), NodeCheckFlags((1 << THREADS) - 1));
            let t = store.node_types.find(node.known_id()).published();
            assert_eq!(t.bits(), first[i][5]);
            assert_eq!((t.bits() as usize - 1) / 8, i);
        }
        assert!(is_unique(
            nodes.iter().map(|node| node.known_id()).collect()
        ));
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
