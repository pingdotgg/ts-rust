//! A thread of the store waits for variances that another one computes now, and
//! it helps.
//!
//! The variances of types that refer to each other are computed together and go
//! out together (`Checker::settle_variances`). That can take long: 100 ms for 13
//! classes of zod. All files that use them ask at about the same time, and
//! without this each thread computes all of them (playwright: 14 threads, 0.7 s
//! of CPU time). Other facts are short, so for them nobody waits.
//!
//! No circle of threads can wait for each other: a thread waits only when it
//! computes no variances itself.
// PORT: not in Go, whose checkers share no variances.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use super::relater_p2::{AskedTable, OpenMarker, OpenVariances, OrderTest, Others};
use crate::prelude::*;

/// Then the thread computes them, too. Nothing takes so long, so this only makes
/// sure that a mistake here is no hang.
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// A thread that waits looks so often if the pass has ended: another thread has
/// a panic, and nobody computes these variances any more.
const LOOK: Duration = Duration::from_millis(50);

/// A circle with fewer types gets no help.
const LARGE_CIRCLE: usize = 4;

/// `tsc -b` checks more than one program at a time, and their files can be the
/// same. So a symbol is in work only for the program of the checker, which has the
/// types for it. A thread that ends in the middle leaves its entries, and nobody
/// asks for its program again.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Work {
    symbol: SymbolId,
    /// `GoProgram::id`.
    program: u32,
    thread: ThreadId,
}

struct InWork {
    /// Few: each thread has the types of its circle.
    symbols: Vec<Work>,
    /// The tests that need help.
    tests: Vec<Arc<CircleTests>>,
    /// How many threads wait for a change.
    waiting: usize,
}

static IN_WORK: Mutex<InWork> = Mutex::new(InWork {
    symbols: Vec::new(),
    tests: Vec::new(),
    waiting: 0,
});
static CHANGED: Condvar = Condvar::new();

type Lock = MutexGuard<'static, InWork>;

fn in_work() -> Lock {
    IN_WORK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Until another thread calls `tell`, or this time is over.
fn wait(mut all: Lock, longest: Duration) -> Lock {
    all.waiting += 1;
    let woken = CHANGED.wait_timeout(all, longest);
    let mut all = woken.unwrap_or_else(PoisonError::into_inner).0;
    all.waiting -= 1;
    all
}

fn tell(all: &InWork) {
    if all.waiting > 0 {
        CHANGED.notify_all();
    }
}

/// The proof that a circle of types has these variances in each order: two rounds
/// of `Checker::is_right_variance`. Each thread can make each part of it.
pub(super) struct CircleTests {
    /// `Work::program`.
    program: u32,
    group: Vec<VarianceStackEntry>,
    found: Vec<List<VarianceFlags>>,
    /// The marker types that the job of the circle knows from before
    /// (`Checker::is_marker_pair`).
    markers: Vec<OpenMarker>,
    /// `OpenVariances::tables` of that job.
    tables: Vec<AskedTable>,
    /// `OpenVariances::needed` of the threads that have helped.
    needed: Mutex<Vec<AskedTable>>,
    /// `OpenVariances::others` of these threads.
    others: Mutex<Others>,
    /// The most comparisons in one part.
    size: i32,
    next: AtomicUsize,
    has_failed: AtomicBool,
    /// How many other threads make a part now. It changes only with the lock.
    helpers: AtomicUsize,
    /// The parts that no helper can make: the test has read something that the
    /// helper computes now, and that says nothing about the circle.
    for_owner: Mutex<Vec<usize>>,
}

/// A thread that helps. At the end it goes away, also when it has a panic.
struct Helper<'a>(&'a CircleTests);

impl Drop for Helper<'_> {
    fn drop(&mut self) {
        let me = thread::current().id();
        let mut all = in_work();
        if thread::panicking() {
            self.0.has_failed.store(true, Relaxed);
        }
        all.symbols.retain(|it| it.thread != me);
        self.0.helpers.fetch_sub(1, Relaxed);
        tell(&all);
    }
}

