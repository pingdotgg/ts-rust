//! Frames: they tell which values of a thread are final.
//!
//! A thread computes a fact when it needs it. The computation can read
//! *unfinished state*: a thing that this thread is still computing. Its value
//! is then right for the computation that it is a part of, but no other thread
//! may have it before that one ends.
//!
//! Each `begin` has a number, its time. Unfinished state keeps the time at
//! which it was made, so the computations with a higher number are inside of
//! it. `low` is the lowest time that the running computation has read. When it
//! is `FINAL`, the value of the computation is final. Else the value goes to a
//! private list with the `low` of that moment, where only this thread finds
//! it. When a computation ends and depends on nothing that was made before it
//! began, all private values that were made in it are final. `end` gives them
//! back as a [`Group`] for `fact::commit`.
//!
//! # A lost group
//!
//! The commit fails when another thread has published a part of the group. All
//! values of that thread fit together, and the ones of this group do not fit to
//! them: they can refer to other objects with the same content. So they are
//! dropped (`lose`). The caller needs only the *head* of the group, the fact
//! that it asked for. When the head has a value now, the caller takes that
//! one. Else it keeps its own value, and the whole statement is lost: nothing
//! that it computes after that is final, and it runs again (`end_statement`).
//!
//! # Without threads
//!
//! `Frames::new(false)` is for a thread that shares nothing. All its times are
//! `FINAL`, and its user writes each value to its place at once. It calls
//! `begin`, `end`, `put` and the like only when `is_on`.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use std::cell::Cell;

/// How many computations began before something was made. 0 is older than all.
pub type Time = u64;

/// Newer than all: nothing unfinished was read.
pub const FINAL: Time = Time::MAX;

/// The number of chains of private values. Few under Miri, so they get long.
const CHAINS: usize = if cfg!(miri) { 4 } else { 1 << 11 };

/// The chain of the place with this code.
#[inline(always)]
fn chain(code: u64) -> usize {
    (code.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - CHAINS.ilog2())) as usize
}

/// A value that is not final, for the place `P`. A place has at most one.
#[derive(Clone, Copy, Debug)]
pub struct Private<P> {
    /// A number that no other place has.
    pub code: u64,
    pub place: P,
    pub value: u32,
    /// The next older value of its chain (its number from 1), or 0.
    next: u32,
    /// The oldest unfinished state that it depends on.
    low: Time,
    /// It says "this is being computed".
    unfinished: bool,
}

/// The values of a computation that go to their places in one step, oldest
/// first.
#[derive(Debug)]
pub struct Group<P> {
    pub values: Vec<Private<P>>,
    /// The start of the computation.
    start: Time,
}

/// A statement between `begin_statement` and `end_statement`.
#[derive(Debug)]
#[must_use]
pub struct Statement {
    /// The number of private values that are older.
    older: usize,
    /// The statement around it is lost.
    outer_lost: bool,
}

/// How a statement ended.
#[derive(Debug)]
pub enum Ended<P> {
    Final,
    /// These values are final now. When their commit is lost, the statement is
    /// lost, too (`drop_group`).
    Group(Group<P>),
    /// The errors of the statement can be wrong. It must run again.
    Lost,
}

/// The state of the frames of one thread.
#[derive(Debug)]
pub struct Frames<P> {
    on: bool,
    /// The running statement is lost.
    lost: bool,
    low: Cell<Time>,
    /// The start of the newest computation.
    time: Time,
    /// The running computations: the start of each one, and `low` of its
    /// caller.
    running: Vec<(Time, Time)>,
    /// The private values, oldest first.
    privates: Vec<Private<P>>,
    /// The newest private value of each chain: its number from 1, or 0.
    heads: Box<[u32; CHAINS]>,
    /// The first and the last time of each lost group.
    dead: Vec<(Time, Time)>,
}

