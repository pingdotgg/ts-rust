//! Shared handles and stores for the Go port. Read `PORTING.md` first.
//!
//! Every Go pointer to a shared object becomes a `Copy` handle. Handle value
//! zero is Go `nil`, so Go `x == nil` ports to `x.is_nil()`.

use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::sync::Arc;

/// `IndexMap` with the Fx hasher. Keys are small ids or short names, so Fx
/// is faster than SipHash. Iteration order is still insertion order.
pub type FxIndexMap<K, V> = IndexMap<K, V, FxBuildHasher>;
/// `IndexSet` with the Fx hasher.
pub type FxIndexSet<K> = indexmap::IndexSet<K, FxBuildHasher>;

use crate::flags::{CheckFlags, FlowFlags, NodeFlags, SymbolFlags};

macro_rules! handle {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Debug)]
        pub struct $name(pub u32);

        impl $name {
            /// Go `nil`.
            pub const NIL: Self = Self(0);

            #[must_use]
            pub const fn is_nil(self) -> bool {
                self.0 == 0
            }

            #[must_use]
            pub const fn is_some(self) -> bool {
                self.0 != 0
            }

            /// Arena index. Arenas keep a dummy entry at index 0.
            #[must_use]
            pub const fn index(self) -> usize {
                self.0 as usize
            }

            /// Returns `None` for nil.
            #[must_use]
            pub const fn get(self) -> Option<Self> {
                if self.0 == 0 { None } else { Some(self) }
            }
        }
    };
}

handle!(
    /// Go `*InferenceContext`: an index into `Checker::inference_contexts`.
    InferenceContextId
);

/// Go `*ast.Node` (and every alias: `*ast.Expression`, `*ast.TypeNode`,
/// `*ast.SourceFile`, ...). High 32 bits: file id in the file registry
/// (`ast/store.rs`). For a ported-parser file this is also its store id.
/// Low 32 bits: `crate::astdata::NodeId::index() + 1`. Zero is nil.
/// Node methods (kind, parent, fields, binder data) live in `crate::ast`.
#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Debug)]
pub struct Node(pub u64);

impl Node {
    pub const NIL: Self = Self(0);

    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0 != 0
    }

    #[must_use]
    pub const fn get(self) -> Option<Self> {
        if self.0 == 0 { None } else { Some(self) }
    }

    #[inline]
    #[must_use]
    pub fn new(file: usize, node: crate::astdata::NodeId) -> Self {
        // After freeze, a store file resolves every child id with no store
        // borrow: an alias-free store gives the slot 0 value for id 0 and
        // the raw handle `(file << 32) | (id + 1)` for any other id, with no
        // table load; a store with alias slots reads the record of the id.
        // The synthetic file has no store, so it takes the slow path.
        if let Some(n) = crate::ast::frozen_resolve_store_id(file, node) {
            return n;
        }
        Self::new_slow(file, node)
    }

    #[inline(never)]
    fn new_slow(file: usize, node: crate::astdata::NodeId) -> Self {
        // Child ids inside factory-made nodes live in the synthetic id space.
        if file == crate::ast::SYNTHETIC_NODE_FILE {
            return crate::ast::resolve_synthetic_id(node);
        }
        Self::new_store_slow(file, node)
    }

    /// `new_slow` for a file that is not the synthetic file.
    // PERF: synthread1. Out of line, so the synthetic read in `new_slow`
    // has a small frame (2 saved registers in the goport tsgo, 5 on R237)
    // and reads the slot with no call: the emit transforms resolve a child
    // id of factory data there for most child reads (uprobes on R237, VS
    // Code `--singleThreaded`: 16M more `new_slow` calls with emit than
    // with `--noEmit`).
    #[inline(never)]
    fn new_store_slow(file: usize, node: crate::astdata::NodeId) -> Self {
        // Child ids inside nodes of a ported-parser file are store slots.
        if let Some(n) = crate::ast::try_resolve_store_id(file, node) {
            return n;
        }
        Self(((file as u64) << 32) | (node.index() as u64 + 1))
    }

    /// File id in the file registry (`crate::ast::go_file`).
    #[must_use]
    pub const fn file_index(self) -> usize {
        (self.0 >> 32) as usize
    }

    #[must_use]
    pub fn node_id(self) -> crate::astdata::NodeId {
        crate::astdata::NodeId::new(((self.0 & 0xffff_ffff) - 1) as u32)
    }
}

mod symbols;
pub use symbols::*;

/// Go `ast.PatternAmbientModule`.
#[derive(Clone, Debug)]
pub struct PatternAmbientModule {
    pub pattern_prefix: String,
    pub pattern_suffix: String,
    pub symbol: SymbolId,
}

/// Binder output for one node. Go stores these on the node itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeBindData {
    pub symbol: SymbolId,
    pub local_symbol: SymbolId,
    pub locals: SymbolTable,
    pub next_container: Node,
    pub flow_node: FlowNodeId,
    pub end_flow_node: FlowNodeId,
    pub return_flow_node: FlowNodeId,
    /// Go `NodeFlags` bits the binder ORs into `node.Flags`.
    pub added_flags: NodeFlags,
}

/// AST node records, step 2: the binder fields of one node that are not in
/// its `NodeRecord` (`ast/store.rs`, which holds the symbol, the added
/// flags and, for a node with no entry here, the flow node). Most nodes
/// have none of them: only locals containers, exported declarations and
/// function-like nodes do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NodeBindExtra {
    pub local_symbol: SymbolId,
    pub locals: SymbolTable,
    pub next_container: Node,
    pub end_flow_node: FlowNodeId,
    pub return_flow_node: FlowNodeId,
    /// Go `FlowNodeData().FlowNode` of the node: astmem1 P3, its record
    /// has the extras index in place of the flow node (`ast::BIND_EXTRA`).
    /// The bind sets it (`binder::NodeBindRecords`, or
    /// `ast::bind_store_records` for a lib snapshot load); `of` leaves it
    /// nil.
    pub flow_node: FlowNodeId,
}

impl NodeBindExtra {
    /// The fields of `data` that are not in the record, with a nil flow
    /// node.
    #[inline]
    #[must_use]
    pub fn of(data: &NodeBindData) -> Self {
        NodeBindExtra {
            local_symbol: data.local_symbol,
            locals: data.locals,
            next_container: data.next_container,
            end_flow_node: data.end_flow_node,
            return_flow_node: data.return_flow_node,
            flow_node: FlowNodeId::NIL,
        }
    }

    /// The empty fields: a node with no extras entry.
    pub const NONE: Self = NodeBindExtra {
        local_symbol: SymbolId::NIL,
        locals: SymbolTable::NIL,
        next_container: Node::NIL,
        end_flow_node: FlowNodeId::NIL,
        return_flow_node: FlowNodeId::NIL,
        flow_node: FlowNodeId::NIL,
    };
}

/// AST node records, step 2: the binder fields of the nodes of one bound
/// file that are not in their records (`NodeBindExtra`). The `bind` word of
/// a record holds the index + 1 of its entry with `ast::BIND_EXTRA`, or a
/// flow node (`FileNodeBind::extra`).
/// A live bind makes the entries while it binds (`binder::NodeBindRecords`);
/// a lib snapshot load makes them at the install (`ast::bind_store_records`).
#[derive(Debug, Default)]
pub struct FileNodeBind {
    extras: Box<[NodeBindExtra]>,
}

