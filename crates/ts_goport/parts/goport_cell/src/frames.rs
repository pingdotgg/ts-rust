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
//! # A lost computation
//!
//! Another thread can compute the same fact. The first value stays, and the
//! thread that comes second has *lost*: its place has another value now, or the
//! commit of its group fails because one of the places has one. All values of
//! the other thread fit together, and the ones of this computation do not fit
//! to them: they can refer to other objects with the same content.
//!
//! So a lost computation leaves nothing (`lose_running`, `lose_group`). All
//! private values that were made since its `begin` go away, also those that
//! wait for an older computation, and what it has read says nothing to its
//! caller. The user of this module undoes the rest: `begin` keeps a mark of the
//! user, and the end of a lost computation gives it back. Then the caller takes
//! the value of the other thread, as if it had been there before.
//!
//! When a group is lost and its *head*, the fact that the caller asked for, has
//! no value, there is nothing to go on with. The caller keeps its own value,
//! and the whole statement is lost (`lose_statement`): nothing that it computes
//! after that is final, and it runs again (`end_statement`). When a lost
//! computation is around that place, the statement is good again.
//!
//! A computation can also change unfinished state that is older than itself,
//! and the user cannot take that back. It says so with `changes_older`. When it
//! is lost, the statement is lost, too: it makes that state again.
//!
//! # Caches
//!
//! A cache of the user can keep a value with the `low` of its computation
//! (`low_for_cache`). When a computation ends, the values that are not final
//! and were made since its start (`has_cached`)
//! - go away when the computation or its group is lost: they can refer to lost
//!   values;
//! - get its `low` or go away when its caller does not hear what it has read,
//!   and that was something older: a statement, or `end_final`. The `low` of a
//!   value can be the start of a computation inside of this one, which has read
//!   that, too;
//! - are final or go away when it is a statement in no other computation: a
//!   time says nothing after it. But a `low` of 0 stays: never final.
//!
//! A statement or `end_final` can read a cached value with the `low` of a
//! computation that has ended. The values that it leaves then go out at the end
//! of the next computation around it that has read unfinished state, or at the
//! end of the statement around it.
//!
//! # Values that are never final
//!
//! A computation that stops at a limit or reports an error is never final. Its
//! values are in no commit, so nobody would see that another thread has
//! published other ones for the same places. The statement can then have read
//! both: `first_mixed` finds that, and the statement is lost. When a statement
//! before it has made that value, all statements are (`Ended::AllLost`).
//! A statement that is directly in another one looks only at the values that it
//! has made. The one around it looks at the older ones, for both. With thousands
//! of older values that look can wait (`let_looks_wait`): all statements are lost
//! then, now or later.
//!
//! A statement that is lost many times runs with `keep`: all its values stay
//! private, so it comes to an end.
//!
//! # Notes
//!
//! A computation can have notes (`note`): numbers that its user needs at its
//! end. The user takes them with `take_notes`. The ones that nobody takes go to
//! the computation around it. `is_unread` is false for a computation with
//! notes, so its end is a slow one, and all others have no test more.
//!
//! # Loops
//!
//! The flow analysis of a loop reads the type that it has found so far
//! (`read_loop`). A value that comes from it is another one than after the
//! loop. So it says who has asked first: a thread that asks for the value, or
//! one that asks for the loop. No other thread may have it, also not when the
//! loop is complete. `is_from_loop` tells which values can be like that.
//!
//! # Without threads
//!
//! `Frames::new(false)` is for a thread that shares nothing. All its times are
//! `FINAL`, and its user writes each value to its place at once. It calls
//! `begin`, `end`, `put` and the like only when `is_on`.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::shared::PairMap;
use crate::store_only::HAS_STORE;
use crate::{lazy, stress};
use std::cell::{Cell, RefCell};

/// How many computations began before something was made. 0 is older than all.
// PERF: 4 bytes, because caches keep one with each value. A thread that begins
// 4 billion computations works for minutes.
pub type Time = u32;

/// Newer than all: nothing unfinished was read.
pub const FINAL: Time = Time::MAX;

/// The `low` of a computation that has read nothing unfinished and has notes.
const NOTED: Time = FINAL - 1;

/// The one of a computation that has asked for something, too (`note_asks`). With
/// it a final value is in a cache. Who began after that must not take the value,
/// or must ask for the same.
pub const ASKED: Time = FINAL - 2;

/// With more older values than that, the look at them can wait (`let_looks_wait`).
const FEW_OLDER: usize = 1000;

/// `first_mixed` has found no value.
const NONE: usize = usize::MAX;

/// The mark of a statement. Its user keeps the real one, because the statement
/// can run again.
const STATEMENT: u32 = u32::MAX;

/// The first number of chains of private values: a power of two.
const CHAINS: usize = if cfg!(miri) { 4 } else { 1 << 11 };

/// A value that is not final, for the place `P`. A computation has at most one
/// for a place. It hides the ones of the computations around it.
#[derive(Clone, Copy, Debug)]
pub struct Private<P> {
    /// A number that no other place has, and not 0.
    pub code: u64,
    pub place: P,
    pub value: u32,
    /// The next older value of its chain (its number from 1), or 0.
    next: u32,
    /// The oldest unfinished state that it depends on.
    low: Time,
    /// It says "this is being computed".
    unfinished: bool,
    /// It is such a mark, and who reads it closes a cycle. `low` is the start
    /// of the cycle then, and the reader depends on 0.
    is_cycle: bool,
}

/// The values of a computation that go to their places in one step, oldest
/// first.
#[derive(Debug)]
pub struct Group<P> {
    pub values: Vec<Private<P>>,
    /// The start of the computation.
    pub start: Time,
    older: u32,
    mark: u32,
}

/// A computation between `begin` and `end`.
#[derive(Debug)]
struct Running {
    start: Time,
    /// `low` of its caller.
    outer: Cell<Time>,
    /// The number of private values that are older.
    older: u32,
    /// The mark that `begin` got.
    mark: u32,
    /// The count that `begin` got.
    count: u32,
    /// The number, from 1, of the next older one with its `place_mark`, or 0.
    previous: u32,
    /// The code of its place, or 0 (`begin_place`).
    code: u64,
}

