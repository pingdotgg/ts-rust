//! `tsgo`: the Go port of cmd/tsc.
//!
//! Go: cmd/tsc/main.go `runMain`. Every command line other than `--lsp`
//! and `--api` goes to `execute_tsc::command_line` (Go
//! `execute.CommandLine`), which parses all arguments.
//!
//! The exit code is the Go `ExitStatus` (0 to 6), or a signal ends the
//! process (below). Unported Go code that a run reaches is listed on stderr
//! as `unported: <name> <count>`. Such a run and a panic exit with
//! `EXIT_UNPORTED` (70), a code tsgo never returns, like the other goport
//! bins. A Go panic that the port keeps (`core::go_panic`) ends the run as
//! in Go: the output so far, `panic: <message>` on stderr and exit 2.
//!
//! `--lsp` and `--api` run `cmd::tsgo::lsp::run_lsp` and
//! `cmd::tsgo::api::run_api` (Go cmd/tsc/lsp.go and api.go), the entry
//! points that `goport --lsp` and `goport --api` run too.
//!
//! Go `runWithSignals`: the first SIGINT or SIGTERM cancels the context of
//! the run, and the process ends by that signal once the run has ended. A
//! second one ends the process at once (`wait_signals`, `end_of_run`).
//! Not Go: when the run gets 4 KiB pages, a worker copy of the binary does
//! the work, so the exit does not wait for its memory to unmap (`launch`).
//!
//! As the Go runtime does at start: each thread unblocks the signals that
//! Go must get (`GO_UNBLOCKED`), the signals that Go drops get a handler
//! that does nothing, SIGQUIT prints its name and exits 2, SIGHUP ends the
//! process by SIGHUP, and the soft open-file limit goes up
//! (`go_runtime_start`; PORTING.md "Process start").
//! PORT: Go `core.ApplyDebugStackLimit` (`TS_GO_DEBUG_STACK_LIMIT`) is a
//! debug setting and is skipped. The work runs on a thread with the stack
//! size of `gostd::stack::max_stack_size` (1 GiB with no address space or
//! data limit), like the other goport bins.
//! PORT: Go `osSys` and `newSystem` (cmd/tsc/sys.go) are ported as
//! `OsSystem` and `new_os_system` in execute/tsc/compile.rs.
//! Go `enablevtprocessing_windows.go` is `enable_escape_codes`.
//! PORT: on Windows the main thread ends the process: it returns the exit
//! code from `main` (`exit`).

use std::any::Any;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicBool;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

#[cfg(unix)]
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use ts_goport::cmd::tsgo::api::run_api;
use ts_goport::cmd::tsgo::lsp::run_lsp;
use ts_goport::execute::execute_tsc::{GoTsc, command_line};
use ts_goport::execute::tsc::{EXIT_UNPORTED, System, new_os_system};
use ts_goport::gostd::{Context, context};
use ts_goport::prelude::*;

const UNPORTED_PREFIX: &str = "unported Go code";

#[global_allocator]
static GLOBAL: ts_goport::alloc::Alloc = ts_goport::alloc::Alloc;

/// The `arg0` of a worker (see `launch`) is this word, the launcher's
/// process id, and the number, device and inode of the launcher's end of
/// the pipe that takes the exit code: `tsgo-worker 4242 3 15 81234`. The
/// arguments, not the environment, name a worker, so a process that the
/// worker starts gets nothing of it.
#[cfg(target_os = "linux")]
const WORKER_ARG0: &str = "tsgo-worker";

/// A worker's link to its launcher (see `launch`).
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct Worker {
    /// The number of the launcher's end of the pipe that takes the exit code.
    fd: u32,
    /// The device and inode of that pipe.
    dev: u64,
    ino: u64,
    /// The launcher.
    launcher: rustix::process::Pid,
}

/// What `main` returns: the exit code on Windows (see `exit`). Elsewhere
/// the work thread ends the process.
#[cfg(windows)]
type MainResult = std::process::ExitCode;
#[cfg(not(windows))]
type MainResult = ();

// Go: cmd/tsc/main.go:14 main and :26 runWithSignals (ts#64085)
fn main() -> MainResult {
    // First: before any thread starts, so each thread gets Go's mask.
    #[cfg(target_os = "linux")]
    unblock_go_signals();
    let huge_pages = ts_goport::alloc::start();
    #[cfg(target_os = "linux")]
    if let Some(code) = launch(huge_pages) {
        std::process::exit(code);
    }
    // Unused off Linux (`launch` is Linux only).
    #[cfg(not(target_os = "linux"))]
    let _ = huge_pages;
    // A worker gets its parent-death signal here, or ends when its
    // launcher has ended (`worker`).
    #[cfg(target_os = "linux")]
    let _ = worker();
    ThreadBudget::ONE_PROGRAM.install();
    let (ctx, cancel) = context::with_cancel(&context::background());
    let signals = go_runtime_start();
    #[cfg(windows)]
    interrupts_windows::start(cancel);
    // Go: `System.SinceStart` counts from the process start.
    let start = Instant::now();
    #[cfg(windows)]
    goport_cell::windows::enable_escape_codes();
    install_panic_hook();
    // The thread ends the process itself once `run_main` has written the
    // output, so the exit does not wait for the thread stacks (up to 1 GiB
    // each, `max_stack_size`) to unmap, the thread-local destructors or the
    // join. It is the goroutine of Go's `runWithSignals`. A thread that cannot
    // start ends the process as the Go runtime does (`GoThread`).
    let work = ts_goport::core::GoThread::new()
        .name("tsgo".to_string())
        .stack_size(ts_goport::gostd::stack::max_stack_size())
        .spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| exit(run_main(&ctx, start))));
            // Reached only when `run_main` panics, for example when the lib
            // files are not beside the executable.
            if result.is_err_and(|payload| print_go_panic(payload.as_ref())) {
                exit(EXIT_GO_PANIC);
            }
            // The write drops its error, as the panic hook's do: `eprintln!`
            // panics when stderr is a pipe with no reader, and the exit code
            // must be 70 then too. The work thread ends the process here:
            // the main thread waits for signals.
            let _ = writeln!(std::io::stderr(), "tsgo: work thread failed");
            std::process::exit(EXIT_UNPORTED)
        });
    // PERF (startexit1): this thread waits for the signals that end the
    // run (`go_runtime_start`), where a thread of its own did: each thread
    // is a stack, a malloc arena and a teardown at exit in every run.
    #[cfg(unix)]
    if let Some(signals) = signals {
        wait_signals(signals, &cancel);
    }
    #[cfg(not(unix))]
    let _ = signals;
    // No signals there (wasm).
    #[cfg(not(any(unix, windows)))]
    let _ = cancel;
    #[cfg(windows)]
    {
        drop(work);
        windows_exit::wait_code()
    }
    // The work thread ends the process (above), so this join does not end.
    #[cfg(not(windows))]
    {
        let _ = work.join();
        std::process::exit(EXIT_UNPORTED);
    }
}

