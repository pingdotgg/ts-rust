//! What it took to compute a value, for a limit on the work of a reader.
//!
//! Go stops an expression after a number of steps. A thread that finds the
//! value of another thread did not do its steps, so it must add them, once.
//! A value that took many steps has a [`Cost`]: the steps of its own
//! computation, and the other values with a cost that it has read. So a reader
//! can add each part once. They are in their order, with a mark where Go begins
//! to count at 0 again.
//!
//! The fact of such a value has the number of the cost as its word. These
//! numbers are next to `BUSY`, larger than all handles. So the fast path of a
//! read has no test more, and the slow one finds the value in the cost.

use crate::fact::{BUSY, NIL};
use crate::store_only::HAS_STORE;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The most costs of a process.
const LEN: u32 = 1 << 22;
const CHUNK: usize = 1 << 12;
const CHUNKS: usize = LEN as usize / CHUNK;

/// The words from here to `BUSY` are costs. The heap gives no such handle.
pub(crate) const FIRST: u32 = if HAS_STORE { BUSY - LEN } else { BUSY };

/// The largest number that is a value and no cost.
pub const MAX_VALUE: u32 = FIRST - 1;

/// See the head of this file.
#[derive(Debug)]
pub struct Cost {
    pub value: u32,
    /// The slot of the value. Two threads can compute it at the same time, and
    /// then it has two costs. A reader adds one of them.
    pub slot: u64,
    /// What the computation has done, in its order: a number of steps, the word
    /// of a `CostId`, or `RESTART`.
    pub parts: Box<[u32]>,
    /// All steps of `parts`, at most. A part of two parts counts twice.
    pub total: u32,
}

/// Go begins to count at 0 here.
pub const RESTART: u32 = 0;

/// The steps of a part of a cost, at most.
#[must_use]
pub fn total_of(part: u32) -> u32 {
    CostId::of(part).map_or(part, |id| id.get().total)
}

/// The number of a cost. It is a word that a fact can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CostId(u32);

type Chunk = Box<[OnceLock<Cost>]>;
static COSTS: [OnceLock<Chunk>; CHUNKS] = [const { OnceLock::new() }; CHUNKS];
static NEXT: AtomicU32 = AtomicU32::new(0);

impl CostId {
    /// `None` after some millions of them: then the value has no cost.
    ///
    /// # Panics
    ///
    /// When `value` is nil.
    #[must_use]
    pub fn new(value: u32, slot: u64, parts: Vec<u32>) -> Option<Self> {
        assert!(value != NIL && value < FIRST, "only a value has a cost");
        let total = parts
            .iter()
            .fold(0, |sum: u32, &part| sum.saturating_add(total_of(part)));
        let number = NEXT.fetch_add(1, Relaxed);
        if number >= LEN {
            NEXT.store(LEN, Relaxed);
            return None;
        }
        let at = number as usize;
        let chunk = COSTS[at / CHUNK].get_or_init(|| (0..CHUNK).map(|_| OnceLock::new()).collect());
        let cost = Cost {
            value,
            slot,
            parts: parts.into(),
            total,
        };
        chunk[at % CHUNK].set(cost).expect("each number comes once");
        Some(Self(FIRST + number))
    }

    /// The cost that this word of a fact says.
    #[inline]
    #[must_use]
    pub fn of(word: u32) -> Option<Self> {
        (FIRST..BUSY).contains(&word).then_some(Self(word))
    }

    #[must_use]
    pub fn word(self) -> u32 {
        self.0
    }

    fn number(self) -> usize {
        (self.0 - FIRST) as usize
    }

    /// # Panics
    ///
    /// Never: only `new` makes a number.
    #[must_use]
    pub fn get(self) -> &'static Cost {
        let at = self.number();
        let chunk = COSTS[at / CHUNK].get().expect("the number of a cost");
        chunk[at % CHUNK].get().expect("the number of a cost")
    }
}

/// The value that a fact with this word has.
#[inline]
#[must_use]
pub fn value_of(word: u32) -> u32 {
    CostId::of(word).map_or(word, |id| id.get().value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fact_with_a_cost_has_its_value() {
        let part = CostId::new(7, 1, vec![100]).unwrap();
        let id = CostId::new(9, 2, vec![50, part.word(), RESTART, 1]).unwrap();
        assert_eq!(CostId::of(id.word()), Some(id));
        assert_eq!((value_of(id.word()), value_of(9)), (9, 9));
        assert_eq!((id.get().total, part.get().total), (151, 100));
        assert_eq!(
            [CostId::of(NIL), CostId::of(BUSY), CostId::of(9)],
            [None; 3]
        );
    }
}
