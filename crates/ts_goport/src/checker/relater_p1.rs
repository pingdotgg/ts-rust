//! Port of Go `checker/relater.go` lines 1-915: relation types, the public
//! relation entry points (`isTypeRelatedTo`, `checkTypeRelatedToEx`, ...),
//! simple and enum relations, error elaboration, weak type and known
//! property checks, recursion identities, and best matching type selection.

use crate::checker::failed_parts::FailedParts;
use crate::checker::relater_p2::{OpenAnswer, OrderTest, SMALL};
use crate::checker::tables::{Shared, Table};
use crate::diagnostics::Message;
use crate::prelude::*;
use goport_cell::cost::{CostId, MAX_VALUE, value_of};
use goport_cell::shared::PairMap;
use goport_cell::store_only::StoreOnly;
use std::sync::atomic::{AtomicUsize, Ordering};

// PORT: the Go flag types `SignatureCheckMode`, `MinArgumentCountFlags`,
// `IntersectionState`, `RecursionFlags`, `ExpandingFlags` and
// `RelationComparisonResult` (relater.go:18-75) live in `crate::flags`.
// PORT: Go `*Relation` is `Rc<RefCell<Relation>>`; a `*Relation` param is
// `&Rc<RefCell<Relation>>`. Go pointer equality on relations is `Rc::ptr_eq`.
// PORT: Go `diagnosticOutput *[]*ast.Diagnostic` is `Option<&mut Vec<Diagnostic>>`.
// PORT: a nullable Go `*diagnostics.Message` is `Option<&'static Message>`.

// Go: checker/relater.go:77 DiagnosticAndArguments
#[derive(Clone, Debug)]
pub struct DiagnosticAndArguments {
    pub message: &'static Message,
    pub arguments: Vec<String>,
}

// Go: checker/relater.go:82 ErrorOutputContainer
#[derive(Clone, Debug, Default)]
pub struct ErrorOutputContainer {
    pub errors: Vec<Diagnostic>,
    pub skip_logging: bool,
}

// Go: checker/relater.go:87 ErrorReporter
// PORT: Go `ErrorReporter func(message *diagnostics.Message, args ...any)`.
// A nil-able `ErrorReporter` param is `Option<ErrorReporter<'_>>`. The
// callback gets the checker as its first argument (Go closures capture it).
// Use `reborrow_error_reporter` to pass an optional reporter on more than once.
pub type ErrorReporter<'a> = &'a mut dyn FnMut(&mut Checker, &'static Message, Vec<String>);

// PORT: helper with no Go equivalent. Go passes the same `ErrorReporter`
// value to several callees; in Rust the `Option<&mut dyn FnMut>` must be
// reborrowed for each call.
pub fn reborrow_error_reporter<'s>(
    error_reporter: &'s mut Option<&mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)>,
) -> Option<&'s mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)> {
    match error_reporter {
        Some(f) => {
            let f: &mut dyn FnMut(&mut Checker, &'static Message, Vec<String>) = &mut **f;
            Some(f)
        }
        None => None,
    }
}

// Go: checker/relater.go:89 RecursionId
// PORT: Go `RecursionId{value any}` holds one of `*ast.Node`, `*ast.Symbol`
// or `*Type`. Go interface equality compares the dynamic type and pointer,
// which this enum reproduces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecursionId {
    Node(Node),
    Symbol(SymbolId),
    Type(TypeId),
}

impl Default for RecursionId {
    fn default() -> Self {
        RecursionId::Type(TypeId::NIL)
    }
}

impl From<Node> for RecursionId {
    fn from(value: Node) -> Self {
        RecursionId::Node(value)
    }
}

impl From<SymbolId> for RecursionId {
    fn from(value: SymbolId) -> Self {
        RecursionId::Symbol(value)
    }
}

impl From<TypeId> for RecursionId {
    fn from(value: TypeId) -> Self {
        RecursionId::Type(value)
    }
}

// Go: checker/relater.go:94 asRecursionId
// This function exists to constrain the types of values that can be used as recursion IDs.
pub fn as_recursion_id<T: Into<RecursionId>>(value: T) -> RecursionId {
    value.into()
}

/// A map keyed by `CacheHashKey`.
pub type CacheKeyMap<V> = FlatMap<CacheHashKey, V>;

/// A `CacheKeyMap` of values that are computed between the lookup and the
/// insert. So a nested computation can insert the same key first.
pub type LazyCacheKeyMap<V> = lazy::Cache<CacheKeyMap<V>>;
/// A `FlatMap` of such values.
pub type LazyFlatMap<K, V> = lazy::Cache<FlatMap<K, V>>;
/// An `FxHashMap` of such values.
pub type LazyMap<K, V> = lazy::Cache<FxHashMap<K, V>>;

// PORT: perf. `CacheHashKey` is already an xxh3 hash, so `FlatMap` uses its
// low half as is.
impl FlatKey for CacheHashKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        self.lo
    }
}

// PORT: perf. Not in Go. Go keys every relation result by the xxh3 hash of
// the key bytes. A plain key has only 12 bytes of content (Go writes `'s'`,
// the source and target ids and the intersection state), so the port keeps
// those values as the key: it needs no hash and compares exactly. A generic
// key (`'g'`, with type references) is a hash.
/// Go `getRelationKey` result: the key of a `Relation` result.
// PERF: two words, so a key is always in registers. With three 32-bit fields
// in memory, the read of two of them at once waited for both stores (2.4% of
// the time of a large inference).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RelationKey {
    /// 0 for a plain key that fits in `lo`.
    hi: u64,
    lo: u64,
}

/// Bits of the source and of the target id in `lo` of a plain key.
const PACKED_ID_BITS: u32 = 28;

impl RelationKey {
    /// A bit of `hi` of a plain key that does not fit in `lo`.
    const WIDE: u64 = 1 << 62;
    /// A bit of `hi` of a generic key.
    const GENERIC: u64 = 1 << 63;

    /// A key without generic type references: its content, in 58 bits when
    /// both type ids have at most 28.
    #[inline]
    pub fn plain(source: TypeId, target: TypeId, state: IntersectionState) -> Self {
        Self::of_ids(source.id().into(), target.id().into(), state.0.into())
    }

    #[inline]
    fn of_ids(source: u64, target: u64, state: u64) -> Self {
        debug_assert!(source | target != 0 && state < 4);
        if (source | target) >> PACKED_ID_BITS == 0 {
            let lo = source | target << PACKED_ID_BITS | state << (2 * PACKED_ID_BITS);
            return Self { hi: 0, lo };
        }
        // `mix` has an inverse, so this is still the content.
        Self {
            hi: Self::WIDE | state,
            lo: mix(source | target << 32),
        }
    }

    /// The hash of a key with generic type references.
    #[inline]
    pub fn generic(hash: CacheHashKey) -> Self {
        Self {
            hi: hash.hi | Self::GENERIC,
            lo: hash.lo,
        }
    }

    /// The key for `Relation::wide`.
    #[inline]
    fn words(self) -> CacheHashKey {
        CacheHashKey {
            hi: self.hi,
            lo: self.lo,
        }
    }
}

/// A 64x64 to 128-bit multiply of `x` and a constant changed by `y`, folded
/// to 64 bits, so every bit of `x` reaches the low bits.
#[inline]
pub(crate) fn fold_mul(x: u64, y: u64) -> u64 {
    let p = u128::from(x ^ 0x243f_6a88_85a3_08d3) * u128::from(0x9e37_79b9_7f4a_7c15 ^ y);
    (p >> 64) as u64 ^ p as u64
}

impl FlatKey for RelationKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        fold_mul(self.lo, self.hi)
    }
}

/// The places of the relater's maybe keys in its list.
pub type RelationKeyPlaces = FlatMap<RelationKey, u32>;

/// Bits of the result in a `PlainResultTable` entry.
const RESULT_BITS: u32 = 6;
const _: () = assert!(
    (RelationComparisonResult::SUCCEEDED.bits()
        | RelationComparisonResult::FAILED.bits()
        | RelationComparisonResult::REPORTS_MASK.bits()
        | RelationComparisonResult::OVERFLOW.bits())
        >> RESULT_BITS
        == 0
);

// PORT: perf. Not in Go. The plain results of one relation, each in one
// `u64`: the packed key (`RelationKey::lo`) in the high 58 bits and
// the result in the low 6 bits, so a cache line holds 8 results (a table of
// 12-byte keys and 4-byte results holds 4). Open addressing with linear
// probing, a power-of-two slot count and a load of at most 1/2; 0 is an
// empty slot. There is no iteration, so the layout cannot change any output.
#[derive(Clone, Debug, Default)]
pub struct PlainResultTable {
    /// Empty (no allocation) until the first insert; else a power of two.
    slots: Box<[u64]>,
    used: usize,
}

impl PlainResultTable {
    #[inline]
    fn home(packed: u64, mask: usize) -> usize {
        fold_mul(packed, 0) as usize & mask
    }

    #[inline]
    fn get(&self, packed: u64) -> RelationComparisonResult {
        if self.slots.is_empty() {
            return RelationComparisonResult::NONE;
        }
        let mask = self.slots.len() - 1;
        let mut i = Self::home(packed, mask);
        loop {
            let entry = self.slots[i];
            if entry >> RESULT_BITS == packed {
                return RelationComparisonResult((entry & ((1 << RESULT_BITS) - 1)) as u32);
            }
            if entry == 0 {
                return RelationComparisonResult::NONE;
            }
            i = (i + 1) & mask;
        }
    }

    #[inline]
    fn insert(&mut self, packed: u64, result: RelationComparisonResult) {
        debug_assert!(result.bits() >> RESULT_BITS == 0);
        let entry = packed << RESULT_BITS | u64::from(result.bits());
        if !self.slots.is_empty() {
            let mask = self.slots.len() - 1;
            let mut i = Self::home(packed, mask);
            loop {
                let old = self.slots[i];
                if old >> RESULT_BITS == packed {
                    if old != entry {
                        lazy::change();
                    }
                    self.slots[i] = entry;
                    return;
                }
                if old == 0 {
                    if self.used < self.slots.len() / 2 {
                        self.slots[i] = entry;
                        self.used += 1;
                        return;
                    }
                    break;
                }
                i = (i + 1) & mask;
            }
        }
        // The key is absent and the table is empty or full to its load.
        self.grow();
        self.insert_absent(entry);
        self.used += 1;
    }

    /// Doubles the slot count and puts every entry back.
    #[cold]
    fn grow(&mut self) {
        let len = (self.slots.len() * 2).max(16);
        let old = std::mem::replace(&mut self.slots, empty_slots(len));
        for &entry in &*old {
            if entry != 0 {
                self.insert_absent(entry);
            }
        }
    }

    /// Writes an entry whose key is not in `slots` into its first empty slot.
    #[inline]
    fn insert_absent(&mut self, entry: u64) {
        let mask = self.slots.len() - 1;
        let mut i = Self::home(entry >> RESULT_BITS, mask);
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = entry;
    }
}

/// `len` empty slots of a `PlainResultTable`.
///
/// PERF: prefault1. The probe reads a slot before it writes one, and
/// `vec![0; len]` is calloc, which does not write fresh memory. A read first
/// maps the huge zero page over its 2 MiB block. On Linux up to
/// 6.12 (6.13: "Do not shatter hugezeropage on wp-fault") the first write
/// splits it, and each 4 KiB page then takes a copy-on-write fault with a
/// TLB shootdown to the other checker threads (zod MT: about 3,200 such
/// faults per run). One store per 4 KiB page, and one on the last slot,
/// makes the first touch a write. Linux only: it was measured only there,
/// and wasm has no page faults.
fn empty_slots(len: usize) -> Box<[u64]> {
    let mut slots = vec![0_u64; len].into_boxed_slice();
    if cfg!(target_os = "linux") && size_of_val(&*slots) >= 16 << 10 {
        for i in (0..len).step_by(4096 / size_of::<u64>()).chain([len - 1]) {
            // black_box: LLVM removes a plain store of 0 into calloc memory.
            slots[i] = std::hint::black_box(0);
        }
    }
    slots
}

// Go: checker/relater.go:98 Relation
// PORT: Go has one map of xxh3 keys. Here `plain` has the plain keys that
// fit in one word and `wide` has all others (see `RelationKey`). There is no
// iteration, so this cannot change any output.
#[derive(Default)]
pub struct Relation {
    plain: PlainResultTable,
    wide: Table<CacheKeyMap<RelationComparisonResult>>,
    /// The results of a string or template literal type and the template
    /// literal types of 64 ids, by source id and target id / 64.
    // PERF: Sentry has 1.4 M failed pairs of this kind, more than half of its
    // assignable results. Each was a cache miss in `plain`. The templates of
    // a mapped type have ids side by side.
    templates: FlatMap<(u32, u32), TemplateResults>,
    /// The number of `TemplateResults::failed` bits.
    failed_templates: usize,
    /// In a store, instead of `plain` and `templates`.
    store: StoreOnly<Arc<StoreResults>>,
    /// The results that `Checker::managed_attributes` did not make again. In a
    /// store all results of this checker (`StoreResults::count`).
    counted: usize,
    /// In a store: the number of the job that runs, 0 for none.
    maker: u32,
    /// For `recheck_facts`: a key that has no result, and the result that it
    /// gets then.
    #[cfg(debug_assertions)]
    pub(super) again: Option<(RelationKey, RelationComparisonResult)>,
}