/// A statement between `begin_statement` and `end_statement`.
#[derive(Debug)]
#[must_use]
pub struct Statement {
    /// `lost`, `mixed`, `first_low` and `inner_low` of the statement around it.
    lost: Time,
    mixed: usize,
    first_low: Time,
    inner_low: Time,
}

/// How a statement ended.
#[derive(Debug)]
pub enum Ended<P> {
    Final,
    /// These values are final now. When their commit is lost, the statement is
    /// lost, too: it has seen its own values, and perhaps also the ones of the
    /// other thread. Then call `lose_group`.
    Group(Group<P>),
    /// The errors of the statement can be wrong. It must run again.
    Lost,
    /// As `Lost`, but the statement around it is lost, too. That one runs again,
    /// and this one with it.
    LostAround,
    /// The statement has used a value that a statement before it has made, and
    /// another thread has another one now. No private value is left, also none
    /// from before. So all statements must run again, in their order: what the
    /// first one computes can depend on it.
    AllLost,
}

/// The state of the frames of one thread.
pub struct Frames<P> {
    on: bool,
    /// The running statement is lost since this time, or `FINAL`.
    lost: Time,
    /// What `first_mixed` has found for the statements inside of the running
    /// one, when it is older than they are.
    mixed: usize,
    low: Cell<Time>,
    /// The start of the oldest loop that runs and was read (`read_loop`), or
    /// `FINAL`.
    read_loop: Cell<Time>,
    /// `low` of a computation that has read nothing.
    first_low: Time,
    /// The oldest unfinished state that the statements directly in the running
    /// one have read.
    inner_low: Time,
    /// See `let_looks_wait`.
    can_wait: bool,
    has_waited: Cell<bool>,
    /// When `first_mixed` has looked at thousands of older values.
    looked: Cell<Time>,
    /// See `reads`.
    reads: Cell<u64>,
    /// How often `note_asks` has moved it.
    asks_noted: Cell<u64>,
    /// `get` has read the mark of a cycle (`take_circle`).
    has_circle: Cell<bool>,
    /// The start of the newest computation.
    time: Time,
    /// `time` when a cache got its last value that is not final.
    cached: Cell<Time>,
    running: Vec<Running>,
    /// How many computations were lost.
    losses: u32,
    /// See `changes_older`: when a change was, and when its state was made.
    /// Both numbers grow. An older change of younger state says nothing more.
    changes: Vec<(Time, Time)>,
    /// The number, from 1, of the newest running computation with a code of
    /// each `place_mark`, or 0.
    // PERF: almost always there is none. The table grows with the stack, so also
    // with 100,000 computations nothing looks at many of them.
    marks: Vec<u32>,
    /// The private values, oldest first.
    privates: Vec<Private<P>>,
    /// The newest private value of each chain: its number from 1, or 0.
    heads: Vec<u32>,
    /// True for each chain that is not empty.
    // PERF: each read of a fact that is not computed looks here. It takes a
    // quarter of the cache lines of `heads`.
    filled: Vec<bool>,
    /// The notes of the running computations with the time of each, oldest
    /// first.
    notes: RefCell<Vec<(Time, u32)>>,
    /// Where the marks of `mark_notes` are in `notes` (`last_mark`).
    marked: RefCell<Vec<usize>>,
    /// What the running computations have asked for (`note_asks`), with the time
    /// of each, oldest first.
    asks: RefCell<Vec<(Time, u32)>>,
    /// The last one of them, or zeros.
    // PERF: mostly it is all that a computation has asked for.
    last_ask: Cell<(Time, u32)>,
    /// The start of the light computation that runs (`begin_light`), or 0.
    light: Cell<Time>,
    /// Final values that no other thread gets, by code (`keep_own`). When
    /// there are any, all of `filled` is true.
    own: Option<PairMap>,
}

/// The place of this code in a table of `marks` entries, a power of two.
#[inline(always)]
fn place_mark(code: u64, marks: usize) -> usize {
    chain_hash(code) & marks.wrapping_sub(1)
}

/// The place of the newest `mark` in `notes`, which is the last one of `marked`
/// then.
// PERF: many computations have no mark, and all notes of the ones in them.
fn last_mark(notes: &[(Time, u32)], marked: &mut Vec<usize>, mark: u32) -> Option<usize> {
    // The notes of a place can be gone, and there can be new ones.
    let is_mark = |at: usize| notes.get(at).is_some_and(|&(_, note)| note == mark);
    while marked.pop_if(|&mut at| !is_mark(at)).is_some() {}
    marked.last().copied()
}