impl CircleTests {
    pub fn new(
        program: u32,
        group: &[VarianceStackEntry],
        found: &[List<VarianceFlags>],
        job: &OpenVariances,
    ) -> Self {
        Self {
            program,
            group: group.to_vec(),
            found: found.to_vec(),
            markers: job.markers.clone(),
            tables: job.tables.clone(),
            needed: Mutex::default(),
            others: Mutex::default(),
            size: 0,
            next: AtomicUsize::new(0),
            has_failed: AtomicBool::new(false),
            helpers: AtomicUsize::new(0),
            for_owner: Mutex::default(),
        }
    }

    fn has_next(&self) -> bool {
        self.next.load(Relaxed) < 2 * self.group.len() && !self.has_failed.load(Relaxed)
    }
}

/// What a job knows about its file that a test for another job must not change
/// (`Checker::forget_signs`).
struct Signs {
    limit_decides: bool,
    first_file_decides: bool,
    has_open_order: bool,
    cycle_decides: bool,
    hides_errors: bool,
    unsettled: Option<Box<super::shared_rules::Unsettled>>,
    open_imports: FxHashSet<Node>,
    own_order_decides: bool,
    firsts: super::job_order::Firsts,
    early_signs: Option<crate::switch::OfThreads<super::job_order::EarlySigns>>,
}

impl Checker {
    /// This checker needs the variances of `symbol`, and it has none. True when
    /// another thread has computed them meanwhile. Else it has to compute them, and
    /// then to call `end_variances`.
    pub(super) fn begin_variances(&mut self, symbol: SymbolId) -> bool {
        if !self.has_frames() || crate::fast_mode::is_one_thread() {
            return false;
        }
        let work = Work {
            symbol,
            program: self.program.id,
            thread: thread::current().id(),
        };
        let is_same = |it: &Work| (it.symbol, it.program) == (symbol, work.program);
        let mut all = in_work();
        if self.open_variances.in_work == 0 {
            let slot = self.find_variance_links(symbol).variances();
            let start = Instant::now();
            loop {
                if slot.ready().is_some() {
                    return true;
                }
                let is_in_work = all.symbols.iter().any(is_same);
                let left = LONGEST_WAIT.saturating_sub(start.elapsed());
                if !is_in_work || left.is_zero() || self.is_canceled() {
                    break;
                }
                let mut tests = all.tests.iter();
                let tests = tests.find(|it| it.program == work.program && it.has_next());
                all = match tests.filter(|_| self.variance_stack.is_empty()).cloned() {
                    Some(tests) => self.help_with_variances(&tests, all),
                    None => wait(all, left.min(LOOK)),
                };
            }
        }
        self.open_variances.in_work += 1;
        if !all.symbols.contains(&work) {
            all.symbols.push(work);
        }
        false
    }

    /// The end of a computation after `begin_variances`.
    pub(super) fn end_variances(&mut self, symbol: SymbolId) {
        if self.open_variances.in_work == 0 {
            return;
        }
        self.open_variances.in_work -= 1;
        let is_last = self.open_variances.in_work == 0;
        // The others of its circle can still be open.
        if is_last
            || self
                .find_variance_links(symbol)
                .variances()
                .ready()
                .is_some()
        {
            let me = thread::current().id();
            let mut all = in_work();
            (all.symbols).retain(|it| it.thread != me || !is_last && it.symbol != symbol);
            tell(&all);
        }
    }

    /// Makes parts of the proof for the thread that needs it.
    #[cold]
    fn help_with_variances(&mut self, tests: &CircleTests, all: Lock) -> Lock {
        tests.helpers.fetch_add(1, Relaxed);
        drop(all);
        let helper = Helper(tests);
        // So nothing in here waits.
        self.open_variances.in_work += 1;
        let signs = self.take_signs();
        let markers = std::mem::replace(&mut self.open_variances.markers, tests.markers.clone());
        let tables = std::mem::replace(&mut self.open_variances.tables, tests.tables.clone());
        let needed = std::mem::take(&mut self.open_variances.needed);
        let others = std::mem::take(&mut self.open_variances.others);
        self.make_tests(tests, true);
        self.open_variances.markers = markers;
        self.open_variances.tables = tables;
        let needed = std::mem::replace(&mut self.open_variances.needed, needed);
        let mut all_needed = tests.needed.lock().unwrap_or_else(PoisonError::into_inner);
        all_needed.extend(needed);
        drop(all_needed);
        let others = std::mem::replace(&mut self.open_variances.others, others);
        let mut all_others = tests.others.lock().unwrap_or_else(PoisonError::into_inner);
        all_others.extend(others);
        drop(all_others);
        if self.has_sign() || self.cycle_decides || self.job.hides_errors {
            // The other job has to find that out itself.
            tests.has_failed.store(true, Relaxed);
        }
        self.put_signs(signs);
        self.open_variances.in_work -= 1;
        drop(helper);
        in_work()
    }

