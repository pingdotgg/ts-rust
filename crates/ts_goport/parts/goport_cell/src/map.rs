//! Hash maps with one machine code copy for all key and value types.
//!
//! The compiler keys its caches by handles and other `u32` values. A
//! `HashMap<K, V>` makes its own copy of the probe, insert, grow and drop
//! code for each `K` and `V`. Here `Map32`, `Map64` and `HashIndex` hold the
//! code once, and the typed wrappers (`HMap`, `HSet`, `PairMap`) only convert
//! their arguments.
//!
//! All tables are power-of-two arrays with linear probing and at most 3/4
//! load. A removed entry is filled by the entries after it, so there are no
//! tombstones.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::list::Word;
use std::marker::PhantomData;

/// Multiplies the key bits into the high bits, which pick the slot.
#[inline(always)]
fn mix(key: u64) -> u64 {
    // The 64-bit golden ratio. A key with only low bits set still spreads
    // over the high half of the product.
    key.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// The hash of a list of words, for `HashIndex` keys.
#[must_use]
pub fn hash_words(words: impl IntoIterator<Item = u32>) -> u32 {
    let mut h = 0u64;
    for w in words {
        h = (h.rotate_left(5) ^ u64::from(w)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    (h >> 32) as u32
}

const FIRST_LEN: usize = 8;

/// `n` empty slots of a new table.
// PERF: writes each page once. A page that is first read gets the zero page of
// the kernel. Its first write then makes a copy and interrupts every core that
// runs the process.
fn zeros<T: Clone + Default>(n: usize) -> Vec<T> {
    let mut slots = vec![T::default(); n];
    for slot in std::hint::black_box(&mut slots)
        .iter_mut()
        .step_by(4096 / size_of::<T>())
    {
        *slot = T::default();
    }
    slots
}

// ── Map32 ─────────────────────────────────────────────────────────────

/// `u32` to `u32`. Key 0 is never in the map. An absent key reads as 0.
#[derive(Clone, Default)]
pub struct Map32 {
    /// `key << 32 | value`. 0 is an empty slot. Empty or a power of two.
    slots: Vec<u64>,
    len: u32,
}

impl Map32 {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The first slot of `key`. The table is not empty.
    #[inline(always)]
    fn home(&self, key: u32) -> usize {
        (mix(u64::from(key)) >> 32) as usize & (self.slots.len() - 1)
    }

    /// The slot of `key`, or the empty slot where it goes.
    #[inline(always)]
    fn slot(&self, key: u32) -> usize {
        let mask = self.slots.len() - 1;
        let mut i = self.home(key);
        loop {
            let s = self.slots[i];
            if s == 0 || (s >> 32) as u32 == key {
                return i;
            }
            i = (i + 1) & mask;
        }
    }

    /// The value of `key`, or `None`.
    #[inline]
    #[must_use]
    pub fn find(&self, key: u32) -> Option<u32> {
        if self.len == 0 {
            return None;
        }
        let s = self.slots[self.slot(key)];
        (s != 0).then_some(s as u32)
    }

    /// Sets the value of `key`. Returns the value it had.
    ///
    /// # Panics
    ///
    /// When `key` is 0.
    #[inline(never)]
    pub fn insert(&mut self, key: u32, value: u32) -> Option<u32> {
        assert!(key != 0, "a map key is nil");
        if (self.len as usize + 1) * 4 > self.slots.len() * 3 {
            self.grow();
        }
        let i = self.slot(key);
        let old = std::mem::replace(&mut self.slots[i], u64::from(key) << 32 | u64::from(value));
        if old == 0 {
            self.len += 1;
            return None;
        }
        Some(old as u32)
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let n = (self.slots.len() * 2).max(FIRST_LEN);
        let old = std::mem::replace(&mut self.slots, zeros(n));
        for &s in &old {
            if s != 0 {
                let i = self.slot((s >> 32) as u32);
                self.slots[i] = s;
            }
        }
    }

    /// Takes `key` out. Returns the value it had.
    #[inline(never)]
    pub fn remove(&mut self, key: u32) -> Option<u32> {
        if self.len == 0 {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut hole = self.slot(key);
        let removed = self.slots[hole];
        if removed == 0 {
            return None;
        }
        self.len -= 1;
        // Move back each later entry of the run whose home is not after the
        // hole.
        let mut i = hole;
        loop {
            i = (i + 1) & mask;
            let s = self.slots[i];
            if s == 0 {
                break;
            }
            let first = self.home((s >> 32) as u32);
            if (i.wrapping_sub(first) & mask) >= (i.wrapping_sub(hole) & mask) {
                self.slots[hole] = s;
                hole = i;
            }
        }
        self.slots[hole] = 0;
        Some(removed as u32)
    }

    /// Empties the map and keeps its room.
    pub fn clear(&mut self) {
        if self.len != 0 {
            self.slots.fill(0);
            self.len = 0;
        }
    }

    /// The entries in slot order. The order is the same on every run for the
    /// same inserts, but it is not the insert order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.slots
            .iter()
            .filter(|&&s| s != 0)
            .map(|&s| ((s >> 32) as u32, s as u32))
    }
}

// ── Map64 ─────────────────────────────────────────────────────────────

/// `u64` to `u32`, for keys of two handles. Key 0 is never in the map.
#[derive(Clone, Default)]
pub struct Map64 {
    /// Empty (0) or the key. Empty or a power of two long.
    keys: Vec<u64>,
    values: Vec<u32>,
    len: u32,
}

impl Map64 {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            keys: Vec::new(),
            values: Vec::new(),
            len: 0,
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    fn slot(&self, key: u64) -> usize {
        let mask = self.keys.len() - 1;
        let h = mix(key);
        let mut i = ((h ^ (h >> 29)) >> 32) as usize & mask;
        loop {
            let k = self.keys[i];
            if k == 0 || k == key {
                return i;
            }
            i = (i + 1) & mask;
        }
    }

    #[inline]
    #[must_use]
    pub fn find(&self, key: u64) -> Option<u32> {
        if self.len == 0 {
            return None;
        }
        let i = self.slot(key);
        (self.keys[i] != 0).then(|| self.values[i])
    }

    /// Sets the value of `key`. Returns the value it had.
    ///
    /// # Panics
    ///
    /// When `key` is 0.
    #[inline(never)]
    pub fn insert(&mut self, key: u64, value: u32) -> Option<u32> {
        assert!(key != 0, "a map key is nil");
        if (self.len as usize + 1) * 4 > self.keys.len() * 3 {
            self.grow();
        }
        let i = self.slot(key);
        let old = std::mem::replace(&mut self.values[i], value);
        if self.keys[i] == 0 {
            self.keys[i] = key;
            self.len += 1;
            return None;
        }
        Some(old)
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let n = (self.keys.len() * 2).max(FIRST_LEN);
        let keys = std::mem::replace(&mut self.keys, zeros(n));
        let values = std::mem::replace(&mut self.values, zeros(n));
        for (&key, &value) in keys.iter().zip(&values) {
            if key != 0 {
                let i = self.slot(key);
                self.keys[i] = key;
                self.values[i] = value;
            }
        }
    }

    pub fn clear(&mut self) {
        if self.len != 0 {
            self.keys.fill(0);
            self.len = 0;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (u64, u32)> + '_ {
        self.keys
            .iter()
            .zip(&self.values)
            .filter(|&(&k, _)| k != 0)
            .map(|(&k, &v)| (k, v))
    }
}

// ── HashIndex ─────────────────────────────────────────────────────────

/// Finds objects by their content: a set of handles with the hash of each
/// one's key. The key itself stays in the object, so it is not stored twice.
/// This is how unions, intersections, tuples and instantiations are interned.
#[derive(Clone, Default)]
pub struct HashIndex {
    /// `hash << 32 | handle`. 0 is an empty slot.
    slots: Vec<u64>,
    len: u32,
}

impl HashIndex {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    fn home(&self, hash: u32) -> usize {
        (mix(u64::from(hash)) >> 32) as usize & (self.slots.len() - 1)
    }

    /// The handle with hash `hash` for which `same` is true, or 0.
    // PERF: `same` runs only for a full 32-bit hash match, so it nearly
    // always runs once. The loop is small, so it is inlined with it.
    #[inline]
    #[must_use]
    pub fn find(&self, hash: u32, mut same: impl FnMut(u32) -> bool) -> u32 {
        if self.len == 0 {
            return 0;
        }
        let mask = self.slots.len() - 1;
        let mut i = self.home(hash);
        loop {
            let s = self.slots[i];
            if s == 0 {
                return 0;
            }
            if (s >> 32) as u32 == hash && same(s as u32) {
                return s as u32;
            }
            i = (i + 1) & mask;
        }
    }

    /// Adds `handle`. `find` did not find it.
    ///
    /// # Panics
    ///
    /// When `handle` is 0.
    #[inline(never)]
    pub fn add(&mut self, hash: u32, handle: u32) {
        assert!(handle != 0, "an index entry is nil");
        if (self.len as usize + 1) * 4 > self.slots.len() * 3 {
            let n = (self.slots.len() * 2).max(FIRST_LEN);
            let old = std::mem::replace(&mut self.slots, zeros(n));
            for &s in &old {
                if s != 0 {
                    self.put(s);
                }
            }
        }
        self.put(u64::from(hash) << 32 | u64::from(handle));
        self.len += 1;
    }

    /// Adds `handle`, in the place of the one for which `same` is true.
    ///
    /// # Panics
    ///
    /// When `handle` is 0.
    pub fn set(&mut self, hash: u32, handle: u32, same: impl FnMut(u32) -> bool) {
        let old = self.find(hash, same);
        if old == 0 {
            return self.add(hash, handle);
        }
        assert!(handle != 0, "an index entry is nil");
        let entry = |handle| u64::from(hash) << 32 | u64::from(handle);
        let mask = self.slots.len() - 1;
        let mut i = self.home(hash);
        while self.slots[i] != entry(old) {
            i = (i + 1) & mask;
        }
        self.slots[i] = entry(handle);
    }

    fn put(&mut self, entry: u64) {
        let mask = self.slots.len() - 1;
        let mut i = self.home((entry >> 32) as u32);
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = entry;
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.slots.iter().filter(|&&s| s != 0).map(|&s| s as u32)
    }
}

// ── Typed wrappers ────────────────────────────────────────────────────

/// Go `map[K]V` for a `K` and a `V` of 4 bytes. A nil key is not allowed.
pub struct HMap<K, V> {
    map: Map32,
    types: PhantomData<fn() -> (K, V)>,
}

impl<K, V> Default for HMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K, V> Clone for HMap<K, V> {
    fn clone(&self) -> Self {
        Self {
            map: self.map.clone(),
            types: PhantomData,
        }
    }
}

impl<K, V> HMap<K, V> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            map: Map32::new(),
            types: PhantomData,
        }
    }
    #[inline(always)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }
    #[inline(always)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

impl<K: Word, V: Word> HMap<K, V> {
    #[inline(always)]
    #[must_use]
    pub fn get(&self, key: K) -> Option<V> {
        self.map.find(key.to_bits()).map(V::from_bits)
    }
    /// Go `m[key]`: the value, or the zero value.
    #[inline(always)]
    #[must_use]
    pub fn at(&self, key: K) -> V {
        V::from_bits(self.map.find(key.to_bits()).unwrap_or(0))
    }
    #[inline(always)]
    #[must_use]
    pub fn contains(&self, key: K) -> bool {
        self.map.find(key.to_bits()).is_some()
    }
    #[inline(always)]
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.map
            .insert(key.to_bits(), value.to_bits())
            .map(V::from_bits)
    }
    #[inline(always)]
    pub fn remove(&mut self, key: K) -> Option<V> {
        self.map.remove(key.to_bits()).map(V::from_bits)
    }
    pub fn iter(&self) -> impl Iterator<Item = (K, V)> + '_ {
        self.map
            .iter()
            .map(|(k, v)| (K::from_bits(k), V::from_bits(v)))
    }
}