#[inline(always)]
fn chain_hash(code: u64) -> usize {
    (code.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize
}

impl<P: Copy + PartialEq> Frames<P> {
    /// `on`: other threads can see the values of this one.
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            lost: FINAL,
            mixed: NONE,
            low: Cell::new(FINAL),
            read_loop: Cell::new(FINAL),
            first_low: FINAL,
            inner_low: FINAL,
            can_wait: false,
            has_waited: Cell::new(false),
            looked: Cell::new(0),
            reads: Cell::new(0),
            asks_noted: Cell::new(0),
            has_circle: Cell::new(false),
            time: if on { 0 } else { FINAL },
            cached: Cell::new(0),
            running: Vec::new(),
            losses: 0,
            changes: Vec::new(),
            marks: Vec::new(),
            privates: Vec::new(),
            heads: vec![0; CHAINS],
            filled: vec![false; CHAINS],
            notes: RefCell::default(),
            marked: RefCell::default(),
            asks: RefCell::default(),
            last_ask: Cell::default(),
            light: Cell::new(0),
            own: None,
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn is_on(&self) -> bool {
        HAS_STORE && self.on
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
        let low = self.low.get();
        if low >= ASKED { FINAL } else { low }
    }

    /// True when `low` is `FINAL` and the running computation has no notes and
    /// has asked for nothing.
    #[inline(always)]
    #[must_use]
    pub fn is_unread(&self) -> bool {
        self.low.get() == FINAL
    }

    /// Keeps `note` for the end of the running computation.
    pub fn note(&self, note: u32) {
        self.low.set(self.low.get().min(NOTED));
        self.notes.borrow_mut().push((self.time, note));
    }

    /// A new part of the notes has begun at `time`, with a `mark`. The ones of
    /// the part before it stay when `keeps` says so. Else they go away, and so
    /// does their mark.
    pub fn mark_notes(&self, mark: u32, time: Time, keeps: impl FnOnce(&[(Time, u32)]) -> bool) {
        let (mut notes, mut marked) = (self.notes.borrow_mut(), self.marked.borrow_mut());
        let last = last_mark(&notes, &mut marked, mark);
        if !keeps(&notes[last.map_or(0, |at| at + 1)..]) {
            notes.truncate(last.unwrap_or(0));
            marked.pop();
        }
        marked.push(notes.len());
        notes.push((time, mark));
    }

    /// The marks of the running computation go away (`mark_notes`).
    pub fn drop_marks(&self, mark: u32) {
        let (mut notes, mut marked) = (self.notes.borrow_mut(), self.marked.borrow_mut());
        while let Some(at) = last_mark(&notes, &mut marked, mark)
            && notes[at].0 >= self.start()
        {
            notes.remove(at);
            marked.pop();
        }
    }

    /// True when the running computation has notes.
    #[inline]
    #[must_use]
    pub fn has_notes(&self) -> bool {
        let notes = self.notes.borrow();
        notes.last().is_some_and(|&(time, _)| time >= self.start())
    }

    /// Looks at the notes of the running computation, oldest first.
    pub fn read_notes<T>(&self, read: impl FnOnce(&[(Time, u32)]) -> T) -> T {
        let (notes, start) = (self.notes.borrow(), self.start());
        read(&notes[notes.partition_point(|&(time, _)| time < start)..])
    }

    /// The notes of the running computation, oldest first. Then it has none.
    ///
    /// # Panics
    ///
    /// See `start`.
    pub fn take_notes(&mut self) -> Vec<u32> {
        let start = self.start();
        let notes = self.notes.get_mut();
        let first = notes.partition_point(|&(time, _)| time < start);
        notes.drain(first..).map(|(_, note)| note).collect()
    }

    /// The running computation has asked for `asks`, which is not 0. Its user
    /// knows what the number says. False when it was the last that this computation
    /// has asked for.
    #[inline]
    pub fn note_asks(&self, asks: u32) -> bool {
        self.repeat_asks();
        let (time, last) = self.last_ask.get();
        if last == asks && time >= self.asks_start() {
            return false;
        }
        self.push_asks(asks);
        true
    }

    /// The running computation takes a value of a cache that has asked for
    /// something. It has asked for that, too, before now.
    #[inline(always)]
    pub fn repeat_asks(&self) {
        self.reads.set(self.reads.get() + 1);
        self.asks_noted.set(self.asks_noted.get() + 1);
    }

    fn push_asks(&self, asks: u32) {
        self.asks.borrow_mut().push((self.time, asks));
        self.last_ask.set((self.time, asks));
        self.low.set(self.low.get().min(ASKED));
    }

    /// `asks` has got shorter.
    fn find_last_ask(&mut self) {
        let last = self.asks.get_mut().last().copied();
        self.last_ask.set(last.unwrap_or_default());
    }

    /// When the running computation has begun, also a light one. What it has
    /// asked for is not older.
    #[inline]
    #[must_use]
    pub fn asks_start(&self) -> Time {
        let start = self.running.last().map_or(0, |running| running.start);
        start.max(self.light.get())
    }

    /// True when the running computation has asked for something.
    #[inline(always)]
    #[must_use]
    pub fn has_asks(&self) -> bool {
        // PERF: mostly `low` says no.
        HAS_STORE && self.low.get() <= ASKED && self.last_ask.get().0 >= self.asks_start()
    }

    /// Moves at `note_asks`.
    #[inline(always)]
    #[must_use]
    pub fn asks_noted(&self) -> u64 {
        self.asks_noted.get()
    }

    /// What the running computation asks for from now on is apart from what it has
    /// asked for before, as in a light one. Gives what `end_part` needs.
    #[inline]
    #[must_use]
    pub fn begin_part(&mut self) -> Time {
        self.tick();
        self.light.replace(self.time)
    }

    /// It has asked for both. `has_asks`: also for something in this part.
    #[inline(always)]
    pub fn end_part(&mut self, part: Time, has_asks: bool) {
        self.light.set(part);
        if has_asks {
            self.drop_double_ask();
        }
    }

    /// Something in the running computation has ended. It can have asked for the
    /// same as the computation itself before.
    // PERF: then nobody looks at both again.
    #[inline]
    fn drop_double_ask(&mut self) {
        let start = self.asks_start();
        let asks = self.asks.get_mut();
        if let [.., (time, before), (_, last)] = asks[..]
            && before == last
            && time >= start
        {
            asks.pop();
            self.last_ask.set((time, before));
        }
    }

    /// All that the running computation has asked for, or 0. `join` makes one
    /// number of what comes first and of what comes then.
    #[inline]
    pub fn asks(&self, join: impl FnMut(u32, u32) -> u32) -> u32 {
        if self.has_asks() {
            self.join_asks(join)
        } else {
            0
        }
    }

    #[inline(never)]
    fn join_asks(&self, mut join: impl FnMut(u32, u32) -> u32) -> u32 {
        let start = self.asks_start();
        let mut list = self.asks.borrow_mut();
        let (_, mut all) = self.last_ask.get();
        if let [.., (time, _), _] = list[..]
            && time >= start
        {
            let first = list.partition_point(|&(time, _)| time < start);
            for &(_, asks) in list[first..].iter().rev().skip(1) {
                all = join(asks, all);
            }
            // PERF: one entry stays, so nobody joins the others again.
            list.truncate(first);
            list.push((self.time, all));
            self.last_ask.set((self.time, all));
        }
        all
    }

    /// `low`, for a cache that keeps it with a value, or `ASKED`. Who reads the
    /// value calls `depends_on` with it.
    #[inline(always)]
    #[must_use]
    pub fn low_for_cache(&self) -> Time {
        let low = self.low.get();
        if low >= NOTED || low == ASKED && !self.has_asks() {
            return FINAL;
        }
        self.cached.set(self.time);
        low
    }

    /// True when a cache can have a value that was made since `start` and is
    /// not final.
    #[inline(always)]
    #[must_use]
    pub fn has_cached(&self, start: Time) -> bool {
        self.cached.get() >= start
    }

    /// The running computation has read unfinished state that was made at
    /// `time`.
    #[inline(always)]
    pub fn depends_on(&self, time: Time) {
        if time == FINAL {
            return;
        }
        if time == ASKED {
            self.repeat_asks();
        } else {
            self.reads.set(self.reads.get() + 1);
            self.low.set(self.low.get().min(time));
        }
    }

    /// The running computation changes unfinished state that was made at `time`,
    /// as an inference in the context of a call around it. When it is lost,
    /// the change stays. So the statement is lost then, too.
    pub fn changes_older(&mut self, time: Time) {
        if time < self.running.last().map_or(0, |running| running.start) {
            while self.changes.pop_if(|&mut (_, made)| made >= time).is_some() {}
            self.changes.push((self.time, time));
        }
    }

    /// A cycle that began at `time` is closed. All computations since then are
    /// a part of it, also one that runs a statement inside of the cycle: who
    /// takes its value does not run the statement, and does not find the cycle.
    /// It is a read of unfinished state, so no memo keeps it (`reads`).
    #[cold]
    pub fn close_cycle(&self, mut time: Time) {
        self.reads.set(self.reads.get() + 1);
        let mut low = self.low.replace(0);
        for pair in self.running.windows(2).rev() {
            // A part of the cycle needs an older computation. All parts have
            // begun in that one, so it is a part, too.
            if low != 0 {
                time = time.min(low);
            }
            if pair[0].start < time {
                break;
            }
            low = pair[1].outer.replace(0);
        }
    }

    /// The running computation has read what a loop has found so far. The path
    /// that leads back to the loop is walked since `time`.
    #[inline]
    pub fn read_loop(&self, time: Time) {
        self.read_loop.set(self.read_loop.get().min(time));
        self.depends_on(time);
    }

    /// The path of a loop that is walked since `time` has ended.
    #[inline]
    pub fn end_loop(&self, time: Time) {
        if self.read_loop.get() >= time {
            self.read_loop.set(FINAL);
        }
    }

    /// True when the running computation has begun inside of a loop that was
    /// read, and depends on something older than itself. That can be the loop,
    /// or a computation that has read it. So no other thread may have the
    /// value.
    #[inline]
    #[must_use]
    pub fn is_from_loop(&self) -> bool {
        let running = self.running.last();
        running.is_some_and(|running| self.read_loop.get().max(self.low()) < running.start)
    }

    /// Moves when unfinished state is read, and at `note_asks`.
    #[inline(always)]
    #[must_use]
    pub fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// Moves when unfinished state is read.
    #[must_use]
    pub fn open_reads(&self) -> u64 {
        self.reads.get() - self.asks_noted.get()
    }

    /// A computation starts. Before it makes unfinished state. The caller gets
    /// `mark` again when the computation is lost.
    ///
    /// # Panics
    ///
    /// At the 4 billionth one.
    // PERF: this file has a path without a call for what happens a million
    // times, so it saves no registers. What is rare is a call at the end.
    #[inline(always)]
    pub fn begin(&mut self, mark: u32, count: u32) {
        if self.running.len() == self.running.capacity() {
            return self.begin_with_room(0, mark, count);
        }
        self.begin_with(0, 0, mark, count);
    }

    #[inline(always)]
    fn begin_with(&mut self, code: u64, previous: u32, mark: u32, count: u32) {
        self.tick();
        self.running.push(Running {
            start: self.time,
            outer: Cell::new(self.low.replace(self.first_low)),
            older: self.privates.len() as u32,
            mark,
            count,
            previous,
            code,
        });
        stress::pause_at(stress::Place::Begin);
    }

    #[inline(always)]
    fn tick(&mut self) {
        self.time += 1;
        assert!(self.time < ASKED, "too many computations");
    }

    /// A computation starts that makes no unfinished state, so it is not in
    /// `running`. Gives what the one around it has read, for `end_light`.
    #[inline(always)]
    #[must_use]
    pub fn begin_light(&mut self) -> (Time, Time) {
        stress::pause_at(stress::Place::Begin);
        self.tick();
        let light = self.light.replace(self.time);
        (self.low.replace(self.first_low), light)
    }

    /// The computation around it goes on, and depends on what this one has
    /// read.
    #[inline(always)]
    pub fn end_light(&self, (outer, light): (Time, Time)) {
        self.low.set(self.low.get().min(outer));
        self.light.set(light);
    }

    /// `begin` or `begin_place`, after `running` has grown.
    #[cold]
    #[inline(never)]
    fn begin_with_room(&mut self, code: u64, mark: u32, count: u32) {
        self.running.reserve(64);
        let marks = self.running.capacity().next_power_of_two().max(1024);
        if marks > self.marks.len() {
            self.marks = vec![0; marks];
            for (number, running) in (1..).zip(&mut self.running) {
                if running.code != 0 {
                    let newest = &mut self.marks[place_mark(running.code, marks)];
                    running.previous = std::mem::replace(newest, number);
                }
            }
        }
        if code == 0 {
            self.begin(mark, count);
        } else {
            self.begin_place(code, mark, count);
        }
    }

    /// As `begin`, for a computation of the place with this code that can ask
    /// for the same place again. With one thread the outer computation is the
    /// last one that writes the value. So the inner one is a part of it: its
    /// value does not go out before.
    ///
    /// # Panics
    ///
    /// See `begin`.
    #[inline(always)]
    pub fn begin_place(&mut self, code: u64, mark: u32, count: u32) {
        if self.running.len() == self.running.capacity() {
            return self.begin_with_room(code, mark, count);
        }
        let number = self.running.len() as u32 + 1;
        let at = place_mark(code, self.marks.len());
        let previous = std::mem::replace(&mut self.marks[at], number);
        self.begin_with(code, previous, mark, count);
        if previous != 0 {
            self.join_same_place(code, previous);
        }
    }

    /// The start of the computation of the same place that the running one is
    /// inside of (`begin_place`).
    #[inline]
    #[must_use]
    pub fn in_itself_since(&self) -> Option<Time> {
        let running = self.running.last()?;
        let mut outer = self.of_place(running.code, running.previous);
        outer.next()
    }

    /// The starts of the running computations of the place with this code,
    /// newest first. `number`: the newest one with its `place_mark`.
    fn of_place(&self, code: u64, number: u32) -> impl Iterator<Item = Time> + '_ {
        let at = |number: u32| Some(&self.running[number.checked_sub(1)? as usize]);
        let chain = std::iter::successors(at(number), move |running| at(running.previous));
        chain.filter(move |it| it.code == code).map(|it| it.start)
    }

    /// The computation that has begun now is a part of the one around it for the
    /// same place, when there is one. That one is a part of the next one, and so
    /// on, so it waits for the oldest.
    // PERF: a type without an end asks for itself 100,000 times, one in the other.
    // So nothing walks to the oldest one.
    #[cold]
    #[inline(never)]
    fn join_same_place(&self, code: u64, previous: u32) {
        if let Some(outer) = self.of_place(code, previous).next() {
            // The memos must know it: later the slot has a value.
            lazy::touch();
            self.depends_on(outer);
        }
    }

    /// The start of the newest running computation of the place with this code
    /// (`begin_place`). So a computation is its own mark "this is being
    /// computed": who asks calls `depends_on`.
    #[inline]
    #[must_use]
    pub fn running_since(&self, code: u64) -> Option<Time> {
        let newest = self.marks.get(place_mark(code, self.marks.len()))?;
        self.of_place(code, *newest).next()
    }

    /// Takes the running computation from the stack.
    #[inline(always)]
    fn pop(&mut self) -> Running {
        let running = self.running.pop().expect("a computation runs");
        if running.code != 0 {
            let at = place_mark(running.code, self.marks.len());
            self.marks[at] = running.previous;
        }
        running
    }

    /// True when nothing but statements runs. So what is found now belongs to
    /// no fact.
    #[must_use]
    pub fn runs_only_statements(&self) -> bool {
        (self.running.iter()).all(|running| running.mark == STATEMENT)
    }

    /// The codes of the slots whose computations run.
    pub fn running_codes(&self) -> impl Iterator<Item = u64> + '_ {
        let codes = self.running.iter().map(|running| running.code);
        codes.filter(|&code| code != 0)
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

    /// The count that the running computation got when it began.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.running.last().expect("a computation runs").count
    }

    /// The running computation ends, and it has read nothing that is
    /// unfinished (`is_unread`).
    #[inline(always)]
    pub fn end_unread(&mut self) {
        debug_assert!(self.is_unread(), "it has read unfinished state");
        let running = self.pop_final();
        self.low.set(running.outer.get());
    }

    /// `end_unread`, also when it has notes (`low` is `FINAL`).
    #[inline(never)]
    pub fn end_noted(&mut self) {
        let running = self.pop_final();
        self.end_low(&running);
    }

    #[inline(always)]
    fn pop_final(&mut self) -> Running {
        debug_assert!(self.low() == FINAL, "it has read unfinished state");
        let running = self.pop();
        debug_assert!(
            (self.privates[running.older as usize..].iter())
                .all(|made| made.value == 0 || made.low != FINAL),
            "a final value is in the list"
        );
        debug_assert!(
            self.waits_since(running.older as usize) == FINAL,
            "a value waits that was made in a final one"
        );
        running
    }

    /// After `pop`: `low` is again the one of the computation around it, which
    /// gets the notes, and has asked for the same. Gives back the `low` of the
    /// one that has ended.
    #[inline]
    fn end_low(&mut self, running: &Running) -> Time {
        let notes = self.notes.get_mut();
        if self.running.is_empty() {
            notes.clear();
            self.asks.get_mut().clear();
            self.last_ask.set((0, 0));
        }
        let mut outer = running.outer.get();
        if self.last_ask.get().0 >= running.start {
            outer = outer.min(ASKED);
            self.drop_double_ask();
        } else if notes.last().is_some_and(|&(time, _)| time >= running.start) {
            outer = outer.min(NOTED);
        }
        self.low.replace(outer)
    }

    /// The running computation ends. When it gives back a group, its values
    /// are final and in no list.
    #[inline(always)]
    pub fn end(&mut self) -> Option<Group<P>> {
        if self.is_unread() {
            self.end_unread();
            return None;
        }
        if self.low() == FINAL {
            self.end_noted();
            return None;
        }
        self.end_read()
    }

    #[inline(never)]
    fn end_read(&mut self) -> Option<Group<P>> {
        let running = self.pop();
        let low = self.end_low(&running);
        if low < running.start {
            // It is a part of an outer computation, and so is its caller.
            self.depends_on(low);
            return None;
        }
        self.take(&running, low)
    }

    /// The running computation ends. All threads see its value, so its caller
    /// does not depend on what it has read. The values in the group are final,
    /// as after `end`. The others wait for an older computation.
    pub fn end_final(&mut self) -> Option<Group<P>> {
        let running = self.pop();
        let low = self.end_low(&running);
        let made = &mut self.privates[running.older as usize..];
        if low < running.start {
            // The computations around this one do not hear of `low`.
            for private in made {
                private.low = private.low.min(low);
            }
            return None;
        }
        if made.is_empty() {
            return None;
        }
        self.take(&running, low)
    }

    /// True when the running computation depends on nothing but itself, and no
    /// value waits for its end, but for the place with this code, which can say
    /// "this is being computed". Its value is then final. After it is published
    /// comes `end_alone`.
    // PERF: most values that are not final at once are like that. A group takes
    // longer.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[inline(always)]
    #[must_use]
    pub fn is_alone(&self, code: u64) -> bool {
        let running = self.running.last().expect("a computation runs");
        self.low.get() >= running.start
            && match self.privates.get(running.older as usize..) {
                Some([]) => true,
                Some([made]) => made.code == code && made.unfinished,
                _ => false,
            }
    }

    /// The running computation ends, after `is_alone`.
    #[inline(never)] // Each kind of slot has a caller.
    pub fn end_alone(&mut self) {
        let running = self.pop();
        self.end_low(&running);
        if self.privates.len() > running.older as usize {
            self.pop_private();
        }
    }

    /// The running computation is lost: another thread has given its place a
    /// value. It ends and leaves nothing. Gives back the mark of its `begin`.
    ///
    /// # Panics
    ///
    /// See `start`.
    pub fn lose_running(&mut self) -> u32 {
        let running = self.pop();
        self.low.set(running.outer.get());
        self.leave_nothing(running.start, running.older as usize);
        running.mark
    }

    /// Begins a computation of which only the result is looked at. It leaves
    /// nothing, and its caller sets back what it has changed of older state.
    /// Gives what `end_trial` needs.
    #[must_use]
    pub fn begin_trial(&mut self, mark: u32) -> Vec<(Time, Time)> {
        self.begin(mark, 0);
        std::mem::take(&mut self.changes)
    }

    /// As `lose_running`, for `begin_trial`. Also true when the trial has
    /// changed older state.
    ///
    /// # Panics
    ///
    /// See `start`.
    pub fn end_trial(&mut self, changes: Vec<(Time, Time)>) -> (u32, bool) {
        let has_changed = self.has_changed_older(self.start());
        self.changes = changes;
        (self.lose_running(), has_changed)
    }

    /// The commit of `group` has failed, and its head has a value of another
    /// thread. So its computation, which has ended, was lost and leaves
    /// nothing. Before anything else happens. Gives back the mark of its
    /// `begin`.
    pub fn lose_group(&mut self, group: &Group<P>) -> u32 {
        self.leave_nothing(group.start, group.older as usize);
        group.mark
    }

    /// The commit of `group`, of `end_final`, has failed. Its values go away.
    /// The computation itself has not lost, so its errors stay. When they can
    /// be wrong because a statement inside has seen a mix, the statement around
    /// it still runs again.
    pub fn drop_group(&mut self, group: &Group<P>) {
        self.drop_from(group.older as usize);
    }

    /// Moves when a computation is lost.
    #[must_use]
    pub fn losses(&self) -> u32 {
        self.losses
    }

    fn leave_nothing(&mut self, start: Time, older: usize) {
        self.losses += 1;
        self.drop_from(older);
        for notes in [self.notes.get_mut(), self.asks.get_mut()] {
            notes.truncate(notes.partition_point(|&(time, _)| time < start));
        }
        self.find_last_ask();
        // What was lost inside of it does not matter any more.
        if self.lost >= start {
            self.lost = FINAL;
        }
        if self.has_changed_older(start) {
            self.lose();
        }
    }

    /// Since `start`, something has changed state that is older than that
    /// (`changes_older`).
    #[must_use]
    pub fn has_changed_older(&self, start: Time) -> bool {
        (self.changes.iter()).any(|&(time, made)| time >= start && made < start)
    }

    /// Drops all private values but the oldest `older` ones.
    fn drop_from(&mut self, older: usize) {
        while self.privates.len() > older {
            self.pop_private();
        }
        if self.mixed >= older {
            // The statement that has seen it is lost, or it is gone, too.
            self.mixed = NONE;
        }
    }

    /// Takes the newest private value out.
    #[inline]
    fn pop_private(&mut self) -> Private<P> {
        let private = self.privates.pop().expect("there is one");
        let chain = self.chain(private.code);
        self.heads[chain] = private.next;
        self.filled[chain] = private.next != 0 || self.own.is_some();
        private
    }

    /// Takes the private values of `running` out of the list. Those that depend
    /// on something before its start stay there: a statement inside of it has
    /// left them, or the computation depends on it (`low`).
    fn take(&mut self, running: &Running, low: Time) -> Option<Group<P>> {
        let Running { start, mark, .. } = *running;
        let older = running.older as usize;
        // PERF: thousands of values can wait for one computation, and thousands
        // of others end inside of it. So what is at the front stays in place.
        let waits = |made: &&Private<P>| {
            made.value != 0 && !made.unfinished && made.low < start && made.low <= low
        };
        let mut first = older + self.privates[older..].iter().take_while(waits).count();
        let mut values = Vec::with_capacity(self.privates.len() - first);
        while self.privates.len() > first {
            let private = self.pop_private();
            // This value hides an older one of a computation that has ended.
            if let Some(at) = self.find(private.code).filter(|&at| at >= older) {
                self.privates[at].value = 0;
                first = first.min(at);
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
        let older = running.older;
        (!values.is_empty()).then_some(Group {
            values,
            start,
            older,
            mark,
        })
    }

    /// A statement starts: code that has no result but its errors. `keep`: all
    /// its values stay private, so it cannot be lost.
    #[inline]
    pub fn begin_statement(&mut self, keep: bool) -> Statement {
        if self.running.is_empty() {
            self.changes.clear();
        }
        let first_low = if keep { 0 } else { self.first_low };
        let statement = Statement {
            lost: std::mem::replace(&mut self.lost, FINAL),
            mixed: std::mem::replace(&mut self.mixed, NONE),
            first_low: std::mem::replace(&mut self.first_low, first_low),
            inner_low: std::mem::replace(&mut self.inner_low, FINAL),
        };
        self.begin(STATEMENT, 0);
        statement
    }

    /// `first_mixed` need not look at thousands of older values for each statement.
    /// With `can_wait` = false that ends. When it is true then, a look is due: a
    /// statement that depends on 0 does it.
    #[must_use]
    pub fn let_looks_wait(&mut self, can_wait: bool) -> bool {
        self.can_wait = can_wait;
        self.has_waited.take()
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
        // A value that the statement has read was made after the state that it
        // waits for, so also after the start of a computation that is older than
        // that state. All others say nothing. A value that is never final tells
        // no time.
        // PERF: there can be thousands of values, and almost all statements are
        // directly in another one, which looks at the older ones once.
        let low = self.low().min(self.inner_low);
        let is_inner = self.is_directly_in_statement();
        let mut around = self.running.iter().rev();
        let around = around.find(|running| is_inner || running.start <= low);
        let mut from = around.map_or(0, |running| running.older as usize);
        // PERF: the body of each test in a test file is such a statement. A file of
        // Hono with 44,000 values took three times as long with a look for each one.
        // So there are not more looks than computations.
        let older = self.running.last().map_or(0, |it| it.older as usize);
        if from == 0 && older > FEW_OLDER {
            let waits = self.can_wait && self.time - self.looked.get() < older as Time;
            self.has_waited.set(waits);
            if waits {
                from = older;
            } else {
                self.looked.set(self.time);
            }
        }
        let mut numbers = from..self.privates.len();
        let found = numbers.find(|&at| {
            let Private { place, value, .. } = self.privates[at];
            value != 0 && ![0, value].contains(&known(place))
        });
        found.unwrap_or(NONE)
    }

    /// True when a statement runs, and nothing between it and the statement around
    /// it. When that one is lost, this one runs again. A fact between them could go
    /// out before.
    fn is_directly_in_statement(&self) -> bool {
        let around = self.running.len().checked_sub(2);
        around.is_some_and(|around| self.running[around].mark == STATEMENT)
    }

    /// Ends the statement when it has read no unfinished state and has left
    /// nothing. Else it changes nothing and gives back false.
    // PERF: three of four statements are like that.
    #[inline(always)]
    #[must_use]
    pub fn end_quiet_statement(&mut self, statement: &Statement) -> bool {
        let has_left_nothing = |running: &Running| {
            running.older as usize == self.privates.len() && running.start <= self.inner_low
        };
        let is_quiet = self.low.get() >= ASKED
            && self.lost == FINAL
            && self.mixed == NONE
            && self.running.last().is_some_and(has_left_nothing);
        if is_quiet {
            let running = self.pop();
            if self.is_unread() {
                self.low.set(running.outer.get());
            } else {
                self.end_low(&running);
            }
            self.first_low = statement.first_low;
            self.inner_low = statement.inner_low;
            self.mixed = statement.mixed;
            self.lost = statement.lost;
        }
        is_quiet
    }

    /// The statement ends. What it has read says nothing about the code around
    /// it. `mixed` is the answer of `first_mixed`.
    ///
    /// # Panics
    ///
    /// See `start`.
    #[inline]
    #[allow(clippy::needless_pass_by_value)] // A statement ends once.
    pub fn end_statement(&mut self, statement: Statement, mixed: usize) -> Ended<P> {
        let mut inner_low = statement.inner_low;
        // With `keep` nobody looks at them.
        if self.first_low != 0 && self.is_directly_in_statement() {
            let read = self.low().min(self.inner_low);
            inner_low = inner_low.min(read);
        }
        self.inner_low = inner_low;
        let running = self.pop();
        let low = self.end_low(&running);
        self.first_low = statement.first_low;
        self.mixed = statement.mixed;
        let lost = std::mem::replace(&mut self.lost, statement.lost) != FINAL;
        let older = running.older as usize;
        let is_lost = lost || mixed != NONE;
        let changes_stay = is_lost && self.has_changed_older(running.start);
        if (mixed < older || changes_stay) && !self.running.is_empty() {
            // The statement around this one runs again, and this one with it.
            self.drop_from(older);
            if mixed < older {
                self.mixed = self.mixed.min(mixed);
            }
            self.lose();
            return Ended::LostAround;
        }
        if mixed < older {
            self.drop_from(0);
            return Ended::AllLost;
        }
        if is_lost {
            self.drop_from(older);
            return Ended::Lost;
        }
        // A computation that stopped at a limit is never final, and so is each
        // value that was made in it: `low` lowers theirs. But a statement
        // inside can have left values that depend on this one, and `low` does
        // not say so.
        match self.take(&running, low) {
            Some(group) => Ended::Group(group),
            None => Ended::Final,
        }
    }

    /// The commit of `group` was lost, and the caller has no value of another
    /// thread to go on with. Its result can refer to lost values, so the
    /// statement is lost. `known` says for each value whether its place has a
    /// value now that all threads see.
    pub fn lose_statement(&mut self, group: Group<P>, known: &[bool]) {
        self.lose();
        for (private, known) in group.values.into_iter().zip(known) {
            if !known {
                self.add(Private { low: 0, ..private });
            }
        }
    }

    /// The running statement is lost: it has read values that do not fit
    /// together, or an answer that another thread does not have.
    pub fn lose(&mut self) {
        self.lost = self.lost.min(self.time);
        self.depends_on(0);
    }

    /// The running statement is lost, so it runs again, with each statement in
    /// it. The values of the ones that have ended can be gone, and code that
    /// needs them would find other errors now.
    #[inline]
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost != FINAL
    }

    /// Takes all private values out, when no computation runs. The memos must
    /// be empty, or the caller knows that the values are final.
    pub fn take_all(&mut self) -> Option<Group<P>> {
        debug_assert!(self.is_idle(), "a computation runs");
        self.low.set(FINAL);
        self.notes.get_mut().clear();
        self.asks.get_mut().clear();
        self.last_ask.set((0, 0));
        self.light.set(0);
        let all = Running {
            start: 0,
            outer: Cell::new(FINAL),
            older: 0,
            mark: 0,
            count: 0,
            previous: 0,
            code: 0,
        };
        self.take(&all, FINAL)
    }

    /// No computation runs.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.running.is_empty()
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

    /// The private values that are ready, each with its place.
    pub fn ready(&self) -> impl Iterator<Item = (P, u32)> + '_ {
        let ready = self.privates.iter();
        let ready = ready.filter(|made| made.value != 0 && !made.unfinished);
        ready.map(|made| (made.place, made.value))
    }

    /// As `ready`, each with the code of its place.
    pub fn ready_with_codes(&self) -> impl Iterator<Item = (u64, P, u32)> + '_ {
        let ready = self.privates.iter();
        let ready = ready.filter(|made| made.value != 0 && !made.unfinished);
        ready.map(|made| (made.code, made.place, made.value))
    }

    /// What the private values wait for that were made after the first `older`
    /// ones: the start of the oldest such computation, or `FINAL`. A value that
    /// is never final waits for nothing.
    #[must_use]
    pub fn waits_since(&self, older: usize) -> Time {
        let made = self.privates.get(older..).unwrap_or_default().iter();
        let waits = made.filter(|made| made.value != 0 && made.low != 0 && !made.unfinished);
        waits.map(|made| made.low).min().unwrap_or(FINAL)
    }

    /// False when `get` finds nothing. The answer takes a few instructions.
    // PERF: almost all chains are empty.
    #[inline(always)]
    #[must_use]
    pub fn may_have(&self, code: u64) -> bool {
        // As `chain`: `filled` and `heads` have one length.
        self.filled[chain_hash(code) & (self.filled.len() - 1)]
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
        if let Some(at) = self.find(code)
            && let private = &self.privates[at]
            && private.value != 0
        {
            if private.is_cycle {
                self.has_circle.set(true);
            }
            self.depends_on(if private.is_cycle { 0 } else { private.low });
            return private.value;
        }
        self.get_own(code)
    }

    /// As `get`, but the running computation does not depend on the value.
    #[must_use]
    pub fn peek(&self, code: u64) -> u32 {
        self.find(code).map_or(0, |at| self.privates[at].value)
    }

    /// The last `get` was for `code`. When it has read the mark of a cycle
    /// (`put_unfinished`), the running computation has closed a circle: the codes
    /// of the computations in it, newest first, without the one of the mark.
    // PERF: rare, so `get` has only a flag.
    #[inline]
    pub fn take_circle(&self, code: u64) -> Option<impl Iterator<Item = u64>> {
        if !self.has_circle.take() {
            return None;
        }
        let at = self.find(code)?;
        let is_older = |running: &Running| running.older as usize <= at;
        let since = self.running.partition_point(is_older);
        let codes = self.running[since..].iter().rev().map(|it| it.code);
        Some(codes.filter(|&code| code != 0))
    }

    /// As `get`, for the computation that has set the mark of the place. It
    /// does not depend on the mark.
    #[must_use]
    pub fn get_result(&self, code: u64) -> u32 {
        match self.find(code).map(|at| &self.privates[at]) {
            Some(private) if private.unfinished => private.value,
            _ => self.get(code),
        }
    }

    /// The value of `keep_own`, or 0.
    #[must_use]
    pub fn get_own(&self, code: u64) -> u32 {
        (self.own.as_ref()).map_or(0, |own| own.get(code).unwrap_or(0))
    }

    /// Keeps a final value of a place that only this thread shall have. `get`
    /// finds it, and who reads it depends on nothing.
    pub fn keep_own(&mut self, code: u64, value: u32) {
        let own = self.own.get_or_insert_with(|| {
            self.filled.fill(true);
            PairMap::private()
        });
        own.set(code, value);
    }

    /// Forgets the values of `keep_own`.
    pub fn drop_own(&mut self) {
        self.own = None;
        for (filled, &head) in self.filled.iter_mut().zip(&self.heads) {
            *filled = head != 0;
        }
    }

    /// The place of the private value of this code.
    #[must_use]
    pub fn place(&self, code: u64) -> Option<P> {
        self.find(code).map(|at| self.privates[at].place)
    }

    /// The chain of the place with this code.
    #[inline(always)]
    fn chain(&self, code: u64) -> usize {
        chain_hash(code) & (self.heads.len() - 1)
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
    /// computation has read. When that is nothing (`low` is `FINAL`), the value
    /// is final and goes to its place at once, not here.
    pub fn put(&mut self, code: u64, place: P, value: u32) {
        self.put_with(code, place, value, self.low(), false);
    }

    /// As `put`, for a value that never goes to its place. The running
    /// computation does not depend on it, but who reads it does.
    pub fn put_for_job(&mut self, code: u64, place: P, value: u32) {
        self.put_with(code, place, value, 0, false);
    }

    /// Sets a value that says "this is being computed", until `put` changes it.
    /// Who reads it depends on the running computation. `is_cycle`: the value
    /// of who reads it is never final.
    pub fn put_unfinished(&mut self, code: u64, place: P, value: u32, is_cycle: bool) {
        let running = self.running.last();
        let start = running.map_or(self.time, |running| running.start);
        let low = if is_cycle { start } else { self.time };
        self.put_with(code, place, value, low, true);
        if is_cycle && let Some(at) = self.find(code) {
            self.privates[at].is_cycle = true;
        }
        // So the value of the computation is private too, and `end` takes this
        // one out.
        self.depends_on(self.time);
    }

    /// True when the private value of the place says "this is being computed".
    #[must_use]
    pub fn is_unfinished(&self, code: u64) -> bool {
        (self.find(code)).is_some_and(|at| self.privates[at].unfinished)
    }

    /// When the place got the mark that it has, if that was before `time` or if
    /// it is the mark of a cycle. The reader closes the cycle since then.
    #[must_use]
    pub fn mark_before(&self, code: u64, time: Time) -> Option<Time> {
        let private = &self.privates[self.find(code)?];
        let is_before = private.is_cycle || (1..time).contains(&private.low);
        (private.unfinished && is_before).then_some(private.low)
    }

    /// The place has no private value any more, for the running computation.
    pub fn forget(&mut self, code: u64, place: P) {
        if self.find(code).is_some() {
            self.put_with(code, place, 0, FINAL, false);
        }
    }

    /// All threads see a value of the place now. The private ones say nothing.
    #[cold]
    #[inline(never)]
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
            is_cycle: false,
        };
        let older = self.running.last().map_or(0, |running| running.older);
        if let Some(at) = self.find(code).filter(|&at| at >= older as usize) {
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
        self.filled = vec![self.own.is_some(); self.heads.len()];
        for at in 0..self.privates.len() {
            let chain = self.chain(self.privates[at].code);
            self.privates[at].next = std::mem::replace(&mut self.heads[chain], at as u32 + 1);
            self.filled[chain] = true;
        }
    }
}
