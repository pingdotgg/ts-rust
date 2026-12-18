//! The check pass of fast mode (`crate::fast_mode::enabled`). Not in Go.
//!
//! In Go each checker has its files before the check starts, so a checker that
//! is done waits for the others. Here the checkers are workers of one store
//! (`checker/worker.rs`): they have the same types, so it does not matter who
//! checks a file. All files are in one queue (`FileQueue`), and each one is a
//! job (`checker/file_job.rs`). What a worker says about it does not depend on
//! other files, but for the cases that have a sign.
//!
//! # A sign
//!
//! Go has answers that depend on the files that a checker had before.
//! `checker/shared_rules.rs` has the rules that find these cases. When one
//! leaves a sign, a new checker that shares nothing checks the file as Go does
//! (`Pass::check_alone`), after files that Go's checker of the file has before it.
//! These are all of them when they are few (`files_to_check_before`). Then its
//! answer is the one of the default mode. Else they are the ones of its line
//! (`line_before`), as if Go had many checkers. Then this answer only says if the
//! order shows. When it is not the one of the job, the pass gives no result
//! (`State::replaced`). So a program has one answer, with and without a second
//! check:
//! - When the order of types decides (`Checker::first_file_decides`), its answer
//!   is the result. When only the order of this job decides
//!   (`Checker::own_order_decides`), the pass has this answer for a file without
//!   others in its line. When nobody knows which one of two types is older, the
//!   job checks its file again with the other answers first
//!   (`check_in_other_order`). The same end is no sign.
//! - Near a limit (`Checker::limit_decides`) Go mostly has more than one
//!   answer. When the new checker finds other errors, the pass gives no result.
//! - The first file that asks for some values decides them for all later files of
//!   its checker (`Checker::note_first`). When the jobs do not agree, a new
//!   checker checks the first file of each checker of Go after the last job, and
//!   then the ones that have another answer (`Pass::ask_who_is_first`).
//!
//! These checks have a budget (`most_work`). When it is empty, the check of the
//! whole program takes less time, so it starts at once.
//!
//! A file can take as long as all others together, and its sign comes early. So
//! when the file has no outputs, a worker without a file begins the new check
//! while the first one still runs (`Pass::run_early`).
//!
//! The errors of a file and its outputs come from one check. So the checker of a
//! check after the last job also makes what the job of the file has made after
//! its check (`Pass::check_lines`).
//!
//! # A cycle
//!
//! A value that needs itself gets another type or an error where the check
//! enters the cycle. So a job with a cycle checks its file again from the last
//! statement to the first (`check_backwards`). When it finds other errors, or
//! one of a cycle in a file that has not found it itself, the order decides.
//! Then all files with a cycle in this part of the program (`Pass::parts`) are
//! checked after the files before them in their lines (`Pass::check_in_lines`),
//! and after all files that can enter a cycle before them in Go. The same for a
//! file that asks for a return type out of the cycle (`Pass::files_after_circle`).
//! Nodes that other jobs have left can come too late to have their place
//! (`FileJob::has_late_nodes`). Then the cycle is a sign first.
//! A cycle can also be the same in each order, or have no sign, as a question
//! about members that are in work. A later file of the line finds what it has
//! left. So each file that keeps a value for its own job only is one of them
//! (`Checker::private_values`). The values of all others are the same in each
//! order.
//!
//! # No result
//!
//! Then the caller checks the program again with Go's split
//! (`PendingCheckerGroup::wait`). When there are signs and free threads, it has
//! begun with that before (`second_check`):
//! - the error of a limit shows: in Go a checker that knows more reaches a limit
//!   later (`Checker::reach_limit`). Then all workers end at their next statement
//!   (`Checker::is_stopped`);
//! - the checks after a sign cost too much, or too many values are for one job
//!   only (`Checker::tell_private_values`);
//! - one file costs more than the check of the program (`Checker::end_long_job`);
//! - an output of a file with a sign or a cycle is not the same in each order
//!   (`file_jobs::answer_in_job`);
//! - with `noEmitOnError`, an error is not in each order;
//! - a check that has not all files before it as in Go has another answer than the
//!   job, or an error is known to depend on the order (`Checker::order_shows`);
//! - a worker has a panic. The second check has it too, or the first one came
//!   from the types of two workers that do not fit together.
//!
//! # Errors in other files
//!
//! A job can find errors in other files. After the last job they go to the
//! results of their files (`Pass::change_errors`). A private member of a class
//! that only another file uses is unused in Go, but not when the same checker
//! checks that file first (`ForeignNodes::hidden_uses`). A module that exports a
//! name of two modules has an error for each such name. Each job that reads the
//! module finds all of them, so a job only leaves the places, and most files with
//! such an error have it from their own check (`Pass::files_with_repeats`).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::BuildHasher;
use std::sync::Condvar;

use super::file_jobs::{FileJobs, as_worker, set_checker_of};
use super::file_queue::FileQueue;
use super::*;
use crate::checker::file_job::{CYCLE_CODES, FileDoubt, ForeignNodes, IMPLICIT_ANY_CODES, Others};
use crate::checker::frames::{JobEnds, Related};
use crate::checker::job_order::{Budget, Doubt, EarlySigns, First, Firsts, JobLimits, Loops};
use crate::checker::store_stats::Stats;
use crate::emitter::program_emit::PrintedFile;
use crate::frontend::compiler::ImportGraph;
use crate::gostd::slices::stable_sort_by;
use crate::gostd::stack::{DEPTH_OF_JOB, begin_depth};
use rustc_hash::FxBuildHasher;

/// Checks one file with a checker.
pub(super) type Check = fn(&mut Checker, Node) -> Vec<Diagnostic>;

/// What the passes read of the files, by the position of the file in the
/// program.
pub(super) struct Split {
    /// The work of each program file.
    pub(super) weights: Vec<u64>,
    /// The program files that each file imports.
    pub(super) imports: Arc<ImportGraph>,
    pub(super) workers: usize,
    pub(super) threads: Threads,
}

/// SplitMix64.
fn next_random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// `queue` in the order of `store_order`, if a test has set one.
fn test_order(mut queue: Vec<usize>, files: &[Node], weights: &[u64]) -> Option<Vec<usize>> {
    let order = crate::fast_mode::store_order()?;
    queue.sort_by_key(|&i| (Reverse(weights[i]), i));
    if order == "rev" {
        queue.reverse();
    } else if let Some(list) = order.strip_prefix('@') {
        let list = std::fs::read_to_string(list).expect("a list of files");
        let place = |i: usize| {
            let file = source_file_info(files[i]);
            list.lines().position(|line| line == file.file_name())
        };
        queue.retain(|&i| place(i).is_some());
        queue.sort_by_cached_key(|&i| place(i));
    } else {
        let mut random = order.parse().expect("a seed");
        queue.sort_by_cached_key(|_| next_random(&mut random));
    }
    Some(queue)
}

/// True when the output of both is the same. A second check of a file can have
/// an error twice: the one of the first check, and its own, which got its
/// related information later. The output has it once.
pub(super) fn is_equal(a: &[Diagnostic], b: &[Diagnostic]) -> bool {
    let (mut a, mut b) = (a.chunk_by(equal_diagnostics), b.chunk_by(equal_diagnostics));
    loop {
        match (a.next(), b.next()) {
            (Some(a), Some(b)) if equal_diagnostics(&a[0], &b[0]) => {}
            (a, b) => return a.is_none() && b.is_none(),
        }
    }
}

fn has_error(errors: &[Diagnostic], error: &Diagnostic) -> bool {
    errors.iter().any(|it| equal_diagnostics(it, error))
}

/// True when each error of one list is in the other one.
fn has_same(a: &[Diagnostic], b: &[Diagnostic]) -> bool {
    a.iter().all(|error| has_error(b, error)) && b.iter().all(|error| has_error(a, error))
}

/// The result for a file.
#[derive(Clone, Default)]
struct Checked {
    diagnostics: Vec<Diagnostic>,
    /// The errors of the checker in the file, before a comment turns one off.
    own: Vec<Diagnostic>,
    /// The errors without a file that the checker knows.
    globals: Vec<Diagnostic>,
    /// `FileJob::hides_errors`.
    hides_errors: bool,
    /// `FileJob::drops_other_errors`.
    drops_other_errors: bool,
    /// `FileJob::has_private_text`.
    has_private_text: bool,
    /// The job has found an error that only the store knows. It can have used a
    /// comment that turns an error off.
    has_silent_error: bool,
    /// The checker was no worker of the store. So it has each error of the
    /// file that Go has, also those of facts that others have.
    is_as_go: bool,
    /// It has checked all files before that its checker of Go has
    /// (`files_to_check_before`).
    is_like_go: bool,
    /// What the check has looked up.
    lookups: Lookups,
}

