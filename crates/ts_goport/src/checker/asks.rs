//! What the computation of a value has asked for, when a later answer of its
//! checker depends on that. Not in Go.
//!
//! Go gives a distributive conditional type no constraint when its checker has
//! asked for the type as a restrictive form before (`JobOrder::restrictive`). In
//! a store a file takes the values of other files, and then it does not ask what
//! their computations have asked. So a value says that, with its cost
//! (`goport_cell::cost`), and who takes the value has asked for the same.
//!
//! Most values have the same questions as the ones that they are made of. So a
//! set of questions is a number, and a file looks at each set once.

use crate::checker::frames::Slot;
use crate::checker::job_order::Notes;
use crate::prelude::*;
use crate::program::is_small_program;
use goport_cell::cost::CostId;
use goport_cell::frames::Time;
use goport_cell::list::Word;
use goport_cell::shared::PairMap;
use goport_cell::small::SmallVec;
use goport_cell::store_only::HAS_STORE;
use std::cmp::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What a file asks for about a conditional type: its constraint, or the type
/// as a restrictive form. With both bits the constraint came first.
pub(super) const CONSTRAINT: u64 = 1;
pub(super) const FORM: u64 = 2;
/// Its constraint, and there was none because the file had asked for the form. The
/// value is the same with the constraint, but a file that computes the constraint
/// asks more (`Checker::asks_of_constraint`).
pub(super) const NO_CONSTRAINT: u64 = 4;
/// With `FORM`: later a value with the constraint came from another file. In Go
/// there is none then.
const LATE: u64 = 8;
/// With `CONSTRAINT` or `LATE`: the constraint decided a result.
pub(super) const NEEDED: u64 = 16;
const BITS: u32 = 5;

/// Questions about types, each a type and the bits above, in the order of the
/// types.
type Set = Arc<[u64]>;

/// The number in place of a set with more than `MOST` questions. No other file
/// gets a value with it: each file computes the value itself, as in Go.
// PERF: a type that runs into the limits of Go asks for 16,000, and each step of
// it makes a new set. The largest set of vscode has less than 256.
const TOO_MANY: u32 = u32::MAX;
const NEVER: Time = Time::MAX;
const MOST: usize = 1000;

fn question(t: TypeId, asked: u64) -> u64 {
    u64::from(t.bits()) << BITS | asked
}

fn type_of(question: u64) -> TypeId {
    TypeId::of((question >> BITS) as u32)
}

/// A question, and then another one about the same type.
fn both(first: u64, then: u64) -> u64 {
    if first & (CONSTRAINT | NO_CONSTRAINT) != 0 {
        (first | then) & !LATE
    } else if then & (CONSTRAINT | LATE) != 0 {
        first | LATE | then & NEEDED
    } else {
        first
    }
}

/// The questions of `first` and then the ones of `then`.
fn join(mut first: &[u64], mut then: &[u64]) -> Vec<u64> {
    let mut all = Vec::with_capacity(first.len() + then.len());
    while let ([a, after_a @ ..], [b, after_b @ ..]) = (first, then) {
        let order = (a >> BITS).cmp(&(b >> BITS));
        all.push(match order {
            Ordering::Less => *a,
            Ordering::Equal => both(*a, *b),
            Ordering::Greater => *b,
        });
        if order.is_le() {
            first = after_a;
        }
        if order.is_ge() {
            then = after_b;
        }
    }
    all.extend_from_slice(first);
    all.extend_from_slice(then);
    all
}

fn pair(first: u32, second: u32) -> u64 {
    u64::from(first) << 32 | u64::from(second)
}

/// All sets of a store. The number of a set is its place here + 1.
#[derive(Default)]
struct Sets {
    numbers: FxHashMap<Set, u32>,
    all: Vec<Set>,
}

/// What an action of an inference has asked for (`Checker::invoke_once`). Each is
/// the number of a set, or 0.
#[derive(Clone, Copy, Default)]
pub struct ActionAsks {
    /// Not in the calls that the action has made.
    pub(super) own: u32,
    /// In them.
    pub(super) calls: u32,
    /// The low half of `Frames::asks_noted` when both were complete.
    noted: u32,
}