/// In a store the bits from here on of a `FAILED` result are how deep the
/// failure is.
const FAILURE_DEPTH: u32 = 6;

/// In a store: the job that made a failure has met one of another job there.
const BY_OTHERS: u32 = FAILURE_DEPTH + 7;

/// In a store a failure has the job that made it above that. So has a result with
/// `REPORTS_MASK`.
const MAKER_SHIFT: u32 = BY_OTHERS + 1;

pub(super) fn without_maker(result: RelationComparisonResult) -> RelationComparisonResult {
    RelationComparisonResult(result.0 & ((1 << BY_OTHERS) - 1))
}

impl RelationComparisonResult {
    /// The comparison fails `depth` levels below the two types (1 to 100).
    /// `is_by_others`: see `Relation::is_by_others`.
    #[must_use]
    pub fn with_failure(self, depth: usize, is_by_others: bool) -> Self {
        debug_assert!(depth < 1 << (BY_OTHERS - FAILURE_DEPTH));
        Self(self.0 | (depth as u32) << FAILURE_DEPTH | u32::from(is_by_others) << BY_OTHERS)
    }

    #[inline]
    #[must_use]
    pub fn failure_depth(self) -> usize {
        (self.0 >> FAILURE_DEPTH) as usize
    }
}

/// The plain results that all checkers of a store have together.
struct StoreResults {
    /// By `RelationKey::lo`.
    plain: PairMap<RelationComparisonResult>,
    /// For the failures whose reason is below the two types.
    failed_parts: Shared<CacheHashKey, FailedParts>,
    size: AtomicUsize,
}

/// A bit for each target.
#[derive(Clone, Copy, Debug, Default)]
struct TemplateResults {
    /// The pair failed with no relater, and `plain` does not have it.
    failed: u64,
    /// A relater compared the pair, so `plain` can have it.
    compared: u64,
}

fn template_key(source: TypeId, target: TypeId) -> RelationKey {
    RelationKey::plain(source, target, IntersectionState::NONE)
}

impl Relation {
    /// `shared`: a relation of a store.
    #[must_use]
    pub fn new(shared: bool) -> Self {
        let store = || StoreResults {
            plain: PairMap::shared(),
            failed_parts: Shared::new(),
            size: AtomicUsize::new(0),
        };
        Self {
            wide: Table::new(shared),
            store: StoreOnly::new(shared, || Arc::new(store())),
            ..Self::default()
        }
    }

    /// The relation for another checker of the same store.
    #[must_use]
    pub fn share(&self) -> Self {
        Self {
            wide: self.wide.share(),
            store: self.store.clone(),
            ..Self::default()
        }
    }

    #[inline]
    fn template_results(&mut self, source: TypeId, target: TypeId) -> (&mut TemplateResults, u64) {
        let word = (source.id(), target.id() / 64);
        (self.templates.at(word), 1 << (target.id() % 64))
    }

    /// Stores that `source` failed against the template literal type
    /// `target` with no relater. False when the relation has a result.
    pub fn fail_template(&mut self, source: TypeId, target: TypeId) -> bool {
        let (results, bit) = self.template_results(source, target);
        if results.failed & bit != 0 {
            return false;
        }
        if results.compared & bit == 0 {
            results.failed |= bit;
            self.failed_templates += 1;
            return true;
        }
        let key = template_key(source, target);
        let is_new = self.get_own(key) == RelationComparisonResult::NONE;
        if is_new {
            self.set_own(key, RelationComparisonResult::FAILED);
        }
        is_new
    }

    /// A relater compares this pair now, so its result goes to `plain`.
    pub fn compare_template(&mut self, source: TypeId, target: TypeId) {
        // Fast mode does not use `fail_template`.
        if self.store.is_some() {
            return;
        }
        let (results, bit) = self.template_results(source, target);
        results.compared |= bit;
        if results.failed & bit != 0 {
            results.failed &= !bit;
            self.failed_templates -= 1;
            self.set_own(
                template_key(source, target),
                RelationComparisonResult::FAILED,
            );
        }
    }

    // Go: checker/relater.go:102 Relation.get
    #[inline]
    pub fn get(&self, key: RelationKey) -> RelationComparisonResult {
        self.get_with_cost(key, |_| ())
    }

    /// `get`. In a store `read` gets the cost of the result.
    #[inline(always)]
    pub fn get_with_cost(
        &self,
        key: RelationKey,
        read: impl FnOnce(CostId),
    ) -> RelationComparisonResult {
        #[cfg(debug_assertions)]
        if let Some((again, result)) = self.again
            && again == key
        {
            return result;
        }
        if self.store.is_some() {
            let word = self.word(key);
            CostId::of(word).map(read);
            return without_maker(RelationComparisonResult(value_of(word)));
        }
        self.get_own(key)
    }

    /// `get` when this is no relation of a store.
    #[inline]
    fn get_own(&self, key: RelationKey) -> RelationComparisonResult {
        if key.hi == 0 {
            return self.plain.get(key.lo);
        }
        self.wide.get(key.words()).unwrap_or_default()
    }

    /// The word of `key` in the store: a result with its maker, the number of a cost,
    /// or 0.
    // PERF: nearly all keys are plain. Then this function has no frame.
    #[inline(never)]
    fn word(&self, key: RelationKey) -> u32 {
        match (self.store.get(), self.wide.shared()) {
            (Some(store), _) if key.hi == 0 => store.plain.get(key.lo).map_or(0, |it| it.0),
            (_, Some(wide)) => wide.word(key.words()),
            _ => 0,
        }
    }

    /// The check of the file with the number `file` begins.
    pub fn start_job(&mut self, file: usize) {
        if self.store.is_some() {
            self.maker = (file as u32 + 1) % (MAX_VALUE >> MAKER_SHIFT);
        }
    }

    /// In a store: has another job made this result? It must be a failure, or have
    /// `REPORTS_MASK`.
    pub fn is_of_other(&self, key: RelationKey) -> bool {
        if !self.store.is_some() {
            return false;
        }
        // Each checker has the ones of the start.
        let maker = value_of(self.word(key)) >> MAKER_SHIFT;
        maker != 0 && maker != self.maker
    }

    /// In a store: has another job made the failure `key`, or one from which this job
    /// has made it? `private`: its word when only this job knows it.
    pub(super) fn is_by_others(
        &self,
        key: RelationKey,
        private: impl FnOnce() -> RelationComparisonResult,
    ) -> bool {
        let mut word = value_of(self.word(key));
        if word == 0 {
            word = private().0;
        }
        let maker = word >> MAKER_SHIFT;
        word & 1 << BY_OTHERS != 0 || maker != 0 && maker != self.maker
    }

    /// In a store: the parts that are the reason of the failure `key`.
    pub(super) fn parts_of_failure(&self, key: RelationKey) -> FailedParts {
        let store = self.store.get();
        let parts = store.and_then(|store| store.failed_parts.get(key.words()));
        parts.unwrap_or(List::EMPTY)
    }

    /// `parts_of_failure` from now on. The failure is not known yet.
    pub(super) fn keep_failed_parts(&self, heap: &Bump, key: RelationKey, parts: FailedParts) {
        if let Some(store) = self.store.get() {
            // Another thread can have compared the same types.
            let _ = store.failed_parts.insert(heap, key.words(), parts);
        }
    }

    /// `result` as the store has it.
    pub(super) fn with_maker(&self, result: RelationComparisonResult) -> RelationComparisonResult {
        let has_maker = RelationComparisonResult::FAILED | RelationComparisonResult::REPORTS_MASK;
        if result.intersects(has_maker) {
            RelationComparisonResult(result.0 | self.maker << MAKER_SHIFT)
        } else {
            result
        }
    }

    // Go: checker/relater.go:106 Relation.set
    /// Returns the result that the key then has: in a store the first one,
    /// else `result`. That can be the word of a cost, with `with_maker`.
    #[inline]
    pub fn set(
        &mut self,
        heap: &Bump,
        key: RelationKey,
        result: RelationComparisonResult,
    ) -> RelationComparisonResult {
        #[cfg(debug_assertions)]
        if let Some((again, first)) = &mut self.again
            && *again == key
        {
            *first = without_maker(RelationComparisonResult(value_of(result.0)));
            return result;
        }
        if let Some(store) = self.store.get() {
            store.count(&mut self.counted, 1);
            let has_cost = CostId::of(result.0).is_some();
            let result = if has_cost {
                result
            } else {
                self.with_maker(result)
            };
            let first = if key.hi == 0 {
                store.plain.insert(key.lo, result)
            } else {
                self.wide.insert(heap, key.words(), result)
            };
            if has_cost && first == result {
                return result;
            }
            return without_maker(RelationComparisonResult(value_of(first.0)));
        }
        self.set_own(key, result);
        result
    }

    /// `set` when this is no relation of a store.
    #[inline]
    fn set_own(&mut self, key: RelationKey, result: RelationComparisonResult) {
        if key.hi == 0 {
            self.plain.insert(key.lo, result);
        } else if let Some(old) = self.wide.insert_own(key.words(), result) {
            lazy::overwrites(old, result);
        }
    }

    // Go: checker/relater.go:113 Relation.size
    /// In a store: how often its checkers called `set`, without the last
    /// calls of the others (`StoreResults::count`).
    #[inline]
    pub fn size(&self) -> i32 {
        if let Some(store) = self.store.get() {
            return store.size(self.counted);
        }
        let results = self.plain.used + self.wide.own().len();
        (results + self.failed_templates + self.counted) as i32
    }

    /// `size` with the results of this checker only.
    pub(super) fn own_size(&self) -> u32 {
        if self.store.is_some() {
            self.counted as u32
        } else {
            self.size() as u32
        }
    }

    /// Counts `n` results without a key.
    pub(super) fn add_skipped(&mut self, n: usize) {
        match self.store.get() {
            Some(store) => store.count(&mut self.counted, n),
            None => self.counted += n,
        }
    }
}

impl StoreResults {
    /// `size` has the results of a checker in steps.
    // PERF: a write to `size` for each result makes the checkers wait for
    // each other.
    const STEP: usize = 1024;

    #[inline(never)]
    fn size(&self, counted: usize) -> i32 {
        (self.size.load(Ordering::Relaxed) + counted % Self::STEP) as i32
    }

    /// Adds `n` results to the `counted` ones of a checker.
    #[inline]
    fn count(&self, counted: &mut usize, n: usize) {
        let steps = *counted / Self::STEP;
        *counted += n;
        let steps = *counted / Self::STEP - steps;
        if steps != 0 {
            self.size.fetch_add(steps * Self::STEP, Ordering::Relaxed);
        }
    }
}

// PORT: perf. Not in Go. Go tests a relation by pointer (`relation ==
// c.identityRelation`). Hot code here tests a `RelationKind`, so it does not
// clone the `Rc` of the relation to keep it while `self` is borrowed.
/// One of the checker's five relations (see `Checker::relation_of`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RelationKind {
    #[default]
    Identity,
    Subtype,
    StrictSubtype,
    Assignable,
    Comparable,
}

impl RelationKind {
    pub const ALL: [RelationKind; 5] = [
        RelationKind::Identity,
        RelationKind::Subtype,
        RelationKind::StrictSubtype,
        RelationKind::Assignable,
        RelationKind::Comparable,
    ];
}

impl Checker {
    /// The relation of `kind`.
    #[inline]
    pub fn relation_of(&self, kind: RelationKind) -> &Rc<RefCell<Relation>> {
        match kind {
            RelationKind::Identity => &self.identity_relation,
            RelationKind::Subtype => &self.subtype_relation,
            RelationKind::StrictSubtype => &self.strict_subtype_relation,
            RelationKind::Assignable => &self.assignable_relation,
            RelationKind::Comparable => &self.comparable_relation,
        }
    }

    /// The kind of `relation`, which is one of the checker's five relations.
    #[inline]
    pub fn relation_kind(&self, relation: &Rc<RefCell<Relation>>) -> RelationKind {
        if Rc::ptr_eq(relation, &self.assignable_relation) {
            RelationKind::Assignable
        } else if Rc::ptr_eq(relation, &self.subtype_relation) {
            RelationKind::Subtype
        } else if Rc::ptr_eq(relation, &self.strict_subtype_relation) {
            RelationKind::StrictSubtype
        } else if Rc::ptr_eq(relation, &self.comparable_relation) {
            RelationKind::Comparable
        } else {
            debug_assert!(Rc::ptr_eq(relation, &self.identity_relation));
            RelationKind::Identity
        }
    }
}

