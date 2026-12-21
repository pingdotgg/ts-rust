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
//! he goes on with the work after it, or with his own count when Go knows the
//! value already: the larger one counts. So a cost has its work in order, with
//! a `RESTART` at each such place. When there are fewer than `MANY` steps
//! before it, they go away: the sum can be too small by these once.
//! A small value has no cost. So the sum is a little too small when an
//! expression reads many small values that other threads have made.
//!
//! # What a computation has found
//!
//! A computation that has found an error, or has added a callback, leaves a note,
//! too (`Checker::note_in_facts`). Then its value has a cost, also when it is
//! small. So a file meets what the computation has found where it first needs the
//! value. There a checker of Go makes the value, and can drop some of it
//! (`Checker::meet_finds`).

use crate::checker::frames::{Place, Slot};
use crate::checker::store_stats::Stats;
use crate::prelude::*;
use goport_cell::cost::{Cost, CostId, FINDS, MANY, RESTART, has_finds, total_of};
use goport_cell::frames::Time;
use goport_cell::list::Word;
use goport_cell::store_only::HAS_STORE;

/// The instantiations of one note.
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

/// A value that took fewer instantiations has no cost.
// PERF: with 512, one worker needs 0.8% more instructions.
const SMALL: u32 = 2048;

/// See `Checker::pay`.
const END: u32 = u32::MAX;

/// What the computation of a value has found: errors, callbacks, and errors that
/// Go drops for each reader. These bits are the last part of its cost.
pub(super) const FOUND_ERROR: u32 = 1;
pub(super) const FOUND_CALLBACK: u32 = 2;
pub(super) const FOUND_DROPPED: u32 = 4;

/// The last part of `cost` when it says what the computation has found, else 0.
fn finds_of(cost: &Cost) -> u32 {
    (cost.parts.last().copied())
        .filter(|&part| part <= FINDS)
        .unwrap_or(0)
}

/// The slots of this value, and of the ones that its computation has read, with
/// `finds_of` their cost.
fn slots_with_finds(id: CostId) -> Vec<u64> {
    let (mut slots, mut open) = (Vec::new(), vec![id]);
    let mut known = FxHashSet::default();
    while let Some(id) = open.pop() {
        let cost = id.get();
        if cost.has_finds && known.insert(cost.slot) {
            if finds_of(cost) != 0 {
                slots.push(cost.slot);
            }
            open.extend(cost.parts.iter().filter_map(|&part| CostId::of(part)));
        }
    }
    slots
}

const RECENT: usize = 64;

fn total_of_notes(notes: &[(Time, u32)]) -> u32 {
    total_of(notes.iter().map(|&(_, note)| note))
}

fn have_finds(notes: &[(Time, u32)]) -> bool {
    has_finds(notes.iter().map(|&(_, note)| note))
}

/// What the check of one file knows about costs.
pub(super) struct Costs {
    /// The slots whose cost the file has paid, or made itself.
    known: FxHashSet<u64>,
    /// The ones that the file has met, with `finds_of` their cost.
    pub(super) met: Vec<u64>,
    /// Costs of slots in `known`, each at the place of its number.
    // PERF: a file reads most costs many times.
    recent: [u32; RECENT],
    /// The expression that the last notes are of (`checked_expressions`), and
    /// what it has paid for the values of other files. Less than 0 when Go has
    /// begun at 0 again in one of these.
    expression: u32,
    paid: i64,
    /// `total_instantiation_count` at the last `TICK`.
    ticked: u32,
    /// `Checker::cost_reads`.
    reads: u64,
    /// The costs with finds since the first of the running `begin_for_memo`.
    finds: Vec<CostId>,
    /// How many `begin_for_memo` run now.
    keepers: u32,
    /// Moves when something is read that a memo has for this file only.
    own_reads: u64,
}

/// What a memo of this thread keeps with a thing that lives longer than the check
/// of a file (`Checker::end_for_memo`).
#[derive(Clone, Debug, Default)]
pub struct ForMemo {
    /// The only file that can take the thing: its making has read something
    /// unfinished. Nil: each file can.
    file: Node,
    /// The costs with finds of the values that its making has read or made. Who
    /// takes the thing needs these values, too.
    finds: Box<[CostId]>,
}

impl ForMemo {
    /// For a thing that is not complete.
    pub(super) fn only(file: Node) -> Self {
        Self {
            file,
            finds: Box::default(),
        }
    }
}

impl Default for Costs {
    fn default() -> Self {
        Self {
            known: FxHashSet::default(),
            met: Vec::new(),
            recent: [0; RECENT],
            expression: 0,
            paid: 0,
            ticked: 0,
            reads: 0,
            finds: Vec::new(),
            keepers: 0,
            own_reads: 0,
        }
    }
}

impl Costs {
    /// All costs are new again, for the check of another file.
    pub(super) fn forget(&mut self) {
        self.forget_since(0);
        self.keepers = 0;
    }