/// Runs the work in a worker copy of this binary and returns its exit code
/// (perf16). The worker sends the code over a pipe once its output is
/// written (`exit`), so this process exits before the worker unmaps its
/// memory. With 4 KiB pages that unmap takes about 50 ms for effect (1.3 GB);
/// with huge pages it takes about 4 ms, less than a second process costs
/// (about 1 ms on query check). On Linux 5.9 and later a child that shares the
/// memory does the same for less (`alloc::unmap_after_exit`). So by default
/// the worker runs only on an older kernel, when `alloc::start` says the run
/// gets 4 KiB pages (`huge_pages` false), and when something reaps the worker
/// (`orphans_are_reaped`).
/// `GOPORT_LAUNCH=0` never starts a worker and `GOPORT_LAUNCH=1` always
/// does. None when this process runs the work: it is a worker, no worker is
/// wanted, `--lsp`, `--api` or watch mode (`long_running`: they end on
/// their own), or the worker cannot start. The launcher sends SIGINT,
/// SIGTERM, SIGHUP and the signals that Go throws on to the worker
/// (`forward_signals`), and drops the signals that Go drops, SIGCHLD too
/// (`drop_go_signals`: an ignored SIGCHLD would make `wait` fail). When a
/// signal kills the worker, the launcher ends by the same signal
/// (`end_by_signal`; a pid 1 exits 128 + N, as Go does there), so the
/// caller sees what a run without a worker would give.
#[cfg(target_os = "linux")]
fn launch(huge_pages: bool) -> Option<i32> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let wanted = match std::env::var_os("GOPORT_LAUNCH") {
        Some(v) if v == "0" => false,
        Some(v) if v == "1" => true,
        _ => {
            !huge_pages
                && !ts_goport::alloc::can_unmap_after_exit()
                && ts_goport::alloc::orphans_are_reaped()
        }
    };
    if !wanted || worker().is_some() || long_running() {
        return None;
    }
    let mut args = std::env::args_os();
    args.next()?;
    let args: Vec<_> = args.collect();
    let exe = std::env::current_exe().ok()?;
    // Both ends keep their close-on-exec flag, so the worker and the
    // processes it starts get neither. The worker opens `write` again by
    // the number of `read` (`exit`). THP off (`prctl`) stays off in the
    // worker.
    let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).ok()?;
    let launcher = rustix::process::getpid().as_raw_pid();
    let stat = rustix::fs::fstat(&read).ok()?;
    // Before the worker starts, so a failed start leaves no worker behind.
    let forward = forward_signals();
    drop_go_signals();
    let started = std::process::Command::new(exe)
        .arg0(format!(
            "{WORKER_ARG0} {launcher} {} {} {}",
            read.as_raw_fd(),
            stat.st_dev,
            stat.st_ino
        ))
        .args(args)
        .spawn();
    let Ok(mut worker) = started else {
        // No worker: this process runs the work. `forward` drops here, so
        // its thread ends.
        restore_default_actions();
        return None;
    };
    if let Some(forward) = forward {
        let _ = forward.send(rustix::process::Pid::from_child(&worker));
    }
    // `write` stays open until the worker ends, so the read below ends when
    // the code comes or when the worker has ended without it. The thread
    // does not reap the worker (`NOWAIT`): `wait` below does. When the
    // thread cannot start, `write` closes now and the read ends at once:
    // the launcher then takes the code from the worker's exit, which waits
    // for the worker's memory to unmap. No code or signal is lost, so this
    // port-only thread falls back instead of ending the run (`GoThread`).
    let pid = rustix::process::Pid::from_child(&worker);
    let _ = std::thread::Builder::new()
        .name("worker-exit".to_string())
        .spawn(ts_goport::core::thread_main(move || {
            use rustix::process::{WaitId, WaitIdOptions, waitid};
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
            while let Err(rustix::io::Errno::INTR) = waitid(WaitId::Pid(pid), options) {}
            drop(write);
        }));
    let mut code = [0; 4];
    if std::fs::File::from(read).read_exact(&mut code).is_ok() {
        return Some(i32::from_le_bytes(code));
    }
    // The worker ended without sending a code.
    let status = worker.wait();
    if let Some(signal) = status.as_ref().ok().and_then(ExitStatusExt::signal) {
        // End by the same signal. Where that returns (a pid 1, or a
        // signal that the launcher catches), exit 128 + N below.
        end_by_signal(signal);
    }
    Some(match status {
        Ok(status) => status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
        Err(_) => EXIT_UNPORTED,
    })
}

/// Whether this process lives on after its first build: `--lsp` or `--api`
/// as the first argument (Go cmd/tsc `runMain`), or a watch option anywhere
/// (`--watch` or `-w`; Go `getInputOptionName`: one or two leading '-', any
/// case).
#[cfg(target_os = "linux")]
fn long_running() -> bool {
    std::env::args_os().skip(1).enumerate().any(|(i, arg)| {
        let Some(arg) = arg.to_str() else {
            return false;
        };
        let name = arg.strip_prefix('-').unwrap_or_default();
        let name = name.strip_prefix('-').unwrap_or(name);
        (i == 0 && matches!(arg, "--lsp" | "--api"))
            || name.eq_ignore_ascii_case("watch")
            || name.eq_ignore_ascii_case("w")
    })
}

