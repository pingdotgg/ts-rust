//! SIGINT and SIGTERM end each mode of tsgo as they end Go's tsc (ts#64085,
//! cmd/tsc/main.go `runWithSignals`): the run stops, it writes its profiles,
//! and the process ends by the signal. A second signal ends it at once.
//!
//! The tests of Go are in `cmd/tsc/sys_unix_test.go`. They run hooks inside the
//! test binary. These run the tsgo binary, and where a test needs a compiler
//! at work, `index.ts` is a FIFO: the read of it waits for the test.
//!
//! `TSGO_TEST_BIN` runs the tests on another tsgo, such as Go's.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal, kill_process};

/// The longest wait for a step that ends in milliseconds when it works.
const LIMIT: Duration = Duration::from_secs(20);

/// The time in which a run takes a signal. Nothing outside the run shows it.
const TAKEN: Duration = Duration::from_millis(200);

const WATCH: &str = "--watch --project tsconfig.json";

/// How a test knows that the run is where the signal must find it.
#[derive(Clone, Copy, PartialEq)]
enum Ready {
    /// The watch waits for changes.
    Watches,
    /// The compiler reads `index.ts`.
    Reads,
    /// The server answered `initialize`: of the language server, of the async
    /// API, and of the sync API.
    LspAnswered,
    ApiAnswered,
    SyncApiAnswered,
    /// The API waits for a client on its socket.
    Listens,
}

// Go: cmd/tsc/sys_unix_test.go:137 TestCommandLineTermination
#[test]
fn command_line_termination() {
    let cases = [
        ("watch", WATCH, Ready::Watches),
        (
            "buildWatch",
            "--build --watch tsconfig.json",
            Ready::Watches,
        ),
        ("watchIgnoredInterrupt", WATCH, Ready::Watches),
        ("lsp", "--lsp --stdio", Ready::LspAnswered),
        (
            "compileActive",
            "--project tsconfig.json --extendedDiagnostics",
            Ready::Reads,
        ),
        (
            "incrementalActive",
            "--project tsconfig.json --incremental --extendedDiagnostics",
            Ready::Reads,
        ),
        (
            "buildActive",
            "--build tsconfig.json --extendedDiagnostics",
            Ready::Reads,
        ),
        (
            "watchActive",
            "--watch --project tsconfig.json --extendedDiagnostics",
            Ready::Reads,
        ),
        (
            "buildWatchActive",
            "--build --watch tsconfig.json --extendedDiagnostics",
            Ready::Reads,
        ),
    ];
    std::thread::scope(|scope| {
        for (name, args, ready) in cases {
            for profiled in [false, true] {
                scope.spawn(move || check_ends_by_signals(name, args, ready, profiled));
            }
        }
    });
}

// Go: cmd/tsc/sys_unix_test.go:137 TestCommandLineTermination, the cases of
// the API
#[test]
fn api_termination() {
    let cases = [
        ("apiAsync", "--api --async", Ready::ApiAnswered),
        ("apiSync", "--api", Ready::SyncApiAnswered),
        (
            "apiWaitingForConnection",
            "--api --pipe api.sock",
            Ready::Listens,
        ),
    ];
    for (name, args, ready) in cases {
        check_ends_by_signals(name, args, ready, false);
    }
}

fn check_ends_by_signals(name: &str, args: &str, ready: Ready, profiled: bool) {
    for signal in [Signal::INT, Signal::TERM] {
        let what = format!("{name}, profiles: {profiled}, {signal:?}");
        let ignores = name == "watchIgnoredInterrupt";
        let mut run = Run::start(&what, args, ready, profiled, ignores);
        run.signal(signal);
        if ready == Ready::Reads {
            std::thread::sleep(TAKEN);
            run.let_read();
        }
        let status = run.wait_end();
        let output = run.output();
        assert!(!output.contains("Total time:"), "{what}: {output}");
        if ignores && signal == Signal::INT {
            assert_eq!(status.code(), Some(130), "{what}: {status:?} {output}");
        } else {
            let by = status.signal();
            assert_eq!(by, Some(signal.as_raw()), "{what}: {status:?} {output}");
        }
        let expected = if profiled { 2 } else { 0 };
        assert_eq!(run.profiles(), expected, "{what}: profiles");
    }
}

// Go: cmd/tsc/sys_unix_test.go:290 TestTerminationCleanup
// PORT: the profiles show that the run did its cleanup.
#[test]
fn termination_cleanup() {
    let run = |what, ignores| {
        let args = "--project tsconfig.json";
        Run::start(what, args, Ready::Reads, true, ignores)
    };

    let mut cleanup = run("cleanup", false);
    cleanup.signal(Signal::INT);
    std::thread::sleep(TAKEN);
    cleanup.let_read();
    assert_eq!(cleanup.wait_end().signal(), Some(Signal::INT.as_raw()));
    assert_eq!(cleanup.profiles(), 2, "cleanup");

    let mut second = run("secondSignal", false);
    second.signal(Signal::INT);
    std::thread::sleep(TAKEN);
    second.signal(Signal::TERM);
    assert_eq!(second.wait_end().signal(), Some(Signal::TERM.as_raw()));
    assert_eq!(second.profiles(), 0, "secondSignal");

    let mut second = run("secondIgnoredInterrupt", true);
    second.signal(Signal::INT);
    std::thread::sleep(TAKEN);
    second.signal(Signal::INT);
    assert_eq!(second.wait_end().code(), Some(130));
    assert_eq!(second.profiles(), 0, "secondIgnoredInterrupt");

    // 2: the project has no lib.
    let mut normal = run("normal", false);
    normal.let_read();
    assert_eq!(normal.wait_end().code(), Some(2));
    assert_eq!(normal.profiles(), 2, "normal");
}