    /// `forget`, for a statement that runs again and that began when `finds` had
    /// this length. A `begin_for_memo` around it still runs.
    pub(super) fn forget_since(&mut self, finds: usize) {
        self.known.clear();
        self.met.clear();
        self.finds.truncate(finds);
        self.recent = [0; RECENT];
    }

    /// For `forget_since`.
    pub(super) fn found(&self) -> usize {
        self.finds.len()
    }

    fn recent(&mut self, id: CostId) -> &mut u32 {
        &mut self.recent[id.word() as usize % RECENT]
    }
}

impl Checker {
    /// Go counts the instantiations of a new expression or statement.
    #[inline(always)]
    pub(super) fn begin_count(&mut self) {
        self.instantiation_count = 0;
        self.infer_memo.checked_expressions += 1;
        self.frames.count_start = self.frames.values.now();
        self.frames.costs.get_mut().paid = 0;
    }

    /// The instantiations since `begin_count`, also those that other files have
    /// done.
    #[inline(always)]
    pub(super) fn count(&mut self) -> u32 {
        let paid = self.frames.costs.get_mut().paid;
        (i64::from(self.instantiation_count) + paid) as u32
    }

    /// Comes first when the computation of a fact ends.
    #[inline(always)]
    pub(super) fn end_count(&mut self) {
        if self.frames.count_start >= self.frames.values.start() {
            self.end_inner_count();
        }
    }

