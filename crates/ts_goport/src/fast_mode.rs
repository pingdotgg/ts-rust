//! fastmode1: the opt-in fast mode. Not in Go.
//!
//! `tsgo --fast` (the tsc command line; the bin takes the flag before Go's
//! option parsing, `take_flag`) or `GOPORT_FAST=1` (for every bin of the
//! process: tsc, the LSP and the API server) turns on, together:
//!
//! - more checkers (`checker_count`). An explicit `--checkers N` or
//!   `--singleThreaded` still wins, and `tsc -b` keeps Go's 4 when they do not
//!   share a store (it can check several projects at once);
//! - checkers that share out the files while they check
//!   (`program/fast_check.rs`), in a tsc process with one program
//!   (`shares_files`);
//! - the checks of a node that report only errors (type arguments against
//!   their constraints, the signature of a function expression) run only in
//!   the checker that checks the file of the node
//!   (`Checker::is_foreign_file_node`);
//! - the checkers of a program share the variances of its generic types
//!   (`program::with_shared_variances`);
//! - a template literal type that the text ends reject adds nothing to Go's
//!   relation and instantiation counts (`Checker::template_literal_rejects`).
//!
//! The default (no flag, no variable) does none of this, so its output,
//! counts included, stays Go's. Fast mode changes the counts, but not the
//! diagnostics. What a checker says about a file can depend on the files that
//! it checked before, also in Go. When the shared check sees a sign of that,
//! the program is checked again as Go does (`check_as_go`). Such a run takes
//! longer than one without fast mode.
//!
//! `GOPORT_FAST_SPLIT=random:<seed>` gives the files to the checkers in a
//! random order (`random_split`). Tests use it, also with one checker.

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
    /// The AST nodes of the declaration files. Their types are the work that
    /// each checker does again.
    pub declaration_nodes: usize,
}

/// 0: not read yet, 1: off, 2: on, 3: on, but not for each program
/// (`check_as_go`).
static STATE: AtomicU8 = AtomicU8::new(0);

/// Set by `take_flag` for `tsc -b` (a build flag comes first in Go:
/// `execute_tsc::is_build_flag`).
static BUILD: AtomicBool = AtomicBool::new(false);

/// Set by `take_flag` for a tsc process with one program.
static ONE_PROGRAM: AtomicBool = AtomicBool::new(false);

/// Takes `--fast` from the tsc command line `args` (without the program
/// name) and turns fast mode on when there was one. Call before the first
/// `enabled`. tsgo `run_main` calls it after it sends `--lsp` and `--api`
/// on, as Go does: the servers parse their flags with Go's `flag` package,
/// so they take fast mode only from `GOPORT_FAST=1`. `goport_build` calls
/// it too, so its builds keep Go's 4 checkers.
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
        STATE.store(2, Ordering::Relaxed);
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

