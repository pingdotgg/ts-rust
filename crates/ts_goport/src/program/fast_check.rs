//! The check pass of fast mode (`crate::fast_mode::shares_files`). Not in Go.
//!
//! In Go each checker has its files before the check starts, so a checker that
//! is done waits for the others. Here it takes a file of the checker with the
//! most work left. So the files that a checker has checked before a file
//! change from run to run, but the output must not.
//!
//! The answer for a file is that of a new checker. When an import decides a
//! result, this checker has checked the import before, as one of Go does that
//! has both files. `checker/shared_rules.rs` has the rules that keep most
//! answers equal in all checkers. The other cases leave a sign:
//! - A limit, or a value or type of another file, decides a result
//!   (`Checker::limit_decides`, `Checker::first_file_decides`). Then the check
//!   stops, and a new checker checks the file. With a sign of an import there
//!   too, the next new checker checks the imports that decide and then the file
//!   (`Job::imports`). It goes on with the files that need the same imports.
//! - The order of types can give a declaration of an import another type
//!   (`Checker::doubts`). The checker goes on, but not with that import. At
//!   the end `Pass::settle` compares the type with the one that the check of
//!   the import gave. When it is another one, the files that this checker has
//!   checked since are checked again, after the import.
//! - The first file that asks for a value decides what all files get: it is
//!   part of a cycle (`Checker::cycle_decides`, also for
//!   `Checker::shares_late_members`), or the order of the types of that file
//!   is in it (`Checker::leaves_order`). Then the checker checks no other
//!   file. After the signs above too. When the program has an error, the files
//!   with a cycle are checked again at the end, each one after those that its
//!   checker checks before in Go (`Pass::cycle_jobs`).
//! - A checker reported an error in a file that it has not checked, so it does
//!   not report it again (`OtherError`).
//!
//! A private member of a class that only another file uses has no use in Go,
//! which checks the class first (`Checker::use_in_other_file`).
//!
//! Near a limit Go mostly has more than one answer. And each file that needs a
//! checker of its own takes much time. When one of the two are not few
//! (`Pass::most_limits`, `Pass::most_alone`), the pass gives no result, and the
//! caller checks the program with Go's split (`PendingCheckerGroup::wait`).
//!
//! An error can be in another file than the one that is checked. In Go it shows
//! when one checker has both files and the file with the error comes later: the
//! errors of a file are taken right after its check. Here it always shows
//! then (`Pass::add_later_errors`). The text can name the file whose check
//! reports it first. Here that of the file with the error wins, else that of
//! the first file.

use std::cmp::Reverse;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Condvar;

use super::*;
use crate::checker::SharedName;
use crate::checker::shared_rules::Doubt;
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

/// One check of files by all checkers of a program.
pub(super) struct Pass {
    files: Arc<Vec<Node>>,
    /// The position in `files` of each file that is checked, by file index.
    position: Vec<Option<usize>>,
    /// The work of each file.
    weights: Vec<u64>,
    /// The declaration diagnostics follow (`noEmit` with `declaration`).
    declarations: bool,
    /// The pass stops when a limit decides in more files than this.
    most_limits: usize,
    /// The pass stops when more files than this need a checker of their own.
    most_alone: usize,
    state: Mutex<State>,
    /// Signals that every file has its result, `State::stopped`, or a new job.
    changed: Condvar,
}

/// An error that the check of file `by` reported in `file`. The checker does
/// not report it again.
#[derive(Clone)]
struct OtherError {
    file: usize,
    by: usize,
    error: Diagnostic,
}

