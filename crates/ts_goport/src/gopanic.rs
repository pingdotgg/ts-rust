//! Go panics and unported-code hits: `GoPanic`, `go_panic`, `unported!`
//! and the unported registry. They live in `goport_util` as the module
//! `core`, so util files keep their `crate::core::` paths and
//! `$crate::core::record_unported` resolves. `ts_goport`'s `core.rs`
//! re-exports them.

/// Unported hits of every thread, by Go name.
static UNPORTED_NAMES: std::sync::Mutex<goport_cell::sorted_map::SortedMap<&'static str, u64>> =
    std::sync::Mutex::new(goport_cell::sorted_map::SortedMap::new());

/// Records one hit of unported Go code. The runner reports every name.
/// A run with any hit is not a match.
pub fn record_unported(go_name: &'static str) {
    let mut names = UNPORTED_NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *names.or_default(go_name) += 1;
}

/// All unported names hit so far on any thread, with hit counts.
#[must_use]
pub fn unported_report() -> Vec<(&'static str, u64)> {
    let names = UNPORTED_NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    names.iter().map(|(k, v)| (*k, *v)).collect()
}

/// Marks unported Go code. It records the hit, then panics so the gap is
/// loud. Use only where a port is missing, never as a fallback.
#[macro_export]
macro_rules! unported {
    ($go_name:expr) => {{
        $crate::core::record_unported($go_name);
        ::std::panic!("unported Go code: {}", $go_name)
    }};
}

/// `panic!` in the crates of the port: Go `panic(text)`, for a state that Go
/// does not expect either. In `tsgo` it is a `go_panic` (`TEXT_IS_GO_PANIC`),
/// so the run ends as Go's: `panic: <text>` and `EXIT_GO_PANIC`. Elsewhere the
/// payload is that of `std::panic!`. A check that Go does not have is
/// `std::panic!` or `assert!`: `EXIT_UNPORTED`.
// SIZE: the wasm module has no text of a panic.
#[macro_export]
macro_rules! panic {
    ($($text:tt)*) => {{
        #[cfg(not(target_family = "wasm"))]
        $crate::core::go_text_panic(format_args!($($text)*));
        #[cfg(target_family = "wasm")]
        ::std::panic!($($text)*)
    }};
}

/// Set by `tsgo` (`install_panic_hook`): a `panic!` of the port is a
/// `go_panic`. The tests read its text (`#[should_panic(expected)]`).
pub static TEXT_IS_GO_PANIC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The `panic!` of the port.
#[cold]
#[inline(never)]
#[track_caller]
pub fn go_text_panic(text: std::fmt::Arguments<'_>) -> ! {
    if TEXT_IS_GO_PANIC.load(std::sync::atomic::Ordering::Relaxed) {
        go_panic(text.to_string());
    }
    match text.as_str() {
        Some(text) => std::panic::panic_any(text),
        None => std::panic::panic_any(text.to_string()),
    }
}

/// The panic payload of `go_panic`.
pub struct GoPanic {
    /// The Go panic value as the Go runtime prints it (port form). It is
    /// also the Go `%v` of the value that `recover()` returns.
    pub message: String,
    /// A Go `recover()` raised the value again with `panic(r)`
    /// (`go_repanic`). The runtime adds ` [recovered, repanicked]`.
    pub repanicked: bool,
    /// The values (`GoPanic::value_text`) of the earlier panics that were
    /// recovered while this one started: it came from the deferred
    /// function that recovered them (Go `_panic.link`), oldest first. The
    /// runtime prints a line `panic: <value> [recovered]` for each, before
    /// the line of this panic (Go `printpanics`).
    pub recovered_before: Vec<String>,
    /// The fault address of the SIGSEGV that the Go runtime turned into
    /// this panic, or of an earlier one that its goroutine still holds:
    /// Go clears it only when a recovery completes (`go_after_recover`).
    /// The runtime prints it in the signal line (`print_go_panic`).
    /// `go_nil_dereference_at` sets it.
    pub fault_address: Option<u64>,
    /// The port site, for the stderr report.
    pub location: &'static std::panic::Location<'static>,
}

impl GoPanic {
    /// The value as Go `printpanicval` prints it: each newline in the
    /// message is followed by a tab (Go `printindented`).
    #[must_use]
    pub fn value_text(&self) -> String {
        self.message.replace('\n', "\n\t")
    }
}

/// wasm: ends the run for a Go panic. `ts_wasm` sets it. Nothing can catch a
/// panic there, and the module is built with `panic=immediate-abort`, which
/// runs no panic hook, so `raise` calls this.
#[cfg(target_family = "wasm")]
pub static END_RUN: goport_cell::once::OnceLock<fn(&GoPanic) -> !> =
    goport_cell::once::OnceLock::new();

/// Starts the panic `panic`.
#[cold]
fn raise(panic: GoPanic) -> ! {
    #[cfg(target_family = "wasm")]
    if let Some(end) = END_RUN.get() {
        end(&panic);
    }
    std::panic::panic_any(panic)
}

