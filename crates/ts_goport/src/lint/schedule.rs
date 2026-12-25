//! When a checker of a program works. A unit of work is one checker of one program:
//! it starts with the making of the checker and ends when the checker is freed.
//!
//! - As many units run at the same time as the process may use CPUs. The thread of a
//!   checker waits for its `Cpu` before it makes the checker (`wait`), and gives it
//!   back at the end (`leave`). Of the units that wait, the one with the most work
//!   goes first.
//! - The number of checkers of a program comes only from its files (`checker_count`),
//!   and never from the machine: which files a checker has can change its answers.
//! - The next program is taken from the loads when no unit waits
//!   (`Cpus::wait_for_room`): a loaded program needs memory.
//!
//! `GOPORT_TRACE` prints a line for each load and each unit (`Span`).

use crate::execute::tsc::stdio;
use crate::prelude::*;
use goport_cell::channel::{Receiver, Sender, channel};
use std::cmp::Reverse;
use std::io::Write as _;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// The nodes of the listed files for which a program gets one more checker.
// PERF: each checker makes the types that it needs for itself. So more of them need
// more CPU time and more memory, but the run is not over before the longest unit.
// Alone on 8 CPUs, apps/server of T3 Code (4.6 million nodes) takes 12.9 s with 1
// checker, 6.2 s with 3 and 5.3 s with 4, and 14.0, 17.5 and 19.5 s of CPU time. For
// the whole request, where the CPUs have other work too, 3 and 4 take the same time on
// 8 CPUs. On 4 CPUs 3 are 1 s faster, and on 16 CPUs 4 are 1 s faster. The peak with 4
// is 300 MB higher, which is more than tsrs needs.
const NODES_OF_CHECKER: usize = 1_800_000;

/// The number of checkers of a program whose listed files have so many `nodes`: at
/// most 4, as in Go.
#[must_use]
pub fn checker_count(nodes: usize) -> usize {
    nodes.div_ceil(NODES_OF_CHECKER).clamp(1, 4)
}

/// The CPUs that the units share.
pub struct Cpus {
    count: usize,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    running: usize,
    /// The units that wait, with their work, in the order in which they came.
    waiting: Vec<(usize, Sender<Cpu>)>,
    /// There is an `Arrival`.
    is_arriving: bool,
}

/// The right of a unit to run. The drop gives it to the next one.
pub struct Cpu(Arc<Cpus>);

/// A program that comes. The drop says that its units are there.
pub struct Arrival(Arc<Cpus>);

impl Cpus {
    #[must_use]
    pub fn new(count: usize) -> Arc<Self> {
        Arc::new(Cpus {
            count,
            state: Mutex::default(),
            changed: Condvar::new(),
        })
    }

    /// A unit with `work` comes. `start` gets its CPU.
    pub fn add_unit(self: &Arc<Self>, work: usize, start: Sender<Cpu>) {
        let mut state = self.lock();
        state.waiting.push((work, start));
        self.start_units(state);
    }

    /// Waits until no unit waits. Then a program can come.
    #[must_use]
    pub fn wait_for_room(self: &Arc<Self>) -> Arrival {
        let mut state = self.lock();
        while state.is_arriving || !state.waiting.is_empty() {
            state = (self.changed.wait(state)).unwrap_or_else(PoisonError::into_inner);
        }
        state.is_arriving = true;
        Arrival(Arc::clone(self))
    }

