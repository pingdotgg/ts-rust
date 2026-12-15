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
//! In both cases the caches that keep values with their `low` must drop those
//! that are not final.
//!
//! A statement that is lost many times runs with `keep`: all its values stay
//! private, so it comes to an end.
//!
//! # Values that are never final
//!
//! A computation that stops at a limit or reports an error is never final. Its
//! values are in no commit, so nobody would see that another thread has
//! published other ones for the same places. The statement can then have read
//! both: `first_mixed` finds that, and the statement is lost.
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
// PERF: 4 bytes, because caches keep one with each value. A thread that begins
// 4 billion computations works for minutes.
pub type Time = u32;

/// Newer than all: nothing unfinished was read.
pub const FINAL: Time = Time::MAX;

/// `first_mixed` has found no value.
const NONE: usize = usize::MAX;

/// The first number of chains of private values: a power of two.
const CHAINS: usize = if cfg!(miri) { 4 } else { 1 << 11 };

/// A value that is not final, for the place `P`. A computation has at most one
/// for a place. It hides the ones of the computations around it.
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
    /// The number of private values that are older than the computation.
    older: usize,
}

/// A computation between `begin` and `end`.
#[derive(Debug)]
struct Running {
    start: Time,
    /// `low` of its caller.
    outer: Time,
    /// The number of private values that are older.
    older: usize,
    /// The code of its place, or 0 (`begin_place`).
    code: u64,
}

/// A statement between `begin_statement` and `end_statement`.
#[derive(Debug)]
#[must_use]
pub struct Statement {
    /// The statement around it is lost.
    outer_lost: bool,
    /// `mixed` of the statement around it.
    outer_mixed: usize,
    /// `first_low` of the statement around it.
    outer_first_low: Time,
}

/// How a statement ended.
#[derive(Debug)]
pub enum Ended<P> {
    Final,
    /// These values are final now. When their commit is lost, the statement is
    /// lost, too: it has seen its own values, and perhaps also the ones of the
    /// other thread. Then call `drop_lost`.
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
    /// What `first_mixed` has found for the statements inside of the running
    /// one, when it is older than they are.
    mixed: usize,
    low: Cell<Time>,
    /// `low` of a computation that has read nothing.
    first_low: Time,
    /// See `reads`.
    reads: Cell<u64>,
    /// The start of the newest computation.
    time: Time,
    running: Vec<Running>,
    /// How many running computations have a code with this `mark`.
    // PERF: almost always there is none, and nothing looks at `running`.
    marks: [u16; 256],
    /// The private values, oldest first.
    privates: Vec<Private<P>>,
    /// The newest private value of each chain: its number from 1, or 0.
    heads: Vec<u32>,
    /// True for each chain that is not empty.
    // PERF: each read of a fact that is not computed looks here. It takes a
    // quarter of the cache lines of `heads`.
    filled: Vec<bool>,
}

