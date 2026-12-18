//! The order of the types in the check of one file. Not in Go.
//!
//! Go reads which of two types is newer, and whether a value is known yet. In
//! a store (`checker/worker.rs`) other threads make types and values at any
//! time. So such an answer has to be the one of a checker that has only the
//! file of this job, or the imports that decide and then this file
//! (`fast_check::Pass::check_alone`).
//!
//! What another thread does cannot change an answer here, because of this:
//! - **A type of this job** (`Checker::is_of_this_job`) is one that this thread
//!   has made since the job began. A computation that this job skips, because
//!   its value is known, has made all types that it needs. So nobody had needed
//!   the type before the step at which this job made it, and that is the step
//!   at which the check of only this file makes it. The order of two such
//!   types is the order of these steps.
//! - **A type of another job** has no order for this one, but it can contain
//!   the other type (`Checker::is_made_from`). Then it is newer in each check.
//! - **A slot that is empty** says that no job has asked, so this one has not
//!   asked, too. A slot that has a value can have it from another job, also the
//!   slot of a type of this job. Where that decides, it is a sign
//!   (`Checker::first_decides`).
//!
//! An answer that needed the order of this job is never final
//! (`Checker::never_final`): the next file has another order. And in Go it can
//! be another one here, too, when the same checker has checked other files
//! before. So the file can need a second check
//! (`Checker::own_order_decides`, `Checker::note_first`).

use std::cell::{Cell, OnceCell};
use std::hash::{BuildHasher, Hash};
use std::ops::Range;
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use rustc_hash::FxBuildHasher;

use goport_cell::small::SmallVec;
use goport_cell::store_only::HAS_STORE;

use crate::checker::asks::{CONSTRAINT, FORM, NEEDED, NO_CONSTRAINT};
use crate::checker::shared_rules::{OtherCreator, WORK_OF_ONE};
use crate::checker::store_stats::Stats;
use crate::checker::tables::ObjectIds;
use crate::checker::utilities_p1::GIVEN_OBJECT_FLAGS;
use crate::prelude::*;
use crate::program::{files_to_check_before, goes_before, is_small_program};
use crate::switch::OfThreads;

/// What the rules know about the job that runs. A new job starts with nothing.
#[derive(Default)]
pub struct JobOrder {
    /// The file of the job.
    pub file: Node,
    /// Rule `known`: the conditional types that are the restrictive form of a
    /// type, when this job has asked for that form. True when it has asked for
    /// their distributive constraint before: Go keeps that one.
    restrictive: RefCell<Notes<bool>>,
    /// Rule `known`: the conditional types whose distributive constraint this
    /// job has asked for. False when it asked for them as a restrictive form
    /// before. The ones without a constraint are not here.
    distributive: RefCell<Notes<bool>>,
    /// `Checker::find_for_others` runs.
    pub looks_for_others: bool,
    /// Rule `known`: the types whose alias can be another one, if this job has
    /// asked for the type of a member before (`Checker::type_with_alias`).
    aliases: Notes<()>,
    /// Rule `depth`: the base constraints that this job has asked for
    /// (`Checker::base_constraint_in_chain`).
    pub constraints: ConstraintNotes,
    /// One of `constraints` has `needs_order`.
    pub has_own_constraints: bool,
    /// PERF: the types on the chains that begin at these types
    /// (`Checker::is_on_way_of_known`).
    pub ways: FxHashMap<TypeId, Way>,
    /// Where a chain of base constraints came to the last level of Go
    /// (`Checker::has_passed_last_level`).
    pub last_levels: Vec<TypeId>,
    /// A chain of base constraints was cut. Go makes each value in this checker, and
    /// asks for base constraints on its way. So the chain can end at one of these in
    /// Go when this job has found the value (the type of a method that returns
    /// `Kinds[Of<k>["a"]]`). Then a type has another constraint there, and a
    /// comparison that fails here does not fail.
    pub has_cut_chain: bool,
    /// `Checker::try_chain` runs.
    pub tries_constraint: bool,
    /// PERF: it has no answer, so what is left of it does not matter.
    pub trial_fails: bool,
    /// How many had no answer.
    pub vain_trials: u32,
    /// How much work the job has done (`Checker::count_work`).
    pub work: u32,
    pub limits: JobLimits,
    /// When the job began the variances that it computes now, and how much work
    /// it had done then.
    pub variances_from: (Time, u32),
    /// The most comparisons in a part of the proof for them
    /// (`Checker::size_of_order_test`).
    pub test_size: i32,
    /// `Checker::guess` runs until the job has done so much work. 0: it has no
    /// answer.
    pub guess: Cell<Option<u32>>,
    /// How much work its guesses have done (`Checker::guess`).
    pub guessed: u32,
    /// The part of it that is for questions about other files.
    work_for_others: u32,
    /// How much of `MORE_OF_JOB` its guesses have used.
    pub more_work: u32,
    /// The same for its types (`Checker::type_count`), or 0.
    pub guess_types: u32,
    /// A trial has found that a value needs itself which was in evaluation before
    /// it (`Checker::try_out`).
    pub closes_cycle: bool,
    /// Where the order of the types of other jobs decides an inference, this check
    /// takes them as nested (`Checker::order_is_open`).
    pub in_other_order: bool,
    /// The questions about that order whose answer has changed an inference
    /// (`Checker::order_is_open`). Two checks have both answers only when there is
    /// one.
    pub open_questions: RefCell<FxHashSet<u64>>,
    /// The questions about that order where this check went on with an inference
    /// (`Checker::infer_in_doubt`). In the check with `in_other_order`: the ones of
    /// the first check.
    pub went_on: FxHashSet<u64>,
    /// The questions that `Checker::nested` has left open since somebody took this.
    pub asked: Cell<u64>,
    /// The imports in whose values the order decides
    /// (`Checker::order_is_open`).
    pub open_imports: RefCell<FxHashSet<Node>>,
    /// The order of types decides, also without a question about who made one
    /// first.
    pub is_open_by_order: Cell<bool>,
    /// The check ends when it has made so many types, and this is not 0
    /// (`Checker::end_long_check`).
    pub most_types: u32,
    /// Pays for this check (`Checker::is_over_budget`).
    pub budget: Option<OfThreads<Budget>>,
    /// `Checker::tell_sign` has told that the file has a sign.
    pub has_told: Cell<bool>,
    /// `Checker::tell_private_values`.
    told_private: Cell<u64>,
    /// The file has outputs. They need the types of the checker that has checked
    /// it.
    pub has_outputs: bool,
    /// The part of `Checker::all_work` that is paid.
    paid: Cell<u64>,
    /// The first and the last id of the types that each trial of this job has
    /// made (`Checker::try_out`), in their order.
    tried: Vec<(u32, u32)>,
    /// `Checker::own_order_decides`.
    pub own_order_decides: Cell<bool>,
    /// `Checker::has_files_before`.
    has_files_before: OnceCell<bool>,
    /// The types of the last comparison that decides if there is an error
    /// (`Checker::check_type_related_to_and_optionally_elaborate`).
    pub decides_error: Cell<(TypeId, TypeId)>,
    /// `files_to_check_before`: the check of only this file says what Go says.
    is_like_go: OnceCell<bool>,
    /// `Checker::note_first`.
    pub firsts: RefCell<Firsts>,
    /// `Checker::keep_from_loop`.
    pub loops: RefCell<Loops>,
    /// `Checker::asks`.
    asks: Cell<u32>,
    /// How many times `Checker::nesting` did not know it.
    open_levels: Cell<u32>,
    /// PERF: what `Checker::last_file_of` has found, and if that is a file before
    /// the one of the job.
    last_files: RefCell<FxHashMap<TypeId, (Node, bool)>>,
    /// PERF: `Checker::parts_since` of the types on the stacks, with its `since`.
    parts: RefCell<FxHashMap<TypeId, (u32, Box<[u32]>)>>,
    /// PERF: what `Checker::size_of_type` has counted.
    sizes: RefCell<FxHashMap<TypeId, u32>>,
    /// PERF: the sources and unions for which `Checker::is_constraint_related` has
    /// said no.
    pub unrelated: FxHashSet<(TypeId, TypeId)>,
}

/// Has an `infer T` made the type parameter `t`? It can get a constraint without a
/// declaration of one.
fn is_infer_type(t: TypeId) -> bool {
    let is_infer = |it: Node| is_infer_type_node(it.parent());
    !t.is_restrictive()
        && t.symbol().is_some()
        && t.symbol().declarations().into_iter().any(is_infer)
}
/// The most work of a job for its questions about other files
/// (`Checker::find_for_others`). Without an answer it takes the careful way.
// PERF: all paths into an object (`Paths<T, 10>`) as the type of a parameter took
// 3,528 questions with 2,270,427 units of work, 7 s. The file of the 11 benchmark
// projects with the most work needs 13,149.
const MOST_FOR_OTHERS: u32 = 20_000;

/// A question of `Checker::note_first` about a conditional type: did a file ask
/// for it as a restrictive form before it asked for its distributive constraint?
const FORM_FIRST: &str = "form first";

/// The questions that a job was the first to ask, and what it got as the first
/// (`Checker::note_first`). Both are hashes.
pub type Firsts = FxHashMap<u64, First>;

