//! The tables of a checker that find an object or a fact by a key.
//!
//! A `Table` has two forms. A checker that works alone has a map of its own,
//! as a Go checker. All checkers of a store have one table together
//! (`Table::share`): the first value of a key stays, and each of them gets
//! that one from `insert`. So an object that is found by its content exists
//! once. It must be complete before the insert: the others see it at once.
//!
//! An entry of the common table is an object with the key and a `Fact`. So a
//! value can also go in together with other facts (`Shared::fact`). The
//! entries are in the heaps of the checkers, which must live as long as the
//! table.

use crate::checker::flat_map::{FlatKey, FlatMap};
use crate::checker::frames::UnionProperty;
use crate::checker::relater_p1::{CacheKeyMap, fold_mul};
use crate::prelude::*;
use goport_cell::cost::CostId;
use goport_cell::fact::Fact;
use goport_cell::heap::NIL;
use goport_cell::list::Word;
use goport_cell::map::HMap;
use goport_cell::shared::{HandleSet, pair};
use goport_cell::store_only::StoreOnly;
use std::hash::Hash;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// A type of `Table::insert` whose key had the first one already, and the place
/// of the call.
#[cfg(debug_assertions)]
pub(crate) type Dropped = (TypeId, TypeId, &'static std::panic::Location<'static>);

#[cfg(debug_assertions)]
thread_local! {
    /// For `recheck_facts`: what the key does not decide must be equal.
    pub(crate) static DROPPED: std::cell::RefCell<Vec<Dropped>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(debug_assertions)]
#[track_caller]
fn note_dropped<V: Word>(first: V, value: V) {
    use std::any::type_name;
    if first.to_bits() != value.to_bits()
        && type_name::<V>() == type_name::<TypeId>()
        && super::recheck::settings().is_some()
    {
        // `publish_with_cost` gives the cost of a type.
        let type_of = |word| CostId::of(word).map_or(word, |id| id.get().value);
        let [first, value] = [first, value].map(|t| TypeId::from_bits(type_of(t.to_bits())));
        let place = std::panic::Location::caller();
        DROPPED.with_borrow_mut(|dropped| dropped.push((first, value, place)));
    }
}

// ── Keys ──────────────────────────────────────────────────────────────

/// The key of a table.
pub trait Key: Copy {
    /// The whole key. For a key of more than 128 bits a hash of that length,
    /// as Go has for a list of types (`CacheHashKey`).
    fn words(self) -> [u64; 2];
}

/// A handle, or another small number.
impl<T: Word> Key for T {
    #[inline]
    fn words(self) -> [u64; 2] {
        [u64::from(self.to_bits()), 0]
    }
}

macro_rules! keys {
    ($($key:ident: |$k:ident| $words:expr;)*) => {$(
        impl Key for $key {
            #[inline]
            fn words(self) -> [u64; 2] {
                let $k = self;
                $words
            }
        }
    )*};
}

