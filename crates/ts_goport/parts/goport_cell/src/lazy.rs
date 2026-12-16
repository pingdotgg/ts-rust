//! Lazy values, and how a memo knows that they are final.
//!
//! A lazy field (`lazy` in `heap_struct!`) or an entry of a `Cache` has no
//! value until somebody asks for it. While the value is computed, others can
//! see that it is missing, or see a first value that is replaced later. Two
//! counters tell who keeps the result of a computation whether a repeat reads
//! the same values:
//! - `touches`: this thread read a field that has no value, or gave a value to
//!   a field or an entry. When it did not move during a computation, the
//!   computation read only values that were there and wrote none.
//! - `changes`: a value was replaced by another one. When it did not move
//!   since the computation, the values that it read are still there.
//!
//! So code that writes a field does not have to know the memos.

// As in `heap.rs`.
#![allow(clippy::inline_always)]

use crate::heap::raw;
use crate::list::Word;
use hashbrown::hash_map::Entry;
use rustc_hash::FxHashMap;
use std::cell::Cell;
use std::hash::Hash;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

thread_local! {
    static TOUCHES: Cell<u64> = const { Cell::new(0) };
    /// `settle` writes.
    static SETTLES: Cell<bool> = const { Cell::new(false) };
}

/// Of all threads: a checker can move to another thread. It is seldom that a
/// value changes (1 to 67 times while a benchmark project is checked).
static CHANGES: AtomicU64 = AtomicU64::new(0);

#[inline]
#[must_use]
pub fn touches() -> u64 {
    TOUCHES.get()
}

/// Notes that the caller reads a value that can still change, or writes one.
#[inline]
pub fn touch() {
    TOUCHES.set(TOUCHES.get() + 1);
}

#[inline]
#[must_use]
pub fn changes() -> u64 {
    CHANGES.load(Relaxed)
}

/// Notes that a value that somebody can have read is replaced.
#[cold]
#[inline(never)]
pub fn change() {
    touch();
    if !SETTLES.get() {
        CHANGES.fetch_add(1, Relaxed);
    }
}

/// Runs `write`, which puts the value of a field or an entry in the place of
/// a marker. This is no change, because nobody kept a result that comes from
/// the marker: its readers `touch`, or the computation of the value notes that
/// it is open (`InferMemo::open` of the checker).
pub fn settle<R>(write: impl FnOnce() -> R) -> R {
    SETTLES.set(true);
    let result = write();
    SETTLES.set(false);
    result
}

/// Notes the read of `value`. Nil is no value.
#[inline(always)]
pub fn seen<T: Word>(value: T) -> T {
    if value.to_bits() == 0 {
        touch();
    }
    value
}

/// Notes that `new` takes the place of `old`.
#[inline(always)]
pub fn replaces<T: Word>(old: T, new: T) {
    touch();
    overwrites(old, new);
}

/// `replaces` for a value that a memo can keep right after its first write.
#[inline(always)]
pub fn overwrites<T: Word>(old: T, new: T) {
    if old.to_bits() != 0 && old.to_bits() != new.to_bits() {
        change();
    }
}

/// The read of a lazy field of `heap_struct!`.
#[inline(always)]
#[must_use]
pub fn load<T: Word>(h: u32, offset: usize) -> T {
    seen(T::from_bits(raw::load32(h, offset)))
}

/// The write of a lazy field of `heap_struct!`.
#[inline(always)]
#[cfg_attr(debug_assertions, track_caller)]
pub fn store<T: Word>(h: u32, offset: usize, value: T) {
    replaces(T::from_bits(raw::load32(h, offset)), value);
    raw::store32(h, offset, value.to_bits());
}

/// A map whose entries can be lazy values (`Cache`).
pub trait Table {
    type Key;
    type Value;
    /// Gives `key` a value. True when it takes the place of another one.
    fn put(&mut self, key: Self::Key, value: Self::Value) -> bool;
    /// Removes `key`. True when it had a value.
    fn take(&mut self, key: &Self::Key) -> bool;
}

impl<K: Eq + Hash, V: PartialEq> Table for FxHashMap<K, V> {
    type Key = K;
    type Value = V;

    #[inline]
    fn put(&mut self, key: K, value: V) -> bool {
        match self.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(value);
                false
            }
            Entry::Occupied(mut entry) => {
                let replaces = *entry.get() != value;
                if replaces {
                    entry.insert(value);
                }
                replaces
            }
        }
    }

    fn take(&mut self, key: &K) -> bool {
        self.remove(key).is_some()
    }
}

/// A map from a key to a lazy value. `M` is the map.
#[derive(Clone, Default)]
pub struct Cache<M>(M);

impl<M> Deref for Cache<M> {
    type Target = M;
    #[inline(always)]
    fn deref(&self) -> &M {
        &self.0
    }
}

impl<M: Table> Cache<M> {
    #[inline]
    pub fn insert(&mut self, key: M::Key, value: M::Value) {
        touch();
        if self.0.put(key, value) {
            change();
        }
    }

    pub fn remove(&mut self, key: &M::Key) {
        if self.0.take(key) {
            change();
        }
    }
}

#[cfg(test)]
#[allow(unsafe_code)] // `heap_struct!`
mod tests {
    use super::*;
    use crate::heap::Bump;

    crate::heap_struct! {
        struct Links: (8) {
            t, set_t: u32 = 4, lazy;
        }
    }

    #[test]
    fn a_missing_value_and_a_write_are_touches_and_only_a_new_value_is_a_change() {
        let heap = Bump::new();
        let links = Links::alloc(&heap);
        let mut cache = Cache::<FxHashMap<u32, u32>>::default();
        // Other tests of this process can change a value too.
        let changed = |f: &mut dyn FnMut()| {
            let before = changes();
            f();
            changes() != before
        };
        let start = touches();
        assert_eq!(links.t(), 0);
        assert_eq!(touches(), start + 1, "no value");
        assert!(!changed(&mut || links.set_t(7)));
        assert_eq!(touches(), start + 2, "a write");
        assert_eq!((links.t(), touches()), (7, start + 2), "a value");
        assert!(!changed(&mut || links.set_t(7)));
        assert!(!changed(&mut || settle(|| links.set_t(8))));
        assert!(changed(&mut || links.set_t(9)));
        assert!(changed(&mut || links.set_t(0)));
        assert!(!changed(&mut || cache.insert(1, 7)));
        assert!(!changed(&mut || cache.insert(1, 7)));
        assert!(changed(&mut || cache.insert(1, 8)));
        assert!(changed(&mut || cache.remove(&1)));
        assert!(!changed(&mut || cache.remove(&1)));
    }
}
