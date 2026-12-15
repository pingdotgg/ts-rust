//! Go's limit of 5,000,000 instantiations for one expression, in a store. Not
//! in Go.
//!
//! An expression that finds the value of another file did not do its
//! instantiations. Go counts them when that file comes later, or is a file of
//! another checker. So a value that cost many instantiations has a cost
//! (`goport_cell::cost`), and the check of a file adds each cost once, to the
//! expression that reads it first. The sum is what Go counts when the file is
//! the first one of its checker. At the limit the program is checked again as
//! Go does.
//!
//! A computation knows its work from its notes (`goport_cell::frames`): each
//! `PERIOD`th instantiation leaves one with the running computation, and so
//! does the read of a value with a cost. Go begins again at 0 for each
//! expression, also for one inside of a computation. So the notes before it go
//! away, and the cost of a value is the work after the last expression in it.
//! A small value has no cost. So the sum is a little too small when an
//! expression reads many small values that other threads have made.

use crate::checker::frames::Slot;
use crate::checker::store_stats::Stats;
use crate::prelude::*;
use goport_cell::cost::CostId;
use goport_cell::list::Word;

// PERF: with 256, t3-server has 49,000 values with a cost, and one read of 150
// finds one.
const PERIOD: u32 = 256;

/// Go stops an expression here (checker.go:22608).
pub const INSTANTIATION_LIMIT: u32 = 5_000_000;

/// True for each `PERIOD`th number, and for the limit.
// PERF: one test for both, so exact mode pays nothing.
#[inline(always)]
pub fn is_time_to_count(count: u32) -> bool {
    count % PERIOD == INSTANTIATION_LIMIT % PERIOD
}

/// The note of `PERIOD` instantiations. All others are the word of a `CostId`.
const TICK: u32 = 0;

/// What the check of one file knows about costs.
#[derive(Default)]
pub(super) struct Costs {
    /// The costs that it has paid, or made itself.
    known: FxHashSet<CostId>,
    /// The expression that all notes are of (`Checker::expression`), and what
    /// it has paid for the values of other files.
    expression: (u32, u32),
    paid: u32,
    /// `total_instantiation_count` at the last `TICK`.
    ticked: u32,
    /// The costs of private values, by the code of their slot.
    waiting: FxHashMap<u64, CostId>,
    /// A computation looks whether another thread was faster: no read.
    is_off: bool,
}

impl Checker {
    /// It is time to count.
    #[cold]
    pub(super) fn note_instantiations(&mut self) {
        // The last instantiation came from a cache, and did not count.
        let is_new = self.frames.costs.get_mut().ticked != self.total_instantiation_count;
        if is_new {
            self.frames.costs.get_mut().ticked = self.total_instantiation_count;
            self.note(TICK);
            self.test_count();
        }
    }

    /// After `note`.
    fn test_count(&self) {
        let paid = self.frames.costs.borrow().paid;
        let count = self.instantiation_count.saturating_add(paid);
        Stats::add_instantiations(count);
        if count >= INSTANTIATION_LIMIT {
            self.reach_limit();
        }
    }

    /// A number for the expression whose instantiations Go counts now. It
    /// changes when Go sets `instantiationCount` to 0.
    fn expression(&self) -> (u32, u32) {
        let start = (self.total_instantiation_count).wrapping_sub(self.instantiation_count);
        (start, self.infer_memo.checked_expressions)
    }

    /// The notes of an expression that has ended go away.
    fn drop_old_notes(&self) {
        let costs = &mut *self.frames.costs.borrow_mut();
        let expression = self.expression();
        if costs.expression != expression {
            costs.expression = expression;
            costs.paid = 0;
            self.frames.values.drop_notes();
        }
    }

    fn note(&self, note: u32) {
        self.drop_old_notes();
        self.frames.values.note(note);
    }

    /// The running computation reads a value with this cost.
    #[cold]
    pub(super) fn read_cost(&self, id: CostId) {
        if !self.frames.costs.borrow().is_off {
            Stats::add(|stats| &stats.cost_reads, 1);
            self.note(id.word());
            self.pay(id, true);
        }
    }

    /// After `note`. `counts` is false when this file has done the same work
    /// itself.
    fn pay(&self, id: CostId, counts: bool) {
        let mut costs = self.frames.costs.borrow_mut();
        let mut steps = 0;
        let mut open = vec![id];
        while let Some(id) = open.pop() {
            if costs.known.insert(id) {
                steps += id.get().steps;
                open.extend_from_slice(&id.get().parts);
            }
        }
        if counts && steps > 0 {
            costs.paid = costs.paid.saturating_add(steps);
            drop(costs);
            self.test_count();
        }
    }

    /// The running computation ends with `value`. Gives back the cost of the
    /// value when it took many instantiations, or has read a value with a cost.
    #[inline]
    pub(super) fn end_cost<S: Slot>(&mut self, slot: S, value: S::Value) -> Option<CostId> {
        if !self.frames.values.has_notes() || value.to_bits() == 0 || !slot.keeps_cost(self) {
            return None;
        }
        self.make_cost(value.to_bits())
    }

    #[cold]
    fn make_cost(&mut self, value: u32) -> Option<CostId> {
        if self.frames.values.low() == 0 {
            // No other file gets the value.
            return None;
        }
        self.drop_old_notes();
        let mut notes = self.frames.values.take_notes();
        let all = notes.len();
        notes.retain(|&note| note != TICK);
        let ticks = (all - notes.len()) as u32;
        if notes.is_empty() && ticks < 2 {
            for _ in 0..ticks {
                self.note(TICK);
            }
            return None;
        }
        notes.sort_unstable();
        notes.dedup();
        let parts = notes.into_iter().filter_map(CostId::of).collect();
        let id = CostId::new(value, ticks * PERIOD, parts)?;
        Stats::add(|stats| &stats.costs, 1);
        self.frames.costs.get_mut().known.insert(id);
        Some(id)
    }

    /// The computation has ended. The one around it has read the value.
    #[inline]
    pub(super) fn note_cost(&self, cost: Option<CostId>) {
        if let Some(id) = cost {
            self.note(id.word());
        }
    }

    /// The computation of this slot is lost. Its work was the same as the one
    /// of the winner.
    pub(super) fn take_cost<S: Slot>(&mut self, slot: S) {
        if let Some(id) = slot.cost(self) {
            self.note(id.word());
            self.pay(id, false);
        }
    }

    /// The private value of the slot with this code has a cost.
    pub(super) fn keep_cost(&mut self, code: u64, cost: Option<CostId>) {
        if let Some(id) = cost {
            self.frames.costs.get_mut().waiting.insert(code, id);
        }
    }

    /// The running computation reads the private value of the slot.
    pub(super) fn read_private_cost(&self, code: u64) {
        let id = self.frames.costs.borrow().waiting.get(&code).copied();
        self.note_cost(id);
    }

    /// The word for the slot of a private value that is final now.
    pub(super) fn word_with_cost(&mut self, code: u64, value: u32) -> u32 {
        let waiting = &mut self.frames.costs.get_mut().waiting;
        if waiting.is_empty() {
            return value;
        }
        let id = waiting.remove(&code);
        // The slot can have got another value since then.
        let id = id.filter(|id| id.get().value == value);
        id.map_or(value, CostId::word)
    }

    /// Looks at a slot, but nothing uses the value.
    pub(super) fn without_costs<T>(&self, look: impl FnOnce() -> T) -> T {
        let old = std::mem::replace(&mut self.frames.costs.borrow_mut().is_off, true);
        let result = look();
        self.frames.costs.borrow_mut().is_off = old;
        result
    }
}
