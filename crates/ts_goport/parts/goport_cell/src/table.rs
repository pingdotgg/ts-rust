//! `NameMap`: a map from names to handles that lives in the object heap.
//! This is Go `ast.SymbolTable`: a symbol holds the 4-byte handle of its
//! members, and a lookup of a name in a small table reads one cache line.
//!
//! A map that grows leaves its old blocks to the next map that grows
//! (`Bump::block`): keep the handle of the map, not of its entries.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::atom::Atom;
use crate::heap::{Bump, NIL, check_len, raw, units};
use crate::list::{Column, Scalar, Word, debug_handle, scalar};
use std::marker::PhantomData;

/// Go `ast.SymbolMap`: names and values of 4 bytes, in insert order. 4 bytes,
/// `Copy`: a copy is the same map. `NIL` is Go's nil map: it reads as empty,
/// and an insert panics. No value is nil.
#[repr(transparent)]
pub struct NameMap<V>(u32, PhantomData<fn() -> V>);

// The object: the entries in use, the room for entries, the entries (pairs
// of name and value, `ENTRY` units each) and the index.
const LEN: usize = 0;
const CAP: usize = 4;
const ENTRIES: usize = 8;
/// In a map with room for more than `SCAN` entries: a table of entry numbers
/// from 1 on, or 0 (`index_mask`, `number_at`).
const INDEX: usize = 12;
/// In a map with less room, at the place of the index: the `bit` of each name.
const BITS: usize = INDEX;
/// The size of the object. Zeros are an empty map (`fill`).
pub const BYTES: usize = 16;
/// The value of an entry.
const VALUE: usize = 4;
/// The handle units of an entry: 1 on a 64-bit target. On a 32-bit target a
/// handle counts bytes.
const ENTRY: u32 = units(8);

/// A map with room for this many entries or fewer has no index: a lookup
/// compares each name.
const SCAN: u32 = 8;

impl<V> Clone for NameMap<V> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for NameMap<V> {}
impl<V> Default for NameMap<V> {
    #[inline(always)]
    fn default() -> Self {
        Self::NIL
    }
}
impl<V> PartialEq for NameMap<V> {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<V> Eq for NameMap<V> {}
impl<V> std::fmt::Debug for NameMap<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        debug_handle("NameMap", self.0, f)
    }
}
impl<V: 'static> Word for NameMap<V> {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self.0
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        Self(bits, PhantomData)
    }
}
scalar! { NameMap<V>: u32 [V], false, |map| map.0, |bits| Self(bits, PhantomData) }

impl<V> NameMap<V> {
    pub const NIL: Self = Self(NIL, PhantomData);

    /// An empty map that is not nil, with room for `room` entries.
    #[must_use]
    pub fn new(heap: &Bump, room: usize) -> Self {
        let map = heap.alloc_bytes(BYTES);
        if room > 0 {
            check_len(room, 8);
            grow(map, heap, room as u32);
        }
        Self(map, PhantomData)
    }

    #[inline(always)]
    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0 == NIL
    }
    #[inline(always)]
    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0 != NIL
    }
    /// The identity of the map.
    #[inline(always)]
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The number of entries.
    #[inline(always)]
    #[must_use]
    pub fn len(self) -> usize {
        raw::load32(self.0, LEN) as usize
    }
    #[inline(always)]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
}

impl<V: Word> NameMap<V> {
    /// Go `m[name]`: the value, or nil.
    #[inline]
    #[must_use]
    pub fn get(self, name: Atom) -> V {
        // A nil entry has a nil value.
        V::from_bits(raw::load32(find(self.0, name), VALUE))
    }

    /// `get(name)` for a caller that looks up the names of one map in another
    /// map, one after the other. `next` starts at 0: the place after the last
    /// hit. Two maps of one shape have each next name there (`get_at`).
    #[inline]
    #[must_use]
    pub fn get_in_order(self, name: Atom, next: &mut u32) -> V {
        let entry = find(self.0, name);
        if entry != NIL {
            *next = (entry - raw::load32(self.0, ENTRIES)) / ENTRY + 1;
        }
        V::from_bits(raw::load32(entry, VALUE))
    }