#[derive(Clone, Copy)]
pub struct First {
    pub answer: u64,
    /// The answer can be in a public value. Who reads that one does not ask.
    pub is_public: bool,
    /// The file needs the answer. Else only the later files of its line need to
    /// know that it has asked.
    pub is_needed: bool,
}

impl First {
    pub fn new(answer: impl Hash) -> First {
        First {
            answer: FxBuildHasher.hash_one(answer),
            is_public: false,
            is_needed: true,
        }
    }
}

/// How much work (`Checker::count_work`) the check of one file can do in a store.
#[derive(Clone, Copy)]
pub struct JobLimits {
    /// More of it takes longer than a check of the whole program as Go does it
    /// (`Checker::end_long_job`).
    work: u32,
    /// The work after which `end_long_job` decides: first a part of `work`.
    next: u32,
    /// The work of all guesses (`Checker::guess`). Then the file is checked a second
    /// time.
    pub guessed: u32,
}

impl Default for JobLimits {
    fn default() -> JobLimits {
        JobLimits {
            work: u32::MAX,
            next: u32::MAX,
            guessed: MOST_GUESSED,
        }
    }
}

// PERF: the file of the 11 benchmark projects with the most work in guesses has 13,149.
const MOST_GUESSED: u32 = 40_000;

impl JobLimits {
    /// For a program with this number of nodes in the files that are checked.
    // PERF: 1,000 units take 3 ms. The file of the 11 benchmark projects that comes
    // nearest does 55% of `work` (the server of tRPC). In a small program a second
    // check takes less time than many guesses: `nodes.ts` of @types/three made 100,486
    // units in 0.23 s, and its check takes 0.01 s.
    #[must_use]
    pub fn of_program(nodes: u64) -> JobLimits {
        let sum = |first: u64, more: u64, most: u32| (first + more).min(most.into()) as u32;
        let limits = JobLimits {
            work: sum(40_000, nodes / 3, u32::MAX),
            guessed: sum(5_000, nodes / 8, MOST_GUESSED),
            ..JobLimits::default()
        };
        limits.of_new_job()
    }

    fn of_new_job(self) -> JobLimits {
        let next = match self.work {
            u32::MAX => u32::MAX,
            work => work / 4 * 3,
        };
        JobLimits { next, ..self }
    }
}

/// What a job has kept from open loops (`Checker::keep_from_loop`).
#[derive(Default)]
pub struct Loops {
    /// The files of the loops.
    pub files: FxHashSet<Node>,
    /// The values that only this job has at its end, by the codes of their slots.
    pub values: FxHashMap<u64, u32>,
}

/// What the checks that follow a sign cost together (`Checker::all_work`). The
/// largest one is free: in Go one checker has all these files, and more, so a
/// check of the whole program takes as long.
pub struct Budget {
    spent: AtomicU64,
    largest: AtomicU64,
    most: u64,
    signs: OfThreads<EarlySigns>,
}

impl Budget {
    #[must_use]
    pub fn new(most: u64, signs: OfThreads<EarlySigns>) -> Budget {
        Budget {
            spent: AtomicU64::new(0),
            largest: AtomicU64::new(0),
            most,
            signs,
        }
    }

    fn paid(&self) -> u64 {
        let spent = self.spent.load(Ordering::Acquire);
        // Another check can have become the largest one since this load, and
        // then it is larger than `spent`.
        spent.saturating_sub(self.largest.load(Ordering::Relaxed))
    }

    #[must_use]
    pub fn is_over(&self) -> bool {
        self.paid() >= self.most
    }

    /// A check has done `new` more work, and `work` together.
    fn pay(&self, new: u64, work: u64) {
        let before = self.paid();
        // The order matters: so nobody sees too much.
        self.largest.fetch_max(work, Ordering::Relaxed);
        self.spent.fetch_add(new, Ordering::Release);
        let paid = self.paid();
        let is_over = |part: u64| before <= part && paid > part;
        // PERF: 80 of 458 configs pay a quarter, and for 61 it is not enough.
        if is_over(self.most / 4) {
            self.signs.doubt(Doubt::Probably);
        } else if is_over(self.most / 8) {
            self.signs.doubt(Doubt::Perhaps);
        }
    }
}

/// What the jobs of a pass tell while they run. A thread without a file begins
/// the second check of a file with a sign (`fast_check::Pass::run_early`).
pub struct EarlySigns {
    state: Mutex<EarlyState>,
    changed: Condvar,
    /// How many values only one job knows, of all jobs. When all files use a
    /// constant that needs itself (TS7022), each job computes all that depends
    /// on it again: 1,000 values for each file and more. Sentry has 10, most
    /// projects 0 to 2, and one with many open orders 50.
    private: AtomicU64,
    /// The most of these values that one job has. Go makes them too, so a job
    /// alone does no work again.
    // PERF: a test file of TanStack's Vue router has 79,000 of the 103,000 values
    // of its program.
    most_of_job: AtomicU64,
    most_private: u64,
}

struct EarlyState {
    /// The files for these threads. None after the last job.
    files: Option<Vec<Node>>,
    /// The threads that wait for one.
    idle: usize,
    doubt: Doubt,
}

/// Can the pass end without a result?
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Doubt {
    No,
    Perhaps,
    Probably,
}

impl EarlySigns {
    #[must_use]
    pub fn new(files: usize) -> EarlySigns {
        EarlySigns {
            state: Mutex::new(EarlyState {
                files: (files > 0).then(Vec::new),
                idle: 0,
                doubt: Doubt::No,
            }),
            changed: Condvar::new(),
            private: AtomicU64::new(0),
            most_of_job: AtomicU64::new(0),
            most_private: 30_000 + 100 * files as u64,
        }
    }

    fn lock(&self) -> MutexGuard<'_, EarlyState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, EarlyState>) -> MutexGuard<'a, EarlyState> {
        (self.changed.wait(state)).unwrap_or_else(PoisonError::into_inner)
    }

    /// The last job has ended.
    pub fn end(&self) {
        self.lock().files = None;
        self.changed.notify_all();
    }

    pub fn doubt(&self, doubt: Doubt) {
        let mut state = self.lock();
        if state.doubt < doubt {
            state.doubt = doubt;
            self.changed.notify_all();
        }
    }

    /// Only the job of a file with outputs can check it again.
    fn add(&self, file: Node, has_outputs: bool) {
        if let Some(files) = &mut self.lock().files
            && !has_outputs
        {
            files.push(file);
            self.changed.notify_all();
        }
    }

    /// The job of `file` has ended, and it makes the second check itself. False
    /// when another thread has begun it.
    #[must_use]
    pub fn take_back(&self, file: Node) -> bool {
        let Some(files) = &mut self.lock().files else {
            return false;
        };
        let at = files.iter().position(|&it| it == file);
        at.map(|at| files.swap_remove(at)).is_some()
    }

    /// Waits for a file. None when there is none any more.
    pub fn next(&self) -> Option<Node> {
        let mut state = self.lock();
        state.idle += 1;
        self.changed.notify_all();
        loop {
            if let Some(file) = state.files.as_mut()?.pop() {
                state.idle -= 1;
                return Some(file);
            }
            state = self.wait(state);
        }
    }

    /// Waits until the pass is in doubt and `count` threads have no file, or
    /// until it probably fails. False when its last job has ended before.
    pub fn wait_for_doubt(&self, count: usize) -> bool {
        let mut state = self.lock();
        while state.files.is_some() {
            let has_threads = state.idle >= count;
            if state.doubt == Doubt::Probably || state.doubt == Doubt::Perhaps && has_threads {
                return true;
            }
            state = self.wait(state);
        }
        false
    }
}

/// What a check of only the file of this job has as base constraint of a type.
#[derive(Clone, Copy, Default)]
pub struct ConstraintOfJob {
    pub constraint: TypeId,
    /// How many levels are below it.
    pub depth: u8,
    /// Where the chains of this job began decides it.
    pub needs_order: bool,
}

impl ConstraintOfJob {
    /// The bit of `ConstraintNotes::depths`.
    fn depth_bit(self) -> u32 {
        u32::from(!self.needs_order && self.depth < 32) << (self.depth % 32)
    }
}

/// The base constraints that a chain asks for.
pub struct Way {
    pub notes: ConstraintNotes,
    /// The last type of this checker in it or at its begin, or 0.
    newest: u32,
}

/// The notes with the base constraints of types.
#[derive(Default)]
pub struct ConstraintNotes {
    notes: Notes<ConstraintOfJob>,
    /// The depths of those without `needs_order`: a bit for each one below 32.
    // PERF: a chain can leave thousands of notes, and none has a depth that
    // `types_with_depth` looks for.
    depths: u32,
}

impl ConstraintNotes {
    pub fn find(&self, t: TypeId) -> Option<(usize, ConstraintOfJob)> {
        self.notes.find(t)
    }

    pub fn len(&self) -> usize {
        self.notes.len()
    }

    pub fn insert(&mut self, t: TypeId, note: ConstraintOfJob, now: Time) {
        self.depths |= note.depth_bit();
        self.notes.insert(t, note, now);
    }

    /// The types whose note has one of `depths` and no `needs_order`.
    pub fn types_with_depth(&self, depths: Range<u8>) -> Vec<TypeId> {
        if !depths.clone().any(|depth| self.depths >> depth & 1 != 0) {
            return Vec::new();
        }
        let is_one = |note: &ConstraintOfJob| !note.needs_order && depths.contains(&note.depth);
        self.notes.types_with(is_one).collect()
    }

