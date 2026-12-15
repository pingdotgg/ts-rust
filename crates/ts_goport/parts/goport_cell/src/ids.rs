//! Dense numbers for objects of the heap, for side tables that are arrays.

use crate::heap::raw;
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

/// The numbers that a thread takes at a time. The ids that one thread gives
/// are near each other: a page of an `IndexTable` (64 ids) holds what one
/// thread uses, and so does a cache line of its directory (16 pages).
const BLOCK: u32 = 1024;

/// A counter of ids for one kind of object. An id is given on first use and
/// is never used again. 0 is an object without an id.
pub struct Ids(AtomicU32);

/// The part of an `Ids` that one thread took: the next id and the number of
/// ids left.
pub type IdBlock = Cell<(u32, u32)>;

impl Default for Ids {
    fn default() -> Self {
        Self::new()
    }
}

impl Ids {
    #[must_use]
    pub const fn new() -> Self {
        // The first block starts at `BLOCK`: 0 is no id.
        Self(AtomicU32::new(BLOCK))
    }

    /// The next id of `block`, for an object without an id that no other
    /// thread knows.
    ///
    /// # Panics
    ///
    /// When all 4 G ids are used: two objects with one id would mix their
    /// data.
    #[inline]
    pub fn next(&self, block: &IdBlock) -> u32 {
        let (mut next, mut left) = block.get();
        if left == 0 {
            (next, left) = self.next_block();
        }
        block.set((next + 1, left - 1));
        next
    }

    #[cold]
    #[inline(never)]
    fn next_block(&self) -> (u32, u32) {
        let next = self.0.fetch_add(BLOCK, Ordering::Relaxed);
        if next == 0 {
            // The next call must stop here too.
            self.0.store(0, Ordering::Relaxed);
            panic!("all ids are used");
        }
        (next, BLOCK)
    }

    /// The id of object `h`, which the word at `offset` holds. When it has
    /// none, it gets the next id of `block`. An id that loses the race of two
    /// threads is not used.
    #[cold]
    #[inline(never)]
    pub fn give(&self, block: &IdBlock, h: u32, offset: usize) -> u32 {
        raw::publish32(h, offset, self.next(block))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heap::Bump;

    #[test]
    fn each_object_gets_one_id() {
        static IDS: Ids = Ids::new();
        let heap = Bump::new();
        let objects: Vec<u32> = (0..200).map(|_| heap.alloc_bytes(8)).collect();
        let ids = |objects: &[u32]| {
            let block = IdBlock::default();
            objects
                .iter()
                .map(|&h| IDS.give(&block, h, 4))
                .collect::<Vec<_>>()
        };
        let (mut first, second) = std::thread::scope(|scope| {
            let other = scope.spawn(|| ids(&objects));
            (ids(&objects), other.join().expect("thread"))
        });
        assert_eq!(first, second);
        first.sort_unstable();
        first.dedup();
        assert_eq!(first.len(), objects.len());
        assert!(first[0] >= BLOCK && first[199] < 3 * BLOCK);
    }
}
