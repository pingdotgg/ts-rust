//! Go's limit of 5,000,000 instantiations for one expression, in a store. Not
//! in Go.
//!
//! An expression that finds the value of another file did not do its
//! instantiations. Go counts them when that file comes later, or is a file of
//! another checker. So a value that cost many instantiations has a cost
//! (`goport_cell::cost`), and the check of a file adds the cost of each slot
//! once, to the expression that reads it first. The sum is what Go counts when
//! the file is the first one of its checker. At the limit the program is
//! checked again as Go does.
//!
//! A slot can have two costs: two threads computed its value at the same time,
//! and each made other values with its own. So a file knows the slots that it
//! has paid for, and not the costs.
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
use goport_cell::cost::{CostId, value_of};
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

const RECENT: usize = 64;

/// What the check of one file knows about costs.
pub(super) struct Costs {
    /// The slots whose cost the file has paid, or made itself.
    known: FxHashSet<u64>,
    /// Costs of slots in `known`, each at the place of its number.
    // PERF: a file reads most costs many times.
    recent: [u32; RECENT],
    /// The expression that all notes are of (`Checker::expression`), and what
    /// it has paid for the values of other files.
    expression: (u32, u32),
    paid: u32,
    /// `total_instantiation_count` at the last `TICK`.
    ticked: u32,
    /// `Checker::cost_reads`.
    reads: u64,
}

impl Default for Costs {
    fn default() -> Self {
        Self {
            known: FxHashSet::default(),
            recent: [0; RECENT],
            expression: (0, 0),
            paid: 0,
            ticked: 0,
            reads: 0,
        }
    }
}

impl Costs {
    /// All costs are new again, for the check of another file.
    pub(super) fn forget(&mut self) {
        self.known.clear();
        self.recent = [0; RECENT];
    }

    fn recent(&mut self, id: CostId) -> &mut u32 {
        &mut self.recent[id.word() as usize % RECENT]
    }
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
        if self.is_canceled() {
            // The program is checked again, so nobody needs the rest of this
            // statement. It can have millions of steps before it.
            self.instantiation_count = INSTANTIATION_LIMIT;
        }
    }

    /// A memo has the result of `n` instantiations that Go does here.
    #[inline]
    pub(crate) fn add_instantiations(&mut self, n: u32) {
        let first = self.instantiation_count;
        self.instantiation_count += n;
        self.total_instantiation_count += n;
        if self.has_frames() {
            // The numbers below `count` where it was time to count.
            let times = |count| (count + PERIOD - 1 - INSTANTIATION_LIMIT % PERIOD) / PERIOD;
            for _ in times(first)..times(first + n) {
                self.note(TICK);
                self.test_count();
            }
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

    /// The running computation reads the value of `slot`, which has this cost.
    #[cold]
    pub(super) fn read_cost<S: Slot>(&self, slot: S, id: CostId) {
        Stats::add(|stats| &stats.cost_reads, 1);
        self.note(id.word());
        // Another thread was faster than this one, which has done the work,
        // too.
        let is_own = self.frames.values.place(slot.code()).is_some();
        self.pay(id, !is_own);
    }

    /// Moves when a value with a cost is read. Each file must pay for it. So a
    /// memo that lives longer than the check of a file gives work with such a
    /// read only to the same file.
    #[inline]
    pub(super) fn cost_reads(&self) -> u64 {
        if self.has_frames() {
            self.frames.costs.borrow().reads
        } else {
            0
        }
    }

    /// A memo gives work that has read a value with a cost.
    #[cold]
    pub(super) fn repeat_cost_read(&self) {
        self.frames.costs.borrow_mut().reads += 1;
    }

    /// After `note`. `counts` is false when this file has done the same work
    /// itself.
    fn pay(&self, id: CostId, counts: bool) {
        let mut costs = self.frames.costs.borrow_mut();
        costs.reads += 1;
        let recent = costs.recent(id);
        if *recent == id.word() {
            return;
        }
        *recent = id.word();
        let mut steps = 0;
        let mut parts = Vec::new();
        let mut next = Some(id);
        while let Some(id) = next {
            let cost = id.get();
            if costs.known.insert(cost.slot) {
                steps += cost.steps;
                parts.extend_from_slice(&cost.parts);
            }
            next = parts.pop();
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
        self.make_cost(slot.code(), value.to_bits())
    }

    #[cold]
    fn make_cost(&mut self, slot: u64, value: u32) -> Option<CostId> {
        self.frames.costs.get_mut().known.insert(slot);
        if self.frames.values.low() == 0 {
            // No other file gets the value.
            return None;
        }
        self.drop_old_notes();
        // One `TICK` says little: the value can have taken one step. So it
        // stays with the computation around this one.
        if !self.frames.values.has_notes() || self.frames.values.has_only_note(TICK) {
            return None;
        }
        let mut notes = self.frames.values.take_notes();
        let all = notes.len();
        notes.retain(|&note| note != TICK);
        let ticks = (all - notes.len()) as u32;
        notes.sort_unstable();
        notes.dedup();
        let parts = notes.into_iter().filter_map(CostId::of).collect();
        Stats::add(|stats| &stats.costs, 1);
        CostId::new(value, slot, ticks * PERIOD, parts)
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
        let mut cost = None;
        let _ = self.look(slot, |id| cost = Some(id));
        if let Some(id) = cost {
            self.note(id.word());
            self.pay(id, false);
        }
    }

    /// The running computation reads a private value, which has this word.
    // PERF: a word with a cost is larger than all others, so this is one test.
    #[inline]
    pub(super) fn read_word(&self, word: u32) -> u32 {
        self.note_cost(CostId::of(word));
        value_of(word)
    }
}