    /// The value of entry `i` when it has this name, else nil.
    #[inline(always)]
    #[must_use]
    pub fn get_at(self, i: u32, name: Atom) -> V {
        let entry = raw::load32(self.0, ENTRIES) + i * ENTRY;
        if i >= raw::load32(self.0, LEN) || raw::load32(entry, 0) != name.bits() {
            return V::from_bits(NIL);
        }
        V::from_bits(raw::load32(entry, VALUE))
    }

    /// True when the map has few entries and none can have this name.
    #[inline(always)]
    #[must_use]
    pub fn lacks(self, name: Atom) -> bool {
        lacks(self.0, name)
    }

    #[inline]
    #[must_use]
    pub fn contains(self, name: Atom) -> bool {
        raw::load32(find(self.0, name), VALUE) != NIL
    }

    /// Puts `n` entries, each with another name, into a new map. It takes
    /// only the memory of these entries, so the next `set` of a new name
    /// copies them. The map can be the first `BYTES` of a larger object.
    ///
    /// # Panics
    ///
    /// When the map is not new.
    pub fn fill(self, heap: &Bump, n: usize, mut entry: impl FnMut(usize) -> (Atom, V)) {
        let map = self.0;
        assert!(raw::load64(map, LEN) == 0, "the map is not new");
        check_len(n, 8);
        let entries = heap.alloc_bytes(n * 8);
        for i in 0..n {
            let (name, value) = entry(i);
            raw::store32(entries, i * 8, name.bits());
            raw::store32(entries, i * 8 + 4, value.to_bits());
        }
        raw::store32(map, LEN, n as u32);
        raw::store32(map, ENTRIES, entries);
        make_index(map, heap, n as u32);
    }

    /// The place of `name` in insert order, for `entry_at`.
    #[inline]
    #[must_use]
    pub fn position(self, name: Atom) -> Option<usize> {
        let entry = find(self.0, name);
        (entry != NIL).then(|| ((entry - raw::load32(self.0, ENTRIES)) / ENTRY) as usize)
    }

    /// The entry that was inserted as number `i`, from 0. Only debug builds
    /// check `i`.
    #[inline]
    #[must_use]
    pub fn entry_at(self, i: usize) -> (Atom, V) {
        debug_assert!(i < self.len(), "no entry {i} in a map of {}", self.len());
        entry_at(self.0, i)
    }

    /// The values in insert order, only until the next `set` of a new name.
    #[inline(always)]
    #[must_use]
    pub fn column(self) -> Column<V> {
        Column::new(raw::load32(self.0, ENTRIES), VALUE, 8, self.len())
    }

    /// Go `m[name] = value`.
    #[inline]
    pub fn set(self, heap: &Bump, name: Atom, value: V) {
        set(self.0, heap, name, value.to_bits());
    }

    /// `set` for a name that the map does not have.
    // PERF: `set` searches the name again after the `get` of the caller.
    pub fn add(self, heap: &Bump, name: Atom, value: V) {
        debug_assert!(!self.contains(name), "the map has {name:?}");
        add(self.0, heap, name, value.to_bits());
    }

    /// Go `m.Delete(name)`: the entries after it move up.
    // PERF: this moves and indexes the entries of the map. It is for a few
    // names of small maps.
    pub fn remove(self, name: Atom) {
        let entry = find(self.0, name);
        if entry != NIL {
            remove(self.0, entry);
        }
    }

    /// Go `clear(m)`. The next map that grows takes the memory of the entries,
    /// so this also ends a temporary map: its owner frees nothing by itself.
    pub fn clear(self, heap: &Bump) {
        if self.is_some() {
            leave(self.0, heap);
            for field in [LEN, CAP, ENTRIES, INDEX] {
                raw::store32(self.0, field, 0);
            }
        }
    }

