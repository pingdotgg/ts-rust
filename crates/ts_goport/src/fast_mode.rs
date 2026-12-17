//! The opt-in fast mode. Not in Go.
//!
//! `tsgo --fast` (the tsc command line; the bin takes the flag before Go's
//! option parsing, `take_flag`) or `GOPORT_FAST=1` turns it on, in a tsc
//! process with one program and in `tsc -b`.
//!
//! - It has more checkers (`checker_count`). An explicit `--checkers N` or
//!   `--singleThreaded` still wins.
//! - The checkers are workers of one store of types (`checker/worker.rs`), and
//!   they share out the files while they check (`program/fast_check.rs`).
//!
//! The default (no flag, no variable) does none of this, so its output,
//! counts included, stays Go's. Fast mode changes the counts. The diagnostics
//! must stay the same. What a checker says about a file can depend on the files
//! that it checked before, also in Go. `checker/shared_rules.rs` says what fast
//! mode does then. Near a limit the program is checked again as Go does
//! (`check_as_go`). Such a run takes longer than one without fast mode.
//!
//! A small program is checked as without fast mode (`Size::pays_for_store`), and
//! some others are, too (`program::has_files_to_share`,
//! `effect::rulerunner::depends_on_split`, and `Orchestrator::note_busy_depths`
//! for `tsc -b`). A test of the store on a small program needs one of the
//! switches of `tests_store`.
//!
//! An incremental run after an edit is as one without fast mode, when Go prints
//! the declarations of a changed file before its check (`program::leave_store`).

use goport_cell::once::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// The CLI flag that `take_flag` removes.
pub const FLAG: &str = "--fast";

/// What `checker_count` reads of a program.
#[derive(Clone, Copy, Debug, Default)]
pub struct Size {
    /// The files that are not declaration files.
    pub source_files: usize,
    /// The AST nodes of those files: the work that the checkers share.
    pub source_nodes: usize,
    /// The nodes of the largest of them, which one checker has to take.
    pub largest_file: usize,
}

impl Size {
    /// True when many workers of one store are faster than four checkers of Go.
    /// The workers make each type only one time, but one worker is slower than
    /// one checker of Go. So a store is no help when one file has a quarter of
    /// the work or more, and not for a small program, where most of the time is
    /// for the declaration files.
    // PERF: times of 749 configs of open source projects. With fewer than 20,000
    // nodes the middle one takes the same time with a store, and one in ten takes
    // 1.2 to 2 times as long. With more, the middle one takes 0.8 to 0.95 of the
    // time.
    pub fn pays_for_store(self) -> bool {
        self.source_nodes >= 20_000 && self.largest_file * 4 <= self.source_nodes
    }

    /// `pays_for_store` for a project of a build that runs beside three others. In
    /// a large one the four checkers of Go do not get the same work, so cores
    /// wait. A small one ends before that counts.
    // PERF: the 5 projects of T3 Code have 270,000 nodes or more. With stores the
    // build takes half of the time. The 28 of TanStack Query have 170,000 or
    // fewer. With stores that build takes 1.2 times as long.
    pub fn pays_beside_others(self) -> bool {
        self.source_nodes >= 200_000
    }
}

/// 0: not read yet, 1: off, 2: on, 3: on, but not for each program
/// (`check_as_go`).
static STATE: AtomicU8 = AtomicU8::new(0);

/// `take_flag` has found `--fast`.
static HAS_FLAG: AtomicBool = AtomicBool::new(false);

/// Set by `take_flag` for `tsc -b` (a build flag comes first in Go:
/// `execute_tsc::is_build_flag`).
static BUILD: AtomicBool = AtomicBool::new(false);

/// Set by `take_flag` for a tsc process with one program.
static ONE_PROGRAM: AtomicBool = AtomicBool::new(false);

/// Takes `--fast` from the tsc command line `args` (without the program
/// name) and turns fast mode on when there was one. Call before the first
/// `enabled`. tsgo `run_main` calls it after it sends `--lsp` and `--api`
/// on, as Go does: the servers parse their flags with Go's `flag` package,
/// and they have no fast mode. `goport_build` calls it too.
pub fn take_flag(args: &mut [String]) {
    if args
        .first()
        .is_some_and(|arg| crate::execute::execute_tsc::is_build_flag(arg))
    {
        BUILD.store(true, Ordering::Relaxed);
    } else {
        ONE_PROGRAM.store(true, Ordering::Relaxed);
    }
    if blank_flags(args, BUILD.load(Ordering::Relaxed)) {
        HAS_FLAG.store(true, Ordering::Relaxed);
    }
}