/// What a checker knows about the questions of values. The maps have no order,
/// and their keys are numbers that a store gives once.
pub(super) struct Asks {
    sets: Arc<Mutex<Sets>>,
    /// The costs of values whose slots have no room for one, by `Slot::code`.
    apart: Arc<PairMap>,
    /// When this file has asked for each set, by its number, or `NEVER`.
    // PERF: nearly all sets that it takes are known.
    known: Vec<Time>,
    /// The sets that are `known`, in the order of their times.
    in_order: Vec<u32>,
    /// The questions of these sets. True: late, too.
    // PERF: in a chain of types each one asks for all that the one before it asks
    // for, and one more.
    noted: Notes<bool, u64>,
    /// The sets with a constraint that Go does not have in this file
    /// (`Checker::is_late`), with the time when it saw that.
    late: FxHashMap<u32, Time>,
    /// The questions with such a constraint in the values that this file has
    /// taken.
    taken: Vec<(u64, Time)>,
    /// The sets of one question, or 0 when no answer depends on it.
    ones: FxHashMap<u64, u32>,
    /// The results of `join`, by `pair`.
    joins: FxHashMap<u64, u32>,
    /// Can each conditional type be a restrictive form (`Checker::can_be_form`)?
    pub(super) forms: FxHashMap<TypeId, bool>,
    /// The costs without steps, by the `pair` of value and set.
    // PERF: many slots have the same ones.
    costs: FxHashMap<u64, u32>,
}

impl Default for Asks {
    fn default() -> Self {
        Self::new(Arc::default(), Arc::new(PairMap::shared()))
    }
}

impl Asks {
    fn new(sets: Arc<Mutex<Sets>>, apart: Arc<PairMap>) -> Self {
        Self {
            sets,
            apart,
            known: Vec::new(),
            in_order: Vec::new(),
            noted: Notes::default(),
            late: FxHashMap::default(),
            taken: Vec::new(),
            ones: FxHashMap::default(),
            joins: FxHashMap::default(),
            forms: FxHashMap::default(),
            costs: FxHashMap::default(),
        }
    }

    /// For another checker of the store.
    pub(super) fn share(&self) -> Self {
        Self::new(self.sets.clone(), self.apart.clone())
    }

    /// The check of another file begins.
    pub(super) fn forget(&mut self) {
        self.lose(0);
    }

    /// All computations since `start` are lost, and what the file has noted
    /// there (`JobOrder::lose`). So it must ask again.
    pub(super) fn lose(&mut self, start: Time) {
        while let Some(&asks) = self.in_order.last()
            && self.known[asks as usize] >= start
        {
            self.known[asks as usize] = NEVER;
            self.in_order.pop();
        }
        self.noted.lose(start);
        self.late.retain(|_, time| *time < start);
        self.taken.retain(|(_, time)| *time < start);
    }

    /// Has this file asked for `asks`?
    #[inline]
    fn is_known(&self, asks: u32) -> bool {
        let time = self.known.get(asks as usize);
        time.is_some_and(|&time| time != NEVER)
    }

    fn sets(&self) -> MutexGuard<'_, Sets> {
        self.sets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn number(&self, set: Vec<u64>) -> u32 {
        let sets = &mut *self.sets();
        if let Some(&number) = sets.numbers.get(&*set) {
            return number;
        }
        let set = Set::from(set);
        sets.all.push(set.clone());
        let number = sets.all.len() as u32;
        sets.numbers.insert(set, number);
        number
    }

    fn set(&self, number: u32) -> Set {
        self.sets().all[number as usize - 1].clone()
    }

    #[inline(always)]
    fn join(&mut self, first: u32, then: u32) -> u32 {
        if first == then || first.min(then) == 0 || first.max(then) == TOO_MANY {
            return first.max(then);
        }
        self.join_two(first, then)
    }