impl Checker {
    // Go: checker/relater.go:117 isTypeIdenticalTo
    pub fn is_type_identical_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to_kind(source, target, RelationKind::Identity)
    }

    // Go: checker/relater.go:121 compareTypesIdentical
    pub fn compare_types_identical(&mut self, source: TypeId, target: TypeId) -> Ternary {
        if self.is_type_related_to_kind(source, target, RelationKind::Identity) {
            return Ternary::TRUE;
        }
        Ternary::FALSE
    }

    // Go: checker/relater.go:128 compareTypesAssignableSimple
    pub fn compare_types_assignable_simple(&mut self, source: TypeId, target: TypeId) -> Ternary {
        if self.is_type_related_to_kind(source, target, RelationKind::Assignable) {
            return Ternary::TRUE;
        }
        Ternary::FALSE
    }

    // Go: checker/relater.go:135 compareTypesAssignableWorker
    pub fn compare_types_assignable_worker(
        &mut self,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
    ) -> Ternary {
        if self.is_type_related_to_kind(source, target, RelationKind::Assignable) {
            return Ternary::TRUE;
        }
        Ternary::FALSE
    }

    // Go: checker/relater.go:142 compareTypesSubtypeOf
    pub fn compare_types_subtype_of(&mut self, source: TypeId, target: TypeId) -> Ternary {
        if self.is_type_related_to_kind(source, target, RelationKind::Subtype) {
            return Ternary::TRUE;
        }
        Ternary::FALSE
    }

    // Go: checker/relater.go:149 isTypeAssignableTo
    pub fn is_type_assignable_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to_kind(source, target, RelationKind::Assignable)
    }

    // Go: checker/relater.go:153 isTypeSubtypeOf
    pub fn is_type_subtype_of(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to_kind(source, target, RelationKind::Subtype)
    }

    // Go: checker/relater.go:157 isTypeStrictSubtypeOf
    pub fn is_type_strict_subtype_of(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to_kind(source, target, RelationKind::StrictSubtype)
    }

    // Go: checker/relater.go:161 isTypeComparableTo
    pub fn is_type_comparable_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to_kind(source, target, RelationKind::Comparable)
    }

    // Go: checker/relater.go:165 areTypesComparable
    pub fn are_types_comparable(&mut self, type1: TypeId, type2: TypeId) -> bool {
        self.is_type_comparable_to(type1, type2) || self.is_type_comparable_to(type2, type1)
    }

    // Go: checker/relater.go:169 isTypeRelatedTo
    #[inline]
    pub fn is_type_related_to(
        &mut self,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
    ) -> bool {
        let kind = self.relation_kind(relation);
        self.is_type_related_to_kind(source, target, kind)
    }

    // PORT: perf. Go isTypeRelatedTo with the relation as a `RelationKind`.
    pub fn is_type_related_to_kind(
        &mut self,
        source: TypeId,
        target: TypeId,
        kind: RelationKind,
    ) -> bool {
        let mut source = source;
        let mut target = target;
        if self.is_fresh_literal_type(source) {
            source = source.regular_type();
        }
        if self.is_fresh_literal_type(target) {
            target = target.regular_type();
        }
        if source == target {
            self.read_alias(source);
            return true;
        }
        let is_identity = kind == RelationKind::Identity;
        if target.flags().intersects(TypeFlags::TEMPLATE_LITERAL)
            && !is_identity
            && self.template_literal_rejects(source, target, kind)
        {
            return false;
        }
        if !is_identity {
            if kind == RelationKind::Comparable
                && !target.flags().intersects(TypeFlags::NEVER)
                && self.is_simple_type_related_to_kind(target, source, kind, None)
                || self.is_simple_type_related_to_kind(source, target, kind, None)
            {
                return true;
            }
        } else if !(source.flags() | target.flags()).intersects(
            TypeFlags::UNION_OR_INTERSECTION
                | TypeFlags::INDEXED_ACCESS
                | TypeFlags::CONDITIONAL
                | TypeFlags::SUBSTITUTION,
        ) {
            // We have excluded types that may simplify to other forms, so types must have identical flags
            if source.flags() != target.flags() {
                return false;
            }
            if source.flags().intersects(TypeFlags::SINGLETON) {
                return true;
            }
        }
        if source.flags().intersects(TypeFlags::OBJECT)
            && target.flags().intersects(TypeFlags::OBJECT)
        {
            let (id, _) =
                self.get_relation_key(source, target, IntersectionState::NONE, is_identity, false);
            let related = self.related(kind, id);
            if related != RelationComparisonResult::NONE {
                let flags = related & RelationComparisonResult::REPORTS_MASK;
                let is_of_other = || {
                    let relation = self.relation_of(kind).borrow();
                    // Not when this job has its own answer.
                    relation.is_of_other(id) && relation.get(id) == related
                };
                if self.has_frames()
                    && flags != RelationComparisonResult::NONE
                    && (self.tests_variances() || is_of_other())
                {
                    // Go computes the relation of two marker types here, so
                    // its variances get the flags. Another job that needs the
                    // same variances can be faster. When this job has made the
                    // result, a circle has started again, and Go adds nothing.
                    self.reliability_flags |= flags;
                }
                if self.has_frames() && Self::generic_of(source, target).is_some() {
                    self.read_alias(source);
                    self.read_alias(target);
                }
                return related.intersects(RelationComparisonResult::SUCCEEDED);
            }
        }
        if source
            .flags()
            .intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE)
            || target
                .flags()
                .intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE)
        {
            let relation = self.relation_of(kind).clone();
            return self.check_type_related_to(
                source,
                target,
                &relation,
                Node::NIL, /*errorNode*/
            );
        }
        false
    }

    // Go: checker/relater.go:205 isSimpleTypeRelatedTo
    #[inline]
    pub fn is_simple_type_related_to(
        &mut self,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        error_reporter: Option<&mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)>,
    ) -> bool {
        let kind = self.relation_kind(relation);
        self.is_simple_type_related_to_kind(source, target, kind, error_reporter)
    }

    // PORT: perf. Go isSimpleTypeRelatedTo with the relation as a
    // `RelationKind`.
    // PERF (ts#65038): two tests answer half of the calls without a call. No
    // rule relates two structured or instantiable types, unless the target
    // is a union (the last rule). No rule relates two plain literal types of
    // one kind.
    #[inline(always)]
    pub fn is_simple_type_related_to_kind(
        &mut self,
        source: TypeId,
        target: TypeId,
        kind: RelationKind,
        error_reporter: Option<&mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)>,
    ) -> bool {
        const PLAIN_LITERAL: TypeFlags = TypeFlags(
            TypeFlags::STRING_LITERAL.bits()
                | TypeFlags::NUMBER_LITERAL.bits()
                | TypeFlags::BIG_INT_LITERAL.bits()
                | TypeFlags::BOOLEAN_LITERAL.bits(),
        );
        let s = source.flags();
        let t = target.flags();
        if s.without(TypeFlags::STRUCTURED_OR_INSTANTIABLE) == TypeFlags::NONE
            && t.without(TypeFlags::STRUCTURED_OR_INSTANTIABLE) | (t & TypeFlags::UNION)
                == TypeFlags::NONE
            || s == t && s.without(PLAIN_LITERAL) == TypeFlags::NONE
        {
            return false;
        }
        self.is_simple_type_related_to_worker(source, target, kind, error_reporter)
    }

    fn is_simple_type_related_to_worker(
        &mut self,
        source: TypeId,
        target: TypeId,
        kind: RelationKind,
        mut error_reporter: Option<&mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)>,
    ) -> bool {
        const NUMBER_ENUM: TypeFlags =
            TypeFlags(TypeFlags::NUMBER_LITERAL.bits() | TypeFlags::ENUM_LITERAL.bits());
        const STRING_ENUM: TypeFlags =
            TypeFlags(TypeFlags::STRING_LITERAL.bits() | TypeFlags::ENUM_LITERAL.bits());
        let s = source.flags();
        let t = target.flags();
        // Two enum members of one kind: only the enum literal rule can hold.
        if s == t && (s == NUMBER_ENUM || s == STRING_ENUM) {
            return source.has_value_of(target)
                && self.is_enum_type_related_to(source.symbol(), target.symbol(), error_reporter);
        }
        // A target union: only the last rule can hold.
        if (s | t).without(TypeFlags::STRUCTURED_OR_INSTANTIABLE) == TypeFlags::NONE {
            return matches!(kind, RelationKind::Assignable | RelationKind::Comparable)
                && self.is_unknown_like_union_type(target);
        }
        if t.intersects(TypeFlags::ANY)
            || s.intersects(TypeFlags::NEVER)
            || source == self.wildcard_type
        {
            return true;
        }
        if t.intersects(TypeFlags::UNKNOWN)
            && !(kind == RelationKind::StrictSubtype && s.intersects(TypeFlags::ANY))
        {
            return true;
        }
        if t.intersects(TypeFlags::NEVER) {
            return false;
        }
        // PORT: perf. Every rule from here to the null rule needs one of
        // these source flags, so one test skips them all for other sources.
        const PRIMITIVE_RULE_SOURCE: TypeFlags = TypeFlags(
            TypeFlags::STRING_LIKE.bits()
                | TypeFlags::NUMBER_LIKE.bits()
                | TypeFlags::BIG_INT_LIKE.bits()
                | TypeFlags::BOOLEAN_LIKE.bits()
                | TypeFlags::ES_SYMBOL_LIKE.bits()
                | TypeFlags::ENUM.bits()
                | TypeFlags::ENUM_LITERAL.bits()
                | TypeFlags::UNDEFINED.bits()
                | TypeFlags::NULL.bits(),
        );
        if s.intersects(PRIMITIVE_RULE_SOURCE) {
            if s.intersects(TypeFlags::STRING_LIKE) && t.intersects(TypeFlags::STRING) {
                return true;
            }
            if s.intersects(TypeFlags::STRING_LITERAL)
                && s.intersects(TypeFlags::ENUM_LITERAL)
                && t.intersects(TypeFlags::STRING_LITERAL)
                && !t.intersects(TypeFlags::ENUM_LITERAL)
                && source.has_value_of(target)
            {
                return true;
            }
            if s.intersects(TypeFlags::NUMBER_LIKE) && t.intersects(TypeFlags::NUMBER) {
                return true;
            }
            if s.intersects(TypeFlags::NUMBER_LITERAL)
                && s.intersects(TypeFlags::ENUM_LITERAL)
                && t.intersects(TypeFlags::NUMBER_LITERAL)
                && !t.intersects(TypeFlags::ENUM_LITERAL)
                && source.has_value_of(target)
            {
                return true;
            }
            if s.intersects(TypeFlags::BIG_INT_LIKE) && t.intersects(TypeFlags::BIG_INT) {
                return true;
            }
            if s.intersects(TypeFlags::BOOLEAN_LIKE) && t.intersects(TypeFlags::BOOLEAN) {
                return true;
            }
            if s.intersects(TypeFlags::ES_SYMBOL_LIKE) && t.intersects(TypeFlags::ES_SYMBOL) {
                return true;
            }
            let source_symbol = source.symbol();
            let target_symbol = target.symbol();
            if s.intersects(TypeFlags::ENUM)
                && t.intersects(TypeFlags::ENUM)
                && source_symbol.name() == target_symbol.name()
                && self.is_enum_type_related_to(
                    source_symbol,
                    target_symbol,
                    reborrow_error_reporter(&mut error_reporter),
                )
            {
                return true;
            }
            if s.intersects(TypeFlags::ENUM_LITERAL) && t.intersects(TypeFlags::ENUM_LITERAL) {
                if s.intersects(TypeFlags::UNION)
                    && t.intersects(TypeFlags::UNION)
                    && self.is_enum_type_related_to(
                        source_symbol,
                        target_symbol,
                        reborrow_error_reporter(&mut error_reporter),
                    )
                {
                    return true;
                }
                if s.intersects(TypeFlags::LITERAL)
                    && t.intersects(TypeFlags::LITERAL)
                    && source.has_value_of(target)
                    && self.is_enum_type_related_to(
                        source_symbol,
                        target_symbol,
                        reborrow_error_reporter(&mut error_reporter),
                    )
                {
                    return true;
                }
            }
            // In non-strictNullChecks mode, `undefined` and `null` are assignable to anything except `never`.
            // Since unions and intersections may reduce to `never`, we exclude them here.
            if s.intersects(TypeFlags::UNDEFINED)
                && (!self.strict_null_checks && !t.intersects(TypeFlags::UNION_OR_INTERSECTION)
                    || t.intersects(TypeFlags::UNDEFINED | TypeFlags::VOID))
            {
                return true;
            }
            if s.intersects(TypeFlags::NULL)
                && (!self.strict_null_checks && !t.intersects(TypeFlags::UNION_OR_INTERSECTION)
                    || t.intersects(TypeFlags::NULL))
            {
                return true;
            }
        }
        if s.intersects(TypeFlags::OBJECT)
            && t.intersects(TypeFlags::NON_PRIMITIVE)
            && !(kind == RelationKind::StrictSubtype
                && self.is_empty_anonymous_object_type(source)
                && !source.object_flags().intersects(ObjectFlags::FRESH_LITERAL))
        {
            return true;
        }
        if kind == RelationKind::Assignable || kind == RelationKind::Comparable {
            if s.intersects(TypeFlags::ANY) {
                return true;
            }
            // Type number is assignable to any computed numeric enum type or any numeric enum literal type, and
            // a numeric literal type is assignable any computed numeric enum type or any numeric enum literal type
            // with a matching value. These rules exist such that enums can be used for bit-flag purposes.
            if s.intersects(TypeFlags::NUMBER)
                && (t.intersects(TypeFlags::ENUM)
                    || t.intersects(TypeFlags::NUMBER_LITERAL)
                        && t.intersects(TypeFlags::ENUM_LITERAL))
            {
                return true;
            }
            if s.intersects(TypeFlags::NUMBER_LITERAL)
                && !s.intersects(TypeFlags::ENUM_LITERAL)
                && (t.intersects(TypeFlags::ENUM)
                    || t.intersects(TypeFlags::NUMBER_LITERAL)
                        && t.intersects(TypeFlags::ENUM_LITERAL)
                        && source.has_value_of(target))
            {
                return true;
            }
            // Anything is assignable to a union containing undefined, null, and {}
            if self.is_unknown_like_union_type(target) {
                return true;
            }
        }
        false
    }

    // Go: checker/relater.go:281 isEnumTypeRelatedTo
    pub fn is_enum_type_related_to(
        &mut self,
        source: SymbolId,
        target: SymbolId,
        error_reporter: Option<&mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)>,
    ) -> bool {
        let source_symbol = if source.flags().intersects(SymbolFlags::ENUM_MEMBER) {
            self.get_parent_of_symbol(source)
        } else {
            source
        };
        let target_symbol = if target.flags().intersects(SymbolFlags::ENUM_MEMBER) {
            self.get_parent_of_symbol(target)
        } else {
            target
        };
        if source_symbol == target_symbol {
            return true;
        }
        if source_symbol.name() != target_symbol.name()
            || !source_symbol.flags().intersects(SymbolFlags::REGULAR_ENUM)
            || !target_symbol.flags().intersects(SymbolFlags::REGULAR_ENUM)
        {
            return false;
        }
        // PORT: Go keys by `ast.GetSymbolId`; `EnumRelationKey` holds symbol handles.
        // The Go calls give the symbols their ids, so they are made too.
        get_symbol_id(source_symbol);
        get_symbol_id(target_symbol);
        let key = EnumRelationKey {
            source_id: source_symbol,
            target_id: target_symbol,
        };
        let entry = self.get(EnumRelation(key));
        if entry != RelationComparisonResult::NONE
            && !(entry.intersects(RelationComparisonResult::FAILED) && error_reporter.is_some())
        {
            return entry.intersects(RelationComparisonResult::SUCCEEDED);
        }
        let frame = self.begin_fact(EnumRelation(key));
        let result = if self.enum_members_are_related(source_symbol, target_symbol, error_reporter)
        {
            RelationComparisonResult::SUCCEEDED
        } else {
            RelationComparisonResult::FAILED
        };
        self.finish(frame, EnumRelation(key), result)
            .intersects(RelationComparisonResult::SUCCEEDED)
    }

    /// The part of Go `isEnumTypeRelatedTo` that compares the members of two
    /// enums with one name.
    fn enum_members_are_related(
        &mut self,
        source_symbol: SymbolId,
        target_symbol: SymbolId,
        mut error_reporter: Option<&mut dyn FnMut(&mut Checker, &'static Message, Vec<String>)>,
    ) -> bool {
        let target_enum_type = self.get_type_of_symbol(target_symbol);
        let source_enum_type = self.get_type_of_symbol(source_symbol);
        for source_property in self.get_properties_of_type(source_enum_type) {
            if source_property.flags().intersects(SymbolFlags::ENUM_MEMBER) {
                let target_property =
                    self.get_property_of_type(target_enum_type, source_property.name());
                if target_property.is_nil()
                    || !target_property.flags().intersects(SymbolFlags::ENUM_MEMBER)
                {
                    if let Some(reporter) = error_reporter.as_mut() {
                        let property_string = self.symbol_to_string(source_property);
                        let declared_type = self.get_declared_type_of_symbol(target_symbol);
                        let type_string = self.type_to_string_ex(
                            declared_type,
                            Node::NIL, /*enclosingDeclaration*/
                            TypeFormatFlags::USE_FULLY_QUALIFIED_TYPE,
                            None,
                        );
                        (**reporter)(
                            self,
                            diag::Property_0_is_missing_in_type_1,
                            args![property_string, type_string],
                        );
                    }
                    return false;
                }
                let source_declaration =
                    get_declaration_of_kind(source_property, SyntaxKind::EnumMember);
                let source_value = self.get_enum_member_value(source_declaration).value;
                let target_declaration =
                    get_declaration_of_kind(target_property, SyntaxKind::EnumMember);
                let target_value = self.get_enum_member_value(target_declaration).value;
                if source_value != target_value {
                    // If we have 2 enums with *known* values that differ, they are incompatible.
                    if let (Some(sv), Some(tv)) = (&source_value, &target_value) {
                        if let Some(reporter) = error_reporter.as_mut() {
                            let target_symbol_string = self.symbol_to_string(target_symbol);
                            let target_property_string = self.symbol_to_string(target_property);
                            // PORT: Go `c.valueToString(v)` is a wrapper around `ValueToString`.
                            let target_value_string = value_to_string(tv);
                            let source_value_string = value_to_string(sv);
                            (**reporter)(
                                self,
                                diag::Each_declaration_of_0_1_differs_in_its_value_where_2_was_expected_but_3_was_given,
                                args![target_symbol_string, target_property_string, target_value_string, source_value_string],
                            );
                        }
                        return false;
                    }
                    // At this point we know that at least one of the values is 'undefined'.
                    // This may mean that we have an opaque member from an ambient enum declaration,
                    // or that we were not able to calculate it (which is basically an error).
                    //
                    // Either way, we can assume that it's numeric.
                    // If the other is a string, we have a mismatch in types.
                    let source_is_string = matches!(source_value, Some(LiteralValue::String(_)));
                    let target_is_string = matches!(target_value, Some(LiteralValue::String(_)));
                    if source_is_string || target_is_string {
                        if let Some(reporter) = error_reporter.as_mut() {
                            // Go: core.OrElse(sourceValue, targetValue)
                            let known_string_value = if source_value.is_some() {
                                &source_value
                            } else {
                                &target_value
                            };
                            let target_symbol_string = self.symbol_to_string(target_symbol);
                            let target_property_string = self.symbol_to_string(target_property);
                            let known_string = value_to_string(
                                known_string_value
                                    .as_ref()
                                    .expect("unhandled value type in valueToString"),
                            );
                            (**reporter)(
                                self,
                                diag::One_value_of_0_1_is_the_string_2_and_the_other_is_assumed_to_be_an_unknown_numeric_value,
                                args![target_symbol_string, target_property_string, known_string],
                            );
                        }
                        return false;
                    }
                }
            }
        }
        true
    }

    // Go: checker/relater.go:339 checkTypeAssignableTo
    pub fn check_type_assignable_to(
        &mut self,
        source: TypeId,
        target: TypeId,
        error_node: Node,
        head_message: Option<&'static Message>,
    ) -> bool {
        let relation = self.assignable_relation.clone();
        self.check_type_related_to_ex(source, target, &relation, error_node, head_message, None)
    }

    // Go: checker/relater.go:343 checkTypeAssignableToEx
    pub fn check_type_assignable_to_ex(
        &mut self,
        source: TypeId,
        target: TypeId,
        error_node: Node,
        head_message: Option<&'static Message>,
        diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        let relation = self.assignable_relation.clone();
        self.check_type_related_to_ex(
            source,
            target,
            &relation,
            error_node,
            head_message,
            diagnostic_output,
        )
    }

    // Go: checker/relater.go:347 checkTypeComparableTo
    pub fn check_type_comparable_to(
        &mut self,
        source: TypeId,
        target: TypeId,
        error_node: Node,
        head_message: Option<&'static Message>,
    ) -> bool {
        let relation = self.comparable_relation.clone();
        self.check_type_related_to_ex(source, target, &relation, error_node, head_message, None)
    }

    // Go: checker/relater.go:351 checkTypeRelatedTo
    pub fn check_type_related_to(
        &mut self,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        error_node: Node,
    ) -> bool {
        self.check_type_related_to_ex(source, target, relation, error_node, None, None)
    }

    // Go: checker/relater.go:358 checkTypeRelatedToEx
    // Check that source is related to target according to the given relation. When errorNode is non-nil, errors are
    // reported to the checker's diagnostic collection or through diagnosticOutput when non-nil. Callers can assume that
    // this function only reports zero or one error to diagnosticOutput (unlike checkTypeRelatedToAndOptionallyElaborate).
    // PORT: `Relater` is `Rc<RefCell<Relater>>` (see `Checker::relaters`).
    // Relater methods take the checker as their first argument, since the
    // Go `r.c` back pointer cannot be stored.
    pub fn check_type_related_to_ex(
        &mut self,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        error_node: Node,
        head_message: Option<&'static Message>,
        diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        let mut error_node = error_node;
        let r = self.get_relater();
        let order = self.open_variances.order.take();
        let instantiations = self.total_instantiation_count;
        let kind = self.relation_kind(relation);
        {
            let relation_size = relation.borrow().size();
            let mut rb = r.borrow_mut();
            rb.kind = kind;
            rb.error_node = error_node;
            rb.relation_count = (16_000_000 - relation_size) / 8;
            rb.flags_before = self.reliability_flags;
            rb.work_before = self.job_order.work;
            rb.variances_before = self.variance_group.len();
            if let Some(order) = order {
                self.begin_order_test(&mut rb, order);
            }
        }
        let result = self.is_related_to_ex(
            &r,
            source,
            target,
            RecursionFlags::BOTH,
            error_node.is_some(), /*reportErrors*/
            head_message,
            IntersectionState::NONE,
        );
        // PERF: one borrow for the three tests.
        let ends = |r: &RefCell<Relater>| {
            let rb = r.borrow();
            let has_error_chain = rb.error_chain.is_some();
            // Only the text of an error needs `knows_failure`.
            let has_doubt = rb.doubt.is_some() || has_error_chain && rb.knows_failure;
            (rb.overflow, has_error_chain, has_doubt)
        };
        let (mut overflow, mut has_error_chain, has_doubt) = ends(&r);
        if has_doubt {
            let is_small = self
                .total_instantiation_count
                .saturating_sub(instantiations)
                < SMALL;
            if let Some(order) = order.filter(|&it| !(it == OrderTest::OfJob && is_small)) {
                self.end_order_test(&mut r.borrow_mut(), order);
            } else {
                self.settle_doubt(&r, source, target, error_node, head_message, result);
            }
            (overflow, has_error_chain, _) = ends(&r);
        }
        if overflow {
            // Record this relation as having failed such that we don't attempt the overflowing operation again.
            let is_identity = Rc::ptr_eq(relation, &self.identity_relation);
            let (id, _) = self.get_relation_key(
                source,
                target,
                IntersectionState::NONE,
                is_identity,
                false, /*ignoreConstraints*/
            );
            let _ = self.set(
                Related(self.relation_kind(relation), id),
                RelationComparisonResult::FAILED | RelationComparisonResult::COMPLEXITY_OVERFLOW,
            );
            if let Some(tr) = self.tracer {
                let (depth, target_depth) = {
                    let rb = r.borrow();
                    (rb.source_stack.len(), rb.target_stack.len())
                };
                tr.instant(
                    crate::tracing::Phase::CheckTypes,
                    "checkTypeRelatedTo_DepthLimit",
                    vec![
                        ("sourceId", source.into()),
                        ("targetId", target.into()),
                        ("depth", depth.into()),
                        ("targetDepth", target_depth.into()),
                    ],
                );
            }
            if !has_doubt {
                self.reach_limit();
            }
            if error_node.is_nil() {
                error_node = self.current_node;
            }
            let source_string = self.type_to_string(source);
            let target_string = self.type_to_string(target);
            let diagnostic = new_diagnostic_for_node(
                error_node,
                diag::Excessive_complexity_comparing_types_0_and_1,
                args![source_string, target_string],
            );
            self.report_diagnostic(diagnostic, diagnostic_output);
        } else if has_error_chain {
            // Check if we should issue an extra diagnostic to produce a quickfix for a slightly incorrect import statement
            let source_symbol = source.symbol();
            if head_message.is_some()
                && error_node.is_some()
                && result == Ternary::FALSE
                && source_symbol.is_some()
            {
                let (originating_import, links_target) = {
                    let links = self.find_export_type_links(source_symbol);
                    (links.originating_import(), links.target())
                };
                if originating_import.is_some() && !is_import_call(originating_import) {
                    let links_target_type = self.get_type_of_symbol(links_target);
                    let helpful_retry = self.check_type_related_to(
                        links_target_type,
                        target,
                        relation,
                        Node::NIL, /*errorNode*/
                    );
                    if helpful_retry {
                        // Likely an incorrect import. Issue a helpful diagnostic to produce a quickfix to change the import
                        r.borrow_mut().related_info.push(create_diagnostic_for_node(
                            originating_import,
                            diag::Type_originates_at_this_import_A_namespace_style_import_cannot_be_called_or_constructed_and_will_cause_a_failure_at_runtime_Consider_using_a_default_import_or_import_require_here_instead,
                            args![],
                        ));
                    }
                }
            }
            let diagnostic = {
                let rb = r.borrow();
                create_diagnostic_chain_from_error_chain(
                    rb.error_chain.as_deref(),
                    rb.error_node,
                    rb.related_info.as_slice(),
                )
            };
            // PORT: Go `reportDiagnostic` ignores a nil diagnostic.
            if let Some(diagnostic) = diagnostic {
                self.report_diagnostic(diagnostic, diagnostic_output);
            }
        }
        self.put_relater(r);
        // The comparisons of `compute_variances` have an `order`.
        if result == Ternary::UNKNOWN && order.is_none() && self.has_frames() {
            let answer = OpenAnswer::Related(source, target, self.relation_kind(relation));
            self.open_variances.answers.push((self.now(), answer));
        }
        result != Ternary::FALSE
    }
}

