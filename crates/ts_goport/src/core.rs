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

pub use crate::ast::node::Node;

mod symbols;
pub use goport_cell::heap::live_bytes;
pub use symbols::*;

/// Go `ast.PatternAmbientModule`.
#[derive(Clone, Debug)]
pub struct PatternAmbientModule {
    pub pattern_prefix: String,
    pub pattern_suffix: String,
    pub symbol: SymbolId,
}

/// Binder output for one source file. Go stores these on `ast.SourceFile`.
#[derive(Debug, Default)]
pub struct FileBindData {
    /// The memory of the symbols, tables and flow nodes of the file.
    pub heap: goport_cell::heap::Pages,
    /// Rust-only: the number of flow nodes (`checker/flow_skip.rs`).
    pub flow_count: u32,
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
    /// The name of `file`, "" for nil. The compares read it: a checker of the
    /// API can keep a diagnostic longer than the file version lives.
    pub file_name: &'static str,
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

/// A `LinkStore` key: a symbol or a node. It takes a dense index at its first
/// record, so the records are in pages, not in a hash map. An index is for
/// all the stores of the process and is never used again.
pub trait LinkKey: Copy {
    /// The index of the key, for a read. 0: no store has a record of it.
    fn link_slot(self) -> usize;
    /// `link_slot` for a key that gets a record. It gives the key its index.
    fn new_link_slot(self) -> usize;
}

/// The next link index of a symbol (`SymbolId::link_index`). An index is for
/// all the stores of a process. 0 is a symbol with no record in any store.
static NEXT_LINK_INDEX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Link indexes that a thread takes at a time.
const LINK_INDEX_BLOCK: u32 = LINK_PAGE_SIZE as u32;

/// Gives `symbol` its link index, if no other thread has done it.
#[cold]
#[inline(never)]
fn give_link_index(symbol: SymbolId) -> u32 {
    use std::cell::Cell;
    use std::sync::atomic::Ordering::Relaxed;
    thread_local! {
        /// The next index of this thread and the number left in its block.
        static BLOCK: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    }
    BLOCK.with(|block| {
        let (mut next, mut left) = block.get();
        if left == 0 {
            // The first block starts at 1: index 0 is nil.
            next = NEXT_LINK_INDEX.fetch_add(LINK_INDEX_BLOCK, Relaxed);
            left = LINK_INDEX_BLOCK;
        }
        let index = symbol.publish_link_index(next);
        if index == next {
            (next, left) = (next + 1, left - 1);
        }
        block.set((next, left));
        index
    })
}

impl LinkKey for SymbolId {
    #[inline(always)]
    fn link_slot(self) -> usize {
        self.link_index() as usize
    }

    #[inline(always)]
    fn new_link_slot(self) -> usize {
        match self.link_index() {
            0 => give_link_index(self) as usize,
            index => index as usize,
        }
    }
}

impl LinkKey for Node {
    #[inline(always)]
    fn link_slot(self) -> usize {
        self.known_id() as usize
    }

