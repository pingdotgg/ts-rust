//! TEMPORARY: marks of the start of each phase, printed at the end (`GOPORT_TL=<start ns>`).
use std::sync::{Mutex, OnceLock};

static MARKS: Mutex<Vec<(&'static str, u64, u64)>> = Mutex::new(Vec::new());

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GOPORT_TL").is_some())
}

fn now(clock: rustix::time::ClockId) -> u64 {
    let t = rustix::time::clock_gettime(clock);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

pub fn mark(name: &'static str) {
    if on() {
        let wall = now(rustix::time::ClockId::Monotonic);
        let cpu = now(rustix::time::ClockId::ThreadCPUTime);
        MARKS.lock().unwrap().push((name, wall, cpu));
    }
}

pub fn dump() {
    if !on() {
        return;
    }
    let start: u64 = std::env::var("GOPORT_TL").unwrap().parse().unwrap_or(0);
    let mut marks = std::mem::take(&mut *MARKS.lock().unwrap());
    marks.sort_by_key(|m| m.1);
    let mut last = (start, 0);
    for (name, wall, cpu) in marks {
        eprintln!(
            "TL {:9.3} +{:8.3} cpu {:9.3} {name}",
            (wall as i64 - start as i64) as f64 / 1e6,
            (wall as i64 - last.0 as i64) as f64 / 1e6,
            cpu as f64 / 1e6,
        );
        last = (wall, cpu);
    }
}