impl<P: Copy + PartialEq> Frames<P> {
    /// `on`: other threads can see the values of this one.
    #[must_use]
    #[allow(clippy::missing_panics_doc)]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            lost: false,
            low: Cell::new(FINAL),
            time: if on { 0 } else { FINAL },
            running: Vec::new(),
            privates: Vec::new(),
            heads: vec![0; CHAINS].try_into().expect("the length is right"),
            dead: Vec::new(),
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// The time for unfinished state that is made now.
    #[inline(always)]
    #[must_use]
    pub fn now(&self) -> Time {
        self.time
    }

    /// The oldest unfinished state that the running computation has read.
    #[inline(always)]
    #[must_use]
    pub fn low(&self) -> Time {
        self.low.get()
    }

    /// The running computation has read unfinished state that was made at
    /// `time`.
    #[inline(always)]
    pub fn depends_on(&self, time: Time) {
        if time < self.low.get() {
            self.low.set(time);
        }
    }

    /// A computation starts. Before it makes unfinished state.
    #[inline]
    pub fn begin(&mut self) {
        self.time += 1;
        self.running.push((self.time, self.low.replace(FINAL)));
    }

    /// The start of the running computation.
    ///
    /// # Panics
    ///
    /// When no computation runs. `end` and `end_statement` too.
    #[must_use]
    pub fn start(&self) -> Time {
        self.running.last().expect("a computation runs").0
    }

    /// The running computation ends. When it gives back a group, its values
    /// are final and in no list.
    #[inline]
    pub fn end(&mut self) -> Option<Group<P>> {
        let (start, outer) = self.running.pop().expect("a computation runs");
        let low = self.low.replace(outer);
        if low == FINAL {
            return None;
        }
        if low < start {
            // It is a part of an outer computation, and so is its caller.
            self.depends_on(low);
            return None;
        }
        // These are all that were made since `start`: a value that was made
        // before depends on something older than itself.
        let older = self
            .privates
            .iter()
            .rposition(|private| private.low < start);
        self.take(older.map_or(0, |i| i + 1), start)
    }

    /// Takes the private values from `older` on out of the list. Those that
    /// say "this is being computed" are dropped.
    fn take(&mut self, older: usize, start: Time) -> Option<Group<P>> {
        let mut values = Vec::with_capacity(self.privates.len() - older);
        while self.privates.len() > older {
            let private = self.privates.pop().expect("there is one");
            self.heads[chain(private.code)] = private.next;
            if private.value != 0 && !private.unfinished {
                values.push(private);
            }
        }
        values.reverse();
        (!values.is_empty()).then_some(Group { values, start })
    }

    /// A statement starts: code that has no result but its errors.
    #[inline]
    pub fn begin_statement(&mut self) -> Statement {
        self.begin();
        Statement {
            older: self.privates.len(),
            outer_lost: std::mem::replace(&mut self.lost, false),
        }
    }

    /// The statement ends. What it has read says nothing about the code around
    /// it.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[inline]
    pub fn end_statement(&mut self, statement: Statement) -> Ended<P> {
        let (start, outer) = self.running.pop().expect("a statement runs");
        let low = self.low.replace(outer);
        let lost = std::mem::replace(&mut self.lost, statement.outer_lost);
        if low == FINAL {
            return Ended::Final;
        }
        let made = self.take(statement.older, start);
        if lost {
            self.drop_memos();
            return Ended::Lost;
        }
        let Some(group) = made else {
            return Ended::Final;
        };
        if low >= start {
            return Ended::Group(group);
        }
        // A computation that stopped at a limit is never final, and so is each
        // value that was made in it.
        for private in group.values {
            self.add(Private {
                low: private.low.min(low),
                ..private
            });
        }
        Ended::Final
    }

    /// The commit of `group` was lost. `known` says for each of its values
    /// whether the place has a value now that all threads see. `head` is the
    /// code of the fact that the caller needs. It is `None` when the caller
    /// has a result that is in no place, because that one can refer to lost
    /// values. The statement is then lost, and also when the head has no value.
    pub fn lose(&mut self, group: Group<P>, head: Option<u64>, known: &[bool]) {
        self.dead.push((group.start, self.time));
        let values = group.values.into_iter().zip(known);
        if (values.clone()).any(|(private, &known)| known && Some(private.code) == head) {
            return;
        }
        self.lost = true;
        self.depends_on(0);
        for (private, _) in values.filter(|&(_, &known)| !known) {
            self.add(Private { low: 0, ..private });
        }
    }