    #[inline(always)]
    fn new_link_slot(self) -> usize {
        self.id() as usize
    }
}

/// Indexes below this use the flat arena table of a dense store in
/// a CLI build (`LinkPage::CLI_FLAT_IDS`): at most 2 MiB of page pointers
/// per store. Go `core.PagedLinkStore` keeps keys below 2^24 in its page
/// list too (`maxPageCount` pages of 256 keys: a quarter of the page
/// pointers). A Go key is a dense symbol id. A key here is a dense index too. So the dense stores of Sentry (5.4 M symbols, index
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
/// in a language server, API or `tsc --watch` process, where the indexes
/// grow with each edit (`ast::frees_file_versions_by_default`), else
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

/// Indexes from the flat bound on are in blocks of this many, with
/// one page table per block.
const LINK_BLOCK_SHIFT: usize = 16;

const _: () = assert!(
    LINK_FLAT_IDS % LINK_PAGE_SIZE == 0
        && LINK_SESSION_FLAT_IDS % LINK_PAGE_SIZE == 0
        && (1 << LINK_BLOCK_SHIFT) % LINK_PAGE_SIZE == 0,
    "a block page holds the keys of one flat page (`far_slot`)"
);

/// The block (an index into `LinkStore::files`) and the index in its block
/// of index `index`, in a store with flat bound `flat_ids`. An index
/// below the bound wraps to a block past every block table, so a lookup of
/// it finds no page.
#[inline]
fn far_slot(flat_ids: usize, index: usize) -> (usize, usize) {
    let far = index.wrapping_sub(flat_ids);
    (far >> LINK_BLOCK_SHIFT, far & ((1 << LINK_BLOCK_SHIFT) - 1))
}

/// Keys per page. Pages are made on first use, so a store that few keys use
/// stays small.
const LINK_PAGE_SIZE: usize = 1 << 6;

/// The records of the `LINK_PAGE_SIZE` keys of one page of a `LinkStore`.
/// `DenseLinkPage` holds a place for every key, `SparseLinkPage` only the
/// records that its keys have. `index` is the index of a key of the page in
/// its table; the page uses `index % LINK_PAGE_SIZE`.
pub trait LinkPage<V: Default> {
    /// The flat bound in a CLI build (`link_flat_ids`).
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

/// Go `core.LinkStore[K, V]`: lazily created per-key link records, in pages
/// (Go `core.PagedLinkStore`, tsgo#4329). `get` reads an existing record
/// inline and adds a new page out of line.
///
/// A key finds its page in 2 dependent loads. The page kind `P` is set by
/// the store:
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
    /// Page table of the keys with an index below `flat_ids`.
    arena: PageTable<P>,
    /// Page tables of the blocks of the other keys (`far_slot`).
    far: Vec<PageTable<P>>,
    /// The flat bound (`link_flat_ids` when the store was made).
    flat_ids: usize,
    key: std::marker::PhantomData<fn(K) -> V>,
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
            far: Vec::new(),
            flat_ids: link_flat_ids::<V, P>(),
            key: std::marker::PhantomData,
        }
    }
}

impl<K: LinkKey, V: Default, P: LinkPage<V>> LinkStore<K, V, P> {
    /// A store for a few keys with near indexes (one file, one call): it has
    /// no flat table, whose size follows the largest index.
    #[must_use]
    pub fn small() -> Self {
        Self {
            flat_ids: 0,
            ..Self::default()
        }
    }

    /// The page of a key, or `None` when it is absent.
    #[inline(always)]
    fn page(&self, index: usize) -> Option<&P> {
        match self.arena.get(index / LINK_PAGE_SIZE) {
            Some(page) => page.as_deref(),
            None => self.far_page(index),
        }
    }

    /// `page` of a key past the flat table: its block page, or `None` when
    /// the page is absent or the key belongs in the flat table.
    #[inline(never)]
    fn far_page(&self, index: usize) -> Option<&P> {
        self.far_lookup(index)
    }

    #[inline(always)]
    fn far_lookup(&self, index: usize) -> Option<&P> {
        let (block, index) = far_slot(self.flat_ids, index);
        self.far
            .get(block)?
            .get(index / LINK_PAGE_SIZE)?
            .as_deref()
    }