impl FileNodeBind {
    /// The extras entries that the install made.
    #[must_use]
    pub fn new(extras: Vec<NodeBindExtra>) -> Self {
        FileNodeBind {
            extras: extras.into_boxed_slice(),
        }
    }

    /// The extras entry whose index + 1 is `extra`: the `bind` word of a
    /// record that has `ast::BIND_EXTRA`, with that bit cleared (never 0).
    #[inline]
    #[must_use]
    pub fn extra(&self, extra: u32) -> &NodeBindExtra {
        &self.extras[extra as usize - 1]
    }

    /// The extras entries.
    #[must_use]
    pub fn extras(&self) -> &[NodeBindExtra] {
        &self.extras
    }
}

/// The binder data of every node of one file, stored compactly, as the lib
/// bind snapshot keeps it (`parts`, `binder::BoundNodes`). Most nodes have
/// no data, or the same data as the node before them (a run of identifiers
/// in one flow region), so they share one entry. Each node keeps one byte:
/// the offset of its entry from the first entry of its block. The install
/// writes it into the node records and a `FileNodeBind`
/// (`ast::bind_store_records`).
#[derive(Clone, Debug, Default)]
pub struct NodeBindParts {
    /// Per node, by `NodeId::index()`: entry offset in its block, or
    /// `NO_NODE_BIND` for the empty data.
    slots: Vec<u8>,
    /// Per block of `NODE_BIND_BLOCK` nodes: the index of its first entry.
    bases: Vec<u32>,
    entries: Vec<NodeBindData>,
}

const NODE_BIND_BLOCK_BITS: usize = 7;
const NODE_BIND_BLOCK: usize = 1 << NODE_BIND_BLOCK_BITS;
const NO_NODE_BIND: u8 = u8::MAX;

/// The empty binder data.
static EMPTY_NODE_BIND: NodeBindData = NodeBindData {
    symbol: SymbolId::NIL,
    local_symbol: SymbolId::NIL,
    locals: SymbolTable::NIL,
    next_container: Node::NIL,
    flow_node: FlowNodeId::NIL,
    end_flow_node: FlowNodeId::NIL,
    return_flow_node: FlowNodeId::NIL,
    added_flags: NodeFlags::NONE,
};

impl NodeBindParts {
    /// Compacts the per-node data of a bound file, given in node order.
    /// `None` is a node with no data. At most `max_entries` items are
    /// `Some`.
    // PERF: bind C. A node with no data and no flow node is `None`, so it
    // costs one test and no 40-byte compare, and its slot is already
    // `NO_NODE_BIND` from the fill.
    #[must_use]
    pub fn new(
        nodes: impl ExactSizeIterator<Item = Option<NodeBindData>>,
        max_entries: usize,
    ) -> Self {
        let mut slots = vec![NO_NODE_BIND; nodes.len()];
        let mut bases = Vec::with_capacity(nodes.len().div_ceil(NODE_BIND_BLOCK));
        // The entries do not grow and copy step by step. `shrink_to_fit`
        // below gives back the unused part.
        let mut entries: Vec<NodeBindData> = Vec::with_capacity(max_entries.min(nodes.len()));
        let mut block_start = 0;
        for (index, data) in nodes.enumerate() {
            if index & (NODE_BIND_BLOCK - 1) == 0 {
                block_start = entries.len();
                bases.push(u32::try_from(block_start).expect("node bind overflow"));
            }
            let Some(data) = data else { continue };
            if data == EMPTY_NODE_BIND {
                continue;
            }
            // Entries are shared only inside a block, so offsets stay small.
            if entries.len() == block_start || entries.last() != Some(&data) {
                entries.push(data);
            }
            slots[index] = u8::try_from(entries.len() - 1 - block_start).expect("block offset");
        }
        entries.shrink_to_fit();
        NodeBindParts {
            slots,
            bases,
            entries,
        }
    }

    /// Each node that has data, in node order: its `NodeId::index()`, the
    /// index of its entry (nodes that share an entry give the same index)
    /// and the data.
    pub fn nodes(&self) -> impl Iterator<Item = (usize, usize, &NodeBindData)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|&(_, &offset)| offset != NO_NODE_BIND)
            .map(|(index, &offset)| {
                let entry = self.bases[index >> NODE_BIND_BLOCK_BITS] as usize + offset as usize;
                (index, entry, &self.entries[entry])
            })
    }

    /// The distinct data entries, for remapping ids in place. Non-empty data
    /// stays non-empty and distinct under an id remap.
    pub fn entries_mut(&mut self) -> &mut [NodeBindData] {
        &mut self.entries
    }

    /// The stored form: the per-node slots, the block bases and the
    /// entries. The lib bind snapshot (`binder/lib_snapshot.rs`) dumps it.
    #[must_use]
    pub fn parts(&self) -> (&[u8], &[u32], &[NodeBindData]) {
        (&self.slots, &self.bases, &self.entries)
    }

    /// The value whose `parts` these are. `None` when they do not fit
    /// together: a base count that does not match the slots, or a base or
    /// slot that points past the entries of its block.
    #[must_use]
    pub fn from_parts(slots: Vec<u8>, bases: Vec<u32>, entries: Vec<NodeBindData>) -> Option<Self> {
        if bases.len() != slots.len().div_ceil(NODE_BIND_BLOCK) {
            return None;
        }
        for (block, block_slots) in slots.chunks(NODE_BIND_BLOCK).enumerate() {
            // `new` gives a block the entries from its base to the next base.
            let start = bases[block] as usize;
            let end = bases
                .get(block + 1)
                .map_or(entries.len(), |&next| next as usize);
            let count = end.checked_sub(start)?;
            if end > entries.len()
                || block_slots
                    .iter()
                    .any(|&slot| slot != NO_NODE_BIND && usize::from(slot) >= count)
            {
                return None;
            }
        }
        Some(NodeBindParts {
            slots,
            bases,
            entries,
        })
    }
}

/// Binder output for one source file. Go stores these on `ast.SourceFile`.
#[derive(Clone, Debug, Default)]
pub struct FileBindData {
    pub bind_diagnostics: Vec<Diagnostic>,
    pub symbol_count: i32,
    // PORT: Go also keeps `ClassifiableNames` here. Nothing reads it, so the
    // binder does not collect it.
    pub pattern_ambient_modules: Vec<PatternAmbientModule>,
    pub global_exports: SymbolTable,
    /// Go `JSGlobalAugmentations`.
    pub js_global_augmentations: SymbolTable,
    /// Go `SourceFile.CommonJSModuleIndicator` (set by the binder).
    pub common_js_module_indicator: Node,
    /// Rust-only: the binder gave an expando assignment (Go
    /// `bindDeferredExpandoAssignment`) a symbol. When false, no node of the
    /// file has an `ASSIGNMENT` symbol, so the declaration transformer skips
    /// its expando walk (`transform_source_file`).
    pub has_expando_assignments: bool,
    /// Rust-only: the class-like nodes in which the binder named a private
    /// identifier declaration (`get_symbol_name_for_private_identifier`),
    /// in the order of the first such name in each. Go's binder gives the
    /// class symbol its id there (binder.go:375); the port gives these ids
    /// after the bind (`program::bind_all`).
    pub private_name_classes: Vec<Node>,
}