/// This process as a worker (see `launch`): its `arg0` is `WORKER_ARG0`
/// with a launcher and its pipe, and its parent is that launcher. The
/// first call decides, at the start of `main`. A worker gets a
/// parent-death SIGKILL, so it ends when its launcher ends, as a killed Go
/// tsgo stops at once.
/// A process whose `arg0` names a launcher that is not its parent runs as
/// a plain tsgo, unless that launcher has ended (`has_ended`). Then this
/// process is the launcher's worker and the launcher died before the
/// parent check (a SIGKILL soon after the start), so it kills itself, as
/// the parent-death signal would have. std and rustix have no safe way to
/// set that signal between fork and exec, so the launcher can also die
/// after the check and before the signal is set: the second parent check
/// finds that.
#[cfg(target_os = "linux")]
fn worker() -> Option<Worker> {
    use rustix::process::{Signal, getpid, getppid, kill_process, set_parent_process_death_signal};
    static WORKER: goport_cell::once::OnceLock<Option<Worker>> = goport_cell::once::OnceLock::new();
    *WORKER.get_or_init(|| {
        let arg0 = std::env::args_os().next()?;
        let rest = arg0
            .to_str()?
            .strip_prefix(WORKER_ARG0)?
            .strip_prefix(' ')?;
        let mut fields = rest.split(' ');
        let launcher = rustix::process::Pid::from_raw(fields.next()?.parse().ok()?)?;
        let fd = fields.next()?.parse().ok()?;
        let dev = fields.next()?.parse().ok()?;
        let ino = fields.next()?.parse().ok()?;
        if fields.next().is_some() {
            return None;
        }
        if getppid() == Some(launcher) {
            let _ = set_parent_process_death_signal(Some(Signal::KILL));
            if getppid() == Some(launcher) {
                return Some(Worker {
                    fd,
                    dev,
                    ino,
                    launcher,
                });
            }
        } else if !has_ended(launcher) {
            return None;
        }
        let _ = kill_process(getpid(), Signal::KILL);
        std::process::exit(EXIT_UNPORTED)
    })
}

/// Whether the process `pid` has ended: it is gone, or it is a zombie (it
/// has ended and its parent has not reaped it yet). The state is the field
/// after the command name in /proc/<pid>/stat. Without that file, or
/// without this process's own /proc (`own_proc`: there the file is of
/// another process), `kill` with no signal tells only whether the process
/// is gone: a zombie launcher then gives a plain tsgo.
#[cfg(target_os = "linux")]
fn has_ended(pid: rustix::process::Pid) -> bool {
    let path = format!("/proc/{}/stat", pid.as_raw_pid());
    match own_proc().then(|| std::fs::read(path)) {
        // `<pid> (<name>) <state> ...`: the name can hold ") ".
        Some(Ok(stat)) => {
            let name_end = stat.iter().rposition(|&b| b == b')');
            let state = name_end.and_then(|end| stat.get(end + 2));
            matches!(state, Some(b'Z' | b'X'))
        }
        _ => rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH),
    }
}

/// Whether /proc is the /proc of this process's PID namespace, so that
/// /proc/<pid> is the process `pid`. In a PID namespace that has the /proc
/// of another one (`bwrap --unshare-pid` without `--proc`, `unshare -pf`
/// without `--mount-proc`), /proc/<pid> is another process or none: for
/// the pid of a worker it can be a kernel thread whose parent has the pid
/// of the launcher. The `NSpid` line of /proc/self/status has this process's
/// pid in each PID namespace from the one of /proc down to its own, so it
/// is the one pid that `getpid` gives only in its own /proc. A kernel
/// without that line (before 4.1) has the `Pid` line, the pid in the
/// namespace of /proc. False without /proc.
#[cfg(target_os = "linux")]
fn own_proc() -> bool {
    static OWN_PROC: goport_cell::once::OnceLock<bool> = goport_cell::once::OnceLock::new();
    *OWN_PROC.get_or_init(|| {
        let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
            return false;
        };
        let pid = rustix::process::getpid().as_raw_pid().to_string();
        let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name));
        match field("NSpid:") {
            Some(pids) => pids.split_whitespace().eq([pid.as_str()]),
            None => field("Pid:").map(str::trim) == Some(pid.as_str()),
        }
    })
}

/// Whether `signal`, a SIGHUP or a SIGINT, was ignored (`SIG_IGN`) when this
/// process started (`nohup`, `trap '' INT`). The first call reads both, before
/// this process sets a handler for them. Go keeps an ignored SIGHUP
/// (`sigInstallGoHandler`), and so does tsgo: it sets no handler for it
/// (`go_runtime_start`, `forward_signals`). Go takes an ignored SIGINT
/// (`signal.Notify`), but the process then does not end by the signal
/// (`die_from_signal`).
#[cfg(unix)]
fn ignored_at_start(signal: i32) -> bool {
    static IGNORED: goport_cell::once::OnceLock<[bool; 2]> = goport_cell::once::OnceLock::new();
    let [hup, int] = *IGNORED.get_or_init(|| [SIGHUP, SIGINT].map(goport_cell::signal::is_ignored));
    (signal == SIGHUP && hup) || (signal == SIGINT && int)
}

/// Sends each SIGINT, SIGTERM and SIGHUP and each signal that Go throws
/// (`GO_THROWN`) that the launcher gets on to the worker, on a thread. So a
/// signal reaches the work as in a run without a worker: SIGINT and SIGTERM
/// cancel the run there (`wait_signals` counts one that went to the whole
/// process group once); SIGQUIT prints its name there once, also when it
/// went to the whole process group; SIGHUP ends the worker
/// (`die_from_signal`) and then the launcher by the same signal. Without
/// this, the signal would end the launcher and then the parent-death signal
/// would kill the worker, and a launcher that is pid 1 would not get SIGHUP
/// at all (`end_by_signal`).
/// An exec keeps an ignored signal but gives a caught one its default action.
/// So the thread takes a SIGINT that was ignored at start only after the worker
/// has started, and never a SIGHUP that was: the worker then sees the caller's
/// action (`ignored_at_start`). The others are taken before the worker starts.
/// The worker can write output before this thread runs, and a signal that comes
/// then must not find the default action (a pid 1 would lose it).
/// `launch` calls it before it starts the worker and sends the worker's pid
/// to the returned sender; a signal that comes first waits for it. When no
/// worker starts, `launch` drops the sender and the thread ends.
/// Each signal also waits until the worker catches it (`caught`), for at
/// most `HOLD_LIMIT` after the worker starts, and only with this process's
/// own /proc (`own_proc`). Otherwise it goes on at once. Each signal waits
/// on its own, so one that waits does not hold a later one.
/// The thread starts as a Go runtime thread does (`GoThread`): when the OS
/// refuses it, the launcher ends with Go's text and exit 2, before there is
/// a worker. Go has no launcher, so its process gets every signal; a
/// launcher that went on without this thread would drop them (dropping
/// `signals` removes their actions, not their handlers).
#[cfg(target_os = "linux")]
fn forward_signals() -> Option<goport_cell::channel::Sender<rustix::process::Pid>> {
    let thrown = GO_THROWN.iter().map(|(signal, _)| signal.as_raw());
    let others = [SIGTERM, SIGHUP, SIGINT].into_iter();
    let taken = thrown.chain(others.filter(|&signal| !ignored_at_start(signal)));
    let mut signals = signal_hook::iterator::Signals::new(taken).ok()?;
    let (send, receive) = goport_cell::channel::channel();
    ts_goport::core::GoThread::new()
        .name("forward-signals".to_string())
        .spawn(move || {
            let Ok(pid) = receive.recv() else {
                return;
            };
            // The worker has started.
            let limit = own_proc().then(|| Instant::now() + HOLD_LIMIT);
            let _ = signals.add_signal(SIGINT);
            // The signals that wait, in the order they came, each once.
            let mut held: Vec<rustix::process::Signal> = Vec::new();
            // The files are read at once, then after pauses of 1, 2, 4
            // and 8 ms, then every 8 ms.
            let mut pause = std::time::Duration::from_millis(1);
            loop {
                let came = if held.is_empty() {
                    signals.wait()
                } else {
                    signals.pending()
                };
                for signal in came.filter_map(rustix::process::Signal::from_named_raw) {
                    if !held.contains(&signal) {
                        held.push(signal);
                        pause = std::time::Duration::from_millis(1);
                    }
                }
                held.retain(|&signal| {
                    let wait = limit.is_some_and(|until| caught(pid, signal, until) == Some(false));
                    if !wait {
                        let _ = rustix::process::kill_process(pid, signal);
                    }
                    wait
                });
                if !held.is_empty() {
                    std::thread::sleep(pause);
                    pause = (pause * 2).min(std::time::Duration::from_millis(8));
                }
            }
        });
    Some(send)
}

