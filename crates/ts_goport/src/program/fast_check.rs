//! The check pass of fast mode (`crate::fast_mode::shares_files`). Not in Go.
//!
//! In Go each checker has its files before the check starts, so a checker that
//! is done waits for the others. Here it takes a file of the checker with the
//! most work left.
//!
//! What a checker says about a file can depend on the files that it checked
//! before, and here those files change from run to run. Each such case that
//! we know leaves a sign (`order_can_show`, `Pass::owners_agree`). Then
//! the pass gives no result, and the caller checks the program again with
//! Go's split (`PendingCheckerGroup::wait`), so the output is Go's.
//!
//! The workers of a store have the same types, so it does not matter who
//! checks a file. There all files are in one queue (`FileQueue`), and each file
//! is a job (`checker/file_job.rs`): what a worker says about it does not
//! depend on other files. When a limit or who asks first decides an answer, a
//! new checker checks the file again, alone, as Go does (`Pass::check_alone`).
//! The same errors say that this does not show.
//!
//! The pass gives no result when
//! - the new checker finds other errors, or too many files need one;
//! - the error of a limit shows: in Go a checker that knows more reaches it
//!   later (`Checker::reach_limit`). Then all workers end at their next
//!   statement (`Checker::is_stopped`);
//! - the errors of a cycle depend on the order: a checker of Go can enter it in
//!   another file first, or at another place (`check_backwards`,
//!   `owners_agree`);
//! - Go checks a file after another one that uses a private member of it, with
//!   the same checker (`owners_agree`);
//! - a worker has a panic. The second check has it too, or the first one came
//!   from the types of two workers that do not fit together.
//!
//! A job of a store can find errors in other files. After the last job they go
//! to the results of their files (`Pass::add_later_errors`).

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::sync::Condvar;

use super::file_jobs::FileJobs;
use super::file_queue::FileQueue;
use super::*;
use crate::checker::file_job::{CYCLE_CODES, ForeignNodes};
use crate::checker::store_stats::Stats;
use crate::checker::worker::keep_heap;
use crate::emitter::program_emit::PrintedFile;
use crate::frontend::compiler::ImportGraph;
use crate::gostd::slices::stable_sort_by;

/// Checks one file with a checker.
pub(super) type Check = fn(&mut Checker, Node) -> Vec<Diagnostic>;

/// The files that each checker starts with, by the position of the file in
/// the program.
pub(super) struct Split {
    /// The files of each checker, the first one to check first.
    queues: Vec<Vec<usize>>,
    /// How many files at the front of each queue only its checker takes.
    kept: Vec<usize>,
    /// The work of each program file.
    weights: Vec<u64>,
    threads: Threads,
    /// In a store: the program files that each file imports.
    imports: Arc<ImportGraph>,
}

impl Split {
    /// Cuts the files in program order into `count` parts of equal weight.
    ///
    /// `imports` has the program files that each file imports.
    // PERF (sched): the types of a program are made again by each checker
    // that needs them, so files that use the same types must be together. The
    // files of a program come after their imports, so neighbours have much in
    // common: on 11 projects this order needs as many instructions as groups
    // by directory or by import, and t3-server 17% fewer.
    pub(super) fn new(weights: Vec<u64>, imports: Vec<Vec<usize>>, count: usize) -> Split {
        let mut queues = vec![Vec::new(); count];
        let mut kept = vec![0; count];
        if let Some(seed) = crate::fast_mode::random_split() {
            let mut random = seed;
            let files = 0..weights.len();
            let mut files: Vec<_> = files.map(|file| (next_random(&mut random), file)).collect();
            stable_sort_by(&mut files, Ord::cmp);
            for (_, file) in files {
                queues[next_random(&mut random) as usize % count].push(file);
            }
            return Split {
                queues,
                kept,
                weights,
                threads: Threads::default(),
                imports: Arc::default(),
            };
        }
        let share = weights.iter().sum::<u64>() / count as u64 + 1;
        let mut before = 0;
        for (file, weight) in weights.iter().enumerate() {
            queues[((before + weight / 2) / share) as usize].push(file);
            before += weight;
        }
        // How many imports deep each file is. An import that comes later is
        // part of a cycle and does not count.
        let mut depths = vec![0; weights.len()];
        for (file, imports) in imports.iter().enumerate() {
            let below = imports.iter().filter(|&&import| import < file);
            depths[file] = below.map(|&import| depths[import] + 1).max().unwrap_or(0);
        }
        let checked = depths
            .iter()
            .zip(&weights)
            .filter(|&(_, &weight)| weight > 0);
        let deepest = checked.map(|(&depth, _)| depth).max().unwrap_or(0);
        for (queue, kept) in queues.iter_mut().zip(&mut kept) {
            // PERF (sched): a file at the top of the imports needs most types
            // of the program, and so do the other files there. On another
            // checker each of them costs these types again, so they stay
            // together: t3-server 155 to 99 G instructions.
            let mut deep: Vec<usize> = Vec::new();
            for &file in queue.iter() {
                if depths[file] * 100 >= deepest * 95 && deepest > 0 {
                    deep.push(file);
                    deep.extend(&imports[file]);
                }
            }
            // Then the heavy files, so that none of them starts late.
            let rank = |file| match weights[file] {
                weight if deep.contains(&file) => (0, Reverse(weight)),
                weight if weight > share / 200 => (1, Reverse(weight)),
                _ => (2, Reverse(0)),
            };
            let mut ranks: Vec<_> = queue.iter().map(|&file| (rank(file), file)).collect();
            stable_sort_by(&mut ranks, |a, b| a.0.cmp(&b.0));
            *queue = ranks.into_iter().map(|(_, file)| file).collect();
            let mut weight = 0;
            *kept = queue
                .iter()
                .take_while(|&file| {
                    weight += weights[*file];
                    weight <= share / 2 && deep.contains(file)
                })
                .count();
        }
        Split {
            queues,
            kept,
            weights,
            threads: Threads::default(),
            imports: Arc::default(),
        }
    }

