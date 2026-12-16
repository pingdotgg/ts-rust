//! PORT: perf. Not in Go. The hash maps of the hot caches of the checker: the
//! results of a `Relation`, `Checker::instantiations` and the other tables
//! that find a type by its content, `Checker::cached_types` and
//! `InferenceStack::top`. All maps of the type `FxHashMap` run one copy of the
//! table code, which does not know their types (`crates/vendor`), so a lookup
//! costs more there.
//!
//! - `FlatMap` is a table of hashbrown with its own copy of the code.
//! - `ClearMap` is for a cache that is emptied often.
//!
//! No code of the compiler iterates such a map, so its layout cannot change
//! any output.

use goport_cell::frees::{Frees, frees};
use goport_cell::lazy;
use goport_cell::list::Word;
use hashbrown::HashTable;
use hashbrown::hash_table::Entry;

/// A key of a `FlatMap`. The low bits of `flat_hash` pick the slot and the
/// high bits are its tag, so both must be well mixed.
pub trait FlatKey: Copy + Eq {
    fn flat_hash(&self) -> u64;
}

/// Mixes all bits of `x` into the low bits.
// The 64-bit golden ratio. The product has the bits of `x` in its high half.
#[inline]
#[must_use]
pub fn mix(x: u64) -> u64 {
    let x = x.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^ (x >> 32)
}

impl<A: Word + Eq, B: Word + Eq> FlatKey for (A, B) {
    #[inline]
    fn flat_hash(&self) -> u64 {
        mix(u64::from(self.0.to_bits()) << 32 | u64::from(self.1.to_bits()))
    }
}

/// A map of small keys and values.
// PERF: a search of hashbrown looks at a group of slots with one branch. With
// linear probing, a check had 7% more branch misses and 2% more cycles.
#[derive(Clone, Debug)]
pub struct FlatMap<K, V>(HashTable<(K, V)>);

impl<K, V> Default for FlatMap<K, V> {
    fn default() -> Self {
        Self(HashTable::new())
    }
}

impl<K: FlatKey, V: Copy + Default> FlatMap<K, V> {
    /// An empty map that holds `n` keys before it grows.
    #[must_use]
    pub fn with_capacity(n: usize) -> Self {
        Self(HashTable::with_capacity(n))
    }

    /// Makes room for `additional` more keys.
    pub fn reserve(&mut self, additional: usize) {
        self.0.reserve(additional, |slot| slot.0.flat_hash());
    }

    #[inline]
    #[must_use]
    pub fn get(&self, key: &K) -> Option<&V> {
        let slot = self.0.find(key.flat_hash(), |slot| slot.0 == *key)?;
        Some(&slot.1)
    }

    #[inline]
    #[must_use]
    pub fn contains(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    #[inline]
    fn entry(&mut self, key: K) -> Entry<'_, (K, V)> {
        let hash = key.flat_hash();
        self.0
            .entry(hash, |slot| slot.0 == key, |slot| slot.0.flat_hash())
    }

    /// Inserts or overwrites. Returns the old value.
    #[inline]
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        match self.entry(key) {
            Entry::Occupied(slot) => Some(std::mem::replace(&mut slot.into_mut().1, value)),
            Entry::Vacant(slot) => {
                slot.insert((key, value));
                None
            }
        }
    }

    /// Go `m[key]` to write to: an absent key gets `V::default()`.
    #[inline]
    pub fn at(&mut self, key: K) -> &mut V {
        let hash = key.flat_hash();
        // PERF: most keys are there. `entry` also looks for a free slot, which
        // cost 0.9% more instructions on Sentry (`Relation::templates`).
        let slot = match self.0.find_entry(hash, |slot| slot.0 == key) {
            Ok(slot) => slot,
            Err(absent) => {
                let new = (key, V::default());
                let table = absent.into_table();
                table.insert_unique(hash, new, |slot| slot.0.flat_hash())
            }
        };
        &mut slot.into_mut().1
    }

    /// Removes a key. Returns its value.
    #[inline]
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let slot = self.0.find_entry(key.flat_hash(), |slot| slot.0 == *key);
        Some(slot.ok()?.remove().0.1)
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The values in the order of the slots, only for tests.
    pub fn values(&self) -> impl Iterator<Item = V> + '_ {
        self.0.iter().map(|slot| slot.1)
    }

    /// Removes all keys and keeps the allocation.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The keys that the map can hold before it grows.
    #[inline]
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

