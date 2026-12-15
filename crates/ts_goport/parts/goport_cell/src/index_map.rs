//! `IndexMap` and `IndexSet`: hash maps that keep the insertion order, with
//! one machine code copy for all value types.
//!
//! They have the part of the API of the `indexmap` crate that this repo uses.
//! That crate makes a copy of its code for each key and value type: 113 map
//! types took 260 KB. Here `Core` holds the entries as bytes, and its methods
//! know an entry by an `Elem`: its size, the offsets of its key and value and
//! its drop function. There are three layers:
//! - the methods of `Core` are not generic: one copy in the program,
//! - `find`, `find_or_add` and `insert` are generic over the key and the
//!   query: one copy for each key type,
//! - the methods of `IndexMap` turn the pointers back into references.
//!
//! The entries are an array in insertion order, so no table detail reaches
//! the iteration order. `slots` maps the hash of a key to its index: a power
//! of two with linear probing and at most 3/4 load. A slot has 32 bits of the
//! hash, so the table can move an entry without its key.
//!
//! The hash is always Fx (`rustc_hash`).

// As in `heap.rs`.
#![allow(clippy::cast_possible_truncation, clippy::missing_panics_doc)]
#![allow(clippy::must_use_candidate)]

use rustc_hash::FxBuildHasher;
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error, realloc};
use std::borrow::Borrow;
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::marker::PhantomData;
use std::mem::{ManuallyDrop, MaybeUninit, needs_drop, offset_of, transmute};
use std::ops::Index;
use std::ptr::{self, NonNull};

// ── Core ──────────────────────────────────────────────────────────────

/// What the shared code must know about an entry.
struct Elem {
    /// Drops an entry. `None` when that does nothing.
    drop: Option<unsafe fn(*mut u8)>,
    size: u32,
    align: u32,
    /// The offsets of the key and the value.
    key: u32,
    value: u32,
}

impl Elem {
    #[inline]
    fn size(&self) -> usize {
        self.size as usize
    }
}

struct Core {
    /// `cap` entries. The first `len` are initialized. Dangling when `cap` is 0.
    ptr: NonNull<u8>,
    len: u32,
    cap: u32,
    /// `hash << 32 | index + 1`. 0 is an empty slot. The length is 0 or a
    /// power of two.
    slots: Vec<u64>,
}

/// The first number of entries.
const FIRST_CAP: u32 = 4;

#[inline]
const fn slot(hash: u32, index: usize) -> u64 {
    (hash as u64) << 32 | (index as u64 + 1)
}
#[inline]
const fn hash_of_slot(slot: u64) -> u32 {
    (slot >> 32) as u32
}
/// The slot is not empty.
#[inline]
const fn index_of_slot(slot: u64) -> usize {
    (slot as u32 - 1) as usize
}

/// The low bits of an Fx hash are its best bits: they pick the slot.
#[inline]
fn hash_key<Q: Hash + ?Sized>(query: &Q) -> u32 {
    FxBuildHasher.hash_one(query) as u32
}

// Each `unsafe fn` below has the same contract: `elem` describes the type of
// the entries, and an index or a pointer to an entry is in `0..len`.
#[allow(unsafe_code)]
impl Core {
    const fn new() -> Self {
        Self {
            // The largest alignment of an entry: checked in `ELEM`.
            ptr: NonNull::<u128>::dangling().cast(),
            len: 0,
            cap: 0,
            slots: Vec::new(),
        }
    }

    #[inline]
    unsafe fn at(&self, index: usize, elem: &Elem) -> *mut u8 {
        debug_assert!(index <= self.len as usize);
        // SAFETY: the array has `len` entries of this size.
        unsafe { self.ptr.as_ptr().add(index * elem.size()) }
    }

    /// The index of the entry that has `ptr` in it.
    unsafe fn index_of(&self, ptr: *const u8, elem: &Elem) -> usize {
        (ptr as usize - self.ptr.as_ptr() as usize) / elem.size().max(1)
    }

    /// The layout of the array.
    fn array(cap: u32, elem: &Elem) -> Layout {
        let size = elem.size().checked_mul(cap as usize);
        size.and_then(|size| Layout::from_size_align(size, elem.align as usize).ok())
            .expect("capacity overflow")
    }

    /// Makes room for `more` entries, in the array and in the slots.
    unsafe fn reserve(&mut self, more: usize, elem: &Elem) {
        let need = u32::try_from(self.len as usize + more).expect("capacity overflow");
        if need > self.cap {
            // SAFETY: `need` is more than the capacity.
            unsafe { self.set_cap(need.max(self.cap.saturating_mul(2)).max(FIRST_CAP), elem) };
        }
        let slots = (need as usize * 4).div_ceil(3).next_power_of_two();
        if slots > self.slots.len() {
            let old = std::mem::replace(&mut self.slots, vec![0; slots.max(8)]);
            for s in old {
                if s != 0 {
                    self.put(s);
                }
            }
        }
    }