    /// `page_mut` of a key past the flat table.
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
        self.far[block][index / LINK_PAGE_SIZE]
            .as_deref_mut()
            .expect("link page")
    }

    /// The page of a key. Adds the page if it is absent.
    // PERF: the page lookup runs twice in the source (a shared lookup, then
    // the mutable one, which the borrow checker needs), but the second one
    // reads the same memory with no store between, so LLVM merges them.
    // A key past the flat table goes to `far_page_mut` first.
    #[inline(always)]
    fn page_mut(&mut self, key: K, index: usize) -> &mut P {
        if index / LINK_PAGE_SIZE >= self.arena.len() {
            return self.far_page_mut(key, index);
        }
        if self.page(index).is_none() {
            return self.add_page(key);
        }
        self.arena[index / LINK_PAGE_SIZE]
            .as_deref_mut()
            .expect("link page")
    }

    /// `page_mut` when the page of the key is absent: adds the page (and the
    /// block table) first.
    #[cold]
    #[inline(never)]
    fn add_page(&mut self, key: K) -> &mut P {
        let index = key.new_link_slot();
        if index < self.flat_ids {
            // The flat table stops at `flat_ids`; so does its capacity.
            let pages = index / LINK_PAGE_SIZE + 1;
            if pages > self.arena.capacity() {
                let capacity =
                    (2 * self.arena.capacity()).clamp(pages, self.flat_ids / LINK_PAGE_SIZE);
                self.arena.reserve_exact(capacity - self.arena.len());
            }
            return Self::table_page(&mut self.arena, index);
        }
        let (block, index) = far_slot(self.flat_ids, index);
        if block >= self.far.len() {
            self.far.resize_with(block + 1, Vec::new);
        }
        Self::table_page(&mut self.far[block], index)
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
        let index = key.new_link_slot();
        self.page_mut(key, index).record_or_default(index)
    }

    /// Go `store.Get(key)` followed by writes to the new record, for a key
    /// that has no record (a symbol or type made just before): adds the
    /// record with `value` and returns it.
    // PERF: an inlined caller builds `value` in its dense page slot, and the
    // default record is not written first.
    #[inline(always)]
    pub fn insert_new(&mut self, key: K, value: V) -> &mut V {
        debug_assert!(!self.has(key), "insert_new on a key with a record");
        let index = key.new_link_slot();
        self.page_mut(key, index).insert_record(index, value)
    }

    /// Go `store.Has(key)`.
    #[inline]
    #[must_use]
    pub fn has(&self, key: K) -> bool {
        self.try_get(key).is_some()
    }

    /// Go `store.TryGet(key)`.
    #[inline]
    #[must_use]
    pub fn try_get(&self, key: K) -> Option<&V> {
        let index = key.link_slot();
        self.page(index)?.record(index)
    }

    /// Removes the record of `key` and returns it.
    // PORT: not in Go, whose `core.LinkStore` never deletes. The print
    // scopes of the checker drop the records of freed synthetic nodes.
    pub fn remove(&mut self, key: K) -> Option<V> {
        if !self.has(key) {
            return None;
        }
        let index = key.link_slot();
        self.page_mut(key, index).remove_record(index)
    }
}

#[cfg(test)]
mod link_store_tests {
    use super::*;

    /// A key with a link index, as a symbol has.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct Key(u32);

    impl LinkKey for Key {
        fn link_slot(self) -> usize {
            self.0 as usize
        }
        fn new_link_slot(self) -> usize {
            self.0 as usize
        }
    }

    // `get` makes a default record, `insert_new` a record with a value, and
    // `has` and `try_get` see only keys with a record: not the other keys of
    // a page. Nodes take their index at the first record.
    #[test]
    fn link_store_pages_keep_records_by_key() {
        let factory = crate::ast::NodeFactory::new();
        let [a, b, c] = [(); 3].map(|()| factory.new_token(crate::astdata::SyntaxKind::DotToken));
        let mut nodes = LinkStore::<Node, u32>::default();
        assert!(!nodes.has(a) && nodes.try_get(a).is_none());
        *nodes.get(a) = 7;
        assert_eq!(nodes.try_get(a), Some(&7));
        assert!(!nodes.has(b), "a node with no record");
        assert_eq!(*nodes.get(b), 0, "get makes a default record");
        assert!(nodes.has(b));
        *nodes.insert_new(c, 9) += 1;
        assert_eq!(nodes.try_get(c), Some(&10));
        assert!(!LinkStore::<Node, u32>::default().has(a), "another store");

        let mut symbols = LinkStore::<Key, Box<[u64; 8]>>::default();
        symbols.get(Key(70))[1] = 2;
        symbols.insert_new(Key(1), Box::new([1; 8]));
        assert_eq!(symbols.try_get(Key(70)).map(|v| v[1]), Some(2));
        assert_eq!(symbols.try_get(Key(1)).map(|v| v[7]), Some(1));
        assert!(!symbols.has(Key(71)) && !symbols.has(Key(64 * 50)));
    }

