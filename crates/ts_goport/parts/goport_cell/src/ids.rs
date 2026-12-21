//! Dense numbers for objects of the heap, for side tables that are arrays.

use crate::heap::{self, raw};
use crate::reuse::{self, Reuse};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The numbers that a thread takes at a time. The ids that one thread gives
/// are near each other: a page of an `IndexTable` (64 ids) holds what one
/// thread uses, and so does a cache line of its directory (16 pages).
const BLOCK: u32 = 1024;

/// The ids for one kind of object. An id is given on first use. It is never
/// used again, but for the ids of an `OwnedIds`. 0 is an object without an id.
pub struct Ids {
    next: AtomicU32,
    /// The first ids of the blocks that came back (`free`).
    blocks: Mutex<Vec<u32>>,
}

/// The part of an `Ids` that one thread took: the next id and the number of
/// ids left.
pub type IdBlock = Cell<(u32, u32)>;

/// The ids of the objects of one owner. No other object has an id of its
/// blocks, so these can be used again with the memory of the owner
/// (`Ids::free`).
#[derive(Default)]
pub struct OwnedIds {
    last: IdBlock,
    /// The first id of each block.
    pub blocks: RefCell<Vec<u32>>,
}

impl Default for Ids {
    fn default() -> Self {
        Self::new()
    }
}

impl Ids {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            // The first block starts at `BLOCK`: 0 is no id.
            next: AtomicU32::new(BLOCK),
            blocks: Mutex::new(Vec::new()),
        }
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

    /// `give_new` with an id of `owned`.
    pub fn give_owned(&self, owned: &OwnedIds, h: u32, offset: usize) {
        if owned.last.get().1 == 0 {
            owned.blocks.borrow_mut().push(self.refill(&owned.last));
        }
        self.give_new(&owned.last, h, offset);
    }

    /// Other objects can get the ids of `blocks` (`OwnedIds::blocks`) from now
    /// on. Call it with the end of the memory of the objects: a side table that
    /// has an entry for one of them must not be read again.
    pub fn free(&self, blocks: &mut Vec<u32>) {
        match reuse::mode() {
            Reuse::Never | Reuse::Fill => return,
            _ => self.free_blocks().append(blocks),
        }
        // The nodes of the next version of a file get the ids of the last one.
        if reuse::mode() == Reuse::Now {
            self.free_blocks().sort_unstable_by(|a, b| b.cmp(a));
        }
    }

    fn free_blocks(&self) -> MutexGuard<'_, Vec<u32>> {
        self.blocks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next id of `block`.
    #[inline]
    fn next(&self, block: &IdBlock) -> u32 {
        if block.get().1 == 0 {
            self.refill(block);
        }
        block.get().0
    }

    /// A new block for `block`. Gives its first id.
    #[cold]
    #[inline(never)]
    fn refill(&self, block: &IdBlock) -> u32 {
        let free = self.free_blocks().pop();
        let next = free.unwrap_or_else(|| self.next.fetch_add(BLOCK, Ordering::Relaxed));
        if next == 0 {
            // Two objects with one id would mix their data.
            heap::fail(&"all ids are used");
        }
        block.set((next, BLOCK));
        next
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

    /// The blocks of an owner are used again after `free`, and only then.
    #[test]
    fn owned_ids_come_back() {
        let ids = Ids::new();
        let heap = Bump::new();
        let owner = |objects: u32| {
            let owned = OwnedIds::default();
            for _ in 0..objects {
                let h = heap.alloc_bytes(8);
                ids.give_owned(&owned, h, 4);
                assert!(raw::load32(h, 4) >= BLOCK);
            }
            owned.blocks.into_inner()
        };
        let mut first = owner(2 * BLOCK + 1);
        assert_eq!(first, [1, 2, 3].map(|i| i * BLOCK));
        assert_eq!(owner(1), [4 * BLOCK]);
        ids.free(&mut first);
        let mut again = owner(4 * BLOCK);
        again.sort_unstable();
        assert_eq!(again, [1, 2, 3, 5].map(|i| i * BLOCK));
    }
}
