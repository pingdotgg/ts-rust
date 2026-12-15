//! Dense numbers for objects of the heap, for side tables that are arrays.

use crate::heap::{self, raw};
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

    /// The id of object `h`, which the word at `offset` holds. When it has
    /// none, it gets the next id of `block`.
    #[cold]
    #[inline(never)]
    pub fn give(&self, block: &IdBlock, h: u32, offset: usize) -> u32 {
        let next = self.next(block);
        let id = raw::publish32(h, offset, next);
        if id == next {
            use_one(block);
        }
        id
    }

    /// `give` for a new object that only this thread can see.
    // PERF: a plain store. `give` needs a locked instruction, which waits
    // for all stores before it: about 80 cycles in the checker.
    #[inline]
    pub fn give_new(&self, block: &IdBlock, h: u32, offset: usize) {
        raw::store32(h, offset, self.next(block));
        use_one(block);
    }

    /// The next id of `block`.
    #[inline]
    fn next(&self, block: &IdBlock) -> u32 {
        if block.get().1 == 0 {
            self.refill(block);
        }
        block.get().0
    }

    #[cold]
    #[inline(never)]
    fn refill(&self, block: &IdBlock) {
        let next = self.0.fetch_add(BLOCK, Ordering::Relaxed);
        if next == 0 {
            // Two objects with one id would mix their data.
            heap::fail(&"all ids are used");
        }
        block.set((next, BLOCK));
    }
}

#[inline]
fn use_one(block: &IdBlock) {
    let (next, left) = block.get();
    block.set((next + 1, left - 1));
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
        let (block, new) = (IdBlock::default(), heap.alloc_bytes(8));
        IDS.give_new(&block, new, 4);
        let id = IDS.give(&block, new, 4);
        assert!(id > first[199] && id.is_multiple_of(BLOCK));
    }
}
