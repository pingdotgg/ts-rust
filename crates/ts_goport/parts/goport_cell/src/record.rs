//! `RecordTable`: a handle for each dense index.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::fact::{Fact, FactIn, is_value};
use crate::heap::{Bump, NIL, raw};
use crate::list::Word;
use crate::writers;
use std::marker::PhantomData;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::{Mutex, PoisonError};

/// log2 of the entries of a page. Threads take the indexes in blocks of this
/// size (`Ids`), so two threads seldom fill one page.
const PAGE_SHIFT: u32 = 6;
const PAGE_LEN: u32 = 1 << PAGE_SHIFT;

/// A map from an index to a handle or a small number that is not 0, for the
/// links of the symbols and nodes with that index. Each entry is a fact.
///
/// Pages of entries exist only where an entry was set. Index 0 has an entry
/// too, unlike in `IndexTable`.
pub struct RecordTable<T = u32> {
    pages: Pages,
    types: PhantomData<fn() -> T>,
}

struct Pages {
    /// The directory has the handle of each page, or nil. This word is the
    /// handle of the directory and, in the low half, its length.
    directory: AtomicU64,
    shared: bool,
    heap: Mutex<Bump>,
}

impl<T: Word> RecordTable<T> {
    /// A table that one thread uses at a time.
    #[must_use]
    pub const fn private() -> Self {
        Self {
            pages: Pages::new(false),
            types: PhantomData,
        }
    }

    /// A table for many threads.
    #[must_use]
    pub const fn shared() -> Self {
        Self {
            pages: Pages::new(true),
            types: PhantomData,
        }
    }

    /// The entry of `index`, or nil.
    #[inline(always)]
    #[must_use]
    pub fn get(&self, index: u32) -> T {
        // PERF: a page that does not exist is the nil page, which reads as
        // zeros, so only the length of the directory needs a test.
        Fact::at(self.pages.find(index), offset(index)).published()
    }

    /// Sets the entry of `index` when it is still nil. Returns the value that
    /// it then has: all threads get the first one.
    ///
    /// # Panics
    ///
    /// When `value` is nil.
    #[inline]
    pub fn publish(&self, index: u32, value: T) -> T {
        T::from_bits(self.pages.publish(index, value.to_bits()))
    }

    /// Sets the entry of `index`, also to nil or when it has a value.
    ///
    /// # Panics
    ///
    /// When the table is shared: other threads keep what they read there.
    #[inline]
    pub fn set(&self, index: u32, value: T) {
        self.pages.set(index, value.to_bits());
    }

    /// A private table with the same entries.
    #[must_use]
    pub fn copy(&self) -> Self {
        let copy = Self::private();
        let pages = self.pages.directory.load(Relaxed) as u32;
        for first in (0..pages).map(|place| place * PAGE_LEN) {
            if self.pages.find(first) == NIL {
                continue;
            }
            for index in first..=first + (PAGE_LEN - 1) {
                let value = self.get(index);
                if value.to_bits() != NIL {
                    copy.set(index, value);
                }
            }
        }
        copy
    }

    /// The entry of `index` as a fact, for `commit`. It is a place in the
    /// memory of the table, so it ends before the table:
    ///
    /// ```compile_fail,E0505
    /// let table = goport_cell::record::RecordTable::<u32>::shared();
    /// let fact = table.fact(5);
    /// drop(table);
    /// let _ = fact.publish(7);
    /// ```
    ///
    /// ```compile_fail,E0597
    /// let table = goport_cell::record::RecordTable::<u32>::shared();
    /// let fact = table.fact(5);
    /// std::thread::spawn(move || fact.publish(7));
    /// ```
    #[must_use]
    pub fn fact(&self, index: u32) -> FactIn<'_, T> {
        FactIn::at(self.pages.make(index), offset(index))
    }
}

/// The offset of the entry of `index` in its page.
#[inline(always)]
fn offset(index: u32) -> usize {
    (index % PAGE_LEN) as usize * 4
}

impl Pages {
    const fn new(shared: bool) -> Self {
        Self {
            directory: AtomicU64::new(0),
            shared,
            heap: Mutex::new(Bump::new()),
        }
    }

    /// The page of `index`, or nil.
    #[inline(always)]
    fn find(&self, index: u32) -> u32 {
        let directory = self.directory.load(Acquire);
        let place = index >> PAGE_SHIFT;
        if place < directory as u32 {
            raw::load32_acquire((directory >> 32) as u32, place as usize * 4)
        } else {
            NIL
        }
    }

    /// The page of `index`, made when it does not exist.
    #[inline(never)]
    fn make(&self, index: u32) -> u32 {
        let page = self.find(index);
        if page != NIL {
            return page;
        }
        let _all = writers::Shared::new();
        // The lock is for the writers of the directory. So no page gets lost
        // when the directory gets a larger place. An old directory stays: a
        // reader in it finds each page that was there when its read began.
        let heap = self.heap.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.directory.load(Relaxed);
        let (mut directory, len) = ((old >> 32) as u32, old as u32);
        let place = index >> PAGE_SHIFT;
        if place >= len {
            let new_len = (place + 1).next_power_of_two().max(16);
            let new = heap.alloc_bytes(new_len as usize * 4);
            for at in (0..len as usize * 4).step_by(4) {
                raw::store32(new, at, raw::load32(directory, at));
            }
            directory = new;
            let word = u64::from(new) << 32 | u64::from(new_len);
            self.directory.store(word, Release);
        }
        let at = place as usize * 4;
        let page = raw::load32(directory, at);
        if page != NIL {
            return page;
        }
        let page = heap.alloc_bytes(PAGE_LEN as usize * 4);
        raw::store32_release(directory, at, page);
        page
    }

    #[inline(never)]
    fn publish(&self, index: u32, value: u32) -> u32 {
        let page = self.make(index);
        let fact = Fact::<u32>::at(page, offset(index));
        if self.shared {
            return fact.publish(value);
        }
        assert!(is_value(value), "a record is nil");
        let first = fact.published();
        if first != NIL {
            return first;
        }
        raw::store32_release(page, offset(index), value);
        value
    }

    #[inline(never)]
    fn set(&self, index: u32, value: u32) {
        assert!(!self.shared, "a shared record changes");
        assert!(value == NIL || is_value(value), "a record has no value");
        raw::store32_release(self.make(index), offset(index), value);
    }
}
