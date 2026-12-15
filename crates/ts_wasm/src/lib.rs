//! The wasm build of ts-rust: `tsc` (`ts_goport`) over a file system that the
//! JavaScript host provides (`host`). `npm/wasm` is the package that loads
//! it, and `scripts/wasm/build.sh` builds it for `wasm32-wasip1`.
//!
//! The host writes a request to the input buffer (`ts_input`), calls
//! `ts_run`, and reads the reply at `ts_output` (`ts_output_len` bytes).
//! One instance runs one request, because the port keeps one program per
//! process (`core::set_prog`). The host makes a new instance for each.
//!
//! The request is NUL-separated UTF-8 fields: the current directory, the
//! flags (a decimal number of `FLAG_*` bits), then the tsc arguments. tsc
//! writes its usual output to stdout (WASI fd 1). With
//! `FLAG_DIAGNOSTICS_JSON`, the diagnostics are not printed: the reply is
//! a JSON array of them (the API's `DiagnosticResponse`, with UTF-16
//! positions). Otherwise the reply is empty. `ts_run` returns the exit
//! status. A Go panic prints its message to stderr and exits through WASI
//! `proc_exit` with 2. Any other panic is a trap with no message in the
//! module that npm/wasm ships (`panic=immediate-abort`, which makes the
//! module much smaller). After a trap the host calls `ts_trapped`, which
//! writes the output so far, and gives the exit status 70. In other builds
//! such a panic prints its message and exits with 70.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ts_goport::api::proto::new_diagnostic_response;
use ts_goport::execute::execute_tsc::{GoTsc, TscCompilationHooks, command_line};
use ts_goport::execute::tsc::{DiagnosticReporter, System, new_os_system};
use ts_goport::frontend::json::json_marshal;
use ts_goport::frontend::tspath::normalize_path;
use ts_goport::frontend::vfs::{Fs, OsOverride, install_os_override};
use ts_goport::gostd::context;
use ts_goport::scanner_util::go_string_from_utf8;

pub mod host;

#[cfg(not(test))]
#[global_allocator]
static GLOBAL: ts_goport::alloc::Alloc = ts_goport::alloc::Alloc;

/// Report the diagnostics as JSON in the reply, not as text on stdout.
pub const FLAG_DIAGNOSTICS_JSON: u32 = 1;
/// The host file system ignores case (as on macOS and Windows).
pub const FLAG_CASE_INSENSITIVE: u32 = 2;

/// The tsc hooks of the wasm build: Go's (`GoTsc`), with the diagnostics
/// kept as JSON when the request asks for it.
struct WasmTsc {
    /// The JSON of each diagnostic, when the request asks for JSON.
    diagnostics: Option<Rc<RefCell<Vec<String>>>>,
}

impl TscCompilationHooks for WasmTsc {
    fn write_file(&self) -> Option<ts_goport::emitter::program_emit::WriteFile> {
        GoTsc.write_file()
    }

    fn diagnostic_reporter(&self, reporter: DiagnosticReporter) -> DiagnosticReporter {
        let Some(diagnostics) = &self.diagnostics else {
            return reporter;
        };
        let diagnostics = diagnostics.clone();
        Rc::new(move |diagnostic| {
            if let Ok(json) = json_marshal(&new_diagnostic_response(diagnostic), &[]) {
                diagnostics.borrow_mut().push(json);
            }
        })
    }
}

/// True when `args` is a `tsc -b` command line, by the test of
/// `execute_tsc::command_line`. Build mode reports through its own
/// reporters, which `diagnostic_reporter` does not reach.
fn is_build(args: &[String]) -> bool {
    args.first().is_some_and(|arg| {
        matches!(
            arg.to_lowercase().as_str(),
            "-b" | "--b" | "-build" | "--build"
        )
    })
}