    /// Changes the size of the array. `cap` is at least `len` and not 0.
    unsafe fn set_cap(&mut self, cap: u32, elem: &Elem) {
        let new = Self::array(cap, elem);
        if new.size() != 0 {
            // SAFETY: the array is from `alloc` or `realloc` with the layout of
            // `self.cap`. The new size is not 0.
            let ptr = unsafe {
                if self.cap == 0 {
                    alloc(new)
                } else {
                    realloc(self.ptr.as_ptr(), Self::array(self.cap, elem), new.size())
                }
            };
            self.ptr = NonNull::new(ptr).unwrap_or_else(|| handle_alloc_error(new));
        }
        self.cap = cap;
    }

    fn free(&mut self, elem: &Elem) {
        let old = Self::array(self.cap, elem);
        if old.size() != 0 {
            // SAFETY: as in `set_cap`.
            unsafe { dealloc(self.ptr.as_ptr(), old) }
        }
        self.cap = 0;
    }

    /// Writes a slot. Its key has none, and the table has an empty slot.
    fn put(&mut self, s: u64) {
        let mask = self.slots.len() - 1;
        let mut i = hash_of_slot(s) as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = s;
    }

    /// Adds an entry at the end. The caller must write it at once.
    unsafe fn add(&mut self, hash: u32, elem: &Elem) -> *mut u8 {
        let index = self.len as usize;
        // SAFETY: the contract of this function. `reserve` makes room for `index`.
        unsafe {
            if self.len == self.cap || (index + 1) * 4 > self.slots.len() * 3 {
                self.reserve(1, elem);
            }
            self.put(slot(hash, index));
            self.len += 1;
            self.at(index, elem)
        }
    }

    /// Takes the entry at `index` out: the entries after it move down. The
    /// caller has moved it out. `hash` is the hash of its key.
    unsafe fn close_gap(&mut self, index: usize, hash: u32, elem: &Elem) {
        let mask = self.slots.len() - 1;
        let mut hole = hash as usize & mask;
        while self.slots[hole] != slot(hash, index) {
            hole = (hole + 1) & mask;
        }
        // A key must not be behind an empty slot, so the next slots move into
        // the hole when they can.
        let mut i = hole;
        loop {
            i = (i + 1) & mask;
            let s = self.slots[i];
            if s == 0 {
                break;
            }
            // How far `s` is from the first slot of its key.
            let way = i.wrapping_sub(hash_of_slot(s) as usize) & mask;
            if way >= i.wrapping_sub(hole) & mask {
                self.slots[hole] = s;
                hole = i;
            }
        }
        self.slots[hole] = 0;
        let after = self.len as usize - index - 1;
        if after != 0 {
            for s in &mut self.slots {
                *s -= u64::from(*s as u32 > index as u32 + 1);
            }
        }
        // SAFETY: both ranges are in the array.
        unsafe {
            let to = self.at(index, elem);
            to.copy_from(to.add(elem.size()), after * elem.size());
        }
        self.len -= 1;
    }

    /// Drops the entries from `from` on.
    unsafe fn drop_from(&mut self, from: usize, elem: &Elem) {
        let len = std::mem::replace(&mut self.len, from as u32) as usize;
        if let Some(drop) = elem.drop {
            for i in from..len {
                // SAFETY: the entry was initialized and is no longer in the map.
                unsafe { drop(self.ptr.as_ptr().add(i * elem.size())) }
            }
        }
    }

    unsafe fn clear(&mut self, elem: &Elem) {
        self.slots.fill(0);
        // SAFETY: the contract of this function.
        unsafe { self.drop_from(0, elem) }
    }

    unsafe fn drop_all(&mut self, elem: &Elem) {
        // Most maps that are dropped are empty.
        if self.cap != 0 {
            // SAFETY: the contract of this function.
            unsafe { self.drop_from(0, elem) }
            self.free(elem);
        }
    }