keys! {
    CacheHashKey: |k| [k.hi, k.lo];
    NumberKey: |k| [k.0, 0];
    CachedTypeKey: |k| [pair(k.type_id, k.kind.0 as u32), 0];
    CachedSignatureKey: |k| instantiation_key(k.sig.bits(), k.key).words();
    FlowLoopKey: |k| instantiation_key(k.flow_node.bits(), k.ref_key).words();
    NarrowedTypeKey: |k| [
        pair(k.t, k.candidate),
        u64::from(k.assume_true) | u64::from(k.check_derived) << 1,
    ];
    AssignmentReducedKey: |k| [pair(k.id1, k.id2), 0];
    ReverseMappedTypeKey: |k| [pair(k.source_id, k.target_id), k.constraint_id.bits().into()];
    IterationTypesKey: |k| [pair(k.type_id, k.use_.0 as u32), 0];
    StringMappingKey: |k| [pair(k.s, k.t), 0];
    SubstitutionTypeKey: |k| [pair(k.base_id, k.constraint_id), 0];
    EnumLiteralKey: |k| {
        let (kind, value) = match k.value {
            LiteralValueKey::String(text) => (0, text.to_bits().into()),
            LiteralValueKey::Number(number) => (1, number.0),
            LiteralValueKey::Bool(value) => (2, value.into()),
            LiteralValueKey::PseudoBigInt(value) => (3, value.words()[0]),
        };
        [pair(k.enum_symbol, kind), value]
    };
    PseudoBigIntKey: |k| [pair(k.base10_value, u32::from(k.negative)), 0];
    PropertiesTypesKey: |k| [pair(k.type_id, k.include.0), k.include_origin.into()];
    DiscriminatedContextualTypeKey: |k| [pair(k.node_id, k.type_id), 0];
    InstantiationExpressionKey: |k| [pair(k.node_id, k.type_id), 0];
    EnumRelationKey: |k| [pair(k.source_id, k.target_id), 0];
    UnionProperty: |k| [pair(k.t, k.name), k.without_augment.into()];
    UnionOfUnionKey: |k| {
        let mut key = KeyBuilder::default();
        key.write_type(k.id1);
        key.write_type(k.id2);
        key.write_uint32(k.r.0 as u32);
        key.write_uint64(k.a.hi);
        key.write_uint64(k.a.lo);
        key.hash().words()
    };
}

// ── The table of a store ──────────────────────────────────────────────

goport_cell::heap_struct! {
    /// A key and its value.
    struct Entry: (24) [ value: u32 = 16; ] {
        first, set_first: u64 = 0;
        second, set_second: u64 = 8;
        /// A number that belongs to the value (`Instantiations`), else 0.
        depth, set_depth: u32 = 20, shared;
    }
}

impl Entry {
    #[inline]
    fn has(self, key: [u64; 2]) -> bool {
        [self.first(), self.second()] == key
    }
}

/// One table for all checkers of a store.
pub struct Shared<K, V> {
    entries: Arc<HandleSet<Entry>>,
    types: PhantomData<fn(K) -> V>,
}

impl<K, V> Clone for Shared<K, V> {
    fn clone(&self) -> Self {
        Self {
            entries: Arc::clone(&self.entries),
            types: PhantomData,
        }
    }
}

impl<K: Key, V: Word> Shared<K, V> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Arc::new(HandleSet::shared()),
            types: PhantomData,
        }
    }

    #[must_use]
    pub fn get(&self, key: K) -> Option<V> {
        self.get_with_cost(key, |_| {})
    }

    /// The word of the value: 0 for none, and it can be the one of a cost.
    #[inline]
    #[must_use]
    pub fn word(&self, key: K) -> u32 {
        find(&self.entries, key.words())
    }

    /// `get`. When the value has a cost, `read` gets it.
    #[inline]
    #[must_use]
    pub fn get_with_cost(&self, key: K, read: impl FnOnce(CostId)) -> Option<V> {
        let mut value = self.word(key);
        if let Some(id) = CostId::of(value) {
            read(id);
            value = id.get().value;
        }
        (value != NIL).then(|| V::from_bits(value))
    }

    /// Gives `key` its value when it has none. Returns the value that it then
    /// has. A nil value changes nothing: `get` gives `None` for it.
    #[must_use = "the key can have another value"]
    pub fn insert(&self, heap: &Bump, key: K, value: V) -> V {
        V::from_bits(insert(&self.entries, heap, key.words(), value.to_bits()))
    }

    /// The place of the value of `key`, for `fact::commit`.
    pub fn fact(&self, heap: &Bump, key: K) -> Fact {
        entry(&self.entries, heap, key.words(), NIL).value()
    }
}

// One copy for all types of keys and values.

fn hash(key: [u64; 2]) -> u32 {
    fold_mul(key[0], key[1]) as u32
}

/// The word of the value: it can be a cost.
#[inline(never)]
fn find(entries: &HandleSet<Entry>, key: [u64; 2]) -> u32 {
    let entry = entries.find(hash(key), |entry| entry.has(key));
    entry.value().published_word()
}