/// A doubt about the first creators of types (`JobOrder::is_open_by_order`) is
/// not worth more in a large program. Files that use Effect have many of them,
/// and a check of one can take some seconds. The number is the same in each run.
const MOST_TYPES: u32 = 8_000;

/// How much `Checker::all_work` the checks after a sign can do in a program with
/// this number of nodes in the files that are checked, and in all files. Then
/// they take less time than a check of the whole program as Go does.
///
/// Each of them makes the types of the declaration files that it needs. When
/// these are almost the whole program, one such check can take as long as all
/// four checkers of Go. So only small ones fit then.
///
/// They also take the cores from the other projects of a build, and later ones
/// wait for these.
fn most_work(checked: u64, all: u64) -> u64 {
    if checked * 8 < all || prog().shares_cores.load(Ordering::Relaxed) {
        return all / 8;
    }
    500_000 + 2 * all
}

fn nodes_of(file: Node) -> u64 {
    source_file_info(file).node_count as u64
}

/// The checks after the last job can have so many nodes, or a third of all. Each
/// line has a new checker, which makes all types that its files need. With 63% of
/// webpack that took longer than the check of the whole program, and with 40% of
/// jest and 51% of prettier the budget was not enough.
const MOST_NODES_AGAIN: u64 = 20_000;

/// Files that are checked again, each with the ones that its checker in Go has
/// checked before it and that have asked a question first
/// (`Pass::ask_who_is_first`).
type FilesBefore = BTreeMap<usize, BTreeSet<usize>>;

/// The first file of `related` with two types that are not related for all others.
/// The job of a later file has compared them, too, and did not reach the limit.
fn find_other_answer(related: Vec<(usize, Related)>) -> Option<usize> {
    if related.is_empty() {
        return None;
    }
    let find = move |checker: &mut Checker| {
        let fails = |&Related(kind, key): &Related| {
            let result = checker.related(kind, key);
            result.intersects(RelationComparisonResult::FAILED)
        };
        related.iter().find(|(_, pair)| fails(pair)).map(|it| it.0)
    };
    wait_jobs(vec![send_job(0, find)]).pop().flatten()
}

/// Why `check_alone` has no answer.
const ENDS_EARLY: &str = "the check has ended";
const TOO_MUCH: &str = "the checks of single files cost too much";
/// Why the whole program is checked again.
const ORDER_SHOWS: &str = "the order of the files decides about an error";

impl Checked {
    /// The codes and the places of the errors of cycles.
    fn cycle_errors(&self) -> impl Iterator<Item = (i32, i32)> {
        let errors = self.own.iter();
        let errors = errors.filter(|error| CYCLE_CODES.contains(&error.code));
        errors.map(|error| (error.code, error.pos))
    }
}

/// The answer of a checker that does what Go does.
struct AsGo {
    checked: Checked,
    /// What it has found in other files while it checked this one.
    others: Vec<Diagnostic>,
}

impl AsGo {
    /// `checker` has checked the files that come before `file`.
    fn new(checker: &mut Checker, file: Node, check: Check) -> AsGo {
        let seen = checker.job.diagnostics.all().len();
        let (diagnostics, lookups) = with_lookups(|| {
            let diagnostics = check(checker, file);
            checker.produce_deferred_diagnostics();
            diagnostics
        });
        let found = &mut checker.job.diagnostics;
        let others = found.all()[seen..].iter();
        AsGo {
            others: others.filter(|error| error.file != file).cloned().collect(),
            checked: Checked {
                diagnostics,
                own: found.get_diagnostics_for_file(file),
                globals: found.get_global_diagnostics(),
                hides_errors: false,
                drops_other_errors: false,
                has_private_text: false,
                has_silent_error: false,
                is_as_go: true,
                is_like_go: false,
                lookups,
            },
        }
    }
}

/// A checker that does what Go does, for `file` and the ones before it in a
/// line. `budget` pays for its work.
fn new_checker(me: usize, file: Node, budget: &OfThreads<Budget>) -> Checker {
    let mut checker = Checker::of_one_file(me, file);
    checker.job_order.budget = Some(OfThreads::clone(budget));
    checker
}

/// Runs a check that can leave (`Checker::leave_job`). None when it did.
fn run_to_end<T>(run: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| with_lookups(run))) {
        Ok((found, _)) => Some(found),
        Err(panic) if panic.is::<JobEnds>() => None,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Checks `file` from its last statement to the first, in the job of `checker`.
/// A new worker does it, so it enters each cycle again, and most of them at
/// another place. It stays there (`Outputs::others`).
pub(super) fn check_backwards(checker: &mut Checker, file: Node, check: Check) -> Vec<Diagnostic> {
    let mut other = Box::new(checker.worker());
    other.is_stopped.clone_from(&checker.is_stopped);
    other.begin_file_backwards(file, &checker.job);
    let others = &mut checker.job.outputs().others.0;
    others.push(other);
    let other = others.last_mut().expect("the new one");
    with_lookups(|| check(other, file)).0
}

/// As `check_backwards`, for a file without a check: only the types that the
/// outputs of `checker` need.
pub(super) fn ask_backwards(checker: &mut Checker, file: Node) {
    let mut other = Box::new(checker.worker());
    other.is_stopped.clone_from(&checker.is_stopped);
    with_lookups(|| other.ask_backwards(file, &mut checker.job));
    checker.job.outputs().others.0.push(other);
}

/// Checks `file` in the job of `checker` with another order of the types of other
/// jobs (`Checker::order_is_open`). None when that needs a sign: a comparison of
/// what it infers now depends on their order, too.
fn check_in_other_order(
    checker: &mut Checker,
    file: Node,
    check: Check,
) -> Option<Vec<Diagnostic>> {
    let mut other = Box::new(checker.worker());
    other.is_stopped.clone_from(&checker.is_stopped);
    other.begin_file_in_other_order(file, checker);
    let others = &mut checker.job.outputs().others.0;
    others.push(other);
    let other = others.last_mut().expect("the new one");
    let diagnostics = with_lookups(|| check(other, file)).0;
    let has_sign = other.has_sign() || other.job_order.own_order_decides.get();
    (!has_sign).then_some(diagnostics)
}

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    pub(super) files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// `Split::imports`.
    imports: Arc<ImportGraph>,
    /// The declaration diagnostics follow (`noEmit` or `noEmitOnError` with
    /// `declaration`).
    declarations: bool,
    /// Pays for all checks that follow a sign. When it is empty, the whole
    /// program is checked again at once.
    budget: OfThreads<Budget>,
    /// The pass ends without a result.
    stopped: OfThreads<AtomicBool>,
    /// The emit of each file follows its check, in its job.
    pub(super) emit: Option<OfThreads<FileJobs<PrintedFile>>>,
    state: Mutex<State>,
    /// Signals that every file has its result, or `stopped`, or a new one of
    /// `State::early`.
    done: Condvar,
    early_signs: OfThreads<EarlySigns>,
    /// The nodes of all files that it checks.
    checked_nodes: u64,
    /// `Pass::find_parts`.
    parts: OnceLock<Vec<usize>>,
}

/// An error that the job of another file has found. Files are positions in
/// `Pass::files`.
struct LaterError {
    job: usize,
    file: usize,
    /// It belongs to a public fact, so the file has it in any case. Else it has
    /// it only when Go checks the file of `job` first, with the same checker.
    is_public: bool,
    error: Diagnostic,
}

/// The checks of two files can report one error with two texts. But an
/// `export *` has one TS2308 for each name that another one has, too.
fn is_same(a: &Diagnostic, b: &Diagnostic) -> bool {
    a.code == b.code && a.loc() == b.loc() && (a.code != 2308 || a.message_args == b.message_args)
}

/// The error for the private member `member` when it has no use
/// (`Checker::check_unused_class_members`), without the name in its text.
fn unused_member_error(member: Node) -> Diagnostic {
    let message = if is_parameter_declaration(member) {
        diag::Property_0_is_declared_but_its_value_is_never_read
    } else {
        diag::X_0_is_declared_but_its_value_is_never_read
    };
    new_diagnostic_for_node(member.name(), message, Vec::new())
}