    /// `clone` writes a copy of the first entry to the second place.
    unsafe fn copy(&self, elem: &'static Elem, clone: unsafe fn(*const u8, *mut u8)) -> Self {
        /// Frees the copy when `clone` panics.
        struct Guard(Core, &'static Elem);
        impl Drop for Guard {
            fn drop(&mut self) {
                // SAFETY: `len` counts the entries that are written.
                unsafe { self.0.drop_all(self.1) }
            }
        }
        let mut new = Guard(Self::new(), elem);
        if self.len != 0 {
            // SAFETY: the new array has room for `len` entries.
            unsafe {
                new.0.set_cap(self.len, elem);
                for i in 0..self.len as usize {
                    clone(self.at(i, elem), new.0.at(i, elem));
                    new.0.len += 1;
                }
            }
            new.0.slots.clone_from(&self.slots);
        }
        let new = ManuallyDrop::new(new);
        // SAFETY: the guard does not run, so this is a move.
        unsafe { ptr::read(&raw const new.0) }
    }

    /// Keeps the entries for which `keep` is true.
    unsafe fn retain(&mut self, elem: &Elem, keep: &mut dyn FnMut(*mut u8) -> bool) {
        let mut hashes = vec![0; self.len as usize];
        for &s in &self.slots {
            if s != 0 {
                hashes[index_of_slot(s)] = hash_of_slot(s);
            }
        }
        // When `keep` or a drop panics, the map is empty and the entries leak.
        self.len = 0;
        self.slots.fill(0);
        let mut kept = 0;
        for (i, &hash) in hashes.iter().enumerate() {
            // SAFETY: `i` and `kept` are in the array, and `kept <= i`.
            unsafe {
                let from = self.ptr.as_ptr().add(i * elem.size());
                if keep(from) {
                    let to = self.ptr.as_ptr().add(kept * elem.size());
                    to.copy_from(from, elem.size());
                    self.put(slot(hash, kept));
                    kept += 1;
                } else if let Some(drop) = elem.drop {
                    drop(from);
                }
            }
        }
        self.len = kept as u32;
    }
}

/// The value of the key that is equal to `query`, or null.
#[allow(unsafe_code)]
unsafe fn find<K, Q>(core: &Core, query: &Q, elem: &Elem) -> *mut u8
where
    K: Borrow<Q>,
    Q: Hash + Eq + ?Sized,
{
    if core.len == 0 {
        return ptr::null_mut();
    }
    // SAFETY: `elem` has the offset of the key.
    unsafe { find_hash::<K, Q>(core, hash_key(query), query, elem) }
}

#[inline]
#[allow(unsafe_code)]
unsafe fn find_hash<K, Q>(core: &Core, hash: u32, query: &Q, elem: &Elem) -> *mut u8
where
    K: Borrow<Q>,
    Q: Hash + Eq + ?Sized,
{
    let mask = core.slots.len().wrapping_sub(1);
    let mut i = hash as usize & mask;
    while let Some(&s) = core.slots.get(i)
        && s != 0
    {
        if hash_of_slot(s) == hash {
            // SAFETY: a slot has the index of an entry, and an entry has its
            // key at this offset.
            unsafe {
                let ptr = core.at(index_of_slot(s), elem);
                if (*ptr.add(elem.key as usize).cast::<K>()).borrow() == query {
                    return ptr.add(elem.value as usize);
                }
            }
        }
        i = (i + 1) & mask;
    }
    ptr::null_mut()
}

/// The value of `key` and `true`, or the place for it in a new entry at the end
/// and `false`: the caller must write that entry at once.
#[allow(unsafe_code)]
unsafe fn find_or_add<K: Hash + Eq>(core: &mut Core, key: &K, elem: &Elem) -> (*mut u8, bool) {
    let hash = hash_key(key);
    // SAFETY: the contract of the callers.
    unsafe {
        let ptr = find_hash::<K, K>(core, hash, key, elem);
        if ptr.is_null() {
            (core.add(hash, elem).add(elem.value as usize), false)
        } else {
            (ptr, true)
        }
    }
}

/// Puts a key and a value in the map. `true` when the map had the key: it keeps
/// its own key, and the old value is now at `value`. The caller must not drop
/// the key, nor the value after `false`.
#[allow(unsafe_code)]
unsafe fn insert<K: Hash + Eq>(
    core: &mut Core,
    key: *mut K,
    value: *mut u8,
    value_size: usize,
    elem: &Elem,
) -> bool {
    // SAFETY: the contract of this function. The places are in an entry.
    unsafe {
        let (place, found) = find_or_add(core, &*key, elem);
        if found {
            ptr::swap_nonoverlapping(place, value, value_size);
            key.drop_in_place();
        } else {
            ptr::copy_nonoverlapping(value, place, value_size);
            let entry = place.sub(elem.value as usize);
            entry.add(elem.key as usize).cast::<K>().write(key.read());
        }
        found
    }
}

// ── IndexMap ──────────────────────────────────────────────────────────

/// A hash map that iterates in insertion order.
pub struct IndexMap<K, V> {
    core: Core,
    entries: PhantomData<(K, V)>,
}

// SAFETY: the map owns its entries, as a `Vec<(K, V)>`.
#[allow(unsafe_code)]
unsafe impl<K: Send, V: Send> Send for IndexMap<K, V> {}
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl<K: Sync, V: Sync> Sync for IndexMap<K, V> {}

impl<K, V> IndexMap<K, V> {
    const ELEM: &'static Elem = {
        let layout = Layout::new::<(K, V)>();
        assert!(layout.size() <= u32::MAX as usize && layout.align() <= align_of::<u128>());
        &Elem {
            drop: if needs_drop::<(K, V)>() {
                // SAFETY: pointers to all sized types have the same ABI.
                #[allow(unsafe_code)]
                Some(unsafe {
                    transmute::<unsafe fn(*mut (K, V)), unsafe fn(*mut u8)>(ptr::drop_in_place)
                })
            } else {
                None
            },
            size: layout.size() as u32,
            align: layout.align() as u32,
            key: offset_of!((K, V), 0) as u32,
            value: offset_of!((K, V), 1) as u32,
        }
    };

    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            core: Core::new(),
            entries: PhantomData,
        }
    }

    /// The hasher is always Fx.
    #[inline]
    #[must_use]
    pub const fn with_hasher(_: FxBuildHasher) -> Self {
        Self::new()
    }

    #[inline]
    #[must_use]
    pub fn with_capacity(n: usize) -> Self {
        let mut map = Self::new();
        map.reserve(n);
        map
    }

    #[inline]
    #[must_use]
    pub fn with_capacity_and_hasher(n: usize, _: FxBuildHasher) -> Self {
        Self::with_capacity(n)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.core.len as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.core.len == 0
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.core.cap as usize
    }

    pub fn reserve(&mut self, additional: usize) {
        if additional != 0 {
            // SAFETY: `ELEM` describes the entries.
            #[allow(unsafe_code)]
            unsafe {
                self.core.reserve(additional, Self::ELEM);
            }
        }
    }

    pub fn clear(&mut self) {
        // SAFETY: `ELEM` describes the entries.
        #[allow(unsafe_code)]
        unsafe {
            self.core.clear(Self::ELEM);
        }
    }

    /// The entries in order. Two maps with equal slices have the same order too.
    #[inline]
    pub fn as_slice(&self) -> &[(K, V)] {
        // SAFETY: the array has `len` initialized entries.
        #[allow(unsafe_code)]
        unsafe {
            std::slice::from_raw_parts(self.core.ptr.as_ptr().cast(), self.len())
        }
    }

    #[inline]
    fn entries_mut(&mut self) -> &mut [(K, V)] {
        // SAFETY: as in `as_slice`.
        #[allow(unsafe_code)]
        unsafe {
            std::slice::from_raw_parts_mut(self.core.ptr.as_ptr().cast(), self.len())
        }
    }

    /// The entries as a `Vec`.
    fn into_entries(self) -> Vec<(K, V)> {
        let mut map = ManuallyDrop::new(self);
        drop(std::mem::take(&mut map.core.slots));
        // SAFETY: the array is from the global allocator with the layout of
        // `cap` entries, and the map does not drop it.
        #[allow(unsafe_code)]
        unsafe {
            Vec::from_raw_parts(
                map.core.ptr.as_ptr().cast(),
                map.core.len as usize,
                map.core.cap as usize,
            )
        }
    }

    #[inline]
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter(self.as_slice().iter())
    }

    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut(self.entries_mut().iter_mut())
    }

    #[inline]
    pub fn keys(&self) -> Keys<'_, K, V> {
        Keys(self.as_slice().iter())
    }

    #[inline]
    pub fn values(&self) -> Values<'_, K, V> {
        Values(self.as_slice().iter())
    }

    #[inline]
    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut(self.entries_mut().iter_mut())
    }

    #[inline]
    pub fn into_keys(self) -> impl DoubleEndedIterator<Item = K> + ExactSizeIterator {
        self.into_entries().into_iter().map(|e| e.0)
    }

    #[inline]
    pub fn into_values(self) -> impl DoubleEndedIterator<Item = V> + ExactSizeIterator {
        self.into_entries().into_iter().map(|e| e.1)
    }

    #[inline]
    pub fn get_index(&self, index: usize) -> Option<(&K, &V)> {
        self.as_slice().get(index).map(|e| (&e.0, &e.1))
    }

    #[inline]
    pub fn get_index_mut(&mut self, index: usize) -> Option<(&K, &mut V)> {
        self.entries_mut().get_mut(index).map(|e| (&e.0, &mut e.1))
    }

    #[inline]
    pub fn first(&self) -> Option<(&K, &V)> {
        self.get_index(0)
    }

    #[inline]
    pub fn last(&self) -> Option<(&K, &V)> {
        self.as_slice().last().map(|e| (&e.0, &e.1))
    }

    /// Keeps the entries for which `keep` is true.
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        // SAFETY: `Core` gives each entry once.
        #[allow(unsafe_code)]
        unsafe {
            self.core.retain(Self::ELEM, &mut |entry| {
                let entry = &mut *entry.cast::<(K, V)>();
                keep(&entry.0, &mut entry.1)
            });
        }
    }
}