/// Go `*ast.Diagnostic`. Positions are Go positions (UTF-8 byte offsets).
/// `file` is the source file node, or nil for a global diagnostic.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub file: Node,
    pub pos: i32,
    pub end: i32,
    pub code: i32,
    pub category: crate::diagnostics::Category,
    /// Go `source` (tsgo#4712). When non-empty, a custom prefix (e.g. a
    /// content mapper's name) shown instead of "TS" before the code. It
    /// marks the diagnostic as coming from an external source whose ranges
    /// point into the file's original, untransformed text.
    pub source: String,
    /// Go `message`. The Go nil message is `crate::ast::NIL_MESSAGE`.
    pub message: &'static crate::diagnostics::Message,
    /// Go `messageText` (tsgo#4712): an already-localized message used when
    /// the message is nil, e.g. a diagnostic deserialized from an external
    /// process that owns its own localization.
    pub message_text: String,
    pub message_args: Vec<String>,
    pub message_chain: Vec<Diagnostic>,
    pub related_information: Vec<Diagnostic>,
    pub reports_unnecessary: bool,
    pub reports_deprecated: bool,
    /// Go `skippedOnNoEmit`: dropped from semantic diagnostics when noEmit is set.
    pub skipped_on_no_emit: bool,
    /// Go `repopulateInfo`: lets an incremental build recompute a module
    /// resolution diagnostic chain. `Arc` because diagnostics cross the
    /// checker threads.
    pub repopulate_info: Option<std::sync::Arc<crate::ast::RepopulateDiagnosticInfo>>,
}

/// Go `...any` diagnostic arguments. Go formats each with `%v`; we use
/// `ToString`. Example: `args![self.type_to_string(t), count]`.
#[macro_export]
macro_rules! args {
    ($($arg:expr),* $(,)?) => { vec![$(::std::string::ToString::to_string(&$arg)),*] };
}

/// Where a `LinkStore` keeps the record of a key.
#[derive(Clone, Copy, Debug)]
pub enum LinkSlot {
    /// An arena handle (`TypeId`, ...): an index into one page table for
    /// the whole arena.
    Arena(usize),
    /// A binder lineage index (`SymbolId`). The lineage never reuses an
    /// index, so in a long watch or editor session most indexes belong to
    /// dead file versions, which a new checker never reads. Indexes below
    /// the store's flat bound (`link_flat_ids`) use the arena table, as
    /// `Arena` does. The others use one page table per block of indexes
    /// that the store reads (`LinkStore::far_page`), so a store pays only
    /// for the blocks it uses.
    Lineage(usize),
    /// A node or flow node handle: (file, local index + 1). Each file has
    /// its own page table.
    File(usize, usize),
    /// Any other key (a synthetic node): the hash map.
    Map,
}

impl LinkSlot {
    /// The index of a key with slots in its table. Its place in its page is
    /// `index % LINK_PAGE_SIZE`, also for a lineage key in a block table, as
    /// the flat bounds and the block size are multiples of the page size.
    #[inline(always)]
    fn index(self) -> usize {
        match self {
            LinkSlot::Arena(index) | LinkSlot::Lineage(index) | LinkSlot::File(_, index) => index,
            LinkSlot::Map => unreachable!("map keys have no slot"),
        }
    }
}

/// A `LinkStore` key. Arena handles are dense small indexes, and node and
/// flow node handles are dense small indexes within a file, so their links
/// live in pages instead of a hash map.
pub trait LinkKey: Copy + Eq + std::hash::Hash {
    /// Where the record of this key lives.
    fn link_slot(self) -> LinkSlot;
}

macro_rules! arena_link_key {
    ($($name:ident),*) => {$(
        impl LinkKey for $name {
            #[inline]
            fn link_slot(self) -> LinkSlot {
                LinkSlot::Arena(self.index())
            }
        }
    )*};
}

arena_link_key!(
    TypeId,
    SignatureId,
    IndexInfoId,
    TypePredicateId,
    MapperId,
    InferenceContextId,
    SymbolTable
);

impl LinkKey for SymbolId {
    #[inline]
    fn link_slot(self) -> LinkSlot {
        LinkSlot::Lineage(self.index())
    }
}

/// Lineage indexes below this use the flat arena table of a dense store in
/// a CLI build (`LinkPage::CLI_FLAT_IDS`): at most 2 MiB of page pointers
/// per store. Go `core.PagedLinkStore` keeps keys below 2^24 in its page
/// list too (`maxPageCount` pages of 256 keys: a quarter of the page
/// pointers). A Go key is a dense symbol id; a lineage index is about two
/// per symbol (the lineage takes the even chunks, a checker's own symbols
/// the odd ones). So the dense stores of Sentry (5.4 M symbols, index
/// 10.8 M) are all flat, and VS Code (9.5 M symbols, index 19.0 M) keeps its
/// keys from here on in blocks (linkflat1: VS Code st made 27.1 M far page
/// calls with a bound of 2^22, and 4.1 M with this one).
const LINK_FLAT_IDS: usize = 1 << 24;

/// The flat bound of a store made in a long session (`link_flat_ids`): at
/// most 512 KiB of page pointers per store. (wgrowth1: a flat table for all
/// indexes grew by 8 bytes per 64 indexes ever bound, in each symbol link
/// store of each checker: about 7 MiB per config edit of a 600-file
/// project.)
const LINK_SESSION_FLAT_IDS: usize = 1 << 22;

/// The flat bound of a new store with pages `P`: `LINK_SESSION_FLAT_IDS`
/// in a language server, API or `tsc --watch` process, where the lineage
/// grows with each edit (`ast::frees_file_versions_by_default`), else
/// `P::CLI_FLAT_IDS`.
// PORT: Go has one bound. A store keeps the bound it was made with, so a
// store that lives across `ast::set_editor_process` (in a test process)
// still finds its records.
fn link_flat_ids<V: Default, P: LinkPage<V>>() -> usize {
    if crate::ast::frees_file_versions_by_default() {
        LINK_SESSION_FLAT_IDS
    } else {
        P::CLI_FLAT_IDS
    }
}

/// Lineage indexes from the flat bound on are in blocks of this many, with
/// one page table per block.
const LINK_BLOCK_SHIFT: usize = 16;

const _: () = assert!(
    LINK_FLAT_IDS % LINK_PAGE_SIZE == 0
        && LINK_SESSION_FLAT_IDS % LINK_PAGE_SIZE == 0
        && (1 << LINK_BLOCK_SHIFT) % LINK_PAGE_SIZE == 0,
    "a block page holds the keys of one flat page (`LinkSlot::index`)"
);

/// The block (an index into `LinkStore::files`) and the index in its block
/// of lineage index `index`, in a store with flat bound `flat_ids`. An index
/// below the bound wraps to a block past every block table, so a lookup of
/// it finds no page.
#[inline]
fn far_slot(flat_ids: usize, index: usize) -> (usize, usize) {
    let far = index.wrapping_sub(flat_ids);
    (far >> LINK_BLOCK_SHIFT, far & ((1 << LINK_BLOCK_SHIFT) - 1))
}

