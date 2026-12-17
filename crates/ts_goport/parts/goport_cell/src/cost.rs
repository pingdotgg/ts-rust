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
//!
//! In the same way a value says what its computation has asked for, when the
//! reader must know that. Such a cost can have no steps.

use crate::fact::{BUSY, NIL};
use crate::store_only::HAS_STORE;
use rustc_hash::FxHashSet;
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
    /// `total_of(parts)`.
    total: u32,
    /// What the computation has asked for, as in `Frames::asks`.
    pub asks: u32,
    /// `has_finds(parts)`.
    pub has_finds: bool,
}

/// Go begins to count at 0 here.
pub const RESTART: u32 = 0;

/// A part from 1 to here is no number of steps. Its bits say what the computation
/// has found. No computation has so few steps.
pub const FINDS: u32 = 7;

/// Does one of these parts of a cost say what a computation has found, or a part
/// of the other costs?
pub fn has_finds(mut parts: impl Iterator<Item = u32>) -> bool {
    parts.any(|part| match CostId::of(part) {
        Some(id) => id.get().has_finds,
        None => part != RESTART && part <= FINDS,
    })
}

/// `total_of` does not count further.
pub const MANY: u32 = 1 << 16;

/// `total_of` looks at this number of costs. When there are more, it says
/// `MANY`.
const WALK: usize = 16;

/// The steps of all these parts of a cost, or `MANY` when there are more.
// PERF: the walk, which counts a part of two parts once, is only for a sum that
// goes over the limit here.
#[must_use]
pub fn total_of(parts: impl Iterator<Item = u32> + Clone) -> u32 {
    let (mut sum, mut costs) = (0_u32, 0);
    for part in parts.clone() {
        let mut total = part;
        if let Some(id) = CostId::of(part) {
            total = id.get().total;
            costs += 1;
        }
        if total >= MANY {
            return MANY;
        }
        sum = sum.saturating_add(total);
    }
    if sum < MANY || costs < 2 {
        return sum.min(MANY);
    }
    let mut known = FxHashSet::default();
    let mut open: Vec<u32> = parts.collect();
    sum = 0;
    while let Some(part) = open.pop() {
        if let Some(id) = CostId::of(part) {
            let cost = id.get();
            if known.insert(cost.slot) {
                if known.len() > WALK {
                    return MANY;
                }
                open.extend_from_slice(&cost.parts);
            }
        } else {
            sum += part;
            if sum >= MANY {
                return MANY;
            }
        }
    }
    sum
}

/// The number of a cost. It is a word that a fact can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CostId(u32);

type Chunk = Box<[OnceLock<Cost>]>;
static COSTS: [OnceLock<Chunk>; CHUNKS] = [const { OnceLock::new() }; CHUNKS];
static NEXT: AtomicU32 = AtomicU32::new(0);

/// Does this process have few costs left? None is free again before its end. So
/// after some hundred rebuilds of a `--watch`, a program must do without them.
#[must_use]
pub fn are_scarce() -> bool {
    HAS_STORE && NEXT.load(Relaxed) > LEN / 2
}

impl CostId {
    /// `None` after some millions of them: then the value has no cost.
    ///
    /// # Panics
    ///
    /// When `value` is nil.
    #[must_use]
    pub fn new(value: u32, slot: u64, parts: Vec<u32>, asks: u32) -> Option<Self> {
        assert!(value != NIL && value < FIRST, "only a value has a cost");
        let total = total_of(parts.iter().copied());
        let has_finds = has_finds(parts.iter().copied());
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
            asks,
            has_finds,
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
    #[inline]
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
        let part = CostId::new(7, 1, vec![100], 0).unwrap();
        let id = CostId::new(9, 2, vec![50, part.word(), RESTART, 10], 3).unwrap();
        assert_eq!(CostId::of(id.word()), Some(id));
        assert_eq!((value_of(id.word()), value_of(9)), (9, 9));
        assert_eq!((id.get().total, part.get().total), (160, 100));
        let found = CostId::new(8, 3, vec![id.word(), FINDS], 0).unwrap();
        let outer = CostId::new(8, 4, vec![100, found.word()], 0).unwrap();
        assert_eq!((id.get().has_finds, found.get().has_finds), (false, true));
        assert!(outer.get().has_finds, "a part of it has found something");
        let many = [id.word(), part.word(), MANY - 160];
        assert_eq!(total_of(many[..2].iter().copied()), 260, "at most");
        assert_eq!(total_of(many.iter().copied()), MANY);
        let fewer = [many[0], many[1], MANY - 161];
        assert_eq!(total_of(fewer.into_iter()), MANY - 1);
        assert_eq!(
            [CostId::of(NIL), CostId::of(BUSY), CostId::of(9)],
            [None; 3]
        );
    }
}