impl OtherError {
    /// True when the error that the check of file `i` would report can show,
    /// but this checker does not report it again.
    fn hides(&self, i: usize) -> bool {
        i == self.file || i < self.file.min(self.by)
    }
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

/// Is that one error of a file, with one text or with two?
fn is_same_error(a: &Diagnostic, b: &Diagnostic) -> bool {
    a.code == b.code && a.loc() == b.loc()
}

/// The result for a file.
#[derive(Clone, Default)]
struct Checked {
    diagnostics: Vec<Diagnostic>,
    /// The errors of the checker in the file, before a comment turns one off.
    own: Vec<Diagnostic>,
}

impl Checked {
    fn has(&self, error: &Diagnostic) -> bool {
        self.own.iter().any(|own| is_same_error(own, error))
    }
}

/// One check of a file.
struct Job {
    file: usize,
    /// It needs a new checker.
    renews: bool,
    /// The second check: the checker checks these files before, and nothing
    /// else. Go does so too, and they decide a result in this file.
    imports: Option<Vec<usize>>,
    /// The checker asks for the variances of these types before
    /// (`Pass::variance_jobs`).
    variances: Vec<SharedName>,
}

impl Job {
    /// The files of a second check in the order of Go.
    fn line(&self) -> Option<Vec<usize>> {
        let mut line = self.imports.clone()?;
        line.push(self.file);
        Some(line)
    }
}

/// A declaration of file `file` whose type is not sure (`Checker::note_doubt`).
struct OpenDoubt {
    doubt: Doubt,
    file: usize,
    /// The type that `checker` found.
    found: u64,
    checker: usize,
    /// The checker is still in use. It does not check `file`, whose check must
    /// find its own type.
    in_use: bool,
    /// The files that the checker has checked since.
    files: Vec<usize>,
}

/// The checker of a thread that is in use.
#[derive(Default)]
struct InUse {
    is_used: bool,
    /// The files that have their result from it.
    checked: Vec<Node>,
    /// It checks no other file, but can go on with `line`.
    ends: bool,
    /// The files that it has checked when these are a second check.
    line: Vec<usize>,
}

/// What a checker does after the check of a file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It checks other files.
    Go,
    /// It checks no other file.
    End,
    /// The same, and a new checker checks the file again (`State::again`).
    Again,
}

/// The types of a file whose variances can depend on what its checker has asked
/// for before (`checker::OrderedVariances`).
struct FileVariances {
    /// Those that the file asked for, without those that they need.
    starts: Vec<SharedName>,
    used: Vec<SharedName>,
    has_errors: bool,
}