/// Files with an index below this get paged node slots. Synthetic nodes
/// (a file index near `u32::MAX`) use the hash map.
const LINK_MAX_FILES: u64 = 1 << 20;

/// The slot of a (file << 32 | local + 1) handle.
#[inline]
fn file_link_slot(handle: u64) -> LinkSlot {
    let file = handle >> 32;
    if file < LINK_MAX_FILES {
        LinkSlot::File(file as usize, (handle & 0xffff_ffff) as usize)
    } else {
        LinkSlot::Map
    }
}

impl LinkKey for Node {
    #[inline]
    fn link_slot(self) -> LinkSlot {
        file_link_slot(self.0)
    }
}

impl LinkKey for FlowNodeId {
    #[inline]
    fn link_slot(self) -> LinkSlot {
        file_link_slot(self.0)
    }
}

/// Keys per page. Pages are made on first use, so a store that few keys use
/// stays small.
const LINK_PAGE_SIZE: usize = 1 << 6;

/// The records of the `LINK_PAGE_SIZE` keys of one page of a `LinkStore`.
/// `DenseLinkPage` holds a place for every key, `SparseLinkPage` only the
/// records that its keys have. `index` is the index of a key of the page in
/// its table (`LinkSlot`); the page uses `index % LINK_PAGE_SIZE`.
pub trait LinkPage<V: Default> {
    /// The flat bound of lineage keys in a CLI build (`link_flat_ids`).
    const CLI_FLAT_IDS: usize;
    /// A page with no record.
    fn new_page() -> Box<Self>;
    /// The record of key `index`.
    fn record(&self, index: usize) -> Option<&V>;
    /// The record of key `index`, made with `V::default()` if it has none.
    fn record_or_default(&mut self, index: usize) -> &mut V;
    /// Adds the record of key `index`, which has none, with `value`.
    fn insert_record(&mut self, index: usize, value: V) -> &mut V;
    /// Removes the record of key `index` and returns it.
    fn remove_record(&mut self, index: usize) -> Option<V>;
}

/// The records of `LINK_PAGE_SIZE` keys in place, `None` for a key with no
/// record. A page costs 64 values, used or not, so a value must be 32 bytes
/// or less (a page of 2 KiB at most).
pub type DenseLinkPage<V> = [Option<V>; LINK_PAGE_SIZE];

impl<V: Default> LinkPage<V> for DenseLinkPage<V> {
    const CLI_FLAT_IDS: usize = LINK_FLAT_IDS;

    fn new_page() -> Box<Self> {
        const {
            assert!(
                size_of::<Option<V>>() <= 32,
                "a link value over 32 bytes goes in a Box or a SparseLinkStore"
            );
        }
        Box::new(std::array::from_fn(|_| None))
    }

    #[inline(always)]
    fn record(&self, index: usize) -> Option<&V> {
        self[index % LINK_PAGE_SIZE].as_ref()
    }

    #[inline(always)]
    fn record_or_default(&mut self, index: usize) -> &mut V {
        let cell = &mut self[index % LINK_PAGE_SIZE];
        match cell {
            Some(value) => value,
            None => new_link_record(cell),
        }
    }

    #[inline(always)]
    fn insert_record(&mut self, index: usize, value: V) -> &mut V {
        self[index % LINK_PAGE_SIZE].insert(value)
    }

    fn remove_record(&mut self, index: usize) -> Option<V> {
        self[index % LINK_PAGE_SIZE].take()
    }
}

/// The records of the keys of a page that have one, in the order they were
/// made, and the place of each key's record. A page costs 88 bytes and its
/// records, so it suits a store where few keys of a page have a record
/// (lspage1: 2% to 30% in most checker stores). A read is one more load
/// than a `DenseLinkPage` read, and a record of any size stays in place.
#[derive(Clone, Debug)]
pub struct SparseLinkPage<V> {
    records: Vec<V>,
    /// For each key of the page, 1 + the index of its record in `records`,
    /// or 0 when it has none.
    places: [u8; LINK_PAGE_SIZE],
}

impl<V> SparseLinkPage<V> {
    /// The capacity of `records` in a new page: 64 bytes, and at least 4
    /// records. Then it doubles, as a `Vec` does (`grow`).
    // PERF: each growth is an allocation and a copy. Growing one record at a
    // time cost 0.5% more instructions on zod; from 4 records, about 0.1%
    // more on effect than from 64 bytes.
    const FIRST: usize = {
        let size = if size_of::<V>() == 0 {
            1
        } else {
            size_of::<V>()
        };
        if 64 / size > 4 { 64 / size } else { 4 }
    };

    /// Adds the record of key `index`, which has none.
    // PERF: out of line, so an inlined `get` stays small.
    #[inline(never)]
    fn push(&mut self, index: usize, value: V) -> &mut V {
        if self.records.len() == self.records.capacity() {
            self.grow();
        }
        self.records.push(value);
        let place = self.records.len();
        self.places[index % LINK_PAGE_SIZE] = place as u8;
        &mut self.records[place - 1]
    }

    /// Doubles the capacity of `records`, as `Vec::push` does.
    // PERF: a new allocation, a copy and a sized free, not the `realloc` of
    // `Vec::push`. jemalloc's `realloc` (`do_rallocx`) has no thread cache
    // fast path, and a doubled small block always moves to another size
    // class (linkgrow1: VS Code st, the `realloc` path was most of the 0.13%
    // of instructions that record growth took). Same records, same order.
    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let mut grown = Vec::with_capacity((2 * self.records.capacity()).max(Self::FIRST));
        grown.append(&mut self.records);
        self.records = grown;
    }
}

impl<V: Default> LinkPage<V> for SparseLinkPage<V> {
    // PERF: the session bound in a CLI build too. A sparse store has few
    // records per page, so a flat table to 2^24 costs up to 2 MiB per store
    // for few records (linkflat1, VS Code st: the sparse stores made 1.35 M
    // of the 27.1 M far page calls, and flat tables to 2^24 for them cost
    // 12 MiB of peak RSS, 26 MiB in a default build).
    const CLI_FLAT_IDS: usize = LINK_SESSION_FLAT_IDS;

    fn new_page() -> Box<Self> {
        // A page is made for a new record, so its records are allocated now.
        Box::new(Self {
            records: Vec::with_capacity(Self::FIRST),
            places: [0; LINK_PAGE_SIZE],
        })
    }

    #[inline(always)]
    fn record(&self, index: usize) -> Option<&V> {
        // Place 0 (no record) wraps to an index past every record.
        self.records
            .get(usize::from(self.places[index % LINK_PAGE_SIZE]).wrapping_sub(1))
    }

    #[inline(always)]
    fn record_or_default(&mut self, index: usize) -> &mut V {
        let at = usize::from(self.places[index % LINK_PAGE_SIZE]).wrapping_sub(1);
        if at < self.records.len() {
            return &mut self.records[at];
        }
        self.push(index, V::default())
    }