impl<K: Hash + Eq, V> IndexMap<K, V> {
    /// The value of a key, or null. Always inlined, as its small callers are: a
    /// function for each value type would be larger than its body.
    #[inline(always)]
    fn find<Q>(&self, query: &Q) -> *mut V
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        // SAFETY: `ELEM` describes the entries.
        #[allow(unsafe_code)]
        unsafe {
            find::<K, Q>(&self.core, query, Self::ELEM).cast()
        }
    }

    #[inline(always)]
    pub fn get<Q>(&self, query: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        // SAFETY: `find` gives null or a value of the map.
        #[allow(unsafe_code)]
        unsafe {
            self.find(query).as_ref()
        }
    }

    #[inline(always)]
    pub fn get_mut<Q>(&mut self, query: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        // SAFETY: as in `get`, and the map is borrowed as `mut`.
        #[allow(unsafe_code)]
        unsafe {
            self.find(query).as_mut()
        }
    }

    #[inline(always)]
    pub fn contains_key<Q>(&self, query: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        !self.find(query).is_null()
    }

    pub fn get_index_of<Q>(&self, query: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let value = self.find(query);
        // SAFETY: `value` is in an entry.
        #[allow(unsafe_code)]
        (!value.is_null()).then(|| unsafe { self.core.index_of(value.cast(), Self::ELEM) })
    }

    pub fn get_key_value<Q>(&self, query: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.get_index(self.get_index_of(query)?)
    }

    pub fn get_full<Q>(&self, query: &Q) -> Option<(usize, &K, &V)>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let index = self.get_index_of(query)?;
        let (key, value) = self.get_index(index)?;
        Some((index, key, value))
    }

    /// Sets the value of a key. A key that is in the map keeps its place.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        let mut key = ManuallyDrop::new(key);
        let mut value = MaybeUninit::new(value);
        // SAFETY: `insert` takes the key. It gives a value back when it says so.
        #[allow(unsafe_code)]
        unsafe {
            let (key, place) = (&raw mut *key, value.as_mut_ptr().cast());
            insert(&mut self.core, key, place, size_of::<V>(), Self::ELEM)
                .then(|| value.assume_init())
        }
    }

    /// As `insert`, and gives the index of the entry.
    pub fn insert_full(&mut self, key: K, value: V) -> (usize, Option<V>) {
        match self.get_index_of(&key) {
            Some(index) => {
                let old = std::mem::replace(&mut self.entries_mut()[index].1, value);
                (index, Some(old))
            }
            None => {
                self.insert(key, value);
                (self.len() - 1, None)
            }
        }
    }

    /// Moves the entry at `index` out. The entries after it move down.
    fn take_at(&mut self, index: usize) -> (K, V) {
        let hash = hash_key(&self.as_slice()[index].0);
        // SAFETY: the entry is read once and then no longer in the map.
        #[allow(unsafe_code)]
        unsafe {
            let entry = self.core.at(index, Self::ELEM).cast::<(K, V)>().read();
            self.core.close_gap(index, hash, Self::ELEM);
            entry
        }
    }

    /// Removes the last entry.
    pub fn pop(&mut self) -> Option<(K, V)> {
        let last = self.len().checked_sub(1)?;
        Some(self.take_at(last))
    }

    pub fn shift_remove_index(&mut self, index: usize) -> Option<(K, V)> {
        (index < self.len()).then(|| self.take_at(index))
    }

    pub fn shift_remove_entry<Q>(&mut self, query: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let index = self.get_index_of(query)?;
        Some(self.take_at(index))
    }

    pub fn shift_remove<Q>(&mut self, query: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.shift_remove_entry(query).map(|e| e.1)
    }

    pub fn entry(&mut self, key: K) -> Entry<'_, K, V> {
        let hash = hash_key(&key);
        // SAFETY: `ELEM` describes the entries.
        #[allow(unsafe_code)]
        let value = unsafe { find_hash::<K, K>(&self.core, hash, &key, Self::ELEM) };
        if value.is_null() {
            Entry::Vacant(VacantEntry {
                map: self,
                hash,
                key,
            })
        } else {
            Entry::Occupied(OccupiedEntry {
                value: value.cast(),
                map: self,
            })
        }
    }
}