/// Whether the worker `pid` catches `signal` now (`forward_signals`), so a
/// forwarded signal finds the handlers that the worker sets at its start
/// (`go_runtime_start`) and does not end it by the default action. A signal
/// that came before them (soon after the start, or while the start of
/// `forward_signals` was tried again) waits: Go sets its handlers before
/// `main`, and takes SIGINT and SIGTERM before any work (cmd/tsc/main.go:30).
/// The kernel lists the caught signals in /proc/<pid>/status (`SigCgt`, a
/// hex mask with bit N-1 for signal N). The caller calls it only with this
/// process's own /proc (`own_proc`). None when the signal must not wait
/// any longer: the worker has ended, that file does not show a live child
/// of this process, or it is `until`.
/// PORT: signal-hook sets the handler (the bit) a moment before it
/// publishes the action that the handler runs (signal-hook-registry 1.4.8
/// `register_unchecked_impl`), so a signal sent on in between does nothing.
/// Followups9 round b also waited for the thread that the worker starts
/// after it has registered the signal. That thread gets its name only when
/// it first runs, so the wait held signals longer, and under CPU load a
/// short run with a launcher lost more of them (PORTING.md "Process start").
#[cfg(target_os = "linux")]
fn caught(
    pid: rustix::process::Pid,
    signal: rustix::process::Signal,
    until: Instant,
) -> Option<bool> {
    if Instant::now() >= until {
        return None;
    }
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid.as_raw_pid())).ok()?;
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
    };
    let launcher = rustix::process::getpid().as_raw_pid().to_string();
    let child = field("PPid:") == Some(launcher.as_str());
    let live = field("State:").is_some_and(|state| !state.starts_with(['Z', 'X']));
    let mask = field("SigCgt:").and_then(|mask| u64::from_str_radix(mask, 16).ok());
    let mask = mask.filter(|_| child && live)?;
    let bit = 1u64 << (signal.as_raw() - 1).unsigned_abs();
    Some(mask & bit != 0)
}

/// How long after the worker starts a forwarded signal can wait for the
/// worker's handlers (`caught`). The worker sets them a few milliseconds
/// after its start. After this time a signal goes on at once, as without
/// the wait, so no wait lasts the whole run (a worker that is stopped at
/// its start, for example).
#[cfg(target_os = "linux")]
const HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Gives the signals that `forward_signals` took their default actions back
/// when `launch` starts no worker after that: dropping its `Signals` removes
/// their actions, not their handlers, so they would do nothing until the run
/// sets its own handlers. A run that never was a launcher has the default
/// actions there. Each one does its default action while `DEFAULT_ACTIONS`
/// is set (`register_conditional_default`); `go_runtime_start` clears it once
/// its handlers are set.
/// PORT: std and rustix have no safe `SIG_DFL`; signal-hook sets it and
/// raises the signal again. SIGSTKFLT is not in signal-hook's table, so
/// it does nothing there until `go_runtime_start`.
#[cfg(target_os = "linux")]
fn restore_default_actions() {
    // In a pid 1 the default actions do nothing (`end_by_signal`), as the
    // handlers without actions do. signal-hook's would abort there.
    if rustix::process::getpid().is_init() {
        return;
    }
    let set = DEFAULT_ACTIONS.get_or_init(|| Arc::new(AtomicBool::new(true)));
    let thrown = GO_THROWN.iter().map(|(signal, _)| signal.as_raw());
    let hup = (!ignored_at_start(SIGHUP)).then_some(SIGHUP);
    for signal in thrown.chain([SIGINT, SIGTERM]).chain(hup) {
        let _ = signal_hook::flag::register_conditional_default(signal, set.clone());
    }
}

/// See `restore_default_actions`, which sets it.
#[cfg(target_os = "linux")]
static DEFAULT_ACTIONS: goport_cell::once::OnceLock<Arc<AtomicBool>> =
    goport_cell::once::OnceLock::new();

/// Signals that the Go runtime catches and drops when no `signal.Notify`
/// asks for them: `_SigNotify` alone or with `_SigUnblock` or `_SigIgn`,
/// without `_SigDefault`, in `runtime/sigtab_linux_generic.go` (go1.27.1).
/// The default action of SIGCHLD, SIGURG and SIGWINCH (`_SigIgn`) does
/// nothing too, but Go sets its handler also when they were ignored at
/// start. The real-time signals 35 to 64 (`GO_DROPPED_RT`) are such
/// signals too; Go leaves 32 to 34 to the C library. SIGPIPE is apart: Go
/// has its own rule for stdout and stderr. Go sets no handler for SIGCONT
/// and the stop signals (`_SigDefault`).
#[cfg(target_os = "linux")]
const GO_DROPPED: [rustix::process::Signal; 12] = {
    use rustix::process::Signal;
    [
        Signal::USR1,
        Signal::USR2,
        Signal::ALARM,
        Signal::CHILD,
        Signal::URG,
        Signal::XCPU,
        Signal::XFSZ,
        Signal::VTALARM,
        Signal::PROF,
        Signal::WINCH,
        Signal::IO,
        Signal::POWER,
    ]
};