    /// The entries in insert order.
    #[inline]
    #[must_use]
    pub fn iter(self) -> NameMapIter<V> {
        NameMapIter {
            map: self.0,
            next: 0,
            end: self.len(),
            value: PhantomData,
        }
    }

    #[inline]
    pub fn values(self) -> impl Iterator<Item = V> + Clone {
        self.iter().map(|(_, value)| value)
    }

    /// Go `m.Clone()`.
    #[must_use]
    pub fn copy(self, heap: &Bump) -> Self {
        if self.is_nil() {
            return self;
        }
        let map = Self::new(heap, self.len());
        for (name, value) in self {
            map.set(heap, name, value);
        }
        map
    }
}

/// The entries of a `NameMap`, in insert order. Entries that are added while
/// it runs are not seen.
pub struct NameMapIter<V> {
    map: u32,
    next: usize,
    end: usize,
    value: PhantomData<fn() -> V>,
}

impl<V> Clone for NameMapIter<V> {
    fn clone(&self) -> Self {
        Self { ..*self }
    }
}

impl<V: Word> Iterator for NameMapIter<V> {
    type Item = (Atom, V);
    #[inline]
    fn next(&mut self) -> Option<(Atom, V)> {
        if self.next == self.end {
            return None;
        }
        let i = self.next;
        self.next += 1;
        // The map can grow while this runs.
        Some(entry_at(self.map, i))
    }
}

impl<V: Word> IntoIterator for NameMap<V> {
    type Item = (Atom, V);
    type IntoIter = NameMapIter<V>;
    #[inline]
    fn into_iter(self) -> NameMapIter<V> {
        self.iter()
    }
}

#[inline(always)]
fn entry_at<V: Word>(map: u32, i: usize) -> (Atom, V) {
    let entries = raw::load32(map, ENTRIES);
    let value = raw::load32(entries, i * 8 + VALUE);
    debug_assert!(value != NIL, "entry {i} has no value");
    (Atom::of(raw::load32(entries, i * 8)), V::from_bits(value))
}

// One copy for all value types.

#[inline(always)]
fn hash(name: Atom) -> u32 {
    // The handles of names are 2 or more units apart, and close handles are
    // common in one map: the multiply spreads them over the high bits.
    name.bits().wrapping_mul(0x9E37_79B1)
}

#[inline(always)]
fn first_slot(name: Atom) -> u32 {
    hash(name) >> 7
}

/// The bit of a name in `BITS`.
#[inline(always)]
fn bit(name: Atom) -> u32 {
    1 << (hash(name) >> 27)
}

#[inline(always)]
fn lacks(map: u32, name: Atom) -> bool {
    raw::load32(map, CAP) <= SCAN && raw::load32(map, BITS) & bit(name) == 0
}

/// The entry with this name, or nil.
// PERF: most lookups are for a name that the map does not have, and most maps
// are small. The bits of the names answer those without a call.
#[inline(always)]
fn find(map: u32, name: Atom) -> u32 {
    if lacks(map, name) {
        return NIL;
    }
    find_entry(map, name)
}

/// The number of slots of the index, less one, in a map with this room.
#[inline(always)]
fn index_mask(cap: u32) -> u32 {
    cap.next_power_of_two() * 2 - 1
}

/// The size of the index of a map with this room, for `Bump::block`.
fn index_size(cap: u32) -> u32 {
    let slot = if cap < 256 { 1 } else { 4 };
    ((index_mask(cap) + 1) * slot / 8).trailing_zeros()
}

/// The number in a slot of the index of a map with this room: a byte when
/// each number fits, else 4 bytes.
// PERF: almost all maps have fewer than 256 entries, and the index is then
// smaller than the entries.
#[inline(always)]
fn number_at(index: u32, cap: u32, slot: u32) -> u32 {
    let slot = (slot & index_mask(cap)) as usize;
    if cap < 256 {
        raw::load8(index, slot).into()
    } else {
        raw::load32(index, slot * 4)
    }
}

