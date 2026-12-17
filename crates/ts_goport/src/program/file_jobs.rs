//! Work for the files of a program with a store (`checker/worker.rs`), beside
//! the check. Not in Go.
//!
//! The workers of a store forget what belongs to a file with the job of the
//! file (`checker/file_job.rs`). So each question about a file is a job, too
//! (`FileJobs`), and any worker can take it.
//!
//! # The emit
//!
//! Go emits when all files are checked. The emit can need what only the job
//! of the file knows, for example the type of a cycle. So the job that checks
//! a file also makes its outputs (`plan_emit`). No answer that the emit gets
//! depends on the check of another file.
//!
//! The outputs stay in memory (`PrintedFile`) until the check of all files is
//! good. A check that is not good leaves nothing, and then the checkers of Go's
//! split check and emit the program (`restart_checkers`). `Program.Emit` writes
//! what it finds here (`print_files`).

use super::*;
use crate::emitter::program_emit::{EmitterOptions, PrintedFile};
use std::sync::{Condvar, MutexGuard};

/// One piece of work for each of some files.
pub(super) struct FileJobs<R> {
    files: Vec<Node>,
    /// The place of each file in `files`.
    places: FxHashMap<Node, usize>,
    work: Box<dyn Fn(Node) -> R + Send + Sync>,
    /// False in a program with a syntax error: nobody asks for its global
    /// diagnostics (`get_diagnostics_of_any_program`).
    has_globals: bool,
    state: Mutex<State<R>>,
    /// Signals the last result, or `State::failed`.
    done: Condvar,
    /// `Checker::is_stopped` of the workers that run only these jobs. After a
    /// limit nobody needs what they do, and it can have no end.
    stopped: OfThreads<AtomicBool>,
}

struct State<R> {
    /// With what the work has looked up.
    results: Vec<Option<(R, Lookups)>>,
    /// The next file for `run_rest`.
    next: usize,
    /// How many files have not had their job.
    left: usize,
    /// An answer can depend on the order of the files.
    failed: bool,
    /// The global diagnostics of the jobs.
    globals: Vec<Diagnostic>,
}