// Go: checker/relater.go:400 createDiagnosticChainFromErrorChain
// PORT: Go `*ErrorChain` is read through `Option<&ErrorChain>`; callers pass
// `relater.error_chain.as_deref()`. A nil result is `None`.
pub fn create_diagnostic_chain_from_error_chain(
    chain: Option<&ErrorChain>,
    error_node: Node,
    related_info: &[Diagnostic],
) -> Option<Diagnostic> {
    let mut chain = chain;
    while let Some(c) = chain {
        if !c.message.elided_in_compatibility_pyramid() {
            break;
        }
        chain = c.next.as_deref();
    }
    let chain = chain?;
    let next =
        create_diagnostic_chain_from_error_chain(chain.next.as_deref(), error_node, related_info);
    match next {
        None => {
            let mut diagnostic =
                new_diagnostic_for_node(error_node, chain.message, chain.args.clone());
            diagnostic.set_related_info(related_info.to_vec());
            Some(diagnostic)
        }
        Some(next) => Some(new_diagnostic_chain(
            Some(next),
            chain.message,
            chain.args.clone(),
        )),
    }
}

impl Checker {
    // Go: checker/relater.go:414 reportDiagnostic
    // PORT: Go takes a nil-able `*ast.Diagnostic`; every Go caller except
    // `checkTypeRelatedToEx` passes a non-nil value, so this takes an owned
    // `Diagnostic` and that caller checks for nil itself.
    pub fn report_diagnostic(
        &mut self,
        diagnostic: Diagnostic,
        diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) {
        if let Some(diagnostic_output) = diagnostic_output {
            diagnostic_output.push(diagnostic);
        } else {
            self.add_diagnostic(diagnostic);
        }
    }