/// Makes each `--fast` of `args` that Go's parser reads as an option name
/// an empty argument, and returns true when there was one. A `--fast` that
/// an option before it takes as its value stays: Go sets
/// `tsgo --outDir --fast` to outDir "--fast". `build`: the build command
/// line (its options differ). Go's parser skips an empty argument, and an
/// option that does not take `--fast` as its value does not take an empty
/// argument either (a boolean takes only "true", "false" or "null"; a list
/// value that starts with "-" is empty, as is an empty one; a tsconfig-only
/// option takes no value that starts with "-"). So the other arguments
/// parse as in Go, and only Go's unknown option error for `--fast` goes.
/// Not in a response file (`@file`): Go reads it as an unknown option.
// PORT: not in Go. The walk is Go's `parseStrings` with the
// port's `parse_option_value` on a scratch parser, so each option takes
// the arguments it takes in Go.
fn blank_flags(args: &mut [String], build: bool) -> bool {
    if !args.iter().any(|arg| arg == FLAG) {
        return false;
    }
    use crate::frontend::tsoptions::{
        BUILD_OPTIONS_DID_YOU_MEAN_DIAGNOSTICS, COMPILER_OPTIONS_DID_YOU_MEAN_DIAGNOSTICS,
        get_input_option_name, parse_command_line_worker,
    };
    let diagnostics = if build {
        &*BUILD_OPTIONS_DID_YOU_MEAN_DIAGNOSTICS
    } else {
        &*COMPILER_OPTIONS_DID_YOU_MEAN_DIAGNOSTICS
    };
    let mut parser = parse_command_line_worker(diagnostics, &[], None, String::new());
    let mut taken = false;
    let mut i = 0;
    while i < args.len() {
        if args[i] == FLAG {
            args[i].clear();
            taken = true;
            i += 1;
            continue;
        }
        let arg = &args[i];
        i += 1;
        // Go: `case '-':`. An empty argument, a response file and a file
        // name take no other argument.
        if !arg.starts_with('-') {
            continue;
        }
        let name = get_input_option_name(arg);
        if let Some(opt) = parser
            .options_map
            .get_option_declaration_from_name(name, true)
        {
            i = parser.parse_option_value(
                args,
                i,
                opt,
                diagnostics.option_type_mismatch_diagnostic,
            );
        }
    }
    taken
}

/// True when fast mode is on. Never on wasm: fast mode is for many threads, and
/// the module has no `--fast`.
pub fn enabled() -> bool {
    if cfg!(target_family = "wasm") {
        return false;
    }
    match STATE.load(Ordering::Relaxed) {
        0 => {
            let is_set = || crate::switch::var("GOPORT_FAST").as_deref() == Some("1");
            let on = (HAS_FLAG.load(Ordering::Relaxed) || is_set())
                && (ONE_PROGRAM.load(Ordering::Relaxed) || BUILD.load(Ordering::Relaxed));
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        3 => !(crate::core::try_prog())
            .is_some_and(|program| program.checks_as_go.load(Ordering::Relaxed)),
        state => state == 2,
    }
}

/// False for `tsc -b`: there the threads can have the work of other programs.
pub(crate) fn has_one_program() -> bool {
    ONE_PROGRAM.load(Ordering::Relaxed)
}

/// Tests of the store: the number of its threads, also with `--checkers`.
pub fn store_threads() -> Option<usize> {
    let threads = crate::switch::var("GOPORT_STORE_THREADS")?;
    Some(threads.parse().expect("a number"))
}

/// True when a switch for the tests of the store is set. Then it is used also for
/// a small program (`Size::pays_for_store`).
pub(crate) fn tests_store() -> bool {
    store_threads().is_some() || store_order().is_some() || store_workers() > 1
}

/// True when a store has one thread. Then no computation of another thread can
/// be faster.
pub(crate) fn is_one_thread() -> bool {
    store_threads() == Some(1)
}

/// Tests of the store: `GOPORT_STORE_PAUSE=<seed>[:<level>]`,
/// `GOPORT_STORE_LOSE=<count>`.
#[cfg(feature = "stress")]
pub(crate) fn set_store_pauses() {
    if let Ok(pause) = std::env::var("GOPORT_STORE_PAUSE") {
        let (seed, level) = pause.split_once(':').unwrap_or((&pause, "0"));
        let number = |text: &str| text.parse::<u64>().expect("a number");
        goport_cell::stress::set_pauses(number(seed), number(level) as u32);
    }
    if let Ok(count) = std::env::var("GOPORT_STORE_LOSE") {
        goport_cell::stress::set_losses(count.parse().expect("a number"));
    }
}

/// Tests of the store: with `GOPORT_STORE_REDO=1` each check of a store is
/// followed by a second one, as when a limit decides.
#[cfg(feature = "stress")]
pub(crate) fn store_checks_again() -> bool {
    std::env::var("GOPORT_STORE_REDO").as_deref() == Ok("1")
}

/// Tests of the store: how many workers a thread has. They take its files in
/// turn, so a value that depends on the worker shows without threads.
pub fn store_workers() -> usize {
    let workers = crate::switch::var("GOPORT_STORE_WORKERS");
    workers.map_or(1, |workers| workers.parse().expect("a number"))
}

/// Tests of the store: how a pass takes its files. `rev`, a seed, or `@` and
/// the path of a list: the pass checks only the files with these names, in
/// this order.
pub fn store_order() -> Option<String> {
    crate::switch::var("GOPORT_STORE_ORDER")
}

/// Turns fast mode off for the checkers that are made from now on for
/// `program`. A part of fast mode that can change a diagnostic must ask
/// `enabled` when the checker is made, not once for the process.
pub fn check_as_go(program: &crate::core::GoProgram) {
    program.checks_as_go.store(true, Ordering::Relaxed);
    STATE.store(3, Ordering::Relaxed);
}

/// `check_as_go` for the one program of the process, before it is made.
pub fn turn_off() {
    STATE.store(1, Ordering::Relaxed);
}

/// The checker count of fast mode without an explicit `--checkers`: at most
/// one per core (`available_parallelism`, which reads the CPU affinity and
/// the cgroup quota).
// PERF: the checkers share their types, so each hardware thread helps, also two
// on one core. With 12 threads on 6 cores, 12 checkers took 3% to 14% less time
// than 6 (11 projects). More than 16 was not measured.
#[must_use]
pub fn checker_count(size: Size) -> usize {
    count_for(size, cores())
}

/// The hardware threads that this process can use.
fn cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(4, Into::into))
}