impl<K: FlatKey, V: Copy + Default + PartialEq> lazy::Table for FlatMap<K, V> {
    type Key = K;
    type Value = V;

    #[inline]
    fn put(&mut self, key: K, value: V) -> bool {
        self.insert(key, value).is_some_and(|old| old != value)
    }

    fn take(&mut self, key: &K) -> bool {
        self.remove(key).is_some()
    }
}

/// Slot count of the first allocation of a `ClearMap`.
const MIN_SLOTS: usize = 8;

/// The most keys that `slots` slots of a `ClearMap` hold: 3/4.
// PERF: with 1/2, a check has 0.9% fewer branch misses, but it needs the same
// cycles and 0.3% more memory.
const fn max_used(slots: usize) -> usize {
    slots * 3 / 4
}

/// A map for a cache that is emptied often, with linear probing. Each slot
/// keeps the generation that wrote it, and a slot of another generation is
/// empty. So `clear` starts a new generation and writes no slot.
// PERF: a map keeps the slots of its largest use. On T3 server,
// `InferenceState::visited` had 454 slots for 5 keys on average. With a
// `FlatMap` for each `ClearMap`, a check needs 1.2% more instructions.
pub struct ClearMap<K, V> {
    /// Empty until the first insert; else a power of two.
    slots: Frees<Box<[ClearSlot<K, V>]>>,
    /// Keys of the current generation.
    used: usize,
    /// Never 0: new slots have generation 0, so they are empty.
    pub(crate) generation: u16,
}

#[derive(Clone, Copy, Default)]
struct ClearSlot<K, V> {
    key: K,
    value: V,
    generation: u16,
}

impl<K, V> Default for ClearMap<K, V> {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            used: 0,
            generation: 1,
        }
    }
}

impl<K: FlatKey + Default, V: Copy + Default> ClearMap<K, V> {
    /// The slot of `key`, or the empty slot where it goes. There is always an
    /// empty slot (`max_used`), so the search ends.
    #[inline(always)]
    fn slot(&self, key: &K) -> usize {
        let mask = self.slots.len() - 1;
        let mut i = key.flat_hash() as usize & mask;
        while self.slots[i].generation == self.generation && self.slots[i].key != *key {
            i = (i + 1) & mask;
        }
        i
    }

    #[inline]
    #[must_use]
    pub fn get(&self, key: &K) -> Option<V> {
        if self.used == 0 {
            return None;
        }
        let slot = &self.slots[self.slot(key)];
        (slot.generation == self.generation).then_some(slot.value)
    }

    /// Inserts or overwrites.
    #[inline]
    pub fn insert(&mut self, key: K, value: V) {
        if self.used >= max_used(self.slots.len()) {
            self.grow();
        }
        let i = self.slot(&key);
        self.used += usize::from(self.slots[i].generation != self.generation);
        self.slots[i] = ClearSlot {
            key,
            value,
            generation: self.generation,
        };
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.used
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    /// Removes all keys: the slots of the old generation become empty.
    #[inline]
    pub fn clear(&mut self) {
        if self.used == 0 {
            return;
        }
        self.used = 0;
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            // After 2^16 - 1 clears, old slots would match a generation again.
            self.slots.fill(ClearSlot::default());
            self.generation = 1;
        }
    }