/// Files are positions in `Pass::files`.
struct State {
    /// The files that no checker has started, by checker.
    queues: Vec<VecDeque<usize>>,
    /// `Split::kept`, without the started files.
    kept: Vec<usize>,
    /// The weight of each queue.
    left: Vec<u64>,
    results: Vec<Option<Checked>>,
    /// How many files have no result.
    open: usize,
    /// How many files have the sign of a limit, also with a new checker.
    limits: usize,
    /// How many files have their result from a second check or have a cycle.
    alone: usize,
    /// The files with a cycle.
    cycles: Vec<usize>,
    /// The jobs are those of `Pass::cycle_jobs`.
    checks_as_go: bool,
    /// The files with variances that depend on the order.
    variances: BTreeMap<usize, FileVariances>,
    /// `Pass::variance_jobs` has given its jobs.
    has_go_variances: bool,
    has_errors: bool,
    /// The global diagnostics that the checkers found.
    globals: Vec<Diagnostic>,
    /// The errors that each checker reported in other files, without those
    /// that the check of the file reports too.
    other_errors: Vec<Vec<OtherError>>,
    /// Those that show: `file` comes after `by`.
    later_errors: Vec<OtherError>,
    /// The private members that Go has seen in use before the end of the check
    /// of their file: the same checker has checked the file that uses it.
    used: Vec<Node>,
    /// The files of `other_errors` that nobody has started. They go first,
    /// because the result of the file can remove its errors there.
    first: Vec<usize>,
    /// The files with a sign that a new checker checks again.
    again: Vec<Job>,
    /// The files of the second check that each checker does now or has done
    /// last (`Job::line`). It can go on with a file whose line begins so.
    lines: Vec<Vec<usize>>,
    /// The checkers in use, between two runs of the pass.
    in_use: Vec<InUse>,
    doubts: Vec<OpenDoubt>,
    /// How many checkers each thread has had before the one that it has now.
    renewals: Vec<usize>,
    /// Each checked file with its checker (`renewals` and the thread) and what
    /// the checker left out in this file (`Checker::left_out`).
    left_out: Vec<((usize, usize), usize, Vec<Node>)>,
    /// `Checker::costly_nodes` of all files.
    costly_nodes: Vec<Node>,
    /// `Job::imports` of each file that has a result from a second check.
    imports: FxHashMap<usize, Vec<usize>>,
    /// The pass ends without a result.
    stopped: bool,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

impl Pass {
    pub(super) fn new(files: Arc<Vec<Node>>, split: &Split) -> Pass {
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
        let queues: Vec<_> = split.queues.iter().map(|queue| checked(queue)).collect();
        let kept = split.queues.iter().zip(&split.kept);
        Pass {
            declarations: options().no_emit.is_true() && options().get_emit_declarations(),
            most_limits: open / 128,
            most_alone: open / 64 + 8,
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
                limits: 0,
                alone: 0,
                cycles: Vec::new(),
                checks_as_go: false,
                variances: BTreeMap::new(),
                has_go_variances: false,
                has_errors: false,
                globals: Vec::new(),
                other_errors: split.queues.iter().map(|_| Vec::new()).collect(),
                later_errors: Vec::new(),
                used: Vec::new(),
                first: Vec::new(),
                again: Vec::new(),
                lines: vec![Vec::new(); split.queues.len()],
                in_use: split.queues.iter().map(|_| InUse::default()).collect(),
                doubts: Vec::new(),
                renewals: vec![0; split.queues.len()],
                left_out: Vec::new(),
                costly_nodes: Vec::new(),
                imports: FxHashMap::default(),
                stopped: false,
                panic: None,
            }),
            changed: Condvar::new(),
            files,
            position,
            weights,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next job for checker `me`. When there is none, a check that runs now
    /// can still give one: with `waits`, this waits for it.
    fn next(&self, me: usize, waits: bool) -> Option<Job> {
        let mut state = self.lock();
        loop {
            if state.stopped || state.open == 0 {
                return None;
            }
            let job = self.take(&mut state, me);
            if job.is_some() || !waits {
                return job;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Takes a job for checker `me`: a file with a sign, else the first of its
    /// own files, else the last of the checker with the most work left.
    fn take(&self, state: &mut State, me: usize) -> Option<Job> {
        // The checker with the line of a job takes that job.
        let is_for = |job: &Job, checker: usize| {
            let line = &state.lines[checker];
            !line.is_empty() && job.line().is_some_and(|files| files.starts_with(line))
        };
        let free = |job: &Job| !(0..state.lines.len()).any(|checker| is_for(job, checker));
        let jobs = state.again.iter().enumerate();
        let (mut mine, mut others): (Vec<_>, Vec<_>) = jobs.partition(|(_, job)| is_for(job, me));
        others.retain(|(_, job)| free(job));
        mine.sort_by_key(|(_, job)| job.file);
        others.sort_by_key(|(_, job)| job.file);
        if let Some(&(at, _)) = mine.first().or(others.first()) {
            let job = state.again.swap_remove(at);
            state.lines[me] = job.line().unwrap_or_default();
            return Some(job);
        }
        let errors = &state.other_errors[me];
        let doubts = state.doubts.iter();
        let doubts = doubts.filter(|doubt| doubt.in_use && doubt.checker == me);
        let can_check = |i: &usize| {
            !errors.iter().any(|other| other.hides(*i))
                && !doubts.clone().any(|doubt| doubt.file == *i)
        };
        let first = state.first.iter().find_map(|i| {
            let find = |from: usize| Some((from, state.queues[from].iter().position(|j| j == i)?));
            can_check(i).then(|| (0..state.queues.len()).find_map(find))?
        });
        let other = |from: usize| {
            let last = state.queues[from].iter().rposition(can_check);
            Some((from, last.filter(|&at| at >= state.kept[from])?))
        };
        let (from, at, renew) = if let Some((from, at)) = first {
            (from, at, false)
        } else if let Some(at) = state.queues[me].iter().position(can_check) {
            (me, at, false)
        } else if let Some((from, at)) = (0..state.queues.len())
            .filter_map(other)
            .max_by_key(|&(from, _)| state.left[from])
        {
            (from, at, false)
        } else if !state.queues[me].is_empty() {
            (me, 0, true)
        } else {
            return None;
        };
        let i = state.queues[from].remove(at)?;
        if at < state.kept[from] {
            state.kept[from] -= 1;
        }
        state.left[from] -= self.weights[i];
        state.first.retain(|&first| first != i);
        state.lines[me].clear();
        Some(Job {
            file: i,
            renews: renew,
            imports: None,
            variances: Vec::new(),
        })
    }

    /// The work of checker `me`, on its thread: checks files while there are any.
    pub(super) fn run(&self, me: usize, check: Check) {
        let mut mine = Vec::new();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut used = std::mem::take(&mut self.lock().in_use[me]);
            while let Some(job) = self.next(me, false).or_else(|| {
                self.check_declarations(std::mem::take(&mut mine));
                self.next(me, true)
            }) {
                let i = job.file;
                let files = job.line().unwrap_or_default();
                let goes_on = !used.line.is_empty() && files.starts_with(&used.line);
                let renews = job.renews || used.ends || crate::fast_mode::splits_alone();
                if used.is_used && !goes_on && renews {
                    renew_checker(me, &used.checked);
                    used = InUse::default();
                    let mut state = self.lock();
                    state.renewals[me] += 1;
                    state.other_errors[me].clear();
                    let doubts = state.doubts.iter_mut();
                    for doubt in doubts.filter(|doubt| doubt.checker == me) {
                        doubt.in_use = false;
                    }
                }
                let next = with_checker_at(me, |checker| {
                    checker.checks_again = true;
                    checker.ask_for_variances(&job.variances);
                    checker.checks_again = job.imports.is_some();
                    let done = used.line.len();
                    for &import in files[done..].iter().filter(|&&file| file != i) {
                        check(checker, self.files[import]);
                    }
                    self.check_file(me, checker, &job, check, !used.is_used || goes_on)
                });
                used.is_used = true;
                used.line = files;
                used.ends = next != Next::Go || !job.variances.is_empty();
                if next != Next::Again {
                    used.checked.push(self.files[i]);
                    if self.declarations && self.is_final(me, i) {
                        mine.push(self.files[i]);
                    }
                }
            }
            self.lock().in_use[me] = used;
        }));
        if let Err(panic) = run {
            let mut state = self.lock();
            state.panic = Some(panic);
            self.stop(&mut state);
        }
    }