fn mark(code: u64) -> usize {
    (code.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as usize
}

impl<P: Copy + PartialEq> Frames<P> {
    /// `on`: other threads can see the values of this one.
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            lost: false,
            mixed: NONE,
            low: Cell::new(FINAL),
            first_low: FINAL,
            reads: Cell::new(0),
            time: if on { 0 } else { FINAL },
            running: Vec::new(),
            marks: [0; 256],
            privates: Vec::new(),
            heads: vec![0; CHAINS],
            filled: vec![false; CHAINS],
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
        if time != FINAL {
            self.low.set(self.low.get().min(time));
            self.reads.set(self.reads.get() + 1);
        }
    }

    /// Moves when unfinished state is read.
    #[inline(always)]
    #[must_use]
    pub fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// A computation starts. Before it makes unfinished state.
    ///
    /// # Panics
    ///
    /// At the 4 billionth one.
    #[inline]
    pub fn begin(&mut self) {
        self.begin_with(0);
    }

    #[inline]
    fn begin_with(&mut self, code: u64) {
        self.time += 1;
        assert!(self.time != FINAL, "too many computations");
        self.running.push(Running {
            start: self.time,
            outer: self.low.replace(self.first_low),
            older: self.privates.len(),
            code,
        });
    }

    /// As `begin`, for a computation of the place with this code that can ask
    /// for the same place again. With one thread the outer computation is the
    /// last one that writes the value. So the inner one is a part of it: its
    /// value does not go out before.
    ///
    /// # Panics
    ///
    /// See `begin`.
    pub fn begin_place(&mut self, code: u64) {
        let outer = if self.marks[mark(code)] == 0 {
            None
        } else {
            self.running.iter().find(|outer| outer.code == code)
        };
        let start = outer.map_or(FINAL, |outer| outer.start);
        self.marks[mark(code)] += 1;
        self.begin_with(code);
        self.depends_on(start);
    }

    /// Takes the running computation from the stack.
    #[inline]
    fn pop(&mut self) -> Running {
        let running = self.running.pop().expect("a computation runs");
        if running.code != 0 {
            self.marks[mark(running.code)] -= 1;
        }
        running
    }

    /// The start of the running computation.
    ///
    /// # Panics
    ///
    /// When no computation runs. `end` and `end_statement` too.
    #[must_use]
    pub fn start(&self) -> Time {
        self.running.last().expect("a computation runs").start
    }

    /// The running computation ends. When it gives back a group, its values
    /// are final and in no list.
    #[inline]
    pub fn end(&mut self) -> Option<Group<P>> {
        let Running {
            start,
            outer,
            older,
            ..
        } = self.pop();
        let low = self.low.replace(outer);
        if low == FINAL {
            debug_assert!(
                (self.privates[older..].iter()).all(|made| made.value == 0 || made.low < start),
                "a statement has left a final value"
            );
            return None;
        }
        if low < start {
            // It is a part of an outer computation, and so is its caller.
            self.depends_on(low);
            return None;
        }
        self.take(older, start, low)
    }

    /// Ends the running computation when it depends on nothing but the place
    /// with this code, which says "this is being computed", and nothing else
    /// waits for its end. Its value is then final, and it is in no list.
    // PERF: half of the private values are like that. A group takes longer.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[inline]
    pub fn end_alone(&mut self, code: u64) -> bool {
        let running = self.running.last().expect("a computation runs");
        let is_alone = self.low.get() >= running.start
            && self.privates.len() == running.older + 1
            && (self.privates.last()).is_some_and(|made| made.code == code && made.unfinished);
        if is_alone {
            self.low.set(running.outer);
            self.pop();
            self.pop_private();
        }
        is_alone
    }

    /// Takes the newest private value out.
    #[inline]
    fn pop_private(&mut self) -> Private<P> {
        let private = self.privates.pop().expect("there is one");
        let chain = self.chain(private.code);
        self.heads[chain] = private.next;
        self.filled[chain] = private.next != 0;
        private
    }

    /// Takes the private values from `older` on out of the list. Those that
    /// depend on something before `start` stay there: a statement inside of the
    /// computation has left them, or the computation depends on it (`low`).
    fn take(&mut self, older: usize, start: Time, low: Time) -> Option<Group<P>> {
        let mut values = Vec::with_capacity(self.privates.len() - older);
        while self.privates.len() > older {
            let private = self.pop_private();
            // This value hides an older one of a computation that has ended.
            if let Some(at) = self.find(private.code).filter(|&at| at >= older) {
                self.privates[at].value = 0;
            }
            if private.value != 0 && !private.unfinished {
                values.push(private);
            }
        }
        values.reverse();
        if values.iter().any(|private| private.low.min(low) < start) {
            values.retain(|&private| {
                let low = private.low.min(low);
                if low < start {
                    self.add(Private { low, ..private });
                }
                low >= start
            });
        }
        (!values.is_empty()).then_some(Group { values, older })
    }

    /// A statement starts: code that has no result but its errors. `keep`: all
    /// its values stay private, so it cannot be lost.
    #[inline]
    pub fn begin_statement(&mut self, keep: bool) -> Statement {
        let first_low = if keep { 0 } else { self.first_low };
        let statement = Statement {
            outer_lost: std::mem::replace(&mut self.lost, false),
            outer_mixed: std::mem::replace(&mut self.mixed, NONE),
            outer_first_low: std::mem::replace(&mut self.first_low, first_low),
        };
        self.begin();
        statement
    }

    /// The oldest private value of which the place has another value now that
    /// all threads see. The statement that ends can have read both. `known`
    /// gives the value of a place that all threads see, or 0. When a thread
    /// commits it now, `known` waits: other values of that group can be
    /// visible already.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[must_use]
    pub fn first_mixed(&self, known: impl Fn(P) -> u32) -> usize {
        if self.first_low == 0 || self.mixed != NONE {
            // With `keep` it ends in any case.
            return self.mixed;
        }
        let &Running { start, older, .. } = self.running.last().expect("a statement runs");
        // The older values say nothing about a statement that has read no
        // older state.
        let from = if self.low() < start { 0 } else { older };
        let mut numbers = from..self.privates.len();
        let found = numbers.find(|&at| {
            let Private { place, value, .. } = self.privates[at];
            value != 0 && ![0, value].contains(&known(place))
        });
        found.unwrap_or(NONE)
    }

    /// The statement ends. What it has read says nothing about the code around
    /// it. `mixed` is the answer of `first_mixed`.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[inline]
    pub fn end_statement(&mut self, statement: Statement, mixed: usize) -> Ended<P> {
        let Running {
            start,
            outer,
            mut older,
            ..
        } = self.pop();
        let low = self.low.replace(outer);
        self.first_low = statement.outer_first_low;
        self.mixed = statement.outer_mixed;
        let lost = std::mem::replace(&mut self.lost, statement.outer_lost);
        if mixed < older && !self.running.is_empty() {
            // The statement around this one runs again, and this one with it.
            let _ = self.take(older, 0, FINAL);
            self.mixed = self.mixed.min(mixed);
            self.lost = true;
            self.depends_on(0);
            return Ended::Final;
        }
        if lost || mixed != NONE {
            if mixed < older {
                // A statement before this one has made it.
                older = 0;
            }
            let _ = self.take(older, 0, FINAL);
            return Ended::Lost;
        }
        // A computation that stopped at a limit is never final, and so is each
        // value that was made in it: `low` lowers theirs. But a statement
        // inside can have left values that depend on this one, and `low` does
        // not say so.
        match self.take(older, start, low) {
            Some(group) => Ended::Group(group),
            None => Ended::Final,
        }
    }

    /// The commit of `group` was lost, and the caller has no value of another
    /// thread to go on with. Its result can refer to lost values, so the
    /// statement is lost. `known` says for each value whether its place has a
    /// value now that all threads see.
    pub fn lose(&mut self, group: Group<P>, known: &[bool]) {
        self.lost = true;
        self.depends_on(0);
        for (private, known) in group.values.into_iter().zip(known) {
            if !known {
                self.add(Private { low: 0, ..private });
            }
        }
    }

    /// The commit of `group` was lost, and the caller goes on with a value of
    /// another thread, or its statement runs again. The other private values
    /// of the computation can refer to the lost ones.
    pub fn drop_lost(&mut self, group: Group<P>) {
        let _ = self.take(group.older, 0, FINAL);
    }

    /// The caller of the running computation goes on with the result of a
    /// thread that was faster, which is another one. The computation can have
    /// read facts of both threads. When it has reported something (`low` is
    /// then 0), that can be wrong, so the statement is lost.
    pub fn drop_result(&mut self) {
        // With `keep` it ends in any case.
        if self.low() == 0 && self.first_low != 0 {
            self.lost = true;
        }
    }

    /// Takes all private values out, when no computation runs. The memos must
    /// be empty, or the caller knows that the values are final.
    pub fn take_all(&mut self) -> Option<Group<P>> {
        debug_assert!(self.running.is_empty(), "a computation runs");
        self.low.set(FINAL);
        self.take(0, 0, FINAL)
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
        self.filled[self.chain(code)]
    }

    /// True when the place with this code has a private value.
    #[must_use]
    pub fn has(&self, code: u64) -> bool {
        self.find(code)
            .is_some_and(|at| self.privates[at].value != 0)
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

    /// The place of the private value of this code.
    #[must_use]
    pub fn place(&self, code: u64) -> Option<P> {
        self.find(code).map(|at| self.privates[at].place)
    }

    /// The chain of the place with this code.
    #[inline(always)]
    fn chain(&self, code: u64) -> usize {
        (code.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize & (self.heads.len() - 1)
    }

    #[inline(always)]
    fn find(&self, code: u64) -> Option<usize> {
        let mut number = self.heads[self.chain(code)];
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

    /// The place has no private value any more, for the running computation.
    pub fn forget(&mut self, code: u64, place: P) {
        if self.find(code).is_some() {
            self.put_with(code, place, 0, FINAL, false);
        }
    }

    /// All threads see a value of the place now. The private ones say nothing.
    pub fn drop_all(&mut self, code: u64) {
        let mut number = self.heads[self.chain(code)];
        while number != 0 {
            let private = &mut self.privates[number as usize - 1];
            if private.code == code {
                private.value = 0;
            }
            number = private.next;
        }
    }

    fn put_with(&mut self, code: u64, place: P, value: u32, low: Time, unfinished: bool) {
        let private = Private {
            code,
            place,
            value,
            next: 0,
            low,
            unfinished,
        };
        let older = self.running.last().map_or(0, |running| running.older);
        if let Some(at) = self.find(code).filter(|&at| at >= older) {
            let old = &mut self.privates[at];
            debug_assert!(old.place == place, "two places have one code");
            *old = Private {
                next: old.next,
                ..private
            };
        } else {
            self.add(private);
        }
    }

    #[inline]
    fn add(&mut self, mut private: Private<P>) {
        if self.privates.len() == self.heads.len() {
            self.grow();
        }
        let number = self.privates.len() as u32 + 1;
        let chain = self.chain(private.code);
        private.next = std::mem::replace(&mut self.heads[chain], number);
        self.filled[chain] = true;
        self.privates.push(private);
    }

    /// Twice the number of chains.
    #[cold]
    fn grow(&mut self) {
        self.heads = vec![0; self.heads.len() * 2];
        self.filled = vec![false; self.heads.len()];
        for at in 0..self.privates.len() {
            let chain = self.chain(self.privates[at].code);
            self.privates[at].next = std::mem::replace(&mut self.heads[chain], at as u32 + 1);
            self.filled[chain] = true;
        }
    }
}