/// The real-time signals that Go drops (see `GO_DROPPED`).
#[cfg(target_os = "linux")]
const GO_DROPPED_RT: std::ops::RangeInclusive<i32> = 35..=64;

/// Signals for which the Go runtime prints the name from its table and
/// exits 2 (`_SigThrow` in `runtime/sigtab_linux_generic.go`), also when the
/// signal was ignored at start: Go keeps an inherited `SIG_IGN` only for
/// SIGHUP and SIGINT (`runtime/signal_unix.go` `sigInstallGoHandler`).
/// PORT: Go then prints the goroutines; the port prints only the name.
/// PORT: SIGABRT and SIGTRAP keep their default actions: Rust's abort (a
/// stack overflow too) raises SIGABRT, and debuggers use SIGTRAP.
#[cfg(target_os = "linux")]
const GO_THROWN: [(rustix::process::Signal, &str); 3] = {
    use rustix::process::Signal;
    [
        (Signal::QUIT, "SIGQUIT: quit"),
        (Signal::STKFLT, "SIGSTKFLT: stack fault"),
        (Signal::SYS, "SIGSYS: bad system call"),
    ]
};

/// The signals that the Go runtime unblocks on each of its threads, so a
/// caller cannot block them (`runtime/signal_unix.go` `minitSignalMask` and
/// `blockableSig`, go1.27.1): `_SigUnblock`, `_SigKill` or `_SigThrow` in
/// `runtime/sigtab_linux_generic.go`, and SIGURG, its preemption signal
/// (`unblock_go_signals`).
/// PORT: Go also unblocks the signals 32 to 34 (`_SigUnblock`). nix's
/// `SigSet` has no real-time signals, so tsgo keeps them as the caller set
/// them (glibc does not block 32 and 33, its own signals).
/// PORT: with `GODEBUG=asyncpreemptoff=1` Go lets a caller block SIGURG.
/// tsgo does not read `GODEBUG`; both drop SIGURG (`GO_DROPPED`).
#[cfg(target_os = "linux")]
const GO_UNBLOCKED: [nix::sys::signal::Signal; 15] = {
    use nix::sys::signal::Signal;
    [
        Signal::SIGHUP,
        Signal::SIGINT,
        Signal::SIGQUIT,
        Signal::SIGILL,
        Signal::SIGTRAP,
        Signal::SIGABRT,
        Signal::SIGBUS,
        Signal::SIGFPE,
        Signal::SIGSEGV,
        Signal::SIGTERM,
        Signal::SIGSTKFLT,
        Signal::SIGCHLD,
        Signal::SIGURG,
        Signal::SIGPROF,
        Signal::SIGSYS,
    ]
};

// Go: runtime/signal_unix.go minitSignalMask (go1.27.1)
/// Unblocks the signals that Go unblocks on each of its threads
/// (`GO_UNBLOCKED`). `main` calls it first, before any thread starts, so
/// each thread gets the new mask: in tsgo, in a launcher and in its worker.
/// A process that tsgo starts gets the mask of the thread that starts it
/// (std `Command` keeps it), so the caller's mask without these signals,
/// as from Go: Go saves the mask of the thread before the fork and the
/// child sets it (runtime/proc.go `syscall_runtime_BeforeFork`,
/// `syscall_runtime_AfterForkInChild`).
#[cfg(target_os = "linux")]
fn unblock_go_signals() {
    use nix::sys::signal::SigSet;
    let _ = GO_UNBLOCKED
        .into_iter()
        .collect::<SigSet>()
        .thread_unblock();
}

/// Gives each signal that Go drops (`GO_DROPPED`, `GO_DROPPED_RT`) a handler
/// that does nothing. Not `SIG_IGN`: an exec resets a caught signal to its
/// default action, so a process that tsgo starts gets the default actions,
/// as from Go, also when tsgo got them ignored. An ignored SIGCHLD also
/// changes tsgo itself: the kernel then reaps each child when it ends, so
/// a wait for it fails (ECHILD). `launch` calls it before it starts the
/// worker, and `go_runtime_start` before the run starts a process.
#[cfg(target_os = "linux")]
fn drop_go_signals() {
    let dropped = Arc::new(AtomicBool::new(false));
    let signals = GO_DROPPED.iter().map(|signal| signal.as_raw());
    for signal in signals.chain(GO_DROPPED_RT) {
        let _ = signal_hook::flag::register(signal, dropped.clone());
    }
}

/// The start of a process that runs the work, as the Go runtime and the Go
/// `syscall` package start: the signals that Go drops get a handler that
/// does nothing (`drop_go_signals`), a signal that Go throws (`GO_THROWN`)
/// ends the process (`throw`), SIGHUP ends it by SIGHUP, unless it was
/// ignored at start (`die_from_signal`, `ignored_at_start`; as a pid 1 it
/// exits 129, where the default action would do nothing), the soft open-file
/// limit goes up to one below the hard limit
/// (`gostd::rlimit::raise_open_file_limit`), and fd 1 is checked for
/// `O_NONBLOCK`, as Go `os.NewFile` does at start (`stdio::init`).
/// Not Go: the threads that emit do not start under a memory limit.
/// It takes SIGINT and SIGTERM too, as Go's `runWithSignals` does first.
/// Returns all these signals. The main thread waits for them on a pipe
/// (`wait_signals`); Go throws in the signal handler, with no thread. None
/// when they cannot be registered (no file is left for the pipe): then they
/// keep their default actions, and each one ends the process at once.
/// PORT: systems other than Linux keep the default actions of the other
/// signals (Go's tables differ there).
fn go_runtime_start() -> Option<GoSignals> {
    ts_goport::execute::tsc::stdio::init();
    ts_goport::gostd::rlimit::raise_open_file_limit();
    #[cfg(target_os = "linux")]
    {
        if ts_goport::gostd::stack::memory_limit().is_some() {
            // `tsc -b` checks some programs at the same time, and the threads
            // of their emit pools take most of the limit. Without a pool, the
            // checkers write the files.
            ts_goport::program::set_emit_threads(Some(0));
        }
        drop_go_signals();
    }
    #[cfg(unix)]
    {
        // Read before the handler of SIGINT is set.
        let _ = ignored_at_start(SIGINT);
        let taken = [SIGINT, SIGTERM].into_iter();
        #[cfg(target_os = "linux")]
        let taken = {
            let thrown = GO_THROWN.iter().map(|(signal, _)| signal.as_raw());
            let hup = (!ignored_at_start(SIGHUP)).then_some(SIGHUP);
            taken.chain(thrown).chain(hup)
        };
        let signals = GoSignals::new(std::iter::empty::<i32>()).ok()?;
        let handle = signals.handle();
        let last = Arc::new(AtomicUsize::new(0));
        // The handler sets `last` before it writes to the pipe: a run that ends
        // at the same time must see the signal (`end_of_run`).
        for signal in [SIGINT, SIGTERM] {
            let number = usize::try_from(signal).unwrap_or_default();
            let _ = signal_hook::flag::register_usize(signal, last.clone(), number);
        }
        for signal in taken {
            handle.add_signal(signal).ok()?;
        }
        let _ = INTERRUPTS.set(Interrupts { last, handle });
        #[cfg(target_os = "linux")]
        if let Some(flag) = DEFAULT_ACTIONS.get() {
            flag.store(false, Ordering::SeqCst);
        }
        Some(signals)
    }
    #[cfg(not(unix))]
    None
}

