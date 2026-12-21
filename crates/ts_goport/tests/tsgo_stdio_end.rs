//! How the long-running modes of tsgo end on SIGINT, SIGTERM and the end of
//! stdin, as Go's tsgo ends them (cmd/tsc/main.go `runWithSignals`: the
//! first signal cancels the context of the run, and the process then ends by
//! that signal).
//!
//! - `-w`: the watch loop selects on `ctx.Done()` (Go
//!   execute/watchmanager/watchmanager.go:382), so a signal ends the run at
//!   once. The port waited on the cycle channel with a 50 ms timeout and
//!   ended up to 50 ms later.
//! - `--api` (ts#64085): the signal ends each read of a client message and
//!   closes the connection (`api/server.go` `Run`), so an idle server and a
//!   callback that waits end at once, and no answer goes out. A request
//!   that runs ends first. A panic of a callback on a worker goroutine ends
//!   the process with exit code 2.
//! - `--api --async`, the end of stdin: Go's `Run` (`ipc/conn_async.go:68-113`)
//!   reads every message on its own goroutine. The deferred
//!   `closePendingCalls` sets `terminal` (`ipc: connection closed`), and a
//!   later `Call` returns it and writes nothing (`:262-267`). The port runs
//!   the requests one at a time, so it holds a request that waits in a
//!   callback while a nested request runs, or that waits behind a running
//!   request. Go's goroutine went on at once, so the port runs each of its
//!   callbacks at its Go time (`ipc/conn_async.rs`, "the Go clock").
//!
//! `TSGO_STDIO_END_BIN` runs the tests on another tsgo, such as Go's.
//!
//! `--lsp` is not here. Go's `Run` (lsp/server.go:895) does not wait for
//! the work that Go runs on goroutines (the async part of a request, an API
//! session), and the port waits for it: PORTING.md, "Not ported (plan
//! level)", "The end of a run".
//!
//! A request that the test holds open reads its tsconfig.json from a FIFO:
//! the read waits until the test writes the text, and the test's open for
//! writing returns once tsgo has opened the FIFO.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};

/// The longest wait for a step that ends in milliseconds when it works.
const LIMIT: Duration = Duration::from_secs(20);

/// The longest time from the event that ends a run to its exit, for a run
/// that ends at once. tsgo ends in milliseconds; the rest is room for a
/// loaded host.
const AT_ONCE: Duration = Duration::from_secs(2);

#[test]
fn watch_ends_soon_after_sigint_or_sigterm() {
    let dir = TempDir::new("watch");
    dir.write(
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"outDir":"out"},"include":["src"]}"#,
    );
    dir.write("src/a.ts", "export const a: number = 1;\n");
    let mut took = Vec::new();
    for signal in [Signal::INT, Signal::TERM].into_iter().cycle().take(7) {
        let mut tsgo = Tsgo::start(&["-w", "-p", "tsconfig.json"], &dir.0);
        tsgo.wait_stdout("Watching for file changes");
        let start = Instant::now();
        tsgo.signal(signal);
        let (status, exited) = tsgo
            .wait_exit(LIMIT)
            .expect("tsgo -w did not end after the signal");
        took.push(exited - start);
        assert_eq!(status.signal(), Some(signal.as_raw()), "{status:?}");
        assert_eq!(tsgo.stderr(), "", "{signal:?}");
    }
    took.sort();
    // From the signal to the first `try_wait` that sees the exit, the
    // median on zbook is 1 to 4 ms (Go: about 5 ms). The old wait with a
    // 50 ms timeout gives 50 to 53 ms: its wait starts when tsgo prints the
    // line above.
    assert!(
        took[3] < Duration::from_millis(25),
        "median {:?}, all {took:?}",
        took[3]
    );
}