#[inline(never)]
fn insert(entries: &HandleSet<Entry>, heap: &Bump, key: [u64; 2], value: u32) -> u32 {
    if value == NIL {
        return NIL;
    }
    let fact = entry(entries, heap, key, value).value();
    match fact.published() {
        NIL => fact.publish(value),
        first => first,
    }
}

/// The instantiations of all targets: the type of each key, and the depth of
/// its evaluation (`Checker::end_instantiation`). As a `Table`, but with two
/// values. All threads find the same depth for a key.
#[derive(Default)]
pub struct Instantiations {
    /// Empty when `shared` is there.
    own: CacheKeyMap<(TypeId, u8)>,
    shared: StoreOnly<Shared<CacheHashKey, TypeId>>,
}

impl Instantiations {
    /// `Table::new`.
    #[must_use]
    pub fn new(shared: bool) -> Self {
        Self {
            own: CacheKeyMap::default(),
            shared: StoreOnly::new(shared, Shared::new),
        }
    }

    /// `Table::share`.
    #[must_use]
    pub fn share(&self) -> Self {
        Self {
            own: CacheKeyMap::default(),
            shared: self.shared.clone(),
        }
    }

    /// The type and the depth of `key` when no other thread has the table.
    #[inline(always)]
    #[must_use]
    pub fn get_own(&self, key: CacheHashKey) -> (TypeId, u8) {
        self.own.get(&key).copied().unwrap_or_default()
    }

    /// `Table::get_with_cost`.
    #[inline(always)]
    #[must_use]
    pub fn get(&self, key: CacheHashKey, read: impl FnOnce(CostId)) -> Option<(TypeId, u8)> {
        if let Some(&known) = self.own.get(&key) {
            return Some(known);
        }
        let shared = self.shared.get()?;
        let entry = find_entry(&shared.entries, key.words());
        let mut value = entry.value().published_word();
        if let Some(id) = CostId::of(value) {
            read(id);
            value = id.get().value;
        }
        (value != NIL).then(|| (TypeId::from_bits(value), entry.depth() as u8))
    }

    /// `Table::fact`.
    #[must_use]
    pub fn fact(&self, heap: &Bump, key: CacheHashKey, depth: u8) -> Option<Fact> {
        let shared = self.shared.get()?;
        let entry = entry(&shared.entries, heap, key.words(), NIL);
        if depth > 0 {
            // Before the value, so who finds that finds this.
            entry.set_depth(u32::from(depth));
        }
        Some(entry.value())
    }

    /// `Table::insert`.
    #[inline]
    #[must_use = "the key can have another value"]
    pub fn insert(&mut self, heap: &Bump, key: CacheHashKey, depth: u8, value: TypeId) -> TypeId {
        match self.fact(heap, key, depth) {
            Some(fact) if value.is_some() => TypeId::from_bits(fact.publish(value.to_bits())),
            Some(_) => value,
            None => {
                let old = self.own.insert(key, (value, depth));
                lazy::replaces(old.map_or(TypeId::NIL, |old| old.0), value);
                value
            }
        }
    }

    /// `Table::insert_own`.
    #[inline]
    pub fn insert_own(&mut self, key: CacheHashKey, depth: u8, value: TypeId) {
        if !self.shared.is_some() {
            self.own.insert(key, (value, depth));
        }
    }
}

#[inline(never)]
fn find_entry(entries: &HandleSet<Entry>, key: [u64; 2]) -> Entry {
    entries.find(hash(key), |entry| entry.has(key))
}

/// The entry of `key`. A new one gets `value`.
fn entry(entries: &HandleSet<Entry>, heap: &Bump, key: [u64; 2], value: u32) -> Entry {
    let make = || {
        let new = Entry::alloc(heap);
        new.set_first(key[0]);
        new.set_second(key[1]);
        new.value().init(value);
        new
    };
    entries.find_or_make(hash(key), |entry| entry.has(key), make)
}

