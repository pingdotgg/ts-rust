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
//! depend on other files. The pass gives no result when
//! - a limit or the first file that asks decides an answer. Then all workers
//!   end at their next statement (`Checker::is_stopped`);
//! - the errors of a cycle depend on the order: a checker of Go can enter it in
//!   another file first, or at another place (`is_same_backwards`,
//!   `owners_agree`);
//! - a file has other errors when Go checks it after another file, with the same
//!   checker: the check of that file finds an error in this one, or it uses a
//!   private member (`goes_before`);
//! - a worker has a panic. The second check has it too, or the first one came
//!   from the types of two workers that do not fit together.

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::sync::Condvar;

use super::file_jobs::FileJobs;
use super::file_queue::FileQueue;
use super::*;
use crate::checker::file_job::ForeignNodes;
use crate::checker::store_stats::Stats;
use crate::checker::worker::keep_heap;
use crate::emitter::program_emit::PrintedFile;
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
    /// The program files that each file imports.
    imports: Vec<Vec<usize>>,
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
                imports,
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

/// The errors of a cycle. A checker reports a cycle where it enters it, so
/// the place depends on the files that it checked before.
const CYCLE_CODES: [i32; 12] = [
    1062, 2303, 2310, 2313, 2456, 2502, 2506, 2577, 2716, 7022, 7023, 7024,
];

/// In a store: checks `file` from its last statement to the first, in the job
/// of `checker`. A new worker does it, so it enters each cycle again, and most
/// of them at another place. It stays there (`Outputs::other_order`).
pub(super) fn check_backwards(checker: &mut Checker, file: Node, check: Check) -> Vec<Diagnostic> {
    let mut other = Box::new(checker.worker());
    other.is_stopped.clone_from(&checker.is_stopped);
    other.begin_file(file);
    other.job.backwards = true;
    let (diagnostics, _) = with_lookups(|| check(&mut other, file));
    checker.job.outputs().other_order = Some(other);
    diagnostics
}