impl<K, V> Drop for IndexMap<K, V> {
    #[inline(always)]
    fn drop(&mut self) {
        // SAFETY: `ELEM` describes the entries.
        #[allow(unsafe_code)]
        unsafe {
            self.core.drop_all(Self::ELEM);
        }
    }
}

impl<K: Clone, V: Clone> Clone for IndexMap<K, V> {
    fn clone(&self) -> Self {
        // SAFETY: the function writes a copy of an entry.
        #[allow(unsafe_code)]
        let core = unsafe {
            self.core.copy(Self::ELEM, |from, to| {
                let from = &*from.cast::<(K, V)>();
                to.cast::<(K, V)>().write(from.clone());
            })
        };
        Self {
            core,
            entries: PhantomData,
        }
    }
}

impl<K, V> Default for IndexMap<K, V> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for IndexMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

/// The order does not count.
impl<K: Hash + Eq, V: PartialEq> PartialEq for IndexMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}
impl<K: Hash + Eq, V: Eq> Eq for IndexMap<K, V> {}

impl<K: Hash + Eq, V> Extend<(K, V)> for IndexMap<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        let iter = iter.into_iter();
        let more = iter.size_hint().0;
        self.reserve(if self.is_empty() { more } else { more.div_ceil(2) });
        for (key, value) in iter {
            self.insert(key, value);
        }
    }
}