    fn lose(&mut self, start: Time) -> bool {
        let has_lost = self.notes.lose(start);
        if has_lost {
            let bits = self.notes.0.values().map(|(note, _)| note.depth_bit());
            self.depths = bits.fold(0, |all, bit| all | bit);
        }
        has_lost
    }
}

impl JobOrder {
    fn goes_on_too_often(&self) -> bool {
        self.open_levels.update(|count| count + 1);
        self.open_levels.get() > MOST_OPEN_LEVELS
    }

    /// The job of `other` is also this one, and comes first
    /// (`ObjectIds::join_job`).
    pub fn join_trials(&mut self, other: &Self) {
        self.tried.clone_from(&other.tried);
    }

    /// All computations since `start` are lost, and what they have noted, too.
    /// True when that was something.
    pub fn lose(&mut self, start: Time) -> bool {
        // They can have types that are lost now.
        self.ways.clear();
        self.restrictive.get_mut().lose(start)
            | self.distributive.get_mut().lose(start)
            | self.aliases.lose(start)
            | self.constraints.lose(start)
    }
}

/// What the job knows about types, in the order in which it noted them.
pub struct Notes<T, K = TypeId>(FxIndexMap<K, (T, Time)>);

impl<T, K> Default for Notes<T, K> {
    fn default() -> Self {
        Notes(FxIndexMap::default())
    }
}

impl<T: Copy, K: Copy + Eq + Hash> Notes<T, K> {
    #[inline]
    pub fn get(&self, t: K) -> Option<T> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&t).map(|&(value, _)| value)
    }

    /// The note of `t`, and how many notes are older than it.
    #[inline]
    pub fn find(&self, t: K) -> Option<(usize, T)> {
        if self.0.is_empty() {
            return None;
        }
        let index = self.0.get_index_of(&t)?;
        let (_, &(value, _)) = self.0.get_index(index)?;
        Some((index, value))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The types whose note is as `is_one` says.
    pub fn types_with(&self, is_one: impl Fn(&T) -> bool) -> impl Iterator<Item = K> {
        let notes = self.0.iter();
        notes.filter_map(move |(&t, (note, _))| is_one(note).then_some(t))
    }

    /// `now`: `Checker::now`. False when `t` had a note.
    pub fn insert(&mut self, t: K, value: T, now: Time) -> bool {
        self.0.insert(t, (value, now)).is_none()
    }

    /// The types that were noted since `start`.
    fn since(&self, start: Time) -> impl Iterator<Item = K> {
        let notes = self.0.iter().rev();
        let lost = notes.take_while(move |(_, (_, made))| *made >= start);
        lost.map(|(&t, _)| t)
    }

    pub(super) fn lose(&mut self, start: Time) -> bool {
        let lost = self.since(start).count();
        self.0.truncate(self.0.len() - lost);
        lost != 0
    }
}

/// How deep the types of a stack are nested (`Checker::nesting`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Nesting {
    No,
    /// `No` in the order of this job.
    NoHere,
    /// The files that were checked before decide.
    Unsure,
    /// `Unsure` for so many levels that this ends here.
    Cut,
    /// `Yes` in the order of this job.
    YesHere,
    Yes,
}

impl Nesting {
    fn is_open(self) -> bool {
        matches!(self, Nesting::Unsure | Nesting::Cut)
    }
}

/// How many levels `Checker::nesting` goes on when it is not known, before it
/// looks if the types are growing.
const MORE_LEVELS: usize = 6;

/// The most levels for which an inference goes on. It looks at each pair of types
/// one time.
const MORE_LEVELS_OF_INFERENCE: usize = 40;

/// PERF: how many times a job can go on when it is not known. Each level can
/// have many comparisons: a file of ten lines took 49 seconds. The files of the
/// benchmark projects have less than 5,000.
const MOST_OPEN_LEVELS: u32 = 8_000;

/// How many types a walk through the parts of a type looks at.
const BUDGET: u32 = 200;
/// The same for `Checker::can_infer_in`.
const MOST_SEEN: usize = 1_000;

/// Which orders of two types `Checker::is_newer` knows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// What is the same in each order of the files.
    Any,
    /// Also that of the types that this job has made.
    OfJob,
}

/// `max_depth` of `isDeeplyNestedType` in an inference. A comparison has more.
pub const DEPTH_OF_INFERENCE: usize = 2;

/// Is the object literal of `symbol` the default of a name in a pattern, or a
/// branch of it, as in `{ a = b ? {} : c }`?
fn is_default_in_pattern(symbol: SymbolId) -> bool {
    let mut node = symbol.value_declaration();
    if node.is_nil() || node.kind() != SyntaxKind::ObjectLiteralExpression {
        return false;
    }
    while matches!(
        node.parent().kind(),
        SyntaxKind::ParenthesizedExpression
            | SyntaxKind::ConditionalExpression
            | SyntaxKind::BinaryExpression
    ) {
        node = node.parent();
    }
    is_binding_element(node.parent()) && node.parent().initializer() == node
}

/// Is `t` the type of a conditional type node? Its instantiations are made
/// from it, so it is older than all of them.
fn is_declared_conditional(t: TypeId) -> bool {
    t.flags().intersects(TypeFlags::CONDITIONAL) && t.mapper().is_nil()
}

impl Checker {
    /// The job of `file` begins.
    pub fn begin_order(&mut self, file: Node) {
        let before = std::mem::take(&mut self.job_order);
        // Else a lost check of this file begins again.
        let is_new = before.file != file;
        self.job_order = JobOrder {
            file,
            has_told: before.has_told,
            has_outputs: before.has_outputs,
            told_private: before.told_private,
            limits: before.limits.of_new_job(),
            ..JobOrder::default()
        };
        if is_new {
            self.job_order.has_told.set(false);
            self.job_order.has_outputs = false;
            self.job_order.told_private.set(0);
        }
        self.type_ids.start_job(self.type_count);
        for kind in RelationKind::ALL {
            let mut relation = self.relation_of(kind).borrow_mut();
            relation.start_job(file.file_index());
        }
    }

    /// Did this job make `t`? See the head of this file. Not when a trial has
    /// made it: Go makes it later or not at all, so it is as one of another job.
    #[inline]
    pub fn is_of_this_job(&self, t: TypeId) -> bool {
        let id = t.number();
        self.type_ids.is_of_job(id) && {
            let tried = &self.job_order.tried;
            let after = tried.partition_point(|&(first, _)| first <= id);
            after == 0 || id > tried[after - 1].1
        }
    }

    /// The last id of a type that this checker has made.
    pub fn last_type_id(&mut self) -> u32 {
        self.type_ids.id(self.type_count)
    }

    /// A trial ends. It has begun when `last_type_id` was `before`.
    pub fn note_tried(&mut self, before: u32) {
        let last = self.last_type_id();
        if last != before {
            let tried = &mut self.job_order.tried;
            // The trials inside of this one.
            while tried.pop_if(|&mut (first, _)| first > before).is_some() {}
            tried.push((before + 1, last));
            // The next one that needs these types makes them again.
            self.job_order.ways.retain(|_, way| way.newest <= before);
        }
    }

    /// Keeps `notes`, which the chain from `from` has made.
    pub fn keep_way(&mut self, from: TypeId, notes: ConstraintNotes) {
        // It ended too early.
        if self.job_order.guess.get() == Some(0) || self.job_order.trial_fails {
            return;
        }
        let numbers = notes.notes.0.keys().map(|t| t.number());
        let own = numbers
            .chain([from.number()])
            .filter(|&id| self.type_ids.is_of_job(id));
        let newest = own.max().unwrap_or(0);
        self.job_order.ways.insert(from, Way { notes, newest });
    }

    #[inline]
    fn is_of_start(&self, t: TypeId) -> bool {
        t.number() <= self.start_type_count
    }

    // ── The imports ───────────────────────────────────────────────────

    /// True when one checker of Go checks `file` before the file of this job.
    pub fn is_checked_before(&self, file: Node) -> bool {
        let own = self.job_order.file;
        // PERF: the first test needs no split of Go.
        own.is_some()
            && self.compare_nodes(file, own) < 0
            && !skip_type_checking(file, false)
            && goes_before(file, own)
    }

    /// Is `symbol` of a file that Go checks?
    pub fn is_of_checked_file(symbol: SymbolId) -> bool {
        let declarations = symbol.declarations();
        let file = declarations.first().map(|&it| get_source_file_of_node(it));
        file.is_some_and(|file| !skip_type_checking(file, false))
    }

    /// The import that can have made `t` first, or nil. When one checker of Go
    /// has both files, it checks the import before the importer, so `t` has
    /// the order of the import.
    pub fn import_with(&self, t: TypeId) -> Node {
        let import = self.last_import_of(t);
        if import.is_some() && goes_before(import, self.job_order.file) {
            import
        } else {
            Node::NIL
        }
    }

    /// The last import with a declaration of a name in `t`, or with its type
    /// node, or nil. Only a file that comes after all of these can make `t`. So
    /// there is none when this file has one of them.
    fn last_import_of(&self, t: TypeId) -> Node {
        if !self.shared_rules.imports || self.is_of_start(t) {
            return Node::NIL;
        }
        let known = self.job_order.last_files.borrow().get(&t).copied();
        let (last, is_before) = known.unwrap_or_else(|| {
            let mut last = Node::NIL;
            self.last_file_of(t, &mut last, &mut BUDGET.clone());
            let own = self.job_order.file;
            let is_before = last.is_some() && own.is_some() && self.compare_nodes(last, own) < 0;
            let mut last_files = self.job_order.last_files.borrow_mut();
            last_files.insert(t, (last, is_before));
            (last, is_before)
        });
        if is_before { last } else { Node::NIL }
    }