#[inline(never)]
fn find_entry(map: u32, name: Atom) -> u32 {
    let entries = raw::load32(map, ENTRIES);
    let cap = raw::load32(map, CAP);
    if cap <= SCAN {
        let end = entries + raw::load32(map, LEN) * ENTRY;
        let mut entry = entries;
        while entry < end {
            if raw::load32(entry, 0) == name.bits() {
                return entry;
            }
            entry += ENTRY;
        }
        return NIL;
    }
    let index = raw::load32(map, INDEX);
    let mut slot = first_slot(name);
    loop {
        let i = number_at(index, cap, slot);
        if i == 0 {
            return NIL;
        }
        let entry = entries + (i - 1) * ENTRY;
        if raw::load32(entry, 0) == name.bits() {
            return entry;
        }
        slot += 1;
    }
}

#[inline(never)]
fn set(map: u32, heap: &Bump, name: Atom, value: u32) {
    debug_assert!(value != NIL, "a nil value for {name:?}");
    let entry = find(map, name);
    if entry == NIL {
        add(map, heap, name, value);
    } else {
        raw::store32(entry, VALUE, value);
    }
}

fn add(map: u32, heap: &Bump, name: Atom, value: u32) {
    debug_assert!(value != NIL, "a nil value for {name:?}");
    assert!(map != NIL, "assignment to entry in nil map");
    let len = raw::load32(map, LEN);
    if len == raw::load32(map, CAP) {
        grow(map, heap, len + 1);
    }
    let entry = raw::load32(map, ENTRIES) + len * ENTRY;
    raw::store32(entry, 0, name.bits());
    raw::store32(entry, VALUE, value);
    let cap = raw::load32(map, CAP);
    if cap <= SCAN {
        raw::store32(map, BITS, raw::load32(map, BITS) | bit(name));
    } else {
        put(raw::load32(map, INDEX), cap, name, len + 1);
    }
    raw::store32(map, LEN, len + 1);
}

#[cold]
#[inline(never)]
fn remove(map: u32, entry: u32) {
    let entries = raw::load32(map, ENTRIES);
    let len = raw::load32(map, LEN) - 1;
    for i in (entry - entries) / ENTRY..len {
        let at = i as usize * 8;
        raw::store64(entries, at, raw::load64(entries, at + 8));
    }
    raw::store32(map, LEN, len);
    index_entries(map);
}

fn put(index: u32, cap: u32, name: Atom, i: u32) {
    let mut slot = first_slot(name);
    while number_at(index, cap, slot) != 0 {
        slot += 1;
    }
    let slot = (slot & index_mask(cap)) as usize;
    match u8::try_from(cap) {
        Ok(_) => raw::store8(index, slot, i as u8),
        Err(_) => raw::store32(index, slot * 4, i),
    }
}

/// Leaves the entries and the index of a map to the next map that grows.
fn leave(map: u32, heap: &Bump) {
    let cap = raw::load32(map, CAP);
    // `fill` makes entries of another size.
    if cap.is_power_of_two() {
        heap.leave_block(raw::load32(map, ENTRIES), cap.trailing_zeros());
    }
    if cap > SCAN {
        heap.leave_block(raw::load32(map, INDEX), index_size(cap));
    }
}

/// Makes room for at least `room` entries.
#[cold]
#[inline(never)]
fn grow(map: u32, heap: &Bump, room: u32) {
    let cap = room.next_power_of_two();
    let old = raw::load32(map, ENTRIES);
    let entries = heap.block(cap.trailing_zeros());
    for i in 0..raw::load32(map, LEN) as usize {
        raw::store64(entries, i * 8, raw::load64(old, i * 8));
    }
    leave(map, heap);
    raw::store32(map, ENTRIES, entries);
    make_index(map, heap, cap);
}

/// Sets the room of the map to `cap` and makes its index or its `BITS`.
fn make_index(map: u32, heap: &Bump, cap: u32) {
    raw::store32(map, CAP, cap);
    if cap > SCAN {
        raw::store32(map, INDEX, heap.block(index_size(cap)));
    }
    index_entries(map);
}