impl<'a, K: Hash + Eq + Copy, V: Copy> Extend<(&'a K, &'a V)> for IndexMap<K, V> {
    fn extend<I: IntoIterator<Item = (&'a K, &'a V)>>(&mut self, iter: I) {
        self.extend(iter.into_iter().map(|(&k, &v)| (k, v)));
    }
}

impl<K: Hash + Eq, V> FromIterator<(K, V)> for IndexMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut map = Self::new();
        map.extend(iter);
        map
    }
}

impl<K: Hash + Eq, V, const N: usize> From<[(K, V); N]> for IndexMap<K, V> {
    fn from(entries: [(K, V); N]) -> Self {
        Self::from_iter(entries)
    }
}

impl<K: Hash + Eq + Borrow<Q>, V, Q: Hash + Eq + ?Sized> Index<&Q> for IndexMap<K, V> {
    type Output = V;
    #[inline]
    fn index(&self, query: &Q) -> &V {
        self.get(query).expect("no entry found for key")
    }
}

impl<K, V> Index<usize> for IndexMap<K, V> {
    type Output = V;
    #[inline]
    fn index(&self, index: usize) -> &V {
        &self.as_slice()[index].1
    }
}

impl<K, V> IntoIterator for IndexMap<K, V> {
    type Item = (K, V);
    type IntoIter = std::vec::IntoIter<(K, V)>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.into_entries().into_iter()
    }
}

impl<'a, K, V> IntoIterator for &'a IndexMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;
    #[inline]
    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

impl<'a, K, V> IntoIterator for &'a mut IndexMap<K, V> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;
    #[inline]
    fn into_iter(self) -> IterMut<'a, K, V> {
        self.iter_mut()
    }
}

// ── Entries ───────────────────────────────────────────────────────────

pub enum Entry<'a, K, V> {
    Occupied(OccupiedEntry<'a, K, V>),
    Vacant(VacantEntry<'a, K, V>),
}

pub struct OccupiedEntry<'a, K, V> {
    /// A value of `map`.
    value: *mut V,
    map: &'a mut IndexMap<K, V>,
}

pub struct VacantEntry<'a, K, V> {
    map: &'a mut IndexMap<K, V>,
    hash: u32,
    key: K,
}

impl<'a, K, V> Entry<'a, K, V> {
    #[inline]
    pub fn or_insert(self, value: V) -> &'a mut V {
        self.or_insert_with(|| value)
    }

    #[inline]
    pub fn or_insert_with(self, value: impl FnOnce() -> V) -> &'a mut V {
        match self {
            Self::Occupied(entry) => entry.into_mut(),
            Self::Vacant(entry) => entry.insert(value()),
        }
    }

    #[inline]
    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        self.or_insert_with(V::default)
    }

    #[inline]
    #[must_use]
    pub fn and_modify(mut self, f: impl FnOnce(&mut V)) -> Self {
        if let Self::Occupied(entry) = &mut self {
            f(entry.get_mut());
        }
        self
    }
}

impl<'a, K, V> OccupiedEntry<'a, K, V> {
    #[inline]
    pub fn get(&self) -> &V {
        // SAFETY: a value of the map, which this struct borrows.
        #[allow(unsafe_code)]
        unsafe {
            &*self.value
        }
    }

    #[inline]
    pub fn get_mut(&mut self) -> &mut V {
        // SAFETY: as in `get`.
        #[allow(unsafe_code)]
        unsafe {
            &mut *self.value
        }
    }

    #[inline]
    pub fn into_mut(self) -> &'a mut V {
        // SAFETY: as in `get`.
        #[allow(unsafe_code)]
        unsafe {
            &mut *self.value
        }
    }

    #[inline]
    pub fn insert(&mut self, value: V) -> V {
        std::mem::replace(self.get_mut(), value)
    }

    pub fn index(&self) -> usize {
        // SAFETY: as in `get`.
        #[allow(unsafe_code)]
        unsafe {
            self.map
                .core
                .index_of(self.value.cast(), IndexMap::<K, V>::ELEM)
        }
    }

    pub fn key(&self) -> &K {
        &self.map.as_slice()[self.index()].0
    }

    pub fn shift_remove(self) -> V
    where
        K: Hash + Eq,
    {
        let index = self.index();
        self.map.take_at(index).1
    }
}