    /// The split of a store: only the parts of equal weight. Its workers take
    /// the files from one queue (`FileQueue`).
    pub(super) fn of_store(weights: Vec<u64>, imports: Arc<ImportGraph>, count: usize) -> Split {
        let mut queues = vec![Vec::new(); count];
        let share = weights.iter().sum::<u64>() / count as u64 + 1;
        let mut before = 0;
        for (file, weight) in weights.iter().enumerate() {
            queues[((before + weight / 2) / share) as usize].push(file);
            before += weight;
        }
        Split {
            queues,
            kept: vec![0; count],
            weights,
            threads: Threads::default(),
            imports,
        }
    }

    /// The checker of each program file.
    pub(super) fn checkers(&self) -> Vec<usize> {
        let mut checkers = vec![0; self.weights.len()];
        for (checker, queue) in self.queues.iter().enumerate() {
            for &file in queue {
                checkers[file] = checker;
            }
        }
        checkers
    }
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

/// The result for a file.
#[derive(Clone, Default)]
struct Checked {
    diagnostics: Vec<Diagnostic>,
    /// In a store: the errors of the job in the file, before a comment turns
    /// one off.
    own: Vec<Diagnostic>,
    /// `FileJob::hides_errors`.
    hides_errors: bool,
}

/// In a store: checks `file` from its last statement to the first, in the job
/// of `checker`. A new worker does it, so it enters each cycle again, and most
/// of them at another place. It stays there (`Outputs::others`).
pub(super) fn check_backwards(checker: &mut Checker, file: Node, check: Check) -> Vec<Diagnostic> {
    let mut other = Box::new(checker.worker());
    other.is_stopped.clone_from(&checker.is_stopped);
    other.begin_file_backwards(file, &checker.job);
    let (diagnostics, _) = with_lookups(|| check(&mut other, file));
    checker.job.outputs().others.push(other);
    diagnostics
}

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    pub(super) files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// The work of each file.
    weights: Vec<u64>,
    /// The declaration diagnostics follow (`noEmit` or `noEmitOnError` with
    /// `declaration`).
    declarations: bool,
    /// The checkers are workers of one start.
    workers: bool,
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

/// Files are positions in `Pass::files`.
struct State {
    /// The files that no checker has started, by checker. Empty for workers.
    queues: Vec<VecDeque<usize>>,
    /// The files that no worker has started.
    queue: FileQueue,
    /// `Split::kept`, without the started files.
    kept: Vec<usize>,
    /// The weight of each queue.
    left: Vec<u64>,
    results: Vec<Option<Checked>>,
    /// How many files have no result.
    open: usize,
    has_errors: bool,
    /// The global diagnostics that the checkers found.
    globals: Vec<Diagnostic>,
    /// The files in which each checker reported an error before their check.
    /// None in a store: there each file has an own job.
    asked: Vec<FxHashSet<usize>>,
    /// In a store, the errors of cycles: the file of the job that found it,
    /// the file with the error, the code and the position.
    cycles: FxHashSet<(usize, usize, i32, i32)>,
    /// In a store: the errors that jobs found in other files.
    later_errors: Vec<LaterError>,
    /// In a store: how many values only one job knows, for all files that are
    /// done. When all files use a constant that needs itself (TS7022), each job
    /// computes all that depends on it again: 1,000 values for each file and
    /// more. Sentry has 8, all other projects 0 to 2.
    private: usize,
    /// How many files have asked `check_alone`, and what it has found.
    signs: usize,
    alone: Vec<(usize, Vec<Diagnostic>)>,
    /// In a store, what the jobs leave to each other.
    foreign: Option<Arc<ForeignNodes>>,
    /// What the check of each file has looked up.
    lookups: Vec<Lookups>,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

impl Pass {
    pub(super) fn new(files: Arc<Vec<Node>>, split: &Split, workers: bool) -> Pass {
        let tables = held_tables(prog());
        let order = &tables.source_files;
        let mut position = vec![None; tables.file_id_limit()];
        let mut results = vec![Some(Checked::default()); files.len()];
        let mut open = 0;
        let mut is_checked = vec![false; tables.file_id_limit()];
        for file in checked_files() {
            is_checked[file.file_index()] = true;
        }
        for (i, &file) in files.iter().enumerate() {
            if is_checked[file.file_index()] {
                position[file.file_index()] = Some(i);
                results[i] = None;
                open += 1;
            }
        }
        let mut weights = vec![0; files.len()];
        for (&file, &weight) in order.iter().zip(&split.weights) {
            if let Some(i) = position[file.file_index()] {
                weights[i] = weight;
            }
        }
        let checked = |files: &[usize]| -> VecDeque<usize> {
            files
                .iter()
                .filter_map(|&file| position[order[file].file_index()])
                .collect()
        };
        let mut queues: Vec<_> = split.queues.iter().map(|queue| checked(queue)).collect();
        let mut kept: Vec<_> = (split.queues.iter().zip(&split.kept))
            .map(|(queue, &kept)| checked(&queue[..kept]).len())
            .collect();
        let mut queue = FileQueue::default();
        if workers {
            #[cfg(feature = "stress")]
            crate::fast_mode::set_store_pauses();
            let checked = |file: Node| position[file.file_index()];
            let mut imports = vec![Vec::new(); files.len()];
            for (at, &file) in order.iter().enumerate() {
                if let Some(i) = checked(file) {
                    // A later file is part of a cycle.
                    let before = split.imports.of(at).iter().map(|&import| import as usize);
                    imports[i] = before
                        .filter(|&import| import < at)
                        .filter_map(|import| checked(order[import]))
                        .collect();
                }
            }
            let all: Vec<usize> = order.iter().filter_map(|&file| checked(file)).collect();
            queue = if let Some(all) = test_order(all.clone(), &files, &weights) {
                // A test can leave files out.
                open = all.len();
                results = vec![Some(Checked::default()); files.len()];
                for &i in &all {
                    results[i] = None;
                }
                position.fill(None);
                for &i in &all {
                    position[files[i].file_index()] = Some(i);
                }
                FileQueue::fixed(all, files.len())
            } else {
                FileQueue::new(all, weights.clone(), &imports, split.queues.len())
            };
            queues.clear();
        }
        Pass {
            declarations: (options().no_emit.is_true() || options().no_emit_on_error.is_true())
                && options().get_emit_declarations(),
            workers,
            most_signs: 16 + open / 32,
            most_private: 30_000 + 40 * open,
            stopped: OfThreads::new(AtomicBool::new(false)),
            emit: None,
            state: Mutex::new(State {
                kept,
                left: queues
                    .iter()
                    .map(|queue| queue.iter().map(|&i| weights[i]).sum())
                    .collect(),
                queues,
                queue,
                results,
                open,
                has_errors: false,
                globals: Vec::new(),
                asked: vec![FxHashSet::default(); split.queues.len()],
                cycles: FxHashSet::default(),
                later_errors: Vec::new(),
                private: 0,
                signs: 0,
                alone: Vec::new(),
                foreign: None,
                lookups: Vec::new(),
                panic: None,
            }),
            done: Condvar::new(),
            files,
            position,
            weights,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// The next file for checker `me`: the first of its own, else the last of
    /// the checker with the most work left. True when it needs a new checker.
    ///
    /// The errors of a file must come from a checker that reported none in it
    /// before. A type of the file that another file asks for first can have
    /// other errors, and in Go they show only when one checker has both files.
    fn next(&self, me: usize) -> Option<(usize, bool)> {
        let mut state = self.lock();
        if self.is_stopped() {
            return None;
        }
        if self.workers {
            return Some((state.queue.next()?, false));
        }
        let asked = &state.asked[me];
        let own = state.queues[me].iter().position(|i| !asked.contains(i));
        let other = |from: usize| {
            let last = state.queues[from].iter().rposition(|i| !asked.contains(i));
            Some((from, last.filter(|&at| at >= state.kept[from])?))
        };
        let new_checker = || (me, 0, true);
        let (from, at, renews) = if let Some(at) = own {
            (me, at, false)
        } else if let Some((from, at)) = (0..state.queues.len())
            .filter_map(other)
            .max_by_key(|&(from, _)| state.left[from])
        {
            (from, at, false)
        } else if !state.queues[me].is_empty() {
            new_checker()
        } else {
            return None;
        };
        if renews {
            state.asked[me].clear();
        }
        let i = state.queues[from].remove(at)?;
        if at < state.kept[from] {
            state.kept[from] -= 1;
        }
        state.left[from] -= self.weights[i];
        Some((i, renews))
    }

    /// The work of checker `me`, on its thread: checks files while there are any.
    pub(super) fn run(&self, me: usize, check: Check) {
        // The second check of the program prints the panic when it has it too.
        // For who looks for faults: a debug build, `GOPORT_STORE_STATS=1`, or
        // `GOPORT_TRACE=1`.
        if self.workers && !cfg!(debug_assertions) {
            if let Err(panic) = crate::core::go_recover(|| self.run_jobs(me, check)) {
                drop(panic);
                Stats::add_redo(|| format!("checker {me} has a panic"));
                self.stop(&mut self.lock());
            }
            return;
        }
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if self.workers {
                return self.run_jobs(me, check);
            }
            let mut mine = Vec::new();
            // True until the checker has checked a file.
            let mut is_new = true;
            while let Some((i, mut needs_new_checker)) = self.next(me) {
                loop {
                    if needs_new_checker && !is_new {
                        renew_checker(me);
                        is_new = true;
                    }
                    let ends = with_checker_at(me, |checker| {
                        self.check_file(me, checker, i, check, is_new)
                    });
                    is_new = false;
                    if ends {
                        break;
                    }
                    needs_new_checker = true;
                }
                mine.push(self.files[i]);
            }
            for file in mine {
                self.check_declarations(file);
            }
        }));
        if let Err(panic) = run {
            let mut state = self.lock();
            state.panic = Some(panic);
            self.stop(&mut state);
        }
    }