/// A tsgo in a project of its own. Drop ends a tsgo that still runs.
struct Run {
    what: String,
    dir: PathBuf,
    child: Child,
    /// The writer of `index.ts`, with `Ready::Reads`.
    index: Option<std::fs::File>,
}

static NEXT: AtomicU32 = AtomicU32::new(0);

const INDEX: &str = "export const value = 1;\n";

impl Run {
    /// Starts tsgo with `args` and waits until it is `ready`. With `ignores`
    /// it starts with SIGINT ignored.
    fn start(what: &str, args: &str, ready: Ready, profiled: bool, ignores: bool) -> Run {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tsgo_term-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = r#"{"compilerOptions":{"pretty":false,"noLib":true,"noCheck":true},"files":["index.ts"]}"#;
        std::fs::write(dir.join("tsconfig.json"), config).unwrap();
        let index = dir.join("index.ts");
        if ready == Ready::Reads {
            let mode = Mode::RUSR | Mode::WUSR;
            rustix::fs::mkfifoat(rustix::fs::CWD, &index, mode).unwrap();
        } else {
            std::fs::write(&index, INDEX).unwrap();
        }
        let bin = std::env::var_os("TSGO_TEST_BIN");
        let bin = bin.unwrap_or_else(|| env!("CARGO_BIN_EXE_tsgo").into());
        let mut command = if ignores {
            let mut command = Command::new("sh");
            command
                .args(["-c", "trap '' INT; exec \"$0\" \"$@\""])
                .arg(bin);
            command
        } else {
            Command::new(bin)
        };
        command.args(args.split(' '));
        if profiled {
            command.arg("--pprofDir").arg(dir.join("profiles"));
        }
        let output = std::fs::File::create(dir.join("output")).unwrap();
        let child = command
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap();
        let what = what.to_string();
        let mut run = Run {
            what,
            dir,
            child,
            index: None,
        };
        run.wait_ready(ready);
        run
    }

    fn wait_ready(&mut self, ready: Ready) {
        let send = |child: &mut Child, message: &[u8]| {
            child.stdin.as_mut().unwrap().write_all(message).unwrap();
        };
        let send_json = |child: &mut Child, params: &str| {
            let message =
                format!(r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{params}}}"#);
            let header = format!("Content-Length: {}\r\n\r\n", message.len());
            send(child, (header + &message).as_bytes());
        };
        match ready {
            Ready::Watches => self.wait_output("Watching for file changes."),
            Ready::Reads => {
                // This open fails while the FIFO has no reader.
                let index = self.dir.join("index.ts");
                let flags = OFlags::WRONLY | OFlags::NONBLOCK;
                let mut writer = None;
                self.wait_for("reader of index.ts", || {
                    writer = rustix::fs::open(&index, flags, Mode::empty()).ok();
                    writer.is_some()
                });
                self.index = writer.map(std::fs::File::from);
            }
            Ready::LspAnswered => {
                let params = r#"{"processId":null,"rootUri":null,"capabilities":{}}"#;
                send_json(&mut self.child, params);
                self.wait_output("\"capabilities\"");
            }
            Ready::ApiAnswered => {
                send_json(&mut self.child, "{}");
                self.wait_output("\"currentDirectory\"");
            }
            Ready::SyncApiAnswered => {
                // MessagePack: [1, "initialize", "{}"].
                send(&mut self.child, b"\x93\x01\xc4\x0ainitialize\xc4\x02{}");
                self.wait_output("\"currentDirectory\"");
            }
            Ready::Listens => {
                let socket = self.dir.join("api.sock/socket");
                self.wait_for("socket", || socket.exists());
            }
        }
    }

    fn wait_output(&self, text: &str) {
        self.wait_for(text, || self.output().contains(text));
    }

    fn wait_for(&self, what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + LIMIT;
        while !done() {
            assert!(
                Instant::now() < end,
                "{}: no {what} in {}",
                self.what,
                self.output()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Gives the reader of `index.ts` its text. A watch reads the file again,
    /// so a file with this text takes the place of the FIFO first.
    fn let_read(&mut self) {
        let file = self.dir.join("file");
        std::fs::write(&file, INDEX).unwrap();
        std::fs::rename(file, self.dir.join("index.ts")).unwrap();
        let mut index = self.index.take().expect("a FIFO");
        index.write_all(INDEX.as_bytes()).unwrap();
    }

    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.child), signal).unwrap();
    }

    fn wait_end(&mut self) -> ExitStatus {
        let end = Instant::now() + LIMIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < end, "{}: tsgo did not end", self.what);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn output(&self) -> String {
        let output = std::fs::read(self.dir.join("output")).unwrap();
        String::from_utf8_lossy(&output).into_owned()
    }

    /// The number of profiles that the run finished. It makes the files at its
    /// start, and one that it did not finish does not unpack.
    fn profiles(&self) -> usize {
        let Ok(files) = std::fs::read_dir(self.dir.join("profiles")) else {
            return 0;
        };
        let is_whole = |path: PathBuf| {
            let name = path.to_string_lossy();
            assert!(name.ends_with(".pb.gz"), "{name}");
            let file = std::fs::File::open(&path).unwrap();
            let mut data = Vec::new();
            let size = flate2::read::GzDecoder::new(file).read_to_end(&mut data);
            size.is_ok_and(|size| size > 0)
        };
        files
            .filter(|file| is_whole(file.as_ref().unwrap().path()))
            .count()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