    /// PERF (sched): the declaration diagnostics of `files`, which this checker
    /// has checked, while others still check. `get_declaration_diagnostics`
    /// finds them in the cache.
    fn check_declarations(&self, files: Vec<Node>) {
        for file in files {
            if !self.declarations || self.lock().has_errors {
                break;
            }
            get_declaration_diagnostics_for_file(file);
        }
    }

    fn check_file(
        &self,
        me: usize,
        checker: &mut Checker,
        job: &Job,
        check: Check,
        is_new: bool,
    ) -> Next {
        let i = job.file;
        let file = self.files[i];
        let seen = checker.diagnostics.all().len();
        let globals = checker.get_global_diagnostics().len();
        let uses = checker.uses.len();
        checker.limit_decides = false;
        checker.first_file_decides.set(false);
        checker.cycle_decides = false;
        checker.doubts.borrow_mut().clear();
        checker.left_out.clear();
        checker.costly_statements.1 = checker.costly_statements.0;
        checker.instantiation_count = 0;
        checker.stops_at_sign = !checker.checks_again;
        let diagnostics = check(checker, file);
        checker.start_instantiation_count();
        checker.stops_at_sign = false;
        let limit = checker.limit_decides;
        let first = checker.first_file_decides.get();
        if limit && !is_new || first && !checker.checks_again {
            // A checker that has checked other files can have another first
            // sign than a new one, with other imports. So only a new one
            // tells them.
            let imports = (first && is_new).then(|| {
                let deciding = checker.deciding_imports.take().into_iter();
                let mut imports: Vec<usize> = deciding
                    .filter_map(|file| self.position[file.file_index()])
                    .filter(|&import| import < i)
                    .collect();
                imports.sort_unstable();
                imports.dedup();
                imports
            });
            let mut state = self.lock();
            state.again.push(Job {
                file: i,
                renews: true,
                imports,
                variances: Vec::new(),
            });
            // Each file with a sign ends its checker, so the files at the
            // front of the queue have no checker in common now.
            state.kept[me] = 0;
            self.changed.notify_all();
            return Next::Again;
        }
        // The values of a second check have the order of this file.
        let ends = limit
            || first
            || checker.checks_again
            || checker.cycle_decides
            || checker.hides_a_limit()
            || checker.leaves_order.get()
            // The next file that needs the same type would not get the error.
            || diagnostics.iter().any(|error| error.file.is_nil());
        let has_cycle = checker.cycle_decides;
        let is_alone = has_cycle || checker.checks_again;
        let mut errors = Vec::new();
        for error in &checker.diagnostics.all()[seen..] {
            // A global diagnostic has no file.
            let place = || self.position[error.file.file_index()];
            if let Some(place) = error.file.is_some().then(place).flatten()
                && place != i
            {
                let error = error.clone();
                errors.push(OtherError {
                    file: place,
                    by: i,
                    error,
                });
            }
        }
        let used = checker.uses[uses..].iter().filter(|&&(member, user)| {
            let place = |file: Node| self.position[file.file_index()];
            let file = get_source_file_of_node(member);
            place(user) < place(file) && same_checker_in_go(user, file)
        });
        let used: Vec<Node> = used.map(|&(member, _)| member).collect();
        let own = checker.diagnostics.get_diagnostics_for_file(file);
        let checked = Checked { diagnostics, own };
        let found_globals = checker.get_global_diagnostics();
        // The later work of the file is for the checker that has its types.
        with_tables(|tables| {
            let checkers = tables
                .file_associations
                .get()
                .expect("checker pool not made");
            checkers[file.file_index()].store(me, Ordering::Relaxed);
        });
        let mut doubts = Vec::new();
        for doubt in checker.doubts.take() {
            let file = get_source_file_of_node(doubt.declaration);
            if let Some(file) = self.position[file.file_index()] {
                let found = checker.type_in_doubt(&doubt);
                doubts.push(OpenDoubt {
                    doubt,
                    file,
                    found,
                    checker: me,
                    in_use: true,
                    files: Vec::new(),
                });
            }
        }
        let (starts, used_types) = checker.take_asked_variances();
        let mut state = self.lock();
        if has_cycle && !state.checks_as_go {
            state.cycles.push(i);
        }
        if !used_types.is_empty() {
            let variances = FileVariances {
                starts,
                used: used_types,
                has_errors: !checked.diagnostics.is_empty(),
            };
            state.variances.insert(i, variances);
        }
        state.has_errors |= !checked.diagnostics.is_empty();
        state.used.extend(used);
        state.costly_nodes.append(&mut checker.costly_nodes);
        let left_out = std::mem::take(&mut checker.left_out);
        let left_out = left_out.into_iter().map(|(node, _)| node).collect();
        let id = (state.renewals[me], me);
        state.left_out.push((id, i, left_out));
        state.doubts.extend(doubts);
        let doubts = state.doubts.iter_mut();
        for doubt in doubts.filter(|doubt| doubt.in_use && doubt.checker == me) {
            doubt.files.push(i);
        }
        if let Some(imports) = &job.imports {
            state.imports.insert(i, imports.clone());
        }
        for other in errors {
            let result = &state.results[other.file];
            if result
                .as_ref()
                .is_some_and(|result| result.has(&other.error))
            {
                continue;
            }
            if result.is_none() && !state.first.contains(&other.file) {
                state.first.push(other.file);
            }
            let shows = !state.checks_as_go || same_checker_in_go(file, self.files[other.file]);
            if other.file > i && shows {
                state.later_errors.push(other.clone());
                state.has_errors = true;
            }
            state.other_errors[me].push(other);
        }
        for errors in &mut state.other_errors {
            errors.retain(|other| other.file != i || !checked.has(&other.error));
        }
        if found_globals.len() > globals {
            state.globals.extend(found_globals);
        }
        state.results[i] = Some(checked);
        state.open -= 1;
        if !state.checks_as_go {
            state.limits += usize::from(limit);
            state.alone += usize::from(is_alone);
        }
        if state.limits > self.most_limits || state.alone > self.most_alone {
            self.stop(&mut state);
        } else if state.open == 0 {
            self.changed.notify_all();
        }
        if ends { Next::End } else { Next::Go }
    }