    // Go: checker/relater.go:424 checkTypeAssignableToAndOptionallyElaborate
    pub fn check_type_assignable_to_and_optionally_elaborate(
        &mut self,
        source: TypeId,
        target: TypeId,
        error_node: Node,
        expr: Node,
        head_message: Option<&'static Message>,
        diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        let relation = self.assignable_relation.clone();
        self.check_type_related_to_and_optionally_elaborate(
            source,
            target,
            &relation,
            error_node,
            expr,
            head_message,
            diagnostic_output,
        )
    }

    // Go: checker/relater.go:428 checkTypeRelatedToAndOptionallyElaborate
    pub fn check_type_related_to_and_optionally_elaborate(
        &mut self,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        error_node: Node,
        expr: Node,
        head_message: Option<&'static Message>,
        mut diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        self.job_order.decides_error.set((source, target));
        if self.is_type_related_to(source, target, relation) {
            return true;
        }
        if error_node.is_some()
            && !self.elaborate_error(
                expr,
                source,
                target,
                relation,
                head_message,
                diagnostic_output.as_deref_mut(),
            )
        {
            return self.check_type_related_to_ex(
                source,
                target,
                relation,
                error_node,
                head_message,
                diagnostic_output,
            );
        }
        false
    }

    // Go: checker/relater.go:438 elaborateError
    // SIZE (inlineout1): out of line. PGO put a copy in a hot caller; it runs only when a relation
    // fails with an error to report.
    #[inline(never)]
    pub fn elaborate_error(
        &mut self,
        node: Node,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        head_message: Option<&'static Message>,
        mut diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        if node.is_nil() || self.is_or_has_generic_conditional(target) {
            return false;
        }
        if self.compiler_options.no_check.is_true() {
            return false;
        }
        if self.elaborate_did_you_mean_to_call_or_construct(
            node,
            source,
            target,
            relation,
            SignatureKind::CONSTRUCT,
            head_message,
            diagnostic_output.as_deref_mut(),
        ) || self.elaborate_did_you_mean_to_call_or_construct(
            node,
            source,
            target,
            relation,
            SignatureKind::CALL,
            head_message,
            diagnostic_output.as_deref_mut(),
        ) {
            return true;
        }
        match node.kind() {
            SyntaxKind::AsExpression
            | SyntaxKind::JsxExpression
            | SyntaxKind::ParenthesizedExpression => {
                // Go: `case KindAsExpression: if !IsConstAssertion(node) { break }; fallthrough`
                if !(node.kind() == SyntaxKind::AsExpression && !is_const_assertion(node)) {
                    return self.elaborate_error(
                        node.expression(),
                        source,
                        target,
                        relation,
                        head_message,
                        diagnostic_output,
                    );
                }
            }
            SyntaxKind::BinaryExpression => match node.operator_token().kind() {
                SyntaxKind::EqualsToken | SyntaxKind::CommaToken => {
                    return self.elaborate_error(
                        node.right(),
                        source,
                        target,
                        relation,
                        head_message,
                        diagnostic_output,
                    );
                }
                _ => {}
            },
            SyntaxKind::ObjectLiteralExpression => {
                return self.elaborate_object_literal(
                    node,
                    source,
                    target,
                    relation,
                    diagnostic_output,
                );
            }
            SyntaxKind::ArrayLiteralExpression => {
                return self.elaborate_array_literal(
                    node,
                    source,
                    target,
                    relation,
                    diagnostic_output,
                );
            }
            SyntaxKind::ArrowFunction => {
                return self.elaborate_arrow_function(
                    node,
                    source,
                    target,
                    relation,
                    diagnostic_output,
                );
            }
            SyntaxKind::JsxAttributes => {
                return self.elaborate_jsx_components(
                    node,
                    source,
                    target,
                    relation,
                    diagnostic_output,
                );
            }
            _ => {}
        }
        false
    }

