//! Counts of the store, for who looks for lost time or for a wrong fact. Not
//! in Go. `GOPORT_STORE_STATS=1` turns them on and prints them at the end.

use goport_cell::store_only::HAS_STORE;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, PoisonError};

#[derive(Default)]
pub(crate) struct Stats {
    /// The computations that have lost, by the kind of their slot. The caller
    /// went on with the value of the other thread.
    lost: Mutex<BTreeMap<&'static str, u64>>,
    /// The first slots that another thread had when a group was lost and the
    /// caller had no value to go on with. Then the statement is lost, too.
    lost_groups: Mutex<BTreeMap<&'static str, u64>>,
    /// The statements that ran more than once.
    statements: AtomicU64,
    /// How often they ran again.
    rounds: AtomicU64,
    /// The largest number of times. More than 3 is a fault: the values of the
    /// other threads must fit together.
    most_rounds: AtomicU64,
    /// The files whose check began again (`FileJob::is_lost`).
    pub lost_files: AtomicU64,
    /// The lost computations that had changed older state. Then the statement
    /// is lost, too (`Checker::changes_older`).
    pub older_changes: AtomicU64,
    /// The comparisons that found another answer (`Checker::lose`).
    pub other_answers: AtomicU64,
    /// Errors that were taken back.
    pub undone_errors: AtomicU64,
    /// Values that were private at the end of the check of a file.
    left: Mutex<BTreeMap<&'static str, u64>>,
    /// The values with a cost, and how often one was read (`costs.rs`).
    pub costs: AtomicU64,
    pub cost_reads: AtomicU64,
    /// The largest number of instantiations of one expression, with those that
    /// it has paid. At 5,000,000 the program is checked again.
    most_instantiations: AtomicU64,
    /// The files that a checker without the store has checked again.
    signs: Mutex<Vec<String>>,
    /// The lines of this source that left a sign, for each file (its index)
    /// with one.
    places: Mutex<BTreeMap<usize, BTreeSet<(&'static str, u32)>>>,
    /// Why the program is checked again, as Go does.
    redos: Mutex<Vec<String>>,
}

pub(crate) static STATS: LazyLock<Stats> = LazyLock::new(Stats::default);

/// True with `GOPORT_STORE_STATS=1`.
fn is_on() -> bool {
    if !HAS_STORE {
        return false;
    }
    static ON: LazyLock<bool> =
        LazyLock::new(|| crate::switch::var("GOPORT_STORE_STATS").as_deref() == Some("1"));
    *ON
}

fn count(kinds: &Mutex<BTreeMap<&'static str, u64>>, kind: &'static str) {
    let mut kinds = kinds.lock().unwrap_or_else(PoisonError::into_inner);
    *kinds.entry(kind).or_default() += 1;
}

impl Stats {
    pub fn add(count: impl FnOnce(&Self) -> &AtomicU64, n: usize) {
        if n > 0 && is_on() {
            count(&STATS).fetch_add(n as u64, Relaxed);
        }
    }

    pub fn add_lost(kind: &'static str) {
        if is_on() {
            count(&STATS.lost, kind);
        }
    }

    /// `kind`: what `Stats::lost_groups` says.
    pub fn add_lost_group(kind: impl FnOnce() -> &'static str) {
        if is_on() {
            count(&STATS.lost_groups, kind());
        }
    }

    /// The kinds of the values that are private at the end of a file.
    pub fn add_left(kinds: impl Iterator<Item = &'static str>) {
        if is_on() {
            kinds.for_each(|kind| count(&STATS.left, kind));
        }
    }

    /// A statement ran `rounds` times more.
    pub fn add_rounds(rounds: u32) {
        if rounds > 0 && is_on() {
            STATS.statements.fetch_add(1, Relaxed);
            STATS.rounds.fetch_add(rounds.into(), Relaxed);
            STATS.most_rounds.fetch_max(rounds.into(), Relaxed);
        }
    }

    pub fn add_instantiations(n: u32) {
        if is_on() {
            STATS.most_instantiations.fetch_max(n.into(), Relaxed);
        }
    }

    pub fn add_redo(cause: impl FnOnce() -> String) {
        if is_on() {
            let mut redos = STATS.redos.lock().unwrap_or_else(PoisonError::into_inner);
            redos.push(cause());
        }
    }

    pub fn add_sign(what: impl FnOnce() -> String) {
        if is_on() {
            let mut signs = STATS.signs.lock().unwrap_or_else(PoisonError::into_inner);
            signs.push(what());
        }
    }

    /// `place` leaves a sign in the check of the file with this index.
    pub fn add_sign_place(file: impl FnOnce() -> usize, place: &'static Location<'static>) {
        if is_on() {
            let mut places = STATS.places.lock().unwrap_or_else(PoisonError::into_inner);
            let places = places.entry(file()).or_default();
            places.insert((place.file(), place.line()));
        }
    }

    pub fn print() {
        if !is_on() {
            return;
        }
        let kinds = |kinds: &Mutex<BTreeMap<&'static str, u64>>| {
            let kinds = kinds.lock().unwrap_or_else(PoisonError::into_inner);
            let mut kinds: Vec<_> = kinds.iter().map(|(&kind, &n)| (n, kind)).collect();
            kinds.sort_unstable_by(|a, b| b.cmp(a));
            let all: u64 = kinds.iter().map(|&(n, _)| n).sum();
            let each = kinds.iter().map(|(n, kind)| format!(" {kind} {n}"));
            format!("{all}{}", each.collect::<String>())
        };
        let n = |count: &AtomicU64| count.load(Relaxed);
        eprintln!("store: lost computations: {}", kinds(&STATS.lost));
        eprintln!("store: lost groups: {}", kinds(&STATS.lost_groups));
        eprintln!(
            "store: lost statements: {}, run again {} times, one of them {}, lost files: {}",
            n(&STATS.statements),
            n(&STATS.rounds),
            n(&STATS.most_rounds),
            n(&STATS.lost_files),
        );
        eprintln!(
            "store: lost after a change of older state: {}, with another answer: {}",
            n(&STATS.older_changes),
            n(&STATS.other_answers),
        );
        eprintln!("store: errors taken back: {}", n(&STATS.undone_errors));
        eprintln!(
            "store: private at the end of a file: {}",
            kinds(&STATS.left)
        );
        eprintln!("store: waits: {}", n(&goport_cell::fact::WAITS));
        eprintln!(
            "store: values with a cost: {}, read {} times, most instantiations: {}",
            n(&STATS.costs),
            n(&STATS.cost_reads),
            n(&STATS.most_instantiations),
        );
        let signs = STATS.signs.lock().unwrap_or_else(PoisonError::into_inner);
        for sign in &*signs {
            eprintln!("store: files with a sign: {sign}");
        }
        let places = STATS.places.lock().unwrap_or_else(PoisonError::into_inner);
        let mut counts: BTreeMap<_, (usize, usize)> = BTreeMap::new();
        for of_file in places.values() {
            for place in of_file {
                let (files, alone) = counts.entry(place).or_default();
                *files += 1;
                *alone += usize::from(of_file.len() == 1);
            }
        }
        for ((name, line), (files, alone)) in counts {
            let name = name.rsplit('/').next().unwrap_or(name);
            eprintln!("store: signs of {name}:{line}: {files} files, {alone} have no other one");
        }
        let redos = STATS.redos.lock().unwrap_or_else(PoisonError::into_inner);
        for redo in &*redos {
            eprintln!("store: checked again as Go does: {redo}");
        }
    }
}