    /// The commit of the group of a statement was lost. The statement has seen
    /// its own values, and perhaps also the ones of the other thread.
    pub fn drop_group(&mut self, _: Group<P>) {
        self.drop_memos();
    }

    /// Each value of a memo that is not final can come from lost values.
    fn drop_memos(&mut self) {
        self.dead.clear();
        self.dead.push((0, self.time));
    }

    /// The running computation reads a value from a memo: a private table that
    /// keeps `low` with each value, for one statement. False when the value is
    /// dead, because it can come from a lost group. The memo must then compute
    /// it again.
    #[inline(always)]
    #[must_use]
    pub fn recall(&self, low: Time) -> bool {
        if low != FINAL {
            if !self.dead.is_empty() && self.is_dead(low) {
                return false;
            }
            self.depends_on(low);
        }
        true
    }

    #[cold]
    fn is_dead(&self, low: Time) -> bool {
        (self.dead.iter()).any(|&(first, last)| first <= low && low <= last)
    }

    /// Drops all private values, when no computation runs. The memos must be
    /// empty.
    pub fn clear(&mut self) {
        debug_assert!(self.running.is_empty(), "a computation runs");
        let _ = self.take(0, 0);
        self.dead.clear();
    }

    /// The number of private values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.privates.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.privates.is_empty()
    }

    /// False when `get` finds nothing. The answer takes a few instructions.
    // PERF: almost all chains are empty.
    #[inline(always)]
    #[must_use]
    pub fn may_have(&self, code: u64) -> bool {
        self.heads[chain(code)] != 0
    }

    /// The private value of the place with this code, or 0. The running
    /// computation then depends on what the value depends on.
    #[inline(never)]
    #[must_use]
    pub fn get(&self, code: u64) -> u32 {
        let Some(at) = self.find(code) else {
            return 0;
        };
        let private = &self.privates[at];
        self.depends_on(private.low);
        private.value
    }

    #[inline(always)]
    fn find(&self, code: u64) -> Option<usize> {
        let mut number = self.heads[chain(code)];
        while number != 0 {
            let at = number as usize - 1;
            let private = &self.privates[at];
            if private.code == code {
                return Some(at);
            }
            number = private.next;
        }
        None
    }

    /// Sets the private value of a place: it depends on all that the running
    /// computation has read.
    pub fn put(&mut self, code: u64, place: P, value: u32) {
        self.put_with(code, place, value, self.low(), false);
    }

    /// Sets a value that says "this is being computed", until `put` changes it.
    /// Who reads it depends on the running computation.
    pub fn put_unfinished(&mut self, code: u64, place: P, value: u32) {
        self.put_with(code, place, value, self.time, true);
        // So the value of the computation is private too, and `end` takes this
        // one out.
        self.depends_on(self.time);
    }

    /// The place has no private value any more.
    pub fn forget(&mut self, code: u64, place: P) {
        self.put_with(code, place, 0, FINAL, false);
    }

    fn put_with(&mut self, code: u64, place: P, value: u32, low: Time, unfinished: bool) {
        if let Some(at) = self.find(code) {
            let private = &mut self.privates[at];
            debug_assert!(private.place == place, "two places have one code");
            private.value = value;
            private.low = low;
            private.unfinished = unfinished;
        } else if value != 0 {
            self.add(Private {
                code,
                place,
                value,
                next: 0,
                low,
                unfinished,
            });
        }
    }

    #[inline]
    fn add(&mut self, mut private: Private<P>) {
        let number = self.privates.len() as u32 + 1;
        private.next = std::mem::replace(&mut self.heads[chain(private.code)], number);
        self.privates.push(private);
    }
}