impl<R> FileJobs<R> {
    fn new(files: Vec<Node>, work: impl Fn(Node) -> R + Send + Sync + 'static) -> Self {
        Self {
            places: files
                .iter()
                .enumerate()
                .map(|(i, &file)| (file, i))
                .collect(),
            work: Box::new(work),
            has_globals: !prog()
                .source_files()
                .any(|file| has_syntactic_diagnostics(&file, &prog().options)),
            state: Mutex::new(State {
                results: files.iter().map(|_| None).collect(),
                next: 0,
                left: files.len(),
                failed: false,
                globals: Vec::new(),
            }),
            done: Condvar::new(),
            stopped: OfThreads::new(AtomicBool::new(false)),
            files,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<R>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does the work for `file`, when it has some, in the job of the file that
    /// this worker runs. `skip`: nobody needs the result.
    pub(super) fn run_in_job(&self, file: Node, skip: bool) {
        let Some(&at) = self.places.get(&file) else {
            return;
        };
        let result = (!skip).then(|| with_lookups(|| (self.work)(file)));
        let (failed, globals) = with_worker_checker(|checker| {
            // Go runs the checks that an output defers at the next question for
            // the global diagnostics (`late_globals`). Without that question they
            // do not run, and one of them can have no end.
            let globals = if self.has_globals {
                checker.get_global_diagnostics()
            } else {
                Vec::new()
            };
            (checker.has_sign() && !skip, globals)
        });
        let mut state = self.lock();
        state.results[at] = result;
        state.left -= 1;
        state.failed |= failed;
        state.globals.extend(globals);
        if state.left == 0 || state.failed {
            self.done.notify_all();
        }
    }

    /// Does the work for `file` again, when it has some: the checker of this
    /// thread has checked the file as Go does. All jobs have ended.
    pub(super) fn run_again(&self, file: Node) {
        if let Some(&at) = self.places.get(&file) {
            let result = with_lookups(|| (self.work)(file));
            self.lock().results[at] = Some(result);
        }
    }

    /// Does the work for the files that no other job takes (`has_job`), on
    /// worker `me`, while there are any. Each is a job.
    pub(super) fn run_rest(&self, me: usize, has_job: impl Fn(Node) -> bool) {
        loop {
            let mut state = self.lock();
            let Some(&file) = self.files.get(state.next).filter(|_| !state.failed) else {
                return;
            };
            state.next += 1;
            drop(state);
            if !has_job(file) {
                in_job_of(me, file, || self.run_in_job(file, false));
            }
        }
    }

    /// Nobody waits for the files that are left.
    pub(super) fn fail(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.lock().failed = true;
        self.done.notify_all();
    }

    /// Waits for all jobs. False when an answer can depend on the order of the
    /// files, or a job had a panic.
    pub(super) fn wait(&self) -> bool {
        let state = self.lock();
        let state = (self.done)
            .wait_while(state, |state| state.left > 0 && !state.failed)
            .unwrap_or_else(PoisonError::into_inner);
        !state.failed
    }

    /// The program has the global diagnostics of the jobs from now on.
    fn give_globals(&self) {
        let globals = std::mem::take(&mut self.lock().globals);
        with_pool(|pool| {
            pool.store
                .get_mut()
                .map(|store| store.late_globals.extend(globals))
        });
    }

    /// The result for `file`, which the caller uses.
    fn take(&self, file: Node) -> Option<R> {
        let (result, lookups) = self.lock().results[*self.places.get(&file)?].take()?;
        use_lookups(&lookups);
        Some(result)
    }
}

impl<R: Send + 'static> FileJobs<R> {
    /// Starts the jobs on the workers of the current program.
    fn start(jobs: &OfThreads<Self>) {
        for me in 0..checker_count().min(jobs.files.len()) {
            let jobs = jobs.clone();
            drop(send_thread_job(me, move || {
                let run = std::panic::AssertUnwindSafe(|| {
                    let stopped = OfThreads::clone(&jobs.stopped);
                    with_checker_at(me, |checker| checker.is_stopped = Some(stopped));
                    jobs.run_rest(me, |_| false);
                    with_checker_at(me, |checker| checker.is_stopped = None);
                });
                // The checkers of Go's split then come to the same panic.
                if std::panic::catch_unwind(run).is_err() {
                    jobs.fail();
                }
            }));
        }
    }
}

/// Runs `work` as the job of `file` on worker `me`.
fn in_job_of<T>(me: usize, file: Node, work: impl FnOnce() -> T) -> T {
    with_checker_at(me, |checker| {
        checker.begin_file(file);
        checker.end_check();
        checker.forget_signs();
    });
    set_checker_of(file, me);
    let result = work();
    with_checker_at(me, Checker::end_file);
    result
}

/// The later questions about `file` are for worker `me`. The emit asks the
/// checker of its file (`new_emit_host`).
pub(super) fn set_checker_of(file: Node, me: usize) {
    with_tables(|tables| {
        let checkers = tables.file_associations.get();
        let checkers = checkers.expect("checker pool not made");
        checkers[file.file_index()].store(me, Ordering::Relaxed);
    });
}

/// `f` with the checker of this worker thread.
fn with_worker_checker<R>(f: impl FnOnce(&mut Checker) -> R) -> R {
    with_checker_at(worker_index().expect("a thread of a checker"), f)
}

/// Runs `work` with `other` as the checker of this worker thread.
pub(super) fn as_worker<R>(other: &mut Checker, work: impl FnOnce() -> R) -> R {
    with_worker_checker(|mine| std::mem::swap(mine, other));
    let result = work();
    with_worker_checker(|mine| std::mem::swap(mine, other));
    result
}

/// True on a worker thread whose checker is a worker of a store.
fn is_in_store() -> bool {
    worker_index().is_some() && with_worker_checker(|checker| checker.has_frames())
}

/// Runs `work` for each file, each in a job of its own, when the current
/// program has a store. None when it has none, or not any more: then the
/// answers can depend on the order of the files, and Go's order decides.
pub(crate) fn run_file_jobs<R: Send + 'static>(
    files: &[Node],
    work: impl Fn(Node) -> R + Send + Sync + 'static,
) -> Option<Vec<R>> {
    if !uses_store() || worker_index().is_some() {
        return None;
    }
    let jobs = OfThreads::new(FileJobs::new(files.to_vec(), work));
    FileJobs::start(&jobs);
    if !jobs.wait() {
        restart_checkers();
        return None;
    }
    jobs.give_globals();
    files.iter().map(|&file| jobs.take(file)).collect()
}

/// The answer of `work` about `file`, the file of the job of this thread.
// A value that needs itself has the type that it gets where the cycle starts.
// So an answer with such a value can depend on the order of the checks. A
// second worker then gives the answer after a check in another order, or, for a
// file without a check, after its questions in another order. When the
// check of the file was not sure (`Pass::check_alone`), a checker of Go that
// knows only this file gives it, too. When one is not the same, Go's order
// decides.
pub(crate) fn answer_in_job<R>(
    file: Node,
    work: impl Fn() -> R,
    is_same: impl Fn(&R, &R) -> bool,
) -> R {
    let answer = work();
    if !is_in_store() {
        return answer;
    }
    let mut others = with_worker_checker(|checker| {
        if std::mem::take(&mut checker.cycle_decides) && checker.job.outputs().others.0.is_empty() {
            fast_check::ask_backwards(checker, file);
        }
        std::mem::take(&mut checker.job.outputs().others)
    });
    for other in &mut others.0 {
        let (again, _) = as_worker(other, || with_lookups(&work));
        if !is_same(&answer, &again) || other.has_frames() && other.has_sign() {
            with_worker_checker(|checker| checker.first_file_decides.set(true));
        }
    }
    with_worker_checker(|checker| checker.job.outputs().others = others);
    answer
}

