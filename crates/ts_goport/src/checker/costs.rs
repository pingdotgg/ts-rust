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
//! expression, also for one inside of a computation, as a literal type. What
//! the computation has done before that counts for who asks for the value, and
//! he goes on with the work after it. So a cost has its work in order, with a
//! `RESTART` at each such place. When there are fewer than `MANY` steps before
//! it, they go away: the sum can be too small by these once, because it begins
//! at 0 then.
//! A small value has no cost. So the sum is a little too small when an
//! expression reads many small values that other threads have made.

use crate::checker::frames::Slot;
use crate::checker::store_stats::Stats;
use crate::prelude::*;
use goport_cell::cost::{CostId, MANY, RESTART, total_of, value_of};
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

/// The note of `PERIOD` instantiations. A note is a part of a `Cost`.
const TICK: u32 = PERIOD;

const RECENT: usize = 64;

/// What the check of one file knows about costs.
pub(super) struct Costs {
    /// The slots whose cost the file has paid, or made itself.
    known: FxHashSet<u64>,
    /// Costs of slots in `known`, each at the place of its number.
    // PERF: a file reads most costs many times.
    recent: [u32; RECENT],
    /// The expression that the last notes are of (`Checker::expression`), and
    /// what it has paid for the values of other files. Less than 0 when Go has
    /// begun at 0 again in one of these.
    expression: (u32, u32),
    paid: i64,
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
        if self.count_work(PERIOD / 16) || self.is_canceled() {
            // Nobody needs the rest of a guess without an answer, or of this
            // statement when the program is checked again. It can have millions
            // of steps before it.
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
        self.test_limit(i64::from(self.instantiation_count) + paid);
    }

    fn test_limit(&self, count: i64) {
        Stats::add_instantiations(u32::try_from(count).unwrap_or(u32::MAX));
        if count >= i64::from(INSTANTIATION_LIMIT) {
            self.reach_limit();
        }
    }

    /// A number for the expression whose instantiations Go counts now. It
    /// changes when Go sets `instantiationCount` to 0.
    fn expression(&self) -> (u32, u32) {
        let start = (self.total_instantiation_count).wrapping_sub(self.instantiation_count);
        (start, self.infer_memo.checked_expressions)
    }

    /// The notes of an expression that has ended are not of this one.
    fn end_old_notes(&self) {
        let costs = &mut *self.frames.costs.borrow_mut();
        let expression = self.expression();
        if costs.expression != expression {
            costs.expression = expression;
            costs.paid = 0;
            (self.frames.values).mark_notes(RESTART, |notes| {
                total_of(notes.iter().map(|&(_, note)| note)) == MANY
            });
        }
    }

    fn note(&self, note: u32) {
        self.end_old_notes();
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
        let own = i64::from(self.instantiation_count);
        let (mut count, mut most) = (own + costs.paid, 0);
        // The next part is the last one.
        let mut parts = Vec::new();
        let mut next = id.word();
        loop {
            if let Some(id) = CostId::of(next) {
                let cost = id.get();
                if costs.known.insert(cost.slot) {
                    parts.extend(cost.parts.iter().rev());
                }
            } else if next == RESTART {
                count = 0;
            } else {
                count += i64::from(next);
                most = most.max(count);
            }
            let Some(part) = parts.pop() else { break };
            next = part;
        }
        if counts {
            costs.paid = count - own;
            drop(costs);
            self.test_limit(most);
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
        self.end_old_notes();
        // One `TICK` says little: the value can have taken one step. So it
        // stays with the computation around this one.
        if !self.frames.values.has_notes() || self.frames.values.has_only_note(TICK) {
            return None;
        }
        let mut parts: Vec<u32> = Vec::new();
        let mut known = FxHashSet::default();
        for note in self.frames.values.take_notes() {
            if note == TICK {
                match parts.last_mut() {
                    Some(steps) if *steps != RESTART && CostId::of(*steps).is_none() => {
                        *steps += TICK;
                    }
                    _ => parts.push(TICK),
                }
            } else if note == RESTART || known.insert(note) {
                parts.push(note);
            }
        }
        Stats::add(|stats| &stats.costs, 1);
        CostId::new(value, slot, parts)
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