    /// Sets `last` to the last checked file that `t` needs (`last_import_of`).
    fn last_file_of(&self, t: TypeId, last: &mut Node, budget: &mut u32) {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let own = self.job_order.file;
        let add = |declaration: Node, last: &mut Node, budget: &mut u32| {
            let file = get_source_file_of_node(declaration);
            if file != *last
                && (last.is_nil() || self.compare_nodes(*last, file) < 0)
                && !skip_type_checking(file, false)
            {
                *last = file;
                // PERF: no import then. A tuple that grows with each step has walks
                // through all of its elements.
                if own.is_some() && self.compare_nodes(file, own) >= 0 {
                    *budget = 0;
                }
            }
        };
        for symbol in [t.symbol(), t.alias().symbol()] {
            if symbol.is_some()
                && let Some(&declaration) = symbol.declarations().first()
            {
                add(declaration, last, budget);
            }
        }
        // Some types are found by their type node, not only by names.
        if t.object_flags().intersects(ObjectFlags::REFERENCE) {
            let node = t.as_type_reference().node();
            if node.is_some() {
                add(node, last, budget);
            }
        } else if t.flags().intersects(TypeFlags::CONDITIONAL) {
            add(t.as_conditional_type().root().node(), last, budget);
        }
        self.for_each_part(t, &mut |part| {
            // PERF: the types of a chain have each other as parts.
            let known = self.job_order.last_files.borrow().get(&part).copied();
            match known {
                Some((file, _)) if file.is_some() => add(file, last, budget),
                Some(_) => {}
                None => self.last_file_of(part, last, budget),
            }
        });
    }

    /// The import with a declaration that is in evaluation now, such as the
    /// initializer of a variable without a type, or nil. Go has its type from
    /// the check of the import. So the order of this job does not count.
    pub fn import_in_evaluation(&self) -> Node {
        let imports = self.type_resolutions.iter().map(|resolution| {
            let declaration = match resolution.target {
                TypeSystemEntity::Node(node) => node,
                TypeSystemEntity::Symbol(symbol) => symbol.value_declaration(),
                TypeSystemEntity::Signature(signature) => signature.declaration(),
                TypeSystemEntity::Type(_) => Node::NIL,
            };
            if declaration.is_some() {
                get_source_file_of_node(declaration)
            } else {
                Node::NIL
            }
        });
        let mut last = self.job_order.file;
        for file in imports {
            // PERF: most entries are of one file.
            if file.is_some() && file != last {
                if self.is_checked_before(file) {
                    return file;
                }
                last = file;
            }
        }
        Node::NIL
    }

    /// An import can have given `t` another value than this job. So this one is
    /// only for this job. Both are of an order of Go.
    pub fn import_decides(&self, t: TypeId) {
        if self.import_with(t).is_some() {
            self.never_final();
        }
    }

    /// Ends a check that has made `JobOrder::most_types`, that nobody can pay, or
    /// that nobody waits for. The instantiations ask for it.
    pub fn end_long_check(&self) {
        if self.is_stopped.is_none() || self.has_frames() {
            return;
        }
        let most = self.job_order.most_types;
        let is_long = most > 0 && self.type_count >= most;
        if !is_long && !self.is_canceled() {
            return;
        }
        if let Some(is_stopped) = &self.is_stopped {
            is_stopped.store(true, Ordering::Relaxed);
        }
        self.leave_job();
    }

    /// The types, symbols and instantiations that this checker has made. It
    /// shares nothing, so the number is the same in each run.
    pub fn all_work(&self) -> u64 {
        u64::from(self.type_count)
            + u64::from(self.symbol_count)
            + u64::from(self.total_instantiation_count)
    }

    /// Pays for the work since the last time. True when `JobOrder::budget` is
    /// empty then.
    pub fn is_over_budget(&self) -> bool {
        let Some(budget) = &self.job_order.budget else {
            return false;
        };
        let work = self.all_work();
        budget.pay(work - self.job_order.paid.replace(work), work);
        budget.is_over()
    }

    /// The file has a sign now. So a new checker checks it again
    /// (`fast_check::Pass::check_alone`), and that can begin while this check
    /// still runs.
    pub(super) fn tell_sign(&self) {
        if let Some(signs) = &self.early_signs
            && !self.job_order.has_told.replace(true)
        {
            signs.add(self.job_order.file, self.job_order.has_outputs);
        }
    }

    /// A statement has ended. Tells how many values only this job knows. When
    /// all jobs but the one with the most have too many, the way of Go is faster,
    /// so the pass ends. Their number at the end of the jobs is the same in each
    /// run, and until then it only grows.
    pub(crate) fn tell_private_values(&self) {
        let count = self.private_values() as u64;
        let before = self.job_order.told_private.get();
        if count > before
            && let Some(signs) = &self.early_signs
        {
            self.job_order.told_private.set(count);
            let new = count - before;
            // In this order, so that the number is never too large for a moment.
            signs.most_of_job.fetch_max(count, Ordering::Relaxed);
            let all = signs.private.fetch_add(new, Ordering::AcqRel) + new;
            let all = all.saturating_sub(signs.most_of_job.load(Ordering::Relaxed));
            let most = signs.most_private;
            // PERF: of the configs with such a job, 41 of 46 with half of the most
            // have no result, and 53 of 90 with an eighth. Many jobs with some each
            // say nothing: a large server that uses Effect has 7/8 of the most.
            if count > most / 24 {
                signs.doubt(match all {
                    all if all > most / 2 => Doubt::Probably,
                    all if all > most / 8 => Doubt::Perhaps,
                    _ => Doubt::No,
                });
            }
            if all > most {
                self.stop_workers("too many values that only one job knows");
            }
        }
    }

    /// Has the job done so much work that `end_long_job` must decide?
    #[inline(always)]
    pub(super) fn is_long_job(&self) -> bool {
        HAS_STORE && self.job_order.work > self.job_order.limits.next
    }

    /// The first time a check of the whole program begins on the threads that have no
    /// file. Later the pass ends, and who asks ends what it does (true). A comparison or
    /// an instantiation in a store costs up to four times as much as in a checker of Go,
    /// when no other job can use what it finds.
    #[cold]
    #[inline(never)]
    pub(super) fn end_long_job(&mut self) -> bool {
        let limits = &mut self.job_order.limits;
        if self.is_stopped.is_none() {
            // The pass has ended, and somebody needs the types of this checker.
            limits.next = u32::MAX;
            return false;
        }
        if limits.next < limits.work {
            limits.next = limits.work;
            if let Some(signs) = &self.early_signs {
                signs.doubt(Doubt::Perhaps);
            }
            return false;
        }
        self.stop_workers("one file costs more than a check of the program");
        self.never_final();
        true
    }

    /// Moves when the running computation asks for something that the job notes
    /// (`JobOrder`), also when it has the note already. Who takes a kept answer
    /// asks for nothing. So an answer that other jobs can take is kept only when
    /// this did not move.
    #[inline]
    pub(crate) fn asks(&self) -> u64 {
        self.job_asks() + self.frames.values.asks_noted()
    }

    /// As `asks`, but it does not move for what a value says (`asks.rs`).
    #[inline]
    pub(super) fn job_asks(&self) -> u64 {
        self.job_order.asks.get().into()
    }

    #[inline]
    pub(super) fn count_ask(&self) {
        self.job_order.asks.update(|asks| asks.wrapping_add(1));
    }

    // ── The files before this one ─────────────────────────────────────

    /// The order of this job decides a result. Another file can have made the
    /// types in another order. So when there are files before this one, a new
    /// checker checks them and then this file (`fast_check::Pass::check_alone`).
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn own_order_decides(&self) {
        if HAS_STORE && self.has_files_before() && !self.fails_guess() {
            self.job_order.own_order_decides.set(true);
            self.tell_sign();
            Stats::add_sign_place(|| self.checked_file_index(), Location::caller());
        }
        self.never_final();
    }

    /// Does the check of only this file check others before it?
    pub fn has_files_before(&self) -> bool {
        let file = self.job_order.file;
        let has_files = || file.is_some() && !files_to_check_before(file).0.is_empty();
        *self.job_order.has_files_before.get_or_init(has_files)
    }

    /// The order of the files decides if this file has an error. A check of only
    /// this file (`fast_check::Pass::check_alone`) mostly has not all files before
    /// it that its checker of Go has. Then the program is checked again as Go does,
    /// so the answer is the one of the default mode in each run.
    #[cold]
    #[inline(never)]
    pub fn order_shows(&self) {
        if self.has_frames() && !self.fails_guess() && !self.is_like_go() {
            self.stop_workers("the order of the files decides about an error");
        }
    }

    /// `files_to_check_before` for the file of the job.
    pub fn is_like_go(&self) -> bool {
        let file = self.job_order.file;
        let is_like_go = || file.is_nil() || files_to_check_before(file).1;
        *self.job_order.is_like_go.get_or_init(is_like_go)
    }