/// Files are positions in `Pass::files`.
#[derive(Default)]
struct State {
    /// The files that no worker has started.
    queue: FileQueue,
    results: Vec<Option<Checked>>,
    /// How many files have no result.
    open: usize,
    has_errors: bool,
    /// The errors without a file, after the check.
    globals: Vec<Diagnostic>,
    /// The files with a cycle, or with a value for their own job only.
    cycles: Vec<usize>,
    /// The errors of cycles: the file of the job that found it, the file with
    /// the error, the code and the position.
    cycle_errors: FxHashSet<(usize, usize, i32, i32)>,
    /// `FileJob::asked_returns` of each job.
    asked_returns: Vec<(usize, Node)>,
    /// The files in which the order shows: `check_backwards` has found other
    /// errors, or an earlier file finds an error there.
    order_shows: Vec<usize>,
    /// PERF: `Pass::has_too_many_cycles` looks again when there are so many
    /// cycles and errors of cycles.
    next_look: usize,
    /// The files whose answer is the same in each order of open types.
    known_order: FxHashSet<usize>,
    /// The errors that jobs found in other files.
    later_errors: Vec<LaterError>,
    /// The files that have any (`Checker::note_first`).
    firsts: Vec<(usize, Firsts)>,
    /// The same for `Checker::keep_from_loop`.
    loops: BTreeMap<usize, Loops>,
    /// `FileJob::doubts` of all jobs.
    doubts: Vec<FileDoubt>,
    /// What `check_alone` has found in the files with a limit.
    limits: Vec<(usize, Vec<Diagnostic>)>,
    /// `Checker::related_in_job` of these files.
    related: Vec<(usize, Related)>,
    /// `Checked::own` of the jobs whose file has a check of `check_alone` that is
    /// not `is_like_go`.
    replaced: FxHashMap<usize, Vec<Diagnostic>>,
    /// What `run_early` has found for files whose job still runs.
    early: FxHashMap<usize, Checked>,
    /// What the jobs leave to each other.
    foreign: Option<Arc<ForeignNodes>>,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

impl Pass {
    pub(super) fn new(files: Arc<Vec<Node>>, split: &Split) -> Pass {
        #[cfg(feature = "stress")]
        crate::fast_mode::set_store_pauses();
        let tables = held_tables(prog());
        let order = &tables.source_files;
        let mut position = vec![None; tables.file_id_limit()];
        let mut is_checked = vec![false; tables.file_id_limit()];
        for file in checked_files() {
            is_checked[file.file_index()] = true;
        }
        for (i, &file) in files.iter().enumerate() {
            if is_checked[file.file_index()] {
                position[file.file_index()] = Some(i);
            }
        }
        let mut weights = vec![0; files.len()];
        let mut imports = vec![Vec::new(); files.len()];
        let mut all = Vec::new();
        for (at, &file) in order.iter().enumerate() {
            if let Some(i) = position[file.file_index()] {
                all.push(i);
                weights[i] = split.weights[at];
                // A later file is part of a cycle.
                let before = split.imports.of(at).iter().map(|&import| import as usize);
                let before = before.filter(|&import| import < at);
                let places = before.map(|import| position[order[import].file_index()]);
                imports[i] = places.flatten().collect();
            }
        }
        let queue = if let Some(some) = test_order(all.clone(), &files, &weights) {
            // A test can leave files out.
            position.fill(None);
            for &i in &some {
                position[files[i].file_index()] = Some(i);
            }
            all.clone_from(&some);
            FileQueue::fixed(some, files.len())
        } else {
            FileQueue::new(all.clone(), weights, &imports, split.workers)
        };
        let checked_nodes = all.iter().map(|&i| nodes_of(files[i])).sum();
        let all_nodes = order.iter().map(|&file| nodes_of(file)).sum();
        let budget = most_work(checked_nodes, all_nodes);
        let mut results = vec![Some(Checked::default()); files.len()];
        for &i in &all {
            results[i] = None;
        }
        let early_signs = OfThreads::new(EarlySigns::new(all.len()));
        Pass {
            declarations: (options().no_emit.is_true() || options().no_emit_on_error.is_true())
                && options().get_emit_declarations(),
            budget: OfThreads::new(Budget::new(budget, OfThreads::clone(&early_signs))),
            stopped: OfThreads::new(AtomicBool::new(false)),
            emit: None,
            state: Mutex::new(State {
                queue,
                results,
                open: all.len(),
                ..State::default()
            }),
            done: Condvar::new(),
            early_signs,
            checked_nodes,
            parts: OnceLock::new(),
            files,
            position,
            imports: Arc::clone(&split.imports),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    fn next(&self) -> Option<usize> {
        let mut state = self.lock();
        if prog().is_cancelled() {
            self.stop(&mut state);
        }
        (!self.is_stopped()).then(|| state.queue.next())?
    }

    /// The work of checker `me`, on its thread: checks files while there are any.
    pub(super) fn run(&self, me: usize, check: Check) {
        // The second check of the program prints the panic when it has it too.
        // For who looks for faults: a debug build, `GOPORT_STORE_STATS=1`, or
        // `GOPORT_TRACE=1`.
        let jobs = || self.run_jobs(me, check);
        let ended = if cfg!(debug_assertions) {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(jobs))
        } else {
            crate::core::go_recover(jobs)
        };
        let Err(panic) = ended else {
            return;
        };
        let mut state = self.lock();
        // A job that leaves is not in the middle of a step.
        if !panic.is::<JobEnds>() {
            if cfg!(debug_assertions) {
                // The first one is the reason. The others have waited for it.
                state.panic.get_or_insert(panic);
            }
            goport_cell::shared::give_up();
            Stats::add_redo(|| format!("checker {me} has a panic"));
        }
        self.stop(&mut state);
    }

    fn run_jobs(&self, me: usize, check: Check) {
        begin_depth(DEPTH_OF_JOB);
        let more = 1..crate::fast_mode::store_workers();
        let mut more = with_checker_at(me, |checker| {
            checker.is_stopped = Some(OfThreads::clone(&self.stopped));
            let foreign = checker.foreign_nodes.get().cloned();
            if let Some(foreign) = &foreign {
                foreign.begin_pass(|file| self.position.get(file).copied().flatten().is_some());
            }
            self.lock().foreign = foreign;
            let more = more.map(|_| {
                let mut other = Box::new(checker.worker());
                other.is_stopped.clone_from(&checker.is_stopped);
                other
            });
            Others(more.collect())
        });
        while let Some(i) = self.next() {
            let file = self.files[i];
            with_checker_at(me, |checker| {
                checker.job_order.limits = JobLimits::of_program(self.checked_nodes);
                #[cfg(debug_assertions)]
                if let Some(mut job) = checker.ask_random(file, &self.files) {
                    self.add_errors_for_others(usize::MAX, job.public_errors());
                    let globals = job.diagnostics.get_global_diagnostics();
                    self.lock().globals.extend(globals);
                }
                checker.begin_file(file);
                checker.job_order.has_outputs = self.has_outputs(file);
                checker.early_signs = Some(OfThreads::clone(&self.early_signs));
                self.check_file(me, checker, i, check);
                checker.early_signs = None;
                checker.end_check();
            });
            self.check_declarations(file);
            self.emit_file(file);
            with_checker_at(me, |checker| {
                if checker.has_sign() {
                    checker.stop_workers("a sign in a declaration or an output");
                }
                checker.end_file();
                for other in &mut more.0 {
                    std::mem::swap(checker, other);
                }
            });
        }
        // Not after a stop: this checker can have ended its last check early, and
        // then it panics (`check_not_canceled`).
        if let Some(emit) = self.emit.as_ref().filter(|_| !self.is_stopped()) {
            emit.run_rest(me, |file| self.position[file.file_index()].is_some());
        }
        if self.is_stopped() {
            // `wait` and the workers without a file can still wait.
            self.stop(&mut self.lock());
        }
        self.run_early(me, check);
        with_checker_at(me, |checker| checker.is_stopped = None);
    }

    /// Checker `me` has no file any more. While others have one, it begins the
    /// checks that follow their signs.
    fn run_early(&self, me: usize, check: Check) {
        while let Some(file) = self.early_signs.next() {
            let i = self.position[file.file_index()].expect("a file of the pass");
            let found = with_checker_at(me, |checker| self.check_alone(me, checker, i, 0, check));
            let mut state = self.lock();
            match found {
                Ok(found) => {
                    state.early.insert(i, found);
                    self.done.notify_all();
                }
                Err(cause) => {
                    Stats::add_redo(|| format!("{}: {cause}", self.name(i)));
                    self.stop(&mut state);
                }
            }
        }
    }

    /// What `run_early` has found, or finds now, for file `i`. None when the job
    /// of the file has to check it alone.
    fn wait_for_early(&self, checker: &Checker, i: usize) -> Option<Result<Checked, &'static str>> {
        let order = &checker.job_order;
        let is_begun = order.has_told.get() && !order.has_outputs;
        if !is_begun || self.early_signs.take_back(self.files[i]) {
            return None;
        }
        let mut state = self.lock();
        loop {
            if self.is_stopped() {
                return Some(Err(ENDS_EARLY));
            }
            if let Some(found) = state.early.remove(&i) {
                return Some(Ok(found));
            }
            state = (self.done.wait(state)).unwrap_or_else(PoisonError::into_inner);
        }
    }

