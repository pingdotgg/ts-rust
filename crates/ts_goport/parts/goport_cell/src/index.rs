//! `IndexTable`: a `u32` for each id, for the links of a checker.

use crate::heap::{Bump, NIL, raw};
use std::cell::Cell;

/// log2 of the entries of a page.
const PAGE_SHIFT: u32 = 6;
const PAGE_LEN: u32 = 1 << PAGE_SHIFT;
/// The pages of the first directory: 4 KiB.
const FIRST_LEN: u32 = 1024;

/// A map from an id (`ids::Ids`) or another index to a `u32`: a handle or a
/// small value. An entry that was not set reads as 0. The entries are in
/// pages, which exist only where an entry was set. All memory comes from the
/// `Bump` of the owner.
///
/// Index 0 is an object without an id. It has no entry: `set` does nothing.
// PERF: the directory is a heap object too. The system gives memory only to
// the part of it that is used, so the size of the largest index costs
// nothing. In a language server the ids grow with each edit.
#[derive(Default)]
pub struct IndexTable {
    /// The page of each `PAGE_LEN` indexes, or `NIL`.
    pages: Cell<u32>,
    /// The entries of `pages`.
    len: Cell<u32>,
}

impl IndexTable {
    #[inline(always)]
    #[must_use]
    pub fn get(&self, index: u32) -> u32 {
        let number = index >> PAGE_SHIFT;
        // PERF: a page that does not exist is the nil page, which reads as
        // zeros, so only the length needs a test.
        let page = if number < self.len.get() {
            raw::load32(self.pages.get(), number as usize * 4)
        } else {
            NIL
        };
        raw::load32(page, (index % PAGE_LEN) as usize * 4)
    }

    // PERF: one copy for all tables. A checker sets an entry once and reads
    // it about 5 times.
    #[inline(never)]
    pub fn set(&self, heap: &Bump, index: u32, value: u32) {
        if index == 0 {
            return;
        }
        let number = index >> PAGE_SHIFT;
        if number >= self.len.get() {
            self.grow(heap, number + 1);
        }
        let mut page = raw::load32(self.pages.get(), number as usize * 4);
        if page == NIL {
            page = heap.alloc_bytes(PAGE_LEN as usize * 4);
            raw::store32(self.pages.get(), number as usize * 4, page);
        }
        raw::store32(page, (index % PAGE_LEN) as usize * 4, value);
    }

    #[cold]
    fn grow(&self, heap: &Bump, need: u32) {
        let len = need.next_power_of_two().max(FIRST_LEN);
        let pages = heap.alloc_bytes(len as usize * 4);
        for i in 0..self.len.get() as usize {
            let page = raw::load32(self.pages.get(), i * 4);
            if page != NIL {
                raw::store32(pages, i * 4, page);
            }
        }
        self.pages.set(pages);
        self.len.set(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_that_was_not_set_is_zero() {
        let heap = Bump::new();
        let table = IndexTable::default();
        assert_eq!([0, 200, u32::MAX].map(|i| table.get(i)), [0; 3]);
        table.set(&heap, 200, 7);
        assert_eq!(
            [199, 200, 201, 200 - 64, 200 + 64, 1 << 20].map(|i| table.get(i)),
            [0, 7, 0, 0, 0, 0]
        );
        // A larger directory keeps the pages.
        table.set(&heap, 1 << 20, 8);
        table.set(&heap, 201, 9);
        assert_eq!([200, 201, 1 << 20].map(|i| table.get(i)), [7, 9, 8]);
        table.set(&heap, 200, 0);
        assert_eq!([200, 201, (1 << 20) + 1].map(|i| table.get(i)), [0, 9, 0]);
    }

    #[test]
    fn an_object_without_an_id_has_no_entry() {
        let heap = Bump::new();
        let table = IndexTable::default();
        table.set(&heap, 5, 6);
        table.set(&heap, 0, 7);
        assert_eq!([0, 5].map(|i| table.get(i)), [0, 6]);
    }
}
