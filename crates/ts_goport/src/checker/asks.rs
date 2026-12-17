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
use crate::prelude::*;
use goport_cell::cost::CostId;
use goport_cell::frames::Time;
use goport_cell::list::Word;
use goport_cell::shared::PairMap;
use std::sync::{Arc, Mutex, PoisonError};

/// What a file asks for about a conditional type: its constraint, or the type
/// as a restrictive form. With both bits the constraint came first. When the form
/// came first there is only that one: then Go has no constraint.
pub(super) const CONSTRAINT: u64 = 1;
pub(super) const FORM: u64 = 2;

/// Questions about types, each a type and the bits above, in the order of the
/// types.
type Set = Arc<[u64]>;

fn question(t: TypeId, asked: u64) -> u64 {
    u64::from(t.bits()) << 2 | asked
}

/// The questions of `first` and then the ones of `then`.
fn join(first: &[u64], then: &[u64]) -> Vec<u64> {
    let mut all: Vec<u64> = [first, then].concat();
    // It keeps the order of two questions about one type.
    all.sort_by_key(|question| question >> 2);
    all.dedup_by(|then, first| {
        let is_same = *then >> 2 == *first >> 2;
        if is_same && *first & (CONSTRAINT | FORM) == CONSTRAINT {
            *first |= *then;
        }
        is_same
    });
    all
}

/// All sets of a store. The number of a set is its place here + 1.
#[derive(Default)]
struct Sets {
    numbers: FxHashMap<Set, u32>,
    all: Vec<Set>,
}

/// What a checker knows about the questions of values.
pub(super) struct Asks {
    sets: Arc<Mutex<Sets>>,
    /// The costs of values whose slots have no room for one, by `Slot::code`.
    apart: Arc<PairMap>,
    /// The sets that this file has asked for, with the time of each.
    known: FxIndexMap<u32, Time>,
    /// The sets of one question, or 0 when no answer depends on it.
    ones: FxHashMap<u64, u32>,
    /// The results of `join`.
    joins: FxHashMap<(u32, u32), u32>,
    /// The costs without steps, by value and set.
    // PERF: many slots have the same ones.
    costs: FxHashMap<(u32, u32), CostId>,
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
            known: FxIndexMap::default(),
            ones: FxHashMap::default(),
            joins: FxHashMap::default(),
            costs: FxHashMap::default(),
        }
    }

    /// For another checker of the store.
    pub(super) fn share(&self) -> Self {
        Self::new(self.sets.clone(), self.apart.clone())
    }

    /// The check of another file begins.
    pub(super) fn forget(&mut self) {
        self.known.clear();
    }

    /// All computations since `start` are lost, and what the file has noted
    /// there (`JobOrder::lose`). So it must ask again.
    pub(super) fn lose(&mut self, start: Time) {
        let lost = self
            .known
            .iter()
            .rev()
            .take_while(|&(_, &time)| time >= start)
            .count();
        self.known.truncate(self.known.len() - lost);
    }

    fn number(&self, set: Vec<u64>) -> u32 {
        let sets = &mut *self.sets.lock().unwrap_or_else(PoisonError::into_inner);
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
        let sets = self.sets.lock().unwrap_or_else(PoisonError::into_inner);
        sets.all[number as usize - 1].clone()
    }

    fn join(&mut self, first: u32, then: u32) -> u32 {
        if first == then {
            return first;
        }
        if let Some(&both) = self.joins.get(&(first, then)) {
            return both;
        }
        let both = self.number(join(&self.set(first), &self.set(then)));
        self.joins.insert((first, then), both);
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
        if asks != 0 {
            self.take_some_asks(asks);
        }
    }

    #[inline(never)]
    fn take_some_asks(&self, asks: u32) {
        self.count_ask();
        self.frames.values.note_asks(asks);
        let mut own = self.frames.asks.borrow_mut();
        if !own.known.contains_key(&asks) {
            own.known.insert(asks, self.now());
            let set = own.set(asks);
            drop(own);
            for question in &*set {
                let t = TypeId::of((question >> 2) as u32);
                if question & CONSTRAINT != 0 {
                    self.note_distributive_constraint(t);
                }
                if question & FORM != 0 {
                    self.note_restrictive_form(t);
                }
            }
        }
    }

    /// The set of all that the running computation has asked for, or 0.
    #[inline]
    pub(super) fn asked(&self) -> u32 {
        let join = |first, then| self.frames.asks.borrow_mut().join(first, then);
        self.frames.values.asks(join)
    }

    /// The cost of a value that the running computation gives to `slot`, when the
    /// reader must know what the computation has asked for until now.
    #[inline]
    pub(super) fn cost_of_asks<S: Slot>(&self, slot: S, value: S::Value) -> Option<CostId> {
        if !S::HAS_READERS || value.to_bits() == 0 {
            return None;
        }
        match self.asked() {
            0 => None,
            asks => self.cost_with_asks(slot.word_in_cost(self, value), asks),
        }
    }

    #[inline(never)]
    fn cost_with_asks(&self, value: u32, asks: u32) -> Option<CostId> {
        let own = &mut *self.frames.asks.borrow_mut();
        if let Some(&cost) = own.costs.get(&(value, asks)) {
            return Some(cost);
        }
        let cost = CostId::new(value, 0, Vec::new(), asks);
        match cost {
            Some(cost) => {
                own.costs.insert((value, asks), cost);
            }
            // There are too many. No other file may have the value.
            None => self.never_final(),
        }
        cost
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