    // `insert_new` on a key that has a record is a caller bug. A sparse
    // page checks it in a release build too: the second record would have
    // no place (`SparseLinkPage::insert_record`).
    #[test]
    #[should_panic(expected = "on a key with a record")]
    fn sparse_link_store_insert_new_on_a_key_with_a_record_panics() {
        let mut symbols = SparseLinkStore::<Key, u64>::default();
        symbols.insert_new(Key(1), 1);
        symbols.insert_new(Key(1), 2);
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
        let mut symbols = LinkStore::<Key, u64, P> {
            flat_ids,
            ..LinkStore::default()
        };
        let flat = flat_ids as u32;
        let block = 1u32 << LINK_BLOCK_SHIFT;
        let keys = [
            Key(5),
            Key(flat - 1),
            Key(flat),
            Key(flat + 70),
            Key(flat + 900 * block + 3),
            Key(u32::MAX - 1),
        ];
        for (n, key) in keys.into_iter().enumerate() {
            assert!(!symbols.has(key) && symbols.try_get(key).is_none());
            *symbols.get(key) = n as u64 + 1;
        }
        *symbols.insert_new(Key(flat + 900 * block + 4), 40) += 2;
        for (n, key) in keys.into_iter().enumerate() {
            assert_eq!(symbols.try_get(key), Some(&(n as u64 + 1)));
            *symbols.get(key) += 10;
            assert_eq!(symbols.try_get(key), Some(&(n as u64 + 11)));
        }
        assert_eq!(symbols.try_get(Key(flat + 900 * block + 4)), Some(&42));
        for absent in [
            6,
            flat - 2,
            flat + 1,
            flat + 64,
            flat + 899 * block,
            u32::MAX - 2,
        ] {
            assert!(!symbols.has(Key(absent)), "{absent}");
        }
        assert_eq!(symbols.arena.len(), flat_ids / LINK_PAGE_SIZE);
        let far_entries: usize = symbols.far.iter().map(Vec::len).sum();
        assert!(far_entries < 3 * (1 << LINK_BLOCK_SHIFT) / LINK_PAGE_SIZE);
    }

    // A sparse page keeps the record of each key that has one, made by `get`
    // or `insert_new` in any order, up to every key of the page. The other
    // keys of the page and of the next pages have none.
    #[test]
    fn sparse_link_pages_keep_records_by_key() {
        let node = Key;
        let mut nodes = SparseLinkStore::<Key, [u32; 5]>::default();
        let order: Vec<u32> = (0..64).map(|n| 64 + n * 37 % 64).collect();
        for (n, &local) in order.iter().enumerate() {
            assert!(order[n..].iter().all(|&later| !nodes.has(node(later))));
            if n % 2 == 0 {
                nodes.get(node(local))[0] = local;
            } else {
                nodes.insert_new(node(local), [local; 5]);
            }
        }
        for &local in &order {
            nodes.get(node(local))[4] += 1;
            let record = nodes.try_get(node(local)).expect("record");
            assert_eq!(record[0], local);
            assert_eq!(
                record[4],
                if local % 2 == 0 { 1 } else { local + 1 },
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
        let node = Key;
        let mut dense = LinkStore::<Key, u32>::default();
        let mut sparse = SparseLinkStore::<Key, u32>::default();
        for local in 64..72 {
            *dense.get(node(local)) = local;
            *sparse.get(node(local)) = local;
        }
        for local in [66, 71, 64, 66, 200] {
            let want = dense.has(node(local)).then_some(local);
            assert_eq!(dense.remove(node(local)), want, "dense {local}");
            assert_eq!(sparse.remove(node(local)), want, "sparse {local}");
        }
        for local in 64..72 {
            let want = (![64, 66, 71].contains(&local)).then_some(local);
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
    // The file order of the program (`source_file_order`) is in its tables,
    // so a release frees it (lsshells M2c).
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