impl<'a, K, V> VacantEntry<'a, K, V> {
    #[inline]
    pub fn key(&self) -> &K {
        &self.key
    }

    #[inline]
    pub fn insert(self, value: V) -> &'a mut V {
        // SAFETY: the new entry is written at once.
        #[allow(unsafe_code)]
        unsafe {
            let entry = self.map.core.add(self.hash, IndexMap::<K, V>::ELEM);
            let entry = entry.cast::<(K, V)>();
            (&raw mut (*entry).0).write(self.key);
            (&raw mut (*entry).1).write(value);
            &mut (*entry).1
        }
    }
}

// ── Iterators ─────────────────────────────────────────────────────────

macro_rules! iterator {
    ($name:ident, $inner:ident, $item:ty, $e:ident => $map:expr) => {
        pub struct $name<'a, K, V>(std::slice::$inner<'a, (K, V)>);

        impl<'a, K, V> Iterator for $name<'a, K, V> {
            type Item = $item;
            #[inline]
            fn next(&mut self) -> Option<Self::Item> {
                self.0.next().map(|$e| $map)
            }
            #[inline]
            fn size_hint(&self) -> (usize, Option<usize>) {
                self.0.size_hint()
            }
            #[inline]
            fn nth(&mut self, n: usize) -> Option<Self::Item> {
                self.0.nth(n).map(|$e| $map)
            }
        }
        impl<K, V> DoubleEndedIterator for $name<'_, K, V> {
            #[inline]
            fn next_back(&mut self) -> Option<Self::Item> {
                self.0.next_back().map(|$e| $map)
            }
        }
        impl<K, V> ExactSizeIterator for $name<'_, K, V> {}
        impl<K, V> std::iter::FusedIterator for $name<'_, K, V> {}
    };
}

iterator!(Iter, Iter, (&'a K, &'a V), e => (&e.0, &e.1));
iterator!(IterMut, IterMut, (&'a K, &'a mut V), e => (&e.0, &mut e.1));
iterator!(Keys, Iter, &'a K, e => &e.0);
iterator!(Values, Iter, &'a V, e => &e.1);
iterator!(ValuesMut, IterMut, &'a mut V, e => &mut e.1);

impl<K, V> Clone for Iter<'_, K, V> {
    #[inline]
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<K, V> Clone for Keys<'_, K, V> {
    #[inline]
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<K, V> Clone for Values<'_, K, V> {
    #[inline]
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

// ── IndexSet ──────────────────────────────────────────────────────────

/// A hash set that iterates in insertion order.
pub struct IndexSet<K> {
    map: IndexMap<K, ()>,
}

pub type SetIter<'a, K> = Keys<'a, K, ()>;

impl<K> IndexSet<K> {
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            map: IndexMap::new(),
        }
    }

    #[inline]
    #[must_use]
    pub const fn with_hasher(_: FxBuildHasher) -> Self {
        Self::new()
    }

    #[inline]
    #[must_use]
    pub fn with_capacity(n: usize) -> Self {
        Self {
            map: IndexMap::with_capacity(n),
        }
    }

    #[inline]
    #[must_use]
    pub fn with_capacity_and_hasher(n: usize, _: FxBuildHasher) -> Self {
        Self::with_capacity(n)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.map.capacity()
    }

    #[inline]
    pub fn reserve(&mut self, additional: usize) {
        self.map.reserve(additional);
    }

    #[inline]
    pub fn clear(&mut self) {
        self.map.clear();
    }

    #[inline]
    pub fn iter(&self) -> SetIter<'_, K> {
        self.map.keys()
    }

    #[inline]
    pub fn get_index(&self, index: usize) -> Option<&K> {
        self.map.get_index(index).map(|e| e.0)
    }

    #[inline]
    pub fn first(&self) -> Option<&K> {
        self.get_index(0)
    }

    #[inline]
    pub fn last(&self) -> Option<&K> {
        self.map.last().map(|e| e.0)
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.map.retain(|k, ()| keep(k));
    }
}

impl<K: Hash + Eq> IndexSet<K> {
    pub fn pop(&mut self) -> Option<K> {
        self.map.pop().map(|e| e.0)
    }

    /// Adds a key. False when it is in the set.
    #[inline]
    pub fn insert(&mut self, key: K) -> bool {
        self.map.insert(key, ()).is_none()
    }

    /// As `insert`, and gives the index of the key.
    pub fn insert_full(&mut self, key: K) -> (usize, bool) {
        let (index, old) = self.map.insert_full(key, ());
        (index, old.is_none())
    }

    #[inline]
    pub fn contains<Q>(&self, query: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.contains_key(query)
    }

