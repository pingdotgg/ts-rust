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

use super::relater_p2::{OpenMarker, OrderTest};
use crate::prelude::*;

/// Then the thread computes them, too. Nothing takes so long, so this only makes
/// sure that a mistake here is no hang.
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// A circle with fewer types gets no help.
const LARGE_CIRCLE: usize = 4;

struct InWork {
    /// Few: each thread has the types of its circle.
    symbols: Vec<(SymbolId, ThreadId)>,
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
    group: Vec<VarianceStackEntry>,
    found: Vec<List<VarianceFlags>>,
    /// The marker types that the job of the circle knows from before
    /// (`Checker::is_marker_type`).
    markers: Vec<OpenMarker>,
    next: AtomicUsize,
    has_failed: AtomicBool,
    /// How many other threads make a part now. It changes only with the lock.
    helpers: AtomicUsize,
}

impl CircleTests {
    pub fn new(
        group: &[VarianceStackEntry],
        found: &[List<VarianceFlags>],
        markers: &[OpenMarker],
    ) -> Self {
        Self {
            group: group.to_vec(),
            found: found.to_vec(),
            markers: markers.to_vec(),
            next: AtomicUsize::new(0),
            has_failed: AtomicBool::new(false),
            helpers: AtomicUsize::new(0),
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
}

impl Checker {
    /// This checker needs the variances of `symbol`, and it has none. True when
    /// another thread has computed them meanwhile. Else it has to compute them, and
    /// then to call `end_variances`.
    pub(super) fn begin_variances(&mut self, symbol: SymbolId) -> bool {
        if !self.has_frames() || crate::fast_mode::is_one_thread() {
            return false;
        }
        let me = thread::current().id();
        let mut all = in_work();
        if self.open_variances.in_work == 0 {
            let slot = self.find_variance_links(symbol).variances();
            let start = Instant::now();
            loop {
                if slot.ready().is_some() {
                    return true;
                }
                let is_in_work = all.symbols.iter().any(|it| it.0 == symbol);
                let left = LONGEST_WAIT.saturating_sub(start.elapsed());
                if !is_in_work || left.is_zero() {
                    break;
                }
                let tests = all.tests.iter().find(|tests| tests.has_next());
                all = match tests.filter(|_| self.variance_stack.is_empty()).cloned() {
                    Some(tests) => self.help_with_variances(&tests, all),
                    None => wait(all, left),
                };
            }
        }
        self.open_variances.in_work += 1;
        if !all.symbols.contains(&(symbol, me)) {
            all.symbols.push((symbol, me));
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
            (all.symbols).retain(|it| it.1 != me || !is_last && it.0 != symbol);
            tell(&all);
        }
    }

    /// Makes parts of the proof for the thread that needs it.
    #[cold]
    fn help_with_variances(&mut self, tests: &CircleTests, all: Lock) -> Lock {
        tests.helpers.fetch_add(1, Relaxed);
        drop(all);
        // So nothing in here waits.
        self.open_variances.in_work += 1;
        let signs = self.take_signs();
        let markers = std::mem::replace(&mut self.open_variances.markers, tests.markers.clone());
        self.make_tests(tests);
        self.open_variances.markers = markers;
        if self.has_sign() || self.cycle_decides || self.job.hides_errors {
            // The other job has to find that out itself.
            tests.has_failed.store(true, Relaxed);
        }
        self.put_signs(signs);
        self.open_variances.in_work -= 1;
        let me = thread::current().id();
        let mut all = in_work();
        all.symbols.retain(|it| it.1 != me);
        tests.helpers.fetch_sub(1, Relaxed);
        tell(&all);
        all
    }

    /// True when all parts of the proof are right.
    pub(super) fn prove_variances(&mut self, tests: CircleTests) -> bool {
        let tests = Arc::new(tests);
        let gets_help = self.open_variances.in_work > 0 && tests.group.len() >= LARGE_CIRCLE;
        if gets_help {
            let mut all = in_work();
            all.tests.push(tests.clone());
            tell(&all);
        }
        self.make_tests(&tests);
        if gets_help {
            let mut all = in_work();
            all.tests.retain(|it| !Arc::ptr_eq(it, &tests));
            while tests.helpers.load(Relaxed) > 0 {
                all = wait(all, LONGEST_WAIT);
            }
        }
        !tests.has_failed.load(Relaxed)
    }

    /// Makes parts of the proof until there is none left.
    fn make_tests(&mut self, tests: &CircleTests) {
        let CircleTests { group, found, .. } = tests;
        let mut last_round = None;
        while tests.has_next() {
            let at = tests.next.fetch_add(1, Relaxed);
            let (round, i) = (at / group.len(), at % group.len());
            let order = match round {
                0 => OrderTest::Most,
                1 => OrderTest::Fewest,
                _ => break,
            };
            // The results of a round are right only for its answers.
            if last_round.replace(round) != Some(round) {
                self.open_variances.results.clear();
            }
            let is_right = self.is_right_variance(group, found, i, round == 0, Some(order));
            if !is_right || std::mem::take(&mut self.open_variances.has_failed) {
                tests.has_failed.store(true, Relaxed);
            }
        }
        self.open_variances.results.clear();
        self.open_variances.has_failed = false;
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
    }
}
