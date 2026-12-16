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

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::sync::Condvar;

use super::*;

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
    /// The checker of each program file in Go (`same_checker_in_go`).
    pub(super) go_checkers: Vec<usize>,
    threads: Threads,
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
    pub(super) fn new(
        weights: Vec<u64>,
        imports: &[Vec<usize>],
        go_checkers: Vec<usize>,
        count: usize,
    ) -> Split {
        let mut queues = vec![Vec::new(); count];
        let mut kept = vec![0; count];
        if let Some(seed) = crate::fast_mode::random_split() {
            let mut random = seed;
            let mut files: Vec<usize> = (0..weights.len()).collect();
            files.sort_by_cached_key(|_| next_random(&mut random));
            for file in files {
                queues[next_random(&mut random) as usize % count].push(file);
            }
            return Split {
                queues,
                kept,
                weights,
                go_checkers,
                threads: Threads::default(),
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
            let rank = |&file: &usize| match weights[file] {
                weight if deep.contains(&file) => (0, Reverse(weight)),
                weight if weight > share / 200 => (1, Reverse(weight)),
                _ => (2, Reverse(0)),
            };
            queue.sort_by_cached_key(rank);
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
            go_checkers,
            threads: Threads::default(),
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

/// The errors of a cycle. A checker reports a cycle where it enters it, so
/// the place depends on the files that it checked before.
const CYCLE_CODES: [i32; 12] = [
    1062, 2303, 2310, 2313, 2456, 2502, 2506, 2577, 2716, 7022, 7023, 7024,
];

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// The work of each file.
    weights: Vec<u64>,
    /// The declaration diagnostics follow (`noEmit` with `declaration`).
    declarations: bool,
    state: Mutex<State>,
    /// Signals that every file has its result, or `State::stopped`.
    done: Condvar,
}

/// Files are positions in `Pass::files`.
struct State {
    /// The files that no checker has started, by checker.
    queues: Vec<VecDeque<usize>>,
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
    /// The files in which each checker reported an error before their check, or
    /// gave a declaration a value that their own check can give another one.
    asked: Vec<FxHashSet<usize>>,
    /// The pass ends without a result.
    stopped: bool,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

impl Pass {
    pub(super) fn new(files: Arc<Vec<Node>>, split: &Split) -> Pass {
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
        let queues: Vec<_> = split.queues.iter().map(|queue| checked(queue)).collect();
        let kept = split.queues.iter().zip(&split.kept);
        Pass {
            declarations: options().no_emit.is_true() && options().get_emit_declarations(),
            state: Mutex::new(State {
                kept: kept
                    .map(|(queue, &kept)| checked(&queue[..kept]).len())
                    .collect(),
                left: queues
                    .iter()
                    .map(|queue| queue.iter().map(|&i| weights[i]).sum())
                    .collect(),
                queues,
                results,
                open,
                has_errors: false,
                globals: Vec::new(),
                asked: vec![FxHashSet::default(); split.queues.len()],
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
    /// So it is with a value that has the order of another file.
    fn next(&self, me: usize) -> Option<(usize, bool)> {
        let mut state = self.lock();
        if state.stopped {
            return None;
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
        let mut mine = Vec::new();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // True until the checker has checked a file.
            let mut is_new = true;
            let mut again = Vec::new();
            loop {
                if self.checks_again_now(me, &again) {
                    renew_checker(me);
                    is_new = false;
                    self.check_again(me, std::mem::take(&mut again), check, &mut mine);
                }
                let Some((i, renews)) = self.next(me) else {
                    break;
                };
                if !is_new && (renews || with_checker_at(me, |checker| checker.leaves_order.get()))
                {
                    renew_checker(me);
                }
                is_new = false;
                if with_checker_at(me, |checker| self.check_file(me, checker, i, check)) {
                    mine.push(self.files[i]);
                } else {
                    let imports = with_checker_at(me, |checker| checker.deciding_imports.take());
                    again.push((i, imports));
                }
            }
            // PERF (sched): the declaration diagnostics of this checker's
            // files, while others still check. `get_declaration_diagnostics`
            // finds them in the cache.
            for file in mine {
                if !self.declarations || self.lock().has_errors {
                    break;
                }
                get_declaration_diagnostics_for_file(file);
            }
        }));
        if let Err(panic) = run {
            let mut state = self.lock();
            state.panic = Some(panic);
            self.stop(&mut state);
        }
    }

    /// Is it time for the second checks of checker `me`?
    ///
    // PERF: they need a new checker, which makes the types again: 3 G
    // instructions in t3-server. The files that only this checker takes need
    // the same types (`Split::kept`), so their second checks wait for each
    // other: t3-server 121 to 88 G instructions, 16.0 to 4.2 s.
    fn checks_again_now(&self, me: usize, again: &[(usize, Vec<Node>)]) -> bool {
        let state = self.lock();
        !again.is_empty() && !state.stopped && state.kept[me] == 0
    }

    /// The second checks of files with a sign, by a new checker, in program
    /// order. The imports that decide come first, as in Go. Another checker
    /// has their results.
    fn check_again(
        &self,
        me: usize,
        again: Vec<(usize, Vec<Node>)>,
        check: Check,
        mine: &mut Vec<Node>,
    ) {
        // True for a file of `again`, false for an import.
        let mut files = std::collections::BTreeMap::new();
        for (i, imports) in again {
            for import in imports {
                if let Some(import) = self.position[import.file_index()].filter(|&at| at < i) {
                    files.entry(import).or_insert(false);
                }
            }
            files.insert(i, true);
        }
        with_checker_at(me, |checker| {
            checker.checks_again = true;
            for (i, is_again) in files {
                if is_again {
                    self.check_file(me, checker, i, check);
                    mine.push(self.files[i]);
                } else {
                    check(checker, self.files[i]);
                }
            }
            checker.checks_again = false;
        });
    }

    /// Checks file `i`. False when it needs a second check: an answer depends
    /// on the files that this checker checked before.
    fn check_file(&self, me: usize, checker: &mut Checker, i: usize, check: Check) -> bool {
        let file = self.files[i];
        let seen = checker.diagnostics.all().len();
        let globals = checker.get_global_diagnostics().len();
        checker.limit_decides = false;
        checker.first_file_decides.set(false);
        let diagnostics = check(checker, file);
        let disturbed = checker.disturbed_files.take().into_iter();
        let disturbed = disturbed.filter_map(|file| self.position[file.file_index()]);
        self.lock().asked[me].extend(disturbed);
        if checker.first_file_decides.get() && !checker.checks_again {
            return false;
        }
        let mut depends_on_order = checker.limit_decides || checker.first_file_decides.get();
        let mut asked = Vec::new();
        for found in &checker.diagnostics.all()[seen..] {
            // A global diagnostic has no file.
            let place = || self.position[found.file.file_index()];
            if let Some(place) = found.file.is_some().then(place).flatten() {
                depends_on_order |= CYCLE_CODES.contains(&found.code);
                asked.push(place);
            }
        }
        let found_globals = checker.get_global_diagnostics();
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
        if found_globals.len() > globals {
            state.globals.extend(found_globals);
        }
        state.results[i] = Some(diagnostics);
        state.open -= 1;
        if depends_on_order {
            self.stop(&mut state);
        } else if state.open == 0 {
            self.done.notify_all();
        }
        true
    }

    fn stop(&self, state: &mut State) {
        state.stopped = true;
        state.has_errors = true;
        self.done.notify_all();
    }

    /// Waits for the check. The diagnostics of each file, or None when they
    /// can depend on the order of the files.
    pub(super) fn wait(&self) -> Option<Vec<Vec<Diagnostic>>> {
        let mut state = self.lock();
        while state.open > 0 && !state.stopped {
            state = self
                .done
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if let Some(panic) = state.panic.take() {
            drop(state);
            std::panic::resume_unwind(panic);
        }
        if state.stopped {
            return None;
        }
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