/// The signals that `go_runtime_start` registers (Unix), or none. Each one
/// comes with the facts of the kernel about it, such as its sender.
#[cfg(unix)]
type GoSignals =
    signal_hook::iterator::SignalsInfo<signal_hook::iterator::exfiltrator::WithRawSiginfo>;
#[cfg(not(unix))]
type GoSignals = std::convert::Infallible;

/// SIGINT and SIGTERM for the thread of the work (`end_of_run`).
#[cfg(unix)]
struct Interrupts {
    /// The last one that came, or 0. The signal handler sets it, also when the
    /// main thread has not taken the signal yet, and so does the main thread
    /// before it cancels the run.
    last: Arc<AtomicUsize>,
    /// Ends the wait of the main thread, as Go's `done` does.
    handle: signal_hook::iterator::Handle,
}

#[cfg(unix)]
static INTERRUPTS: goport_cell::once::OnceLock<Interrupts> = goport_cell::once::OnceLock::new();

/// Completed by the main thread when the run has ended and no signal came.
#[cfg(unix)]
static NO_SIGNAL: std::sync::Once = std::sync::Once::new();

// Go: cmd/tsc/main.go:25 runWithSignals (ts#64085), the loop
/// Waits for the signals of `go_runtime_start` and ends the process by them.
/// The first SIGINT or SIGTERM cancels the context of the run. The run then
/// stops at its next step, writes its profiles and ends its content mappers,
/// and the process ends by the signal (`end_of_run`). A second one ends the
/// process at once, and so do SIGHUP and a signal that Go throws (`throw`).
/// Returns only when the wait fails.
/// PORT: a worker (see `launch`) gets a Ctrl+C two times: from the terminal,
/// and from its launcher, which got it from the terminal too. So it counts
/// the signals of the launcher and the others apart. The larger number is how
/// many came.
#[cfg(unix)]
fn wait_signals(mut signals: GoSignals, cancel: &context::CancelFunc) {
    let mut interrupted = None;
    let mut came = [0, 0];
    for info in signals.forever() {
        let signal = info.si_signo;
        if signal != SIGINT && signal != SIGTERM {
            #[cfg(target_os = "linux")]
            if let Some((_, name)) = GO_THROWN.iter().find(|(s, _)| s.as_raw() == signal) {
                throw(name);
            }
            die_from_signal(signal);
        }
        #[cfg(target_os = "linux")]
        let sent_on = worker().is_some_and(|worker| {
            goport_cell::signal::sender(&info) == worker.launcher.as_raw_pid()
        });
        #[cfg(not(target_os = "linux"))]
        let sent_on = false;
        let before = came[0].max(came[1]);
        came[usize::from(sent_on)] += 1;
        if came[0].max(came[1]) == before {
            continue;
        }
        if interrupted.is_some() {
            die_from_signal(signal);
        }
        interrupted = Some(signal);
        // `end_of_run` sees each signal that cancels the run, also one that
        // came before its handler set `last` (in `go_runtime_start`).
        if let Some(interrupts) = INTERRUPTS.get() {
            let number = usize::try_from(signal).unwrap_or_default();
            interrupts.last.store(number, Ordering::SeqCst);
        }
        cancel();
    }
    // The run has ended. A signal that came as it ended counts too.
    let last = INTERRUPTS.get().map(|i| i.last.load(Ordering::SeqCst));
    let last = last.and_then(|last| i32::try_from(last).ok());
    if let Some(signal) = interrupted.or(last.filter(|&last| last != 0)) {
        die_from_signal(signal);
    }
    NO_SIGNAL.call_once(|| ());
}

// Go: cmd/tsc/main.go:25 runWithSignals (ts#64085), the case of `done`
/// The run has ended. Returns when no SIGINT or SIGTERM came. Else the main
/// thread ends the process by the signal, and the status is lost, as in Go.
/// A client can end a server with a signal and close its stdin at the same
/// moment. The main thread can then have the signal while its handler has not
/// run yet, so this thread sees nothing. For a `server` the main thread says
/// that no signal came: it runs the handler before all else. Other runs do
/// not wait for it (about 0.1 ms).
fn end_of_run(server: bool) {
    #[cfg(unix)]
    if let Some(interrupts) = INTERRUPTS.get() {
        // One that came as the run ended can still wait for its thread.
        goport_cell::signal::take_waiting(&[SIGINT, SIGTERM]);
        if server || interrupts.last.load(Ordering::SeqCst) != 0 {
            let _ = std::io::stdout().flush();
            interrupts.handle.close();
            NO_SIGNAL.wait();
        }
    }
    #[cfg(windows)]
    interrupts_windows::end_of_run();
    #[cfg(not(unix))]
    let _ = server;
}

/// `wait_signals` and `end_of_run` for Windows, which has no signals: Ctrl+C,
/// Ctrl+Break, and the end of the window or of the session. Windows calls the
/// handler on a thread of its own.
#[cfg(windows)]
mod interrupts_windows {
    use std::sync::atomic::{AtomicBool, Ordering};
    use ts_goport::gostd::context::CancelFunc;

    // Go: osutil/signal_other.go:8 ExitWithSignal (ts#64085)
    const EXIT_INTERRUPTED: i32 = 1;

    static INTERRUPTED: AtomicBool = AtomicBool::new(false);