    /// Is the result of file `i` from checker `me` the last one?
    fn is_final(&self, me: usize, i: usize) -> bool {
        let state = self.lock();
        let mut doubts = state.doubts.iter();
        !state.cycles.contains(&i) && !doubts.any(|doubt| doubt.in_use && doubt.checker == me)
    }

    /// The files for which a checker left out a part that costs so much that it
    /// can bring a statement to a limit. Takes the lists of `state`.
    fn files_with_costs_left_out(state: &mut State) -> Vec<usize> {
        let costly = std::mem::take(&mut state.costly_nodes);
        if costly.is_empty() {
            return Vec::new();
        }
        // The later files of the checker do not ask for the part again.
        let mut checkers = Vec::new();
        let mut files = Vec::new();
        for (checker, file, nodes) in std::mem::take(&mut state.left_out) {
            if nodes.iter().any(|node| costly.contains(node)) {
                checkers.push(checker);
            }
            if checkers.contains(&checker) {
                files.push(file);
            }
        }
        files
    }

    /// Compares each type that was not sure with the one that the checker of
    /// its file has. The jobs for the files whose check took another type, and
    /// for `files`.
    fn settle(
        &self,
        doubts: &[OpenDoubt],
        files: Vec<usize>,
        lines: &FxHashMap<usize, Vec<usize>>,
    ) -> Vec<Job> {
        let types: Vec<_> = doubts
            .iter()
            .map(|&OpenDoubt { doubt, file, .. }| {
                let file = self.files[file];
                send_type_checker_job_for_file(file, move |checker| checker.type_in_doubt(&doubt))
            })
            .collect();
        let mut imports: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for file in files {
            let line = lines.get(&file).cloned().unwrap_or_default();
            imports.insert(file, line);
        }
        for (doubt, own) in doubts.iter().zip(types) {
            if own.wait() == doubt.found {
                continue;
            }
            for &file in &doubt.files {
                let imports = imports.entry(file).or_default();
                imports.extend(lines.get(&doubt.file).into_iter().flatten());
                imports.push(doubt.file);
            }
        }
        let jobs = imports.into_iter().map(|(file, mut imports)| {
            imports.retain(|&import| import < file);
            imports.sort_unstable();
            imports.dedup();
            Job {
                file,
                renews: true,
                imports: Some(imports),
                variances: Vec::new(),
            }
        });
        jobs.collect()
    }