    /// In Go the first file that asks for `question` decides it for all later
    /// files of its checker. This job asks as the first of its order, and gets
    /// `answer`. When the jobs get two answers, the files that asked are checked
    /// again in the order of Go (`fast_check::Pass::ask_who_is_first`).
    pub fn note_first(&self, question: impl Hash, answer: impl Hash) {
        self.note_first_of(question, answer, false);
    }

    /// `note_first`, also for an answer that can be in a public value. When there
    /// are two answers then, nobody knows all files that need them, and the
    /// program is checked as Go does. True when this job had another one before.
    #[cold]
    #[inline(never)]
    pub fn note_first_of(&self, question: impl Hash, answer: impl Hash, is_public: bool) -> bool {
        // A guess leaves nothing.
        if !self.has_frames() || self.job_order.guess.get().is_some() {
            return false;
        }
        self.count_ask();
        let [question, answer] = [
            FxBuildHasher.hash_one(question),
            FxBuildHasher.hash_one(answer),
        ];
        let mut firsts = self.job_order.firsts.borrow_mut();
        let new = First {
            answer,
            is_public,
            is_needed: true,
        };
        let first = firsts.entry(question).or_insert(new);
        first.is_public |= is_public;
        first.is_needed = true;
        first.answer != answer
    }

    /// `note_first`, before the file needs the answer.
    pub fn note_first_early(&self, question: impl Hash, answer: impl Hash) {
        if self.job_order.guess.get().is_none() {
            let [question, answer] = [
                FxBuildHasher.hash_one(question),
                FxBuildHasher.hash_one(answer),
            ];
            let new = First {
                answer,
                is_public: false,
                is_needed: false,
            };
            self.job_order
                .firsts
                .borrow_mut()
                .entry(question)
                .or_insert(new);
        }
    }

    // ── The order of two types ────────────────────────────────────────

    /// Is `t` newer than `last` or the same (relater.go:783)? `None` when that
    /// depends on the files that were checked before.
    fn is_newer(&self, t: TypeId, last: TypeId, order: Order) -> Option<bool> {
        if t == last {
            return Some(true);
        }
        let is_later = t.number() > last.number();
        match (self.is_of_start(t), self.is_of_start(last)) {
            (false, false) => {}
            // The start makes its types in one order, and before all others.
            (true, true) => return Some(is_later),
            (is_start, _) => return Some(!is_start),
        }
        if let Some(is_newer) = self.is_newer_marker(t, last) {
            return Some(is_newer);
        }
        // An import that made the older one first does not change the order.
        if order != Order::Any
            && self.is_of_this_job(t)
            && self.is_of_this_job(last)
            && self.import_with(if is_later { t } else { last }).is_nil()
        {
            Some(is_later)
        } else if is_declared_conditional(last) || self.contains_part(t, last) {
            Some(true)
        } else if self.contains_part(last, t) {
            Some(false)
        } else {
            None
        }
    }

    /// `is_newer` for two marker types of one generic type, such as `Box<K, SUPER>`
    /// and `Box<K, SUB>`. Go makes them in this order (`compute_variances`), and
    /// nothing else makes a type with the other type parameters of `Box` itself.
    fn is_newer_marker(&self, t: TypeId, last: TypeId) -> Option<bool> {
        if self.variance_stack.is_empty() {
            return None;
        }
        let markers = [
            self.marker_super_type,
            self.marker_sub_type,
            self.marker_other_type,
        ];
        let place = |t: TypeId| markers.iter().position(|&marker| marker == t);
        let (alias, last_alias) = (t.alias(), last.alias());
        let is_reference = |t: TypeId| {
            t.object_flags().intersects(ObjectFlags::REFERENCE)
                && t.as_type_reference().node().is_nil()
        };
        let compare = |new: &[TypeId], old: &[TypeId], parameters: &[TypeId]| {
            let mut is_newer = None;
            for ((&new, &old), &parameter) in new.iter().zip(old).zip(parameters) {
                if new != old && is_newer.is_none() {
                    is_newer = Some(place(new)? > place(old)?);
                } else if new != old || new != parameter {
                    return None;
                }
            }
            is_newer.filter(|_| parameters.len() > 1)
        };
        if alias.is_some() && last_alias.is_some() {
            if alias.symbol() != last_alias.symbol() {
                return None;
            }
            let links = self.find_type_alias_links(alias.symbol());
            let parameters = self.get(links.type_parameters());
            compare(
                &alias.type_arguments(),
                &last_alias.type_arguments(),
                &parameters,
            )
        } else if is_reference(t) && is_reference(last) && t.target() == last.target() {
            compare(
                &t.resolved_type_arguments().plain(),
                &last.resolved_type_arguments().plain(),
                &t.target().as_interface_type().type_parameters(),
            )
        } else {
            None
        }
    }

    /// Rule `type_order`: `source` is a subtype of `target`. Is it the older one of
    /// two types that are subtypes of each other? A union keeps the one that Go made
    /// first.
    /// - Two forms of `T[K]`. The form of an expression has
    ///   `AccessFlags::INCLUDE_UNDEFINED` with `noUncheckedIndexedAccess`, the one of
    ///   a type node does not.
    /// - Two types of one object literal with other flags: fresh, regular or
    ///   widened. In `do { x = c() ? f(x) : {} } while (c())` the walk of the loop
    ///   checks the literal and widens its type. The check of the statement makes a
    ///   fresh type later. The order of the types in the union says nothing about
    ///   that (`compare_made_types`). A regular type in a union can still get the
    ///   properties of the other members (`{ b?: undefined }`), a widened one can
    ///   not. So the older one decides which properties the union has.
    ///   When the literal is the default of a name in a pattern, as in
    ///   `({ a = {} } = {}) => a`, the fresh one is always later: the type of the
    ///   pattern, which has the other one, comes before the type of the name
    ///   (`get_binding_element_type_from_parent_type`).
    pub fn is_older_form(&mut self, source: TypeId, target: TypeId) -> bool {
        if !self.shared_rules.type_order || source.kind() != target.kind() {
            return false;
        }
        let is_fresh = |t: TypeId| t.object_flags().intersects(ObjectFlags::FRESH_LITERAL);
        let flags = |t: TypeId| t.object_flags() & GIVEN_OBJECT_FLAGS;
        let are_forms = match source.kind() {
            TypeKind::IndexedAccess => {
                source.object_type() == target.object_type()
                    && source.index_type() == target.index_type()
            }
            TypeKind::Object => {
                source.symbol() == target.symbol()
                    && flags(source) != flags(target)
                    // Else Go puts the one with a mapper first (`compare_types`).
                    && self.compare_type_mappers(source.mapper(), target.mapper()) == 0
                    && self.is_type_strict_subtype_of(target, source)
            }
            _ => false,
        };
        if !are_forms {
            return false;
        }
        if source.kind() == TypeKind::Object
            && is_fresh(source) != is_fresh(target)
            && is_default_in_pattern(source.symbol())
        {
            return !is_fresh(source);
        }
        let is_newer = self.is_newer(source, target, Order::OfJob);
        if is_newer.is_none() {
            self.first_decides();
        }
        self.never_final();
        is_newer == Some(false)
    }