    pub(super) fn start(cancel: CancelFunc) {
        goport_cell::windows::on_end(move || {
            if INTERRUPTED.swap(true, Ordering::SeqCst) {
                ts_goport::execute::tsc::stdio::flush_cli_stdout_at_exit();
                std::process::exit(EXIT_INTERRUPTED);
            }
            cancel();
        });
    }

    pub(super) fn end_of_run() {
        if INTERRUPTED.load(Ordering::SeqCst) {
            super::exit(EXIT_INTERRUPTED);
        }
    }
}

/// Ends the process after a signal that Go throws (`GO_THROWN`), as the Go
/// runtime does: it writes `name` to fd 2 with a raw write, sends the code
/// to the launcher in a worker (`send_code`) and exits 2 (`EXIT_GO_PANIC`,
/// the exit code of a Go fatal error). An error of the write (a closed or
/// broken stderr) is ignored, as in Go.
/// First it writes the stdout bytes that a report keeps on a regular file
/// (`stdio::flush_cli_stdout_at_exit`), so the file has the pieces written
/// so far, as Go's has (`os.Stdout` has no buffer). It skips them when
/// another thread holds their lock. It waits for no lock, so it cannot
/// wait for the work thread: that thread can hold the stdout or stderr
/// lock in a write that blocks on a full pipe. So it ends with `_exit`:
/// `std::process::exit` flushes the std stdout buffer when no other thread
/// holds its lock, and waits when another thread is in its cleanup.
#[cfg(target_os = "linux")]
fn throw(name: &str) -> ! {
    ts_goport::execute::tsc::stdio::flush_cli_stdout_at_exit();
    let line = format!("{name}\n");
    let _ = rustix::io::write(rustix::stdio::stderr(), line.as_bytes());
    if let Some(worker) = worker() {
        send_code(worker, EXIT_GO_PANIC);
    }
    signal_hook::low_level::exit(EXIT_GO_PANIC)
}

// Go: osutil/signal_unix.go:15 ExitWithSignal (ts#64085)
/// Ends the process after SIGINT and SIGTERM (`wait_signals`), and after
/// SIGHUP as the Go runtime ends it after a signal with `_SigKill` in its
/// table when no `signal.Notify` asks for it (`dieFromSignal`). First it
/// writes the kept stdout bytes, as `throw` does, so a file has the pieces
/// written so far, as Go's has. Then it ends by the signal
/// (`end_by_signal`), or, as a pid 1 or when the caller ignored the signal,
/// exits 128 + N, as Go does there. It sends no code: a launcher takes the
/// signal or the code from the worker's exit and ends by it too. It ends
/// with `_exit`, as `throw` does.
#[cfg(unix)]
fn die_from_signal(signal: i32) -> ! {
    ts_goport::execute::tsc::stdio::flush_cli_stdout_at_exit();
    if !ignored_at_start(signal) {
        end_by_signal(signal);
    }
    signal_hook::low_level::exit(128 + signal)
}

/// Ends this process by `signal` with the default action of the signal, as
/// Go `dieFromSignal` does, so the caller sees a process that the signal
/// ended. It sets the default action, unblocks the signal and raises it.
/// It returns in the pid 1 of a PID namespace (`docker run` without
/// `--init`, `unshare -pf`, `bwrap --as-pid-1`): the kernel drops a signal
/// with the default action that such a process sends itself. Go then exits
/// 128 + N, as a shell reports a process that a signal ended, and so does
/// each caller. It also returns for a signal that has no entry in
/// signal-hook's table (SIGPWR, SIGSTKFLT, the real-time signals) or that
/// the table takes as ignored (SIGIO).
/// PORT: std and rustix have no safe `SIG_DFL`. signal-hook sets it, and
/// it calls `abort` when the raise returns; in a pid 1, glibc's `abort`
/// then ends the process by SIGSEGV (rc 139, maybe a core file). So a pid
/// 1 does not raise the signal. Go raises it, and the kernel drops it.
#[cfg(unix)]
fn end_by_signal(signal: i32) {
    if rustix::process::getpid().is_init() {
        return;
    }
    let _ = signal_hook::low_level::emulate_default_handler(signal);
}

/// Ends the process with `code` once the work has written its output. A
/// worker (see `launch`) flushes stdout and sends the code (`send_code`).
/// On Windows it hands the code to the main thread (`windows_exit`).
fn exit(code: i32) -> ! {
    #[cfg(target_os = "linux")]
    if let Some(worker) = worker() {
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        send_code(worker, code);
    } else {
        ts_goport::alloc::unmap_after_exit();
    }
    #[cfg(windows)]
    windows_exit::hand_off(code);
    #[cfg(not(windows))]
    std::process::exit(code);
}

/// On Windows `std::process::exit` is `ExitProcess`, which skips the C
/// runtime's `atexit` handlers. A PGO-instrumented build writes its profile
/// in one (the release workflow trains on Windows), so the work thread hands
/// its code to the main thread, which returns it from `main`; the C runtime
/// then runs the handlers and ends the process.
#[cfg(windows)]
mod windows_exit {
    use std::process::ExitCode;
    use std::sync::{Condvar, Mutex, PoisonError};

    static CODE: Mutex<Option<i32>> = Mutex::new(None);
    static CODE_SET: Condvar = Condvar::new();

    /// Sets the exit code for the main thread and waits for the end.
    pub(super) fn hand_off(code: i32) -> ! {
        *CODE.lock().unwrap_or_else(PoisonError::into_inner) = Some(code);
        CODE_SET.notify_one();
        loop {
            std::thread::park();
        }
    }

    /// Waits for the code of `hand_off`. The tsc exit codes fit in a byte.
    pub(super) fn wait_code() -> ExitCode {
        let mut code = CODE.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(code) = *code {
                return ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX));
            }
            code = CODE_SET.wait(code).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Sends `code` to the launcher of `worker` (see `launch`). First it points