/// Runs one request (see the crate comment) and returns the exit status and
/// the reply.
#[must_use]
pub fn run(request: &str) -> (i32, String) {
    let mut fields = request.split('\0');
    let cwd = normalize_path(fields.next().filter(|cwd| !cwd.is_empty()).unwrap_or("/"));
    let flags: u32 = fields
        .next()
        .and_then(|flags| flags.parse().ok())
        .unwrap_or(0);
    let args: Vec<String> = fields
        .map(|arg| go_string_from_utf8(arg.to_string()))
        .collect();
    // ts_goport ends a run that asks for watch mode or `--pprofDir` on
    // wasm (`execute_tsc` `wasm_unsupported`).
    if flags & FLAG_DIAGNOSTICS_JSON != 0 && is_build(&args) {
        eprintln!("error: diagnostics as JSON are not supported with --build");
        return (1, String::new());
    }

    let _ = host::CASE_SENSITIVE.set(flags & FLAG_CASE_INSENSITIVE == 0);
    install_os_override(OsOverride {
        fs: Arc::new(|| Rc::new(host::HostFs::new()) as Rc<dyn Fs>),
        current_directory: cwd,
    });
    ts_goport::execute::tsc::stdio::init();
    let sys: Rc<dyn System> = match new_os_system() {
        Ok(sys) => Rc::new(sys),
        Err(status) => return (status.code(), String::new()),
    };

    let diagnostics = (flags & FLAG_DIAGNOSTICS_JSON != 0).then(Rc::default);
    let hooks = WasmTsc {
        diagnostics: diagnostics.clone(),
    };
    let status = command_line(&context::background(), sys.clone(), &args, &hooks)
        .status
        .code();
    let _ = sys.writer().borrow_mut().flush();
    let reply = diagnostics.map_or_else(String::new, |diagnostics| {
        format!("[{}]", diagnostics.take().join(","))
    });
    (status, reply)
}

#[cfg(target_family = "wasm")]
mod exports {
    //! The wasm ABI. These functions are the module's exports.

    use std::cell::RefCell;
    use std::io::Write;

    use ts_goport::execute::tsc::EXIT_UNPORTED;
    #[cfg(not(panic = "immediate-abort"))]
    use ts_goport::prelude::record_unported;
    use ts_goport::prelude::{
        END_RUN, EXIT_GO_PANIC, nil_is_zero, print_go_panic, unported_report,
    };

    thread_local! {
        static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    /// Makes the input buffer `len` bytes long and returns its address. The
    /// host writes the request there.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn ts_input(len: usize) -> *mut u8 {
        INPUT.with(|input| {
            let mut input = input.borrow_mut();
            input.clear();
            input.resize(len, 0);
            input.as_mut_ptr()
        })
    }

    /// Runs the request in the input buffer and returns the exit status.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn ts_run() -> i32 {
        end_on_panic();
        let request = INPUT.with(|input| std::mem::take(&mut *input.borrow_mut()));
        let (mut status, reply) = super::run(&String::from_utf8_lossy(&request));
        if !nil_is_zero() {
            eprintln!("tsgo: the stack was full, so the output can be wrong");
            status = EXIT_UNPORTED;
        }
        OUTPUT.with(|output| *output.borrow_mut() = reply.into_bytes());
        status
    }

    /// The address of the reply of the last `ts_run`.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn ts_output() -> *const u8 {
        OUTPUT.with(|output| output.borrow().as_ptr())
    }

    /// The length of the reply of the last `ts_run`.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn ts_output_len() -> usize {
        OUTPUT.with(|output| output.borrow().len())
    }

    /// After a trap in `ts_run`: writes the output that tsc holds back and
    /// the names of unported code that the run hit.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "C" fn ts_trapped() {
        flush_stdout();
        report_unported();
    }

    fn flush_stdout() {
        ts_goport::execute::tsc::stdio::flush_cli_stdout_at_exit();
        let _ = std::io::stdout().flush();
    }

    /// Prints the names of unported code that the run hit. True when there
    /// is one.
    fn report_unported() -> bool {
        let unported = unported_report();
        for (name, count) in &unported {
            eprintln!("unported: {name} {count}");
        }
        !unported.is_empty()
    }

    /// wasm cannot unwind, so a panic cannot be caught as `tsgo` catches
    /// it (`bin/tsgo.rs` `install_panic_hook` and `finish`). These end the
    /// run at the panic, with the text and the exit status of `tsgo`: 2 for
    /// a Go panic, 70 for any other or for unported code.
    fn end_on_panic() {
        let _ = END_RUN.set(|panic| {
            flush_stdout();
            print_go_panic(panic);
            std::process::exit(if report_unported() {
                EXIT_UNPORTED
            } else {
                EXIT_GO_PANIC
            });
        });
        // `immediate-abort` runs no hook: `ts_trapped` ends the run.
        #[cfg(not(panic = "immediate-abort"))]
        std::panic::set_hook(Box::new(|info| {
            flush_stdout();
            let message = info.payload_as_str().unwrap_or_default();
            // `tsgo` counts unported code quietly.
            if !message.starts_with("unported Go code") {
                let location = info
                    .location()
                    .map(|l| format!(" at {}:{}", l.file(), l.line()))
                    .unwrap_or_default();
                eprintln!("tsgo: panic{location}: {message}");
                record_unported("panic");
            }
            report_unported();
            std::process::exit(EXIT_UNPORTED);
        }));
    }
}