/// A server that waits ends at a signal, with stdin still open: with no
/// request (`idle`), and while a request waits for the answer of a callback.
#[test]
fn api_ends_at_a_signal() {
    let cases = [
        ("idle", Signal::TERM),
        ("idle", Signal::INT),
        ("readFile", Signal::TERM),
        ("fileExists", Signal::INT),
        ("getAccessibleEntries", Signal::INT),
        ("realpath", Signal::INT),
        ("removeFile", Signal::INT),
        ("writeFile", Signal::INT),
        ("resolveMod", Signal::INT),
    ];
    for (wait, signal) in cases {
        let what = format!("--api --async, {wait}, {signal:?}");
        let dir = project("signal");
        let callbacks = match wait {
            "idle" | "resolveMod" => &[][..],
            _ => &["--callbacks", wait][..],
        };
        let mut tsgo = api_async(&dir, callbacks);
        match wait {
            "idle" => {
                tsgo.send_json(r#"{"jsonrpc":"2.0","id":0,"method":"ping"}"#);
                tsgo.expect_answer(0, r#""result":"pong""#, &what);
            }
            "resolveMod" => {
                let resolver = tsgo.module_resolver();
                tsgo.send_json(&resolve_module_name(6, resolver, &dir.0));
            }
            "removeFile" | "writeFile" => {
                let orchestrator = tsgo.build_orchestrator(&dir.0);
                tsgo.send_json(&build(3, "build", orchestrator));
                if wait == "removeFile" {
                    tsgo.expect_answer(3, r#""result""#, &what);
                    tsgo.send_json(&build(4, "cleanBuild", orchestrator));
                }
            }
            _ => tsgo.send_json(&create_snapshot(1, &dir.0)),
        }
        if wait != "idle" {
            tsgo.wait_callback(wait);
        }
        tsgo.expect_end_at_signal(signal, &what);
    }
    for (wait, signal) in [("idle", Signal::TERM), ("readFile", Signal::INT)] {
        let what = format!("--api, {wait}, {signal:?}");
        let dir = project("signalsync");
        let cwd = dir.0.to_str().unwrap();
        let mut tsgo = Tsgo::start(&["--api", "--callbacks", "readFile", "--cwd", cwd], &dir.0);
        if wait == "idle" {
            tsgo.send(&msgpack_request("ping", ""));
            tsgo.wait_stdout("pong");
        } else {
            let params = format!(r#"{{"openProjects":["{}"]}}"#, dir.path("tsconfig.json"));
            tsgo.send(&msgpack_request("createSnapshot", &params));
            tsgo.wait_stdout("readFile");
        }
        tsgo.expect_end_at_signal(signal, &what);
    }
}

/// `--pipe`: a signal ends the wait for the client and the wait for its
/// messages, and the private directory of the socket is gone.
#[test]
fn api_pipe_ends_at_a_signal() {
    for connect in [false, true] {
        for mode in [&["--api"][..], &["--api", "--async"][..]] {
            let what = format!("{mode:?} --pipe, connect {connect}");
            let dir = project("pipe");
            let pipe = dir.0.join("pipe");
            let mut args = mode.to_vec();
            args.extend(["--pipe", pipe.to_str().unwrap()]);
            let mut tsgo = Tsgo::start(&args, &dir.0);
            let end = Instant::now() + LIMIT;
            while !pipe.join("socket").exists() {
                assert!(Instant::now() < end, "{what}: no socket");
                std::thread::sleep(Duration::from_millis(2));
            }
            // The server sets the mode of the socket before it accepts.
            tsgo.settle(&what);
            let client = connect.then(|| UnixStream::connect(pipe.join("socket")).unwrap());
            tsgo.expect_end_at_signal(Signal::TERM, &what);
            assert!(!pipe.exists(), "{what}: the directory is left");
            drop(client);
        }
    }
}

/// A signal during a request that reads a FIFO: the run ends after the
/// request, and a second signal ends it without the wait.
#[test]
fn api_waits_for_a_request_at_a_signal() {
    for mode in [&["--api"][..], &["--api", "--async"][..]] {
        for second in [false, true] {
            let what = format!("{mode:?}, SIGTERM during a request, second signal {second}");
            let dir = TempDir::new("waits");
            dir.write("src/a.ts", "export const a: number = 1;\n");
            let config = dir.fifo("tsconfig.json");
            let mut tsgo = Tsgo::start(mode, &dir.0);
            if mode.len() == 1 {
                let params = format!(r#"{{"openProjects":["{}"]}}"#, config.display());
                tsgo.send(&msgpack_request("createSnapshot", &params));
            } else {
                tsgo.send_json(&create_snapshot(1, &dir.0));
            }
            // The request now waits in the read of the FIFO.
            let mut writer = open_fifo_writer(&config);
            tsgo.signal(Signal::TERM);
            tsgo.expect_alive(&what);
            if second {
                tsgo.expect_end_at_signal(Signal::TERM, &what);
                continue;
            }
            let start = Instant::now();
            writer.write_all(FIFO_TEXT).unwrap();
            drop(writer);
            tsgo.expect_signal_status(start, Signal::TERM, &what);
        }
    }
}

/// The first line of stderr after a panic of a callback on a worker.
const REPANICKED_CANCELED: &str = "panic: context canceled [recovered, repanicked]\n";

/// How long a tsgo that waits for a client message must stay alive.
const ALIVE: Duration = Duration::from_millis(300);

/// How long a test waits before a signal that must come while tsgo waits
/// (`Tsgo::settle`).
const SETTLE: Duration = Duration::from_millis(150);

/// A callback that a worker goroutine makes (directoryExists, or readFile
/// of a source file) panics at the signal, and the process ends with
/// exit code 2 at once.
#[test]
fn api_async_worker_callback_ends_the_process_at_the_signal() {
    for kind in ["directoryExists", "readFile"] {
        let what = format!("--api --async, a worker's {kind} waits, SIGINT");
        let dir = project("cbworker");
        let mut tsgo = api_async(&dir, &["--callbacks", kind]);
        tsgo.send_json(&create_snapshot(1, &dir.0));
        let call = tsgo.wait_callback(kind);
        if kind == "readFile" {
            // The first readFile (tsconfig.json) is the handler's own.
            tsgo.reply(&call);
            tsgo.wait_callback_number(kind, 2);
        }
        tsgo.settle(&what);
        let start = Instant::now();
        tsgo.signal(Signal::INT);
        tsgo.expect_end_with_stderr(start, &what, 2, REPANICKED_CANCELED);
    }
}

/// The text of a FIFO tsconfig.json.
const FIFO_TEXT: &[u8] = br#"{"compilerOptions":{"strict":true},"include":["src"]}"#;

/// A frame whose JSON is cut: Go's read fails (`jsontext: unexpected EOF`).
const BAD_FRAME: &[u8] = b"Content-Length: 22\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":";

/// How the read loop ends in the held-request tests: EOF or a read error.
fn end_read_loop(tsgo: &mut Tsgo, end: &str) {
    match end {
        "eof" => tsgo.close_stdin(),
        _ => tsgo.send(BAD_FRAME),
    }
}

/// Starts a held request: a project with a second project p2 whose
/// tsconfig.json is a FIFO, a build orchestrator, module resolver 1, a
/// build (id 7) and a cleanBuild (id 8) that waits for its removeFile of
/// a.js, then createSnapshot of p2 (id 3), which runs nested in that wait
/// and reads the FIFO. Returns tsgo, the project, the removeFile id and the
/// FIFO.
fn held_clean_build(prefix: &str, what: &str) -> (Tsgo, TempDir, String, std::fs::File) {
    let dir = project(prefix);
    dir.write("p2/src/c.ts", "export const c: number = 3;\n");
    let config = dir.fifo("p2/tsconfig.json");
    let mut tsgo = api_async(&dir, &["--callbacks", "removeFile"]);
    let orchestrator = tsgo.build_orchestrator(&dir.0);
    tsgo.module_resolver();
    tsgo.send_json(&build(7, "build", orchestrator));
    tsgo.expect_answer(7, r#""result""#, what);
    tsgo.send_json(&build(8, "cleanBuild", orchestrator));
    let call = tsgo.wait_callback("removeFile");
    tsgo.send_json(&create_snapshot(3, &dir.0.join("p2")));
    let writer = open_fifo_writer(&config);
    (tsgo, dir, call, writer)
}

/// Checks that cleanBuild (id 8) answered and sent a removeFile request
/// for both outputs.
fn expect_both_removed(tsgo: &Tsgo, dir: &TempDir, what: &str) {
    tsgo.expect_answer(8, r#""result""#, what);
    for file in ["a.js", "b.js"] {
        let request = format!(
            r#""method":"removeFile","params":"{}""#,
            dir.path(&format!("out/src/{file}"))
        );
        assert!(
            tsgo.messages().iter().any(|m| m.contains(&request)),
            "{what}: no removeFile of {file}: {:?}",
            tsgo.messages()
        );
    }
}

/// A held request gets the reply to its callback during the hold, then the
/// read loop ends. Go's request went on at the reply and wrote its next
/// callback before the end.
#[test]
fn api_async_held_request_after_its_reply() {
    let what = "--api --async, cleanBuild held, reply, EOF";
    let (mut tsgo, dir, call, mut writer) = held_clean_build("heldreply", what);
    tsgo.reply(&call);
    tsgo.expect_alive(what);
    tsgo.close_stdin();
    tsgo.expect_alive(what);
    let start = Instant::now();
    writer.write_all(FIFO_TEXT).unwrap();
    drop(writer);
    tsgo.expect_end(start, what, 0, "");
    expect_both_removed(&tsgo, &dir, what);
}

/// createSnapshot of a project whose tsconfig.json is a FIFO, then a
/// createSnapshot that calls back, in one write: the second waits behind
/// the first in the port. Go ran it at once, so its callback went out
/// before the end; after the end it fails with Go's error. The first one
/// calls back after the end.
#[test]
fn api_async_request_queued_behind_a_blocked_request() {
    let what = "--api --async, a request queued behind a FIFO request";
    let dir = project("queued");
    dir.write("p2/src/c.ts", "export const c: number = 3;\n");
    let config = dir.fifo("p2/tsconfig.json");
    let mut tsgo = api_async(&dir, &["--callbacks", "getAccessibleEntries"]);
    let mut both = frame(&create_snapshot(3, &dir.0.join("p2")));
    both.extend(frame(&create_snapshot(1, &dir.0)));
    tsgo.send(&both);
    let mut writer = open_fifo_writer(&config);
    tsgo.expect_alive(what);
    tsgo.close_stdin();
    tsgo.expect_alive(what);
    let start = Instant::now();
    writer.write_all(FIFO_TEXT).unwrap();
    drop(writer);
    tsgo.expect_end(start, what, 0, "");
    for id in [1, 3] {
        let answer = tsgo.expect_answer(id, PANIC_CLOSED, what);
        assert!(!answer.contains(r"closed\ncontext"), "{what}: {answer}");
    }
    let root = format!(
        r#""method":"getAccessibleEntries","params":"{}""#,
        dir.0.display()
    );
    let calls: Vec<String> = tsgo
        .messages()
        .into_iter()
        .filter(|m| m.contains(r#""method":"getAccessibleEntries""#))
        .collect();
    assert!(
        calls.len() == 1 && calls[0].contains(&root),
        "{what}: {:?}",
        tsgo.messages()
    );
}

/// The start of an answer whose callback found the read loop ended.
const PANIC_CLOSED: &str = r#""message":"panic: ipc: connection closed\n"#;

/// A request whose callback waits gets its reply while a nested request
/// reads a FIFO, then stdin ends, and the nested request calls back after
/// the end. Go's `Run` gave the reply to the request when it read it, so
/// the request went on before the end: it writes its next callback request
/// (getAccessibleEntries of src) and gets Go's error.
#[test]
fn api_async_held_request_keeps_its_reply_at_the_end() {
    let what = "--api --async, a held request gets its reply, EOF";
    let dir = project("heldkeep");
    dir.write("p2/src/c.ts", "export const c: number = 3;\n");
    let config = dir.fifo("p2/tsconfig.json");
    let mut tsgo = api_async(&dir, &["--callbacks", "getAccessibleEntries"]);
    tsgo.send_json(&create_snapshot(1, &dir.0));
    let call = tsgo.wait_callback("getAccessibleEntries");
    tsgo.send_json(&create_snapshot(3, &dir.0.join("p2")));
    let mut writer = open_fifo_writer(&config);
    tsgo.reply(&call);
    tsgo.expect_alive(what);
    tsgo.close_stdin();
    tsgo.expect_alive(what);
    let start = Instant::now();
    writer.write_all(FIFO_TEXT).unwrap();
    drop(writer);
    tsgo.expect_end(start, what, 0, "");
    let src = format!(
        r#""method":"getAccessibleEntries","params":"{}""#,
        dir.path("src")
    );
    assert!(
        tsgo.messages().iter().any(|m| m.contains(&src)),
        "{what}: no getAccessibleEntries of src: {:?}",
        tsgo.messages()
    );
    tsgo.expect_answer(1, PANIC_CLOSED, what);
    tsgo.expect_answer(3, PANIC_CLOSED, what);
}

/// The answer of resolveModuleName (id 6) when its callback request went
/// out before the end of the read loop and the end was EOF or a read
/// error with no signal: Go's `closePendingCalls` closed its channel
/// before `cancelHandlers` cancelled the request's context, so the error
/// is `ipc: connection closed` (with the read error), not
/// `context canceled`. Checks 1 resolveMod request too.
fn expect_resolver_closed(tsgo: &Tsgo, end: &str, what: &str) {
    let failed = r#""message":"resolveModuleName callback failed: ipc: connection closed"#;
    let answer = tsgo.expect_answer(6, failed, what);
    let rest = if end == "bad" {
        r"\njsontext: "
    } else {
        r#"""#
    };
    assert!(
        answer.contains(&format!("{failed}{rest}")),
        "{what}: {answer}"
    );
    assert_eq!(
        tsgo.callbacks("resolveMod"),
        1,
        "{what}: {:?}",
        tsgo.messages()
    );
}

/// resolveModuleName sent with a request that reads a FIFO, in one write,
/// then EOF with no signal: the port runs it after that request. Go ran it
/// at once, so its callback request went out before the end.
#[test]
fn api_async_resolver_queued_behind_a_blocked_request() {
    let what = "--api --async, resolveModuleName queued behind a FIFO request, EOF";
    let dir = project("queuedresolve");
    dir.write("p2/src/c.ts", "export const c: number = 3;\n");
    let config = dir.fifo("p2/tsconfig.json");
    let mut tsgo = api_async(&dir, &[]);
    let resolver = tsgo.module_resolver();
    let mut both = frame(&create_snapshot(3, &dir.0.join("p2")));
    both.extend(frame(&resolve_module_name(6, resolver, &dir.0)));
    tsgo.send(&both);
    let mut writer = open_fifo_writer(&config);
    tsgo.expect_alive(what);
    tsgo.close_stdin();
    tsgo.expect_alive(what);
    let start = Instant::now();
    writer.write_all(FIFO_TEXT).unwrap();
    drop(writer);
    tsgo.expect_end(start, what, 0, "");
    tsgo.expect_answer(3, r#""result""#, what);
    expect_resolver_closed(&tsgo, "eof", what);
}

/// resolveModuleName read while a held request waits (during the hold),
/// then EOF or a read error with no signal: the port runs it after the
/// nested request, with the time that it waited as its lag (Go clock). Go
/// ran it at once, so its callback request went out before the end.
#[test]
fn api_async_resolver_read_during_a_hold() {
    for end in ["eof", "bad"] {
        let what = format!("--api --async, cleanBuild held, resolveModuleName read, {end}");
        let (mut tsgo, dir, _call, mut writer) = held_clean_build("holdresolve", &what);
        tsgo.send_json(&resolve_module_name(6, 1, &dir.0));
        tsgo.expect_alive(&what);
        end_read_loop(&mut tsgo, end);
        tsgo.expect_alive(&what);
        let start = Instant::now();
        writer.write_all(FIFO_TEXT).unwrap();
        drop(writer);
        if end == "bad" {
            tsgo.expect_end_with_stderr(start, &what, 1, "jsontext: unexpected EOF");
        } else {
            tsgo.expect_end(start, &what, 0, "");
        }
        tsgo.expect_answer(8, r#""result""#, &what);
        expect_resolver_closed(&tsgo, end, &what);
    }
}

/// resolveModuleName calls back with the request's context (Go
/// `handlerCtx`). EOF while the callback waits, with no signal: Go's
/// `closePendingCalls` closes its channel before `cancelHandlers`, so the
/// callback fails with `ipc: connection closed` alone.
#[test]
fn api_async_resolver_end_of_stdin_before_a_signal() {
    let what = "--api --async, resolveModuleName waits, EOF";
    let dir = project("resolveeof");
    let mut tsgo = api_async(&dir, &[]);
    let resolver = tsgo.module_resolver();
    tsgo.send_json(&resolve_module_name(6, resolver, &dir.0));
    tsgo.wait_callback("resolveMod");
    let start = Instant::now();
    tsgo.close_stdin();
    tsgo.expect_end(start, what, 0, "");
    tsgo.expect_answer(
        6,
        r#""message":"resolveModuleName callback failed: ipc: connection closed""#,
        what,
    );
}

/// A two-file project (src/a.ts imports src/b.ts) that emits to out/.
fn project(prefix: &str) -> TempDir {
    let dir = TempDir::new(prefix);
    dir.write(
        "tsconfig.json",
        r#"{"compilerOptions":{"strict":true,"outDir":"out"},"include":["src"]}"#,
    );
    dir.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a: number = b;\n",
    );
    dir.write("src/b.ts", "export const b: number = 1;\n");
    dir
}

/// Starts `tsgo --api --async` in `dir` with `args`.
fn api_async(dir: &TempDir, args: &[&str]) -> Tsgo {
    let cwd = dir.0.to_str().unwrap();
    let mut all = vec!["--api", "--async", "--cwd", cwd];
    all.extend_from_slice(args);
    Tsgo::start(&all, &dir.0)
}

fn create_snapshot(id: u32, dir: &Path) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"createSnapshot","params":{{"openProjects":["{}/tsconfig.json"]}}}}"#,
        dir.display()
    )
}

/// A build request (`build` or `cleanBuild`) of a build orchestrator.
fn build(id: u32, method: &str, orchestrator: u32) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{"buildOrchestratorID":{orchestrator}}}}}"#
    )
}

/// resolveModuleName of `./b` from src/, with the module resolver
/// `resolver`; it calls the client back with `resolveMod`.
fn resolve_module_name(id: u32, resolver: u32, dir: &Path) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"resolveModuleName","params":{{"resolver":{resolver},"moduleName":"./b","containingDirectory":"{}/src"}}}}"#,
        dir.display()
    )
}