    pub fn get<Q>(&self, query: &Q) -> Option<&K>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get_key_value(query).map(|e| e.0)
    }

    #[inline]
    pub fn get_index_of<Q>(&self, query: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get_index_of(query)
    }

    pub fn shift_remove<Q>(&mut self, query: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.shift_remove(query).is_some()
    }

    pub fn is_subset(&self, other: &Self) -> bool {
        self.len() <= other.len() && self.iter().all(|k| other.contains(k))
    }
}

impl<K> Default for IndexSet<K> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}
impl<K: Clone> Clone for IndexSet<K> {
    fn clone(&self) -> Self {
        Self {
            map: self.map.clone(),
        }
    }
}
impl<K: fmt::Debug> fmt::Debug for IndexSet<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}
/// The order does not count.
impl<K: Hash + Eq> PartialEq for IndexSet<K> {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}
impl<K: Hash + Eq> Eq for IndexSet<K> {}
impl<K: Hash + Eq> Extend<K> for IndexSet<K> {
    fn extend<I: IntoIterator<Item = K>>(&mut self, iter: I) {
        self.map.extend(iter.into_iter().map(|k| (k, ())));
    }
}
impl<'a, K: Hash + Eq + Copy + 'a> Extend<&'a K> for IndexSet<K> {
    fn extend<I: IntoIterator<Item = &'a K>>(&mut self, iter: I) {
        self.extend(iter.into_iter().copied());
    }
}
impl<K: Hash + Eq> FromIterator<K> for IndexSet<K> {
    fn from_iter<I: IntoIterator<Item = K>>(iter: I) -> Self {
        let mut set = Self::new();
        set.extend(iter);
        set
    }
}
impl<K: Hash + Eq, const N: usize> From<[K; N]> for IndexSet<K> {
    fn from(keys: [K; N]) -> Self {
        Self::from_iter(keys)
    }
}
impl<K> Index<usize> for IndexSet<K> {
    type Output = K;
    #[inline]
    fn index(&self, index: usize) -> &K {
        &self.map.as_slice()[index].0
    }
}
impl<K> IntoIterator for IndexSet<K> {
    type Item = K;
    type IntoIter = std::iter::Map<std::vec::IntoIter<(K, ())>, fn((K, ())) -> K>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.into_entries().into_iter().map(|e| e.0)
    }
}
impl<'a, K> IntoIterator for &'a IndexSet<K> {
    type Item = &'a K;
    type IntoIter = SetIter<'a, K>;
    #[inline]
    fn into_iter(self) -> SetIter<'a, K> {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    /// Random operations give what a vector of pairs gives, in the same order.
    /// Each value is dropped once.
    fn compare<K: Clone + Hash + Eq + fmt::Debug>(range: u32, key: fn(u32) -> K) {
        type V = (Rc<()>, u32);
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut random = move |n: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as u32 % n
        };
        let count = Rc::new(());
        let value = |n| (count.clone(), n);
        let mut map = IndexMap::<K, V>::new();
        let mut list = Vec::<(K, V)>::new();
        for step in 0..if cfg!(miri) { 400 } else { 20_000 } {
            let k = key(random(range));
            let at = list.iter().position(|e| e.0 == k);
            assert_eq!(map.get_index_of(&k), at);
            match random(20) {
                0..8 => {
                    let old = at.map(|i| list.remove(i).1);
                    assert_eq!(map.insert(k.clone(), value(step)), old);
                    list.insert(at.unwrap_or(list.len()), (k, value(step)));
                }
                8 | 9 => {
                    *map.entry(k.clone()).or_insert_with(|| value(0)) = value(step);
                    let at = at.unwrap_or_else(|| {
                        list.push((k, value(0)));
                        list.len() - 1
                    });
                    list[at].1 = value(step);
                }
                10..14 => assert_eq!(map.shift_remove(&k), at.map(|i| list.remove(i).1)),
                14 => assert_eq!(map.pop(), list.pop()),
                15 => {
                    let keep = random(4);
                    map.retain(|_, v| v.1 % 4 != keep);
                    list.retain(|e| e.1.1 % 4 != keep);
                }
                16 => map = map.clone(),
                17 if random(9) == 0 => {
                    map.clear();
                    list.clear();
                }
                _ => map = map.into_iter().collect(),
            }
            assert_eq!(map.as_slice(), list);
        }
        drop(map);
        assert_eq!(Rc::strong_count(&count), list.len() + 1);
    }

    #[test]
    fn same_as_a_vector() {
        compare(9, |n| n as u8);
        compare(300, |n| u128::from(n) << 90);
        compare(60, |n| n.to_string());
        compare(1, |_| ());
    }

    #[test]
    fn entries_without_size() {
        let mut set = IndexSet::new();
        assert!(set.insert(()) && !set.insert(()) && set.contains(&()));
        assert_eq!((set.len(), set.pop(), set.pop()), (1, Some(()), None));
    }
}