    // Go: checker/relater.go:474 isOrHasGenericConditional
    pub fn is_or_has_generic_conditional(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::CONDITIONAL)
            || t.flags().intersects(TypeFlags::INTERSECTION)
                && t.types()
                    .into_iter()
                    .any(|t| self.is_or_has_generic_conditional(t))
    }

    // Go: checker/relater.go:478 elaborateDidYouMeanToCallOrConstruct
    // SIZE (inlineout1): out of line. PGO put a copy in a hot caller; it runs only when a relation
    // fails with an error to report.
    #[inline(never)]
    pub fn elaborate_did_you_mean_to_call_or_construct(
        &mut self,
        node: Node,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        kind: SignatureKind,
        head_message: Option<&'static Message>,
        diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        let mut some = false;
        for s in self.get_signatures_of_type(source, kind) {
            let return_type = self.get_return_type_of_signature(s);
            if !return_type
                .flags()
                .intersects(TypeFlags::ANY | TypeFlags::NEVER)
                && self.check_type_related_to(
                    return_type,
                    target,
                    relation,
                    Node::NIL, /*errorNode*/
                )
            {
                some = true;
                break;
            }
        }
        if some {
            let mut diags: Vec<Diagnostic> = Vec::new();
            if !self.check_type_related_to_ex(
                source,
                target,
                relation,
                node,
                head_message,
                Some(&mut diags),
            ) {
                let mut diagnostic = diags.swap_remove(0);
                let message = if kind == SignatureKind::CONSTRUCT {
                    diag::Did_you_mean_to_use_new_with_this_expression
                } else {
                    diag::Did_you_mean_to_call_this_expression
                };
                diagnostic.add_related_info(Some(create_diagnostic_for_node(
                    node,
                    message,
                    args![],
                )));
                self.report_diagnostic(diagnostic, diagnostic_output);
                return true;
            }
        }
        false
    }

    // Go: checker/relater.go:496 elaborateObjectLiteral
    pub fn elaborate_object_literal(
        &mut self,
        node: Node,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        mut diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        if target
            .flags()
            .intersects(TypeFlags::PRIMITIVE | TypeFlags::NEVER)
        {
            return false;
        }
        let mut reported_error = false;
        for prop in node.properties() {
            if is_spread_assignment(prop) {
                continue;
            }
            let prop_symbol = self.get_symbol_of_declaration(prop);
            let name_type = self.get_literal_type_from_property(
                prop_symbol,
                TypeFlags::STRING_OR_NUMBER_LITERAL_OR_UNIQUE,
                false,
            );
            if name_type.is_nil() || name_type.flags().intersects(TypeFlags::NEVER) {
                continue;
            }
            match prop.kind() {
                SyntaxKind::SetAccessor
                | SyntaxKind::GetAccessor
                | SyntaxKind::MethodDeclaration
                | SyntaxKind::ShorthandPropertyAssignment => {
                    reported_error = self.elaborate_element(
                        source,
                        target,
                        relation,
                        prop.name(),
                        Node::NIL,
                        name_type,
                        None,
                        None,
                        diagnostic_output.as_deref_mut(),
                    ) || reported_error;
                }
                SyntaxKind::PropertyAssignment => {
                    let message = if is_computed_non_literal_name(prop.name()) {
                        Some(diag::Type_of_computed_property_s_value_is_0_which_is_not_assignable_to_type_1)
                    } else {
                        None
                    };
                    reported_error = self.elaborate_element(
                        source,
                        target,
                        relation,
                        prop.name(),
                        prop.initializer(),
                        name_type,
                        message,
                        None,
                        diagnostic_output.as_deref_mut(),
                    ) || reported_error;
                }
                _ => {}
            }
        }
        reported_error
    }

    // Go: checker/relater.go:520 elaborateArrayLiteral
    pub fn elaborate_array_literal(
        &mut self,
        node: Node,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        mut diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        let mut source = source;
        if target
            .flags()
            .intersects(TypeFlags::PRIMITIVE | TypeFlags::NEVER)
        {
            return false;
        }
        if !self.is_tuple_like_type(source) {
            self.push_contextual_type(node, target, false /*isCache*/);
            source = self.check_array_literal(node, CheckMode::CONTEXTUAL | CheckMode::FORCE_TUPLE);
            self.pop_contextual_type();
            if !self.is_tuple_like_type(source) {
                return false;
            }
        }
        let mut reported_error = false;
        for (i, element) in node.elements().iter().enumerate() {
            if is_omitted_expression(element)
                || self.is_tuple_like_type(target)
                    && self
                        .get_property_of_type(target, &crate::jsnum::Number(i as f64).to_string())
                        .is_nil()
            {
                continue;
            }
            let name_type = self.get_number_literal_type(crate::jsnum::Number(i as f64));
            let check_node = self.get_effective_check_node(element);
            reported_error = self.elaborate_element(
                source,
                target,
                relation,
                check_node,
                check_node,
                name_type,
                None,
                None,
                diagnostic_output.as_deref_mut(),
            ) || reported_error;
        }
        reported_error
    }

    // Go: checker/relater.go:544 elaborateElement
    // PORT: Go `diagnosticFactory func(prop *ast.Node) *ast.Diagnostic` (nil-able)
    // is `Option<&mut dyn FnMut(&mut Checker, Node) -> Diagnostic>`.
    pub fn elaborate_element(
        &mut self,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        prop: Node,
        next: Node,
        name_type: TypeId,
        error_message: Option<&'static Message>,
        diagnostic_factory: Option<&mut dyn FnMut(&mut Checker, Node) -> Diagnostic>,
        mut diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        let mut target_prop_type =
            self.get_best_match_indexed_access_type_or_undefined(source, target, name_type);
        if target_prop_type.is_nil()
            || target_prop_type
                .flags()
                .intersects(TypeFlags::INDEXED_ACCESS)
        {
            // Don't elaborate on indexes on generic variables
            return false;
        }
        let mut source_prop_type = self.get_indexed_access_type_or_undefined(
            source,
            name_type,
            AccessFlags::NONE,
            Node::NIL,
            TypeAliasId::NIL,
        );
        if source_prop_type.is_nil()
            || self.check_type_related_to(
                source_prop_type,
                target_prop_type,
                relation,
                Node::NIL, /*errorNode*/
            )
        {
            // Don't elaborate on indexes on generic variables or when types match
            return false;
        }
        if next.is_some()
            && self.elaborate_error(
                next,
                source_prop_type,
                target_prop_type,
                relation,
                None, /*headMessage*/
                diagnostic_output.as_deref_mut(),
            )
        {
            return true;
        }
        // Issue error on the prop itself, since the prop couldn't elaborate the error
        let mut diags: Vec<Diagnostic> = Vec::new();
        // Use the expression type, if available
        let mut specific_source = source_prop_type;
        if next.is_some() {
            specific_source = self
                .check_expression_for_mutable_location_with_contextual_type(next, source_prop_type);
        }
        if let Some(diagnostic_factory) = diagnostic_factory {
            // Use the custom diagnostic factory if provided (e.g., for JSX text children with dynamic error messages)
            diags.push(diagnostic_factory(self, prop));
        } else if self.exact_optional_property_types
            && self.is_exact_optional_property_mismatch(specific_source, target_prop_type)
        {
            let specific_source_string = self.type_to_string(specific_source);
            let target_prop_type_string = self.type_to_string(target_prop_type);
            diags.push(create_diagnostic_for_node(
                prop,
                diag::Type_0_is_not_assignable_to_type_1_with_exactOptionalPropertyTypes_Colon_true_Consider_adding_undefined_to_the_type_of_the_target,
                args![specific_source_string, target_prop_type_string],
            ));
        } else {
            let prop_name =
                self.get_property_name_from_index(name_type, Node::NIL /*accessNode*/);
            let mut target_prop = self.get_property_of_type(target, &prop_name);
            if target_prop.is_nil() {
                target_prop = self.unknown_symbol;
            }
            let target_is_optional = target_prop.flags().intersects(SymbolFlags::OPTIONAL);
            let mut source_prop = self.get_property_of_type(source, &prop_name);
            if source_prop.is_nil() {
                source_prop = self.unknown_symbol;
            }
            let source_is_optional = source_prop.flags().intersects(SymbolFlags::OPTIONAL);
            target_prop_type = self.remove_missing_type(target_prop_type, target_is_optional);
            source_prop_type = self
                .remove_missing_type(source_prop_type, target_is_optional && source_is_optional);
            let result = self.check_type_related_to_ex(
                specific_source,
                target_prop_type,
                relation,
                prop,
                error_message,
                Some(&mut diags),
            );
            if result && specific_source != source_prop_type {
                // If for whatever reason the expression type doesn't yield an error, make sure we still issue an error on the sourcePropType
                self.check_type_related_to_ex(
                    source_prop_type,
                    target_prop_type,
                    relation,
                    prop,
                    error_message,
                    Some(&mut diags),
                );
            }
        }
        if diags.is_empty() {
            return false;
        }
        let mut diagnostic = diags.swap_remove(0);
        let mut property_name = Name::EMPTY;
        let mut target_prop = SymbolId::NIL;
        if self.is_type_usable_as_property_name(name_type) {
            property_name = self.get_property_name_from_type_as_name(name_type);
            target_prop = self.get_property_of_type(target, property_name);
        }
        let mut issued_elaboration = false;
        if target_prop.is_nil() {
            let index_info = self.get_applicable_index_info(target, name_type);
            if index_info.is_some() {
                let declaration = index_info.declaration();
                // PORT: Go `c.program.IsSourceFileDefaultLibrary(file.Path())` is a
                // Program method, ported as a free function; `Path()` reads the
                // `SourceFileInfo.path` field.
                if declaration.is_some()
                    && !is_source_file_default_library(
                        &source_file_info(get_source_file_of_node(declaration)).path(),
                    )
                {
                    issued_elaboration = true;
                    diagnostic.add_related_info(Some(create_diagnostic_for_node(
                        declaration,
                        diag::The_expected_type_comes_from_this_index_signature,
                        args![],
                    )));
                }
            }
        }
        let target_symbol = target.symbol();
        if !issued_elaboration
            && (target_prop.is_some() && !target_prop.declarations().is_empty()
                || target_symbol.is_some() && !target_symbol.declarations().is_empty())
        {
            let target_node = if target_prop.is_some() && !target_prop.declarations().is_empty() {
                target_prop.declarations()[0]
            } else {
                target_symbol.declarations()[0]
            };
            let property_name = if property_name.is_empty()
                || name_type.flags().intersects(TypeFlags::UNIQUE_ES_SYMBOL)
            {
                self.type_to_string(name_type)
            } else {
                self.go_name(property_name).into_owned()
            };
            if !is_source_file_default_library(
                &source_file_info(get_source_file_of_node(target_node)).path(),
            ) {
                let target_string = self.type_to_string(target);
                diagnostic.add_related_info(Some(create_diagnostic_for_node(
                    target_node,
                    diag::The_expected_type_comes_from_property_0_which_is_declared_here_on_type_1,
                    args![property_name, target_string],
                )));
            }
        }
        self.report_diagnostic(diagnostic, diagnostic_output);
        true
    }

    // Go: checker/relater.go:618 getBestMatchIndexedAccessTypeOrUndefined
    pub fn get_best_match_indexed_access_type_or_undefined(
        &mut self,
        source: TypeId,
        target: TypeId,
        name_type: TypeId,
    ) -> TypeId {
        let idx = self.get_indexed_access_type_or_undefined(
            target,
            name_type,
            AccessFlags::NONE,
            Node::NIL,
            TypeAliasId::NIL,
        );
        if idx.is_some() {
            return idx;
        }
        if target.flags().intersects(TypeFlags::UNION) {
            let best = self.get_best_matching_type(
                source,
                target,
                &mut |c: &mut Checker, s: TypeId, t: TypeId| {
                    c.compare_types_assignable_simple(s, t)
                },
            );
            if best.is_some() {
                return self.get_indexed_access_type_or_undefined(
                    best,
                    name_type,
                    AccessFlags::NONE,
                    Node::NIL,
                    TypeAliasId::NIL,
                );
            }
        }
        TypeId::NIL
    }

    // Go: checker/relater.go:632 checkExpressionForMutableLocationWithContextualType
    pub fn check_expression_for_mutable_location_with_contextual_type(
        &mut self,
        next: Node,
        source_prop_type: TypeId,
    ) -> TypeId {
        self.push_contextual_type(next, source_prop_type, false /*isCache*/);
        let result = self.check_expression_for_mutable_location(next, CheckMode::CONTEXTUAL);
        self.pop_contextual_type();
        result
    }

    // Go: checker/relater.go:639 elaborateArrowFunction
    pub fn elaborate_arrow_function(
        &mut self,
        node: Node,
        source: TypeId,
        target: TypeId,
        relation: &Rc<RefCell<Relation>>,
        mut diagnostic_output: Option<&mut Vec<Diagnostic>>,
    ) -> bool {
        // Don't elaborate blocks or functions with annotated parameter types
        if is_block(node.body()) || node.parameters().iter().any(|p| has_type(p)) {
            return false;
        }
        let source_sig = self.get_single_call_signature(source);
        if source_sig.is_nil() {
            return false;
        }
        let target_signatures = self.get_signatures_of_type(target, SignatureKind::CALL);
        if target_signatures.is_empty() {
            return false;
        }
        let return_expression = node.body();
        let source_return = self.get_return_type_of_signature(source_sig);
        let mut target_return_types: Vec<TypeId> = Vec::with_capacity(target_signatures.len());
        for sig in target_signatures {
            target_return_types.push(self.get_return_type_of_signature(sig));
        }
        let target_return = self.get_union_type(&target_return_types);
        if self.check_type_related_to(
            source_return,
            target_return,
            relation,
            Node::NIL, /*errorNode*/
        ) {
            return false;
        }
        if return_expression.is_some()
            && self.elaborate_error(
                return_expression,
                source_return,
                target_return,
                relation,
                None, /*headMessage*/
                diagnostic_output.as_deref_mut(),
            )
        {
            return true;
        }
        let mut diags: Vec<Diagnostic> = Vec::new();
        self.check_type_related_to_ex(
            source_return,
            target_return,
            relation,
            return_expression,
            None, /*headMessage*/
            Some(&mut diags),
        );
        if !diags.is_empty() {
            let mut diagnostic = diags.swap_remove(0);
            let target_symbol = target.symbol();
            if target_symbol.is_some() && !target_symbol.declarations().is_empty() {
                let declaration = target_symbol.declarations()[0];
                diagnostic.add_related_info(Some(create_diagnostic_for_node(
                    declaration,
                    diag::The_expected_type_comes_from_the_return_type_of_this_signature,
                    args![],
                )));
            }
            if !get_function_flags(node).intersects(FunctionFlags::ASYNC)
                && self
                    .get_type_of_property_of_type(source_return, "then")
                    .is_nil()
            {
                let promise_type = self.create_promise_type(source_return);
                if self.check_type_related_to(
                    promise_type,
                    target_return,
                    relation,
                    Node::NIL, /*errorNode*/
                ) {
                    diagnostic.add_related_info(Some(create_diagnostic_for_node(
                        node,
                        diag::Did_you_mean_to_mark_this_function_as_async,
                        args![],
                    )));
                }
            }
            self.report_diagnostic(diagnostic, diagnostic_output);
            return true;
        }
        false
    }

    // Go: checker/relater.go:679 isWeakType
    // A type is 'weak' if it is an object type with at least one optional property
    // and no required properties, call/construct signatures or index signatures
    pub fn is_weak_type(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::OBJECT) {
            let resolved = self.resolve_structured_type_members(t);
            // PERF: memberflags1. A resolved type keeps its answer in
            // `ResolvedMembers::is_weak`. The answer reads the properties, the
            // signatures, the index infos and each property's `OPTIONAL`
            // symbol flag. Each write of the properties, signatures or index
            // infos clears `weak_known`, and an in-place change of
            // `OPTIONAL` (`merge_symbol`) sets `weak_bits_off`, so a stored
            // answer is Go's answer on the current members. On a resolved
            // type, Go's `resolveStructuredTypeMembers` does nothing, so a
            // hit skips nothing else.
            if resolved.weak_known() && !self.weak_bits_off {
                return resolved.is_weak();
            }
            return self.is_weak_resolved_object_type_stored(resolved);
        }
        if t.flags().intersects(TypeFlags::SUBSTITUTION) {
            return self.is_weak_type(t.as_substitution_type().base_type());
        }
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            return t.types().into_iter().all(|t| self.is_weak_type(t));
        }
        false
    }

    /// `is_weak_type` of the target of a comparison. Go does this first, and not
    /// when it knows the result of the comparison (`is_type_related_to`). So a
    /// circle that starts here is lost for who knows the result, and then the
    /// result is only for this job.
    #[inline]
    pub fn is_weak_target(&mut self, r: &RefCell<Relater>, target: TypeId) -> bool {
        if !self.has_frames()
            || !target.flags().intersects(TypeFlags::OBJECT)
            || target.known_members().is_some()
        {
            return self.is_weak_type(target);
        }
        self.is_weak_unknown_target(r, target)
    }

    #[inline(never)]
    fn is_weak_unknown_target(&mut self, r: &RefCell<Relater>, target: TypeId) -> bool {
        let frame = self.begin();
        let is_weak = self.is_weak_type(target);
        r.borrow_mut().low_of_target = Some(self.low()).filter(|&low| low != FINAL);
        self.end(frame);
        is_weak
    }

    /// `is_weak_resolved_object_type`, and keep the answer in the members
    /// (`ResolvedMembers::is_weak`), unless `weak_bits_off` is set.
    #[inline(never)]
    fn is_weak_resolved_object_type_stored(&self, t: ResolvedMembers) -> bool {
        let weak = self.is_weak_resolved_object_type(t);
        if !self.weak_bits_off {
            let shared = self.has_frames();
            t.put_is_weak(weak, shared);
            t.put_weak_known(true, shared);
        }
        weak
    }

    /// `is_weak_type` of a resolved object type.
    #[inline(always)]
    fn is_weak_resolved_object_type(&self, t: ResolvedMembers) -> bool {
        t.signatures().is_empty()
            && t.index_infos().is_empty()
            && !t.properties().is_empty()
            && t.properties()
                .declared()
                .all(|p| p.flags().intersects(SymbolFlags::OPTIONAL))
    }

    // Go: checker/relater.go:695 hasCommonProperties
    pub fn has_common_properties(
        &mut self,
        source: TypeId,
        target: TypeId,
        is_comparing_jsx_attributes: bool,
    ) -> bool {
        for name in self.lazy_properties_of_type(source).names() {
            if self.is_known_property(target, name, is_comparing_jsx_attributes) {
                return true;
            }
        }
        false
    }

    // Go: checker/relater.go:717 isKnownProperty
    /**
     * Check if a property with the given name is known anywhere in the given type. In an object type, a property
     * is considered known if
     * 1. the object type is empty and the check is for assignability, or
     * 2. if the object type has index signatures, or
     * 3. if the property is actually declared in the object type
     *    (this means that 'toString', for example, is not usually a known property).
     * 4. In a union or intersection type,
     *    a property is considered known if it is known in any constituent type.
     * @param targetType a type to search a given name in
     * @param name a property name to search
     * @param isComparingJsxAttributes a boolean flag indicating whether we are searching in JsxAttributesType
     */
    // PERF (jsxname1): `name` is the property symbol's `Name`, so the member
    // lookups compare name ids.
    pub fn is_known_property(
        &mut self,
        target_type: TypeId,
        name: Name,
        is_comparing_jsx_attributes: bool,
    ) -> bool {
        if target_type.flags().intersects(TypeFlags::OBJECT) {
            // For backwards compatibility a symbol-named property is satisfied by a string index signature. This
            // is incorrect and inconsistent with element access expressions, where it is an error, so eventually
            // we should remove this exception.
            if self
                .get_property_of_object_type_key(target_type, TableKey::Name(name))
                .is_some()
                || self
                    .get_applicable_index_info_for_name(target_type, name.into())
                    .is_some()
                || is_late_bound_name(&name)
                    && self
                        .get_index_info_of_type(target_type, self.string_type)
                        .is_some()
                || is_comparing_jsx_attributes && is_hyphenated_jsx_name(&name)
            {
                // For JSXAttributes, if the attribute has a hyphenated name, consider that the attribute to be known.
                return true;
            }
        }
        if target_type.flags().intersects(TypeFlags::SUBSTITUTION) {
            let base_type = target_type.as_substitution_type().base_type();
            return self.is_known_property(base_type, name, is_comparing_jsx_attributes);
        }
        if target_type
            .flags()
            .intersects(TypeFlags::UNION_OR_INTERSECTION)
            && self.is_excess_property_check_target(target_type)
        {
            for t in target_type.types() {
                if self.is_known_property(t, name, is_comparing_jsx_attributes) {
                    return true;
                }
            }
        }
        false
    }

    // Go: checker/relater.go:747 isExcessPropertyCheckTarget
    pub fn is_excess_property_check_target(&self, t: TypeId) -> bool {
        let flags = t.flags();
        flags.intersects(TypeFlags::OBJECT)
            && !t
                .object_flags()
                .intersects(ObjectFlags::OBJECT_LITERAL_PATTERN_WITH_COMPUTED_PROPERTIES)
            || flags.intersects(TypeFlags::NON_PRIMITIVE)
            || flags.intersects(TypeFlags::SUBSTITUTION)
                && self.is_excess_property_check_target(t.as_substitution_type().base_type())
            || flags.intersects(TypeFlags::UNION)
                && t.types()
                    .into_iter()
                    .any(|t| self.is_excess_property_check_target(t))
            || flags.intersects(TypeFlags::INTERSECTION)
                && t.types()
                    .into_iter()
                    .all(|t| self.is_excess_property_check_target(t))
    }

    // Go: checker/relater.go:766 isDeeplyNestedType
    // Return true if the given type is deeply nested. We consider this to be the case when the given stack contains
    // maxDepth or more occurrences of types with the same recursion identity as the given type. The recursion identity
    // provides a shared identity for type instantiations that repeat in some (possibly infinite) pattern. For example,
    // in `type Deep<T> = { next: Deep<Deep<T>> }`, repeatedly referencing the `next` property leads to an infinite
    // sequence of ever deeper instantiations with the same recursion identity (in this case the symbol associated with
    // the object type literal).
    // A homomorphic mapped type is considered deeply nested if its target type is deeply nested, and an intersection is
    // considered deeply nested if any constituent of the intersection is deeply nested.
    // It is possible, though highly unlikely, for the deeply nested check to be true in a situation where a chain of
    // instantiations is not infinitely expanding. Effectively, we will generate a false positive when two types are
    // structurally equal to at least maxDepth levels, but unequal at some level beyond that.
    pub fn is_deeply_nested_type(&mut self, t: TypeId, stack: &[TypeId], max_depth: i32) -> bool {
        if stack.len() as i32 >= max_depth {
            let target = self.get_recursion_identity_target(t);
            if target.flags().intersects(TypeFlags::INTERSECTION) {
                for t in target.types() {
                    if self.is_deeply_nested_type(t, stack, max_depth) {
                        return true;
                    }
                }
            } else {
                let identity = self.get_recursion_identity_from_target(target);
                let mut count: i32 = 0;
                let mut last_type_id = 0;
                for &t in stack {
                    if self.has_matching_recursion_identity(t, identity) {
                        // We only count occurrences with a higher type id than the previous occurrence, since higher
                        // type ids are an indicator of newer instantiations caused by recursion.
                        let id = t.number();
                        if id >= last_type_id || id <= self.counted_number() {
                            count += 1;
                            if count >= max_depth {
                                return true;
                            }
                        }
                        last_type_id = id;
                    }
                }
            }
        }
        false
    }

    /// Calls `f` with each part of `t`. A part is a type that the
    /// constructor of `t` got, so it is older than `t` in each run.
    pub(crate) fn for_each_part(&self, t: TypeId, f: &mut dyn FnMut(TypeId)) {
        let mut give = |t: TypeId| {
            if t.is_some() {
                f(t);
            }
        };
        // The key of an instantiation has the arguments of its alias:
        // `F<F<T>>` with `type F<T> = T & A` has the same types as `F<T>`.
        let alias = t.alias();
        if alias.is_some()
            && (t.object_flags().intersects(ObjectFlags::INSTANTIATED)
                || t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION))
        {
            alias.type_arguments().into_iter().for_each(&mut give);
        }
        match t.kind() {
            // A fresh literal has its regular type. A regular type has itself.
            TypeKind::Literal => {
                if t.regular_type() != t {
                    give(t.regular_type());
                }
            }
            TypeKind::TypeParameter => {
                give(t.target());
                // The first half of the mapper of a fresh type parameter maps
                // the original to `t`, the second half is the mapper of its
                // owner.
                if t.mapper().data() == MapperData::Composite {
                    Self::for_each_mapper_target(t.mapper().m2(), f);
                }
            }
            TypeKind::Index | TypeKind::StringMapping => give(t.target()),
            TypeKind::IndexedAccess => {
                give(t.object_type());
                give(t.index_type());
            }
            TypeKind::Substitution => {
                give(t.base_type());
                give(t.constraint());
            }
            TypeKind::Conditional => {
                give(t.check_type());
                give(t.extends_type());
                Self::for_each_mapper_target(t.mapper(), f);
            }
            TypeKind::Union | TypeKind::Intersection | TypeKind::TemplateLiteral => {
                t.types().into_iter().for_each(give);
            }
            // An object literal is made after the types of its properties.
            TypeKind::Object if t.has_given_members() => {
                let given = ResolvedMembers::of(t.bits());
                for property in given.layout_properties().declared() {
                    give(self.given_type_of_property(property));
                }
                for info in given.index_infos() {
                    give(info.value_type());
                }
                let from = t.made_from();
                if from.is_some() {
                    give(from.left());
                    give(from.right());
                }
            }
            TypeKind::Object | TypeKind::InstantiationExpression | TypeKind::Mapped => {
                give(t.target());
                let mapper = t.mapper();
                if mapper.data() != MapperData::Composite {
                    Self::for_each_mapper_target(mapper, f);
                } else if t.kind() == TypeKind::Mapped {
                    // As for a type parameter: the first half maps the type
                    // parameter of the mapped type.
                    Self::for_each_mapper_target(mapper.m2(), f);
                } else if t
                    .object_flags()
                    .intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE)
                {
                    // The second half is the mapper of the first caller
                    // (checker.go:22900).
                    Self::for_each_mapper_target(mapper.m1(), f);
                } else {
                    Self::for_each_mapper_target(mapper, f);
                }
            }
            TypeKind::ReverseMapped => {
                give(t.source());
                give(t.mapped_type());
                give(t.constraint_type());
            }
            TypeKind::EvolvingArray => give(t.element_type()),
            TypeKind::TypeReference => {
                give(t.target());
                if t.node().is_some() {
                    // The type arguments of a deferred reference are lazy.
                    Self::for_each_mapper_target(t.mapper(), f);
                } else {
                    t.resolved_type_arguments()
                        .plain()
                        .into_iter()
                        .for_each(give);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn for_each_mapper_target(m: MapperId, f: &mut dyn FnMut(TypeId)) {
        if m.is_nil() {
            return;
        }
        match m.data() {
            MapperData::Simple | MapperData::ArrayToSingle => {
                if m.target().is_some() {
                    f(m.target());
                }
            }
            MapperData::Array | MapperData::Defaults => {
                for t in m.targets() {
                    if t.is_some() {
                        f(t);
                    }
                }
            }
            MapperData::Composite | MapperData::Merged => {
                Self::for_each_mapper_target(m.m1(), f);
                Self::for_each_mapper_target(m.m2(), f);
            }
            _ => {}
        }
    }

    // PORT: perf. The recursion id kept for each entry of the relater stacks
    // (`is_deeply_nested_relater_type`; the inference stacks keep
    // `inference_stack_ids`), as one word. `RecursionKey::NONE` marks an
    // entry that still needs `has_matching_recursion_identity`: an
    // instantiated mapped type (its mapped target can make types), an indexed
    // access (its object type can be a mapped type) or an intersection (its
    // parts can be mapped types). Any other type is its own
    // `get_recursion_identity_target`, so that function is
    // `get_recursion_identity_from_target(t) == identity`, which reads only
    // type data that is fixed at type creation. An id that has no key
    // (`RecursionKey::new`) also gives `NONE`, and its entry runs the Go call.
    #[inline]
    pub fn stack_recursion_key(&self, t: TypeId) -> RecursionKey {
        if t.object_flags().contains(ObjectFlags::INSTANTIATED_MAPPED)
            || t.flags()
                .intersects(TypeFlags::INTERSECTION | TypeFlags::INDEXED_ACCESS)
        {
            return RecursionKey::NONE;
        }
        RecursionKey::new(Some(self.get_recursion_identity_from_target(t)))
    }

    // PORT: perf. `is_deeply_nested_type` for the relater stacks, which keep
    // recursion keys (`is_deeply_nested_relater_type`). `ids[i]` is
    // `stack_recursion_key(stack[i])`. An entry with a key is compared
    // directly: keys are equal only when their ids are equal. `probe_key` is
    // `stack_recursion_key(t)` when the caller has it, else
    // `RecursionKey::NONE`. A probe with a key is its own recursion identity
    // target and not an intersection, so the Go code would only compute the
    // id that the key holds. The other probes and the `NONE` entries run the
    // Go code, so `get_recursion_identity_target` runs for the same types in
    // Go order.
    // Go: checker/relater.go:766 isDeeplyNestedType
    pub fn is_deeply_nested_type_with_ids(
        &mut self,
        t: TypeId,
        probe_key: RecursionKey,
        stack: &[TypeId],
        ids: &[RecursionKey],
        max_depth: i32,
    ) -> bool {
        debug_assert_eq!(stack.len(), ids.len());
        // Another job can have asked for `t` in the other way since then
        // (`note_creator`), and that changes the key.
        debug_assert!(
            probe_key == RecursionKey::NONE
                || probe_key == self.stack_recursion_key(t)
                || (t.object_flags())
                    .contains(ObjectFlags::FROM_TYPE_NODE | ObjectFlags::NOT_FROM_TYPE_NODE)
        );
        if stack.len() as i32 >= max_depth {
            let (identity, key) = if probe_key != RecursionKey::NONE {
                let identity: Option<RecursionId> = probe_key.into();
                (identity.unwrap_or_default(), probe_key)
            } else {
                let target = self.get_recursion_identity_target(t);
                if target.flags().intersects(TypeFlags::INTERSECTION) {
                    for t in target.types() {
                        if self.is_deeply_nested_type_with_ids(
                            t,
                            RecursionKey::NONE,
                            stack,
                            ids,
                            max_depth,
                        ) {
                            return true;
                        }
                    }
                    return false;
                }
                let identity = self.get_recursion_identity_from_target(target);
                // `NONE` when the identity has no key. Then no entry key
                // matches it, and only the `NONE` entries can.
                (identity, RecursionKey::new(Some(identity)))
            };
            let mut count: i32 = 0;
            let mut last_type_id = 0;
            for (&t, &entry_key) in stack.iter().zip(ids) {
                let matching = if entry_key != RecursionKey::NONE {
                    entry_key == key
                } else {
                    self.has_matching_recursion_identity(t, identity)
                };
                if matching {
                    // We only count occurrences with a higher type id than the previous occurrence, since higher
                    // type ids are an indicator of newer instantiations caused by recursion.
                    let id = t.number();
                    if id >= last_type_id || id <= self.counted_number() {
                        count += 1;
                        if count >= max_depth {
                            return true;
                        }
                    }
                    last_type_id = id;
                }
            }
        }
        false
    }

    // PORT: perf. `is_deeply_nested_type` for the relater stacks. `ids`
    // holds `stack_recursion_key` for a prefix of `stack`. It is filled up to
    // the full stack only when the check reaches the scan, and the caller
    // truncates it when the stack pops. The keys read only type data fixed
    // at type creation, so a late fill gives the same keys. The length test
    // is inline at the call sites (relater_p4.rs), where it ends most calls;
    // the fill and the scan are out of line
    // (`is_deeply_nested_relater_scan`).
    // Go: checker/relater.go:766 isDeeplyNestedType
    #[inline(always)]
    pub fn is_deeply_nested_relater_type(
        &mut self,
        t: TypeId,
        stack: &[TypeId],
        ids: &mut Vec<RecursionKey>,
        max_depth: i32,
    ) -> bool {
        (stack.len() as i32) >= max_depth
            && self.is_deeply_nested_relater_scan(t, stack, ids, max_depth)
    }

    // PORT: perf. The part of `is_deeply_nested_relater_type` after the
    // length test: fill `ids` to the full stack, then scan.
    #[inline(never)]
    fn is_deeply_nested_relater_scan(
        &mut self,
        t: TypeId,
        stack: &[TypeId],
        ids: &mut Vec<RecursionKey>,
        max_depth: i32,
    ) -> bool {
        debug_assert!(ids.len() <= stack.len());
        for &s in &stack[ids.len()..] {
            ids.push(self.stack_recursion_key(s));
        }
        // The probe is usually the entry just pushed, whose key is known.
        let probe_key = match (stack.last(), ids.last()) {
            (Some(&top), Some(&key)) if top == t => key,
            _ => self.stack_recursion_key(t),
        };
        self.is_deeply_nested_type_with_ids(t, probe_key, stack, ids, max_depth)
    }

    // Go: checker/relater.go:797 hasMatchingRecursionIdentity
    // PORT: Go package functions `hasMatchingRecursionIdentity`,
    // `getRecursionIdentity` and `getRecursionIdentityTarget` reach the
    // checker through `t.checker`, so they are Checker methods here.
    pub fn has_matching_recursion_identity(&mut self, t: TypeId, identity: RecursionId) -> bool {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            for t in target.types() {
                if self.has_matching_recursion_identity(t, identity) {
                    return true;
                }
            }
            return false;
        }
        self.get_recursion_identity_from_target(target) == identity
    }

    // Go: checker/relater.go:810 getRecursionIdentity
    pub fn get_recursion_identity(&mut self, t: TypeId) -> RecursionId {
        let target = self.get_recursion_identity_target(t);
        self.get_recursion_identity_from_target(target)
    }

    // Go: checker/relater.go:820 getRecursionIdentityTarget
    // Get the recursion identity target type from a type. Recursively (a) obtain the target object type of an
    // indexed access (i.e. the T in T[K]), and (b) unwrap nested homomorphic mapped types and return the deepest
    // target type that has a symbol. The unwrapping better preserves unique type identities for mapped types applied
    // to explicitly written object literals. For example in `Mapped<{ x: Mapped<{ x: Mapped<{ x: string }>}>}>`,
    // each of the mapped type applications will have a unique recursion identity (that of their target object type
    // literal) and thus avoid appearing deeply nested.
    pub fn get_recursion_identity_target(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::INDEXED_ACCESS) {
            return self.get_recursion_identity_target(t.object_type());
        }
        if t.object_flags().contains(ObjectFlags::INSTANTIATED_MAPPED) {
            return self.get_recursion_identity_target_of_mapped_type(t);
        }
        t
    }

    // PORT: the second half of Go `getRecursionIdentityTarget`. Go calls
    // itself. The modifiers type of a circular mapped type can be the type
    // itself, and then the Go stack ends. A walk that makes new types ends at
    // the limit of instantiations, after up to 5 million steps.
    #[inline(never)]
    fn get_recursion_identity_target_of_mapped_type(&mut self, mut t: TypeId) -> TypeId {
        // A type of the walk, to find a circle.
        let mut seen = TypeId::NIL;
        for step in 1_u64.. {
            t = if t.flags().intersects(TypeFlags::INDEXED_ACCESS) {
                t.as_indexed_access_type().object_type()
            } else if t.object_flags().contains(ObjectFlags::INSTANTIATED_MAPPED) {
                let target = self.get_modifiers_type_from_mapped_type(t);
                if target.is_nil()
                    || target.symbol().is_nil()
                        && !(target.flags().intersects(TypeFlags::INTERSECTION)
                            && target.types().into_iter().any(|t| t.symbol().is_some()))
                {
                    return t;
                }
                target
            } else {
                return t;
            };
            if t == seen {
                break;
            }
            if step.is_power_of_two() {
                seen = t;
            }
        }
        crate::core::go_stack_overflow()
    }

    // Go: checker/relater.go:840 getRecursionIdentityFromTarget
    // The recursion identity of a type is an object identity that is shared among multiple instantiations of the type.
    // We track recursion identities in order to identify deeply nested and possibly infinite type instantiations with
    // the same origin. For example, when type parameters are in scope in an object type such as { x: T }, all
    // instantiations of that type have the same recursion identity. The default recursion identity is the object
    // identity of the type, meaning that every type is unique. Generally, types with constituents that could circularly
    // reference the type have a recursion identity that differs from the object identity.
    pub fn get_recursion_identity_from_target(&self, t: TypeId) -> RecursionId {
        let flags = t.flags();
        let object_flags = t.object_flags();
        let symbol = t.symbol();
        // Object and array literals are known not to contain recursive references and don't need a recursion identity.
        if flags.intersects(TypeFlags::OBJECT) && !self.is_object_or_array_literal_type(t) {
            if object_flags.intersects(ObjectFlags::REFERENCE) && t.node().is_some() {
                // Deferred type references are tracked through their associated AST node. This gives us finer
                // granularity than using their associated target because each manifest type reference has a
                // unique AST node.
                return as_recursion_id(t.node());
            }
            if symbol.is_some()
                && !(object_flags.intersects(ObjectFlags::ANONYMOUS)
                    && symbol.flags().intersects(SymbolFlags::CLASS))
                && !object_flags.intersects(ObjectFlags::FROM_TYPE_NODE)
            {
                // We track object types that have a symbol by that symbol (representing the origin of the type), but
                // exclude the static sides of classes (since they share their symbols with the instance sides) and type
                // references that originate in resolution of AST type nodes (since such type nodes cannot be the source
                // of generative recursion without first being instantiated).
                return as_recursion_id(symbol);
            }
            if self.is_tuple_type(t) && !object_flags.intersects(ObjectFlags::FROM_TYPE_NODE) {
                return as_recursion_id(t.target());
            }
        }
        if flags.intersects(TypeFlags::TYPE_PARAMETER) && symbol.is_some() {
            // We use the symbol of the type parameter such that all "fresh" instantiations of that type parameter
            // have the same recursion identity.
            return as_recursion_id(symbol);
        }
        if flags.intersects(TypeFlags::CONDITIONAL) {
            // The root object represents the origin of the conditional type
            let node = t.as_conditional_type().root().node();
            return as_recursion_id(node);
        }
        as_recursion_id(t)
    }

    // Go: checker/relater.go:872 getBestMatchingType
    pub fn get_best_matching_type(
        &mut self,
        source: TypeId,
        target: TypeId,
        is_related_to: &mut dyn FnMut(&mut Checker, TypeId, TypeId) -> Ternary,
    ) -> TypeId {
        let t = self.find_matching_discriminant_type(source, target, is_related_to);
        if t.is_some() {
            return t;
        }
        let t = self.find_matching_type_reference_or_type_alias_reference(source, target);
        if t.is_some() {
            return t;
        }
        let t = self.find_best_type_for_object_literal(source, target);
        if t.is_some() {
            return t;
        }
        let t = self.find_best_type_for_invokable(source, target, SignatureKind::CALL);
        if t.is_some() {
            return t;
        }
        let t = self.find_best_type_for_invokable(source, target, SignatureKind::CONSTRUCT);
        if t.is_some() {
            return t;
        }
        self.find_most_overlappy_type(source, target)
    }

    // Go: checker/relater.go:891 findMatchingTypeReferenceOrTypeAliasReference
    pub fn find_matching_type_reference_or_type_alias_reference(
        &self,
        source: TypeId,
        union_target: TypeId,
    ) -> TypeId {
        let source_object_flags = source.object_flags();
        if source_object_flags.intersects(ObjectFlags::REFERENCE | ObjectFlags::ANONYMOUS)
            && union_target.flags().intersects(TypeFlags::UNION)
        {
            for target in union_target.types() {
                if target.flags().intersects(TypeFlags::OBJECT) {
                    let overlap_obj_flags = source_object_flags & target.object_flags();
                    if overlap_obj_flags.intersects(ObjectFlags::REFERENCE)
                        && source.target() == target.target()
                    {
                        return target;
                    }
                    if overlap_obj_flags.intersects(ObjectFlags::ANONYMOUS)
                        && source.alias().is_some()
                        && target.alias().is_some()
                        && source.alias().symbol() == target.alias().symbol()
                    {
                        return target;
                    }
                }
            }
        }
        TypeId::NIL
    }
}