    /// The jobs for the files with an error that use a type with other
    /// variances in another file. Now they get those of Go: a checker first
    /// asks for what the files before them in the checker of Go asked for.
    fn variance_jobs(&self, state: &mut State) -> Vec<Job> {
        let has_errors = state
            .variances
            .values()
            .any(|variances| variances.has_errors);
        if std::mem::replace(&mut state.has_go_variances, true) || !has_errors {
            return Vec::new();
        }
        let varying = with_variance_tables(|tables| tables.varying());
        let varies = |variances: &FileVariances| {
            variances.has_errors && variances.used.iter().any(|name| varying.contains(name))
        };
        let files = state.variances.iter().filter(|(file, variances)| {
            // A second check has the types of its imports.
            varies(variances) && !state.imports.contains_key(*file)
        });
        let jobs = files.map(|(&file, _)| {
            let before = state.variances.range(..file);
            let before = before
                .filter(|&(&before, _)| same_checker_in_go(self.files[before], self.files[file]));
            let mut known = FxHashSet::default();
            let starts = before.flat_map(|(_, variances)| variances.starts.iter().copied());
            Job {
                file,
                renews: true,
                imports: None,
                variances: starts.filter(|&start| known.insert(start)).collect(),
            }
        });
        jobs.collect()
    }

    /// When the program has an error: the jobs that check the files with a cycle
    /// again. Another file does not change a value of a
    /// cycle, so each checker of Go is one line of these files.
    fn cycle_jobs(&self, state: &mut State) -> Vec<Job> {
        let mut files = std::mem::take(&mut state.cycles);
        if files.is_empty() || !state.has_errors {
            return Vec::new();
        }
        files.sort_unstable();
        files.dedup();
        state.checks_as_go = true;
        let jobs = files.iter().map(|&file| {
            let mut imports = files.clone();
            imports.retain(|&before| {
                before < file && same_checker_in_go(self.files[before], self.files[file])
            });
            Job {
                file,
                renews: true,
                imports: Some(imports),
                variances: Vec::new(),
            }
        });
        jobs.collect()
    }

    fn stop(&self, state: &mut State) {
        state.stopped = true;
        state.has_errors = true;
        self.changed.notify_all();
    }