/// One JSON-RPC message with its `Content-Length` header.
fn frame(body: &str) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// A tsgo child with piped stdio. Its stdout and stderr are read on
/// threads into buffers. Drop kills a tsgo that still runs.
struct Tsgo {
    child: Child,
    /// None after `close_stdin`.
    stdin: Option<ChildStdin>,
    stdout: Arc<Mutex<Vec<u8>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    status: Option<ExitStatus>,
    /// The threads that read stdout and stderr. They end at the end of the
    /// pipes.
    readers: Vec<JoinHandle<()>>,
}

impl Tsgo {
    fn start(args: &[&str], dir: &Path) -> Tsgo {
        let bin = std::env::var_os("TSGO_STDIO_END_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_tsgo").into());
        let mut child = Command::new(bin)
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let mut readers = Vec::new();
        {
            let mut out = child.stdout.take().unwrap();
            let stdout = stdout.clone();
            readers.push(std::thread::spawn(move || {
                let mut buf = vec![0; 65536];
                while let Ok(n) = out.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    stdout.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            }));
        }
        {
            let mut err = child.stderr.take().unwrap();
            let stderr = stderr.clone();
            readers.push(std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = err.read_to_end(&mut buf);
                stderr.lock().unwrap().extend_from_slice(&buf);
            }));
        }
        Tsgo {
            child,
            stdin: Some(stdin),
            stdout,
            stderr,
            status: None,
            readers,
        }
    }

    /// Checks that tsgo exits within `AT_ONCE` of `since` with `code` and
    /// `stderr`. `what` names the run in a failure.
    fn expect_end(&mut self, since: Instant, what: &str, code: i32, stderr: &str) {
        self.expect_exit(since, what, code);
        assert_eq!(self.stderr(), stderr, "{what}");
    }

    /// `expect_end` for a Go panic: stderr starts with `first` (the
    /// stacks differ).
    fn expect_end_with_stderr(&mut self, since: Instant, what: &str, code: i32, first: &str) {
        self.expect_exit(since, what, code);
        let stderr = self.stderr();
        assert!(stderr.starts_with(first), "{what}: stderr {stderr:?}");
    }

    fn expect_exit(&mut self, since: Instant, what: &str, code: i32) {
        let (status, exited) = self
            .wait_exit(LIMIT)
            .unwrap_or_else(|| panic!("{what}: tsgo did not end; stdout {:?}", self.messages()));
        assert!(
            exited - since < AT_ONCE,
            "{what}: tsgo took {:?} to end",
            exited - since
        );
        assert_eq!(
            status.code(),
            Some(code),
            "{what}: {status:?}, stderr {:?}",
            self.stderr()
        );
    }

    /// Sends `signal` to a tsgo that waits, and checks that it ends at once
    /// by that signal and writes nothing on stderr.
    fn expect_end_at_signal(&mut self, signal: Signal, what: &str) {
        self.settle(what);
        let start = Instant::now();
        self.signal(signal);
        self.expect_signal_status(start, signal, what);
        assert_eq!(self.stderr(), "", "{what}");
    }

    /// Checks that tsgo ends within `AT_ONCE` of `since` by `signal`, or
    /// with exit code 128 + N when tsgo started with the signal ignored
    /// (Go `osutil.ExitWithSignal`; a background job ignores SIGINT).
    fn expect_signal_status(&mut self, since: Instant, signal: Signal, what: &str) {
        let (status, exited) = self
            .wait_exit(LIMIT)
            .unwrap_or_else(|| panic!("{what}: tsgo did not end"));
        let took = exited - since;
        assert!(took < AT_ONCE, "{what}: tsgo took {took:?} to end");
        let number = signal.as_raw();
        assert!(
            status.signal() == Some(number) || status.code() == Some(128 + number),
            "{what}: {status:?}, stderr {:?}",
            self.stderr()
        );
    }

    /// Checks that tsgo still runs `ALIVE` from now.
    fn expect_alive(&mut self, what: &str) {
        self.expect_alive_for(ALIVE, what);
    }

    /// Waits `SETTLE` before a signal, and checks that tsgo still runs, so
    /// that also on a loaded host tsgo waits when the signal comes.
    fn settle(&mut self, what: &str) {
        self.expect_alive_for(SETTLE, what);
    }

    fn expect_alive_for(&mut self, limit: Duration, what: &str) {
        if let Some((status, _)) = self.wait_exit(limit) {
            panic!(
                "{what}: tsgo ended ({status:?}) before the next message; stderr {:?}",
                self.stderr()
            );
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Sends one JSON-RPC message (`--api --async`).
    fn send_json(&mut self, body: &str) {
        self.send(&frame(body));
    }

    /// The JSON-RPC messages on stdout so far.
    fn messages(&self) -> Vec<String> {
        let out = self.stdout.lock().unwrap().clone();
        let mut messages = Vec::new();
        let mut rest = &out[..];
        while let Some(end) = rest.windows(4).position(|w| w == b"\r\n\r\n") {
            let header = String::from_utf8_lossy(&rest[..end]);
            let length: usize = header
                .trim()
                .strip_prefix("Content-Length: ")
                .and_then(|length| length.parse().ok())
                .unwrap_or_else(|| panic!("no Content-Length in {header:?}"));
            let body = &rest[end + 4..];
            if body.len() < length {
                break;
            }
            messages.push(String::from_utf8_lossy(&body[..length]).into_owned());
            rest = &body[length..];
        }
        messages
    }

    /// Waits up to `limit` for a message that `pick` accepts.
    fn wait_message(&self, limit: Duration, pick: impl Fn(&str) -> bool) -> Option<String> {
        let end = Instant::now() + limit;
        loop {
            if let Some(found) = self.messages().into_iter().find(|m| pick(m)) {
                return Some(found);
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Waits `AT_ONCE` for the answer to request `id` and checks that it
    /// holds `text`.
    fn expect_answer(&self, id: u32, text: &str, what: &str) -> String {
        let prefix = format!(r#"{{"jsonrpc":"2.0","id":{id},"#);
        let answer = self
            .wait_message(AT_ONCE, |m| m.starts_with(&prefix))
            .unwrap_or_else(|| panic!("{what}: no answer to {id}: {:?}", self.messages()));
        assert!(
            answer.contains(text),
            "{what}: answer {id} has no {text:?}: {answer}"
        );
        answer
    }

    /// The callback requests of `method` so far.
    fn callbacks(&self, method: &str) -> usize {
        let text = format!(r#"","method":"{method}""#);
        self.messages().iter().filter(|m| m.contains(&text)).count()
    }

    /// Waits for the first callback request of `method` and returns its id.
    fn wait_callback(&self, method: &str) -> String {
        self.wait_callback_number(method, 1)
    }

    /// Waits for callback request `n` (from 1) of `method` and returns its
    /// id.
    fn wait_callback_number(&self, method: &str, n: usize) -> String {
        let text = format!(r#"","method":"{method}""#);
        let end = Instant::now() + LIMIT;
        loop {
            let calls: Vec<String> = self
                .messages()
                .into_iter()
                .filter(|m| m.contains(&text))
                .collect();
            if let Some(call) = calls.get(n - 1) {
                let id = call
                    .strip_prefix(r#"{"jsonrpc":"2.0","id":""#)
                    .and_then(|rest| rest.split('"').next())
                    .unwrap_or_else(|| panic!("no callback id in {call}"));
                return id.to_string();
            }
            assert!(
                Instant::now() < end,
                "no callback {n} of {method}: {:?}; stderr {:?}",
                self.messages(),
                self.stderr()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Answers the callback request `id` with `useOS` (the real file
    /// system). Go N' `decodeCallbackResponse` (api/callbackfs.go:132)
    /// panics on a response with no kind, such as null.
    fn reply(&mut self, id: &str) {
        self.send_json(&format!(
            r#"{{"jsonrpc":"2.0","id":"{id}","result":{{"kind":"useOS"}}}}"#
        ));
    }

    /// Makes build orchestrator 1 for the project in `dir`.
    fn build_orchestrator(&mut self, dir: &Path) -> u32 {
        self.send_json(&format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"createBuildOrchestrator","params":{{"rootNames":["{0}/tsconfig.json"],"cwd":"{0}"}}}}"#,
            dir.display()
        ));
        self.expect_answer(
            1,
            r#""result":{"buildOrchestratorID":1}"#,
            "createBuildOrchestrator",
        );
        1
    }

    /// Makes module resolver 1, which calls the client back with
    /// `resolveMod`.
    fn module_resolver(&mut self) -> u32 {
        self.send_json(
            r#"{"jsonrpc":"2.0","id":5,"method":"createModuleResolver","params":{"compilerOptions":{},"resolveModuleNameCallback":"resolveMod"}}"#,
        );
        self.expect_answer(5, r#""result":1"#, "createModuleResolver");
        1
    }

    fn signal(&self, signal: Signal) {
        let pid = Pid::from_raw(self.child.id().cast_signed()).unwrap();
        kill_process(pid, signal).unwrap();
    }

    fn wait_stdout(&self, text: &str) {
        let end = Instant::now() + LIMIT;
        loop {
            if String::from_utf8_lossy(&self.stdout.lock().unwrap()).contains(text) {
                return;
            }
            assert!(
                Instant::now() < end,
                "no {text:?} on stdout: {:?}; stderr: {:?}",
                String::from_utf8_lossy(&self.stdout.lock().unwrap()),
                self.stderr()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The exit status and the time when `try_wait` first saw the exit, or
    /// None when tsgo still runs after `limit`. On an exit it also waits
    /// for the reader threads, so stdout and stderr are whole.
    fn wait_exit(&mut self, limit: Duration) -> Option<(ExitStatus, Instant)> {
        let end = Instant::now() + limit;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let exited = Instant::now();
                self.status = Some(status);
                let end = exited + LIMIT;
                while !self.readers.iter().all(JoinHandle::is_finished) && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(1));
                }
                return Some((status, exited));
            }
            if Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
    }
}

impl Drop for Tsgo {
    fn drop(&mut self) {
        if self.status.is_none() {
            let _ = self.child.kill();
            let status = self.child.wait();
            if let Ok(status) = status
                && status.signal().is_none()
            {
                eprintln!("tsgo ended with {status:?}");
            }
        }
    }
}

/// A request of the msgpack API: `[1, method, params]` with both as bin.
fn msgpack_request(method: &str, params: &str) -> Vec<u8> {
    let mut out = vec![0x93, 0x01];
    for part in [method.as_bytes(), params.as_bytes()] {
        out.push(0xc5);
        out.extend_from_slice(&u16::try_from(part.len()).unwrap().to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}

/// Opens `fifo` for writing. The open returns once a reader has opened it.
fn open_fifo_writer(fifo: &Path) -> std::fs::File {
    let (tx, rx) = mpsc::channel();
    let path = fifo.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::OpenOptions::new().write(true).open(path));
    });
    rx.recv_timeout(LIMIT)
        .expect("tsgo did not open the FIFO")
        .unwrap()
}

static NEXT: AtomicU32 = AtomicU32::new(0);

fn unique(prefix: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("tsgo_stdio_end-{}-{prefix}{n}", std::process::id()))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> TempDir {
        let path = unique(prefix);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn path(&self, rel: &str) -> String {
        self.0.join(rel).display().to_string()
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn fifo(&self, rel: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mode = rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR;
        rustix::fs::mkfifoat(rustix::fs::CWD, &path, mode).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