/// Writes the index or the `BITS` for the entries that the map has now.
fn index_entries(map: u32) {
    let (entries, cap) = (raw::load32(map, ENTRIES), raw::load32(map, CAP));
    let name = |i| Atom::of(raw::load32(entries, i as usize * 8));
    let names = (0..raw::load32(map, LEN)).map(name);
    if cap > SCAN {
        let index = raw::load32(map, INDEX);
        raw::clear(index, 8 << index_size(cap));
        for (i, name) in names.enumerate() {
            put(index, cap, name, i as u32 + 1);
        }
    } else {
        let bits = names.map(bit).fold(0, std::ops::BitOr::bitor);
        raw::store32(map, BITS, bits);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cleared_map_gives_its_memory_to_the_next_map() {
        let heap = Bump::new();
        NameMap::<u32>::NIL.clear(&heap);
        for _ in 0..10_000 {
            let map = NameMap::new(&heap, 0);
            for i in 1..=300 {
                map.set(&heap, Atom::new(&format!("n{i}")), i);
            }
            map.clear(&heap);
        }
        // 16 bytes for each map, and the blocks of one map.
        assert!(heap.bytes() < 1 << 19, "{} bytes", heap.bytes());
    }

    #[test]
    fn a_name_map_is_a_map_in_insert_order() {
        let nil = NameMap::<u32>::NIL;
        assert!(nil.is_nil() && nil.is_empty() && nil.get(Atom::new("a")) == 0);
        let heap = Bump::new();
        for n in [0u32, 1, 2, 7, 8, 9, 16, 17, 255, 256, 257, 1000] {
            for room in [0, n as usize] {
                let map = NameMap::<u32>::new(&heap, room);
                let name = |i: u32| Atom::new(&format!("n{i}"));
                for i in 0..n {
                    assert_eq!(map.get(name(i)), 0);
                    if i % 2 == 0 {
                        map.set(&heap, name(i), i + 1);
                    } else {
                        map.add(&heap, name(i), i + 1);
                    }
                }
                assert_eq!(map.len(), n as usize);
                for i in 0..n {
                    assert_eq!(map.get(name(i)), i + 1);
                }
                assert_eq!(map.get(name(n)), 0);
                assert!(map.values().eq(1..=n));
                let copy = map.copy(&heap);
                let full = NameMap::new(&heap, 0);
                full.fill(&heap, n as usize, |i| map.entry_at(i));
                for i in 0..n {
                    assert_eq!(full.position(name(i)), Some(i as usize));
                    assert_eq!(full.entry_at(i as usize), (name(i), i + 1));
                }
                assert_eq!(full.position(name(n)), None);
                full.set(&heap, name(n), n + 1);
                assert!(full.values().eq(1..=n + 1) && full.get(name(n)) == n + 1);
                for map in [map, full] {
                    let removed = |i: &u32| i.is_multiple_of(97) || *i == n;
                    for i in (0..=n).filter(removed) {
                        map.remove(name(i));
                        assert!(!map.contains(name(i)));
                    }
                    let mut left: Vec<u32> = (0..n).filter(|i| !removed(i)).collect();
                    assert!(map.values().eq(left.iter().map(|i| i + 1)));
                    // A name that comes again is the last one.
                    for i in (0..n).filter(removed) {
                        map.set(&heap, name(i), i + 1);
                        left.push(i);
                    }
                    assert_eq!(map.len(), n as usize);
                    for (place, &i) in left.iter().enumerate() {
                        assert_eq!(map.position(name(i)), Some(place));
                        assert_eq!(map.entry_at(place), (name(i), i + 1));
                    }
                }
                map.clear(&heap);
                full.clear(&heap);
                assert!(map.is_empty() && map.get(name(0)) == 0);
                // They take the memory of the maps above.
                for i in 0..n {
                    map.set(&heap, name(i), i + 2);
                    full.set(&heap, name(i), i + 3);
                }
                assert!(map.values().eq(2..n + 2) && full.values().eq(3..n + 3));
                assert!(copy.values().eq(1..=n));
            }
        }
    }
}