    /// The computation has checked an expression, so Go has begun at 0 there.
    /// But when Go knows the fact already, it goes on with the count from
    /// before. Which of the two depends on the other files of its checker. So
    /// the larger one counts, as in `pay`.
    #[inline(never)]
    fn end_inner_count(&mut self) {
        if self.frames.values.has_notes() {
            self.end_old_notes();
        }
        let own = i64::from(self.instantiation_count);
        let before = i64::from(self.frames.values.count());
        let costs = self.frames.costs.get_mut();
        costs.expression = self.infer_memo.checked_expressions;
        costs.paid = costs.paid.max(before - own);
    }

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
        // It can have millions of steps before it. And with the count at the limit it
        // would make types with less members than Go trusts.
        self.end_stopped_job();
        if self.count_work(PERIOD / 16) || self.is_canceled() {
            // Nobody needs the rest of a guess without an answer, or of this
            // statement when the check of the file begins again.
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

    /// The notes of an expression that has ended are not of this one.
    fn end_old_notes(&self) {
        let costs = &mut *self.frames.costs.borrow_mut();
        let expression = self.infer_memo.checked_expressions;
        if costs.expression != expression {
            costs.expression = expression;
            (self.frames.values).mark_notes(RESTART, self.frames.count_start, |notes| {
                total_of_notes(notes) == MANY || have_finds(notes)
            });
        }
    }

    pub(super) fn note(&self, note: u32) {
        self.end_old_notes();
        self.frames.values.note(note);
    }

    /// The running computation reads the value of the slot with this
    /// `Slot::code`, which has this cost.
    #[cold]
    pub(super) fn read_cost(&self, slot: u64, id: CostId) {
        // PERF: most values with a cost have only asked for something.
        if id.get().parts.is_empty() {
            self.take_asks(id.get().asks);
        } else {
            self.read_steps(slot, id);
        }
    }

    #[inline(never)]
    fn read_steps(&self, slot: u64, id: CostId) {
        Stats::add(|stats| &stats.cost_reads, 1);
        if id.get().has_finds && self.is_in_text() {
            self.read_in_text(|| slots_with_finds(id));
        }
        self.take_asks(id.get().asks);
        self.note_id(id);
        // Another thread was faster than this one, which has done the work,
        // too.
        self.pay(id, self.frames.values.place(slot).is_none());
    }

    /// The running computation makes something for a memo of this thread now, which
    /// lives longer than the check of a file. For `end_for_memo`.
    pub(super) fn begin_for_memo(&self) -> (usize, u64) {
        if !HAS_STORE {
            return (0, 0);
        }
        let mut costs = self.frames.costs.borrow_mut();
        costs.keepers += 1;
        (costs.finds.len(), costs.own_reads + self.unfinished_reads())
    }

    /// The thing is complete. It goes into the memo with this.
    pub(super) fn end_for_memo(&self, (start, reads): (usize, u64)) -> ForMemo {
        if !HAS_STORE {
            return ForMemo::default();
        }
        let mut costs = self.frames.costs.borrow_mut();
        costs.keepers -= 1;
        let mut finds = costs.finds[start..].to_vec();
        if costs.keepers == 0 {
            costs.finds.clear();
        }
        finds.sort_unstable_by_key(|id| id.word());
        finds.dedup();
        let is_final = costs.own_reads + self.unfinished_reads() == reads;
        ForMemo {
            file: if is_final {
                Node::NIL
            } else {
                self.checking_file
            },
            finds: finds.into(),
        }
    }

    /// Can the running computation take the thing with `made_for` from the memo? Then it
    /// has read the values that the thing is made of.
    pub(super) fn read_from_memo(&self, made_for: &ForMemo) -> bool {
        if !HAS_STORE {
            return true;
        }
        if made_for.file.is_some() {
            if made_for.file != self.checking_file {
                return false;
            }
            self.frames.costs.borrow_mut().own_reads += 1;
        }
        for &id in &made_for.finds {
            self.read_cost(id.get().slot, id);
        }
        true
    }

    fn note_id(&self, id: CostId) {
        let cost = id.get();
        if !cost.parts.is_empty() {
            self.note(id.word());
        }
        if cost.has_finds {
            let mut costs = self.frames.costs.borrow_mut();
            if costs.keepers != 0 {
                costs.finds.push(id);
            }
        }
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
        // The next part is the last one. `END`: the ones of a cost end here,
        // and `before` has the count that it began with.
        let (mut parts, mut before) = (Vec::new(), Vec::new());
        let (met, mut finds) = (costs.met.len(), 0);
        let mut next = id.word();
        loop {
            if let Some(id) = CostId::of(next) {
                let cost = id.get();
                if costs.known.insert(cost.slot) {
                    if finds_of(cost) != 0 {
                        finds |= finds_of(cost);
                        costs.met.push(cost.slot);
                    }
                    before.push(count);
                    parts.push(END);
                    parts.extend(cost.parts.iter().rev());
                }
            } else if next == RESTART {
                count = 0;
            } else if next == END {
                // As in `end_inner_count`.
                count = count.max(before.pop().unwrap_or(0));
            } else if next > FINDS {
                count += i64::from(next);
                most = most.max(count);
            }
            let Some(part) = parts.pop() else { break };
            next = part;
        }
        if counts {
            costs.paid = count - own;
            if finds & FOUND_DROPPED != 0 || finds != 0 && self.is_in_text() {
                self.meet_finds(&costs.met[met..]);
            }
            drop(costs);
            self.test_limit(most);
        }
    }

    /// This job has not computed or paid `slot` before. Now it has.
    pub(super) fn is_new_slot(&self, slot: u64) -> bool {
        self.frames.costs.borrow_mut().known.insert(slot)
    }

    /// The running computation ends with `value`. Gives back the cost of the
    /// value when it took many instantiations, or has read a value with a cost,
    /// or has asked for something (`asks.rs`).
    #[inline]
    pub(super) fn end_cost<S: Slot>(&mut self, slot: S, value: S::Value) -> Option<CostId> {
        if self.frames.values.has_notes() {
            if value.to_bits() != 0
                && slot.keeps_cost(self)
                && let Some(cost) = self.make_cost(slot.code(), value.to_bits())
            {
                return Some(cost);
            }
            self.end_marks();
        }
        self.cost_of_asks(slot, value)
    }

    /// The notes of a computation without a cost go to the one around it. Its
    /// marks do not: for that one the count goes on (`end_inner_count`).
    pub(super) fn end_marks(&self) {
        self.frames.values.drop_marks(RESTART);
    }

    #[cold]
    fn make_cost(&mut self, slot: u64, value: u32) -> Option<CostId> {
        self.frames.costs.get_mut().known.insert(slot);
        let asks = self.asked();
        if self.frames.values.low() == 0 {
            // No other file gets the value.
            return None;
        }
        let has_finds = self.frames.values.read_notes(have_finds);
        if !has_finds && self.frames.values.read_notes(total_of_notes) < SMALL {
            // The notes stay with the computation around this one.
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
            } else if note == RESTART || note > FINDS && known.insert(note) {
                parts.push(note);
            }
        }
        if has_finds {
            parts.extend(self.finds_of_fact(slot));
        }
        Stats::add(|stats| &stats.costs, 1);
        let cost = CostId::new(value, slot, parts, asks);
        if cost.is_none() {
            // Nobody can count the work for this value.
            self.reach_limit();
        }
        cost
    }

    /// The computation has ended. The one around it has read the value.
    #[inline]
    pub(super) fn note_cost(&self, cost: Option<CostId>) {
        if let Some(id) = cost {
            self.note_id(id);
        }
    }

    /// The computation of this slot is lost. Its work was the same as the one
    /// of the winner.
    pub(super) fn take_cost(&mut self, place: Place) {
        let mut cost = None;
        let _ = place.look(self, &mut |id| cost = Some(id));
        if let Some(id) = cost {
            self.take_asks(id.get().asks);
            if !id.get().parts.is_empty() {
                self.note_id(id);
                self.pay(id, false);
            }
        }
    }

    /// The running computation reads a private value, which has this word.
    // PERF: a word with a cost is larger than all others, so this is one test.
    #[inline(always)]
    pub(super) fn read_word(&self, word: u32) -> u32 {
        CostId::of(word).map_or(word, |id| self.read_own_cost(id))
    }

    #[cold]
    #[inline(never)]
    fn read_own_cost(&self, id: CostId) -> u32 {
        self.note_id(id);
        self.take_asks(id.get().asks);
        id.get().value
    }
}