/// Go `panic(message)` at a site where the pinned Go panics on the same
/// input. It is not a port gap, so the run ends as the Go runtime ends it:
/// guards that keep a run going after a port gap pass it on
/// (`resume_go_panic`), and the bins write the output so far, print it with
/// `print_go_panic` and exit `EXIT_GO_PANIC`. Other panics stay port gaps
/// (`execute::tsc::EXIT_UNPORTED`).
#[track_caller]
pub fn go_panic(message: String) -> ! {
    raise(GoPanic {
        message,
        repanicked: false,
        recovered_before: Vec::new(),
        fault_address: None,
        location: std::panic::Location::caller(),
    })
}

/// `go_panic` with the arguments of `panic!`, for a Go `panic("...")` that no
/// known program reaches. A site that a program reaches calls `go_panic_fmt`:
/// on wasm this macro is a plain `panic!` (a trap), so that the module does
/// not have these texts.
#[cfg(not(target_family = "wasm"))]
#[macro_export]
macro_rules! go_panic {
    ($($arg:tt)+) => {
        $crate::core::go_panic_fmt(format_args!($($arg)+))
    };
}
#[cfg(target_family = "wasm")]
#[macro_export]
macro_rules! go_panic {
    ($($arg:tt)+) => {
        panic!($($arg)+)
    };
}

/// `go_panic` with `format_args!`: the text is made only when the site panics,
/// and not in the code of the caller.
#[cold]
#[inline(never)]
#[track_caller]
pub fn go_panic_fmt(message: std::fmt::Arguments<'_>) -> ! {
    go_panic(message.to_string())
}

/// Go `s[i]` where a user can give an index that is out of range: a request, or
/// a bad `.tsbuildinfo`. It panics with the text of the Go runtime.
#[track_caller]
pub fn go_index<T>(s: &[T], i: i64) -> &T {
    match usize::try_from(i).ok().and_then(|at| s.get(at)) {
        Some(item) => item,
        None if i < 0 => go_panic(format!("runtime error: index out of range [{i}]")),
        None => go_panic(format!(
            "runtime error: index out of range [{i}] with length {}",
            s.len()
        )),
    }
}

/// Go `if r := recover(); r != nil { ...; panic(r) }`: raises a caught
/// panic again. A `go_panic` value is marked, so the runtime line gets
/// ` [recovered, repanicked]`. Any other payload continues as it is.
pub fn go_repanic(mut payload: Box<dyn std::any::Any + Send>) -> ! {
    if let Some(panic) = payload.downcast_mut::<GoPanic>() {
        panic.repanicked = true;
    }
    std::panic::resume_unwind(payload)
}

/// Runs `f` as the rest of a Go deferred function after its `recover()`
/// took the panic `recovered` (`go_recover`), for a body that can panic
/// again (the panic answer of an IPC request). A Go panic in `f` keeps the
/// recovered value first in its chain (`GoPanic::recovered_before`), so
/// the runtime prints `panic: <recovered> [recovered]` before its own line,
/// as Go `printpanics` does. The recovery has not completed, so the
/// goroutine still holds the signal of a recovered nil dereference: a
/// panic in `f` without its own keeps that fault address (Go
/// runtime/panic.go:1355 clears `gp.sig` only at the end of a recovery).
/// Any other payload continues as it is.
pub fn go_after_recover<R>(recovered: &(dyn std::any::Any + Send), f: impl FnOnce() -> R) -> R {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(mut payload) => {
            if let Some(panic) = payload.downcast_mut::<GoPanic>() {
                let value = if let Some(earlier) = recovered.downcast_ref::<GoPanic>() {
                    earlier.value_text()
                } else if let Some(text) = recovered.downcast_ref::<&str>() {
                    text.replace('\n', "\n\t")
                } else if let Some(text) = recovered.downcast_ref::<String>() {
                    text.replace('\n', "\n\t")
                } else {
                    String::new()
                };
                panic.recovered_before.insert(0, value);
                if panic.fault_address.is_none() {
                    panic.fault_address = recovered
                        .downcast_ref::<GoPanic>()
                        .and_then(|earlier| earlier.fault_address);
                }
            }
            std::panic::resume_unwind(payload)
        }
    }
}

/// Runs `f` as the goroutine of Go `sync.WaitGroup.Go(f)`. At go1.27.1 that
/// goroutine has a deferred recover that panics again with the value of a
/// panic in `f` (`go_repanic`), so the runtime line ends with
/// ` [recovered, repanicked]`. The port runs the task on the calling thread.
pub fn go_wait_group_task<R>(f: impl FnOnce() -> R) -> R {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(payload) => go_repanic(payload),
    }
}