    /// Is `t` newer than one of `types`, or the same type (checker.go:28511)?
    #[inline(never)]
    pub fn is_newer_than_one_of(&self, t: TypeId, types: &[TypeId]) -> bool {
        let by_number = || types.iter().any(|last| t.number() >= last.number());
        if !self.shared_rules.nesting {
            return by_number();
        }
        // `None` when none is known to be older, but one can be.
        let answer = |order| {
            let mut answer = Some(false);
            for &last in types {
                match self.is_newer(t, last, order) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => answer = None,
                }
            }
            answer
        };
        if let Some(is_newer) = answer(Order::Any) {
            return is_newer;
        }
        // Neither is a part of the other, so the walk from `types` has made `t`. It
        // is older only when a file has asked for it before, in another way.
        // PERF: a large program does not look for that. 48 files of one ask here
        // (TanStack Router), and each would need a second check.
        if self.has_frames() && !is_small_program() {
            return true;
        }
        if (!self.shared_rules.values || self.import_in_evaluation().is_nil())
            && let Some(is_newer) = answer(Order::OfJob)
        {
            self.never_final();
            return is_newer;
        }
        if self.shared_rules.alone {
            // All types are of this checker.
            return by_number();
        }
        // PERF: the file has a sign by now (`Pass::check_file`), or nobody can use the
        // answer. A chain that goes on has a further question at each level (the typed
        // paths of a form library: 10,900 types in place of 150).
        let has_sign = self.is_checked_again() || self.job_order.open_questions.borrow().len() > 1;
        if has_sign || self.job_order.tries_constraint || self.fails_guess() {
            self.never_final();
            return true;
        }
        self.order_is_open(false, FxBuildHasher.hash_one((t, types)));
        self.job_order.in_other_order
    }

    /// Rule `type_order`: a union has a regular type of an object literal and two or
    /// more widened ones. One of these can have the properties of other members
    /// (`{ b?: undefined }`). It is a subtype of the plain widened type, that one of
    /// the regular type, and the regular type of the first one. So the order of all of
    /// them decides which one the union keeps. Puts them in the order of this job, and
    /// gives the list as it was.
    pub fn sort_forms(&mut self, types: &mut TypeSet) -> Option<TypeSet> {
        if !self.shared_rules.type_order || types.len() < 3 {
            return None;
        }
        let mut sorted = None;
        // `Checker::compare_types` puts the types of one symbol together.
        let mut start = 0;
        while start + 2 < types.len() {
            let symbol = types[start].symbol();
            let is_form = |t: &&TypeId| {
                t.kind() == TypeKind::Object
                    && t.symbol() == symbol
                    && symbol.flags().intersects(SymbolFlags::OBJECT_LITERAL)
            };
            let forms = types[start..].iter().take_while(is_form);
            let end = start + forms.count();
            let is_regular = |t: &&TypeId| t.object_flags().intersects(ObjectFlags::OBJECT_LITERAL);
            let regular = types[start..end].iter().filter(is_regular).count();
            if regular > 0 && end - start - regular > 1 {
                sorted.get_or_insert_with(|| types.clone());
                self.sort_by_age(&mut types[start..end]);
            }
            start = end.max(start + 1);
        }
        sorted
    }

    /// Puts `types` in the order in which this job made them.
    fn sort_by_age(&mut self, types: &mut [TypeId]) {
        for i in 1..types.len() {
            for at in (1..=i).rev() {
                match self.is_newer(types[at - 1], types[at], Order::OfJob) {
                    Some(true) => types.swap(at - 1, at),
                    Some(false) => break,
                    None => {
                        self.first_decides();
                        break;
                    }
                }
            }
        }
        self.never_final();
    }

    /// False when `t` is older than `last` in each order.
    pub fn can_be_newer(&self, t: TypeId, last: TypeId) -> bool {
        // PERF: `is_newer` can look into both types.
        if t != last && !self.is_of_start(t) && !self.is_of_start(last) {
            return (!self.contains_part(last, t) || is_declared_conditional(last))
                && self.is_newer_marker(t, last) != Some(false);
        }
        self.is_newer(t, last, Order::Any) != Some(false)
    }

    /// Is `part` in `t` (`for_each_part`)? Then it is older in each order. No type
    /// of the start.
    fn contains_part(&self, t: TypeId, part: TypeId) -> bool {
        // PERF: no type of this checker is older than its parts. So a walk that looks
        // for one of them does not go into types that are older.
        let is_own = |t: TypeId| self.type_ids.is_of_job(t.number());
        let since = if is_own(part) { part.number() } else { 0 };
        if t.number() < since && is_own(t) {
            return false;
        }
        let mut known = self.job_order.parts.borrow_mut();
        let (known_since, parts) = known.entry(t).or_insert((u32::MAX, Box::default()));
        if since < *known_since {
            (*known_since, *parts) = (since, self.parts_since(t, since));
        }
        parts.binary_search(&part.number()).is_ok()
    }

    /// The numbers of the parts of `t` and of their parts, sorted. At most `BUDGET`,
    /// and none of the start: these have only parts of the start. Without the types of
    /// this job that are older than the type with the number `since`, and their parts.
    fn parts_since(&self, t: TypeId, since: u32) -> Box<[u32]> {
        let mut parts: SmallVec<[TypeId; 32]> = SmallVec::new();
        parts.push(t);
        let mut next = 0;
        while let Some(&t) = parts.get(next) {
            next += 1;
            self.for_each_part(t, &mut |part| {
                let number = part.number();
                if parts.len() <= BUDGET as usize
                    && !self.is_of_start(part)
                    && (number >= since || !self.type_ids.is_of_job(number))
                    && !parts[1..].contains(&part)
                {
                    parts.push(part);
                }
            });
        }
        let mut numbers: Box<[u32]> = parts[1..].iter().map(|t| t.number()).collect();
        numbers.sort_unstable();
        numbers
    }

    /// Can an inference that goes into `t` find one of the type parameters of
    /// `inferences`? When not, it changes nothing at any depth. `seen`: the types
    /// that this has looked at.
    pub fn can_infer_in(
        &mut self,
        t: TypeId,
        inferences: Inferences,
        seen: &mut FxHashSet<TypeId>,
    ) -> bool {
        if !self.could_contain_type_variables(t) || seen.contains(&t) {
            return false;
        }
        if seen.len() >= MOST_SEEN || inferences.iter().any(|it| it.type_parameter() == t) {
            return true;
        }
        seen.insert(t);
        let mut parts: SmallVec<[TypeId; 8]> = SmallVec::new();
        // An inference between two types of one alias looks only at these
        // (`type Tag<T> = { kind: 1 }`).
        parts.extend(t.alias().type_arguments());
        let mut add = |part| parts.push(part);
        let is_instance = t.object_flags().intersects(ObjectFlags::INSTANTIATED);
        match t.kind() {
            TypeKind::TypeReference => {
                let arguments = self.get(t.resolved_type_arguments());
                if arguments.is_nil() {
                    // Its node can name them.
                    return true;
                }
                arguments.into_iter().for_each(add);
            }
            TypeKind::Object if t.has_given_members() => self.for_each_part(t, &mut add),
            TypeKind::Object | TypeKind::Mapped | TypeKind::InstantiationExpression
                if is_instance =>
            {
                Self::for_each_mapper_target(t.mapper(), &mut add);
            }
            // Its declaration can name them.
            TypeKind::InstantiationExpression => return true,
            TypeKind::Conditional if t.mapper().is_nil() => return true,
            TypeKind::Object | TypeKind::Mapped => {
                let parameters = t.instantiation_parameters().plain();
                if parameters.is_nil() {
                    return true;
                }
                parameters.iter().copied().for_each(add);
            }
            _ => self.for_each_part(t, &mut add),
        }
        (parts.into_iter()).any(|part| self.can_infer_in(part, inferences, seen))
    }

    /// Do the last of the types in `same` get larger and larger? That is a
    /// recursion that does not end: `F<T>` that has an `F<G<T>>`, or an
    /// `F<[...T, K]>`. Some generic types can take turns in it.
    fn is_growing(&self, same: &[TypeId]) -> bool {
        let known = &mut *self.job_order.sizes.borrow_mut();
        let sizes: Vec<u32> = (same.iter().rev().take(MORE_LEVELS + 3))
            .map(|&t| self.size_of_type(t, 0, known))
            .collect();
        (1..=3).any(|turns| {
            sizes.len() >= MORE_LEVELS + turns
                && (0..MORE_LEVELS).all(|i| sizes[i] > sizes[i + turns])
        })
    }

    /// How many levels of parts `t` has (`for_each_part`), and elements of the
    /// tuples in them. `known`: the types that have been counted.
    fn size_of_type(&self, t: TypeId, above: u32, known: &mut FxHashMap<TypeId, u32>) -> u32 {
        if let Some(&size) = known.get(&t) {
            return size;
        }
        if self.is_of_start(t) || above > 200 || known.len() > 100_000 {
            return 0;
        }
        let (mut size, mut parts) = (0, 0);
        self.for_each_part(t, &mut |part| {
            parts += 1;
            size = size.max(1 + self.size_of_type(part, above + 1, known));
        });
        if self.is_tuple_type(t) {
            size += parts;
        }
        known.insert(t, size);
        size
    }

    /// How many levels Go counts in `same` when it makes the types in the order
    /// in which the checkers have made them here, at most. A recursion makes the
    /// levels from the first to the last. But when each has a declaration, the
    /// last can be the first.
    fn levels_in_seen_order(same: &[TypeId]) -> usize {
        // What the nearest types say that one checker has made.
        let mut is_older = vec![None; same.len()];
        for distance in 1..same.len() {
            for i in distance..same.len() {
                let [above, t] = [same[i - distance], same[i]].map(TypeId::number);
                if let Some(before) = ObjectIds::is_before(t, above) {
                    for step in &mut is_older[i - distance + 1..=i] {
                        step.get_or_insert(before);
                    }
                }
            }
        }
        is_older
            .iter()
            .filter(|&&older| older != Some(true))
            .count()
    }

    // ── Go `isDeeplyNestedType` ───────────────────────────────────────

    /// The types up to this number count in `isDeeplyNestedType` also when they
    /// are older than the one before them. With the rule `nesting` all do, and
    /// `nesting` looks at the order.
    #[inline(always)]
    pub fn counted_number(&self) -> u32 {
        if self.shared_rules.nesting {
            u32::MAX
        } else {
            0
        }
    }

    /// What the last type of `stack` adds to `flags`, for `side`: `SOURCE` or
    /// `TARGET`. `is_nested` is what Go `isDeeplyNestedType` says. With the
    /// rule `nesting` it is what Go says when each type is newer than the one
    /// before it (`counted_number`).
    #[inline(always)]
    pub fn nested(
        &mut self,
        flags: ExpandingFlags,
        side: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
        is_nested: bool,
    ) -> ExpandingFlags {
        if is_nested || self.shared_rules.creators {
            return self.nested_in_each_order(flags, side, stack, max_depth, is_nested);
        }
        ExpandingFlags::NONE
    }

    #[inline(never)]
    fn nested_in_each_order(
        &mut self,
        flags: ExpandingFlags,
        side: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
        is_nested: bool,
    ) -> ExpandingFlags {
        if stack.len() < max_depth || flags.intersects(side) {
            return ExpandingFlags::NONE;
        }
        let t = stack[stack.len() - 1];
        let nesting = match is_nested {
            true if !self.shared_rules.nesting => Nesting::Yes,
            true => self.nesting(t, stack, max_depth),
            false => Nesting::No,
        };
        if nesting != Nesting::No || !self.shared_rules.creators || flags.intersects(side.unsure())
        {
            return self.flags_of(nesting, side, max_depth);
        }
        // Go keeps only what the first creator of a type reference was
        // (`FROM_TYPE_NODE`, relater.go:849 and 856).
        match self.nested_with_other_creators(t, stack, max_depth) {
            None => ExpandingFlags::NONE,
            Some(OtherCreator::Later) => side.only_here(),
            Some(OtherCreator::Known) => {
                self.leave_question(stack);
                self.flags_of(Nesting::Unsure, side, max_depth) | ExpandingFlags::BY_CREATOR
            }
        }
    }

    /// The end of the test for 10 levels of one conditional type
    /// (relater.go:3576 and 3757), the last one of `stack`: `BOTH` when it is
    /// nested too deep.
    pub fn nested_conditional(&mut self, stack: &[TypeId]) -> ExpandingFlags {
        if !self.shared_rules.nesting {
            return ExpandingFlags::BOTH;
        }
        let nesting = self.nesting(stack[stack.len() - 1], stack, 10);
        self.flags_of(nesting, ExpandingFlags::BOTH, 10)
    }

    /// `types` have an open question about their order.
    fn leave_question(&self, types: &[TypeId]) {
        let asked = &self.job_order.asked;
        asked.set(FxBuildHasher.hash_one((asked.get(), types)));
    }

    fn flags_of(&self, nesting: Nesting, side: ExpandingFlags, max_depth: usize) -> ExpandingFlags {
        // A comparison settles its questions itself (`Checker::settle_doubt`).
        let in_other_order = self.job_order.in_other_order && max_depth == DEPTH_OF_INFERENCE;
        match nesting {
            Nesting::Yes => side,
            Nesting::YesHere => side | side.only_here(),
            Nesting::NoHere => side.only_here(),
            Nesting::Cut => side | ExpandingFlags::CUT,
            Nesting::Unsure if in_other_order => side | side.only_here(),
            Nesting::Unsure => side.unsure(),
            Nesting::No => ExpandingFlags::NONE,
        }
    }

    /// Go `isDeeplyNestedType` (relater.go:766). It counts a type of `stack`
    /// with the recursion identity of `t` when it is not older than the one
    /// before it.
    #[inline(never)]
    fn nesting(&mut self, t: TypeId, stack: &[TypeId], max_depth: usize) -> Nesting {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            let parts = target.types().into_iter();
            let nestings = parts.map(|t| self.nesting(t, stack, max_depth));
            return nestings.max().unwrap_or(Nesting::No);
        }
        let identity = self.get_recursion_identity_from_target(target);
        let mut same: SmallVec<[TypeId; 16]> = SmallVec::new();
        for &t in stack {
            if self.has_matching_recursion_identity(t, identity) {
                same.push(t);
            }
        }
        if same.len() < max_depth {
            return Nesting::No;
        }
        same.iter().for_each(|&t| self.read_alias(t));
        let mut nesting = self.count_levels(&same, max_depth, Order::Any);
        if !nesting.is_open() {
            return nesting;
        }
        let own_counts = !self.shared_rules.values || self.import_in_evaluation().is_nil();
        if own_counts {
            nesting = match self.count_levels(&same, max_depth, Order::OfJob) {
                Nesting::No => return Nesting::NoHere,
                Nesting::Yes => return Nesting::YesHere,
                nesting => nesting,
            };
        }
        if self.shared_rules.alone {
            // All types are of this checker.
            let newer = same.windows(2).filter(|t| t[1].number() >= t[0].number());
            nesting = if 1 + newer.count() >= max_depth {
                Nesting::Yes
            } else {
                Nesting::No
            };
        } else if nesting == Nesting::Unsure && self.job_order.goes_on_too_often() {
            nesting = Nesting::Cut;
        }
        if nesting == Nesting::Unsure {
            self.leave_question(&same);
        }
        nesting
    }

    /// `nesting` for all orders of the types in `same` that other files can
    /// have made first.
    ///
    /// `lowest` is Go's count in the order with the fewest, `highest` in the
    /// order with the most.
    fn count_levels(&self, same: &[TypeId], max_depth: usize, order: Order) -> Nesting {
        let (mut lowest, mut highest) = (1, 1);
        // A type that is newer than one some steps before it: one of the steps
        // between them goes up.
        let mut counted = 0;
        for i in 1..same.len() {
            highest += usize::from(self.is_newer(same[i], same[i - 1], order) != Some(false));
            if (counted..i).any(|j| self.is_newer(same[i], same[j], order) == Some(true)) {
                lowest += 1;
                counted = i;
                if lowest >= max_depth {
                    return Nesting::Yes;
                }
            }
        }
        if highest < max_depth {
            Nesting::No
        } else if highest < max_depth + MORE_LEVELS {
            Nesting::Unsure
        } else if self.is_growing(same) && Self::levels_in_seen_order(same) >= max_depth {
            // Each order cuts this at some level, and nothing until here
            // depends on the level.
            Nesting::Yes
        } else if max_depth == DEPTH_OF_INFERENCE && highest < max_depth + MORE_LEVELS_OF_INFERENCE
        {
            Nesting::Unsure
        } else {
            Nesting::Cut
        }
    }

    // ── Is it known? ──────────────────────────────────────────────────

    /// Rule `known`: this job asks for the restrictive form of a type, which is
    /// `form` (checker.go:25064). From now on Go gives it no distributive
    /// constraint (17707), but it keeps one that this job has asked for before.
    #[inline]
    pub fn ask_restrictive_form(&mut self, form: TypeId) {
        if !self.shared_rules.known
            || !form.flags().intersects(TypeFlags::CONDITIONAL)
            || !form.as_conditional_type().root().is_distributive()
        {
            return;
        }
        self.count_ask();
        self.note_restrictive_form(form);
        self.ask_with_value(form, FORM);
    }

    /// This job asks for the constraint of the distributive conditional type `t`,
    /// and there is one, or it has none because of `is_restrictive_in_job`.
    #[inline]
    pub fn ask_distributive_constraint(&mut self, t: TypeId) {
        if !self.shared_rules.known {
            return;
        }
        self.count_ask();
        self.note_distributive_constraint(t);
        let has_none = self.is_restrictive_in_job(t);
        self.ask_with_value(t, if has_none { NO_CONSTRAINT } else { CONSTRAINT });
    }

    pub(super) fn note_restrictive_form(&self, form: TypeId) {
        let mut forms = self.job_order.restrictive.borrow_mut();
        if forms.get(form).is_none() {
            forms.insert(form, self.has_asked_constraint(form), self.now());
            self.note_first_early((form, FORM_FIRST), true);
        }
    }

    /// Has this job asked for the constraint of `t` before it asked for `t` as a
    /// restrictive form?
    pub(super) fn has_asked_constraint(&self, t: TypeId) -> bool {
        HAS_STORE && self.job_order.distributive.borrow().get(t) == Some(true)
    }

    /// True when this job asks here for the first time about `t`.
    pub(super) fn note_distributive_constraint(&self, t: TypeId) -> bool {
        let mut asked = self.job_order.distributive.borrow_mut();
        if asked.get(t).is_some() {
            return false;
        }
        let is_first = self.asked_form(t).is_none();
        asked.insert(t, is_first, self.now());
        if is_first {
            self.note_first_early((t, FORM_FIRST), false);
        }
        is_first
    }

    /// Has this job asked for the constraint of `t` and for `t` as a restrictive
    /// form?
    pub(super) fn has_asked_both(&self, t: TypeId) -> bool {
        self.has_other_constraint(t) && self.job_order.distributive.borrow().get(t).is_some()
    }

    /// The check of the file has ended. A file before it can have asked in another
    /// order for the constraints that this one has asked for, and then the types
    /// that need them can have another base.
    pub(super) fn note_needed_constraints(&mut self) {
        let asked: Vec<TypeId> = self.job_order.distributive.get_mut().since(0).collect();
        for t in asked {
            if self.can_have_both_answers(t) && !self.has_one_constraint(t, false) {
                self.note_who_asks_first(t);
            }
        }
    }

    /// `JobOrder::restrictive` of `form`.
    #[inline]
    fn asked_form(&self, form: TypeId) -> Option<bool> {
        if !HAS_STORE {
            return None;
        }
        self.job_order.restrictive.borrow().get(form)
    }

    /// Can the distributive conditional type `t` have a constraint, and also be a
    /// restrictive form, which has none?
    pub(super) fn can_have_both_answers(&mut self, t: TypeId) -> bool {
        // There is a constraint only when the check type has one
        // (checker.go:17456).
        let check_type = t.as_conditional_type().check_type();
        let has_constraint = if check_type.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            check_type.as_type_parameter().is_distributed() || is_infer_type(check_type)
        } else {
            (check_type.flags())
                .intersects(TypeFlags::INSTANTIABLE | TypeFlags::UNION_OR_INTERSECTION)
                || self.is_generic_tuple_type(check_type)
        };
        has_constraint && self.can_be_form(t, &mut BUDGET.clone())
    }

    /// Can `t` be a restrictive form, or a part of one? Not when a type parameter in
    /// it has a constraint (checker.go:25083).
    fn can_be_form(&mut self, t: TypeId, budget: &mut u32) -> bool {
        let Some(left) = budget.checked_sub(1) else {
            return true;
        };
        *budget = left;
        let flags = t.flags();
        let mut can_all = |types: &[TypeId]| types.iter().all(|&t| self.can_be_form(t, budget));
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            let t = self.get_non_distributed_type_parameter(t);
            let constraint = self.look(t.as_type_parameter().type_parameter_constraint(), |_| ());
            constraint == self.no_constraint_type
                || is_infer_type(t)
                || constraint.is_nil() && self.get_constraint_declaration(t).is_nil()
        } else if flags.intersects(TypeFlags::INDEX | TypeFlags::STRING_MAPPING) {
            can_all(&[t.target()])
        } else if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            can_all(&[t.object_type(), t.index_type()])
        } else if flags.intersects(TypeFlags::SUBSTITUTION) {
            can_all(&[t.base_type(), t.constraint()])
        } else if flags.intersects(TypeFlags::UNION_OR_INTERSECTION | TypeFlags::TEMPLATE_LITERAL) {
            can_all(&t.types())
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            if let Some(&can) = self.frames.asks.get_mut().forms.get(&t) {
                return can;
            }
            // The type arguments decide if an instantiation is another type.
            let mapper = t.mapper();
            let mut parameters = t
                .as_conditional_type()
                .root()
                .outer_type_parameters()
                .into_iter();
            let can = parameters.all(|parameter| {
                let argument = if mapper.is_some() {
                    self.get_mapped_type(parameter, mapper)
                } else {
                    parameter
                };
                self.can_be_form(argument, budget)
            });
            // At the end of the budget it is a guess.
            if *budget > 0 {
                self.frames.asks.get_mut().forms.insert(t, can);
            }
            can
        } else {
            true
        }
    }

    /// Has the conditional type `t` another base constraint with its distributive
    /// constraint than without it?
    pub(super) fn constraint_decides_base(&mut self, t: TypeId) -> bool {
        // This only looks. So the job has not asked what these values say.
        let slot = t
            .as_conditional_type()
            .resolved_constraint_of_distributive();
        let constraint = self.look(slot, |_| ());
        if constraint.is_nil() || constraint == self.no_constraint_type {
            return false;
        }
        let known = self.look(t.resolved_base_constraint(), |_| ());
        known.is_some()
            && self.find_for_others(WORK_OF_ONE, |c| {
                let default = c.get_default_constraint_of_conditional_type(t);
                c.base_constraint_for_others(default) == c.base_constraint_or_nil(known)
            }) != Some(true)
    }

    /// The constraint of the distributive conditional type `t` decides a
    /// result. A job that has asked for `t` as a restrictive form before has
    /// another one (`end_constraints`). `by_base`: the result is the same
    /// when the default constraint has the same base.
    #[inline(never)]
    pub fn need_distributive_constraint(&mut self, t: TypeId, by_base: bool) {
        let form = CachedTypeKey {
            kind: CachedTypeKind::RESTRICTIVE_INSTANTIATION,
            type_id: t,
        };
        let has_asked = self.has_other_constraint(t);
        if has_asked || self.shared_rules.known && self.look(CachedType(form), |_| ()) == t {
            // Another job has asked for the form, or can have asked for it first.
            // PERF: all later jobs that ask would get a sign, and each keeps what
            // it finds for itself.
            self.never_final();
            if !has_asked && !self.has_one_constraint(t, by_base) {
                // A file before this one that asks for the form takes the
                // constraint away.
                self.first_decides();
            }
        } else if self.shared_rules.known {
            self.ask_with_value(t, CONSTRAINT | NEEDED);
        }
    }

    /// Has the conditional type `t` the same constraint with and without its
    /// distributive constraint, or the same base of it? No base, or `unknown`, tells
    /// nothing: a part of a union can have a better one.
    fn has_one_constraint(&mut self, t: TypeId, by_base: bool) -> bool {
        let is_same = self.find_for_others(WORK_OF_ONE, |c| {
            let default = c.get_default_constraint_of_conditional_type(t);
            let distributive = c.get_distributive_constraint(t);
            if default == distributive || !by_base {
                return default == distributive;
            }
            let base = c.try_base_constraint(default);
            base.is_some() && base != c.unknown_type && base == c.try_base_constraint(distributive)
        });
        is_same == Some(true)
    }

    /// The distributive constraint of `t` decides a comparison, or that there is
    /// none. In Go a file before this one can have asked in the other order for it
    /// and for `t` as a restrictive form.
    pub fn note_who_asks_first(&self, t: TypeId) {
        self.note_first((t, FORM_FIRST), self.is_restrictive_in_job(t));
    }

    /// Has this job asked for the restrictive form of a type, and it was `t`,
    /// before it asked for the constraint of `t`?
    #[inline]
    pub fn is_restrictive_in_job(&self, t: TypeId) -> bool {
        self.asked_form(t) == Some(false)
    }

    /// Has this job asked for `t` as a restrictive form? Then a job that asked in
    /// another order can have `constraint_in_other_order`.
    pub fn has_other_constraint(&self, t: TypeId) -> bool {
        self.asked_form(t).is_some()
    }

    /// The constraint that the conditional type `t` has in a job that asked in
    /// the other order for it and for `t` as a restrictive form. Nil when this
    /// job has not asked for both.
    pub fn constraint_in_other_order(&mut self, t: TypeId) -> TypeId {
        match self.asked_form(t) {
            None => TypeId::NIL,
            Some(false) => self.get_distributive_constraint(t),
            Some(true) => self.get_default_constraint_of_conditional_type(t),
        }
    }

    /// Can a checker of other files have a constraint of the distributive
    /// conditional type `t`? This job has none (`is_restrictive_in_job`).
    pub fn others_have_constraint(&mut self, t: TypeId) -> bool {
        let slot = t
            .as_conditional_type()
            .resolved_constraint_of_distributive();
        let known = self.look(slot, |_| ());
        if known.is_some() {
            return known != self.no_constraint_type;
        }
        self.find_for_others(WORK_OF_ONE, |c| c.get_distributive_constraint(t).is_some())
            != Some(false)
    }

    /// `guess`: what `run` finds in a checker of other files. Go does not look for it
    /// here, so this job has asked for nothing in it. The values of others are right
    /// for it.
    #[cold]
    #[inline(never)]
    pub fn find_for_others<T>(&mut self, most: u32, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        // Each level of a chain asks again in a guess, so without a limit the work
        // doubles with each level.
        let is_inner = self.is_guess();
        if is_inner && self.count_work(1)
            || !is_inner && self.job_order.work_for_others >= MOST_FOR_OTHERS
        {
            return None;
        }
        let looks = std::mem::replace(&mut self.job_order.looks_for_others, true);
        let before = self.job_order.work;
        let result = self.guess(most, |c| {
            let result = run(c);
            (!c.has_read_unfinished()).then_some(result)
        });
        self.job_order.looks_for_others = looks;
        if !is_inner {
            self.job_order.work_for_others += self.job_order.work - before;
        }
        result.flatten()
    }

    /// The type of a member that Go gets from the member `declaration` of a
    /// generic type, which has the type `t`. Only the alias of `t` has a type
    /// variable, such as `A<T>` of `type A<T> = 1 | 2`.
    ///
    /// Go instantiates the type when it is not known yet, and else it keeps the
    /// member with its type (checker.go:21205). It is known when this checker has
    /// checked the file of the declaration before. In all other cases this file
    /// can have asked for it before or not. That shows only where Go reads the
    /// arguments of the alias (`read_alias`).
    #[cold]
    #[inline(never)]
    pub fn type_with_alias(&mut self, t: TypeId, mapper: MapperId, declaration: Node) -> TypeId {
        if self.shared_rules.known {
            self.never_final();
            // In this file nobody knows it here: Go makes the member when somebody
            // asks for it, before the check of its declaration or after it.
            let is_known = declaration.is_some() && {
                let file = get_source_file_of_node(declaration);
                file != self.job_order.file && self.is_checked_before(file)
            };
            if is_known {
                return t;
            }
        }
        let instantiated = self.instantiate_type(t, mapper);
        if self.shared_rules.known && instantiated != t {
            let now = self.now();
            self.job_order.aliases.insert(instantiated, (), now);
        }
        instantiated
    }

    /// A text has the alias of `t`, or a comparison or an inference reads the
    /// arguments of it, or the age of `t` decides (`nesting`). Go also has two types
    /// where this checker compares `t` with itself.
    #[inline]
    pub fn read_alias(&self, t: TypeId) {
        if HAS_STORE && self.job_order.aliases.get(t).is_some() {
            self.first_decides();
        }
    }

    // ── The ids of symbols ────────────────────────────────────────────

    /// Go compares the ids of two symbols, with these types: in the names of
    /// unique symbols (utilities.go:385), and of two type names without a
    /// declaration (`A.B` and `B`, utilities.go:390). They are in the order in
    /// which the checkers asked for the symbols: Go counts the symbols of all
    /// checkers together. So are the numbers of the types. An import can have
    /// asked before this file. None when other files decide.
    pub fn compare_symbols_of(&self, t1: TypeId, t2: TypeId) -> Option<i32> {
        let is_own = |t| self.is_of_this_job(t) && self.last_import_of(t).is_nil();
        if !self.shared_rules.alone && !(is_own(t1) && is_own(t2)) {
            self.first_decides();
            return None;
        }
        self.own_order_decides();
        Some(t1.number().cmp(&t2.number()) as i32)
    }
}
