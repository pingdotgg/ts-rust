//! `IndexTable`: a `u32` for each dense index, for the links of a checker.

use crate::heap::{Bump, NIL, raw};
use std::cell::UnsafeCell;

/// log2 of the entries of a page.
const PAGE_SHIFT: u32 = 6;
const PAGE_LEN: u32 = 1 << PAGE_SHIFT;

/// A map from a dense index to a `u32`: a handle or a small value. An entry
/// that was not set reads as 0. The pages are in the `Bump` of the owner and
/// exist only where an entry was set.
#[derive(Default)]
pub struct IndexTable {
    /// The page of each `PAGE_LEN` indexes, or `NIL`.
    pages: UnsafeCell<Vec<u32>>,
}

#[allow(unsafe_code)]
impl IndexTable {
    #[inline(always)]
    #[must_use]
    pub fn get(&self, index: u32) -> u32 {
        // SAFETY: a table has one thread, and `set`, the only method that
        // changes `pages`, does not call out and does not run now.
        let pages = unsafe { &*self.pages.get() };
        // PERF: a page that does not exist is the nil page, which reads as
        // zeros, so only the length needs a test.
        let page = pages
            .get((index >> PAGE_SHIFT) as usize)
            .copied()
            .unwrap_or(NIL);
        raw::load32(page, (index % PAGE_LEN) as usize * 4)
    }

    // PERF: one copy for all tables. A checker sets an entry once and reads
    // it about 5 times.
    #[inline(never)]
    pub fn set(&self, heap: &Bump, index: u32, value: u32) {
        // SAFETY: as in `get`: no other reference to `pages` lives.
        let pages = unsafe { &mut *self.pages.get() };
        let at = (index >> PAGE_SHIFT) as usize;
        if at >= pages.len() {
            pages.resize(at + 1, NIL);
        }
        let page = &mut pages[at];
        if *page == NIL {
            *page = heap.alloc_bytes(PAGE_LEN as usize * 4);
        }
        raw::store32(*page, (index % PAGE_LEN) as usize * 4, value);
    }

    /// A copy with its pages in `heap`.
    #[must_use]
    pub fn copy(&self, heap: &Bump) -> Self {
        let copy = |&page: &u32| {
            if page == NIL {
                return NIL;
            }
            let new = heap.alloc_bytes(PAGE_LEN as usize * 4);
            for i in 0..PAGE_LEN as usize {
                raw::store32(new, i * 4, raw::load32(page, i * 4));
            }
            new
        };
        // SAFETY: as in `get`.
        let pages = unsafe { &*self.pages.get() };
        Self {
            pages: UnsafeCell::new(pages.iter().map(copy).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_that_was_not_set_is_zero() {
        let heap = Bump::new();
        let table = IndexTable::default();
        assert_eq!(table.get(0), 0);
        assert_eq!(table.get(u32::MAX), 0);
        table.set(&heap, 200, 7);
        assert_eq!(
            [199, 200, 201, 200 - 64, 200 + 64, 1 << 20].map(|i| table.get(i)),
            [0, 7, 0, 0, 0, 0]
        );
        table.set(&heap, 1 << 20, 8);
        let copy = table.copy(&heap);
        table.set(&heap, 200, 0);
        assert_eq!([200, 1 << 20].map(|i| table.get(i)), [0, 8]);
        assert_eq!([200, 1 << 20].map(|i| copy.get(i)), [7, 8]);
    }
}