    /// Waits for the check. `run_again` starts `run` for all checkers. The
    /// diagnostics of each file, or None when the program has to be checked
    /// again.
    pub(super) fn wait(&self, check: Check, run_again: impl Fn()) -> Option<Vec<Vec<Diagnostic>>> {
        let mut state = loop {
            let mut state = self.lock();
            while state.open > 0 && !state.stopped {
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if let Some(panic) = state.panic.take() {
                drop(state);
                super::resume_work_group_panic(panic);
            }
            if state.stopped {
                return None;
            }
            let mut doubts = std::mem::take(&mut state.doubts);
            let files = Self::files_with_costs_left_out(&mut state);
            let mut jobs = Vec::new();
            if !doubts.is_empty() || !files.is_empty() {
                let lines = state.imports.clone();
                drop(state);
                jobs = self.settle(&doubts, files, &lines);
                state = self.lock();
            }
            if jobs.is_empty() {
                jobs = self.cycle_jobs(&mut state);
            }
            if jobs.is_empty() {
                jobs = self.variance_jobs(&mut state);
                if jobs.len() > self.most_alone {
                    return None;
                }
            }
            if jobs.is_empty() {
                break state;
            }
            let is_again = |file: usize| jobs.iter().any(|job| job.file == file);
            // The other types are settled. The new check of a file can find
            // another type for its declarations.
            doubts.retain_mut(|doubt| {
                doubt.files.retain(|&file| !is_again(file));
                is_again(doubt.file) && !doubt.files.is_empty()
            });
            state.doubts = doubts;
            state.later_errors.retain(|other| !is_again(other.by));
            for job in &jobs {
                state.results[job.file] = None;
            }
            state.open = jobs.len();
            state.again = jobs;
            drop(state);
            run_again();
        };
        let results = state.results.iter_mut();
        let mut results: Vec<_> = results.map(|r| r.take().unwrap_or_default()).collect();
        let mut errors = std::mem::take(&mut state.later_errors);
        let used = std::mem::take(&mut state.used);
        drop(state);
        errors.retain(|other| !results[other.file].has(&other.error));
        stable_sort_by(&mut errors, |a, b| (a.file, a.by).cmp(&(b.file, b.by)));
        let mut changed: Vec<usize> = errors.iter().map(|other| other.file).collect();
        for member in used {
            let error = unused_member_error(member);
            let Some(i) = self.position[error.file.file_index()] else {
                continue;
            };
            let own = &mut results[i].own;
            let count = own.len();
            own.retain(|other| !is_same_error(other, &error));
            if own.len() < count {
                changed.push(i);
            }
        }
        changed.sort_unstable();
        changed.dedup();
        for i in changed {
            let errors = errors.iter().filter(|other| other.file == i);
            self.change_errors(&mut results[i], i, errors, check);
        }
        Some(results.into_iter().map(|r| r.diagnostics).collect())
    }

    /// Makes the diagnostics of file `i` again, from its own errors and
    /// `errors`, in the order of `OtherError::by`: a comment can turn one off.
    fn change_errors<'a>(
        &self,
        result: &mut Checked,
        i: usize,
        errors: impl Iterator<Item = &'a OtherError> + Clone,
        check: Check,
    ) {
        let file = self.files[i];
        let mut all = DiagnosticsCollection::default();
        for error in std::mem::take(&mut result.own) {
            all.add(error);
        }
        for OtherError { by, error, .. } in errors.clone() {
            let mut before = errors.clone().take_while(|other| other.by != *by);
            if !before.any(|other| is_same_error(&other.error, error)) {
                all.add(error.clone());
            }
        }
        let globals = std::mem::take(&mut result.diagnostics).into_iter();
        let mut diagnostics = with_type_checker_for_file(file, move |checker| {
            let old = std::mem::replace(&mut checker.diagnostics, all);
            let diagnostics = check(checker, file);
            checker.diagnostics = old;
            diagnostics
        });
        diagnostics.extend(globals.filter(|d| d.file.is_nil()));
        result.diagnostics = diagnostics;
    }

    /// The global diagnostics that the check found. Call it after `wait`.
    pub(super) fn globals(&self) -> Vec<Diagnostic> {
        self.lock().globals.clone()
    }
}