// Go: checker/relater.go:743 isHyphenatedJsxName
pub fn is_hyphenated_jsx_name(name: &str) -> bool {
    name.contains('-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::tables::tests::{THREADS, threads};

    /// `Relation` against a `HashMap`, with plain keys that pack, plain keys
    /// that do not, and generic keys, so all three tables grow and overwrite.
    #[test]
    fn relation_matches_hash_map() {
        let heap = Bump::new();
        let mut relation = Relation::new(false);
        let mut want = std::collections::HashMap::new();
        let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let results = [
            RelationComparisonResult::SUCCEEDED,
            RelationComparisonResult::FAILED,
            RelationComparisonResult::FAILED | RelationComparisonResult::COMPLEXITY_OVERFLOW,
            RelationComparisonResult::SUCCEEDED | RelationComparisonResult::REPORTS_MASK,
        ];
        for n in 0..20_000u64 {
            let v = next();
            let key = match v % 8 {
                0 => RelationKey::generic(CacheHashKey {
                    hi: v >> 8 & 0xff,
                    lo: v >> 16 & 0x3ff,
                }),
                1 => {
                    RelationKey::of_ids((1 << PACKED_ID_BITS) + (v >> 8 & 0x3f), v >> 16 & 0x3f, 0)
                }
                _ => RelationKey::of_ids(
                    1 + (v >> 8 & 0x3f),
                    v >> 16 & 0x3f | if v % 16 == 2 { 0xfff_ffc0 } else { 0 },
                    v >> 24 & 3,
                ),
            };
            if n % 3 == 0 {
                let result = results[(v >> 32) as usize % results.len()];
                assert_eq!(relation.set(&heap, key, result), result);
                want.insert(key, result);
                assert_eq!(relation.size() as usize, want.len());
            }
            let got = relation.get(key);
            assert_eq!(got, want.get(&key).copied().unwrap_or_default());
        }
    }

    /// Many threads use one relation of a store. The first result of a key
    /// stays, for all kinds of keys.
    #[test]
    fn checkers_of_a_store_have_one_relation() {
        const COUNT: u32 = if cfg!(miri) { 40 } else { 6000 };
        let key = |i: u32| {
            let (source, last) = (i / 40 + 1, if i % 2 == 0 { u32::MAX } else { 99 });
            match i % 5 {
                4 => RelationKey::generic(CacheHashKey {
                    hi: source.into(),
                    lo: (i % 3).into(),
                }),
                state => RelationKey::of_ids(source.into(), (last - i % 40).into(), state.into()),
            }
        };
        let results = [
            RelationComparisonResult::SUCCEEDED,
            RelationComparisonResult::FAILED,
        ];
        let store = Relation::new(true);
        let found = threads(|thread, heap| {
            let mut relation = store.share();
            let mut found = vec![RelationComparisonResult::NONE; COUNT as usize];
            for i in 0..COUNT {
                let i = if thread % 2 == 0 { i } else { COUNT - 1 - i };
                let before = relation.get(key(i));
                let own = results[(i + thread / 2) as usize % 2];
                let result = relation.set(heap, key(i), own);
                assert!(before == RelationComparisonResult::NONE || before == result);
                assert!(relation.get(key(i)) == result);
                found[i as usize] = result;
            }
            assert!(relation.size() >= COUNT as i32 / 1024 * 1024);
            found
        });
        for (results, _) in &found {
            assert!(*results == found[0].0, "a thread has another result");
        }
        assert_eq!(store.size() as u32, COUNT / 1024 * 1024 * THREADS);
    }
}