    #[inline(always)]
    fn insert_record(&mut self, index: usize, value: V) -> &mut V {
        // A real check: a second record of a key would stay in `records`
        // with no place, and a later `remove_record` could not find the
        // place of the last record. A `DenseLinkPage` and the map replace
        // the record, which breaks nothing. The check reads the place that
        // `push` writes.
        assert!(
            self.places[index % LINK_PAGE_SIZE] == 0,
            "insert_record on a key with a record"
        );
        self.push(index, value)
    }

    fn remove_record(&mut self, index: usize) -> Option<V> {
        let at =
            usize::from(std::mem::take(&mut self.places[index % LINK_PAGE_SIZE])).checked_sub(1)?;
        let value = self.records.swap_remove(at);
        // The last record moved to `at`: its key gets that place.
        let moved = self.records.len() + 1;
        if at + 1 < moved {
            let key = self
                .places
                .iter()
                .position(|&place| usize::from(place) == moved)
                .expect("the place of the last record");
            self.places[key] = (at + 1) as u8;
        }
        Some(value)
    }
}

/// A page table: for each page of `LINK_PAGE_SIZE` keys, the page, or `None`
/// when no key of the page has a record.
type PageTable<P> = Vec<Option<Box<P>>>;

/// Makes the record of a key that has none.
// PERF: out of line, so an inlined `get` stays small; not `#[cold]`, because
// `get` calls it for every new record.
#[inline(never)]
fn new_link_record<V: Default>(cell: &mut Option<V>) -> &mut V {
    cell.insert(V::default())
}

/// Go `core.LinkStore[K, V]`: lazily created per-key link records.
/// Dense keys keep their records in pages (Go `core.PagedLinkStore`,
/// tsgo#4329). Other keys use a hash map. `get` reads an existing record
/// inline and adds a new page out of line.
///
/// A key finds its page in 3 dependent loads (the list of file tables, the
/// table of the file, the page) for a node key, 2 for an arena key. The page
/// kind `P` is set by the store:
/// - `DenseLinkPage` (the default) holds the values in place, so a read is
///   one more load. Each page costs 64 values, used or not, so it suits
///   stores where most keys of a page have a record, of 32 bytes or less.
///   Put a larger value in a `Box` (`LinkStore<Node, Box<V>>`, like the
///   pages of Go `core.PagedLinkStore`, which hold pointers into an arena,
///   core/linkstore.go:46): a page then costs 8 bytes per key, and a read
///   one more load.
/// - `SparseLinkPage` (`SparseLinkStore`) holds only the records that its
///   keys have, of any size: a read is two more loads.
#[derive(Clone, Debug)]
pub struct LinkStore<K: LinkKey, V: Default, P: LinkPage<V> = DenseLinkPage<V>> {
    /// Page table of arena keys: one flat table for the whole arena (for
    /// lineage keys, up to `flat_ids`).
    arena: PageTable<P>,
    /// Page tables of file keys, by file. A store of lineage keys has no
    /// file keys: it keeps the page tables of its blocks here (`far_slot`).
    files: Vec<PageTable<P>>,
    map: FxHashMap<K, V>,
    /// The flat bound of lineage keys (`link_flat_ids` when the store was
    /// made).
    flat_ids: usize,
}

/// A `LinkStore` of `SparseLinkPage`s, for records that few keys of a page
/// have (lspage1: on VS Code, 7% of the keys of a `type_node_links` page).
// PORT: Go keeps one page kind (`core.PagedLinkStore`); the page kind does
// not change which keys have a record.
pub type SparseLinkStore<K, V> = LinkStore<K, V, SparseLinkPage<V>>;

impl<K: LinkKey, V: Default, P: LinkPage<V>> Default for LinkStore<K, V, P> {
    fn default() -> Self {
        Self {
            arena: Vec::new(),
            files: Vec::new(),
            map: FxHashMap::default(),
            flat_ids: link_flat_ids::<V, P>(),
        }
    }
}

impl<K: LinkKey, V: Default, P: LinkPage<V>> LinkStore<K, V, P> {
    /// The page of a key with slots, or `None` when it is absent.
    // PERF: a lineage key inside the flat table reads like an arena key.
    #[inline(always)]
    fn page(&self, slot: LinkSlot) -> Option<&P> {
        let (table, index) = match slot {
            LinkSlot::Arena(index) => (&self.arena, index),
            LinkSlot::Lineage(index) if index / LINK_PAGE_SIZE < self.arena.len() => {
                (&self.arena, index)
            }
            LinkSlot::Lineage(index) => return self.far_page(index),
            LinkSlot::File(file, index) => (self.files.get(file)?, index),
            LinkSlot::Map => return None,
        };
        table.get(index / LINK_PAGE_SIZE)?.as_deref()
    }

    /// `page` of a lineage key past the flat table: its block page, or
    /// `None` when the page is absent or the key belongs in the flat table.
    #[inline(never)]
    fn far_page(&self, index: usize) -> Option<&P> {
        self.far_lookup(index)
    }

    #[inline(always)]
    fn far_lookup(&self, index: usize) -> Option<&P> {
        let (block, index) = far_slot(self.flat_ids, index);
        self.files
            .get(block)?
            .get(index / LINK_PAGE_SIZE)?
            .as_deref()
    }

    /// `page_mut` of a lineage key past the flat table.
    // PERF: the page lookup runs twice, as in `page_mut`, and LLVM merges
    // them. `#[cold]` keeps the callers laid out for flat keys, which most
    // reads of a CLI build are; a larger build or a long session that passes
    // the flat bound pays the call.
    #[cold]
    #[inline(never)]
    fn far_page_mut(&mut self, key: K, index: usize) -> &mut P {
        if self.far_lookup(index).is_none() {
            return self.add_page(key);
        }
        let (block, index) = far_slot(self.flat_ids, index);
        self.files[block][index / LINK_PAGE_SIZE]
            .as_deref_mut()
            .expect("link page")
    }

    /// The page of a key with slots. Adds the page if it is absent.
    // PERF: the page lookup runs twice in the source (a shared lookup, then
    // the mutable one, which the borrow checker needs), but the second one
    // reads the same memory with no store between, so LLVM merges them.
    // A lineage key past the flat table goes to `far_page_mut` first, so
    // `page` takes only its flat arm here and the merge above still holds.
    #[inline(always)]
    fn page_mut(&mut self, key: K, slot: LinkSlot) -> &mut P {
        if let LinkSlot::Lineage(index) = slot
            && index / LINK_PAGE_SIZE >= self.arena.len()
        {
            return self.far_page_mut(key, index);
        }
        if self.page(slot).is_none() {
            return self.add_page(key);
        }
        let (table, index) = match slot {
            LinkSlot::Arena(index) | LinkSlot::Lineage(index) => (&mut self.arena, index),
            LinkSlot::File(file, index) => (&mut self.files[file], index),
            LinkSlot::Map => unreachable!("map keys have no slot"),
        };
        table[index / LINK_PAGE_SIZE]
            .as_deref_mut()
            .expect("link page")
    }