/// Runs `work`, which asks the checker of a worker of a store about the file
/// that it has checked, as one statement (`Checker::begin_emit`). When it is
/// lost, some answers can be wrong. Then it runs again, and gets back what it
/// has made.
pub(crate) fn run_as_statement<R>(mut work: impl FnMut(Option<R>) -> R) -> R {
    if !is_in_store() {
        return work(None);
    }
    let mut lost = None;
    for round in 0.. {
        let statement = with_worker_checker(|checker| checker.begin_emit(round));
        let result = work(lost);
        if with_worker_checker(|checker| checker.end_emit(statement)) {
            return result;
        }
        lost = Some(result);
    }
    unreachable!()
}

/// Runs `work` for each number below `count` on the threads of the checkers,
/// and returns the results in order. For work that needs no checker.
pub(crate) fn run_on_workers<R: Send + 'static>(
    count: usize,
    work: impl Fn(usize) -> R + Send + Sync + 'static,
) -> Vec<R> {
    let shared = Arc::new((AtomicUsize::new(0), work));
    let jobs = (0..checker_count().min(count))
        .map(|me| {
            let shared = Arc::clone(&shared);
            send_thread_job(me, move || {
                let (next, work) = &*shared;
                let numbers = std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)));
                (numbers.take_while(|&at| at < count))
                    .map(|at| (at, work(at)))
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut results: Vec<Option<R>> = (0..count).map(|_| None).collect();
    for (at, result) in wait_jobs(jobs).into_iter().flatten() {
        results[at] = Some(result);
    }
    results.into_iter().flatten().collect()
}

// ── The emit ──────────────────────────────────────────────────────────

/// The emit that the jobs of a program do (`plan_emit`).
#[derive(Default)]
pub(super) struct PlannedEmit {
    jobs: Option<OfThreads<FileJobs<PrintedFile>>>,
    is_started: bool,
}

fn with_planned_emit<R>(f: impl FnOnce(&mut PlannedEmit) -> R) -> R {
    with_tables(|tables| {
        f(&mut (tables.planned_emit.lock()).unwrap_or_else(PoisonError::into_inner))
    })
}

/// The jobs that check the files print the outputs of these files, too, each
/// with its target. Call it before the check starts, in a program with a store.
pub(crate) fn plan_emit(files: Vec<(Node, EmitterOptions)>) {
    let targets: FxHashMap<Node, EmitterOptions> = files.iter().cloned().collect();
    let files = files.into_iter().map(|(file, _)| file).collect();
    let options = options();
    // Go then looks for the errors of the declarations before the emit, and that
    // also marks some declarations as visible.
    let marks_first = options.no_emit_on_error.is_true() && options.get_emit_declarations();
    let jobs = FileJobs::new(files, move |file| {
        let print = || {
            if marks_first && !with_worker_checker(Checker::has_visible_marks) {
                make_declaration_diagnostics(file);
            }
            PrintedFile::new(file, &targets[&file])
        };
        answer_in_job(file, print, PrintedFile::is_same)
    });
    with_planned_emit(|planned| {
        *planned = PlannedEmit {
            jobs: Some(OfThreads::new(jobs)),
            is_started: false,
        };
    });
}

/// The jobs of `plan_emit`, when nobody has started them.
pub(super) fn begin_planned_emit() -> Option<OfThreads<FileJobs<PrintedFile>>> {
    with_planned_emit(|planned| {
        let jobs = planned.jobs.clone().filter(|_| !planned.is_started);
        planned.is_started = true;
        jobs
    })
}

/// Starts the jobs of `plan_emit` when no check has taken them.
pub(crate) fn start_planned_emit() {
    if let Some(jobs) = begin_planned_emit() {
        FileJobs::start(&jobs);
    }
}

/// Forgets the planned emit and its outputs.
pub(super) fn drop_planned_emit() {
    with_planned_emit(std::mem::take);
}

/// The outputs of `files`, each with its target, in a program with a store:
/// the ones that the jobs of the check have printed (`plan_emit`), and the
/// others from jobs of their own. None when the answers can depend on the order
/// of the files. Then the program has no store any more.
pub(crate) fn print_files(files: &[(Node, EmitterOptions)]) -> Option<Vec<PrintedFile>> {
    let mut printed: Vec<Option<PrintedFile>> = files.iter().map(|_| None).collect();
    loop {
        start_planned_emit();
        if let Some(jobs) = with_planned_emit(std::mem::take).jobs {
            if !jobs.wait() {
                restart_checkers();
                return None;
            }
            jobs.give_globals();
            for ((file, target), printed) in files.iter().zip(&mut printed) {
                if printed.is_none() {
                    *printed = jobs.take(*file).filter(|printed| printed.is_for(target));
                }
            }
        }
        let missing = (files.iter().zip(&printed)).filter(|(_, printed)| printed.is_none());
        let missing: Vec<_> = missing.map(|(file, _)| file.clone()).collect();
        if missing.is_empty() {
            return printed.into_iter().collect();
        }
        plan_emit(missing);
    }
}