/// Runs `f` as the goroutine of Go `sync.WaitGroup.Go(f)` where the port
/// runs it inline, inside work that a caller's `recover()` guards (the
/// autoimport registry build under a request). A Go `recover()` sees only
/// its own goroutine, so in Go a panic in `f` ends the process whatever the
/// caller recovers: the runtime prints the value with
/// ` [recovered, repanicked]` (see `go_wait_group_task`) and exits
/// `EXIT_GO_PANIC`. The port does the same for a `go_panic` value. Any
/// other payload is a port gap and continues as it is, so the caller's
/// guard still catches it.
pub fn go_wait_group_goroutine<R>(f: impl FnOnce() -> R) -> R {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(mut payload) => {
            let Some(panic) = payload.downcast_mut::<GoPanic>() else {
                std::panic::resume_unwind(payload)
            };
            panic.repanicked = true;
            print_go_panic(payload.as_ref());
            std::process::exit(EXIT_GO_PANIC)
        }
    }
}

thread_local! {
    /// How many `go_recover` calls this thread is inside.
    static GO_RECOVER_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Go `defer func() { if r := recover(); r != nil { ... } }()` around `f`,
/// for a recover that answers the panic and goes on (the IPC request
/// handlers). Returns the payload of a panic in `f`. The Go runtime prints
/// nothing for a recovered panic, so the bins' panic hooks stay quiet while
/// `in_go_recover` is true.
// PORT: Go's request recovers (ipc/conn_async.go:206-223,
// ipc/conn_sync.go:119-136, api/session.go:1148-1153) put
// `panic: <value>\n<stack>` in the error response and write nothing to
// stderr. In `tsgo` a plain Rust panic in `f` (a port gap that is not
// `unported!`) is quiet too: its message is in the error response, and
// `GOPORT_TRACE=1` prints it with the backtrace of the panic site on
// stderr. The `goport` dev bin prints it with its port site.
pub fn go_recover<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    GO_RECOVER_DEPTH.with(|depth| depth.set(depth.get() + 1));
    let result = catch(f);
    GO_RECOVER_DEPTH.with(|depth| depth.set(depth.get() - 1));
    result
}

/// True inside `go_recover` on this thread.
#[must_use]
pub fn in_go_recover() -> bool {
    GO_RECOVER_DEPTH.with(|depth| depth.get() > 0)
}

/// Runs `f` as a task of Go `core.parallelWorkGroup` (`sync.WaitGroup.Go`).
/// Inside `go_recover` this is `go_wait_group_goroutine`: Go's recover sees
/// only its own goroutine, so a Go panic in `f` ends the process. Elsewhere
/// it is `go_wait_group_task`: the panic reaches the bin, which writes the
/// output so far and prints it as Go prints it.
pub fn go_work_group_task<R>(f: impl FnOnce() -> R) -> R {
    if in_go_recover() {
        go_wait_group_goroutine(f)
    } else {
        go_wait_group_task(f)
    }
}

/// The functions that a Go function deferred (`with_defers`).
pub struct Defers<'a>(Vec<Box<dyn FnOnce() + 'a>>);

impl<'a> Defers<'a> {
    /// Go `defer f()`.
    pub fn defer(&mut self, f: impl FnOnce() + 'a) {
        self.0.push(Box::new(f));
    }

    /// Runs the functions, the last one first.
    fn run(&mut self) {
        while let Some(f) = self.0.pop() {
            f();
        }
    }
}

/// Only a panic leaves functions for the drop. One more panic then ends the
/// process, in each build.
impl Drop for Defers<'_> {
    fn drop(&mut self) {
        self.run();
    }
}

/// Runs `f`, the body of a Go function, then the functions that it deferred,
/// also when `f` panics.
///
/// Do not port a Go `defer` of code that can panic as a `Drop`: in the release
/// build a panic that leaves a drop ends the process at once
/// (`-Zpanic-in-drop=abort`, `build-release.sh`), with no `recover()` and no
/// exit code of Go. A guard that must be a `Drop` uses `in_drop`.
pub fn with_defers<'a, R>(f: impl FnOnce(&mut Defers<'a>) -> R) -> R {
    let mut defers = Defers(Vec::new());
    raise_kept(|| {
        let result = f(&mut defers);
        defers.run();
        result
    })
}

thread_local! {
    /// `Some` while this thread is in a `catch`: the panic that `in_drop`
    /// kept for it.
    static KEPT_PANIC: std::cell::Cell<Option<Option<Box<dyn std::any::Any + Send>>>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `f`, the work of a `Drop` that can panic. The panic does not leave the
/// drop: it goes on at the end of the `catch` that the drop is in.
pub fn in_drop(f: impl FnOnce()) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        if KEPT_PANIC.take().is_none() {
            std::panic::resume_unwind(panic);
        }
        KEPT_PANIC.set(Some(Some(panic)));
    }
}

/// `catch_unwind` that also returns a panic that a drop in `f` kept
/// (`in_drop`).
pub fn catch<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    // In the wasm module a panic ends the run.
    if cfg!(not(panic = "unwind")) {
        return Ok(f());
    }
    let outer = KEPT_PANIC.replace(Some(None));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    match KEPT_PANIC.replace(outer) {
        Some(Some(panic)) => Err(panic),
        _ => result,
    }
}