    /// `page_mut` when the page of the key is absent: adds the page (and the
    /// file or block table) first. The key, not its 24-byte `LinkSlot`, is
    /// passed, so it goes in a register.
    #[cold]
    #[inline(never)]
    fn add_page(&mut self, key: K) -> &mut P {
        let (file, index) = match key.link_slot() {
            LinkSlot::Arena(index) => return Self::table_page(&mut self.arena, index),
            LinkSlot::Lineage(index) if index < self.flat_ids => {
                // The flat table stops at `flat_ids`; so does its capacity.
                let pages = index / LINK_PAGE_SIZE + 1;
                if pages > self.arena.capacity() {
                    let capacity =
                        (2 * self.arena.capacity()).clamp(pages, self.flat_ids / LINK_PAGE_SIZE);
                    self.arena.reserve_exact(capacity - self.arena.len());
                }
                return Self::table_page(&mut self.arena, index);
            }
            LinkSlot::Lineage(index) => far_slot(self.flat_ids, index),
            LinkSlot::File(file, index) => (file, index),
            LinkSlot::Map => unreachable!("map keys have no slot"),
        };
        if file >= self.files.len() {
            self.files.resize_with(file + 1, Vec::new);
        }
        Self::table_page(&mut self.files[file], index)
    }

    /// The page of `index` in `table`, added if it is absent.
    fn table_page(table: &mut PageTable<P>, index: usize) -> &mut P {
        let entry = index / LINK_PAGE_SIZE;
        if entry >= table.len() {
            table.resize_with(entry + 1, || None);
        }
        table[entry].get_or_insert_with(P::new_page)
    }

    /// Go `store.Get(key)`: creates the record on first use.
    #[inline]
    pub fn get(&mut self, key: K) -> &mut V {
        let slot = key.link_slot();
        if matches!(slot, LinkSlot::Map) {
            return self.map_get(key);
        }
        self.page_mut(key, slot).record_or_default(slot.index())
    }

    #[cold]
    #[inline(never)]
    fn map_get(&mut self, key: K) -> &mut V {
        self.map.entry(key).or_default()
    }

    /// Go `store.Get(key)` followed by writes to the new record, for a key
    /// that has no record (a symbol or type made just before): adds the
    /// record with `value` and returns it.
    // PERF: an inlined caller builds `value` in its dense page slot, and the
    // default record is not written first.
    #[inline(always)]
    pub fn insert_new(&mut self, key: K, value: V) -> &mut V {
        debug_assert!(!self.has(key), "insert_new on a key with a record");
        let slot = key.link_slot();
        if matches!(slot, LinkSlot::Map) {
            return self.map_insert_new(key, value);
        }
        self.page_mut(key, slot).insert_record(slot.index(), value)
    }

    #[cold]
    #[inline(never)]
    fn map_insert_new(&mut self, key: K, value: V) -> &mut V {
        self.map.entry(key).insert_entry(value).into_mut()
    }

    /// Go `store.Has(key)`.
    #[inline]
    #[must_use]
    pub fn has(&self, key: K) -> bool {
        match key.link_slot() {
            LinkSlot::Map => self.map.contains_key(&key),
            slot => self
                .page(slot)
                .is_some_and(|page| page.record(slot.index()).is_some()),
        }
    }

    /// Go `store.TryGet(key)`.
    #[inline]
    #[must_use]
    pub fn try_get(&self, key: K) -> Option<&V> {
        match key.link_slot() {
            LinkSlot::Map => self.map.get(&key),
            slot => self.page(slot)?.record(slot.index()),
        }
    }

    /// Removes the record of `key` and returns it.
    // PORT: not in Go, whose `core.LinkStore` never deletes. The print
    // scopes of the checker drop the records of freed synthetic nodes.
    pub fn remove(&mut self, key: K) -> Option<V> {
        match key.link_slot() {
            LinkSlot::Map => self.map.remove(&key),
            slot => {
                if !self.has(key) {
                    return None;
                }
                self.page_mut(key, slot).remove_record(slot.index())
            }
        }
    }

    /// True when no key without a slot (a synthetic node, for a `Node` key)
    /// has a record.
    #[must_use]
    pub fn map_is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

// PORT: no Go counterpart. The filter of a symbol table (`Table::filter`)
// never hides an entry: every way to add, remove or rename entries keeps it.
#[cfg(test)]
mod table_filter_tests {
    use super::*;

    #[test]
    fn table_filter_keeps_every_entry_findable() {
        let mut arena = SymbolArena::new();
        let name = |n: usize| Name::from(format!("corefix1_name_{n}").as_str());
        for size in [0, 1, 7, 8, 9, 40, 255, 256, 300] {
            let set = arena.new_table();
            let built =
                arena.push_table_from_entries((0..size).map(|n| (name(n), SymbolId(n as u32 + 1))));
            for n in 0..size {
                arena.set(set, name(n), SymbolId(n as u32 + 1));
            }
            for n in (0..size).step_by(3) {
                arena.delete(set, name(n).as_str());
            }
            for n in 0..size + 50 {
                let expected = if n < size {
                    SymbolId(n as u32 + 1)
                } else {
                    SymbolId::NIL
                };
                assert_eq!(
                    arena.get_name(built, &name(n)),
                    expected,
                    "built {size} {n}"
                );
                assert_eq!(
                    arena.get(built, name(n).as_str()),
                    expected,
                    "built {size} {n}"
                );
                let expected = if n % 3 == 0 { SymbolId::NIL } else { expected };
                assert_eq!(arena.get_name(set, &name(n)), expected, "set {size} {n}");
                assert_eq!(arena.get(set, name(n).as_str()), expected, "set {size} {n}");
            }
            let copy = arena.clone_table(set);
            for n in 0..size {
                assert_eq!(
                    arena.get_name(copy, &name(n)),
                    arena.get_name(set, &name(n))
                );
            }
        }
        // A table made with room for 200 entries grows past its index, and
        // `reserve` grows it again.
        let grown = arena.new_table_with_capacity(200);
        for n in 0..300 {
            arena.set(grown, name(n), SymbolId(n as u32 + 1));
            if n == 280 {
                arena.reserve(grown, 1000);
            }
        }
        for n in 0..350 {
            let expected = if n < 300 {
                SymbolId(n as u32 + 1)
            } else {
                SymbolId::NIL
            };
            assert_eq!(arena.get_name(grown, &name(n)), expected, "grown {n}");
            assert_eq!(arena.get(grown, name(n).as_str()), expected, "grown {n}");
        }
    }
}

// PORT: no Go counterpart. The pages of `LinkStore` (AST node records step 7).
#[cfg(test)]
mod link_store_tests {
    use super::*;