/// Go `map[K]struct{}` for a `K` of 4 bytes. A nil key is not allowed.
#[derive(Clone)]
pub struct HSet<K> {
    map: HMap<K, u32>,
}

impl<K> Default for HSet<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> HSet<K> {
    #[must_use]
    pub const fn new() -> Self {
        Self { map: HMap::new() }
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

impl<K: Word> HSet<K> {
    #[inline(always)]
    #[must_use]
    pub fn contains(&self, key: K) -> bool {
        self.map.contains(key)
    }
    /// True when `key` was not in the set.
    #[inline(always)]
    pub fn insert(&mut self, key: K) -> bool {
        self.map.insert(key, 0).is_none()
    }
    /// True when `key` was in the set.
    #[inline(always)]
    pub fn remove(&mut self, key: K) -> bool {
        self.map.remove(key).is_some()
    }
    pub fn iter(&self) -> impl Iterator<Item = K> + '_ {
        self.map.iter().map(|(k, _)| k)
    }
}

/// Go `map[struct{A; B}]V` for parts of 4 bytes, not both nil.
pub struct PairMap<A, B, V> {
    map: Map64,
    #[allow(clippy::type_complexity)]
    types: PhantomData<fn() -> (A, B, V)>,
}

impl<A, B, V> Default for PairMap<A, B, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A, B, V> PairMap<A, B, V> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            map: Map64::new(),
            types: PhantomData,
        }
    }
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

