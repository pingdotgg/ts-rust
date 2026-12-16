//! Go: tracing/tracing.go (the `--generateTrace` session: trace.json,
//! types_N.json and legend.json), checker/tracer.go (the checker's tracer
//! and its type adapter) and the execute/tsc.go helpers
//! `startTracingIfNeeded` and `stopTracing`.
//!
//! PORT: Go passes the `*tracing.Tracing` through `ProgramOptions`,
//! `EmitInput` and the checker pool. A process has at most one session, so
//! it is a process global here: `get()` returns it, or None when tracing is
//! off (Go `tr == nil`). Each checker keeps its `Tracer` in
//! `Checker::tracer` as in Go.
//!
//! PORT: Go `Push` returns the `func()` that ends the event. Here it returns
//! a `Pop`; the event ends when the `Pop` drops, so Go
//! `defer tr.Push(...)()` is `let _trace = tr.push(...)`, which ends at the
//! end of the enclosing Rust scope.
//!
//! PORT: Go `map[string]any` args are `Args`: a list of (key, value) pairs.
//! Go writes the keys sorted (`json.Deterministic`); the writer here sorts
//! them the same way. No Go call site passes an empty non-nil map, so an
//! empty `Args` is the Go nil map and is left out of the JSON.
//!
//! PORT: Go writes through the program `vfs.FS` (`sys.FS()`). The session
//! is shared by the checker threads, so each thread writes through its own
//! `osvfs_fs()` (see `write_file`).

use crate::execute::incremental::emit_files::fs_error_text;
use crate::frontend::json_ext::{append_float, append_int};
use crate::prelude::*;

use goport_cell::once::OnceLock;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

/// The tracing session of the process. Set once by `start_tracing`.
static TRACING: OnceLock<Tracing> = OnceLock::new();

/// The tracing session, or None when `--generateTrace` is off.
#[inline]
pub fn get() -> Option<&'static Tracing> {
    TRACING.get()
}

// Go: tracing/tracing.go:79 traceEvent
// PORT: Go `PID` is 1 in each event, and `S` (the scope) is "g" (global) in
// each instant event and empty in the others.
struct TraceEvent<'a> {
    tid: i64,
    /// 'M' for metadata, 'I' for an instant event, 'B' and 'E' for the begin
    /// and the end of a separate event, 'X' for a sampled one.
    ph: char,
    // The categories and the names are text that JSON does not escape.
    cat: &'static str,
    ts: f64,
    name: &'static str,
    dur: Option<f64>,
    args: &'a [(&'static str, Arg)],
}

// sampleInterval matches TypeScript's 10ms sampling interval.
// Events with separateBeginAndEnd=false are only recorded if their
// duration crosses a 10ms sampling boundary.
// Go: tracing/tracing.go:94 sampleInterval
const SAMPLE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

// Go: tracing/tracing.go:96 traceFileName
const TRACE_FILE_NAME: &str = "trace.json";

// Go: tracing/tracing.go:99
const MAIN_THREAD_ID: i64 = 1;
const FIRST_SYNTHETIC_THREAD_ID: i64 = 2;
const FIRST_FILE_THREAD_ID: i64 = 1_000_000;
const FILE_THREAD_ID_HASH_RANGE: u64 = 1_000_000_000;

// Go: tracing/tracing.go:105 traceThreadArgKeys
// PORT: Go lists `containingFileName`, `jsFilePath` and `declarationFilePath`
// too. Their values have the type `tspath.RootedFilePath`, and Go takes only a
// plain `string`, so those events stay on the main thread.
const TRACE_THREAD_ARG_KEYS: [&str; 2] = ["path", "fileName"];

// flushThreshold is the size at which buffered trace content is flushed to disk
// via AppendFile. Keeps peak memory bounded for long-running compilations while
// avoiding a syscall per event.
// Go: tracing/tracing.go:110 flushThreshold
const FLUSH_THRESHOLD: usize = 256 * 1024;

// Go: tracing/tracing.go:113 Tracing
// Tracing manages the overall tracing session including all checkers.
// PORT: the Go fields that `mu` guards are in `TracingState`. Go `fs` is
// `std::fs`, or `osvfs_fs()` in a test process (see the module comment).
// Go `tracers` is not kept: each checker holds its own `TypeTracer` (see
// `stop_tracing`).
pub struct Tracing {
    trace_dir: String,
    trace_path: String,
    config_file_path: String,
    trace_started: AtomicBool,
    metadata_ts: f64,
    /// when true, use monotonic counter instead of real time
    deterministic: bool,
    start_time: std::time::Instant,
    state: Mutex<TracingState>,
}

#[derive(Default)]
struct TracingState {
    /// The types file and the index of each checker. The other fields of Go
    /// `TraceRecord` are the same for all checkers.
    legend: Vec<(String, i64)>,
    trace_content: String,
    /// The id of each thread, by name (`trace_thread`), and the ids in use.
    thread_ids: FxHashMap<String, i64>,
    used_thread_ids: FxHashSet<i64>,
    /// only used in deterministic mode
    timestamp_counter: u64,
    // flushErr holds the first error encountered while appending the trace buffer
    // to disk. Once set, subsequent flushes become no-ops and the error is
    // surfaced from StopTracing so that transient I/O failures (disk full,
    // permission denied, etc.) don't crash the compiler.
    flush_err: Option<String>,
}