/// Is a store faster on this machine? With few cores its jobs do not wait less
/// than the checkers of Go, and a second check of a file has no free core.
// PERF: 314 configs of open source projects took 139 s with a store and 110 s
// without one with 4 CPUs, and 129 s and 135 s with 8. T3 Code, which uses many
// types of Effect in each file, is 22 to 32% faster with a store also with 4.
pub fn has_cores_for_store() -> bool {
    cores() > 4
}

/// `checker_count` on a machine with `cores` hardware threads.
fn count_for(size: Size, cores: usize) -> usize {
    let filled = (size.source_files.div_ceil(32)).max(size.source_nodes / 5000);
    // A worker without a CPU only waits.
    let least = cores.min(4);
    cores.min(16).min(filled).max(least)
}

#[cfg(test)]
mod tests {
    use super::{Size, blank_flags, count_for};

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_string()).collect()
    }

    /// `blank_flags` on `args`: the arguments after it, and whether it took
    /// a `--fast`.
    fn blank(args: &[&str], build: bool) -> (Vec<String>, bool) {
        let mut args = owned(args);
        let taken = blank_flags(&mut args, build);
        (args, taken)
    }

    /// The count follows the hardware threads and the files.
    #[test]
    fn checker_count_follows_the_machine_and_the_program() {
        let size = |source_files, source_nodes| Size {
            source_files,
            source_nodes,
            largest_file: 0,
        };
        // 201 files fill 7 checkers.
        for (cores, count) in [(1, 1), (2, 2), (6, 6), (8, 7), (16, 7)] {
            assert_eq!(count_for(size(201, 2_000), cores), count, "{cores}");
        }
        // One for each thread, at most 16.
        let large = size(5_000, 10_000_000);
        assert_eq!(count_for(large, 12), 12);
        assert_eq!(count_for(large, 64), 16);
        assert_eq!(count_for(size(7, 100), 64), 4);
    }

    /// `--fast` is taken where Go's parser reads an option name, and kept
    /// where an option takes it as its value (each case gives
    /// Go's output at fed0bf24149f with the taken `--fast` as "").
    #[test]
    fn take_flag_reads_the_command_line_as_go() {
        let taken = |args: &[&str]| (owned(args), true);
        let kept = |args: &[&str]| (owned(args), false);
        // An option name, also twice; other spellings are not the flag.
        assert_eq!(blank(&["--fast", "a.ts"], false), taken(&["", "a.ts"]));
        assert_eq!(
            blank(&["--fast", "--noEmit", "--fast"], false),
            taken(&["", "--noEmit", ""])
        );
        assert_eq!(
            blank(&["--FAST", "-fast", "--fast"], false),
            taken(&["--FAST", "-fast", ""])
        );
        // The value of a string (also by short name), number or enum option.
        for args in [
            ["--outDir", "--fast"],
            ["-p", "--fast"],
            ["--checkers", "--fast"],
            ["--target", "--fast"],
        ] {
            assert_eq!(blank(&args, false), kept(&args));
        }
        // A boolean, a list and a tsconfig-only option do not take it, so
        // the next argument stays a file name.
        assert_eq!(
            blank(&["--strict", "--fast", "true"], false),
            taken(&["--strict", "", "true"])
        );
        assert_eq!(
            blank(&["--lib", "--fast", "es5"], false),
            taken(&["--lib", "", "es5"])
        );
        assert_eq!(
            blank(&["--plugins", "--fast", "foo"], false),
            taken(&["--plugins", "", "foo"])
        );
        // After an option and its value.
        assert_eq!(
            blank(&["--outDir", "out", "--fast"], false),
            taken(&["--outDir", "out", ""])
        );
        // The build command line has its own options: `--generateTrace`
        // takes a value there, `--outDir` is unknown.
        let args = ["-b", "--generateTrace", "--fast"];
        assert_eq!(blank(&args, true), kept(&args));
        assert_eq!(
            blank(&["-b", "--outDir", "--fast"], true),
            taken(&["-b", "--outDir", ""])
        );
    }
}