    // `get` makes a default record, `insert_new` a record with a value, and
    // `has` and `try_get` see only keys with a record: not the other keys of
    // a page, a file or the map. File keys, synthetic (map) keys and arena
    // keys with a boxed value.
    #[test]
    fn link_store_pages_keep_records_by_key() {
        let node = |file: u64, local: u64| Node(file << 32 | local);
        let mut nodes = LinkStore::<Node, u32>::default();
        let a = node(3, 5);
        assert!(!nodes.has(a) && nodes.try_get(a).is_none());
        *nodes.get(a) = 7;
        assert_eq!(nodes.try_get(a), Some(&7));
        assert!(!nodes.has(node(3, 6)), "a key in the same page");
        assert_eq!(*nodes.get(node(3, 6)), 0, "get makes a default record");
        assert!(nodes.has(node(3, 6)));
        assert!(!nodes.has(node(1, 5)), "a key of another file");
        let far = node(0, 64 * 1000 + 1);
        *nodes.insert_new(far, 9) += 1;
        assert_eq!(nodes.try_get(far), Some(&10));
        let synthetic = node(u64::from(u32::MAX) - 1, 5);
        *nodes.get(synthetic) = 4;
        assert_eq!(nodes.try_get(synthetic), Some(&4));
        assert!(!nodes.has(node(u64::from(u32::MAX) - 1, 6)));

        let mut symbols = LinkStore::<SymbolId, Box<[u64; 8]>>::default();
        symbols.get(SymbolId(70))[1] = 2;
        symbols.insert_new(SymbolId(1), Box::new([1; 8]));
        assert_eq!(symbols.try_get(SymbolId(70)).map(|v| v[1]), Some(2));
        assert_eq!(symbols.try_get(SymbolId(1)).map(|v| v[7]), Some(1));
        assert!(!symbols.has(SymbolId(71)) && !symbols.has(SymbolId(64 * 50)));
    }

    // `insert_new` on a key that has a record is a caller bug. A sparse
    // page checks it in a release build too: the second record would have
    // no place (`SparseLinkPage::insert_record`).
    #[test]
    #[should_panic(expected = "on a key with a record")]
    fn sparse_link_store_insert_new_on_a_key_with_a_record_panics() {
        let mut symbols = SparseLinkStore::<SymbolId, u64>::default();
        symbols.insert_new(SymbolId(1), 1);
        symbols.insert_new(SymbolId(1), 2);
    }

    // Symbol keys from the flat bound on keep their records in pages by
    // block: a store with a few far keys has no page table entries for the
    // indexes between them, and every key still finds its own record. Both
    // page kinds, at the CLI and the session bound.
    #[test]
    fn link_store_far_symbol_keys_use_blocks() {
        for flat_ids in [LINK_FLAT_IDS, LINK_SESSION_FLAT_IDS] {
            far_symbol_keys_use_blocks::<DenseLinkPage<u64>>(flat_ids);
            far_symbol_keys_use_blocks::<SparseLinkPage<u64>>(flat_ids);
        }
    }

    fn far_symbol_keys_use_blocks<P: LinkPage<u64>>(flat_ids: usize) {
        let mut symbols = LinkStore::<SymbolId, u64, P> {
            flat_ids,
            ..LinkStore::default()
        };
        let flat = flat_ids as u32;
        let block = 1u32 << LINK_BLOCK_SHIFT;
        let keys = [
            SymbolId(5),
            SymbolId(flat - 1),
            SymbolId(flat),
            SymbolId(flat + 70),
            SymbolId(flat + 900 * block + 3),
            SymbolId(u32::MAX - 1),
        ];
        for (n, key) in keys.into_iter().enumerate() {
            assert!(!symbols.has(key) && symbols.try_get(key).is_none());
            *symbols.get(key) = n as u64 + 1;
        }
        *symbols.insert_new(SymbolId(flat + 900 * block + 4), 40) += 2;
        for (n, key) in keys.into_iter().enumerate() {
            assert_eq!(symbols.try_get(key), Some(&(n as u64 + 1)));
            *symbols.get(key) += 10;
            assert_eq!(symbols.try_get(key), Some(&(n as u64 + 11)));
        }
        assert_eq!(symbols.try_get(SymbolId(flat + 900 * block + 4)), Some(&42));
        for absent in [
            6,
            flat - 2,
            flat + 1,
            flat + 64,
            flat + 899 * block,
            u32::MAX - 2,
        ] {
            assert!(!symbols.has(SymbolId(absent)), "{absent}");
        }
        assert_eq!(symbols.arena.len(), flat_ids / LINK_PAGE_SIZE);
        let far_entries: usize = symbols.files.iter().map(Vec::len).sum();
        assert!(far_entries < 3 * (1 << LINK_BLOCK_SHIFT) / LINK_PAGE_SIZE);
    }

    // A sparse page keeps the record of each key that has one, made by `get`
    // or `insert_new` in any order, up to every key of the page. The other
    // keys of the page and of the next pages have none.
    #[test]
    fn sparse_link_pages_keep_records_by_key() {
        let node = |local: u64| Node(2 << 32 | local);
        let mut nodes = SparseLinkStore::<Node, [u32; 5]>::default();
        let order: Vec<u64> = (0..64).map(|n| 64 + n * 37 % 64).collect();
        for (n, &local) in order.iter().enumerate() {
            assert!(order[n..].iter().all(|&later| !nodes.has(node(later))));
            if n % 2 == 0 {
                nodes.get(node(local))[0] = local as u32;
            } else {
                nodes.insert_new(node(local), [local as u32; 5]);
            }
        }
        for &local in &order {
            nodes.get(node(local))[4] += 1;
            let record = nodes.try_get(node(local)).expect("record");
            assert_eq!(record[0], local as u32);
            assert_eq!(
                record[4],
                if local % 2 == 0 { 1 } else { local as u32 + 1 },
                "{local}"
            );
        }
        assert!(!nodes.has(node(63)) && !nodes.has(node(128)));
        assert!(nodes.try_get(node(200)).is_none());
    }

    // `remove` takes the record of a key and leaves the other records of its
    // page, on dense and sparse pages: a sparse page moves its last record
    // into the freed place.
    #[test]
    fn link_store_remove_keeps_the_other_records() {
        let node = |local: u64| Node(2 << 32 | local);
        let mut dense = LinkStore::<Node, u32>::default();
        let mut sparse = SparseLinkStore::<Node, u32>::default();
        for local in 64..72 {
            *dense.get(node(local)) = local as u32;
            *sparse.get(node(local)) = local as u32;
        }
        for local in [66, 71, 64, 66, 200] {
            let want = dense.has(node(local)).then_some(local as u32);
            assert_eq!(dense.remove(node(local)), want, "dense {local}");
            assert_eq!(sparse.remove(node(local)), want, "sparse {local}");
        }
        for local in 64..72 {
            let want = (![64, 66, 71].contains(&local)).then_some(local as u32);
            assert_eq!(dense.try_get(node(local)).copied(), want, "dense {local}");
            assert_eq!(sparse.try_get(node(local)).copied(), want, "sparse {local}");
        }
        *sparse.get(node(66)) = 1;
        assert_eq!(sparse.try_get(node(66)), Some(&1));
        assert_eq!(sparse.try_get(node(70)), Some(&70));
    }
}

// Go panics and unported hits: `gopanic.rs` in goport_util.
pub use goport_util::core::*;

/// Runs `f` and returns the text of the Go panic that it raises. Fails the
/// test when `f` does not panic or raises a plain Rust panic. Tests of the
/// Go `debug.*` sites (`gostd::debug`) use it. Not `cfg(test)`: the api
/// tests in ts_goport use it too, and `cfg(test)` is per crate.
#[doc(hidden)]
pub fn go_panic_text(f: impl FnOnce()) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("no panic");
    match payload.downcast::<GoPanic>() {
        Ok(p) => p.message,
        Err(_) => panic!("not a GoPanic"),
    }
}