    #[inline(never)]
    fn join_two(&mut self, first: u32, then: u32) -> u32 {
        if let Some(&both) = self.joins.get(&pair(first, then)) {
            return both;
        }
        let [a, b] = [first, then].map(|number| self.set(number));
        let both = join(&a, &b);
        let both = if *both == *a {
            first
        } else if *both == *b {
            then
        } else if both.len() > MOST {
            TOO_MANY
        } else {
            self.number(both)
        };
        self.joins.insert(pair(first, then), both);
        both
    }
}

impl Checker {
    /// The running computation has asked for this about `t`. So has each file that
    /// takes its value.
    pub(super) fn ask_with_value(&mut self, t: TypeId, asked: u64) {
        let question = question(t, asked);
        let asks = match self.frames.asks.get_mut().ones.get(&question) {
            Some(&asks) => asks,
            None => {
                let matters = self.can_have_both_answers(t);
                let own = self.frames.asks.get_mut();
                let asks = if matters {
                    own.number(vec![question])
                } else {
                    0
                };
                own.ones.insert(question, asks);
                asks
            }
        };
        if asks != 0 {
            self.frames.values.note_asks(asks);
        }
    }

    /// The running computation takes a value that has asked for `asks`, or for
    /// nothing (0).
    #[inline]
    pub(super) fn take_asks(&self, asks: u32) {
        if HAS_STORE && asks != 0 {
            self.take_some_asks(asks);
        }
    }

    #[inline(never)]
    fn take_some_asks(&self, asks: u32) {
        // PERF: the file knows what the computation has asked for.
        if self.frames.values.note_asks(asks) {
            self.note_set(asks);
        }
    }

    /// This file has asked for `asks`.
    #[inline]
    fn note_set(&self, asks: u32) {
        if !self.frames.asks.borrow().is_known(asks) {
            self.note_new_set(asks);
        }
    }

    #[inline(never)]
    fn note_new_set(&self, asks: u32) {
        let mut own = self.frames.asks.borrow_mut();
        let (set, now) = (own.set(asks), self.now());
        let mut is_late = false;
        let mut new: SmallVec<[u64; 8]> = SmallVec::new();
        for &question in &*set {
            match own.noted.get(question) {
                Some(late) => is_late |= late,
                None => new.push(question),
            }
        }
        if new.iter().any(|question| question & NO_CONSTRAINT != 0) {
            drop(own);
            for t in new.iter().filter(|&question| question & NO_CONSTRAINT != 0) {
                let t = type_of(*t);
                if self.note_distributive_constraint(t) {
                    self.take_asks(self.asks_of_constraint(t));
                }
            }
            own = self.frames.asks.borrow_mut();
        }
        for &question in &new {
            let late = self.is_late(question);
            if late {
                own.taken.push((question, now));
            }
            is_late |= late;
            own.noted.insert(question, late, now);
        }
        if is_late {
            own.late.insert(asks, now);
        }
        let place = asks as usize;
        if own.known.len() <= place {
            own.known.resize(place + 1, NEVER);
        }
        own.known[place] = now;
        own.in_order.push(asks);
        drop(own);
        for question in new {
            if question & (CONSTRAINT | NO_CONSTRAINT) != 0 {
                self.note_distributive_constraint(type_of(question));
            }
            if question & FORM != 0 {
                self.note_restrictive_form(type_of(question));
            }
            if question & NEEDED != 0 {
                self.note_who_asks_first(type_of(question));
            }
        }
    }

    // ── The memos of an inference (`infer_memo.rs`) ───────────────────

    /// A walk begins with nothing asked. Gives what `end_walk_asks` needs.
    #[inline]
    pub(super) fn begin_walk_asks(&mut self, walk: &mut ActionAsks) -> Time {
        if !self.has_frames() {
            return 0;
        }
        let noted = self.frames.values.asks_noted() as u32;
        *walk = ActionAsks {
            noted,
            ..ActionAsks::default()
        };
        self.frames.values.begin_part()
    }

