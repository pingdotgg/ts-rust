//! A thread of the store waits for variances that another one computes now.
//!
//! The variances of types that refer to each other are computed together and go
//! out together (`Checker::settle_variances`). That can take long: 90 ms for 13
//! classes of zod. All files that use them ask at about the same time, and
//! without this each thread computes all of them (playwright: 14 threads, 0.7 s
//! of CPU time). Other facts are short, so for them nobody waits.
//!
//! No circle of threads can wait for each other: a thread waits only when it
//! computes no variances itself.
// PORT: not in Go, whose checkers share no variances.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use crate::prelude::*;

/// Then the thread computes them, too. Nothing takes so long, so this only makes
/// sure that a mistake here is no hang.
const LONGEST_WAIT: Duration = Duration::from_secs(5);

struct InWork {
    /// Few: each thread has the types of its circle.
    symbols: Vec<(SymbolId, ThreadId)>,
    /// How many threads wait.
    waiting: usize,
}

static IN_WORK: Mutex<InWork> = Mutex::new(InWork {
    symbols: Vec::new(),
    waiting: 0,
});
static CHANGED: Condvar = Condvar::new();

fn in_work() -> MutexGuard<'static, InWork> {
    IN_WORK.lock().unwrap_or_else(PoisonError::into_inner)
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
                all.waiting += 1;
                let woken = CHANGED.wait_timeout(all, left);
                all = woken.unwrap_or_else(PoisonError::into_inner).0;
                all.waiting -= 1;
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
        let is_known = self.find_variance_links(symbol).variances().ready().is_some();
        if is_last || is_known {
            let me = thread::current().id();
            let mut all = in_work();
            (all.symbols).retain(|it| it.1 != me || !is_last && it.0 != symbol);
            if all.waiting > 0 {
                CHANGED.notify_all();
            }
        }
    }
}