/// Runs `f`. A panic that a drop in `f` kept (`in_drop`) goes on at its end.
pub fn raise_kept<R>(f: impl FnOnce() -> R) -> R {
    catch(f).unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The Go runtime when the OS refuses a new thread (runtime/os_linux.go
/// `newosproc`): it prints the error and the thread count, then
/// `throw("newosproc")` ends the process with exit 2. The port site takes
/// the place of the goroutine dump. `GoThread` calls it after Go's retry;
/// use `GoThread` to start a thread for work that Go runs on goroutines,
/// so the run fails as Go's does.
/// PORT: unlike tsgo's `throw` and panic hook, it does not write the stdout
/// bytes that a report keeps on a regular file (`stdio::CliStdout`), so a
/// fatal start inside a report loses them.
#[cold]
#[inline(never)]
#[track_caller]
pub fn go_fatal_newosproc(err: &std::io::Error) -> ! {
    // PORT: Go prints `mcount()`, its own count of threads.
    let threads = std::fs::read_dir("/proc/self/task").map_or(0, Iterator::count);
    let errno = err.raw_os_error().unwrap_or(0);
    let mut text = format!(
        "runtime: failed to create new OS thread (have {threads} already; errno={errno})\n"
    );
    if err.kind() == std::io::ErrorKind::WouldBlock {
        text.push_str("runtime: may need to increase max user processes (ulimit -u)\n");
    }
    text.push_str("fatal error: newosproc\n\n");
    text.push_str(&go_site_line(std::panic::Location::caller()));
    use std::io::Write;
    let _ = std::io::stderr().write_all(text.as_bytes());
    std::process::exit(EXIT_GO_PANIC)
}

/// `std::thread::Builder` for a thread that runs work Go runs on
/// goroutines. A start that the OS refuses goes as a Go runtime thread
/// start goes (`newosproc`): it tries again while the error is EAGAIN, then
/// ends the process with Go's text (`go_fatal_newosproc`). Do not start one
/// while this thread holds a lock that one of its thread-local destructors
/// takes: the exit runs those destructors (glibc `exit`), and the process
/// hangs.
#[derive(Default)]
pub struct GoThread {
    name: Option<String>,
    stack_size: Option<usize>,
}

impl GoThread {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `std::thread::Builder::name`.
    #[must_use]
    pub fn name(mut self, name: String) -> Self {
        self.name = Some(name);
        self
    }

    /// `std::thread::Builder::stack_size`.
    #[must_use]
    pub fn stack_size(mut self, size: usize) -> Self {
        self.stack_size = Some(size);
        self
    }

    /// `std::thread::Builder::spawn`, with Go's retry and fatal error.
    #[track_caller]
    pub fn spawn<F, T>(self, f: F) -> std::thread::JoinHandle<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.start(Box::new(f), std::thread::Builder::spawn, std::thread::sleep)
    }

    /// `std::thread::Builder::spawn_scoped`, with Go's retry and fatal
    /// error.
    #[track_caller]
    pub fn spawn_scoped<'scope, 'env, F, T>(
        self,
        scope: &'scope std::thread::Scope<'scope, 'env>,
        f: F,
    ) -> std::thread::ScopedJoinHandle<'scope, T>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        self.start(
            Box::new(f),
            |builder, run| builder.spawn_scoped(scope, run),
            std::thread::sleep,
        )
    }

    /// Starts a thread that runs `f`: `clone` is `Builder::spawn` or
    /// `spawn_scoped`, and `sleep` is `std::thread::sleep`. The tests pass
    /// a `clone` that fails and a `sleep` that records.
    // SIZE: `f` is in a box, so all threads with one result type share this
    // code and the thread start of std (about 1 KB).
    #[cfg(not(target_family = "wasm"))]
    #[track_caller]
    fn start<'a, T: 'a, H>(
        &self,
        f: ThreadMain<'a, T>,
        mut clone: impl FnMut(std::thread::Builder, ThreadMain<'a, T>) -> std::io::Result<H>,
        sleep: impl FnMut(std::time::Duration),
    ) -> H {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(f)));
        match retry_on_eagain(|| clone(self.builder(), take_once(&slot)), sleep) {
            Ok(handle) => handle,
            Err(err) => go_fatal_newosproc(&err),
        }
    }

    /// wasm32-wasip1 has no threads: `Builder::spawn` always fails there
    /// with an `Unsupported` error, which is not EAGAIN, so the start ends
    /// the process at once with the same text. This leaves std's thread
    /// start and the thread functions out of the wasm module.
    // PORT: not in Go.
    #[cfg(target_family = "wasm")]
    #[track_caller]
    fn start<'a, T: 'a, H>(
        &self,
        _f: ThreadMain<'a, T>,
        _clone: impl FnMut(std::thread::Builder, ThreadMain<'a, T>) -> std::io::Result<H>,
        _sleep: impl FnMut(std::time::Duration),
    ) -> H {
        go_fatal_newosproc(&std::io::ErrorKind::Unsupported.into())
    }

    fn builder(&self) -> std::thread::Builder {
        let mut builder = std::thread::Builder::new();
        if let Some(name) = &self.name {
            builder = builder.name(name.clone());
        }
        if let Some(size) = self.stack_size {
            builder = builder.stack_size(size);
        }
        builder
    }
}