    /// The walk has ended. Gives all that it has asked for.
    #[inline]
    pub(super) fn end_walk_asks(&mut self, walk: &mut ActionAsks, part: Time) -> u32 {
        if !self.has_frames() {
            return 0;
        }
        self.add_own_asks(walk);
        let all = self.frames.asks.get_mut().join(walk.own, walk.calls);
        self.frames.values.end_part(part, all != 0);
        all
    }

    /// `action` makes a call, and `action` is now the one of the call. Gives what
    /// `end_call_asks` needs.
    #[inline]
    pub(super) fn begin_call_asks(&mut self, action: &mut ActionAsks) -> (ActionAsks, Time) {
        if !self.has_frames() {
            return Default::default();
        }
        self.add_own_asks(action);
        let noted = action.noted;
        let call = ActionAsks {
            noted,
            ..ActionAsks::default()
        };
        let caller = std::mem::replace(action, call);
        (caller, self.frames.values.begin_part())
    }

    /// The call has ended. Gives all that it has asked for.
    #[inline]
    pub(super) fn end_call_asks(
        &mut self,
        action: &mut ActionAsks,
        (caller, part): (ActionAsks, Time),
    ) -> u32 {
        if !self.has_frames() {
            return 0;
        }
        self.add_own_asks(action);
        let call = std::mem::replace(action, caller);
        let has_asks = call.noted != caller.noted;
        self.frames.values.end_part(part, has_asks);
        if !has_asks {
            return 0;
        }
        // The caller has the ones before the call already.
        let _ = self.frames.values.begin_part();
        action.noted = call.noted;
        let own = self.frames.asks.get_mut();
        let all = own.join(call.own, call.calls);
        action.calls = own.join(action.calls, all);
        all
    }

    /// `own` gets what the action has asked for since its last call.
    #[inline(always)]
    pub(super) fn add_own_asks(&mut self, action: &mut ActionAsks) {
        let noted = self.frames.values.asks_noted() as u32;
        if action.noted != noted {
            action.noted = noted;
            self.add_new_asks(action);
        }
    }

    #[inline(never)]
    fn add_new_asks(&mut self, action: &mut ActionAsks) {
        let asks = self.asked();
        action.own = self.frames.asks.get_mut().join(action.own, asks);
    }

    /// Can a memo keep work that has asked for `asks`, and then for `more`? Who
    /// takes the work asks in this order. So the other order must be the same. Then
    /// the file has asked for `asks`.
    pub(super) fn can_keep_asks(&mut self, asks: u32, more: u32) -> bool {
        if asks == 0 {
            return true;
        }
        let own = self.frames.asks.get_mut();
        if asks == TOO_MANY || own.join(asks, more) != own.join(more, asks) {
            return false;
        }
        self.note_set(asks);
        true
    }

    /// Can this file take work from a memo that has asked for `asks`? Then it has
    /// asked for the same before, and got the same constraints as the file that did
    /// the work.
    #[inline]
    pub(super) fn can_take_asks(&self, asks: u32) -> bool {
        asks == 0 || {
            let own = self.frames.asks.borrow();
            own.is_known(asks) && !(!own.late.is_empty() && own.late.contains_key(&asks))
        }
    }

    /// What the computation of the distributive constraint of `t` has asked for.
    fn asks_of_constraint(&self, t: TypeId) -> u32 {
        let slot = t
            .as_conditional_type()
            .resolved_constraint_of_distributive();
        let mut asks = 0;
        self.look(slot, |cost| asks = cost.get().asks);
        asks
    }

    /// The file took a value with the constraint of `t`, and Go does not compute
    /// that here. Has the file an answer from what that computation asks for?
    fn has_answer_of_constraint(&self, t: TypeId) -> bool {
        let asks = self.asks_of_constraint(t);
        let set = (asks != 0).then(|| self.frames.asks.borrow().set(asks));
        set.is_some_and(|set| set.iter().any(|&other| self.has_asked_both(type_of(other))))
    }

