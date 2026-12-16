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
//! (`Pass::check_alone`):
//! - When the order of types decides (`Checker::first_file_decides`), its answer
//!   is the result. If an import decides there, one checker of Go has both
//!   files and checks the import first. So does the next new checker. What it
//!   says depends only on the file and its imports, so it is the same in each
//!   run.
//! - Near a limit (`Checker::limit_decides`) Go mostly has more than one
//!   answer. When the new checker finds other errors, the pass gives no result.
//!
//! # A cycle
//!
//! A value that needs itself gets another type or an error where the check
//! enters the cycle. So a job with a cycle checks its file again from the last
//! statement to the first (`check_backwards`). When it finds other errors, or
//! one of a cycle in a file that has not found it itself, the order decides.
//! Then all files with a cycle are checked again (`Pass::check_again`): each
//! checker of Go is one line of these files, in the order of the program. It
//! also makes the outputs of these files, when all are checked. A
//! cycle can also be the same in each order, or have no sign, as a question about
//! members that are in work. A later file of the line finds what it has left. So
//! each file is in the line that keeps a value for its own job only
//! (`Checker::private_values`). The values of all others are the same in each
//! order.
//!
//! # No result
//!
//! Then the caller checks the program again with Go's split
//! (`PendingCheckerGroup::wait`):
//! - the error of a limit shows, or too many files have a sign: in Go a checker
//!   that knows more reaches a limit later (`Checker::reach_limit`). Then all
//!   workers end at their next statement (`Checker::is_stopped`);
//! - an output of a file with a sign or a cycle is not the same in each order
//!   (`file_jobs::answer_in_job`);
//! - with `noEmitOnError`, an error is not in each order;
//! - a worker has a panic. The second check has it too, or the first one came
//!   from the types of two workers that do not fit together.
//!
//! # Errors in other files
//!
//! A job can find errors in other files. After the last job they go to the
//! results of their files (`Pass::change_errors`). A private member of a class
//! that only another file uses is unused in Go, but not when the same checker
//! checks that file first (`ForeignNodes::hidden_uses`).

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Condvar;

use super::file_jobs::{FileJobs, as_worker, set_checker_of};
use super::file_queue::FileQueue;
use super::*;
use crate::checker::file_job::{CYCLE_CODES, ForeignNodes, IMPLICIT_ANY_CODES, Others};
use crate::checker::frames::JobEnds;
use crate::checker::store_stats::Stats;
use crate::emitter::program_emit::PrintedFile;
use crate::frontend::compiler::ImportGraph;
use crate::gostd::slices::stable_sort_by;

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

/// True when each error of one list is in the other one.
fn has_same(a: &[Diagnostic], b: &[Diagnostic]) -> bool {
    let has_all = |a: &[Diagnostic], b: &[Diagnostic]| {
        let mut b = b.iter();
        b.all(|error| a.iter().any(|a| equal_diagnostics(a, error)))
    };
    has_all(a, b) && has_all(b, a)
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
    /// `FileJob::has_lost_hidden`.
    has_lost_hidden: bool,
    /// The checker was no worker of the store. So it has each error of the
    /// file that Go has, also those of facts that others have.
    is_as_go: bool,
    /// What the check has looked up.
    lookups: Lookups,
}

/// A doubt about the order of types is not worth more
/// (`Checker::order_is_open`): alone, a file that uses Effect takes a second.
/// The number is the same in each run.
const MOST_TYPES: u32 = 8_000;

/// Why `check_alone` has no answer.
const ENDS_EARLY: &str = "the check has ended";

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
                has_lost_hidden: false,
                is_as_go: true,
                lookups,
            },
        }
    }
}

/// A file of a line, and the imports that decide a result in it.
type InLine = (Node, Vec<Node>);

