//! When a checker of a program works. A unit of work is one checker of one program.
//!
//! - As many units run at the same time as the process may use CPUs. A unit has a
//!   `Cpu` while it runs. The one with the most work goes first (`Cpus::unit`).
//!   The thread of a checker waits for it before it makes the checker (`wait`).
//! - The number of checkers of a program comes only from its files (`checker_count`),
//!   and never from the machine: which files a checker has can change its answers.
//! - A program loads while others are checked, but only when few units wait
//!   (`Cpus::wait_for_room`): a loaded program needs memory.

use crate::execute::tsc::stdio;
use crate::prelude::*;
use goport_cell::channel::{Receiver, Sender, channel};
use std::collections::BinaryHeap;
use std::io::Write as _;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// The CPUs of the process.
pub struct Cpus {
    count: usize,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    running: usize,
    waiting: BinaryHeap<Unit>,
    /// The number of units, for the order of those with the same work.
    units: usize,
    /// The programs whose units did not come yet.
    arriving: usize,
}

/// A unit that waits. The largest one starts first.
struct Unit {
    work: usize,
    /// The one that came first is the largest.
    order: std::cmp::Reverse<usize>,
    name: Option<String>,
    start: Start,
}

/// Gives a checker its CPU.
pub type Start = Sender<(Cpu, Option<String>)>;
pub type Wait = Mutex<Receiver<(Cpu, Option<String>)>>;

#[must_use]
pub fn start() -> (Start, Wait) {
    let (start, wait) = channel();
    (start, Mutex::new(wait))
}

thread_local! {
    /// What the unit of this thread has.
    static UNIT: RefCell<Option<(Span, Cpu)>> = const { RefCell::new(None) };
}

/// The thread of a checker waits for its CPU. False: the checker has no work.
#[must_use]
pub fn wait(wait: &Wait) -> bool {
    let start = wait.lock().unwrap_or_else(PoisonError::into_inner).recv();
    let Ok((cpu, name)) = start else {
        return false;
    };
    let span = Span::new(|| name.unwrap_or_default());
    UNIT.set(Some((span, cpu)));
    true
}

/// The end of the unit of this thread.
pub fn leave() {
    drop(UNIT.take());
}

/// The number of checkers of a program whose listed files have so many `nodes`.
#[must_use]
pub fn checker_count(nodes: impl Iterator<Item = usize>) -> usize {
    let knob = |index: usize, default: usize| {
        let knobs = std::env::var("GOPORT_LINT_X").unwrap_or_default();
        let knob = knobs
            .split(',')
            .nth(index)
            .and_then(|knob| knob.parse().ok());
        knob.unwrap_or(default)
    };
    let nodes: usize = nodes.sum();
    nodes.div_ceil(knob(4, 100_000)).clamp(1, knob(5, 4))
}

impl Unit {
    fn key(&self) -> (usize, std::cmp::Reverse<usize>) {
        (self.work, self.order)
    }
}

impl PartialEq for Unit {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Unit {}

impl PartialOrd for Unit {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Unit {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

/// The right to use a CPU. The drop gives it to the next unit.
pub struct Cpu(Arc<Cpus>);

impl Cpus {
    /// The CPUs of the affinity mask and of the cgroup.
    #[must_use]
    pub fn of_process() -> Arc<Self> {
        Arc::new(Cpus {
            count: available_cores(),
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }

    /// A unit with `work` comes. `start` gets its CPU when it can start.
    pub fn unit(self: &Arc<Self>, work: usize, name: impl FnOnce() -> String, start: Start) {
        let name = is_traced().then(name);
        let mut state = self.lock();
        state.units += 1;
        let order = std::cmp::Reverse(state.units);
        state.waiting.push(Unit {
            work,
            order,
            name,
            start,
        });
        self.start_units(state);
    }

    /// Waits until few units wait. Then a program can come.
    #[must_use]
    pub fn wait_for_room(self: &Arc<Self>, limit: usize) -> Arrival {
        let mut state = self.lock();
        while state.arriving + state.waiting.len() >= limit.max(1) {
            state = (self.changed.wait(state)).unwrap_or_else(PoisonError::into_inner);
        }
        state.arriving += 1;
        Arrival(Arc::clone(self))
    }

    fn start_units(self: &Arc<Self>, mut state: MutexGuard<'_, State>) {
        let mut started = Vec::new();
        while state.running < self.count
            && let Some(unit) = state.waiting.pop()
        {
            state.running += 1;
            started.push(unit);
        }
        drop(state);
        self.changed.notify_all();
        for unit in started {
            // When nobody waits for it, the drop of the CPU starts the next unit.
            let _ = unit.start.send((Cpu(Arc::clone(self)), unit.name));
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Cpu {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.running -= 1;
        self.0.start_units(state);
    }
}

/// A program that comes. The drop says that its units are there.
pub struct Arrival(Arc<Cpus>);

impl Drop for Arrival {
    fn drop(&mut self) {
        self.0.lock().arriving -= 1;
        self.0.changed.notify_all();
    }
}

/// `GOPORT_TRACE`: prints when the work `name` ran, its CPU time and the memory of the
/// process at its end. The drop of the value is the end.
pub struct Span(Option<(String, Instant, f64)>);

/// The start of the run, with `GOPORT_TRACE`.
fn trace_start() -> Option<Instant> {
    static START: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    *START.get_or_init(|| crate::switch::var("GOPORT_TRACE").map(|_| Instant::now()))
}

fn is_traced() -> bool {
    trace_start().is_some()
}

impl Span {
    #[must_use]
    pub fn new(name: impl FnOnce() -> String) -> Self {
        Span(trace_start().map(|_| (name(), Instant::now(), cpu_seconds())))
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let (Some((name, begin, cpu)), Some(start)) = (self.0.take(), trace_start()) else {
            return;
        };
        let from = begin.duration_since(start).as_secs_f64();
        let to = start.elapsed().as_secs_f64();
        let cpu = cpu_seconds() - cpu;
        let memory = crate::alloc::stats().bytes >> 20;
        let line = format!("lint: {from:7.3} {to:7.3} cpu {cpu:6.3} {memory:5} MB {name}\n");
        let _ = stdio::Stderr.write_all(line.as_bytes());
    }
}

/// The CPU time of this thread. 0 when the system does not tell it.
fn cpu_seconds() -> f64 {
    let text = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
    let nanoseconds = text.split(' ').next().and_then(|n| n.parse::<f64>().ok());
    nanoseconds.unwrap_or_default() / 1e9
}