/// The function of a thread.
pub type ThreadMain<'a, T> = Box<dyn FnOnce() -> T + Send + 'a>;

/// Puts the function of a thread in a box. `std::thread::Builder::spawn` then
/// has one machine code copy for each result type, not one for each function.
pub fn thread_main<'a, T>(f: impl FnOnce() -> T + Send + 'a) -> ThreadMain<'a, T> {
    Box::new(f)
}

/// The function of one try to start a thread. `Builder::spawn` drops the
/// function of a thread that it could not start, so each try takes `f`
/// from a shared slot, and only the started thread takes it.
fn take_once<'a, T: 'a>(
    slot: &std::sync::Arc<std::sync::Mutex<Option<ThreadMain<'a, T>>>>,
) -> ThreadMain<'a, T> {
    let slot = std::sync::Arc::clone(slot);
    Box::new(move || {
        let f = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        f.expect("only the started thread takes its function")()
    })
}

// Go: runtime/retry.go:14 retryOnEAGAIN (go1.27.1)
// retryOnEAGAIN retries a function until it does not return EAGAIN.
// It will use an increasing delay between calls, and retry up to 20 times.
// The function argument is expected to return an errno value,
// and retryOnEAGAIN will return any errno value other than EAGAIN.
// If all retries return EAGAIN, then retryOnEAGAIN will return EAGAIN.
// PORT: Go `newosproc` (runtime/os_linux.go:170) calls it with `clone`, and
// throws on the error it returns (`GoThread::start`). `sleep` is Go
// `usleep_no_g`. Go on Windows tries again on ERROR_ACCESS_DENIED instead
// (runtime/os_windows.go:794 createThread); the port does not.
fn retry_on_eagain<H>(
    mut f: impl FnMut() -> std::io::Result<H>,
    mut sleep: impl FnMut(std::time::Duration),
) -> std::io::Result<H> {
    let mut tries = 0;
    loop {
        match f() {
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                tries += 1;
                sleep(std::time::Duration::from_millis(tries)); // milliseconds
                if tries == 20 {
                    return Err(err);
                }
            }
            result => return result,
        }
    }
}

/// `go_panic` with the Go runtime text for a nil pointer dereference, at a
/// site where the pinned Go dereferences nil on the same input. It is cold
/// and out of line, so the nil check at a hot site is one compare.
/// PORT: Go also prints a signal line with the fault address of the site.
/// Use `go_nil_dereference_at` where that address is known; here the line
/// is left out.
#[cold]
#[inline(never)]
#[track_caller]
pub fn go_nil_dereference() -> ! {
    go_panic(NIL_DEREFERENCE.to_string())
}

/// `go_nil_dereference` at a site where the pinned Go faults at `address`
/// (`code=0x1 addr=<address>` in its signal line, Linux amd64). The
/// address is the first load that Go's compiled code makes through the nil
/// pointer: a field offset, and for a string field maybe its length word.
/// Take it from the pinned Go's own output, and check it again at a pin
/// bump.
#[cold]
#[inline(never)]
#[track_caller]
pub fn go_nil_dereference_at(address: u64) -> ! {
    raise(GoPanic {
        message: NIL_DEREFERENCE.to_string(),
        repanicked: false,
        recovered_before: Vec::new(),
        fault_address: Some(address),
        location: std::panic::Location::caller(),
    })
}

/// The Go `runtime.Error` text of a nil pointer dereference.
const NIL_DEREFERENCE: &str = "runtime error: invalid memory address or nil pointer dereference";

/// Ends a walk that calls itself without an end in Go: the stack overflows.
#[cold]
#[inline(never)]
#[track_caller]
pub fn go_stack_overflow() -> ! {
    go_panic(STACK_OVERFLOW.to_string())
}

const STACK_OVERFLOW: &str = "stack overflow";

/// True for a panic that ends the process of Go before its other goroutines
/// end. It is false after `go_stack_overflow`: Go needs seconds to fill a
/// stack.
pub fn ends_other_goroutines(payload: &(dyn std::any::Any + Send)) -> bool {
    let panic = payload.downcast_ref::<GoPanic>();
    panic.is_some_and(|panic| panic.message != STACK_OVERFLOW)
}

/// The Go runtime exit code after a panic that nothing recovers.
pub const EXIT_GO_PANIC: i32 = 2;