impl<A: Word, B: Word, V: Word> PairMap<A, B, V> {
    #[inline(always)]
    fn key(a: A, b: B) -> u64 {
        u64::from(a.to_bits()) << 32 | u64::from(b.to_bits())
    }
    #[inline(always)]
    #[must_use]
    pub fn get(&self, a: A, b: B) -> Option<V> {
        self.map.find(Self::key(a, b)).map(V::from_bits)
    }
    #[inline(always)]
    pub fn insert(&mut self, a: A, b: B, value: V) -> Option<V> {
        self.map
            .insert(Self::key(a, b), value.to_bits())
            .map(V::from_bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Random inserts, removes and reads give what std's `HashMap` gives.
    #[test]
    fn maps_match_std() {
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for range in [7u32, 300, 1 << 20] {
            let mut a = HMap::<u32, u32>::new();
            let mut b = Map64::new();
            let mut std32 = HashMap::new();
            let mut std64 = HashMap::new();
            for _ in 0..if cfg!(miri) { 500 } else { 100_000 } {
                let r = next();
                let key = (r >> 40) as u32 % range + 1;
                let wide = u64::from(key) << 32 | (r & 3);
                let value = r as u32;
                if r % 5 == 0 {
                    assert_eq!(a.remove(key), std32.remove(&key));
                } else {
                    assert_eq!(a.insert(key, value), std32.insert(key, value));
                    assert_eq!(b.insert(wide, value), std64.insert(wide, value));
                }
                let probe = (next() >> 40) as u32 % range + 1;
                assert_eq!(a.get(probe), std32.get(&probe).copied());
                assert_eq!(
                    b.find(u64::from(probe) << 32),
                    std64.get(&(u64::from(probe) << 32)).copied()
                );
            }
            assert_eq!(a.len(), std32.len());
            assert_eq!(a.iter().collect::<HashMap<_, _>>(), std32);
            assert_eq!(b.iter().collect::<HashMap<_, _>>(), std64);
        }
    }

    #[test]
    fn index_finds_by_content() {
        let texts: Vec<String> = (0..5000).map(|i| format!("t{}", i / 2)).collect();
        let mut index = HashIndex::new();
        let hash = |s: &str| hash_words(s.bytes().map(u32::from)) & 0xff;
        for (i, t) in texts.iter().enumerate() {
            if index.find(hash(t), |h| texts[h as usize - 1] == *t) == 0 {
                index.add(hash(t), i as u32 + 1);
            }
        }
        assert_eq!(index.len(), 2500);
        assert_eq!(
            index.find(hash("t7"), |h| texts[h as usize - 1] == "t7"),
            15
        );
        assert_eq!(index.find(hash("x"), |h| texts[h as usize - 1] == "x"), 0);
        index.set(hash("t7"), 16, |h| texts[h as usize - 1] == "t7");
        assert_eq!(index.len(), 2500);
        assert_eq!(
            index.find(hash("t7"), |h| texts[h as usize - 1] == "t7"),
            16
        );
    }
}