    // PERF (sched): the declaration diagnostics of a file that this checker
    // has checked, while others still check. `get_declaration_diagnostics`
    // finds them in the cache.
    fn check_declarations(&self, file: Node) {
        // The check of the file can have ended early. Then this checker does
        // not have its types.
        if self.declarations && !self.is_stopped() && !self.lock().has_errors {
            with_lookups(|| get_declaration_diagnostics_for_file(file));
        }
    }

    /// Prints the outputs of `file` in its job, after its check.
    fn emit_file(&self, file: Node) {
        if let Some(emit) = self.emit.as_ref().filter(|_| !self.is_stopped()) {
            // Then nothing is emitted (Go `HandleNoEmitOptions`).
            let skip = options().no_emit_on_error.is_true() && self.lock().has_errors;
            emit.run_in_job(file, skip);
        }
    }

    /// The job of a file does more than the check.
    fn works_after_check(&self) -> bool {
        self.declarations || self.emit.is_some()
    }

    /// `works_after_check` for `file`: a declaration file has no outputs.
    fn has_outputs(&self, file: Node) -> bool {
        self.works_after_check() && !source_file_info(file).is_declaration_file
    }

    /// The order of types is open in the values of `imports`. Do their checks
    /// answer it? Else a file that has these values has to find out itself if it
    /// shows, also when an import is not checked yet.
    fn know_order(&self, imports: &FxHashSet<Node>) -> bool {
        if imports.is_empty() {
            return true;
        }
        let state = self.lock();
        let is_known = |import| state.known_order.contains(&import);
        let mut imports = imports.iter();
        imports.all(|it| self.position[it.file_index()].is_none_or(is_known))
    }

    fn name(&self, i: usize) -> &'static str {
        source_file_file_name(self.files[i])
    }

    /// Checks file `i`.
    fn check_file(&self, me: usize, checker: &mut Checker, i: usize, check: Check) {
        let file = self.files[i];
        checker.forget_signs();
        let (diagnostics, lookups) = with_lookups(|| check(checker, file));
        checker.end_constraints();
        let fails = !diagnostics.is_empty();
        // PERF: most files with a chain that was cut have no error.
        if checker.has_passed_last_level() || fails && checker.job_order.has_cut_chain {
            checker.first_decides();
        }
        let firsts = checker.job_order.firsts.take();
        let loops = checker.take_loops();
        let has_limit = checker.limit_decides.take();
        if has_limit {
            let related = checker.related_in_job().into_iter();
            (self.lock().related).extend(related.map(|pair| (i, pair)));
        }
        let own_order_decides = checker.job_order.own_order_decides.take();
        let mut has_sign = checker.first_file_decides.take() || has_limit || own_order_decides;
        // The check can have begun again, and the other thread has worked for it.
        has_sign |= checker.job_order.has_told.get();
        let open_imports = checker.job_order.open_imports.take();
        let by_order = checker.job_order.is_open_by_order.take();
        let is_open = checker.has_open_order.take() || !self.know_order(&open_imports);
        // Two checks have only two of the answers then.
        has_sign |= checker.job_order.open_questions.take().len() > 1;
        let mut has_doubt = is_open && !has_sign;
        let has_private = checker.private_values() > 0;
        checker.tell_private_values();
        if prog().is_cancelled() {
            self.stop(&mut self.lock());
        }
        if self.is_stopped() {
            // The check of the file can have ended early.
            return;
        }
        let mut checked = Checked {
            diagnostics,
            own: checker.job.diagnostics.get_diagnostics_for_file(file),
            globals: checker.get_global_diagnostics(),
            hides_errors: checker.job.hides_errors,
            drops_other_errors: checker.job.drops_other_errors(),
            has_private_text: checker.job.has_private_text,
            has_silent_error: false,
            is_as_go: false,
            is_like_go: false,
            lookups,
        };
        let mut doubts = checker.job.doubts.take();
        // Also the errors of the start in this file.
        let found = checker.job.diagnostics.all().iter();
        let cycle_errors = found.filter(|error| CYCLE_CODES.contains(&error.code));
        let cycle_errors = cycle_errors
            .filter_map(|error| Some((i, self.place_of(error)?, error.code, error.pos)));
        let cycle_errors: Vec<_> = cycle_errors.collect();
        // The errors do not tell each cycle.
        let has_cycle = std::mem::take(&mut checker.cycle_decides)
            || cycle_errors.iter().any(|&(_, place, ..)| place == i);
        // Go keeps what a value inside of a cycle had when the cycle closed. No
        // error tells it when this job or another one makes the value again,
        // without the cycle.
        let mut order_shows = checker.job.has_silent_cycle()
            || has_cycle
                && (checker.job.has_inner_cycle
                    || !is_equal(&check_backwards(checker, file, check), &checked.diagnostics));
        // The cycle can begin at another place in Go then. When the jobs agree
        // about it, only a check as Go does it tells if that shows.
        let mut has_late_cycle = has_cycle && !order_shows && checker.job.has_late_nodes;
        if has_late_cycle && self.disagrees_with_others(i, &cycle_errors) {
            (has_late_cycle, order_shows) = (false, true);
        }
        let mut order_prints = false;
        if has_doubt {
            // The outputs are of the types of one order.
            has_doubt = self.emit.is_some();
            if !has_doubt {
                let other = check_in_other_order(checker, file, check);
                let is_same = |other: &Vec<_>| is_equal(other, &checked.diagnostics);
                order_prints = other.as_ref().is_some_and(|other| !is_same(other));
                has_doubt = order_prints || other.is_none();
            }
            has_sign = has_doubt;
        }
        has_sign |= has_late_cycle;
        if !checker.no_implicit_any {
            let is_shown = |error: &Diagnostic| !IMPLICIT_ANY_CODES.contains(&error.code);
            let count = checked.own.len();
            checked.diagnostics.retain(is_shown);
            checked.own.retain(is_shown);
            checked.has_silent_error = checked.own.len() < count;
        }
        let first = order_prints.then(|| checked.diagnostics.clone());
        let mut replaced = None;
        // Before the file counts as checked (`State::open`).
        if has_sign {
            self.add_errors_for_others(i, checker.job.public_errors());
        } else {
            self.add_errors_for_others(i, checker.job.shared_errors());
        }
        let mut cause = None;
        if has_sign {
            let is_limited = has_doubt && !by_order && !has_late_cycle;
            let most_types = match is_limited && !is_small_program() {
                true => MOST_TYPES,
                false => 0,
            };
            let early = self.wait_for_early(checker, i);
            let found =
                early.unwrap_or_else(|| self.check_alone(me, checker, i, most_types, check));
            match found {
                // Both answers are of some order. This one is the same in each run.
                Err(ENDS_EARLY) if is_limited && !self.is_stopped() => {
                    Stats::add_sign(|| format!("{} keeps an open order", self.name(i)));
                }
                Ok(found) if has_limit => {
                    let mut globals = checker.start_global_diagnostics();
                    globals.extend_from_slice(&checked.globals);
                    if !has_same(&globals, &found.globals) {
                        cause = Some("a limit decides about an error without a file");
                    }
                    self.lock().limits.push((i, found.diagnostics));
                }
                Ok(found) => {
                    // Not all errors: other jobs can have found some of the file.
                    order_shows |=
                        has_late_cycle && !found.cycle_errors().eq(checked.cycle_errors());
                    if !found.is_like_go {
                        if checked
                            .own
                            .iter()
                            .any(|error| !has_error(&found.own, error))
                        {
                            self.early_signs.doubt(Doubt::Probably);
                        }
                        replaced = Some(std::mem::take(&mut checked.own));
                    }
                    checked = found;
                }
                Err(why) => cause = Some(why),
            }
        }
        #[cfg(debug_assertions)]
        self.recheck(checker, cause.is_some());
        // When both orders print the same, a value can still be another one.
        let is_known = first.is_some_and(|first| is_equal(&first, &checked.diagnostics));
        // The later work of the file is for the checker that has its types.
        set_checker_of(file, me);
        let mut state = self.lock();
        state.has_errors |= !checked.diagnostics.is_empty();
        if has_cycle || has_private {
            state.cycles.push(i);
        }
        if order_shows {
            state.order_shows.push(i);
        }
        // The files with a cycle are checked again then (`files_with_cycles`). A file
        // without one that finds the error of a cycle in another file says nothing:
        // most times that file has the error, too.
        if order_shows || has_cycle && cycle_errors.iter().any(|&(_, place, ..)| place != i) {
            self.early_signs.doubt(Doubt::Perhaps);
        }
        state.cycle_errors.extend(cycle_errors);
        let functions = std::mem::take(&mut checker.job.asked_returns).into_iter();
        (state.asked_returns).extend(functions.map(|function| (i, function)));
        if is_known {
            state.known_order.insert(i);
        }
        state.doubts.append(&mut doubts);
        state.replaced.extend(replaced.map(|own| (i, own)));
        state.results[i] = Some(checked);
        state.queue.done(i);
        state.open -= 1;
        if !firsts.is_empty() {
            state.firsts.push((i, firsts));
        }
        if !loops.files.is_empty() {
            state.loops.insert(i, loops);
        }
        if state.open > 0 && self.has_too_many_cycles(&mut state) {
            cause = Some(TOO_MUCH);
        }
        if let Some(cause) = cause {
            Stats::add_redo(|| format!("{}: {cause}", self.name(i)));
            self.stop(&mut state);
        } else if state.open == 0 {
            self.done.notify_all();
            self.early_signs.end();
        }
    }