/// Continues a caught `go_panic`. Returns any other payload.
pub fn resume_go_panic(payload: Box<dyn std::any::Any + Send>) -> Box<dyn std::any::Any + Send> {
    if payload.is::<GoPanic>() {
        std::panic::resume_unwind(payload);
    }
    payload
}

/// The file of a port site (`Location::file`) as panic text prints it:
/// without its `<dir>/..` pairs. The roots of the `parts/` crates are
/// `../../src/<crate>_root.rs`, so their sites are
/// `crates/ts_goport/parts/goport_core/../../src/...`. This gives
/// `crates/ts_goport/src/...`, the text from before the crate split. A `.`
/// segment does not pair with a `..` (`./../x` is `../x`, not `x`).
#[must_use]
pub fn go_site_file(file: &str) -> std::borrow::Cow<'_, str> {
    if !file.contains("..") {
        return std::borrow::Cow::Borrowed(file);
    }
    fn name(piece: &str) -> &str {
        piece.trim_end_matches(['/', '\\'])
    }
    // Each piece is a path segment with the separator after it.
    let mut pieces: Vec<&str> = Vec::new();
    for piece in file.split_inclusive(['/', '\\']) {
        let parent = pieces.last().map(|last| name(last));
        if name(piece) == ".." && parent.is_some_and(|parent| !matches!(parent, "" | "." | "..")) {
            pieces.pop();
        } else {
            pieces.push(piece);
        }
    }
    std::borrow::Cow::Owned(pieces.concat())
}

/// The line of a port site in a panic text (`\t<file>:<line>`). Empty in a
/// build without locations (`-Zlocation-detail=none`: the wasm module of
/// scripts/wasm/build.sh), where each site is `<redacted>:0`.
fn go_site_line(location: &std::panic::Location<'_>) -> String {
    match location.line() {
        0 => String::new(),
        line => format!("\t{}:{line}\n", go_site_file(location.file())),
    }
}

/// Prints a caught `go_panic` to stderr and returns true. The first lines
/// are the Go runtime ones (Go `printpanics`): `panic: <value> [recovered]`
/// for each earlier panic in `recovered_before`, each next line after a
/// tab, then `panic: <value>` (`GoPanic::value_text`), which ends with
/// ` [recovered, repanicked]` for a value raised again after a recover.
/// With a `fault_address`, the signal line of Go `dopanic_m` follows
/// (`go_signal_line`). The port site takes the place of the goroutine
/// trace. False for any other payload.
pub fn print_go_panic(payload: &(dyn std::any::Any + Send)) -> bool {
    let Some(panic) = payload.downcast_ref::<GoPanic>() else {
        return false;
    };
    let signal = panic.fault_address.map(go_signal_line).unwrap_or_default();
    let text = format!(
        "{}\n{signal}\n{}",
        go_panic_lines(panic),
        go_site_line(panic.location)
    );
    use std::io::Write;
    let _ = std::io::stderr().write_all(&crate::scanner_util::go_string_bytes(&text));
    true
}

/// The port's text for Go `debug.Stack()` after a `recover()` of `r`: the
/// port site of a Go panic, which takes the place of the goroutine trace as
/// in `print_go_panic` (`go_site_line`). For any other
/// payload, the Rust backtrace when `RUST_BACKTRACE` enables it
/// (`gostd::backtrace::text`), else "".
// PORT: a Rust backtrace names each function by its crate. Since crate
// split step 2, the functions of goport_core files are `goport_core::...`,
// not `ts_goport::...`.
pub fn go_recovered_stack(r: &(dyn std::any::Any + Send)) -> String {
    if let Some(panic) = r.downcast_ref::<GoPanic>() {
        return go_site_line(panic.location);
    }
    let backtrace = std::backtrace::Backtrace::capture();
    if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
        crate::gostd::backtrace::text(&backtrace)
    } else {
        String::new()
    }
}

// Go: runtime/panic.go:1581 dopanic_m (go1.27.1), Linux: the line for a
// panic of a SIGSEGV (`gp.sig`), with its newline. `code=0x1` is
// SEGV_MAPERR, the code of a nil page access.
// PORT: Go prints the address of the faulting instruction of its own
// binary as `pc` (0xc5efe9 in tsgo-oracle-fed0bf24149f); the port has no
// such instruction and prints 0x0. Go on other systems prints other
// signal names and codes; the port prints the Linux line everywhere.
fn go_signal_line(fault_address: u64) -> String {
    format!("[signal SIGSEGV: segmentation violation code=0x1 addr={fault_address:#x} pc=0x0]\n")
}