pub(super) fn same_diagnostics(a: &[Diagnostic], b: &[Diagnostic]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal_diagnostics(a, b))
}

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// The work of each file.
    weights: Vec<u64>,
    /// The declaration diagnostics follow (`noEmit` or `noEmitOnError` with
    /// `declaration`).
    declarations: bool,
    /// The checkers are workers of one start.
    workers: bool,
    /// The pass ends without a result.
    stopped: OfThreads<AtomicBool>,
    /// The emit of each file follows its check, in its job.
    pub(super) emit: Option<OfThreads<FileJobs<PrintedFile>>>,
    state: Mutex<State>,
    /// Signals that every file has its result, or `stopped`.
    done: Condvar,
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
    results: Vec<Option<Vec<Diagnostic>>>,
    /// How many files have no result.
    open: usize,
    has_errors: bool,
    /// The global diagnostics that the checkers found.
    globals: Vec<Diagnostic>,
    /// The files in which each checker reported an error before their check.
    /// None in a store: there each file has an own job.
    asked: Vec<FxHashSet<usize>>,
    /// In a store, the errors in the files that are checked: the file of the job
    /// that found it, the file with the error, the code and the position.
    errors: FxHashSet<(usize, usize, i32, i32)>,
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
        let mut results = vec![Some(Vec::new()); files.len()];
        let mut open = 0;
        for (i, &file) in files.iter().enumerate() {
            if !skip_type_checking(file, false) {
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
                    let before = split.imports[at].iter().filter(|&&import| import < at);
                    imports[i] = before
                        .filter_map(|&import| checked(order[import]))
                        .collect();
                }
            }
            let all: Vec<usize> = order.iter().filter_map(|&file| checked(file)).collect();
            queue = if let Some(all) = test_order(all.clone(), &files, &weights) {
                // A test can leave files out.
                open = all.len();
                results = vec![Some(Vec::new()); files.len()];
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
                errors: FxHashSet::default(),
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
            more.map(|_| Box::new(checker.worker())).collect()
        });
        while let Some((i, _)) = self.next(me) {
            let file = self.files[i];
            with_checker_at(me, |checker| {
                #[cfg(debug_assertions)]
                checker.ask_random(file, &self.files);
                checker.begin_file(file);
                // The types of all other files are there. So another worker
                // gives no other answer: only a new store does.
                self.check_file(me, checker, i, check, true);
            });
            self.check_declarations(file);
            self.emit_file(file);
            with_checker_at(me, |checker| {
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
        if self.declarations && !self.lock().has_errors {
            with_lookups(|| get_declaration_diagnostics_for_file(file));
        }
    }

    /// Prints the outputs of `file` in its job, after its check.
    fn emit_file(&self, file: Node) {
        if let Some(emit) = self.emit.as_ref().filter(|_| !self.is_stopped()) {
            // Then nothing is emitted (Go `HandleNoEmitOptions`).
            let skip = options().no_emit_on_error.is_true() && self.lock().has_errors;
            if !emit.run_in_job(file, skip) {
                self.stop(&mut self.lock());
            }
        }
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
        checker.limit_decides = false;
        checker.first_file_decides = false;
        checker.cycle_decides = false;
        let (diagnostics, lookups) = with_lookups(|| check(checker, file));
        if checker.first_file_decides && !is_new {
            return false;
        }
        if self.is_stopped() {
            // The check of the file can have ended early.
            return true;
        }
        // The errors do not tell each cycle.
        let has_cycle = std::mem::take(&mut checker.cycle_decides);
        let mut depends_on_order =
            checker.limit_decides || checker.first_file_decides || has_cycle && !self.workers;
        let mut asked = Vec::new();
        let mut errors = Vec::new();
        for found in &checker.job.diagnostics.all()[seen..] {
            // A global diagnostic has no file.
            let place = || self.position[found.file.file_index()];
            if let Some(place) = found.file.is_some().then(place).flatten() {
                if self.workers {
                    errors.push((i, place, found.code, found.pos));
                } else {
                    asked.push(place);
                    depends_on_order |= CYCLE_CODES.contains(&found.code);
                }
            }
        }
        let is_own_cycle = |&(_, place, code, _): &_| place == i && CYCLE_CODES.contains(&code);
        if !depends_on_order && (has_cycle || errors.iter().any(is_own_cycle)) {
            let again = check_backwards(checker, file, check);
            depends_on_order = !same_diagnostics(&again, &diagnostics);
            if depends_on_order {
                let name = source_file_file_name(file);
                Stats::add_redo(|| format!("{name}: the errors of a cycle depend on the order"));
            }
        }
        let found_globals = checker.get_global_diagnostics();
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
        state.has_errors |= !diagnostics.is_empty();
        for place in asked {
            if place != i && state.results[place].is_none() {
                state.asked[me].insert(place);
            }
        }
        state.errors.extend(errors);
        state.lookups.push(lookups);
        if found_globals.len() > globals {
            state.globals.extend(found_globals);
        }
        state.results[i] = Some(diagnostics);
        state.queue.done(i);
        state.open -= 1;
        if depends_on_order {
            self.stop(&mut state);
        } else if state.open == 0 {
            self.done.notify_all();
        }
        true
    }

    /// In a store: true when no file needs what the job of another file knows.
    /// The errors of a cycle can have another place in Go. All other errors in
    /// a file show in Go when the check of an earlier file finds them, too.
    fn owners_agree(&self, state: &State) -> bool {
        let places = std::cell::LazyCell::new(|| self.places_in_go());
        let goes_before = |a: usize, b: usize| {
            let ((checker_a, a), (checker_b, b)) = (places[a], places[b]);
            checker_a == checker_b && a < b
        };
        let name = |i: usize| source_file_file_name(self.files[i]);
        for &(job, file, code, pos) in &state.errors {
            if !state.errors.contains(&(file, file, code, pos))
                && (CYCLE_CODES.contains(&code)
                    // The emit asks a second time, when both are checked.
                    || options().no_emit_on_error.is_true()
                    || goes_before(job, file))
            {
                Stats::add_redo(|| {
                    format!("{}: only {} met TS{code} at {pos}", name(file), name(job))
                });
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
        let checkers = Some(program.options().checkers.map_or(4, i64::from));
        let count = checker_count_of(false, checkers, files.len(), Default::default);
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
    pub(super) fn wait(&self) -> Option<Vec<Vec<Diagnostic>>> {
        let mut state = self.lock();
        while state.open > 0 && !self.is_stopped() {
            state = self
                .done
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if let Some(panic) = state.panic.take() {
            drop(state);
            std::panic::resume_unwind(panic);
        }
        if self.workers && self.declarations && !self.is_stopped() {
            // A limit can also decide in the declarations of the last files.
            drop(state);
            for_each_checker_parallel(|_, _| ());
            state = self.lock();
        }
        let is_good = !self.is_stopped() && self.owners_agree(&state);
        #[cfg(feature = "stress")]
        let is_good = is_good && !(self.workers && crate::fast_mode::store_checks_again());
        if self.workers {
            Stats::print();
        }
        drop(state);
        if !is_good || (self.emit.as_ref()).is_some_and(|emit| !emit.wait()) {
            return None;
        }
        let mut state = self.lock();
        std::mem::take(&mut state.lookups)
            .iter()
            .for_each(use_lookups);
        let results = state.results.iter_mut();
        Some(
            results
                .map(|result| result.take().unwrap_or_default())
                .collect(),
        )
    }

    /// The global diagnostics that the check found. Call it after `wait`.
    pub(super) fn globals(&self) -> Vec<Diagnostic> {
        self.lock().globals.clone()
    }
}