    /// `run` for a worker of a store: each file is a job.
    fn run_jobs(&self, me: usize, check: Check) {
        let more = 1..crate::fast_mode::store_workers();
        let mut more: Vec<_> = with_checker_at(me, |checker| {
            checker.is_stopped = Some(OfThreads::clone(&self.stopped));
            self.lock().foreign = checker.foreign_nodes.get().cloned();
            let more = more.map(|_| {
                let mut other = Box::new(checker.worker());
                other.is_stopped.clone_from(&checker.is_stopped);
                other
            });
            more.collect()
        });
        while let Some((i, _)) = self.next(me) {
            let file = self.files[i];
            with_checker_at(me, |checker| {
                #[cfg(debug_assertions)]
                if let Some(mut job) = checker.ask_random(file, &self.files) {
                    self.add_errors_for_others(usize::MAX, job.public_errors());
                    let globals = job.diagnostics.get_global_diagnostics();
                    self.lock().globals.extend(globals);
                }
                checker.begin_file(file);
                // The types of all other files are there. So another worker
                // gives no other answer: only a new store does.
                self.check_file(me, checker, i, check, true);
            });
            self.check_declarations(file);
            self.emit_file(file);
            with_checker_at(me, |checker| {
                if checker.limit_decides.get() || checker.first_file_decides {
                    checker.stop_workers("a sign in a declaration or an output");
                }
                if self.works_after_check() {
                    checker.keep_errors();
                }
                checker.end_file();
                for other in &mut more {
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
        // Their heaps hold objects that the others use.
        more.into_iter().for_each(keep_heap);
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

    /// The job of a file in a store does more than the check.
    fn works_after_check(&self) -> bool {
        self.declarations || self.emit.is_some()
    }

    /// Checks file `i`. False when it needs a new checker: an answer depends
    /// on the files that this one checked before.
    fn check_file(
        &self,
        me: usize,
        checker: &mut Checker,
        i: usize,
        check: Check,
        is_new: bool,
    ) -> bool {
        let file = self.files[i];
        let seen = if self.workers {
            // Also the errors of the start in this file.
            0
        } else {
            checker.job.diagnostics.all().len()
        };
        let globals = checker.get_global_diagnostics().len();
        checker.limit_decides.set(false);
        checker.first_file_decides = false;
        checker.cycle_decides = false;
        checker.job.hides_errors = false;
        checker.unsettled = None;
        let (diagnostics, lookups) = with_lookups(|| check(checker, file));
        let limit = checker.limit_decides.take();
        let first = std::mem::take(&mut checker.first_file_decides);
        if first && !is_new {
            return false;
        }
        if self.is_stopped() {
            // The check of the file can have ended early.
            return true;
        }
        let own = if self.workers {
            checker.job.diagnostics.get_diagnostics_for_file(file)
        } else {
            Vec::new()
        };
        let checked = Checked {
            diagnostics,
            own,
            hides_errors: checker.job.hides_errors,
        };
        // The errors do not tell each cycle.
        let has_cycle = std::mem::take(&mut checker.cycle_decides);
        let is_open = limit || first || has_cycle || checked.hides_errors;
        let mut depends_on_order = !self.workers && is_open;
        let mut asked = Vec::new();
        let mut cycles = Vec::new();
        for found in &checker.job.diagnostics.all()[seen..] {
            if let Some(place) = self.place_of(found) {
                let is_cycle = CYCLE_CODES.contains(&found.code);
                if !self.workers {
                    asked.push(place);
                    depends_on_order |= is_cycle;
                } else if is_cycle {
                    cycles.push((i, place, found.code, found.pos));
                }
            }
        }
        let is_silent = has_cycle && cycles.is_empty();
        let has_cycle = has_cycle || cycles.iter().any(|&(_, place, ..)| place == i);
        let has_sign = self.workers && (limit || first);
        let redo = |why| Stats::add_redo(|| format!("{}: {why}", source_file_file_name(file)));
        if is_silent && self.workers {
            // Go keeps what a value inside of the cycle had when the cycle
            // closed, and no error tells it. This job or another one can have
            // made that value again, without the cycle.
            depends_on_order = true;
            redo("a cycle without an error");
        } else if has_cycle
            && self.workers
            && let backwards = check_backwards(checker, file, check)
            && !is_equal(&backwards, &checked.diagnostics)
        {
            depends_on_order = true;
            redo("the errors of a cycle depend on the order");
            let only = |a: &[Diagnostic], b: &[Diagnostic]| {
                let mut only = a.iter().filter(|a| !b.iter().any(|b| equal_diagnostics(a, b)));
                only.next().map(|d| (d.code, d.pos))
            };
            Stats::add_redo(|| {
                let (a, b) = (&checked.diagnostics, &backwards);
                format!("only forwards {:?}, only backwards {:?}", only(a, b), only(b, a))
            });
        } else if has_sign && let Err(why) = self.check_alone(me, checker, i, check) {
            depends_on_order = true;
            redo(why);
        }
        let found_globals = checker.get_global_diagnostics();
        // Before the file counts as checked (`State::open`).
        if has_sign {
            self.add_errors_for_others(i, checker.job.public_errors());
        } else {
            self.add_errors_for_others(i, checker.job.shared_errors());
        }
        #[cfg(debug_assertions)]
        self.recheck(checker, depends_on_order);
        // The later work of the file is for the checker that has its types.
        with_tables(|tables| {
            let checkers = tables
                .file_associations
                .get()
                .expect("checker pool not made");
            checkers[file.file_index()].store(me, Ordering::Relaxed);
        });
        let mut state = self.lock();
        state.has_errors |= !checked.diagnostics.is_empty();
        for place in asked {
            if place != i && state.results[place].is_none() {
                state.asked[me].insert(place);
            }
        }
        state.cycles.extend(cycles);
        state.lookups.push(lookups);
        if found_globals.len() > globals {
            state.globals.extend(found_globals);
        }
        state.results[i] = Some(checked);
        state.queue.done(i);
        state.open -= 1;
        state.private += checker.private_values();
        if state.private > self.most_private && !self.is_stopped() {
            // The way of Go is faster then.
            depends_on_order = true;
            redo("too many values that only one job knows");
        }
        if depends_on_order {
            self.stop(&mut state);
        } else if state.open == 0 {
            self.done.notify_all();
        }
        true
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

    /// In a store: checks file `i` as Go does when a checker has no other file.
    /// `wait` compares the errors in the file. The error is the reason for a
    /// check of the whole program.
    fn check_alone(
        &self,
        me: usize,
        checker: &mut Checker,
        i: usize,
        check: Check,
    ) -> Result<(), &'static str> {
        let signs = {
            let mut state = self.lock();
            state.signs += 1;
            state.signs
        };
        if signs > self.most_signs || self.is_stopped() {
            return Err("a limit or the first file decides in too many files");
        }
        let mut alone = Box::new(Checker::as_go(me));
        alone.is_stopped.clone_from(&checker.is_stopped);
        let (found, _) = with_lookups(|| check(&mut alone, self.files[i]));
        // The start of `alone` has ended this for the thread.
        goport_cell::writers::begin();
        if alone.was_canceled() {
            // The pass has ended, and the program is checked again.
            return Ok(());
        }
        let errors = alone.job.diagnostics.all().iter();
        self.add_errors_for_others(i, errors.map(|error| (error, false)));
        let mut mine = checker.start_global_diagnostics();
        mine.extend(checker.get_global_diagnostics());
        let globals = alone.get_global_diagnostics();
        let is_in =
            |all: &[Diagnostic], a: &Diagnostic| all.iter().any(|b| equal_diagnostics(a, b));
        if !mine.iter().all(|error| is_in(&globals, error))
            || !globals.iter().all(|error| is_in(&mine, error))
        {
            return Err("a limit or the first file decides about an error without a file");
        }
        self.lock().alone.push((i, found));
        if self.works_after_check() {
            checker.job.outputs().others.push(alone);
        }
        Ok(())
    }

    /// In a store: true when no file needs what the job of another file knows,
    /// but for the errors that `add_later_errors` adds. The errors of a cycle can
    /// have another place in Go, and Go can lose an error of a public fact.
    /// `goes_before`: the one of `wait`.
    fn owners_agree(&self, state: &State, goes_before: impl Fn(usize, usize) -> bool) -> bool {
        let name = |i: usize| source_file_file_name(self.files[i]);
        for &(job, file, code, pos) in &state.cycles {
            if !state.cycles.contains(&(file, file, code, pos)) {
                Stats::add_redo(|| {
                    format!("{}: only {} met TS{code} at {pos}", name(file), name(job))
                });
                return false;
            }
        }
        let hidden = |e: &&LaterError| {
            let result = state.results[e.file].as_ref();
            e.is_public
                && result.is_some_and(|result| {
                    result.hides_errors && !result.own.iter().any(|own| is_same(own, &e.error))
                })
        };
        if let Some(LaterError { job, file, .. }) = state.later_errors.iter().find(hidden) {
            Stats::add_redo(|| format!("{}: hides an error that {} met", name(*file), name(*job)));
            return false;
        }
        // The emit asks for the errors again, when all files are checked.
        if options().no_emit_on_error.is_true() {
            let is_new = |e: &&LaterError| {
                let result = state.results[e.file].iter();
                let mut own = result.flat_map(|result| &result.own);
                !e.is_public && goes_before(e.file, e.job) && !own.any(|own| is_same(own, &e.error))
            };
            if let Some(LaterError { job, file, .. }) = state.later_errors.iter().find(is_new) {
                Stats::add_redo(|| format!("{}: only {} met an error", name(*file), name(*job)));
                return false;
            }
        }
        let uses = state
            .foreign
            .iter()
            .flat_map(|foreign| foreign.hidden_uses());
        for (user, file) in uses {
            let (Some(user), Some(file)) = (self.position[user], self.position[file]) else {
                continue;
            };
            if goes_before(user, file) {
                Stats::add_redo(|| format!("{}: {} uses a private member", name(file), name(user)));
                return false;
            }
        }
        true
    }

    /// The checker that Go gives each file, and the place of the file in the
    /// program.
    fn places_in_go(&self) -> Vec<(usize, usize)> {
        let mut places = vec![(0, 0); self.files.len()];
        let program = go_frontend_program().expect("a program of the command line");
        let files = held_tables(prog()).source_files.clone();
        // Not the count of threads that this pass has.
        let count = program.options().checkers.map_or(4, i64::from);
        let count = limit_checkers(count, files.len());
        let checkers = ls_program::get_checker_associations(&program, count);
        for (at, (file, checker)) in files.iter().zip(checkers).enumerate() {
            if let Some(i) = self.position[file.file_index()] {
                places[i] = (checker, at);
            }
        }
        places
    }

    /// Tests the facts of the checkers after the last file, or when the pass
    /// ends without a result (`Checker::recheck_facts`).
    #[cfg(debug_assertions)]
    fn recheck(&self, checker: &mut Checker, depends_on_order: bool) {
        let mut state = self.lock();
        if depends_on_order {
            // Nobody starts another file.
            self.stopped.store(true, Ordering::Relaxed);
        }
        let waiting: usize = state.queues.iter().map(VecDeque::len).sum();
        let waiting = waiting + state.queue.len();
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
        if self.workers && self.works_after_check() && !self.is_stopped() {
            // The last files can still find errors for others, and a limit can
            // decide there, too.
            drop(state);
            for_each_checker_parallel(|_, _| ());
            state = self.lock();
        }
        let results = self.results(state, check);
        if self.workers {
            Stats::print();
        }
        results
    }

    /// The diagnostics of each file after the last job, or None.
    fn results(
        &self,
        mut state: std::sync::MutexGuard<'_, State>,
        check: Check,
    ) -> Option<Vec<Vec<Diagnostic>>> {
        let places = std::cell::LazyCell::new(|| self.places_in_go());
        // True when one checker of Go checks both files, and `a` before `b`.
        let goes_before = |a: usize, b: usize| {
            let ((checker_a, a), (checker_b, b)) = (places[a], places[b]);
            checker_a == checker_b && a < b
        };
        let is_good = !self.is_stopped() && self.owners_agree(&state, goes_before);
        #[cfg(feature = "stress")]
        let is_good = is_good && !(self.workers && crate::fast_mode::store_checks_again());
        if !is_good || (self.emit.as_ref()).is_some_and(|emit| !emit.wait()) {
            return None;
        }
        let lookups = std::mem::take(&mut state.lookups);
        let results = state.results.iter_mut();
        let mut results: Vec<_> = results.map(|r| r.take().unwrap_or_default()).collect();
        let mut errors = std::mem::take(&mut state.later_errors);
        let foreign = state.foreign.take();
        let alone = std::mem::take(&mut state.alone);
        drop(state);
        errors.retain(|error| error.is_public || goes_before(error.job, error.file));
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
        self.add_later_errors(&mut results, errors, check);
        let results: Vec<_> = results.into_iter().map(|r| r.diagnostics).collect();
        let is_same = |(i, found): &&(usize, Vec<Diagnostic>)| is_equal(found, &results[*i]);
        if let Some(&(i, _)) = alone.iter().find(|alone| !is_same(alone)) {
            let name = source_file_file_name(self.files[i]);
            Stats::add_redo(|| format!("{name}: a limit or the first file decides"));
            return None;
        }
        lookups.iter().for_each(use_lookups);
        Some(results)
    }

    /// Adds `errors` to the results of their files, without the ones that the
    /// job of the file has found, too. A comment can turn one off, so the
    /// diagnostics of the file are made again.
    fn add_later_errors(&self, results: &mut [Checked], mut errors: Vec<LaterError>, check: Check) {
        let order = |e: &LaterError| (e.file, !e.is_public, e.job);
        stable_sort_by(&mut errors, |a, b| order(a).cmp(&order(b)));
        for errors in errors.chunk_by(|a, b| a.file == b.file) {
            let i = errors[0].file;
            let file = self.files[i];
            let mut all = DiagnosticsCollection::default();
            for error in std::mem::take(&mut results[i].own) {
                all.add(error);
            }
            let own = all.count;
            for LaterError {
                error, is_public, ..
            } in errors
            {
                if *is_public || !all.all().iter().any(|own| is_same(own, error)) {
                    all.add(error.clone());
                }
            }
            if all.count == own {
                continue;
            }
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

    /// The global diagnostics that the check found. Call it after `wait`.
    pub(super) fn globals(&self) -> Vec<Diagnostic> {
        self.lock().globals.clone()
    }
}