    fn start_units(self: &Arc<Self>, mut state: MutexGuard<'_, State>) {
        let mut started = Vec::new();
        while state.running < self.count {
            let units = state.waiting.iter().enumerate();
            let next = units.max_by_key(|(at, (work, _))| (*work, Reverse(*at)));
            let Some((next, _)) = next else {
                break;
            };
            started.push(state.waiting.remove(next).1);
            state.running += 1;
        }
        drop(state);
        self.changed.notify_all();
        for start in started {
            // When the thread of the unit is gone, the CPU drops here.
            let _ = start.send(Cpu(Arc::clone(self)));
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

impl Drop for Arrival {
    fn drop(&mut self) {
        self.0.lock().is_arriving = false;
        self.0.changed.notify_all();
    }
}

/// Where the thread of a checker gets its CPU.
pub type Wait = Mutex<Receiver<Cpu>>;

/// For `Cpus::add_unit` and for `wait`.
#[must_use]
pub fn unit() -> (Sender<Cpu>, Wait) {
    let (start, wait) = channel();
    (start, Mutex::new(wait))
}

thread_local! {
    /// The unit of this thread. The end of the thread gives the CPU back too.
    static UNIT: RefCell<Option<(Span, Cpu)>> = const { RefCell::new(None) };
}

/// The thread of a checker waits for its CPU. False: the checker has no unit.
#[must_use]
pub fn wait(wait: &Wait) -> bool {
    let cpu = wait.lock().unwrap_or_else(PoisonError::into_inner).recv();
    let unit = cpu.ok().map(|cpu| (Span::new(String::new), cpu));
    let has_unit = unit.is_some();
    UNIT.set(unit);
    has_unit
}

/// The unit of this thread has its answer: prints its line.
pub fn trace_unit(name: impl FnOnce() -> String) {
    let end = |unit: &mut Option<(Span, Cpu)>| unit.as_mut()?.0.0.take();
    if let Some((_, start, cpu)) = UNIT.with_borrow_mut(end) {
        drop(Span(Some((name(), start, cpu))));
    }
}

/// The end of the unit of this thread.
pub fn leave() {
    drop(UNIT.take());
}

/// A part of the run. The drop is its end, and prints with `GOPORT_TRACE`: the start
/// and the end in seconds, the CPU time of the thread, the memory that the process
/// uses, and the name.
pub struct Span(Option<(String, Instant, f64)>);

/// The start of the first span. None without `GOPORT_TRACE`.
fn trace_start() -> Option<Instant> {
    static START: OnceLock<Option<Instant>> = OnceLock::new();
    *START.get_or_init(|| crate::switch::var("GOPORT_TRACE").map(|_| Instant::now()))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The units of a test: each one notes its work when it starts.
    fn run(cpus: &Arc<Cpus>, works: &[usize], started: &Arc<Mutex<Vec<usize>>>) {
        let thread = |&work: &usize| {
            let (start, unit) = unit();
            cpus.add_unit(work, start);
            let started = Arc::clone(started);
            std::thread::spawn(move || {
                assert!(wait(&unit));
                started.lock().unwrap().push(work);
            })
        };
        let threads: Vec<_> = works.iter().map(thread).collect();
        threads.into_iter().for_each(|one| one.join().unwrap());
    }

    /// The end of a thread is the end of its unit, also without `leave`.
    #[test]
    fn the_largest_unit_that_waits_goes_first() {
        let cpus = Cpus::new(1);
        let (start, first) = unit();
        cpus.add_unit(1, start);
        let cpu = first.lock().unwrap().recv().unwrap();
        let started = Arc::default();
        std::thread::scope(|scope| {
            scope.spawn(|| run(&cpus, &[2, 5, 3, 5, 4], &started));
            while cpus.lock().waiting.len() < 5 {
                std::thread::yield_now();
            }
            drop(cpu);
        });
        assert_eq!(*started.lock().unwrap(), [5, 5, 4, 3, 2]);
        assert_eq!(cpus.lock().running, 0);
    }

    #[test]
    fn a_unit_whose_thread_is_gone_gives_its_cpu_on() {
        let cpus = Cpus::new(1);
        let (start, gone) = unit();
        drop(gone);
        cpus.add_unit(9, start);
        run(&cpus, &[1, 2], &Arc::default());
        assert_eq!(cpus.lock().running, 0);
        // No unit waits.
        drop(cpus.wait_for_room());
        drop(cpus.wait_for_room());
    }

    #[test]
    fn a_checker_without_a_unit_does_not_wait() {
        let (start, unit) = unit();
        drop(start);
        assert!(!wait(&unit));
    }

    #[test]
    fn the_nodes_decide_the_number_of_checkers() {
        let counts = [0, 1, NODES_OF_CHECKER, NODES_OF_CHECKER + 1, usize::MAX].map(checker_count);
        assert_eq!(counts, [1, 1, 1, 2, 4]);
    }
}
