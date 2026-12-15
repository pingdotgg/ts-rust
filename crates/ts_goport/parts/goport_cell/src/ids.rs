//! Dense numbers for objects of the heap, for side tables that are arrays.

use crate::heap::raw;
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

/// The numbers that a thread takes at a time. The ids that one thread gives
/// are near each other, so a page of a side table holds what one thread uses.
const BLOCK: u32 = 64;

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
        Self(AtomicU32::new(1))
    }

    /// The id of object `h`, which the word at `offset` holds. When it has
    /// none, it gets the next id of `block`.
    #[cold]
    #[inline(never)]
    pub fn give(&self, block: &IdBlock, h: u32, offset: usize) -> u32 {
        let (mut next, mut left) = block.get();
        if left == 0 {
            next = self.0.fetch_add(BLOCK, Ordering::Relaxed);
            left = BLOCK;
        }
        let id = raw::publish32(h, offset, next);
        if id == next {
            (next, left) = (next + 1, left - 1);
        }
        block.set((next, left));
        id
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
        assert!(first[0] > 0 && first[199] <= 5 * BLOCK);
    }
}