/// stdout and stderr at /dev/null, so a reader of the launcher's output gets
/// its end of file when the launcher ends, while this process unmaps its
/// memory. It takes no std lock (`throw`).
#[cfg(target_os = "linux")]
fn send_code(worker: Worker, code: i32) {
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    use std::os::fd::AsRawFd;
    if let Ok(null) = std::fs::File::options().write(true).open("/dev/null") {
        let _ = rustix::stdio::dup2_stdout(&null);
        let _ = rustix::stdio::dup2_stderr(&null);
    }
    // The launcher's end of the pipe, by its number, through /proc. Only
    // with this process's own /proc (`own_proc`): in another one,
    // /proc/<launcher> is another process or none. The code goes only to a
    // FIFO with the device and inode that the launcher passed. The first
    // open (`O_PATH`) only names the file and opens no FIFO or device, so
    // it cannot wait or change another file. The open for writing opens
    // the checked file again through /proc/self/fd (this process's own
    // files in any /proc that shows it), not the path, and does not wait
    // for a reader (`O_NONBLOCK`). Each new file has a close-on-exec flag.
    // Without its own /proc, or when an open fails, the launcher takes the
    // code from the worker's exit.
    if !own_proc() {
        return;
    }
    let path = format!("/proc/{}/fd/{}", worker.launcher.as_raw_pid(), worker.fd);
    let Ok(file) = open(path, OFlags::PATH | OFlags::CLOEXEC, Mode::empty()) else {
        return;
    };
    let checked = fstat(&file).is_ok_and(|stat| {
        FileType::from_raw_mode(stat.st_mode) == FileType::Fifo
            && stat.st_dev == worker.dev
            && stat.st_ino == worker.ino
    });
    let again = format!("/proc/self/fd/{}", file.as_raw_fd());
    let flags = OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    if checked && let Ok(pipe) = open(again, flags, Mode::empty()) {
        let _ = std::fs::File::from(pipe).write_all(&code.to_le_bytes());
    }
}

// Go: cmd/tsc/main.go:64 run
// PORT: the arguments are the port form of the Go `osutil.Args()` bytes (see
// `scanner_util::GO_STRING_MARKER`). The system writer writes the Go bytes
// of the output (`GoOutput`).
fn run_main(ctx: &Context, start: Instant) -> i32 {
    let mut args: Vec<String> = ts_goport::frontend::osutil::args()[1..].to_vec();

    if let Some(first) = args.first() {
        match first.as_str() {
            "--lsp" => {
                let run = || run_lsp(ctx, &args[1..]);
                return finish(catch_unwind(AssertUnwindSafe(run)), true);
            }
            "--api" => {
                let run = || run_api(ctx, &args[1..]);
                return finish(catch_unwind(AssertUnwindSafe(run)), true);
            }
            // Not in Go: Oxlint starts it (`lint`).
            #[cfg(not(target_family = "wasm"))]
            "--lint" => {
                let run = || ts_goport::lint::run_command(ctx, &args[1..]);
                return finish(catch_unwind(AssertUnwindSafe(run)), false);
            }
            _ => {}
        }
    }

    // PORT: not in Go (fastmode1). Go has no `--fast`: where Go's parser
    // reads it as an option name, it becomes an empty argument, which Go's
    // option parsing skips (`take_flag`).
    ts_goport::fast_mode::take_flag(&mut args);

    // PORT: Go `newSystem()` calls `os.Exit` on this error.
    let sys = match new_os_system() {
        Ok(sys) => sys,
        Err(status) => return status.code(),
    };
    let sys: Rc<dyn System> = Rc::new(sys.with_start(start));
    let result = catch_unwind(AssertUnwindSafe(|| {
        command_line(ctx, sys.clone(), &args, &GoTsc).status.code()
    }));
    // `--showConfig` output has no trailing newline, and
    // `std::process::exit` runs no destructors, so flush here.
    let _ = sys.writer().borrow_mut().flush();
    finish(result, false)
}

/// Prints a Go panic and the unported counts and returns the exit code:
/// `EXIT_UNPORTED` when the run panicked or reached unported code,
/// `EXIT_GO_PANIC` after a Go panic, else `result`. When a signal came and
/// the run ended by itself, the signal ends the process (`end_of_run`).
fn finish(result: std::thread::Result<i32>, server: bool) -> i32 {
    let ended = result.is_ok();
    let code = match result {
        Ok(code) => code,
        Err(payload) if print_go_panic(payload.as_ref()) => EXIT_GO_PANIC,
        Err(payload) => {
            note_panic(payload.as_ref());
            EXIT_UNPORTED
        }
    };
    if report_unported() {
        return EXIT_UNPORTED;
    }
    if ended {
        end_of_run(server);
    }
    code
}

/// Prints `unported: <name> <count>` lines to stderr. True when any.
fn report_unported() -> bool {
    let unported = unported_report();
    let mut stderr = std::io::stderr().lock();
    for (name, count) in &unported {
        let _ = writeln!(stderr, "unported: {name} {count}");
    }
    !unported.is_empty()
}

/// Keeps unported panics quiet (they are counted) and prints other panics.
/// The run prints a Go panic, also a `panic!` of the port
/// (`core::TEXT_IS_GO_PANIC`). A panic that a Go `recover()` catches
/// (`core::go_recover`: an API request answers it) prints nothing, as in Go.
/// The writes drop their errors: `eprintln!` panics when stderr is a pipe
/// with no reader, and a panic inside the hook aborts the process, also for
/// a panic that a caller catches (`tests/tsgo_panic_hook.rs`).
fn install_panic_hook() {
    ts_goport::core::TEXT_IS_GO_PANIC.store(true, std::sync::atomic::Ordering::Relaxed);
    std::panic::set_hook(Box::new(|info| {
        if info.payload().is::<GoPanic>() {
            return;
        }
        let message = payload_message(info.payload());
        if message.starts_with(UNPORTED_PREFIX) || ts_goport::core::in_go_recover() {
            if std::env::var_os("GOPORT_TRACE").is_some() {
                let _ = writeln!(
                    std::io::stderr(),
                    "trace: {message}\n{}",
                    ts_goport::gostd::backtrace::text(&std::backtrace::Backtrace::force_capture())
                );
            }
            return;
        }
        let location = info
            .location()
            .map(|l| format!(" at {}:{}", go_site_file(l.file()), l.line()))
            .unwrap_or_default();
        // The output so far comes first, also in one file with stderr.
        ts_goport::execute::tsc::stdio::flush_cli_stdout_at_exit();
        let _ = writeln!(std::io::stderr(), "tsgo: panic{location}: {message}");
        if std::env::var_os("GOPORT_TRACE").is_some() {
            let _ = writeln!(
                std::io::stderr(),
                "{}",
                ts_goport::gostd::backtrace::text(&std::backtrace::Backtrace::force_capture())
            );
        }
    }));
}

fn payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        String::new()
    }
}

/// Counts a caught panic. Unported panics already counted themselves; any
/// other panic is counted as `panic`.
fn note_panic(payload: &(dyn Any + Send)) {
    if !payload_message(payload).starts_with(UNPORTED_PREFIX) {
        record_unported("panic");
    }
}