/// True when fast mode is on: `--fast` (`take_flag`) or `GOPORT_FAST=1`.
/// Never on wasm: fast mode is for many threads, and the module has no
/// `--fast`.
pub fn enabled() -> bool {
    if cfg!(target_family = "wasm") {
        return false;
    }
    match STATE.load(Ordering::Relaxed) {
        0 => {
            let on = crate::switch::var("GOPORT_FAST").as_deref() == Some("1");
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        3 => !(crate::core::try_prog())
            .is_some_and(|program| program.checks_as_go.load(Ordering::Relaxed)),
        state => state == 2,
    }
}

/// True when the checkers share out the files while they check
/// (`program/fast_check.rs`). Not in `tsc -b`, the LSP and the API server.
pub fn shares_files() -> bool {
    enabled() && ONE_PROGRAM.load(Ordering::Relaxed)
}

/// `shares_files` with this number of checkers. One checker shares with
/// nobody, but with `store` or `random_split` it checks its files as many do.
pub fn shares_files_among(checkers: usize) -> bool {
    store() || shares_files() && (checkers > 1 || random_split().is_some())
}

/// True when the threads of a check share one store of types
/// (`checker/worker.rs`): with `GOPORT_STORE=1`, until it is a part of fast
/// mode. Also in `tsc -b`. `program::uses_store` says it for a program.
pub fn store() -> bool {
    enabled()
        && (ONE_PROGRAM.load(Ordering::Relaxed) || BUILD.load(Ordering::Relaxed))
        && crate::switch::var("GOPORT_STORE").as_deref() == Some("1")
}

/// Tests of the store: the number of its threads, also with `--checkers`.
pub fn store_threads() -> Option<usize> {
    let threads = crate::switch::var("GOPORT_STORE_THREADS")?;
    Some(threads.parse().expect("a number"))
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

/// The seed of `GOPORT_FAST_SPLIT=random:<seed>`.
pub fn random_split() -> Option<u64> {
    let split = crate::switch::var("GOPORT_FAST_SPLIT")?;
    split.strip_prefix("random:")?.parse().ok()
}

/// The checker count of fast mode without an explicit `--checkers`: at most
/// one per core (`available_parallelism`, which reads the CPU affinity and
/// the cgroup quota), at least Go's 4. Go's 4 in `tsc -b` without a store.
// PERF (sched): each checker makes its own types of the declarations it uses.
// With few source nodes for each declaration node that is most of the work,
// and then a second thread on a core makes the run slower. Measured in ms, 6
// cores with 12 threads, 4 to 12 checkers: t3-mobile has its best time with 6
// (392; 8: 426; 12: 481), t3-web too (528; 553; 585), but VS Code (20 source
// nodes for each declaration node), TypeORM (5) and Sentry (4) with 12. On 16
// vCPUs that do not show such pairs, the T3 apps want 12 to 16. More than 16
// was not measured. A program with 50 000 source nodes (trpc) wants 8 too.
// With a store the checkers share their types. There 16 of 16 vCPUs took 3.4%
// less time than 12 (8 projects). With two threads on a core it was not
// measured.
#[must_use]
pub fn checker_count(size: Size) -> usize {
    if BUILD.load(Ordering::Relaxed) && !store() {
        return 4;
    }
    static CORES: OnceLock<(usize, bool)> = OnceLock::new();
    let (cores, shared) = *CORES.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, Into::into);
        (cores, threads_share_cores())
    });
    count_for(size, cores, shared, store())
}

/// `checker_count` on a machine with `cores` hardware threads. `shared`: two
/// of them share a core. `store`: the checkers do not repeat work.
fn count_for(size: Size, cores: usize, shared: bool, store: bool) -> usize {
    let for_repeated_work = match (shared, store) {
        (true, _) => cores / 2,
        (false, false) => cores * 3 / 4,
        (false, true) => cores,
    };
    let useful = for_repeated_work + 4 * (size.source_nodes / size.declaration_nodes.max(1));
    let filled = (size.source_files.div_ceil(32)).max(size.source_nodes / 5000);
    // Go has 4 checkers. A worker of a store without a CPU only waits.
    let least = if store { cores.min(4) } else { 4 };
    cores.min(16).min(useful).min(filled).max(least)
}

/// True when two hardware threads share a core.
fn threads_share_cores() -> bool {
    #[cfg(target_os = "linux")]
    if let Ok(active) = std::fs::read_to_string("/sys/devices/system/cpu/smt/active") {
        return active.trim() == "1";
    }
    cfg!(target_arch = "x86_64")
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

    /// The count follows the cores, the files and the repeated work.
    #[test]
    fn checker_count_follows_the_machine_and_the_program() {
        let size = |source_files, source_nodes, declaration_nodes| Size {
            source_files,
            source_nodes,
            declaration_nodes,
        };
        // Many declarations for each source node: one checker for each core
        // or for 3 of 4 vCPUs. 201 files fill 7 checkers.
        let small = size(201, 2_000, 60_000);
        for (cores, shared, count) in [
            (2, true, 4),
            (8, true, 4),
            (8, false, 6),
            (12, true, 6),
            (16, true, 7),
            (16, false, 7),
        ] {
            let checkers = count_for(small, cores, shared, false);
            assert_eq!(checkers, count, "{cores} {shared}");
        }
        assert_eq!(count_for(small, 6, false, false), 4);
        assert_eq!(count_for(small, 6, false, true), 6);
        assert_eq!(count_for(small, 8, true, true), 4);
        assert_eq!(count_for(small, 2, true, true), 2);
        assert_eq!(count_for(small, 1, false, true), 1);
        // Few declarations: one for each thread, at most 16.
        let large = size(5_000, 10_000_000, 500_000);
        assert_eq!(count_for(large, 12, true, false), 12);
        assert_eq!(count_for(large, 64, false, false), 16);
        assert_eq!(count_for(size(7, 100, 60_000), 64, false, false), 4);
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