// ── The table of a checker ────────────────────────────────────────────

/// The map of a checker that works alone.
pub trait Map: Default {
    type Key: Key;
    type Value: Word;
    fn find(&self, key: Self::Key) -> Option<Self::Value>;
    /// Also when the key has a value. Returns the value before.
    fn put(&mut self, key: Self::Key, value: Self::Value) -> Option<Self::Value>;
}

impl<K: Key + Eq + Hash, V: Word> Map for FxHashMap<K, V> {
    type Key = K;
    type Value = V;
    #[inline]
    fn find(&self, key: K) -> Option<V> {
        self.get(&key).copied()
    }
    #[inline]
    fn put(&mut self, key: K, value: V) -> Option<V> {
        self.insert(key, value)
    }
}

impl<K: Word, V: Word> Map for HMap<K, V> {
    type Key = K;
    type Value = V;
    #[inline]
    fn find(&self, key: K) -> Option<V> {
        self.get(key)
    }
    #[inline]
    fn put(&mut self, key: K, value: V) -> Option<V> {
        self.insert(key, value)
    }
}

impl<K: Key + FlatKey, V: Word + Default> Map for FlatMap<K, V> {
    type Key = K;
    type Value = V;
    #[inline]
    fn find(&self, key: K) -> Option<V> {
        self.get(&key).copied()
    }
    #[inline]
    fn put(&mut self, key: K, value: V) -> Option<V> {
        self.insert(key, value)
    }
}

/// A map from a key to a handle or to a number that is not 0. `M` is the map
/// of a checker that works alone.
pub struct Table<M: Map> {
    /// Empty when `shared` is there.
    own: M,
    shared: StoreOnly<Shared<M::Key, M::Value>>,
}

/// The table of a checker that works alone.
impl<M: Map> Default for Table<M> {
    fn default() -> Self {
        Self {
            own: M::default(),
            shared: StoreOnly::default(),
        }
    }
}

impl<M: Map> Table<M> {
    #[must_use]
    pub fn new(shared: bool) -> Self {
        Self {
            own: M::default(),
            shared: StoreOnly::new(shared, Shared::new),
        }
    }

    /// The table for another checker of the same store. It is empty when this
    /// checker has the table for itself.
    #[must_use]
    pub fn share(&self) -> Self {
        Self {
            own: M::default(),
            shared: self.shared.clone(),
        }
    }

    // PERF: a checker that works alone has one test more, and only for a key
    // that is not there.
    #[inline(always)]
    #[must_use]
    pub fn get(&self, key: M::Key) -> Option<M::Value> {
        if let Some(value) = self.own.find(key) {
            return Some(value);
        }
        self.shared.get()?.get(key)
    }

    /// `get`. When the value has a cost, `read` gets it.
    #[inline(always)]
    #[must_use]
    pub fn get_with_cost(&self, key: M::Key, read: impl FnOnce(CostId)) -> Option<M::Value> {
        if let Some(value) = self.own.find(key) {
            return Some(value);
        }
        self.shared.get()?.get_with_cost(key, read)
    }

    /// Gives `key` the value. Returns the value that it then has: in the
    /// table of a store the first one, else `value`.
    #[inline]
    #[cfg_attr(debug_assertions, track_caller)]
    #[must_use = "the key can have another value"]
    pub fn insert(&mut self, heap: &Bump, key: M::Key, value: M::Value) -> M::Value {
        if let Some(shared) = self.shared.get() {
            let first = shared.insert(heap, key, value);
            #[cfg(debug_assertions)]
            note_dropped(first, value);
            return first;
        }
        self.own.put(key, value);
        value
    }

    /// `insert` for a table that only this checker has. Returns the value
    /// before. Else nothing: the value is in with `fact`.
    #[inline]
    pub fn insert_own(&mut self, key: M::Key, value: M::Value) -> Option<M::Value> {
        if self.shared.is_some() {
            return None;
        }
        self.own.put(key, value)
    }

