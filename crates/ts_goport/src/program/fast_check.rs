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
//! depend on other files. But a checker of Go can enter a cycle in another
//! file first, or at another place. So a store tests for each file with such
//! an error whether that shows (`is_same_backwards`, `owners_agree`), and only
//! then the pass gives no result.
//!
//! A job of a store can find errors in other files. After the last job they go
//! to the results of their files (`Pass::add_later_errors`).

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::sync::Condvar;

use super::file_queue::FileQueue;
use super::*;
use crate::checker::file_job::CYCLE_CODES;
use crate::checker::store_stats::Stats;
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

/// The result for a file.
#[derive(Clone, Default)]
struct Checked {
    diagnostics: Vec<Diagnostic>,
    /// In a store: the errors of the job in the file, before a comment turns
    /// one off.
    own: Vec<Diagnostic>,
}

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// The work of each file.
    weights: Vec<u64>,
    /// The declaration diagnostics follow (`noEmit` with `declaration`).
    declarations: bool,
    /// The checkers are workers of one start.
    workers: bool,
    state: Mutex<State>,
    /// Signals that every file has its result, or `State::stopped`.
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
    later_errors: Vec<(usize, Diagnostic)>,
    /// The pass ends without a result.
    stopped: bool,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

impl Pass {
    pub(super) fn new(files: Arc<Vec<Node>>, split: &Split, workers: bool) -> Pass {
        let tables = held_tables(prog());
        let order = &tables.source_files;
        let mut position = vec![None; tables.file_id_limit()];
        let mut results = vec![Some(Checked::default()); files.len()];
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
                results = vec![Some(Checked::default()); files.len()];
                for &i in &all {
                    results[i] = None;
                }
                FileQueue::fixed(all, files.len())
            } else {
                FileQueue::new(all, weights.clone(), &imports, split.queues.len())
            };
            queues.clear();
        }
        Pass {
            declarations: options().no_emit.is_true() && options().get_emit_declarations(),
            workers,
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
                stopped: false,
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

    /// The next file for checker `me`: the first of its own, else the last of
    /// the checker with the most work left. True when it needs a new checker.
    ///
    /// The errors of a file must come from a checker that reported none in it
    /// before. A type of the file that another file asks for first can have
    /// other errors, and in Go they show only when one checker has both files.
    fn next(&self, me: usize) -> Option<(usize, bool)> {
        let mut state = self.lock();
        if state.stopped {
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
        let mut more: Vec<_> =
            with_checker_at(me, |c| more.map(|_| Box::new(c.worker())).collect());
        while let Some((i, _)) = self.next(me) {
            let file = self.files[i];
            with_checker_at(me, |checker| {
                checker.begin_file(file);
                // The types of all other files are there. So another worker
                // gives no other answer: only a new store does.
                self.check_file(me, checker, i, check, true);
            });
            self.check_declarations(file);
            with_checker_at(me, |checker| {
                if self.declarations {
                    self.add_errors_for_others(&checker.job, i, false);
                }
                checker.end_file();
                for other in &mut more {
                    std::mem::swap(checker, other);
                }
            });
        }
        // Their heaps hold objects that the others use.
        std::mem::forget(more);
    }

    // PERF (sched): the declaration diagnostics of a file that this checker
    // has checked, while others still check. `get_declaration_diagnostics`
    // finds them in the cache.
    fn check_declarations(&self, file: Node) {
        if self.declarations && !self.lock().has_errors {
            get_declaration_diagnostics_for_file(file);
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
        let seen = checker.job.diagnostics.all().len();
        let globals = checker.get_global_diagnostics().len();
        checker.limit_decides = false;
        checker.first_file_decides = false;
        let diagnostics = check(checker, file);
        if checker.first_file_decides && !is_new {
            return false;
        }
        let own = if self.workers {
            checker.job.diagnostics.get_diagnostics_for_file(file)
        } else {
            Vec::new()
        };
        let checked = Checked { diagnostics, own };
        let mut depends_on_order = checker.limit_decides || checker.first_file_decides;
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
        if !depends_on_order && cycles.iter().any(|cycle| cycle.1 == i) {
            depends_on_order = !self.is_same_backwards(checker, i, check, &checked);
        }
        let found_globals = checker.get_global_diagnostics();
        // Before the file counts as checked (`State::open`).
        self.add_errors_for_others(&checker.job, i, true);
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
        if found_globals.len() > globals {
            state.globals.extend(found_globals);
        }
        state.results[i] = Some(checked);
        state.queue.done(i);
        state.open -= 1;
        if depends_on_order {
            Stats::add_redo(|| {
                let (limit, first) = (checker.limit_decides, checker.first_file_decides);
                let name = source_file_file_name(file);
                format!("{name}: a limit {limit}, the first file {first}, or a cycle")
            });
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

    /// The job of file `i` has found errors for other files. `of_statements`:
    /// also the ones that do not belong to a public fact, for a file that comes
    /// later.
    fn add_errors_for_others(&self, job: &FileJob, i: usize, of_statements: bool) {
        let mut errors = Vec::new();
        for (error, is_public) in job.shared_errors() {
            if let Some(place) = self.place_of(error)
                && (is_public && place != i || of_statements && place > i)
            {
                errors.push((place, error.clone()));
            }
        }
        if !errors.is_empty() {
            let mut state = self.lock();
            state.has_errors = true;
            state.later_errors.extend(errors);
        }
    }

    /// In a store: true when file `i` has the same errors when it is checked
    /// from its last statement to the first. A new worker does it, so it enters
    /// each cycle again, and most of them at another place.
    fn is_same_backwards(
        &self,
        checker: &Checker,
        i: usize,
        check: Check,
        checked: &Checked,
    ) -> bool {
        let file = self.files[i];
        let diagnostics = &checked.diagnostics;
        let mut other = Box::new(checker.worker());
        other.begin_file_again(file, &checker.job);
        other.job.backwards = true;
        let found = check(&mut other, file);
        self.add_errors_for_others(&other.job, i, false);
        // Its heap holds objects that the others use.
        std::mem::forget(other);
        found.len() == diagnostics.len()
            && found
                .iter()
                .zip(diagnostics)
                .all(|(a, b)| equal_diagnostics(a, b))
    }

    /// In a store: true when the job of each file met each error of a cycle
    /// that another job met there. Else the error is in the file only when one
    /// checker of Go has both files.
    fn owners_agree(state: &State) -> bool {
        (state.cycles.iter()).all(|&(_, file, code, pos)| {
            let agrees = state.cycles.contains(&(file, file, code, pos));
            if !agrees {
                Stats::add_redo(|| format!("file {file}: only others met TS{code} at {pos}"));
            }
            agrees
        })
    }

    /// Tests the facts of the checkers after the last file, or when the pass
    /// ends without a result (`Checker::recheck_facts`).
    #[cfg(debug_assertions)]
    fn recheck(&self, checker: &mut Checker, depends_on_order: bool) {
        let mut state = self.lock();
        // Nobody starts another file.
        state.stopped |= depends_on_order;
        let waiting: usize = state.queues.iter().map(VecDeque::len).sum();
        let waiting = waiting + state.queue.len();
        let is_last = state.open == waiting + 1 && (waiting == 0 || state.stopped);
        drop(state);
        checker.recheck_facts(is_last);
    }

    fn stop(&self, state: &mut State) {
        state.stopped = true;
        state.has_errors = true;
        self.done.notify_all();
    }

    /// Waits for the check. The diagnostics of each file, or None when they
    /// can depend on the order of the files.
    pub(super) fn wait(&self, check: Check) -> Option<Vec<Vec<Diagnostic>>> {
        let mut state = self.lock();
        while state.open > 0 && !state.stopped {
            state = self
                .done
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if self.workers && self.declarations && !state.stopped {
            // The declarations of the last files can have errors for others.
            drop(state);
            for_each_checker_parallel(|_, _| ());
            state = self.lock();
        }
        if let Some(panic) = state.panic.take() {
            drop(state);
            std::panic::resume_unwind(panic);
        }
        let is_good = !state.stopped && Self::owners_agree(&state);
        if self.workers {
            Stats::print();
        }
        if !is_good {
            return None;
        }
        let results = state.results.iter_mut();
        let mut results: Vec<_> = results.map(|r| r.take().unwrap_or_default()).collect();
        let errors = std::mem::take(&mut state.later_errors);
        drop(state);
        self.add_later_errors(&mut results, errors, check);
        Some(results.into_iter().map(|r| r.diagnostics).collect())
    }

    /// Adds `errors` to the results of their files, without the ones that the
    /// job of the file has found, too. A comment can turn one off, so the
    /// diagnostics of the file are made again.
    fn add_later_errors(
        &self,
        results: &mut [Checked],
        mut errors: Vec<(usize, Diagnostic)>,
        check: Check,
    ) {
        stable_sort_by(&mut errors, |a, b| a.0.cmp(&b.0));
        for errors in errors.chunk_by(|a, b| a.0 == b.0) {
            let i = errors[0].0;
            let file = self.files[i];
            let mut all = DiagnosticsCollection::default();
            for error in std::mem::take(&mut results[i].own) {
                all.add(error);
            }
            let own = all.count;
            for (_, error) in errors {
                all.add(error.clone());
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