/// `Tracing::push` in the session of the process, for an event whose
/// arguments are text. Without a session it does nothing.
pub fn push(
    phase: Phase,
    name: &'static str,
    args: &[(&'static str, &str)],
    separate_begin_and_end: bool,
) -> Option<Pop> {
    let tracing = get()?;
    let text_arg = |&(key, text): &(_, &str)| (key, Arg::from(text.to_string()));
    let args = args.iter().map(text_arg).collect();
    Some(tracing.push(phase, name, args, separate_begin_and_end))
}

// Go: tracing/tracing.go:137 Phase
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Parse,
    Program,
    Bind,
    Check,
    CheckTypes,
    Emit,
    Session,
}

impl Phase {
    // Go: tracing/tracing.go:140 (the Phase string values)
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Parse => "parse",
            Phase::Program => "program",
            Phase::Bind => "bind",
            Phase::Check => "check",
            Phase::CheckTypes => "checkTypes",
            Phase::Emit => "emit",
            Phase::Session => "session",
        }
    }
}

/// A Go `any` value of a trace event argument.
#[derive(Clone, Debug)]
pub enum Arg {
    Int(i64),
    Str(Cow<'static, str>),
    Bool(bool),
    Strs(Vec<String>),
}

/// Go `map[string]any` trace event arguments (see the module comment).
pub type Args = Vec<(&'static str, Arg)>;

impl From<i32> for Arg {
    fn from(value: i32) -> Self {
        Arg::Int(i64::from(value))
    }
}

impl From<u32> for Arg {
    fn from(value: u32) -> Self {
        Arg::Int(i64::from(value))
    }
}

impl From<i64> for Arg {
    fn from(value: i64) -> Self {
        Arg::Int(value)
    }
}

impl From<usize> for Arg {
    fn from(value: usize) -> Self {
        Arg::Int(value as i64)
    }
}

impl From<bool> for Arg {
    fn from(value: bool) -> Self {
        Arg::Bool(value)
    }
}

impl From<&'static str> for Arg {
    fn from(value: &'static str) -> Self {
        Arg::Str(Cow::Borrowed(value))
    }
}

impl From<&crate::frontend::tspath::Path> for Arg {
    fn from(value: &crate::frontend::tspath::Path) -> Self {
        Arg::Str(Cow::Borrowed(value.as_str()))
    }
}

impl From<String> for Arg {
    fn from(value: String) -> Self {
        Arg::Str(Cow::Owned(value))
    }
}

impl From<Vec<String>> for Arg {
    fn from(value: Vec<String>) -> Self {
        Arg::Strs(value)
    }
}

/// Go `ast.Kind` values are ints.
impl From<SyntaxKind> for Arg {
    fn from(value: SyntaxKind) -> Self {
        Arg::Int(i64::from(value.0))
    }
}

/// Go `TypeId` values are ints (the type id number).
impl From<TypeId> for Arg {
    fn from(value: TypeId) -> Self {
        Arg::Int(i64::from(value.id()))
    }
}

fn find_arg<'a>(args: &'a [(&'static str, Arg)], key: &str) -> Option<&'a Arg> {
    args.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// The args that Go `checkDeferredNode`, `checkVariableDeclaration` and
/// `checkExpressionEx` pass: `{"kind": node.Kind, "pos": node.Pos(),
/// "end": node.End(), "path": ast.GetSourceFileOfNode(node).FileName()}`.
#[must_use]
pub fn node_args(node: Node) -> Args {
    vec![
        ("kind", node.kind().into()),
        ("pos", node.pos().into()),
        ("end", node.end().into()),
        (
            "path",
            source_file_file_name(get_source_file_of_node(node)).into(),
        ),
    ]
}

// Go: tracing/tracing.go:152 StartTracing
// StartTracing creates a new tracing session.
// When deterministic is true, timestamps use a monotonic counter instead of
// real wall-clock time, producing stable output for test baselines.
// PORT: the session is the process global (`get`). A second start fails.
pub fn start_tracing(
    trace_dir: &str,
    config_file_path: &str,
    deterministic: bool,
) -> Result<&'static Tracing, String> {
    let already_started = || "tracing already started".to_string();
    if TRACING.get().is_some() {
        return Err(already_started());
    }
    let trace_path = crate::frontend::tspath::combine_paths(trace_dir, &[TRACE_FILE_NAME]);
    let mut state = TracingState::default();
    let start_time = std::time::Instant::now();

    // Write the trace file header with metadata events (matching TypeScript's format)
    let metadata_ts = timestamp(deterministic, start_time, &mut state);
    state.write_metadata(MAIN_THREAD_ID, metadata_ts, "process_name", "tsgo".into());
    state.write_metadata(MAIN_THREAD_ID, metadata_ts, "thread_name", "Main".into());
    state.write_event(&TraceEvent {
        tid: MAIN_THREAD_ID,
        ph: 'M',
        cat: "disabled-by-default-devtools.timeline",
        ts: metadata_ts,
        name: "TracingStartedInBrowser",
        dur: None,
        args: &[],
    });

    // Truncate any existing trace file with the header so subsequent AppendFile
    // calls extend a clean file. The bracket of the list is in the place of
    // the comma of the first event.
    write_file(&trace_path, &format!("[{}", &state.trace_content[1..]))
        .map_err(|err| format!("failed to write trace file header: {err}"))?;
    state.trace_content.clear();

    TRACING
        .set(Tracing {
            trace_dir: trace_dir.to_string(),
            trace_path,
            config_file_path: config_file_path.to_string(),
            trace_started: AtomicBool::new(true),
            metadata_ts,
            deterministic,
            start_time,
            state: Mutex::new(state),
        })
        .map_err(|_| already_started())?;
    Ok(TRACING.get().expect("tracing session set above"))
}

// Go: tracing/tracing.go:193 (*Tracing).timestamp
// timestamp returns the current timestamp in microseconds.
// In deterministic mode it returns a monotonically increasing counter;
// otherwise it returns the real elapsed wall-clock time since tracing started,
// matching TypeScript's 1000 * timestamp() (microseconds).
// PORT: a free function so `start_tracing` can call it before the session
// exists.
fn timestamp(deterministic: bool, start_time: std::time::Instant, state: &mut TracingState) -> f64 {
    if deterministic {
        state.timestamp_counter += 1;
        return state.timestamp_counter as f64;
    }
    micros(start_time.elapsed())
}

/// Go `float64(d.Nanoseconds()) / 1000.0`.
fn micros(d: std::time::Duration) -> f64 {
    d.as_nanos() as u64 as f64 / 1000.0
}

impl TracingState {
    // Go: tracing/tracing.go:201 writeEventTo, :207 (*Tracing).writeEvent
    /// Adds an event to the trace, after a comma.
    fn write_event(&mut self, event: &TraceEvent<'_>) {
        let buf = &mut self.trace_content;
        let (tid, ph, cat) = (event.tid, event.ph, event.cat);
        let _ = write!(
            buf,
            ",\n{{\"pid\":1,\"tid\":{tid},\"ph\":\"{ph}\",\"cat\":\"{cat}\",\"ts\":"
        );
        append_float(buf, event.ts);
        let _ = write!(buf, ",\"name\":\"{}\"", event.name);
        if ph == 'I' {
            buf.push_str(",\"s\":\"g\"");
        }
        if let Some(dur) = event.dur {
            buf.push_str(",\"dur\":");
            append_float(buf, dur);
        }
        if !event.args.is_empty() {
            buf.push_str(",\"args\":");
            write_args(buf, event.args);
        }
        buf.push('}');
    }

    /// Adds the metadata event that names the process or a thread (Go
    /// `writeThreadNameEventLocked`, tracing/tracing.go:348).
    fn write_metadata(&mut self, tid: i64, ts: f64, name: &'static str, value: Arg) {
        self.write_event(&TraceEvent {
            tid,
            ph: 'M',
            cat: "__metadata",
            ts,
            name,
            dur: None,
            args: &[("name", value)],
        });
    }
}

/// Go `json.Deterministic(true)` map output: the keys in byte order.
fn write_args(buf: &mut String, args: &[(&'static str, Arg)]) {
    let mut sorted: Vec<&(&'static str, Arg)> = args.iter().collect();
    crate::gostd::slices::stable_sort_by(&mut sorted, |a, b| a.0.cmp(b.0));
    buf.push('{');
    for (i, (key, value)) in sorted.into_iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        write_json_string(buf, key);
        buf.push(':');
        match value {
            Arg::Int(n) => {
                let _ = write!(buf, "{n}");
            }
            Arg::Str(s) => write_json_string(buf, s),
            Arg::Bool(b) => buf.push_str(if *b { "true" } else { "false" }),
            Arg::Strs(list) => {
                buf.push('[');
                for (j, s) in list.iter().enumerate() {
                    if j > 0 {
                        buf.push(',');
                    }
                    write_json_string(buf, s);
                }
                buf.push(']');
            }
        }
    }
    buf.push('}');
}

impl Tracing {
    fn lock(&self) -> MutexGuard<'_, TracingState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Go: tracing/tracing.go:215 (*Tracing).maybeFlushLocked
    // maybeFlushLocked appends the buffered trace content to disk if it has grown
    // past the flush threshold. Caller must hold tr.mu. If a previous flush failed,
    // or this flush fails, the error is recorded in tr.flushErr and subsequent
    // writes become no-ops; the error is surfaced from StopTracing.
    fn maybe_flush_locked(&self, state: &mut TracingState) {
        if state.flush_err.is_some() {
            state.trace_content.clear();
            return;
        }
        if state.trace_content.len() < FLUSH_THRESHOLD {
            return;
        }
        if let Err(err) = append_file(&self.trace_path, &state.trace_content) {
            state.flush_err = Some(format!("failed to flush trace file: {err}"));
        }
        state.trace_content.clear();
    }

    /// Writes an event to the trace and returns its thread. `tid` is the
    /// thread of an event that ends; other events get theirs from the args.
    /// `sample` is the start and the duration of a sampled event.
    // PORT: the part that Go `Instant`, `Push` and the functions that `Push`
    // returns have in common.
    fn write(
        &self,
        ph: char,
        event: &Event,
        tid: Option<i64>,
        sample: Option<(f64, f64)>,
    ) -> Option<i64> {
        let mut state = self.lock();

        // Re-check under the lock: StopTracing may have run between the load of the caller
        // and acquiring the lock. Once stopped, further writes would land in a buffer
        // that has already been flushed and the closing "]" written.
        if !self.trace_started.load(Ordering::Acquire) {
            return None;
        }

        let ts = match sample {
            Some((start, _)) => start,
            None => timestamp(self.deterministic, self.start_time, &mut state),
        };
        let tid = match tid {
            Some(tid) => tid,
            None => self.thread_id_locked(&mut state, &event.args),
        };
        state.write_event(&TraceEvent {
            tid,
            ph,
            cat: event.phase.as_str(),
            ts,
            name: event.name,
            dur: sample.map(|(_, dur)| dur),
            args: &event.args,
        });
        self.maybe_flush_locked(&mut state);
        Some(tid)
    }

    // Go: tracing/tracing.go:231 (*Tracing).Instant
    // Instant records an instant event in the trace.
    pub fn instant(&self, phase: Phase, name: &'static str, args: Args) {
        if self.trace_started.load(Ordering::Acquire) {
            self.write('I', &Event { phase, name, args }, None, None);
        }
    }

    // Go: tracing/tracing.go:267 (*Tracing).Push
    // Push starts a trace event block on the shared trace buffer.
    // Safe to call from multiple threads.
    //
    // When separateBeginAndEnd is true, a "B" (begin) event is written immediately and
    // the returned value writes a matching "E" (end) event. This is used for events
    // that must always appear in the trace (e.g. checkSourceFile, createProgram, emit).
    //
    // When separateBeginAndEnd is false (the default in TypeScript), the event is only
    // recorded if its duration crosses a 10ms sampling boundary, matching TypeScript's
    // behavior of sampling short-lived events to avoid trace bloat.
    //
    // Returns a `Pop` that ends the event when it drops. Each one is
    // self-contained and does not depend on a shared stack.
    pub fn push(
        &'static self,
        phase: Phase,
        name: &'static str,
        args: Args,
        separate_begin_and_end: bool,
    ) -> Pop {
        // Sampled event: only record if duration crosses a sampling boundary.
        // In deterministic mode, sampled events are skipped entirely to avoid flaky baselines,
        // so avoid the cost of cloning args / capturing the start time.
        if !self.trace_started.load(Ordering::Acquire)
            || (self.deterministic && !separate_begin_and_end)
        {
            return Pop(None);
        }
        let event = Event { phase, name, args };
        let kind = if separate_begin_and_end {
            let Some(tid) = self.write('B', &event, None, None) else {
                return Pop(None);
            };
            PopKind::End { tid }
        } else {
            let start_time = std::time::Instant::now();
            PopKind::Sampled { start_time }
        };
        Pop(Some(Box::new(PopState {
            tracing: self,
            event,
            kind,
        })))
    }

    // Go: tracing/tracing.go:325 (*Tracing).threadIDLocked
    fn thread_id_locked(&self, state: &mut TracingState, args: &[(&'static str, Arg)]) -> i64 {
        let Some((name, default_id)) = trace_thread(args) else {
            return MAIN_THREAD_ID;
        };
        if let Some(&tid) = state.thread_ids.get(&name) {
            return tid;
        }
        let mut tid = default_id;
        while !state.used_thread_ids.insert(tid) {
            tid += 1;
        }
        state.thread_ids.insert(name.clone(), tid);
        state.write_metadata(tid, self.metadata_ts, "thread_name", name.into());
        tid
    }

    // Go: tracing/tracing.go:415 (*Tracing).NewTypeTracer
    // NewTypeTracer creates a new tracer for a specific checker.
    // The checkerIndex is used to create unique filenames for each checker's output.
    // PORT: `goport` replaces a checker that panicked with a new checker of
    // the same index. Its tracer replaces the old one: the legend keeps one
    // entry per index, and the old checker's types are not dumped (their
    // ids belong to the dropped checker).
    pub fn new_type_tracer(&self, checker_index: usize) -> &'static TypeTracer {
        let mut state = self.lock();

        let types_path = crate::frontend::tspath::combine_paths(
            &self.trace_dir,
            &[&format!("types_{checker_index}.json")],
        );
        let tracer: &'static TypeTracer = Box::leak(Box::new(TypeTracer {
            checker_index,
            types_path: types_path.clone(),
            types: Mutex::new(Vec::new()),
        }));
        let checker_id = checker_index as i64;
        if !state.legend.iter().any(|(_, id)| *id == checker_id) {
            state.legend.push((types_path, checker_id));
        }
        tracer
    }

    // Go: tracing/tracing.go:437 (*Tracing).StopTracing
    // StopTracing finalizes the tracing session and writes all output files.
    // PORT: Go dumps the types of every `tr.tracers` entry. Each checker
    // lives on its own worker thread here, so each dumps its own types there
    // (`program::for_each_checker_parallel`). Only checkers that exist are
    // dumped: the pool is not made for this.
    pub fn stop_tracing(&'static self) -> Result<(), String> {
        // Dump types from all tracers BEFORE acquiring the lock, because
        // DumpTypes → buildTypeDescriptor → Display() → TypeToString can
        // re-enter the checker which calls Push/Pop (which need tr.mu).
        if crate::program::checker_pool_created() {
            for result in crate::program::for_each_checker_parallel(dump_checker_types) {
                result?;
            }
        }

        let mut state = self.lock();

        // Close the trace file(s)
        if self.trace_started.load(Ordering::Acquire) {
            // Surface any buffered flush failure before attempting the final write.
            if let Some(err) = state.flush_err.clone() {
                state.trace_content.clear();
                self.trace_started.store(false, Ordering::Release);
                return Err(err);
            }
            // Flush any remaining buffered content and close the JSON array.
            state.trace_content.push_str("\n]\n");
            append_file(&self.trace_path, &state.trace_content)
                .map_err(|err| format!("failed to write trace file: {err}"))?;
            state.trace_content.clear();
            self.trace_started.store(false, Ordering::Release);
        }

        // Sort legend entries by typesPath for deterministic output
        // Go: tracing/tracing.go:467 slices.SortFunc(tr.legend, ...)
        crate::gostd::slices::sort_func(&mut state.legend, |(a, _), (b, _)| a.cmp(b) as i32);

        // Write the legend file
        let legend_path = crate::frontend::tspath::combine_paths(&self.trace_dir, &["legend.json"]);
        write_file(&legend_path, &self.marshal_legend(&state.legend))
            .map_err(|err| format!("failed to write legend file: {err}"))
    }

    // Go: tracing/tracing.go:473 json.MarshalIndent(tr.legend, "", "  ")
    // PORT: the Go v2 JSON indent output of the `TraceRecord`s
    // (tracing/tracing.go:72), written by hand.
    fn marshal_legend(&self, legend: &[(String, i64)]) -> String {
        if legend.is_empty() {
            return "[]".to_string();
        }
        let mut out = String::new();
        for (types_path, checker_id) in legend {
            out.push_str(if out.is_empty() {
                "[\n  {\n"
            } else {
                ",\n  {\n"
            });
            for (key, value) in [
                ("configFilePath", &self.config_file_path),
                ("tracePath", &self.trace_path),
                ("typesPath", types_path),
            ] {
                // `omitzero`
                if !value.is_empty() {
                    let _ = write!(out, "    \"{key}\": ");
                    write_json_string(&mut out, value);
                    out.push_str(",\n");
                }
            }
            let _ = write!(out, "    \"checkerId\": {checker_id}\n  }}");
        }
        out.push_str("\n]");
        out
    }
}

/// A trace event that has begun. It ends when it drops (Go calls the
/// function that `Push` returns).
///
/// PORT: the state is boxed so a `Pop` is one word on the stack of the
/// recursive checker functions that hold one. The default is no event.
#[must_use = "the trace event ends when this value drops; bind it to a named variable"]
#[derive(Default)]
pub struct Pop(Option<Box<PopState>>);

struct PopState {
    tracing: &'static Tracing,
    event: Event,
    kind: PopKind,
}

/// The parts of an event that its caller gives.
struct Event {
    phase: Phase,
    name: &'static str,
    args: Args,
}

enum PopKind {
    /// A "B" event was written; the "E" event uses the same thread.
    End { tid: i64 },
    /// A sampled event that started at `start_time`.
    Sampled { start_time: std::time::Instant },
}

impl Pop {
    /// The args that the end event writes. Go `getVariancesWorker` adds
    /// "variances" to its args map before it ends the event; the "E" event
    /// shows it. None when the event is not recorded.
    pub fn args_mut(&mut self) -> Option<&mut Args> {
        self.0.as_mut().map(|state| &mut state.event.args)
    }
}

impl Drop for Pop {
    // Go: tracing/tracing.go:285 (the closure that ends a separate event) and
    // tracing/tracing.go:306 (the closure that ends a sampled event).
    fn drop(&mut self) {
        let Some(pop) = self.0.take() else {
            return;
        };
        let tr = pop.tracing;
        match pop.kind {
            PopKind::End { tid } => {
                tr.write('E', &pop.event, Some(tid), None);
            }
            PopKind::Sampled { start_time } => {
                let dur = micros(start_time.elapsed());
                let start_micros = micros(start_time.saturating_duration_since(tr.start_time));
                let interval_micros = micros(SAMPLE_INTERVAL);
                if interval_micros - start_micros % interval_micros <= dur {
                    tr.write('X', &pop.event, None, Some((start_micros, dur)));
                }
            }
        }
    }
}

// Go: tracing/tracing.go:367 traceThreadKeyFromArgs, :387 traceThreadKey.defaultThreadID,
// :394 traceThreadKey.displayName, :401 stableTraceThreadID
/// The name of the thread that shows an event with these args, and the id
/// that it gets if no other thread has it. `None` is the main thread.
// PORT: Go keys the threads by a struct (`traceThreadKey`). The name has all
// its parts, so it is the key here. Go writes the parts of the name into a
// streaming xxh3 hasher (seed 0); the hash of the name is the same. Go also
// hashes the name of a checker with a negative index, which no checker has.
fn trace_thread(args: &[(&'static str, Arg)]) -> Option<(String, i64)> {
    if let Some(Arg::Int(checker_id)) = find_arg(args, "checkerId") {
        let id = FIRST_SYNTHETIC_THREAD_ID + checker_id;
        return Some((format!("checker:{checker_id}"), id));
    }
    for key in TRACE_THREAD_ARG_KEYS {
        if let Some(Arg::Str(path)) = find_arg(args, key)
            && !path.is_empty()
        {
            let name = format!("file:{path}");
            let hash = xxhash_rust::xxh3::xxh3_64(name.as_bytes());
            let id = FIRST_FILE_THREAD_ID + (hash % FILE_THREAD_ID_HASH_RANGE) as i64;
            return Some((name, id));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Type tracer
// ---------------------------------------------------------------------------

// Go: tracing/tracing.go:485 typeTracer
// typeTracer is the per-checker tracer implementation
// PORT: Go keeps `*TracedType` values, an adapter of `*Type`; the port keeps
// the types.
pub struct TypeTracer {
    checker_index: usize,
    types_path: String,
    types: Mutex<Vec<TypeId>>,
}

impl TypeTracer {
    // Go: tracing/tracing.go:493 (*typeTracer).RecordType
    pub fn record_type(&self, t: TypeId) {
        self.types
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(t);
    }

    // Go: tracing/tracing.go:499 (*typeTracer).DumpTypes
    // PORT: Go reaches the checker through each type. Here the checker that
    // owns the types is passed in.
    pub fn dump_types(&self, checker: &mut Checker) -> Result<(), String> {
        // Copy the types slice under lock, then release so Display() calls during
        // buildTypeDescriptor don't deadlock when they create new types
        let types = self
            .types
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();

        if types.is_empty() {
            return Ok(());
        }

        let mut sb = String::new();
        let mut recursion_identity_map: FxHashMap<RecursionId, i64> = FxHashMap::default();
        for (i, &t) in types.iter().enumerate() {
            // Write opening bracket (no newline so type ID matches line number)
            sb.push_str(if i == 0 { "[" } else { ",\n" });
            write_type_descriptor(&mut sb, checker, t, &mut recursion_identity_map);
        }
        sb.push_str("]\n");

        write_file(&self.types_path, &sb)
    }
}

/// The body of the `for_each_checker_parallel` job that `stop_tracing` runs
/// on each checker thread.
fn dump_checker_types(index: usize, checker: &mut Checker) -> Result<(), String> {
    let Some(tracer) = checker.tracer else {
        return Ok(());
    };
    tracer
        .recorder
        .dump_types(checker)
        .map_err(|err| format!("failed to dump types for checker {index}: {err}"))
}

// Go: tracing/tracing.go:534 TypeDescriptor
/// Writes the fields of a type into its JSON object. An empty text, an empty
/// list and a nil type have no field (Go `omitzero`).
struct TypeFields<'a>(&'a mut String);

impl TypeFields<'_> {
    fn key(&mut self, key: &str) {
        let _ = write!(self.0, ",\"{key}\":");
    }

    fn int(&mut self, key: &str, value: i64) {
        self.key(key);
        append_int(self.0, value);
    }

    fn text(&mut self, key: &str, text: &str) {
        if !text.is_empty() {
            self.key(key);
            write_json_string(self.0, text);
        }
    }

    /// Go `if x != nil { desc.X = new(x.Id()) }`.
    fn id(&mut self, key: &str, t: TypeId) {
        if t.is_some() {
            self.int(key, i64::from(t.id()));
        }
    }

    // Go: tracing/tracing.go:726 mapTypeIds
    // Go: a nil type maps to 0, which is the id of nil.
    fn ids(&mut self, key: &str, types: &[TypeId]) {
        for (i, t) in types.iter().enumerate() {
            if i == 0 {
                self.key(key);
            }
            self.0.push(if i == 0 { '[' } else { ',' });
            append_int(self.0, i64::from(t.id()));
        }
        if !types.is_empty() {
            self.0.push(']');
        }
    }

    // Go: tracing/tracing.go:739 getLocation, :569 Location, :576 LineAndChar
    /// The place of a node: its file, and its start and end with lines and
    /// characters that start at 1.
    fn location(&mut self, key: &str, node: Node) {
        if node.is_nil() {
            return;
        }
        let file = get_source_file_of_node(node);
        if file.is_nil() {
            return;
        }
        self.key(key);
        self.0.push_str("{\"path\":");
        let path = crate::frontend::tspath::to_path(source_file_file_name(file), "", false);
        write_json_string(self.0, path.as_str());
        let start = get_token_pos_of_node(node, file, false);
        for (name, pos) in [("start", start), ("end", node.end())] {
            let (line, character) = get_ecma_line_and_utf16_character_of_position(file, pos);
            let (line, character) = (line + 1, character + 1);
            let _ = write!(
                self.0,
                ",\"{name}\":{{\"line\":{line},\"character\":{character}}}"
            );
        }
        self.0.push('}');
    }
}

// Go: tracing/tracing.go:581 (*typeTracer).buildTypeDescriptor
// PORT: Go fills a `TypeDescriptor` and marshals it. This writes the fields
// at once, in the same order. Go reads the type through the `TracedType`
// adapter (checker/tracer.go). The adapter methods are inlined here, each
// marked with its Go name.
fn write_type_descriptor(
    out: &mut String,
    checker: &mut Checker,
    t: TypeId,
    recursion_identity_map: &mut FxHashMap<RecursionId, i64>,
) {
    let (flags, object_flags, symbol) = (t.flags(), t.object_flags(), t.symbol());
    let is_object = |object_flag: ObjectFlags| {
        flags.intersects(TypeFlags::OBJECT) && object_flags.intersects(object_flag)
    };
    // Go: checker/tracer.go:97 AliasSymbol
    let alias = t.alias();
    // prefer aliasSymbol, matching TypeScript's `aliasSymbol ?? symbol`
    let name_symbol = if alias.symbol().is_some() {
        alias.symbol()
    } else {
        symbol
    };

    // Go: checker/tracer.go:81 Id
    let _ = write!(out, "{{\"id\":{}", t.id());
    let mut fields = TypeFields(out);

    // Go: checker/tracer.go:111 IntrinsicName
    if flags.intersects(TypeFlags::INTRINSIC) && t.kind() == TypeKind::Intrinsic {
        fields.text("intrinsicName", t.name().as_str());
    }

    // Symbol name - escape the internal symbol name prefix for valid JSON
    if name_symbol.is_some() {
        let name = escape_all_internal_symbol_names(&go_symbol_name(name_symbol));
        fields.text("symbolName", &name);
    }

    // Assign a unique integer token per recursion identity, matching TypeScript's behavior.
    // This lets trace analysis tools detect which types share the same recursion identity.
    // Go: checker/tracer.go:325 RecursionIdentity
    // PORT: Go `getRecursionIdentity(t).value` is never nil, so every type
    // gets a token.
    let identity = checker.get_recursion_identity(t);
    let next_token = recursion_identity_map.len() as i64;
    let token = *recursion_identity_map.entry(identity).or_insert(next_token);
    fields.int("recursionId", token);

    // Go: checker/tracer.go:314 IsTuple
    if object_flags.intersects(ObjectFlags::TUPLE) {
        fields.0.push_str(",\"isTuple\":true");
    }

    // Go: checker/tracer.go:121 UnionTypes
    if flags.intersects(TypeFlags::UNION) {
        fields.ids("unionTypes", &t.as_union_type().types());
    }

    // Go: checker/tracer.go:128 IntersectionTypes
    if flags.intersects(TypeFlags::INTERSECTION) {
        fields.ids("intersectionTypes", &t.as_intersection_type().types());
    }

    // Go: checker/tracer.go:104 AliasTypeArguments
    if alias.is_some() {
        fields.ids("aliasTypeArguments", &alias.type_arguments());
    }

    // Index type (keyof)
    // Go: checker/tracer.go:135 IndexType
    if flags.intersects(TypeFlags::INDEX) {
        fields.id("keyofType", t.as_index_type().target());
    }

    // Go: checker/tracer.go:146 IndexedAccessObjectType and :157 IndexedAccessIndexType
    if flags.intersects(TypeFlags::INDEXED_ACCESS) {
        let data = t.as_indexed_access_type();
        fields.id("indexedAccessObjectType", data.object_type());
        fields.id("indexedAccessIndexType", data.index_type());
    }

    // Go: checker/tracer.go:89 IsConditional and :168-:210 Conditional*Type
    if flags.intersects(TypeFlags::CONDITIONAL) {
        let data = t.as_conditional_type();
        fields.id("conditionalCheckType", data.check_type());
        fields.id("conditionalExtendsType", data.extends_type());
        // ConditionalTrueType and ConditionalFalseType can be -1: unresolved
        // conditional branches are serialized as -1, matching TypeScript's behavior.
        for (key, branch) in [
            ("conditionalTrueType", data.resolved_true_type()),
            ("conditionalFalseType", data.resolved_false_type()),
        ] {
            let branch = checker.get(branch);
            let resolved = branch.is_some();
            fields.int(key, if resolved { i64::from(branch.id()) } else { -1 });
        }
    }

    // Go: checker/tracer.go:212 SubstitutionBaseType and :223 SubstitutionConstraintType
    if flags.intersects(TypeFlags::SUBSTITUTION) {
        let data = t.as_substitution_type();
        fields.id("substitutionBaseType", data.base_type());
        fields.id("constraintType", data.constraint());
    }

    // Go: checker/tracer.go:234 ReferenceTarget, :245 ReferenceTypeArguments
    // and :252 ReferenceNode
    if is_object(ObjectFlags::REFERENCE) {
        let data = t.as_type_reference();
        fields.id("instantiatedType", data.target());
        fields.ids(
            "typeArguments",
            &checker.get(data.resolved_type_arguments()),
        );
        fields.location("referenceLocation", data.node());
    }

    // Go: checker/tracer.go:259-:290 ReverseMapped*Type
    if is_object(ObjectFlags::REVERSE_MAPPED) {
        let data = t.as_reverse_mapped_type();
        fields.id("reverseMappedSourceType", data.source());
        fields.id("reverseMappedMappedType", data.mapped_type());
        fields.id("reverseMappedConstraintType", data.constraint_type());
    }

    // Go: checker/tracer.go:292 EvolvingArrayElementType and :303 EvolvingArrayFinalType
    if is_object(ObjectFlags::EVOLVING_ARRAY) {
        let data = t.as_evolving_array_type();
        fields.id("evolvingArrayElementType", data.element_type());
        fields.id(
            "evolvingArrayFinalType",
            data.final_array_type().published(),
        );
    }

    // Pattern (destructuring)
    // Go: checker/tracer.go:318 Pattern
    if let Some(pattern) = checker.tables.pattern_for_type.get(t) {
        fields.location("destructuringPattern", pattern);
    }

    if name_symbol.is_some()
        && let Some(&declaration) = name_symbol.declarations().first()
    {
        fields.location("firstDeclaration", declaration);
    }

    // Go: checker/tracer.go:85 FormatFlags
    // `flags` has no `omitzero`: Go writes it always (a nil slice as `[]`).
    fields.key("flags");
    fields.0.push('[');
    for (i, flag) in format_type_flags(flags).iter().enumerate() {
        if i > 0 {
            fields.0.push(',');
        }
        write_json_string(fields.0, flag);
    }
    fields.0.push(']');

    fields.text("display", &display(checker, t, flags, object_flags));
    fields.0.push('}');
}

// Go: checker/tracer.go:329 Display
// Compute display text for types where it's valuable for trace analysis.
// TypeScript only does this for Anonymous|Literal types, but we extend to
// unions, intersections, and template literals since they often lack
// firstDeclaration and the display text helps identify them.
// Incomplete types during tracing can cause panics, which we intentionally
// suppress (returning ""), matching TypeScript's try/catch around typeToString.
// PORT: Go `recover()` is `catch_unwind`. An unported path reached here
// still counts in the unported report.
fn display(
    checker: &mut Checker,
    t: TypeId,
    flags: TypeFlags,
    object_flags: ObjectFlags,
) -> String {
    if object_flags.intersects(ObjectFlags::ANONYMOUS)
        || flags.intersects(
            TypeFlags::LITERAL
                | TypeFlags::TEMPLATE_LITERAL
                | TypeFlags::UNION
                | TypeFlags::INTERSECTION,
        )
    {
        let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            checker.type_to_string_exported(t)
        }))
        .unwrap_or_default();
        if flags.intersects(TypeFlags::STRING_LITERAL) {
            let value = checker.get_string_literal_value(t);
            if let Some(name) = crate::binder::go_private_name_of_text(value) {
                // The text has an escape for the prefix.
                let rest = |name: &str| name.replacen(INTERNAL_SYMBOL_NAME_PREFIX, "", 1);
                return text.replace(&rest(value), &rest(&name));
            }
        }
        return text;
    }
    String::new()
}

// ---------------------------------------------------------------------------
// Checker tracer
// ---------------------------------------------------------------------------

// Go: checker/tracer.go:13 Tracer
// Tracer records types and trace events during type checking. A None
// `Checker::tracer` is the Go nil `*Tracer`, so call sites use
// `if let Some(tr) = self.tracer` to gate work that only matters under
// --generateTrace.
#[derive(Clone, Copy)]
pub struct Tracer {
    tracing: &'static Tracing,
    recorder: &'static TypeTracer,
    checker_index: usize,
}

// Go: checker/tracer.go:21 NewTracer
// NewTracer creates a Tracer for the given checker index that records both
// type-creation events and trace events through the provided tracing session.
#[must_use]
pub fn new_tracer(tr: &'static Tracing, checker_index: usize) -> Tracer {
    Tracer {
        tracing: tr,
        recorder: tr.new_type_tracer(checker_index),
        checker_index,
    }
}

/// The tracer of a new checker: Go compiler/checkerpool.go:104 makes one
/// when the pool has a tracing session, and nil otherwise.
#[must_use]
pub fn new_checker_tracer(checker_index: usize) -> Option<Tracer> {
    get().map(|tr| new_tracer(tr, checker_index))
}

impl Tracer {
    // Go: checker/tracer.go:25 (*Tracer).RecordType
    pub fn record_type(self, t: TypeId) {
        self.recorder.record_type(t);
    }

    // Go: checker/tracer.go:29 (*Tracer).Push
    // PORT: Go adds "checkerId" to a copy of the args for a sampled event,
    // and to the caller's map for the "B" and "E" events of a separate one.
    // Both end with the same args plus "checkerId"; the `Pop` owns them.
    pub fn push(
        self,
        phase: Phase,
        name: &'static str,
        mut args: Args,
        separate_begin_and_end: bool,
    ) -> Pop {
        args.push(("checkerId", Arg::Int(self.checker_index as i64)));
        self.tracing.push(phase, name, args, separate_begin_and_end)
    }

    // Go: checker/tracer.go:45 (*Tracer).Instant
    pub fn instant(self, phase: Phase, name: &'static str, mut args: Args) {
        args.push(("checkerId", Arg::Int(self.checker_index as i64)));
        self.tracing.instant(phase, name, args);
    }
}

// ---------------------------------------------------------------------------
// execute/tsc.go helpers
// ---------------------------------------------------------------------------

// Go: execute/tsc.go:28 startTracingIfNeeded
// PORT: Go prints the warning to `sys.Writer()` and returns the session.
// The session is the process global here, and the warning text (with its
// newline) is returned for the caller to print. `testing` is Go
// `testing != nil`.
pub fn start_tracing_if_needed(
    config: &crate::frontend::tsoptions::ParsedCommandLine,
    testing: bool,
) -> Option<String> {
    let trace_dir = &config.compiler_options().generate_trace;
    if trace_dir.is_empty() {
        return None;
    }
    let mut config_file_path = "";
    if let Some(config_file) = &config.config_file {
        if config_file.source_file.is_some() {
            config_file_path = source_file_file_name(config_file.source_file);
        }
    }
    match start_tracing(trace_dir, config_file_path, testing) {
        Ok(_) => None,
        Err(err) => Some(format!("Warning: Failed to start tracing: {err}\n")),
    }
}

// Go: execute/tsc.go:44 stopTracing
// PORT: the warning text is returned, as for `start_tracing_if_needed`.
// Call it on the thread that loaded the program (it reaches the checkers).
pub fn stop_tracing() -> Option<String> {
    let tr = get()?;
    match tr.stop_tracing() {
        Ok(()) => None,
        Err(err) => Some(format!("Warning: Failed to stop tracing: {err}\n")),
    }
}

// ---------------------------------------------------------------------------
// JSON and file helpers
// ---------------------------------------------------------------------------

// Go: go-json-experiment jsonwire.AppendQuote with the default flags: only
// `"`, `\` and control characters are escaped (no HTML or JS escaping).
// PORT: Go `internal/json` marshals with `AllowInvalidUTF8`, so each byte
// that is not valid UTF-8 becomes U+FFFD. `s` is the port form of a Go
// string (see `scanner_util::GO_STRING_MARKER`), and
// `json::append_json_quote` does that replacement.
fn write_json_string(out: &mut String, s: &str) {
    crate::frontend::json::append_json_quote(out, s);
}

// Go: `tr.fs.WriteFile`, where `tr.fs` is `sys.FS()`: vfs/osvfs/os.go:206
// WriteFile, or the test file system in a test process.
// PORT: `osvfs_fs()` is the file system of the calling thread: the OS one,
// or the test one when a test process installs an OS override
// (`osvfs::install_os_override`). The error text is Go `err.Error()`.
fn write_file(path: &str, content: &str) -> Result<(), String> {
    crate::frontend::vfs::osvfs_fs()
        .write_file(path, content)
        .map_err(|err| fs_error_text(&err))
}

// Go: `tr.fs.AppendFile` (vfs/osvfs/os.go:210 AppendFile); see
// `write_file`.
fn append_file(path: &str, content: &str) -> Result<(), String> {
    crate::frontend::vfs::osvfs_fs()
        .append_file(path, content)
        .map_err(|err| fs_error_text(&err))
}