/// One version of a loaded source file: one per file id. The file registry
/// (`ast/store.rs`) owns it from `publish_file_stores` on, or the
/// `FileVersion` of a freeable file version (lsshells M3b); read it with
/// `crate::ast::go_file` (a `FileRef` guard) or `crate::ast::with_go_file`.
/// Program versions that share a file version share this value. Parser
/// data is ready when the file is published. The binder fills the
/// `OnceLock` fields once per file version.
pub struct GoFile {
    /// The `SourceFile` node. Its nodes live in a node store (`ast::store`).
    pub root: Node,
    /// Go `node.Flags` from the parser for each node, indexed by
    /// `NodeId::index()`. It includes the Go parser context flags.
    pub parser_flags: Vec<NodeFlags>,
    /// Go `ast.SourceFile` fields that the parser and program set.
    pub info: crate::program::SourceFileInfo,
    /// The binder fields of the nodes that are not in their node records
    /// (`ast/store.rs`, `NodeRecord`): set by the install with the records.
    pub node_bind: std::sync::OnceLock<FileNodeBind>,
    pub file_bind: std::sync::OnceLock<FileBindData>,
    pub flow_nodes: std::sync::OnceLock<Vec<FlowNode>>,
}

/// Go `Program` as the checker sees it: one per program version (Go makes a
/// new `Program` for each edit). Read the current one with `prog()`. Its
/// files live in the file registry (`crate::ast::go_file`), and versions
/// share the file versions they have in common.
pub struct GoProgram {
    /// Unique in the process, from `next_program_id`. It keys the checker
    /// pool and the frontend of the program on the loading thread.
    pub id: u32,
    /// One leaked copy per distinct options value
    /// (`program::intern_compiler_options`), so program versions with the
    /// same options share it.
    pub options: &'static crate::options::CompilerOptions,
    // The binder symbols of the program and its file order
    // (`source_file_order`) are in its tables (`program::bound_symbols`,
    // lsshells M2c), so a release frees them.
    /// Program state (`program::state()`). Set once, after the files are
    /// published.
    // PORT: the shell (this struct with its state) stays leaked, because
    // checker code keeps `&'static GoProgram` borrows. It holds only small
    // values; the per-version data is in the tables.
    pub(crate) state: std::sync::OnceLock<crate::program::ProgramState>,
}

static NEXT_PROGRAM_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// A new `GoProgram::id`: 1 for the first program of the process, then 2, 3...
#[must_use]
pub fn next_program_id() -> u32 {
    NEXT_PROGRAM_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// The current program of this thread. Const init with no destructor,
    /// so `prog()` reads it with one thread-local load.
    static CURRENT: std::cell::Cell<Option<&'static GoProgram>> =
        const { std::cell::Cell::new(None) };
}

/// The program of a one-program process (`set_prog`). A thread with no
/// current program reads it. A multi-program process never sets it, so a
/// missed `enter_program` panics and does not read the wrong program.
static DEFAULT: std::sync::OnceLock<&'static GoProgram> = std::sync::OnceLock::new();

/// Set by `register_program_version`. Then `set_prog` panics.
static MULTI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True in a multi-program process (watch, language server, tests): a
/// program version was registered, and `release_program` can free checkers.
#[inline]
pub fn is_multi_program() -> bool {
    MULTI.load(std::sync::atomic::Ordering::Relaxed)
}

/// Installs the program of a one-program process and makes it current on
/// this thread. Call once. The caller publishes the files of the program
/// first (`crate::ast::publish_file_stores`).
pub fn set_prog(program: &'static GoProgram) {
    assert!(
        !MULTI.load(std::sync::atomic::Ordering::SeqCst),
        "set_prog in a multi-program process"
    );
    assert!(DEFAULT.set(program).is_ok(), "GoProgram already installed");
    CURRENT.set(Some(program));
}

/// Registers a program version of a multi-program process (watch, language
/// server, tests). It does not make `program` current; use `enter_program`.
pub fn register_program_version(program: &'static GoProgram) {
    MULTI.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        DEFAULT.get().is_none(),
        "program version {} registered in a one-program process",
        program.id
    );
}

/// Sets the current program of this thread with no restore. Only for thread
/// setup (`program::WorkerSeed` on checker and bind threads).
pub fn set_thread_program(program: Option<&'static GoProgram>) {
    CURRENT.set(program);
}

/// Makes `program` current on this thread until the scope drops. `None`
/// clears it, for example while the frontend parses a new version.
#[must_use = "the program is current only while the scope lives"]
pub fn enter_program(program: Option<&'static GoProgram>) -> ProgramScope {
    ProgramScope {
        previous: CURRENT.replace(program),
        _not_send: std::marker::PhantomData,
    }
}

/// From `enter_program`. On drop it restores the previous current program.
/// It is `!Send`, so it drops on the thread that made it.
pub struct ProgramScope {
    previous: Option<&'static GoProgram>,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Drop for ProgramScope {
    fn drop(&mut self) {
        CURRENT.set(self.previous);
    }
}

/// The current program of this thread, or `None`. The ported parser reads
/// nodes before the program exists.
#[inline]
#[must_use]
pub fn try_prog() -> Option<&'static GoProgram> {
    CURRENT.get().or_else(default_prog)
}

/// `try_prog` on a thread with no current program.
#[cold]
#[inline(never)]
fn default_prog() -> Option<&'static GoProgram> {
    DEFAULT.get().copied()
}

/// The current program of this thread. Go code reads nodes without a
/// context; this is how node accessors reach the AST.
#[inline]
#[must_use]
pub fn prog() -> &'static GoProgram {
    try_prog().expect("no current program; use core::enter_program")
}

// Go: core/version.go:8 version
// This is a var so it can be overridden by ldflags.
// PORT: Go release builds set it with `-ldflags -X ...core.version=<v>`
// (Herebyfile.mjs getReleaseBuildFlags). The port reads the build-time env
// var GOPORT_BUILD_VERSION instead (build-release.sh: RELEASE_VERSION).
// Without it the value is Go's default, as in the pinned reference build.
pub(crate) const VERSION: &str = match option_env!("GOPORT_BUILD_VERSION") {
    Some(version) => version,
    None => "7.1.0-beta",
};

// Go: core/version.go:10 Version
pub fn version() -> &'static str {
    VERSION
}

// Go: core/version.go:14 versionMajorMinor
// PORT: a const, so a GOPORT_BUILD_VERSION with no second '.' stops the
// build where Go panics at start.
const VERSION_MAJOR_MINOR: &str = {
    let bytes = VERSION.as_bytes();
    let mut seen_major = false;
    let mut i = 0;
    loop {
        assert!(i < bytes.len(), "invalid version string");
        if bytes[i] == b'.' {
            if seen_major {
                break;
            }
            seen_major = true;
        }
        i += 1;
    }
    VERSION.split_at(i).0
};

// Go: core/version.go:31 VersionMajorMinor
pub fn version_major_minor() -> &'static str {
    VERSION_MAJOR_MINOR
}