    /// Gives `key` the value also when it has another one. No other thread
    /// must see the table now.
    #[inline]
    pub fn put(&mut self, heap: &Bump, key: M::Key, value: M::Value) {
        match self.shared.get() {
            Some(shared) => shared.fact(heap, key).init(value.to_bits()),
            None => {
                self.own.put(key, value);
            }
        }
    }

    /// `put` of a fact that only this checker has. It counts for the memos
    /// (`goport_cell::lazy`).
    #[inline]
    pub fn put_lazy(&mut self, heap: &Bump, key: M::Key, value: M::Value) {
        if self.shared.is_some() {
            return self.put(heap, key, value);
        }
        let old = self.own.put(key, value);
        lazy::replaces(old.map_or(0, Word::to_bits), value.to_bits());
    }

    /// The place of the value of `key`, for `fact::commit`. `None`: only this
    /// checker has the table.
    #[must_use]
    pub fn fact(&self, heap: &Bump, key: M::Key) -> Option<Fact> {
        Some(self.shared.get()?.fact(heap, key))
    }

    /// True for the table of a store.
    #[must_use]
    pub fn is_shared(&self) -> bool {
        self.shared.is_some()
    }

    /// The one of a store.
    #[inline]
    #[must_use]
    pub fn shared(&self) -> Option<&Shared<M::Key, M::Value>> {
        self.shared.get()
    }

    /// The map of a checker that works alone. Empty in a store.
    #[must_use]
    pub fn own(&self) -> &M {
        &self.own
    }
}

// ── Ids ───────────────────────────────────────────────────────────────

/// The ids of the types, or of the signatures. A checker that works alone
/// numbers them 1, 2, 3 in the order in which it makes them, as in Go. The
/// checkers of a store take the numbers in blocks, so an id is of one object.
pub struct ObjectIds {
    /// The id of an object minus its number in this checker.
    offset: u32,
    /// The last number with this `offset`.
    last: u32,
    /// The ids that the checkers of a store took.
    taken: StoreOnly<Arc<AtomicU32>>,
    /// In a store: the first id of each block that the running job has used
    /// (`start_job`), in the order of the ids.
    blocks: Vec<u32>,
    /// The last id before the running job.
    before_job: u32,
}

/// How many ids a checker of a store takes at a time.
const ID_BLOCK: u32 = 1024;

impl ObjectIds {
    #[must_use]
    pub fn new(shared: bool) -> Self {
        Self {
            offset: 0,
            last: if shared { 0 } else { u32::MAX },
            taken: StoreOnly::new(shared, Arc::default),
            blocks: Vec::new(),
            before_job: 0,
        }
    }

    /// The ids for another checker of the same store.
    #[must_use]
    pub fn share(&self) -> Self {
        Self {
            taken: self.taken.clone(),
            ..Self::new(self.taken.is_some())
        }
    }

    /// The id of object `number` of this checker. The first one has number 1.
    /// The numbers only grow.
    #[inline]
    pub fn id(&mut self, number: u32) -> u32 {
        if number > self.last {
            self.take_block(number);
        }
        number.wrapping_add(self.offset)
    }

    #[cold]
    #[inline(never)]
    fn take_block(&mut self, number: u32) {
        // The heap is full long before all ids are used.
        let taken = self.taken.get().expect("the ids of a store");
        let first = taken.fetch_add(ID_BLOCK, Relaxed) + 1;
        self.offset = first.wrapping_sub(number);
        self.last = number + (ID_BLOCK - 1);
        self.blocks.push(first);
    }

    /// The check of a file begins. This checker has made `count` objects.
    pub fn start_job(&mut self, count: u32) {
        self.before_job = count.min(self.last).wrapping_add(self.offset);
        let done = self.blocks.len().saturating_sub(1);
        self.blocks.drain(..done);
    }

    /// The job of `other` is also the one of this checker, and comes first.
    pub fn join_job(&mut self, other: &ObjectIds) {
        self.before_job = other.before_job;
        self.blocks.extend_from_slice(&other.blocks);
        self.blocks.sort_unstable();
    }