    /// Doubles the slot count and puts back the keys of this generation.
    #[cold]
    fn grow(&mut self) {
        let len = (self.slots.len() * 2).max(MIN_SLOTS);
        let new = frees(vec![ClearSlot::default(); len].into_boxed_slice());
        let old = std::mem::replace(&mut self.slots, new);
        for slot in &*old {
            if slot.generation == self.generation {
                let i = self.slot(&slot.key);
                self.slots[i] = *slot;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    struct Key(u64);

    impl FlatKey for Key {
        // A weak hash on purpose, so keys collide and probe runs wrap.
        fn flat_hash(&self) -> u64 {
            self.0 % 5
        }
    }

    #[test]
    fn matches_hash_map() {
        let mut flat: FlatMap<Key, u32> = FlatMap::default();
        let mut std_map = std::collections::HashMap::new();
        for n in 0..2000u64 {
            let k = Key((n * 7919) % 613);
            let v = n as u32;
            assert_eq!(flat.insert(k, v), std_map.insert(k, v));
            assert_eq!(flat.len(), std_map.len());
            assert!(flat.len() <= flat.capacity() + 1);
        }
        for n in 0..700u64 {
            assert_eq!(flat.get(&Key(n)), std_map.get(&Key(n)));
        }
        assert!(flat.get(&Key(0)).is_some());
        flat.clear();
        assert_eq!(flat.len(), 0);
        assert_eq!(flat.get(&Key(0)), None);
        assert_eq!(flat.get(&Key(1)), None);
        assert_eq!(flat.insert(Key(1), 3), None);
        assert_eq!(flat.get(&Key(1)), Some(&3));
    }

    /// A key whose even values start probing in the last 5 slots and odd
    /// values in the first 5, so runs wrap the table end and mix with keys
    /// that start at 0.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    struct WrapKey(u64);

    impl FlatKey for WrapKey {
        fn flat_hash(&self) -> u64 {
            if self.0 % 2 == 0 {
                !(self.0 % 5)
            } else {
                self.0 % 5
            }
        }
    }

    #[test]
    fn remove_matches_hash_map() {
        let mut flat: FlatMap<WrapKey, u32> = FlatMap::default();
        let mut std_map = std::collections::HashMap::new();
        assert_eq!(flat.remove(&WrapKey(3)), None);
        let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
        for n in 0..20_000u32 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            // Few keys (0 among them), so removes often hit.
            let k = WrapKey((rng >> 8) % 41);
            if rng % 3 == 0 {
                assert_eq!(flat.remove(&k), std_map.remove(&k));
            } else {
                assert_eq!(flat.insert(k, n), std_map.insert(k, n));
            }
            assert_eq!(flat.len(), std_map.len());
            for m in 0..41 {
                assert_eq!(flat.get(&WrapKey(m)), std_map.get(&WrapKey(m)));
            }
        }
        let keys: Vec<WrapKey> = std_map.keys().copied().collect();
        for k in keys {
            assert_eq!(flat.remove(&k), std_map.remove(&k));
        }
        assert_eq!(flat.len(), 0);
        assert_eq!(flat.values().count(), 0);
    }

    #[test]
    fn with_capacity_and_reserve() {
        for n in 0..300 {
            let mut flat = FlatMap::<Key, u32>::with_capacity(n);
            let cap = flat.capacity();
            assert!(cap >= n);
            for key in 0..n as u64 {
                flat.insert(Key(key), 0);
            }
            assert_eq!(flat.capacity(), cap);
        }
        let mut flat: FlatMap<Key, u32> = FlatMap::default();
        for n in 1..20u64 {
            flat.insert(Key(n), n as u32);
        }
        flat.reserve(1000);
        let cap = flat.capacity();
        assert!(cap >= 1019);
        for n in 20..1020u64 {
            flat.insert(Key(n), n as u32);
        }
        assert_eq!(flat.capacity(), cap);
        for n in 1..1020u64 {
            assert_eq!(flat.get(&Key(n)), Some(&(n as u32)));
        }
    }
}