    /// True when all parts of the proof are right.
    pub(super) fn prove_variances(&mut self, mut tests: CircleTests) -> bool {
        tests.size = self.size_of_order_test();
        let tests = Arc::new(tests);
        let gets_help = self.open_variances.in_work > 0 && tests.group.len() >= LARGE_CIRCLE;
        if gets_help {
            let mut all = in_work();
            all.tests.push(tests.clone());
            tell(&all);
        }
        self.make_tests(&tests, false);
        if gets_help {
            let mut all = in_work();
            all.tests.retain(|it| !Arc::ptr_eq(it, &tests));
            while tests.helpers.load(Relaxed) > 0 {
                all = wait(all, LONGEST_WAIT);
            }
            drop(all);
            self.make_tests(&tests, false);
        }
        let needed = tests.needed.lock().unwrap_or_else(PoisonError::into_inner);
        self.open_variances.needed.extend(needed.iter());
        drop(needed);
        let others = tests.others.lock().unwrap_or_else(PoisonError::into_inner);
        self.open_variances.others.extend(others.iter());
        drop(others);
        !tests.has_failed.load(Relaxed)
    }

    /// Makes parts of the proof until there is none left. `helps`: for another
    /// thread.
    fn make_tests(&mut self, tests: &CircleTests, helps: bool) {
        let CircleTests { group, found, .. } = tests;
        let for_owner = || {
            tests
                .for_owner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        let next = || {
            let at = if tests.has_next() {
                tests.next.fetch_add(1, Relaxed)
            } else if helps || tests.has_failed.load(Relaxed) {
                return None;
            } else {
                for_owner().pop()?
            };
            Some(at)
        };
        let outer_size = std::mem::replace(&mut self.job_order.test_size, tests.size);
        let mut last_round = None;
        while let Some(at) = next() {
            let (round, i) = (at / group.len(), at % group.len());
            let order = match round {
                0 => OrderTest::Most,
                1 => OrderTest::Fewest,
                _ => continue,
            };
            // The results of a round are right only for its answers.
            if last_round.replace(round) != Some(round) {
                self.open_variances.results.clear();
            }
            let is_right = self.is_right_variance(group, found, i, round == 0, Some(order));
            let has_failed = std::mem::take(&mut self.open_variances.has_failed);
            if helps && self.open_variances.reads_older {
                // The results of this part can come from that, too.
                last_round = None;
                for_owner().push(at);
            } else if !is_right || has_failed {
                tests.has_failed.store(true, Relaxed);
            }
        }
        self.open_variances.results.clear();
        self.open_variances.has_failed = false;
        self.job_order.test_size = outer_size;
    }

    fn take_signs(&mut self) -> Signs {
        let signs = Signs {
            limit_decides: self.limit_decides.get(),
            first_file_decides: self.first_file_decides.get(),
            has_open_order: self.has_open_order.get(),
            cycle_decides: self.cycle_decides,
            hides_errors: self.job.hides_errors,
            unsettled: self.unsettled.take(),
            open_imports: self.job_order.open_imports.take(),
            own_order_decides: self.job_order.own_order_decides.take(),
            firsts: self.job_order.firsts.take(),
            early_signs: self.early_signs.take(),
        };
        self.forget_signs();
        signs
    }

    fn put_signs(&mut self, signs: Signs) {
        self.limit_decides.set(signs.limit_decides);
        self.first_file_decides.set(signs.first_file_decides);
        self.has_open_order.set(signs.has_open_order);
        self.cycle_decides = signs.cycle_decides;
        self.job.hides_errors = signs.hides_errors;
        self.unsettled = signs.unsettled;
        self.job_order.open_imports.replace(signs.open_imports);
        (self.job_order.own_order_decides).set(signs.own_order_decides);
        self.job_order.firsts.replace(signs.firsts);
        self.early_signs = signs.early_signs;
    }
}