    /// The file of `error`. A global diagnostic has none, and a file that is not
    /// checked does not count.
    fn place_of(&self, error: &Diagnostic) -> Option<usize> {
        let file = error.file.is_some().then(|| error.file.file_index());
        file.and_then(|file| self.position[file])
    }

    /// The job of file `i` has found `errors`, and the ones in other files are
    /// for these. True for each that belongs to a public fact.
    fn add_errors_for_others<'a>(
        &self,
        i: usize,
        errors: impl Iterator<Item = (&'a Diagnostic, bool)>,
    ) {
        let errors = errors.filter_map(|(error, is_public)| {
            let file = self.place_of(error).filter(|&file| file != i)?;
            let error = error.clone();
            Some(LaterError {
                job: i,
                file,
                is_public,
                error,
            })
        });
        let errors: Vec<_> = errors.collect();
        if !errors.is_empty() {
            let mut state = self.lock();
            state.has_errors = true;
            state.later_errors.extend(errors);
        }
    }

    /// Checks file `i` after the files before it in its line, with a new checker
    /// that does what Go does. `most_types`: the check ends when it has made so
    /// many, and this is not 0. An error says why there is no answer.
    fn check_alone(
        &self,
        me: usize,
        checker: &mut Checker,
        i: usize,
        most_types: u32,
        check: Check,
    ) -> Result<Checked, &'static str> {
        if self.budget.is_over() {
            return Err(TOO_MUCH);
        }
        let file = self.files[i];
        let (line, is_like_go) = files_to_check_before(file);
        let mut alone = Box::new(new_checker(me, file, &self.budget));
        let is_stopped = if most_types == 0 {
            OfThreads::clone(&self.stopped)
        } else {
            OfThreads::new(AtomicBool::new(false))
        };
        alone.is_stopped = Some(OfThreads::clone(&is_stopped));
        alone.job_order.most_types = most_types;
        let has_ended =
            || self.is_stopped() || is_stopped.load(Ordering::Relaxed) || self.budget.is_over();
        let found = run_to_end(|| {
            for &file in &line {
                check(&mut alone, file);
                // Then the checker can check nothing more.
                if has_ended() {
                    return None;
                }
            }
            Some(AsGo::new(&mut alone, file, check))
        });
        let found = found.flatten();
        // The start of `alone`, which shares nothing, has ended this for the
        // thread.
        goport_cell::writers::begin();
        if self.budget.is_over() {
            return Err(TOO_MUCH);
        }
        let found = found.filter(|_| !has_ended()).ok_or(ENDS_EARLY)?;
        Stats::add_sign(|| {
            let work = alone.all_work();
            format!("{}, after {} files, work {work}", self.name(i), line.len())
        });
        self.add_errors_for_others(i, found.others.iter().map(|error| (error, false)));
        if self.has_outputs(file) {
            checker.job.outputs().others.0.push(alone);
        }
        Ok(Checked {
            is_like_go,
            ..found.checked
        })
    }

    /// True when a checker of Go checks file `a` before `b`.
    fn goes_before(&self, a: usize, b: usize) -> bool {
        goes_before(self.files[a], self.files[b])
    }

    /// The files whose errors depend on the order of the files, because of a
    /// cycle: all that have one, and the ones with an error that they do not see
    /// or that another file with a cycle sees, or a file before them in Go: it
    /// enters the cycle first. A cycle through two files can start in each of them,
    /// and all jobs can agree on a start that is not the one of Go.
    ///
    /// Not every order of the jobs shows a cycle: the values can go out before
    /// somebody enters it in another way. So a part of the program that has
    /// nothing to do with this one must not get another answer from it.
    ///
    /// While jobs run these are the ones that are sure: later ones only add to
    /// them.
    fn files_with_cycles(&self, state: &State) -> Vec<usize> {
        let errors = &state.cycle_errors;
        let own = errors.iter().filter(|(job, file, ..)| job == file);
        let in_cycle: FxHashSet<usize> = own.map(|&(job, ..)| job).collect();
        let shared = errors.iter().filter_map(|&(job, file, code, pos)| {
            let is_shared = job != file && (in_cycle.contains(&job) || self.goes_before(job, file));
            let is_checked = || state.open == 0 || state.results[file].is_some();
            let is_lost = || !errors.contains(&(file, file, code, pos)) && is_checked();
            (is_shared || is_lost()).then_some(file)
        });
        let mut files: Vec<usize> = shared.collect();
        files.extend_from_slice(&state.order_shows);
        if files.is_empty() {
            return files;
        }
        let parts = self.parts.get_or_init(|| self.find_parts());
        let with_cycle: FxHashSet<usize> = files.iter().map(|&file| parts[file]).collect();
        let cycles = state.cycles.iter().copied();
        files.extend(cycles.filter(|&file| with_cycle.contains(&parts[file])));
        files
    }

    /// The files that have asked for the return type of a function outside of the
    /// circle that others have found in it, and these. In Go one checker keeps the
    /// `any` of the circle also for a later file (`Checker::wait_for_context`: here
    /// each job makes the type itself).
    fn files_after_circle(&self, state: &State) -> Vec<(usize, usize)> {
        let errors = &state.cycle_errors;
        if errors.is_empty() {
            return Vec::new();
        }
        let mut files = Vec::new();
        for &(job, function) in &state.asked_returns {
            let name = get_name_of_declaration(function);
            let place = if name.is_some() { name } else { function };
            let error = new_diagnostic_for_node(place, diag::X_0_expected, Vec::new());
            let Some(file) = self.place_of(&error) else {
                continue;
            };
            let found = errors.iter().filter(|it| (it.1, it.3) == (file, error.pos));
            let found: Vec<usize> = found.map(|it| it.0).collect();
            if !found.contains(&job) {
                let first = found.into_iter().filter(|&it| self.goes_before(it, job));
                files.extend(first.map(|first| (job, first)));
            }
        }
        files
    }

    /// The job of file `i` has found these `errors` of cycles
    /// (`State::cycle_errors`). True when one is in another file, or when others
    /// have found one in `i` that is not there: so the jobs did not enter the
    /// cycles at the same places.
    fn disagrees_with_others(&self, i: usize, errors: &[(usize, usize, i32, i32)]) -> bool {
        let state = self.lock();
        let mut others = state.cycle_errors.iter().filter(|error| error.1 == i);
        errors.iter().any(|error| error.1 != i)
            || others.any(|&(_, file, code, pos)| !errors.contains(&(i, file, code, pos)))
    }

    /// PERF: true when the files with cycles until now are too many for
    /// `check_in_lines`. Then the pass has no result, so its other jobs are in
    /// vain. In jest the last one takes a second.
    fn has_too_many_cycles(&self, state: &mut State) -> bool {
        if state.order_shows.is_empty() && state.cycle_errors.is_empty() {
            return false;
        }
        let count = state.order_shows.len() + state.cycle_errors.len() + state.cycles.len();
        if count < state.next_look {
            return false;
        }
        state.next_look = count + count / 4 + 1;
        self.is_too_much(&self.files_with_cycles(state))
    }

    /// Have the lines of `files`, up to the last of these, too many nodes
    /// (`MOST_NODES_AGAIN`)?
    fn is_too_much<'a>(&self, files: impl IntoIterator<Item = &'a usize>) -> bool {
        let mut ends: FxHashMap<usize, usize> = FxHashMap::default();
        for &i in files {
            let (line, at) = place_in_line(self.files[i]);
            let end = ends.entry(line).or_default();
            *end = at.max(*end);
        }
        let checked = self.files.iter().filter(|file| {
            self.position[file.file_index()].is_some() && {
                let (line, at) = place_in_line(**file);
                ends.get(&line).is_some_and(|&end| at <= end)
            }
        });
        self.are_too_many(checked.map(|&file| nodes_of(file)).sum())
    }

    fn are_too_many(&self, nodes: u64) -> bool {
        nodes > MOST_NODES_AGAIN && nodes * 3 > self.checked_nodes
    }

    /// The part of the program of each file. Imports connect the files of a part.
    /// The ones that are no modules see each other without an import.
    fn find_parts(&self) -> Vec<usize> {
        let tables = held_tables(prog());
        let order = &tables.source_files;
        let mut parts: Vec<usize> = (0..order.len()).collect();
        let first = |parts: &mut [usize], mut file: usize| {
            while parts[file] != file {
                parts[file] = parts[parts[file]];
                file = parts[file];
            }
            file
        };
        let mut script = None;
        for (at, &file) in order.iter().enumerate() {
            let imports = self.imports.of(at).iter().map(|&import| import as usize);
            let is_script = self.position[file.file_index()].is_some()
                && !is_external_or_common_js_module(file);
            let other = is_script.then(|| *script.get_or_insert(at));
            for other in imports.chain(other) {
                let (a, b) = (first(&mut parts, at), first(&mut parts, other));
                parts[a.max(b)] = a.min(b);
            }
        }
        let mut of_files = vec![0; self.files.len()];
        for (at, file) in order.iter().enumerate() {
            if let Some(i) = self.position[file.file_index()] {
                of_files[i] = first(&mut parts, at);
            }
        }
        of_files
    }

    /// The questions for `ask_who_is_first` about the loops of a file: who has walked
    /// them first? Nobody needs the answer when all have found the same there, and the
    /// file has no error.
    fn who_is_first_in_loops(
        &self,
        loops: &BTreeMap<usize, Loops>,
        results: &[Checked],
    ) -> Vec<(usize, Firsts)> {
        let mut walked = BTreeMap::<usize, Vec<usize>>::new();
        for (&i, found) in loops {
            let files = found.files.iter();
            let files = files.filter_map(|file| self.position[file.file_index()]);
            for file in files.filter(|&file| file != i) {
                walked.entry(file).or_default().push(i);
            }
        }
        let mut firsts = Vec::new();
        for (file, others) in walked {
            let own = loops.get(&file).map(|own| &own.values);
            let is_other = |(code, value): (&u64, &u32)| {
                own.is_some_and(|own| own.get(code).is_some_and(|own| own != value))
            };
            let has_other = |i: &usize| loops[i].values.iter().any(is_other);
            if !results[file].own.is_empty() || others.iter().any(has_other) {
                let question = FxBuildHasher.hash_one((file, "loops"));
                for i in others.into_iter().chain([file]) {
                    firsts.push((i, Firsts::from_iter([(question, First::new(i))])));
                }
            }
        }
        firsts
    }

    /// The files for which another file of their checker has asked a question
    /// first, and got another answer (`Checker::note_first`), each with the files
    /// that have asked before it. None when a file that has not asked can have a
    /// wrong one.
    ///
    /// The checkers are the ones that Go has without `--checkers`. In the lines of
    /// `line_before` another file is the first one: Angular has errors there that
    /// Go has only with 32 checkers or more. But when each file is alone in its
    /// line, its own answer is one that Go has, too, and it is right even when a
    /// job does not know that it asks.
    fn ask_who_is_first(
        &self,
        firsts: &[(usize, Firsts)],
        results: &[Checked],
    ) -> Option<FilesBefore> {
        let mut questions: FxHashMap<u64, Vec<(usize, First)>> = FxHashMap::default();
        for (file, firsts) in firsts {
            for (&question, &answer) in firsts {
                questions.entry(question).or_default().push((*file, answer));
            }
        }
        let is_small = is_in_line_of_go();
        let place = if is_small { place_in_line } else { place_in_go };
        let place = |it: &(usize, First)| place(self.files[it.0]);
        let (mut late, mut before) = (BTreeSet::new(), FilesBefore::new());
        for mut asked in questions.into_values() {
            if asked.iter().all(|it| it.1.answer == asked[0].1.answer) {
                continue;
            }
            if asked.iter().any(|it| it.1.is_public) {
                return None;
            }
            asked.sort_unstable_by_key(place);
            for asked in asked.chunk_by(|a, b| place(a).0 == place(b).0) {
                let (first, answer) = (asked[0].0, asked[0].1.answer);
                for &(file, own) in &asked[1..] {
                    before.entry(file).or_default().insert(first);
                    // A check alone has other files before it.
                    let has_others = results[file].is_as_go && !is_small;
                    if own.is_needed && (own.answer != answer || has_others) {
                        late.insert(file);
                    }
                }
            }
        }
        before.retain(|file, _| late.contains(file));
        Some(before)
    }

    /// The results of `files` after the files before them in their lines, and of the
    /// ones in `before` after the files that decide. One checker has all of these
    /// that one checker of Go has.
    fn check_in_lines(
        &self,
        files: &BTreeSet<usize>,
        before: &FilesBefore,
        check: Check,
    ) -> Option<Vec<(usize, AsGo)>> {
        #[derive(Default)]
        struct Job {
            /// All files by their place in the program.
            files: BTreeMap<usize, Node>,
            /// `files` that are positions in `Pass::files`.
            wanted: BTreeMap<usize, usize>,
            /// The last file of each line that it needs.
            lines: BTreeMap<usize, (usize, Node)>,
        }
        let mut jobs: BTreeMap<(usize, Option<usize>), Job> = BTreeMap::new();
        let places = files.iter().chain(before.keys());
        for &i in places {
            let file = self.files[i];
            let ((checker, at), line) = (place_in_go(file), place_in_line(file).0);
            let first = before.get(&i);
            let job = jobs.entry((checker, first.is_none().then_some(line)));
            let job = job.or_default();
            job.wanted.insert(at, i);
            job.files.insert(at, file);
            for &first in first.into_iter().flatten() {
                let first = self.files[first];
                job.files.insert(place_in_go(first).1, first);
            }
            if files.contains(&i) {
                let last = job.lines.entry(line).or_insert((at, file));
                if last.0 < at {
                    *last = (at, file);
                }
            }
        }
        if jobs.is_empty() {
            return Some(Vec::new());
        }
        let jobs: Vec<Job> = jobs.into_values().collect();
        let lists = jobs.iter().map(|job| {
            let mut files = job.files.clone();
            for &(_, last) in job.lines.values() {
                let line = line_before(last).into_iter();
                files.extend(line.map(|file| (place_in_go(file).1, file)));
            }
            let wanted = job.wanted.values().map(|&i| self.files[i]).collect();
            (files.into_values().collect(), wanted)
        });
        let lists: Vec<(Vec<Node>, Vec<Node>)> = lists.collect();
        let nodes = lists.iter().flat_map(|(files, _)| files);
        if self.are_too_many(nodes.map(|&file| nodes_of(file)).sum()) {
            return None;
        }
        let wanted = jobs.into_iter().flat_map(|job| job.wanted.into_values());
        let files: Vec<usize> = wanted.collect();
        Stats::add_sign(|| format!("{} files after the check", files.len()));
        let results = self.check_lines(lists, check)?;
        // A check that has ended early has fewer.
        (results.len() == files.len()).then(|| files.into_iter().zip(results).collect())
    }

    /// A new checker for each line checks its files. The results of the ones
    /// that are wanted, or None when that costs too much. The checker also makes
    /// what the jobs of these have made after their check.
    fn check_lines(&self, lines: Vec<(Vec<Node>, Vec<Node>)>, check: Check) -> Option<Vec<AsGo>> {
        let workers = checker_count();
        let has_errors = OfThreads::new(AtomicBool::new(self.has_other_errors(&lines)));
        let jobs = lines.into_iter().enumerate().map(|(at, (line, wanted))| {
            let me = at % workers;
            let budget = OfThreads::clone(&self.budget);
            let is_stopped = OfThreads::clone(&self.stopped);
            let has_errors = OfThreads::clone(&has_errors);
            let (declarations, emit) = (self.declarations, self.emit.clone());
            send_thread_job(me, move || {
                let last = *line.last().expect("not empty");
                let mut checker = new_checker(me, last, &budget);
                checker.is_stopped = Some(OfThreads::clone(&is_stopped));
                // Then the checker can check nothing more.
                let has_ended = || is_stopped.load(Ordering::Relaxed) || budget.is_over();
                let results = run_to_end(|| {
                    let files = line.into_iter().take_while(|_| !has_ended());
                    let results = files.filter_map(|file| {
                        if wanted.contains(&file) {
                            return Some(AsGo::new(&mut checker, file, check));
                        }
                        check(&mut checker, file);
                        None
                    });
                    results.collect::<Vec<_>>()
                });
                checker.is_stopped = None;
                let mut found = results.iter().flatten();
                if found.any(|it| !it.checked.diagnostics.is_empty()) {
                    has_errors.store(true, Ordering::Relaxed);
                }
                as_worker(&mut checker, || {
                    let goes_on = |_: &Node| results.is_some() && !has_ended();
                    for file in wanted.into_iter().take_while(goes_on) {
                        set_checker_of(file, me);
                        // Go makes neither of them then. It can even stop with a
                        // panic there.
                        let has_errors = has_errors.load(Ordering::Relaxed);
                        if declarations && !has_errors {
                            with_declaration_diagnostic_cache(|cache| cache.remove(&file));
                            with_lookups(|| get_declaration_diagnostics_for_file(file));
                        }
                        let skips = has_errors && options().no_emit_on_error.is_true();
                        if let Some(emit) = emit.as_ref().filter(|_| !skips) {
                            emit.run_again(file);
                        }
                    }
                });
                // The start of `checker`, which shares nothing, has ended this
                // for the thread.
                goport_cell::writers::begin();
                results.unwrap_or_default()
            })
        });
        let results = wait_jobs(jobs.collect()).into_iter().flatten().collect();
        (!self.budget.is_over()).then_some(results)
    }

    /// Is there an error in a file that `lines` do not check again?
    fn has_other_errors(&self, lines: &[(Vec<Node>, Vec<Node>)]) -> bool {
        let again: FxHashSet<Node> = lines.iter().flat_map(|(_, it)| it).copied().collect();
        let state = self.lock();
        let has_error = |checked: &Checked| !checked.diagnostics.is_empty();
        let mut results = self.files.iter().zip(&state.results);
        results.any(|(file, it)| !again.contains(file) && it.as_ref().is_some_and(has_error))
    }

    /// Tests the facts of the checkers after the last file, or when the pass
    /// ends without a result (`Checker::recheck_facts`).
    #[cfg(debug_assertions)]
    fn recheck(&self, checker: &mut Checker, ends: bool) {
        let state = self.lock();
        if ends {
            // Nobody starts another file.
            self.stopped.store(true, Ordering::Relaxed);
        }
        let waiting = state.queue.len();
        let is_last = state.open == waiting + 1 && (waiting == 0 || self.is_stopped());
        drop(state);
        checker.recheck_facts(is_last);
    }

    fn stop(&self, state: &mut State) {
        self.stopped.store(true, Ordering::Relaxed);
        state.has_errors = true;
        self.done.notify_all();
        self.early_signs.end();
        if let Some(emit) = &self.emit {
            emit.fail();
        }
    }

    /// Waits until the pass can be without a result, and enough threads have no
    /// file for the check of the whole program (`second_check`). False when the
    /// last job has ended before.
    pub(super) fn wait_for_doubt(&self) -> bool {
        let count = with_tables(|tables| tables.go_split.checker_count());
        crate::fast_mode::has_one_program() && self.early_signs.wait_for_doubt(count)
    }

    /// Waits for the check. The diagnostics of each file, or None when they
    /// can depend on the order of the files, or when the program is cancelled.
    pub(super) fn wait(&self, check: Check) -> Option<Vec<Vec<Diagnostic>>> {
        let mut state = self.lock();
        while state.open > 0 && !self.is_stopped() {
            state = self
                .done
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if let Some(panic) = state.panic.take() {
            drop(state);
            super::resume_work_group_panic(panic);
        }
        if self.works_after_check() && !self.is_stopped() {
            // The last files can still find errors for others, and a limit can
            // decide there, too.
            drop(state);
            for_each_checker_parallel(|_, _| ());
            state = self.lock();
        }
        let results = self.results(state, check);
        Stats::print();
        results
    }

    /// The diagnostics of each file after the last job, or None.
    fn results(
        &self,
        mut state: std::sync::MutexGuard<'_, State>,
        check: Check,
    ) -> Option<Vec<Vec<Diagnostic>>> {
        let is_good = !self.is_stopped();
        #[cfg(feature = "stress")]
        let is_good = is_good && !crate::fast_mode::store_checks_again();
        if !is_good || (self.emit.as_ref()).is_some_and(|emit| !emit.wait()) {
            return None;
        }
        let results = state.results.iter_mut();
        let mut results: Vec<_> = results.map(|r| r.take().unwrap_or_default()).collect();
        let mut errors = std::mem::take(&mut state.later_errors);
        let foreign = state.foreign.take();
        let others = foreign.iter().flat_map(|foreign| foreign.errors());
        errors.extend(others.filter_map(|error| {
            let file = self.place_of(&error)?;
            Some(LaterError {
                job: file,
                file,
                is_public: true,
                error,
            })
        }));
        let loops = self.who_is_first_in_loops(&state.loops, &results);
        state.firsts.extend(loops);
        let Some(mut before) = self.ask_who_is_first(&state.firsts, &results) else {
            Stats::add_redo(|| "the first of two files answers a question for both".to_owned());
            return None;
        };
        // A check alone needs its line. In a small program all have theirs.
        let needs_line = |i: &usize| is_in_line_of_go() || results[*i].is_as_go;
        let mut again: BTreeSet<usize> = before.keys().copied().filter(needs_line).collect();
        if is_in_line_of_go() {
            before.clear();
        }
        let limits = std::mem::take(&mut state.limits);
        let related = std::mem::take(&mut state.related);
        // In Go another file comes first and finds an error in this one. When
        // the values of this one depend on the order, its own errors can be
        // others then: where a circle begins decides which one it is.
        let is_after_other = |e: &LaterError| {
            !e.is_public
                && self.goes_before(e.job, e.file)
                && state.cycles.contains(&e.file)
                && !results[e.file].own.iter().any(|own| is_same(own, &e.error))
        };
        let after_others = errors.iter().filter(|error| is_after_other(error));
        let after_others: Vec<_> = after_others.map(|e| (e.file, e.job)).collect();
        (state.order_shows).extend(after_others.iter().map(|&(file, _)| file));
        // These are all files that can enter a cycle before another one does.
        for file in self.files_with_cycles(&state) {
            before.entry(file).or_default();
        }
        let after_others = after_others.into_iter();
        for (file, job) in after_others.chain(self.files_after_circle(&state)) {
            before.entry(file).or_default().insert(job);
        }
        // In Go the check of the file can lose the error, too. Also when the job
        // has it: it can come from a check that the job does only because another
        // one has the value (the parameters of a function expression).
        let hidden = |e: &&LaterError| e.is_public && results[e.file].hides_errors;
        again.extend(errors.iter().filter(hidden).map(|error| error.file));
        again.extend((0..results.len()).filter(|&i| results[i].drops_other_errors));
        let doubts = std::mem::take(&mut state.doubts);
        for doubt in &doubts {
            if let &FileDoubt::Dropped(file, reader) = doubt
                && reader.is_some()
                && let Some(i) = self.is_open(doubt, &results)
                && let Some(reader) = self.position[reader.file_index()].filter(|_| reader != file)
            {
                before.entry(i).or_default().insert(reader);
            }
        }
        let open = |doubt: &FileDoubt| self.is_open(doubt, &results);
        // The check of a file as Go has no doubt.
        let is_new = |&i: &usize| !results[i].is_as_go;
        again.extend(doubts.iter().filter_map(open).filter(is_new));
        let repeats = foreign.iter();
        let repeats = repeats.flat_map(|f| self.files_with_repeats(f, &results, &errors));
        again.extend(repeats.filter(is_new));
        let is_in_text = |e: &&LaterError| {
            !e.is_public
                && results[e.job].has_private_text
                && !results[e.file].own.iter().any(|own| is_same(own, &e.error))
        };
        again.extend(errors.iter().filter(is_in_text).map(|error| error.file));
        // A check alone has found an error in a later file. In Go a file before
        // both can have asked for the fact first, in another way. Then one checker
        // checks all of them.
        for error in errors.iter().filter(|error| !error.is_public) {
            let (job, file) = (error.job, error.file);
            let mut own = results[file].own.iter();
            if results[job].is_as_go
                && comes_before(self.files[job], self.files[file])
                && !own.any(|own| is_same(own, &error.error))
            {
                let count = again.len();
                let comes_before = |i: usize| comes_before(self.files[i], self.files[job]);
                let is_before = |&i: &usize| results[i].is_as_go && comes_before(i);
                again.extend((0..results.len()).filter(is_before));
                if again.len() > count {
                    again.extend([job, file]);
                }
            }
        }
        let mut replaced = std::mem::take(&mut state.replaced);
        drop(state);
        let Some(found) = self.check_in_lines(&again, &before, check) else {
            Stats::add_redo(|| TOO_MUCH.to_string());
            return None;
        };
        for (
            file,
            AsGo {
                mut checked,
                others,
            },
        ) in found
        {
            checked.is_like_go = is_in_line_of_go() || before.contains_key(&file);
            if !checked.is_like_go {
                let own = std::mem::take(&mut results[file].own);
                replaced.entry(file).or_insert(own);
            }
            results[file] = checked;
            errors.retain(|error| error.job != file || error.is_public);
            errors.extend(others.into_iter().filter_map(|error| {
                Some(LaterError {
                    job: file,
                    file: self.place_of(&error)?,
                    is_public: false,
                    error,
                })
            }));
        }
        // A check without all files that Go has before says only if the order shows.
        let changed = replaced.iter().find(|&(&file, own)| {
            let result = &results[file];
            let mut own = own.clone();
            let public = errors.iter().filter(|e| e.file == file && e.is_public);
            own.extend(public.map(|e| e.error.clone()));
            result.is_as_go && !result.is_like_go && !has_same(&own, &result.own)
        });
        if let Some((&i, _)) = changed {
            Stats::add_redo(|| format!("{}: {ORDER_SHOWS}", self.name(i)));
            return None;
        }
        if options().no_emit_on_error.is_true() {
            // The emit asks for the errors again, when all files are checked.
            let is_new = |e: &&LaterError| {
                let mut own = results[e.file].own.iter();
                !e.is_public
                    && self.goes_before(e.file, e.job)
                    && !own.any(|own| is_same(own, &e.error))
            };
            let changed = errors.iter().find(is_new).map(|error| error.file);
            // The jobs have made outputs, or not, for another result.
            let changed = changed.or_else(|| results.iter().position(|r| r.is_as_go));
            if let Some(i) = changed {
                Stats::add_redo(|| format!("{}: errors that come later", self.name(i)));
                return None;
            }
        }
        // A second check has the errors and the uses of all files before it in its
        // line. More of them give an answer that Go has with no number of checkers.
        errors.retain(|error| {
            !results[error.file].is_as_go
                && (error.is_public || self.goes_before(error.job, error.file))
        });
        let mut used = Vec::new();
        for (user, member) in foreign.iter().flat_map(|foreign| foreign.hidden_uses()) {
            let error = unused_member_error(member);
            if let (Some(user), Some(file)) = (self.position[user], self.place_of(&error))
                && !results[file].is_as_go
                && self.goes_before(user, file)
            {
                used.push((file, error));
            }
        }
        self.change_errors(&mut results, errors, &used, check);
        let is_same =
            |(i, found): &&(usize, Vec<Diagnostic>)| is_equal(found, &results[*i].diagnostics);
        let limited = limits.iter().find(|found| !is_same(found));
        let limited = limited
            .map(|&(i, _)| i)
            .or_else(|| find_other_answer(related));
        if let Some(i) = limited {
            Stats::add_redo(|| format!("{}: a limit decides", self.name(i)));
            return None;
        }
        results.iter().for_each(|r| use_lookups(&r.lookups));
        self.keep_first_globals(&mut results);
        let globals = results.iter_mut();
        let globals = globals.flat_map(|r| std::mem::take(&mut r.globals));
        self.lock().globals = globals.collect();
        Some(results.into_iter().map(|r| r.diagnostics).collect())
    }

    /// The files with an error of `Checker::leave_repeated_export` that they do not
    /// have. They have it in Go when a file before them has asked for the exports of
    /// another module.
    fn files_with_repeats(
        &self,
        foreign: &ForeignNodes,
        results: &[Checked],
        errors: &[LaterError],
    ) -> Vec<usize> {
        let repeats = foreign.repeated_exports();
        let Some(code) = repeats.first().map(|error| error.code) else {
            return Vec::new();
        };
        let public = errors.iter().filter(|error| error.is_public);
        let public = public.map(|error| &error.error);
        let known = public.chain(results.iter().flat_map(|result| &result.own));
        let place = |error: &Diagnostic| (error.file, error.pos, error.message_args.clone());
        let known = known.filter(|error| error.code == code);
        let known: FxHashSet<_> = known.map(place).collect();
        let mut others = repeats;
        others.retain(|error| !known.contains(&place(error)));
        others.iter().filter_map(|e| self.place_of(e)).collect()
    }

    /// The file that must be checked again because of `doubt`.
    fn is_open(&self, doubt: &FileDoubt, results: &[Checked]) -> Option<usize> {
        let file = match doubt {
            &FileDoubt::Text(file) | &FileDoubt::Dropped(file, _) => file,
            FileDoubt::Error(error) => error.file(),
            &FileDoubt::Use(declaration) => get_source_file_of_node(declaration),
        };
        let file = self.position[file.is_some().then(|| file.file_index())?]?;
        let mut own = results[file].own.iter();
        let is_open = match doubt {
            FileDoubt::Text(_) => true,
            FileDoubt::Error(error) => !own.any(|own| is_same(own, error)),
            &FileDoubt::Dropped(file, reader) => {
                reader.is_nil() || reader == file || goes_before(reader, file)
            }
            FileDoubt::Use(declaration) => {
                own.any(|own| own.reports_unnecessary() && own.loc().overlaps(declaration.loc()))
            }
        };
        is_open.then_some(file)
    }

    /// An error without a file belongs to the first file of a checker of Go whose
    /// check finds it. The build info names this file.
    fn keep_first_globals(&self, results: &mut [Checked]) {
        let place = |&i: &usize| place_in_go(self.files[i]);
        let mut files: Vec<usize> = (0..results.len()).collect();
        files.retain(|&i| !results[i].globals.is_empty());
        files.sort_unstable_by_key(place);
        for files in files.chunk_by(|a, b| place(a).0 == place(b).0) {
            let mut found = DiagnosticsCollection::default();
            for &i in files {
                let Checked {
                    diagnostics,
                    globals,
                    ..
                } = &mut results[i];
                diagnostics.retain(|d| !d.file.is_nil() || found.position(d).is_none());
                for error in globals {
                    found.add(error.clone());
                }
            }
        }
    }

    /// Adds `errors` to the results of their files, without the ones that the
    /// job of the file has found, too, and takes `used` away. A comment can turn
    /// an error off, so the diagnostics of the file are made again.
    fn change_errors(
        &self,
        results: &mut [Checked],
        errors: Vec<LaterError>,
        used: &[(usize, Diagnostic)],
        check: Check,
    ) {
        let mut files: BTreeMap<usize, Vec<LaterError>> = BTreeMap::new();
        for &(file, _) in used {
            files.entry(file).or_default();
        }
        for error in errors {
            files.entry(error.file).or_default().push(error);
        }
        for i in (0..results.len()).filter(|&i| results[i].has_silent_error) {
            files.entry(i).or_default();
        }
        for (i, mut errors) in files {
            let mut own = std::mem::take(&mut results[i].own);
            let count = own.len();
            own.retain(|error| {
                let is_used =
                    |(file, other): &(usize, Diagnostic)| *file == i && is_same(other, error);
                !used.iter().any(is_used)
            });
            let mut is_changed = own.len() < count;
            let mut all = DiagnosticsCollection::with(own);
            let own = all.count;
            stable_sort_by(&mut errors, |a, b| {
                (!a.is_public, a.job).cmp(&(!b.is_public, b.job))
            });
            for LaterError {
                error, is_public, ..
            } in errors
            {
                if is_public || !all.all().iter().any(|own| is_same(own, &error)) {
                    all.add(error);
                }
            }
            is_changed |= all.count > own;
            if !is_changed {
                continue;
            }
            let file = self.files[i];
            let globals = std::mem::take(&mut results[i].diagnostics).into_iter();
            let mut diagnostics = with_type_checker_for_file(file, move |checker| {
                checker.begin_checked_file(file, all);
                let diagnostics = check(checker, file);
                checker.end_file();
                diagnostics
            });
            diagnostics.extend(globals.filter(|d| d.file.is_nil()));
            results[i].diagnostics = diagnostics;
        }
    }

    /// The errors without a file that the check found. Call it after `wait`.
    pub(super) fn globals(&self) -> Vec<Diagnostic> {
        self.lock().globals.clone()
    }
}