/// The `printpanics` lines of `panic`, without the last newline.
fn go_panic_lines(panic: &GoPanic) -> String {
    let suffix = if panic.repanicked {
        " [recovered, repanicked]"
    } else {
        ""
    };
    let mut lines: Vec<String> = panic
        .recovered_before
        .iter()
        .map(|value| format!("panic: {value} [recovered]"))
        .collect();
    lines.push(format!("panic: {}{suffix}", panic.value_text()));
    lines.join("\n\t")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};
    use std::time::Duration;

    fn eagain() -> Error {
        Error::from(ErrorKind::WouldBlock)
    }

    fn ms(range: std::ops::RangeInclusive<u64>) -> Vec<Duration> {
        range.map(Duration::from_millis).collect()
    }

    /// The payload of `f`'s panic.
    fn panic_of(f: impl FnOnce()) -> Box<dyn std::any::Any + Send> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect_err("no panic")
    }

    /// The `printpanics` lines of a `GoPanic` payload after Go's
    /// `WaitGroup.Go` raised it again.
    fn repanicked_lines(mut payload: Box<dyn std::any::Any + Send>) -> String {
        let panic = payload.downcast_mut::<GoPanic>().expect("a GoPanic");
        panic.repanicked = true;
        go_panic_lines(panic)
    }

    #[test]
    fn a_panic_in_a_drop_goes_on_at_the_end_of_the_catch() {
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                in_drop(|| panic!("in a drop"));
            }
        }
        let mut goes_on = false;
        let result = catch(|| {
            drop(Guard);
            // Another catch does not take it.
            goes_on = catch(|| ()).is_ok();
        });
        assert!(goes_on);
        let payload = result.expect_err("the panic of the drop");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"in a drop"));
    }

    // The parts/ crates' sites print as before the crate split.
    #[test]
    fn go_site_file_drops_dir_dot_dot_pairs() {
        assert_eq!(
            go_site_file("crates/ts_goport/parts/goport_core/../../src/checker/checker.rs"),
            "crates/ts_goport/src/checker/checker.rs"
        );
        assert_eq!(
            go_site_file(r"crates\ts_goport\parts\goport_util\..\..\src\gopanic.rs"),
            r"crates\ts_goport\src\gopanic.rs"
        );
        assert_eq!(go_site_file("../x/src/a.rs"), "../x/src/a.rs");
        assert_eq!(go_site_file("./../x/a.rs"), "./../x/a.rs");
        assert_eq!(go_site_file("a/./../x/a.rs"), "a/./../x/a.rs");
    }

    // Go `printpanics` (go1.27.1 runtime/panic.go:734) for a panic in the
    // deferred function that recovered another one, raised again by
    // `WaitGroup.Go`. The texts are Go's stderr for ipc `AsyncConn` with a
    // handler that panics and a panic answer that panics, with a handler value of one and of two lines.
    #[test]
    fn go_after_recover_prints_the_recovered_panic_first() {
        let write_panic = || {
            go_panic("write panic".to_string());
        };
        let payload = panic_of(|| go_after_recover(&"handler panic", write_panic));
        assert_eq!(
            repanicked_lines(payload),
            "panic: handler panic [recovered]\n\tpanic: write panic [recovered, repanicked]"
        );
        let handler = panic_of(|| go_panic("handler\npanic".to_string()));
        let payload = panic_of(|| go_after_recover(handler.as_ref(), write_panic));
        assert_eq!(
            repanicked_lines(payload),
            "panic: handler\n\tpanic [recovered]\n\tpanic: write panic [recovered, repanicked]"
        );
        // No panic, and a plain Rust panic, pass through as they are.
        assert_eq!(go_after_recover(&"handler panic", || 7), 7);
        let payload = panic_of(|| go_after_recover(&"handler panic", || panic!("write panic")));
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"write panic"));
    }

    // Go stderr (go1.27.1, linux/amd64) of a nil dereference that a
    // deferred function recovers, then a panic in that function
    // (gopanicout1 gort `recover-panic-other` and
    // `recover-then-deref-again`), up to the goroutine trace, without the
    // `pc`: the recovery has not completed, so the signal line stays, with
    // the fault address of the last nil dereference.
    #[test]
    fn go_after_recover_keeps_the_signal_of_the_recovered_nil_dereference() {
        let lines = |payload: Box<dyn std::any::Any + Send>| {
            let panic = payload.downcast_ref::<GoPanic>().expect("a GoPanic");
            let signal = panic.fault_address.map(go_signal_line).unwrap_or_default();
            format!("{}\n{signal}", go_panic_lines(panic))
        };
        let nil = panic_of(|| go_nil_dereference_at(0x68));
        let payload =
            panic_of(|| go_after_recover(nil.as_ref(), || go_panic("write panic".into())));
        assert_eq!(
            lines(payload),
            "panic: runtime error: invalid memory address or nil pointer dereference [recovered]\n\
             \tpanic: write panic\n\
             [signal SIGSEGV: segmentation violation code=0x1 addr=0x68 pc=0x0]\n"
        );
        let payload = panic_of(|| go_after_recover(&"first", || go_nil_dereference_at(0x18)));
        assert_eq!(
            lines(payload),
            "panic: first [recovered]\n\
             \tpanic: runtime error: invalid memory address or nil pointer dereference\n\
             [signal SIGSEGV: segmentation violation code=0x1 addr=0x18 pc=0x0]\n"
        );
        // A panic without a signal, after a recovered one without a signal.
        let payload = panic_of(|| go_after_recover(&"first", || go_panic("second".into())));
        assert_eq!(
            lines(payload),
            "panic: first [recovered]\n\tpanic: second\n"
        );
    }

    // Go: runtime/retry.go:14 retryOnEAGAIN: 20 calls while the error is
    // EAGAIN, with a sleep of 1, 2, ... 20 ms after each, then EAGAIN.
    #[test]
    fn retry_on_eagain_tries_20_times_with_growing_sleeps() {
        let mut calls = 0;
        let mut sleeps = Vec::new();
        let result: std::io::Result<()> = retry_on_eagain(
            || {
                calls += 1;
                Err(eagain())
            },
            |d| sleeps.push(d),
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::WouldBlock);
        assert_eq!(calls, 20);
        assert_eq!(sleeps, ms(1..=20));
    }

    #[test]
    fn retry_on_eagain_returns_another_error_or_a_start_at_once() {
        let mut sleeps = Vec::new();
        let result: std::io::Result<()> = retry_on_eagain(
            || Err(Error::from(ErrorKind::OutOfMemory)),
            |d| sleeps.push(d),
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::OutOfMemory);
        assert!(sleeps.is_empty());

        let mut calls = 0;
        let result = retry_on_eagain(
            || {
                calls += 1;
                if calls < 20 { Err(eagain()) } else { Ok(calls) }
            },
            |d| sleeps.push(d),
        );
        assert_eq!(result.unwrap(), 20);
        assert_eq!(sleeps, ms(1..=19));
    }

    // A failed `Builder::spawn` drops the function it was given. The
    // function of the thread stays in the slot across the failed starts,
    // and only the started thread runs it, once.
    #[test]
    fn go_thread_keeps_the_function_across_failed_starts() {
        let runs = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = runs.clone();
        let mut tries = 0;
        let mut sleeps = Vec::new();
        let handle = GoThread::new().name("retry-test".to_string()).start(
            Box::new(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::current().name().map(str::to_string)
            }),
            |builder, run| {
                tries += 1;
                if tries <= 5 {
                    drop(run);
                    return Err(eagain());
                }
                builder.spawn(run)
            },
            |d| sleeps.push(d),
        );
        assert_eq!(handle.join().unwrap().as_deref(), Some("retry-test"));
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(tries, 6);
        assert_eq!(sleeps, ms(1..=5));
    }

    #[test]
    fn go_thread_scoped_keeps_the_function_across_failed_starts() {
        let mut value = 0;
        let mut tries = 0;
        let mut sleeps = Vec::new();
        std::thread::scope(|scope| {
            let handle = GoThread::new().start(
                Box::new(|| {
                    value += 1;
                    value
                }),
                |builder, run| {
                    tries += 1;
                    if tries <= 19 {
                        drop(run);
                        return Err(eagain());
                    }
                    builder.spawn_scoped(scope, run)
                },
                |d| sleeps.push(d),
            );
            assert_eq!(handle.join().unwrap(), 1);
        });
        assert_eq!(value, 1);
        assert_eq!(tries, 20);
        assert_eq!(sleeps, ms(1..=19));
    }

    // A plain Rust panic is a Go string panic: Go `printpanicval` puts a
    // tab after each newline of a recovered string too. The Rust payload is
    // a `&str` for `panic!("text")` and a `String` for a formatted one.
    #[test]
    fn go_after_recover_prints_a_rust_panic_text_as_a_go_string() {
        let write_panic = || {
            go_panic("write panic".to_string());
        };
        let lines =
            "panic: handler\n\tpanic [recovered]\n\tpanic: write panic [recovered, repanicked]";
        let payload = panic_of(|| go_after_recover(&"handler\npanic", write_panic));
        assert_eq!(repanicked_lines(payload), lines);
        let handler = panic_of(|| std::panic::panic_any("handler\npanic".to_string()));
        let payload = panic_of(|| go_after_recover(handler.as_ref(), write_panic));
        assert_eq!(repanicked_lines(payload), lines);
    }

    // Go `printpanics` prints the oldest panic first. The text is Go's
    // stderr (go1.27.1) for a deferred function that recovers
    // "first" and calls a function whose deferred function recovers
    // "second" and panics again.
    #[test]
    fn go_after_recover_keeps_the_oldest_recovered_panic_first() {
        let payload = panic_of(|| {
            go_after_recover(&"first", || {
                go_after_recover(&"second", || {
                    go_panic("write panic".to_string());
                })
            })
        });
        let panic = payload.downcast_ref::<GoPanic>().expect("a GoPanic");
        assert_eq!(
            go_panic_lines(panic),
            "panic: first [recovered]\n\tpanic: second [recovered]\n\tpanic: write panic"
        );
    }
}