/// A checker of Go checks the files of `line`, then it makes what the jobs of
/// these files have made after their check. A thread of a checker calls it.
fn check_line(
    me: usize,
    line: Vec<InLine>,
    check: Check,
    declarations: bool,
    emit: Option<OfThreads<FileJobs<PrintedFile>>>,
) -> Vec<AsGo> {
    let files: Vec<Node> = line.iter().map(|&(file, _)| file).collect();
    let mut checker = Checker::as_go(me);
    let mut checked = FxHashSet::default();
    let results = line.into_iter().map(|(file, imports)| {
        for import in imports {
            if checked.insert(import) {
                with_lookups(|| check(&mut checker, import));
            }
        }
        checked.insert(file);
        AsGo::new(&mut checker, file, check)
    });
    let results = results.collect();
    as_worker(&mut checker, || {
        for file in files {
            set_checker_of(file, me);
            if declarations {
                with_declaration_diagnostic_cache(|cache| cache.remove(&file));
                with_lookups(|| get_declaration_diagnostics_for_file(file));
            }
            if let Some(emit) = &emit {
                emit.run_again(file);
            }
        }
    });
    // The start of `checker`, which shares nothing, has ended this for the thread.
    goport_cell::writers::begin();
    results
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
/// jobs (`Checker::order_is_open`).
fn check_in_other_order(checker: &mut Checker, file: Node, check: Check) -> Vec<Diagnostic> {
    let mut other = Box::new(checker.worker());
    other.is_stopped.clone_from(&checker.is_stopped);
    other.begin_file_in_other_order(file, checker);
    let others = &mut checker.job.outputs().others.0;
    others.push(other);
    let other = others.last_mut().expect("the new one");
    with_lookups(|| check(other, file)).0
}

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    pub(super) files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// The declaration diagnostics follow (`noEmit` or `noEmitOnError` with
    /// `declaration`).
    declarations: bool,
    /// How many files `check_alone` can check.
    most_signs: usize,
    /// How many values the jobs can keep for themselves (`State::private`).
    most_private: usize,
    /// The pass ends without a result.
    stopped: OfThreads<AtomicBool>,
    /// The emit of each file follows its check, in its job.
    pub(super) emit: Option<OfThreads<FileJobs<PrintedFile>>>,
    state: Mutex<State>,
    /// Signals that every file has its result, or `stopped`.
    done: Condvar,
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

/// The checks of two files can report one error with two texts.
fn is_same(a: &Diagnostic, b: &Diagnostic) -> bool {
    a.code == b.code && a.loc() == b.loc()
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
    /// `check_backwards` has found other errors in a file.
    order_shows: bool,
    /// The circles of types whose variances each file has read
    /// (`JobOrder::circles`).
    circles: Vec<(SymbolId, SymbolId, usize)>,
    /// The files whose answer is the same in each order of open types.
    known_order: FxHashSet<usize>,
    /// The files with an open order in the values of imports.
    open_orders: Vec<(usize, Vec<usize>)>,
    /// The errors that jobs found in other files.
    later_errors: Vec<LaterError>,
    /// `FileJob::open_texts` of all jobs.
    open_texts: Vec<usize>,
    /// How many values only one job knows, for all files that are done. When all
    /// files use a constant that needs itself (TS7022), each job computes all
    /// that depends on it again: 1,000 values for each file and more. Sentry
    /// has 10, most projects 0 to 2, and one with many open orders 50.
    private: usize,
    /// How many files have asked `check_alone`, and the imports that decide in
    /// them.
    signs: usize,
    imports: FxHashMap<usize, Vec<usize>>,
    /// What `check_alone` has found in the files with a limit.
    limits: Vec<(usize, Vec<Diagnostic>)>,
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
        let mut results = vec![Some(Checked::default()); files.len()];
        for &i in &all {
            results[i] = None;
        }
        Pass {
            declarations: (options().no_emit.is_true() || options().no_emit_on_error.is_true())
                && options().get_emit_declarations(),
            most_signs: 16 + all.len() / 32,
            most_private: 30_000 + 100 * all.len(),
            stopped: OfThreads::new(AtomicBool::new(false)),
            emit: None,
            state: Mutex::new(State {
                queue,
                results,
                open: all.len(),
                ..State::default()
            }),
            done: Condvar::new(),
            files,
            position,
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
        crate::gostd::stack::begin_depth();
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
                #[cfg(debug_assertions)]
                if let Some(mut job) = checker.ask_random(file, &self.files) {
                    self.add_errors_for_others(usize::MAX, job.public_errors());
                    let globals = job.diagnostics.get_global_diagnostics();
                    self.lock().globals.extend(globals);
                }
                checker.begin_file(file);
                self.check_file(me, checker, i, check);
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
        if let Some(emit) = &self.emit {
            emit.run_rest(me, |file| self.position[file.file_index()].is_some());
        }
        with_checker_at(me, |checker| checker.is_stopped = None);
        if self.is_stopped() {
            // `wait` can still wait.
            self.stop(&mut self.lock());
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

    /// The order of types is open in the values of `imports`. False when file
    /// `i` has to find out itself if that shows.
    fn know_order(&self, i: usize, imports: FxHashSet<Node>) -> bool {
        let mut state = self.lock();
        let imports = imports.into_iter();
        let imports: Vec<usize> = imports
            .filter_map(|it| self.position[it.file_index()])
            .collect();
        let is_known = |import| state.known_order.contains(import);
        if imports
            .iter()
            .any(|import| state.results[*import].is_some() && !is_known(import))
        {
            return false;
        }
        if !imports.iter().all(is_known) {
            state.open_orders.push((i, imports));
        }
        true
    }

    fn name(&self, i: usize) -> &'static str {
        source_file_file_name(self.files[i])
    }

    /// Checks file `i`.
    fn check_file(&self, me: usize, checker: &mut Checker, i: usize, check: Check) {
        let file = self.files[i];
        checker.forget_signs();
        let (diagnostics, lookups) = with_lookups(|| check(checker, file));
        checker.end_restrictive_forms();
        let has_limit = checker.limit_decides.take();
        let mut has_sign = checker.first_file_decides.take() || has_limit;
        let open_imports = checker.job_order.open_imports.take();
        let circles = std::mem::take(&mut checker.job_order.circles);
        let is_open = checker.has_open_order.take() || !self.know_order(i, open_imports);
        let mut has_doubt = is_open && !has_sign;
        let private = checker.private_values();
        if self.is_stopped() {
            // The check of the file can have ended early.
            return;
        }
        let mut checked = Checked {
            diagnostics,
            own: checker.job.diagnostics.get_diagnostics_for_file(file),
            globals: checker.get_global_diagnostics(),
            hides_errors: checker.job.hides_errors,
            has_lost_hidden: checker.job.has_lost_hidden,
            is_as_go: false,
            lookups,
        };
        let open_texts = std::mem::take(&mut checker.job.open_texts);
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
        let is_silent = has_cycle && cycle_errors.is_empty();
        let order_shows = is_silent
            || has_cycle && !is_equal(&check_backwards(checker, file, check), &checked.diagnostics);
        if has_doubt {
            // The outputs are of the types of one order.
            has_doubt = self.emit.is_some()
                || !is_equal(
                    &check_in_other_order(checker, file, check),
                    &checked.diagnostics,
                );
            has_sign = has_doubt;
        }
        if !checker.no_implicit_any {
            let is_shown = |error: &Diagnostic| !IMPLICIT_ANY_CODES.contains(&error.code);
            checked.diagnostics.retain(is_shown);
            checked.own.retain(is_shown);
        }
        let first = is_open.then(|| checked.diagnostics.clone());
        // Before the file counts as checked (`State::open`).
        if has_sign {
            self.add_errors_for_others(i, checker.job.public_errors());
        } else {
            self.add_errors_for_others(i, checker.job.shared_errors());
        }
        let mut cause = None;
        if has_sign {
            let most_types = if has_doubt { MOST_TYPES } else { 0 };
            let is_undecided = checker.job_order.is_undecided;
            let answer = (!is_undecided).then(|| checked.diagnostics.clone());
            match self.check_alone(me, checker, i, answer, most_types, check) {
                // Both answers are of some order. This one is the same in each run.
                Err(ENDS_EARLY) if has_doubt && !self.is_stopped() => {}
                Ok(found) if has_limit => {
                    let mut globals = checker.start_global_diagnostics();
                    globals.extend_from_slice(&checked.globals);
                    if !has_same(&globals, &found.globals) {
                        cause = Some("a limit decides about an error without a file");
                    }
                    self.lock().limits.push((i, found.diagnostics));
                }
                Ok(found) => checked = found,
                Err(why) => cause = Some(why),
            }
        }
        #[cfg(debug_assertions)]
        self.recheck(checker, cause.is_some());
        let is_known = first.is_some_and(|first| is_equal(&first, &checked.diagnostics));
        // The later work of the file is for the checker that has its types.
        set_checker_of(file, me);
        let mut state = self.lock();
        state.has_errors |= !checked.diagnostics.is_empty();
        if has_cycle || private > 0 {
            state.cycles.push(i);
        }
        state.order_shows |= order_shows;
        let circles = circles.into_iter();
        (state.circles).extend(circles.map(|(circle, asked)| (circle, asked, i)));
        if is_known {
            state.known_order.insert(i);
        }
        state.cycle_errors.extend(cycle_errors);
        let open_texts = open_texts.into_iter();
        (state.open_texts).extend(open_texts.filter_map(|file| self.position[file.file_index()]));
        state.results[i] = Some(checked);
        state.queue.done(i);
        state.open -= 1;
        state.private += private;
        if state.private > self.most_private && !self.is_stopped() {
            // The way of Go is faster then.
            cause = cause.or(Some("too many values that only one job knows"));
        }
        if let Some(cause) = cause {
            Stats::add_redo(|| format!("{}: {cause}", self.name(i)));
            self.stop(&mut state);
        } else if state.open == 0 {
            self.done.notify_all();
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

    /// Checks file `i` as Go does when a checker has no other file, or only the
    /// imports that decide a result here. `answer` is what the job has found.
    /// The error is the cause for a check of the whole program.
    ///
    /// An import can come before another one in the same way, so each round can
    /// have more imports. When two of them give the same answer, the imports
    /// decide nothing that shows.
    fn check_alone(
        &self,
        me: usize,
        checker: &mut Checker,
        i: usize,
        mut answer: Option<Vec<Diagnostic>>,
        most_types: u32,
        check: Check,
    ) -> Result<Checked, &'static str> {
        let signs = {
            let mut state = self.lock();
            state.signs += 1;
            state.signs
        };
        if signs > self.most_signs || self.is_stopped() {
            return Err("a limit or the first file decides in too many files");
        }
        let file = self.files[i];
        let mut imports: Vec<usize> = Vec::new();
        for round in 1.. {
            let mut alone = Box::new(Checker::of_one_file(me, file));
            let is_stopped = if most_types == 0 {
                OfThreads::clone(&self.stopped)
            } else {
                OfThreads::new(AtomicBool::new(false))
            };
            alone.is_stopped = Some(OfThreads::clone(&is_stopped));
            alone.job_order.most_types = most_types;
            // The check can end early. A checker that has ended checks nothing.
            let has_ended = || self.is_stopped() || is_stopped.load(Ordering::Relaxed);
            let run = std::panic::AssertUnwindSafe(|| {
                let is_done = imports.iter().all(|&import| {
                    with_lookups(|| check(&mut alone, self.files[import]));
                    !has_ended()
                });
                is_done.then(|| AsGo::new(&mut alone, file, check))
            });
            let found = match std::panic::catch_unwind(run) {
                Ok(found) => found,
                Err(panic) if panic.is::<JobEnds>() => None,
                Err(panic) => std::panic::resume_unwind(panic),
            };
            // The start of `alone`, which shares nothing, has ended this for the
            // thread.
            goport_cell::writers::begin();
            let Some(found) = found.filter(|_| !has_ended()) else {
                return Err(ENDS_EARLY);
            };
            let known = imports.len();
            let deciding = alone.job_order.imports.take().into_iter();
            imports.extend(deciding.filter_map(|file| self.position[file.file_index()]));
            imports.sort_unstable_by_key(|&import| place_in_go(self.files[import]));
            imports.dedup();
            let is_same = answer.is_some_and(|it| is_equal(&found.checked.diagnostics, &it));
            if imports.len() > known && !is_same && round < 4 {
                answer = Some(found.checked.diagnostics);
                continue;
            }
            Stats::add_sign(|| {
                let imports = imports.iter().map(|&i| format!(", after {}", self.name(i)));
                format!("{}{}", self.name(i), imports.collect::<String>())
            });
            self.add_errors_for_others(i, found.others.iter().map(|error| (error, false)));
            self.lock().imports.insert(i, imports);
            if self.works_after_check() {
                checker.job.outputs().others.0.push(alone);
            }
            return Ok(found.checked);
        }
        unreachable!("the last round has an answer")
    }

    fn goes_before(&self, a: usize, b: usize) -> bool {
        goes_before(self.files[a], self.files[b])
    }

    /// The files whose errors depend on the order of the files, because of a
    /// cycle: all that have one, and the ones with an error that they do not see
    /// or that another file with a cycle sees. A cycle through two files can
    /// start in each of them, and all jobs can agree on a start that is not the
    /// one of Go.
    fn files_with_cycles(state: &mut State) -> Vec<usize> {
        let errors = &state.cycle_errors;
        let own = errors.iter().filter(|(job, file, ..)| job == file);
        let in_cycle: FxHashSet<usize> = own.map(|&(job, ..)| job).collect();
        let shared = errors.iter().filter_map(|&(job, file, code, pos)| {
            let is_shared = job != file && in_cycle.contains(&job);
            (is_shared || !errors.contains(&(file, file, code, pos))).then_some(file)
        });
        let mut files: Vec<usize> = shared.collect();
        if state.order_shows || !files.is_empty() {
            files.append(&mut state.cycles);
        }
        files
    }

    /// The files with other variances for a circle of types than their checker of
    /// Go has: its first file that asks for one of the types decides, and asked
    /// for another one. With these first files.
    fn files_with_circles(&self, state: &mut State) -> Vec<usize> {
        let place = |file: usize| place_in_go(self.files[file]);
        let mut lines: FxHashMap<_, Vec<(usize, SymbolId)>> = FxHashMap::default();
        for (circle, asked, file) in std::mem::take(&mut state.circles) {
            let line = lines.entry((circle, place(file).0)).or_default();
            line.push((file, asked));
        }
        let mut files = Vec::new();
        for line in lines.values_mut() {
            line.sort_unstable_by_key(|&(file, _)| place(file));
            let (first, first_asked) = line[0];
            let others = line.iter().filter(|&&(_, asked)| asked != first_asked);
            let known = files.len();
            files.extend(others.map(|&(file, _)| file));
            if files.len() > known {
                files.push(first);
            }
        }
        files
    }

    /// The result of each file of `files` from the checkers of Go. Each of them
    /// has only these files.
    fn check_again(
        &self,
        mut files: Vec<usize>,
        imports: &FxHashMap<usize, Vec<usize>>,
        check: Check,
    ) -> Vec<(usize, AsGo)> {
        if files.is_empty() {
            return Vec::new();
        }
        let checker = |file: usize| place_in_go(self.files[file]).0;
        files.sort_unstable_by_key(|&file| place_in_go(self.files[file]));
        files.dedup();
        let lines = files.chunk_by(|&a, &b| checker(a) == checker(b));
        let lines: Vec<&[usize]> = lines.collect();
        Stats::add_sign(|| format!("{} files after the check", lines.concat().len()));
        let workers = checker_count();
        let jobs = lines.iter().enumerate().map(|(at, line)| {
            let line = line.iter().map(|&i| {
                let imports = imports.get(&i).into_iter().flatten();
                (self.files[i], imports.map(|&i| self.files[i]).collect())
            });
            let line: Vec<InLine> = line.collect();
            let me = at % workers;
            let (declarations, emit) = (self.declarations, self.emit.clone());
            send_thread_job(me, move || check_line(me, line, check, declarations, emit))
        });
        let results = wait_jobs(jobs.collect());
        lines
            .concat()
            .into_iter()
            .zip(results.into_iter().flatten())
            .collect()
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
        if let Some(emit) = &self.emit {
            emit.fail();
        }
    }

    /// Waits for the check. The diagnostics of each file, or None when they
    /// can depend on the order of the files.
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
        let limits = std::mem::take(&mut state.limits);
        // In Go another file comes first and finds an error in this one. When
        // the values of this one depend on the order, its own errors can be
        // others then: where a circle begins decides which one it is.
        let is_after_other = |e: &LaterError| {
            !e.is_public
                && self.goes_before(e.job, e.file)
                && state.cycles.contains(&e.file)
                && !results[e.file].own.iter().any(|own| is_same(own, &e.error))
        };
        let order_shows = errors.iter().any(is_after_other);
        state.order_shows |= order_shows;
        let answered = foreign.as_ref().map(|foreign| foreign.answered_before());
        let Some(answered) = answered.unwrap_or_else(|| Some(Vec::new())) else {
            Stats::add_redo(|| "the first of two files answers a question for both".to_owned());
            return None;
        };
        let mut again = Self::files_with_cycles(&mut state);
        again.extend((answered.iter()).filter_map(|file| self.position[file.file_index()]));
        again.extend(self.files_with_circles(&mut state));
        // In Go the check of the file can lose the error, too. Also when the job
        // has it: it can come from a check that the job does only because another
        // one has the value (the parameters of a function expression).
        let hidden = |e: &&LaterError| e.is_public && results[e.file].hides_errors;
        again.extend(errors.iter().filter(hidden).map(|error| error.file));
        again.extend((0..results.len()).filter(|&i| results[i].has_lost_hidden));
        again.append(&mut state.open_texts);
        // A check alone has found an error in a later file. In Go a file before
        // both can have asked for the fact first, in another way. Then one checker
        // checks all of them.
        for error in errors.iter().filter(|error| !error.is_public) {
            let (job, file) = (error.job, error.file);
            let mut own = results[file].own.iter();
            if results[job].is_as_go
                && self.goes_before(job, file)
                && !own.any(|own| is_same(own, &error.error))
            {
                let count = again.len();
                let is_before = |&i: &usize| results[i].is_as_go && self.goes_before(i, job);
                again.extend((0..results.len()).filter(is_before));
                if again.len() > count {
                    again.extend([job, file]);
                }
            }
        }
        for (file, imports) in std::mem::take(&mut state.open_orders) {
            if !(imports.iter()).all(|import| state.known_order.contains(import)) {
                again.push(file);
            }
        }
        let imports = std::mem::take(&mut state.imports);
        drop(state);
        for (file, AsGo { checked, others }) in self.check_again(again, &imports, check) {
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
        for error in &mut errors {
            error.is_public &= !results[error.file].is_as_go;
        }
        errors.retain(|error| error.is_public || self.goes_before(error.job, error.file));
        let mut used = Vec::new();
        for (user, member) in foreign.iter().flat_map(|foreign| foreign.hidden_uses()) {
            let error = unused_member_error(member);
            if let (Some(user), Some(file)) = (self.position[user], self.place_of(&error))
                && self.goes_before(user, file)
            {
                used.push((file, error));
            }
        }
        self.change_errors(&mut results, errors, &used, check);
        let is_same =
            |(i, found): &&(usize, Vec<Diagnostic>)| is_equal(found, &results[*i].diagnostics);
        if let Some(&(i, _)) = limits.iter().find(|found| !is_same(found)) {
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