// Native only: a process runs one request, and the wasm test binary makes
// its one request in `wasm_tests`.
#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    /// One run over the test host: the reply has the diagnostics as JSON,
    /// and the emit writes to the host. A process runs one request, so this
    /// is the crate's only test of `run`.
    #[test]
    fn run_checks_and_emits_through_the_host() {
        host::test_host::set_files([
            (
                "/p/tsconfig.json".to_string(),
                r#"{"compilerOptions":{"outDir":"out","types":[]},"files":["a.ts"]}"#.to_string(),
            ),
            (
                "/p/a.ts".to_string(),
                "export const n: number = 'one';\n".to_string(),
            ),
        ]);
        let (status, reply) = run(&format!("/p\0{FLAG_DIAGNOSTICS_JSON}\0-p\0."));
        assert_eq!(status, 2);
        assert!(
            reply.starts_with(r#"[{"fileName":"/p/a.ts","pos":13,"end":14,"#),
            "{reply}"
        );
        assert!(reply.contains(r#""code":2322"#), "{reply}");
        assert_eq!(
            host::test_host::file("/p/out/a.js").as_deref(),
            Some("export const n = 'one';\n")
        );
    }
}

// wasm only: `release_checker` is not in a native build, where each checker
// lives on its own thread. An embedder that runs the checkers one after
// another on wasm (tsgolint-rust, PR #82) drops each one when it is done.
// CI runs these tests in Node (`scripts/wasm/test-runner.mjs`).
#[cfg(all(test, target_family = "wasm"))]
mod wasm_tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The bytes that the test binary holds: allocated and not yet freed.
    static LIVE: AtomicUsize = AtomicUsize::new(0);

    /// `System`, counting in `LIVE`.
    struct Counting;

    // SAFETY: each call goes to `System` with the caller's arguments.
    #[allow(unsafe_code)]
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller keeps the `GlobalAlloc::alloc` contract.
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                LIVE.fetch_add(layout.size(), Ordering::Relaxed);
            }
            ptr
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            // SAFETY: the caller keeps the `GlobalAlloc::dealloc` contract.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    /// A release frees the checker's tables at once. A second release, and
    /// a release of a checker that the pool does not have, change nothing.
    #[test]
    fn release_checker_frees_the_checker() {
        host::test_host::set_files([
            (
                "/p/tsconfig.json".to_string(),
                r#"{"compilerOptions":{"noEmit":true,"types":[]},"files":["a.ts"]}"#.to_string(),
            ),
            (
                "/p/a.ts".to_string(),
                "export const n: number = 1;\n".to_string(),
            ),
        ]);
        // No flags: diagnostics as text, on a case-sensitive host.
        assert_eq!(run("/p\0\0-p\0."), (0, String::new()));
        let held = LIVE.load(Ordering::Relaxed);
        ts_goport::program::release_checker(0);
        let released = LIVE.load(Ordering::Relaxed);
        let freed = held - released;
        // About 1.2 MB of 49 MB here; 0 when the checker is not dropped.
        assert!(freed > 256 << 10, "the release freed {freed} bytes");
        ts_goport::program::release_checker(0);
        ts_goport::program::release_checker(usize::MAX);
        assert_eq!(LIVE.load(Ordering::Relaxed), released);
    }
}