    /// Has a computation with this question got a distributive constraint that Go
    /// does not have in this job? Then the restrictive form came first here.
    fn is_late(&self, question: u64) -> bool {
        let t = type_of(question);
        question & LATE != 0 && !self.has_asked_constraint(t)
            || question & CONSTRAINT != 0 && self.is_restrictive_in_job(t)
    }

    /// `is_late` for one of `asks`.
    pub(super) fn has_late(&self, asks: u32) -> bool {
        if asks == 0 {
            return false;
        }
        let mut own = self.frames.asks.borrow_mut();
        if own.is_known(asks) || own.late.contains_key(&asks) {
            return own.late.contains_key(&asks);
        }
        let is_late = own.set(asks).iter().any(|&question| self.is_late(question));
        if is_late {
            own.late.insert(asks, self.now());
        }
        is_late
    }

    /// The check of the file has ended. It is a sign when it took a value that Go
    /// computes without a constraint here, and that can be another value then.
    pub fn end_constraints(&mut self) {
        // PERF: in a large program the file is nearly alone in its line.
        if is_small_program() {
            self.note_needed_constraints();
        }
        for (question, _) in std::mem::take(&mut self.frames.asks.get_mut().taken) {
            let t = type_of(question);
            if question & NEEDED != 0
                || self.has_answer_of_constraint(t)
                || self.constraint_decides_base(t)
            {
                self.first_decides();
                return;
            }
        }
    }

    /// The running computation gives a value to a cache of this job, with this
    /// `low_for_cache`. When it has asked for something, this is the time until
    /// which it did, else `FINAL`. For `is_unheard`.
    #[inline]
    pub(super) fn asks_until(&self, low: Time) -> Time {
        if low != FINAL && self.frames.values.has_asks() {
            self.now()
        } else {
            FINAL
        }
    }

    /// Has the running computation begun after a value with this `asks_until` was
    /// made? Then its own value would not say those questions. A computation
    /// around both has them.
    #[inline]
    pub(super) fn is_unheard(&self, asked: Time) -> bool {
        HAS_STORE && asked < self.frames.values.asks_start()
    }

    /// The set of all that the running computation has asked for, or 0. After
    /// `TOO_MANY` the computation is not final.
    pub(super) fn asked(&self) -> u32 {
        let join = |first, then| self.frames.asks.borrow_mut().join(first, then);
        let asks = self.frames.values.asks(join);
        if asks == TOO_MANY {
            self.never_final();
        }
        asks
    }

    /// The cost of a value that the running computation gives to `slot`, when the
    /// reader must know what the computation has asked for until now.
    #[inline]
    pub(super) fn cost_of_asks<S: Slot>(&self, slot: S, value: S::Value) -> Option<CostId> {
        if S::HAS_READERS && self.frames.values.has_asks() {
            self.cost_of_word(slot.word_in_cost(self, value))
        } else {
            None
        }
    }

    #[inline(never)]
    fn cost_of_word(&self, value: u32) -> Option<CostId> {
        let asks = self.asked();
        if asks == 0 || asks == TOO_MANY || value == 0 {
            return None;
        }
        let key = pair(value, asks);
        if let Some(&word) = self.frames.asks.borrow().costs.get(&key) {
            return CostId::of(word);
        }
        let Some(cost) = CostId::new(value, 0, Vec::new(), asks) else {
            // There are too many. No other file may have the value.
            self.never_final();
            return None;
        };
        self.frames.asks.borrow_mut().costs.insert(key, cost.word());
        Some(cost)
    }

    /// The value of the slot with this code has the cost, and the slot has no room
    /// for it (`Slot::HAS_ROOM`).
    pub(super) fn keep_apart(&self, code: u64, cost: CostId) {
        self.frames.asks.borrow().apart.insert(code, cost.word());
    }

    /// The cost of `keep_apart`.
    #[inline(never)]
    pub(super) fn cost_apart(&self, code: u64) -> Option<CostId> {
        let word = self.frames.asks.borrow().apart.get(code);
        word.and_then(CostId::of)
    }
}