    /// Is `id` older than `other`? `None` when they are of two blocks, so two
    /// checkers can have given them.
    #[must_use]
    pub fn is_before(id: u32, other: u32) -> Option<bool> {
        let block = |id: u32| (id - 1) / ID_BLOCK;
        (block(id) == block(other)).then_some(id < other)
    }

    /// Has this checker given `id` since the last `start_job`?
    #[must_use]
    pub fn is_of_job(&self, id: u32) -> bool {
        if id <= self.before_job || !self.taken.is_some() {
            return id > self.before_job;
        }
        // PERF: a job that reaches a limit of Go has thousands of blocks.
        let after = self.blocks.partition_point(|&first| first <= id);
        after > 0 && id - self.blocks[after - 1] < ID_BLOCK
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::checker::relater_p1::CacheKeyMap;
    use goport_cell::fact::{Write, commit};
    use std::sync::Barrier;

    pub const THREADS: u32 = 8;
    const KEYS: u32 = if cfg!(miri) { 40 } else { 3000 };

    /// Runs `work` in all threads at the same time. Their heaps live as long
    /// as the results.
    pub fn threads<R: Send>(work: impl Fn(u32, &Bump) -> R + Sync) -> Vec<(R, Bump)> {
        let start = Barrier::new(THREADS as usize);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..THREADS)
                .map(|thread| {
                    let (start, work) = (&start, &work);
                    scope.spawn(move || {
                        let heap = Bump::new();
                        start.wait();
                        (work(thread, &heap), heap)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        })
    }

    /// All threads ask for the same keys, and each makes a value of its own
    /// for a key that has none. They must get the same values, and the values
    /// of two keys must not mix.
    fn check<M: Map + Sync>(key: impl Fn(u32) -> M::Key + Sync) {
        let table = Table::<M>::new(true);
        let results = threads(|thread, heap| {
            let mut table = table.share();
            // Each second thread goes the other way.
            let at = |i| if thread % 2 == 0 { i } else { KEYS - 1 - i };
            let mut values: Vec<u32> = (0..KEYS)
                .map(|i| {
                    let own = M::Value::from_bits(at(i) + 1 + KEYS * thread);
                    let found = table.get(key(at(i)));
                    found.unwrap_or_else(|| table.insert(heap, key(at(i)), own))
                })
                .map(Word::to_bits)
                .collect();
            if thread % 2 != 0 {
                values.reverse();
            }
            values
        });
        let name = std::any::type_name::<M>();
        for (values, _) in &results {
            assert_eq!(*values, results[0].0, "{name}");
        }
        for (i, value) in (0..KEYS).zip(&results[0].0) {
            assert_eq!((value - 1) % KEYS, i, "{name}");
        }
        assert!(table.get(key(KEYS)).is_none(), "{name}");
    }

    #[test]
    fn threads_get_one_value_for_each_key() {
        // Two numbers of one key.
        let two = |i: u32| (i / 50 + 8, i % 50 + 8);
        let types = |i| {
            let (a, b) = two(i);
            (TypeId::of(a), TypeId::of(b))
        };
        let hash = |i: u32| {
            let mut key = KeyBuilder::default();
            key.write_uint32(i);
            key.hash()
        };
        check::<HMap<TypeId, List<TypeId>>>(|i| TypeId::of(i + 1));
        check::<FlatMap<Name, TypeId>>(|i| Name::from(format!("text {i}").as_str()));
        check::<FxHashMap<SymbolId, SymbolId>>(|i| SymbolId::of(i + 1));
        check::<FxHashMap<Node, TypeId>>(|i| Node::of(i + 1));
        check::<CacheKeyMap<TypeId>>(hash);
        check::<FxHashMap<NumberKey, TypeId>>(|i| {
            NumberKey::from(crate::jsnum::Number(f64::from(i)))
        });
        check::<FxHashMap<PseudoBigIntKey, TypeId>>(|i| PseudoBigIntKey {
            negative: i % 2 == 0,
            base10_value: Name::from((i / 2).to_string().as_str()),
        });
        check::<FxHashMap<EnumLiteralKey, TypeId>>(|i| {
            let (symbol, value) = (SymbolId::of(i / 4 + 1), Name::from("1"));
            EnumLiteralKey {
                enum_symbol: symbol,
                value: match i % 4 {
                    0 => LiteralValueKey::String(value),
                    1 => LiteralValueKey::Number(NumberKey(value.to_bits().into())),
                    2 => LiteralValueKey::PseudoBigInt(PseudoBigIntKey {
                        negative: false,
                        base10_value: value,
                    }),
                    _ => LiteralValueKey::Number(NumberKey::from(crate::jsnum::Number(f64::NAN))),
                },
            }
        });
        check::<FlatMap<CachedTypeKey, TypeId>>(|i| CachedTypeKey {
            kind: CachedTypeKind((i % 8) as _),
            type_id: TypeId::of(i / 8 + 1),
        });
        check::<FxHashMap<IterationTypesKey, List<TypeId>>>(|i| IterationTypesKey {
            use_: IterationUse((i % 8) as _),
            type_id: TypeId::of(i / 8 + 1),
        });
        check::<FlatMap<CachedSignatureKey, SignatureId>>(|i| {
            let (a, b) = two(i);
            CachedSignatureKey {
                sig: SignatureId::of(a),
                key: hash(b),
            }
        });
        check::<FxHashMap<FlowLoopKey, TypeId>>(|i| {
            let (a, b) = two(i);
            FlowLoopKey {
                flow_node: FlowNodeId::of(a),
                ref_key: hash(b),
            }
        });
        check::<FxHashMap<NarrowedTypeKey, TypeId>>(|i| {
            let (t, candidate) = types(i / 4);
            NarrowedTypeKey {
                t,
                candidate,
                assume_true: i % 2 == 0,
                check_derived: i % 4 < 2,
            }
        });
        check::<FxHashMap<AssignmentReducedKey, TypeId>>(|i| {
            let (id1, id2) = types(i);
            AssignmentReducedKey { id1, id2 }
        });
        check::<FxHashMap<ReverseMappedTypeKey, TypeId>>(|i| {
            let (source_id, target_id) = types(i / 3);
            ReverseMappedTypeKey {
                source_id,
                target_id,
                constraint_id: TypeId::of(i % 3 + 1),
            }
        });
        check::<FxHashMap<StringMappingKey, TypeId>>(|i| {
            let (s, t) = two(i);
            StringMappingKey {
                s: SymbolId::of(s),
                t: TypeId::of(t),
            }
        });
        check::<FxHashMap<SubstitutionTypeKey, TypeId>>(|i| {
            let (base_id, constraint_id) = types(i);
            SubstitutionTypeKey {
                base_id,
                constraint_id,
            }
        });
        check::<FxHashMap<PropertiesTypesKey, TypeId>>(|i| {
            let (type_id, include) = two(i / 2);
            PropertiesTypesKey {
                type_id: TypeId::of(type_id),
                include: TypeFlags(include),
                include_origin: i % 2 == 0,
            }
        });
        check::<FxHashMap<DiscriminatedContextualTypeKey, TypeId>>(|i| {
            let (node, t) = two(i);
            DiscriminatedContextualTypeKey {
                node_id: Node::of(node),
                type_id: TypeId::of(t),
            }
        });
        check::<FxHashMap<InstantiationExpressionKey, TypeId>>(|i| {
            let (node, t) = two(i);
            InstantiationExpressionKey {
                node_id: Node::of(node),
                type_id: TypeId::of(t),
            }
        });
        check::<FxHashMap<EnumRelationKey, RelationComparisonResult>>(|i| {
            let (source, target) = two(i);
            EnumRelationKey {
                source_id: SymbolId::of(source),
                target_id: SymbolId::of(target),
            }
        });
        check::<FxHashMap<UnionProperty, SymbolId>>(|i| {
            let (t, name) = types(i / 2);
            UnionProperty {
                t,
                name: Name::from(name.bits().to_string().as_str()),
                without_augment: i % 2 == 0,
            }
        });
        check::<FxHashMap<UnionOfUnionKey, TypeId>>(|i| {
            let (id1, id2) = types(i / 6);
            UnionOfUnionKey {
                id1,
                id2,
                r: UnionReduction((i % 3) as _),
                a: hash(i % 2),
            }
        });
    }

    /// Threads compute the same groups of facts, each with values of its own.
    /// All values of a group must come from one thread.
    #[test]
    fn a_group_goes_in_as_one() {
        let types = Shared::<CacheHashKey, TypeId>::new();
        let lists = Shared::<TypeId, List<TypeId>>::new();
        let hash = |i| CacheHashKey { hi: 1, lo: i };
        let results = threads(|thread, heap| {
            for i in 0..KEYS {
                let value = i * THREADS + thread + 1;
                let mut group: Vec<Write> = vec![
                    types.fact(heap, hash(i.into())).with(value),
                    lists.fact(heap, TypeId::of(i + 1)).with(value),
                    types
                        .fact(heap, hash(u64::from(i) << 32 | 1 << 31))
                        .with(value),
                ];
                commit(&mut group, || {});
                // Another thread can have done it, but not only a part.
                let t = types.get(hash(i.into())).unwrap().bits();
                assert_eq!(lists.get(TypeId::of(i + 1)).unwrap().to_bits(), t);
            }
        });
        for i in 0..KEYS {
            let t = types.get(hash(i.into())).unwrap().bits();
            assert_eq!((t - 1) / THREADS, i);
            let other = types.get(hash(u64::from(i) << 32 | 1 << 31)).unwrap();
            assert_eq!(other.bits(), t);
        }
        drop(results);
    }

    /// The table of a checker that works alone, as a Go map: the last value
    /// of a key counts. Another checker does not get it.
    #[test]
    fn a_checker_that_works_alone_has_a_map_of_its_own() {
        let heap = Bump::new();
        let mut table = Table::<FxHashMap<TypeId, TypeId>>::default();
        let t = TypeId::of;
        assert!(table.get(t(1)).is_none());
        assert_eq!(table.insert(&heap, t(1), t(2)), t(2));
        assert_eq!(table.insert(&heap, t(1), t(3)), t(3));
        assert_eq!(table.get(t(1)), Some(t(3)));
        assert!(table.fact(&heap, t(1)).is_none());
        assert!(table.share().get(t(1)).is_none());
    }

    #[test]
    fn an_id_is_of_one_object() {
        let mut alone = ObjectIds::new(false);
        assert_eq!([1, 2, 3000].map(|number| alone.id(number)), [1, 2, 3000]);
        let store = ObjectIds::new(true);
        let ids = threads(|_, _| {
            let mut ids = store.share();
            (1..=KEYS).map(|number| ids.id(number)).collect::<Vec<_>>()
        });
        let mut all: Vec<u32> = ids.into_iter().flat_map(|(ids, _)| ids).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len() as u32, KEYS * THREADS);
        assert_eq!(all[0], 1);
    }

    #[test]
    fn a_job_knows_its_ids() {
        for shared in [false, true] {
            let first = ObjectIds::new(shared);
            let (mut a, mut b) = (first.share(), first.share());
            let mut old = Vec::new();
            let mut count = 0;
            for job in [10, ID_BLOCK * 3, 1, 5] {
                a.start_job(count);
                let mut own = Vec::new();
                for _ in 0..job {
                    count += 1;
                    own.push(a.id(count));
                }
                let of_other = b.id(count);
                assert!(own.is_sorted());
                assert!(own.iter().all(|&id| a.is_of_job(id)));
                assert!(!old.iter().any(|&id| a.is_of_job(id)));
                assert!(!shared || !a.is_of_job(of_other));
                old.append(&mut own);
            }
        }
    }
}
