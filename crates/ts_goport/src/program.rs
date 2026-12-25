//! Go `compiler` package: Program, checker pool, diagnostics pipeline.
//!
//! The graph (files, parse trees, module resolution) comes from the Go
//! frontend loader (`go_frontend`). This file has the Go `Program` methods
//! as free functions, the Go checker pool and the tsc diagnostics pipeline
//! and non-pretty formatter.
//!
//! Use: `let program = load(config_path); bind_all();` then the diagnostics
//! functions below. `load` installs the program for the process; the
//! loading thread also keeps the frontend program and the checker pool.
//!
//! A multi-program process (watch, language server, tests) loads program
//! versions with `try_load_version` and `update_program_version`, reads one
//! inside `core::enter_program`, and frees its checker pool with
//! `release_program`. The loading thread keeps the frontend program and the
//! checker pool of each version, by program id.

use crate::checker::worker::{forget_ended_checkers, free_ended_checkers};
use crate::execute::tsc::compile::CompileTimes;
use crate::frontend::compiler::json_file_may_be_emitted;
use crate::frontend::parser::ExternalModuleIndicatorOptions;
use crate::frontend::tspath::{self, Path};
use crate::gostd::{Context, context};
use crate::modulespecifiers::host::{Lookups, use_lookups, with_lookups};
use crate::prelude::*;
use crate::switch::{OfThreads, Threads};
use goport_cell::once::OnceLock;
use goport_cell::store_only::{HAS_STORE, StoreOnly};
use std::borrow::Cow;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(not(target_family = "wasm"))]
use std::{
    collections::VecDeque,
    sync::{Condvar, MutexGuard},
    time::Duration,
};

mod fast_check;
mod file_jobs;
mod file_queue;
mod go_frontend;
#[cfg(not(target_family = "wasm"))]
mod second_check;
use file_jobs::run_file_jobs;
pub(crate) use file_jobs::{
    plan_emit, print_files, run_as_statement, run_on_workers, start_planned_emit,
};
pub mod ls_program;
#[cfg(not(target_family = "wasm"))]
use second_check::SecondCheck;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Go `module.PackageId`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PackageId {
    pub name: String,
    pub sub_module_name: String,
    pub version: String,
    pub peer_dependencies: String,
}

/// Go `module.ResolvedModule`.
#[derive(Clone, Default)]
pub struct ResolvedModule {
    pub resolved_file_name: String,
    /// ts#64159 (Go N' module/types.go:90 `ResolvedPath`): the path of
    /// `resolved_file_name`, made by the resolver that gave the answer.
    /// Empty when nothing resolved, as in Go: a lookup by it then misses.
    pub resolved_path: tspath::Path,
    pub original_path: String,
    pub extension: String,
    pub resolved_using_ts_extension: bool,
    /// #4712: the resolution used a content mapper extension (Go
    /// `ResolvedUsingExtraExtensions`).
    pub resolved_using_extra_extensions: bool,
    pub package_id: PackageId,
    pub is_external_library_import: bool,
    // ts#64638 (Go N' module/types.go:96): the API's module resolver
    // (static or callback) gave this resolution, not the disk layout.
    pub is_custom_resolution: bool,
    pub alternate_result: String,
    pub resolution_diagnostics: Vec<Diagnostic>,
    /// ts#65047 (module/types.go:101): a file found during a failed resolution that was skipped
    /// because its content mapper extension is outside every mapper's include.
    pub unclaimed_content_mapper_file: String,
}

impl ResolvedModule {
    // Go: module/types.go IsResolved
    #[must_use]
    pub fn is_resolved(&self) -> bool {
        !self.resolved_file_name.is_empty()
    }
}

/// Go `*tsoptions.ParsedCommandLine` for a resolved project reference.
#[derive(Clone)]
pub struct ResolvedProjectReference {
    compiler_options: Arc<CompilerOptions>,
    common_source_directory: String,
}

impl ResolvedProjectReference {
    /// A copy of the parts of a referenced project's command line that the
    /// checker reads.
    pub(crate) fn new(
        compiler_options: Arc<CompilerOptions>,
        common_source_directory: String,
    ) -> Self {
        ResolvedProjectReference {
            compiler_options,
            common_source_directory,
        }
    }

    // Go: tsoptions/parsedcommandline.go CompilerOptions
    #[must_use]
    pub fn compiler_options(&self) -> &CompilerOptions {
        &self.compiler_options
    }

    // Go: tsoptions/parsedcommandline.go:189 (*ParsedCommandLine).CommonSourceDirectory
    #[must_use]
    pub fn common_source_directory(&self) -> &str {
        &self.common_source_directory
    }
}

/// Go `tsoptions.SourceOutputAndProjectReference`.
#[derive(Clone)]
pub struct SourceOutputAndProjectReference {
    pub source: String,
    pub output_dts: String,
    /// PORT: Go shares one `*ParsedCommandLine` between the entries of a
    /// referenced project, so this is an `Arc`.
    pub resolved: Arc<ResolvedProjectReference>,
}

/// The threads that join the workers of the checker pools that
/// `shut_down_in_background` stopped, except those that had ended at the
/// last stop (`wait_for_background_releases`).
static BACKGROUND_STOPS: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

/// Waits until the checker workers of each program released in the
/// background (`release_program_in_background`) have ended, so the tables
/// and file versions that only they held are freed. A test reads the file
/// version counts after it (`goport_watch`).
pub fn wait_for_background_releases() {
    let reapers = std::mem::take(
        &mut *BACKGROUND_STOPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    );
    for reaper in reapers {
        let _ = reaper.join();
    }
}

/// Go `checkerPool` (compiler pool). Checkers are created on first use.
/// Each checker lives on its own worker thread; the pool holds the job
/// queue of each worker. Only the loading thread has pools, one for each
/// program version (`POOLS`).
struct CheckerPool {
    /// Before `workers`, because the process exit drops the pool: it must
    /// detach the threads while they wait for a job. The end of `workers`
    /// ends them, and glibc `pthread_detach` reads the memory of a thread
    /// that frees its stack at that moment (SIGSEGV).
    #[cfg(not(target_family = "wasm"))]
    threads: Vec<std::thread::JoinHandle<()>>,
    #[cfg(not(target_family = "wasm"))]
    workers: Vec<goport_cell::channel::Sender<Job>>,
    /// wasm has one thread: the checkers stay on the loading thread, and
    /// each job runs when it is sent (`send_thread_job`).
    #[cfg(target_family = "wasm")]
    checkers: Vec<InlineChecker>,
    /// The program's emit pool (`emit_pool_sender`). It stops with the
    /// checkers. wasm has none.
    #[cfg(not(target_family = "wasm"))]
    emit: Option<EmitPool>,
    /// Fast mode: the split for the first check pass, until it starts.
    split: Option<fast_check::Split>,
    /// Fast mode: the first check pass.
    pass: Option<OfThreads<fast_check::Pass>>,
    /// The first check pass until it starts, when it is made before.
    next_pass: Option<fast_check::Pass>,
    /// The checkers are workers of a store (`checker/worker.rs`).
    store: StoreOnly<StoreAnswers>,
}

/// What the pool of a store knows from jobs that have ended.
#[derive(Default)]
struct StoreAnswers {
    /// With `noEmitOnError`: the answers of `check_file_of_program`. The emit
    /// asks for them again.
    checked: FxHashMap<Node, Vec<Diagnostic>>,
    /// The global diagnostics that the jobs after the check found.
    late_globals: Vec<Diagnostic>,
}

impl CheckerPool {
    /// Stops the workers: each drops its checker and frees its synthetic
    /// nodes, then it closes their job queues and
    /// waits for each thread to end, so their allocations are freed on return.
    fn shut_down(self) {
        for thread in self.stop() {
            // A job panic stays in its job result, so a worker ends normally.
            let _ = thread.join();
        }
    }

    /// `shut_down` without the wait: the workers drop their checkers, free
    /// their synthetic nodes and end while the
    /// caller goes on. Only `wait_for_background_releases` waits for them;
    /// at process exit a worker that is still freeing just stops.
    fn shut_down_in_background(self) {
        let threads = self.stop();
        if threads.is_empty() || cfg!(target_family = "wasm") {
            return;
        }
        // A thread joins the workers, so each worker stack is freed when the
        // worker ends (as with a detached thread), and
        // `wait_for_background_releases` can wait for the joins.
        let reaper = std::thread::spawn(crate::core::thread_main(move || {
            for thread in threads {
                // A job panic stays in its job result, so a worker ends
                // normally.
                let _ = thread.join();
            }
        }));
        let mut reapers = BACKGROUND_STOPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        reapers.retain(|reaper| !reaper.is_finished());
        reapers.push(reaper);
    }

    /// Sends each worker the job that drops its checker and frees its
    /// synthetic nodes, closes the job queues and
    /// returns the worker threads, with the threads of the emit pool.
    #[cfg(not(target_family = "wasm"))]
    fn stop(self) -> Vec<std::thread::JoinHandle<()>> {
        let CheckerPool {
            workers,
            mut threads,
            emit,
            store,
            ..
        } = self;
        // A pool that only ends with the process forgets its checkers and
        // synthetic nodes (see `create_checkers`);
        // a released program frees them here.
        let heaps = Arc::new((Mutex::new(workers.len()), Condvar::new()));
        for worker in &workers {
            let heap = store.is_some().then(|| HeapInUse(Arc::clone(&heaps)));
            let _ = worker.send(Box::new(move || {
                heap.map(HeapInUse::end_all);
                free_ended_checkers();
                drop(WORKER_CHECKER.with(|slot| slot.borrow_mut().take()));
                free_synthetic_nodes();
                WORKER_RELEASED.with(|released| released.set(true));
            }));
        }
        drop(workers);
        if let Some(EmitPool {
            sender,
            threads: emit,
        }) = emit
        {
            drop(sender);
            threads.extend(emit);
        }
        threads
    }

    /// wasm: drops each checker. Its synthetic nodes are in the loading
    /// thread's arena, which keeps them until the process (the wasm
    /// instance) ends.
    #[cfg(target_family = "wasm")]
    fn stop(self) -> Vec<std::thread::JoinHandle<()>> {
        drop(self.checkers);
        Vec::new()
    }
}

/// A worker of a store, which can use the heaps of all others. The number of
/// them is behind the lock.
#[cfg(not(target_family = "wasm"))]
struct HeapInUse(Arc<(Mutex<usize>, Condvar)>);

#[cfg(not(target_family = "wasm"))]
impl HeapInUse {
    /// This worker does no more work. Waits until that is true for all.
    fn end_all(self) {
        let workers = Arc::clone(&self.0);
        drop(self);
        let (count, ended) = &*workers;
        let count = count.lock().unwrap_or_else(PoisonError::into_inner);
        drop(ended.wait_while(count, |count| *count > 0));
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for HeapInUse {
    fn drop(&mut self) {
        let (count, ended) = &*self.0;
        *count.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        ended.notify_all();
    }
}

/// PORT: not in Go. The emit pool of a program: threads with no checker that
/// run the JS parts that make no checker call
/// (`emitter::js_emit_needs_checker`), and print the files that the checker
/// threads transform (`program_emit`). Go runs every file's emit on its own
/// goroutine (`Program.Emit` queues one task per file on a `core.WorkGroup`)
/// and locks the checker only for each resolver call. A Rust checker stays on
/// its thread, so the transforms that call it stay there.
///
/// Each thread starts from a `WorkerSeed`, like a checker worker.
#[cfg(not(target_family = "wasm"))]
struct EmitPool {
    /// Before `sender`, as in `CheckerPool`.
    threads: Vec<std::thread::JoinHandle<()>>,
    sender: EmitPoolSender,
}

/// The jobs that wait for a thread of an emit pool.
#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
struct JobQueue {
    state: Mutex<JobQueueState>,
    /// A job came, or the queue closed.
    changed: Condvar,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
struct JobQueueState {
    jobs: VecDeque<Job>,
    closed: bool,
}

#[cfg(not(target_family = "wasm"))]
impl JobQueue {
    fn state(&self) -> MutexGuard<'_, JobQueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for the next job. `None`: the queue is closed and empty.
    fn next(&self) -> Option<Job> {
        let mut state = self
            .changed
            .wait_while(self.state(), |state| state.jobs.is_empty() && !state.closed)
            .unwrap_or_else(PoisonError::into_inner);
        state.jobs.pop_front()
    }
}

/// The senders share it. The last one closes the queue.
#[cfg(not(target_family = "wasm"))]
struct JobQueueCloser(Arc<JobQueue>);

#[cfg(not(target_family = "wasm"))]
impl Drop for JobQueueCloser {
    fn drop(&mut self) {
        self.0.state().closed = true;
        self.0.changed.notify_all();
    }
}

/// Sends jobs to the emit pool of a program, from any thread. The threads of
/// the pool end when every sender is gone and no job is left.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone)]
pub struct EmitPoolSender {
    queue: Arc<JobQueueCloser>,
    /// Each sender and each job holds the token. `send_checker_barrier` puts
    /// a value in it and gives the pool a new one, so the value drops when
    /// the emits that started before have ended.
    token: Arc<PoolToken>,
}

/// The values that drop with the last holder of a token
/// (`EmitPoolSender::token`).
#[cfg(not(target_family = "wasm"))]
#[derive(Default)]
struct PoolToken(Mutex<Vec<Box<dyn Send>>>);

#[cfg(not(target_family = "wasm"))]
impl EmitPoolSender {
    /// Sends `f`, behind the jobs that wait. It must not use a checker.
    pub fn send<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> EmitPoolJob<R> {
        self.send_job(f, VecDeque::push_back)
    }

    /// `send`, in front of the jobs that wait.
    pub fn send_first<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> EmitPoolJob<R> {
        self.send_job(f, VecDeque::push_front)
    }

    fn send_job<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
        push: fn(&mut VecDeque<Job>, Job),
    ) -> EmitPoolJob<R> {
        let (sender, receiver) = goport_cell::channel::channel();
        let token = Arc::clone(&self.token);
        let job: Job = Box::new(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            let _ = sender.send(result);
            drop(token);
        });
        let queue = &self.queue.0;
        push(&mut queue.state().jobs, job);
        queue.changed.notify_one();
        EmitPoolJob(receiver)
    }
}

/// The most threads of an emit pool.
const MAX_EMIT_THREADS: usize = 32;

/// The threads of a new emit pool of the current program: one per core (Go
/// runs the emit on GOMAXPROCS goroutines), at most `MAX_EMIT_THREADS`, but
/// 0 (no pool) when the cores are not more than the checkers. With no spare
/// core the pool only competes with the checker threads, and each d.ts part
/// loses the caches that its JS part warmed (effect at 4 cores and 4
/// checkers: +1.6% wall, +30 MiB). When the process may run on
/// `WIDE_CORES` CPUs or more and they hold SMT siblings (fewer physical
/// cores than CPUs), the pool gets the physical cores that the checkers do
/// not use. The programs that `tsc -b` compiles at the same time share these
/// threads (`share_emit_threads`). `GOPORT_EMIT_THREADS` sets the count at any
/// core count (same maximum); 0 turns the pool off, so every emit runs on the
/// checker threads. `set_emit_threads` goes before it.
// PERF (perf11 effecttail E9, dbook, effect emit, perf10 release tsgo, 30
// paired rounds): at 32 threads (16 cores) a pool of 12 took 0.95% and
// 1.25% less wall time than 32 (-7 to -9 ms, peak RSS -29 MiB); the 32
// pool threads shared cores and L3 with the checkers. At 16 threads on 16
// cores 12 was neutral, so the rule leaves CPUs without siblings alone.
// perf10 found a pool of 4 17 ms faster on mini-743d (16 threads, 8 cores).
fn emit_thread_count() -> usize {
    // wasm has one thread.
    if cfg!(target_family = "wasm") {
        return 0;
    }
    set_emit_thread_count()
        .unwrap_or_else(|| {
            let cores = available_cores();
            let checkers = checker_count();
            if cores <= checkers {
                return 0;
            }
            let programs = EMIT_PROGRAMS.load(Ordering::Relaxed);
            if cores >= WIDE_CORES
                && let Some(physical) = physical_core_count()
                && physical < cores
            {
                return physical.saturating_sub(checkers).div_ceil(programs);
            }
            cores.div_ceil(programs)
        })
        .min(MAX_EMIT_THREADS)
}

/// The thread count that `set_emit_threads` or `GOPORT_EMIT_THREADS` sets.
fn set_emit_thread_count() -> Option<usize> {
    match SET_EMIT_THREADS.load(Ordering::Relaxed) {
        usize::MAX => crate::read_once!(Option<usize>, {
            crate::switch::var("GOPORT_EMIT_THREADS").and_then(|value| value.parse::<usize>().ok())
        }),
        count => Some(count),
    }
}

/// True when `files` are all files of a small program that `tsc -b` compiles beside
/// others: its checker threads emit them in less time than an emit pool takes
/// to start.
// PERF: 200 projects with 6 files each 1.24 s with the pools and 1.14 s without, 20
// projects with 40 files each (13,000 nodes) 153 and 148 ms.
pub fn is_small_emit(files: &[Node]) -> bool {
    let nodes = files.iter().map(|&file| source_file_info(file).node_count);
    EMIT_PROGRAMS.load(Ordering::Relaxed) > 1
        && set_emit_thread_count().is_none()
        && nodes.sum::<usize>() < 20_000
}

/// What `set_emit_threads` set. `usize::MAX`: nothing.
static SET_EMIT_THREADS: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Sets the thread count of the emit pools that this process makes from now
/// on, as `GOPORT_EMIT_THREADS` does. `None`: the default. tsgo sets 0 under
/// a memory limit, and tests set it.
pub fn set_emit_threads(count: Option<usize>) {
    SET_EMIT_THREADS.store(count.unwrap_or(usize::MAX), Ordering::Relaxed);
}

/// The programs that share the threads of `emit_thread_count`.
static EMIT_PROGRAMS: AtomicUsize = AtomicUsize::new(1);

/// The emit pools that this process makes from now on share the default
/// thread count with the pools of `programs` programs in total. So `tsc -b`
/// needs about as many threads as `tsc -p`, also under a process limit.
pub fn share_emit_threads(programs: usize) {
    EMIT_PROGRAMS.store(programs.max(1), Ordering::Relaxed);
}

/// Makes the emit pool of the current program with `count` threads.
#[cfg(not(target_family = "wasm"))]
fn create_emit_pool(count: usize) -> EmitPool {
    let queue: Arc<JobQueue> = Arc::default();
    let threads = (0..count)
        .map(|index| {
            let seed = WorkerSeed::take();
            let queue = Arc::clone(&queue);
            crate::core::GoThread::new()
                .name(format!("emit-{index}"))
                .stack_size(crate::gostd::stack::max_stack_size())
                .spawn(move || {
                    seed.install();
                    while let Some(job) = queue.next() {
                        job();
                    }
                })
        })
        .collect();
    EmitPool {
        sender: EmitPoolSender {
            queue: Arc::new(JobQueueCloser(queue)),
            token: Arc::default(),
        },
        threads,
    }
}

/// True when this emit can use the emit pool: the pool is on
/// (`emit_thread_count`), the program is not `--singleThreaded` (Go's
/// single-threaded work group runs the emits last-queued-first on one
/// goroutine), no trace is written (a trace keeps each file's emit events
/// on one thread, as today), and the caller is not a checker thread.
/// Only the compile path emits through `program_emit`; the language server
/// does not.
pub fn emit_pool_enabled() -> bool {
    emit_thread_count() > 0
        && !single_threaded()
        && crate::tracing::get().is_none()
        && worker_index().is_none()
}

/// Where the result of a job on the emit pool arrives (`EmitPoolSender`).
pub struct EmitPoolJob<R>(JobReceiver<R>);

impl<R: 'static> EmitPoolJob<R> {
    /// Waits for the job. `Err` holds the payload of its panic.
    pub fn join(self) -> std::thread::Result<R> {
        #[cfg(not(target_family = "wasm"))]
        return self.0.recv().expect("emit thread stopped");
        #[cfg(target_family = "wasm")]
        Ok(self.0.0)
    }
}

/// The sender of the emit pool of the current program. The first call makes
/// the pool (and the checker pool, which binds the program) with one thread
/// for each of `files` files, up to `emit_thread_count`. Loading thread only.
#[cfg(not(target_family = "wasm"))]
pub fn emit_pool_sender(files: usize) -> EmitPoolSender {
    with_pool(|pool| {
        let emit = pool
            .emit
            .get_or_insert_with(|| create_emit_pool(emit_thread_count().min(files).max(1)));
        emit.sender.clone()
    })
}

/// Work for one checker worker. It runs on the worker thread, where
/// `with_checker_at` reaches that worker's checker.
type Job = Box<dyn FnOnce() + Send>;

/// The result of a job, or the payload of its panic.
type JobResult<R> = std::thread::Result<R>;

/// Where the result of a job arrives (`send_thread_job`, `job_result`).
#[cfg(not(target_family = "wasm"))]
type JobReceiver<R> = goport_cell::channel::Receiver<JobResult<R>>;

/// wasm: the result of a job, which ran when it was sent
/// (`send_thread_job`). With no channel, the module has no channel code
/// for each result type.
#[cfg(target_family = "wasm")]
pub struct JobReceiver<R>(R);

/// Waits for the result of a job (native), or takes it (wasm).
fn job_result<R: 'static>(receiver: JobReceiver<R>) -> JobResult<R> {
    #[cfg(not(target_family = "wasm"))]
    return receiver.recv().expect("checker thread stopped");
    #[cfg(target_family = "wasm")]
    Ok(receiver.0)
}

/// Program-level state that `GoProgram` does not hold. One per program
/// version, in `GoProgram::state`; read it with `state()`. It is leaked with
/// its `GoProgram`, so it holds only small values: its strings are interned
/// (`Name`), one copy per distinct value. The per-version tables are in
/// `VersionTables` (`with_tables`), which a release frees.
pub(crate) struct ProgramState {
    cwd: &'static str,
    use_case_sensitive_file_names: bool,
    /// Go `Program.CommonSourceDirectory`. The Go frontend sets it when it
    /// builds the program; an alias resolver program has none.
    common_source_directory: Option<&'static str>,
    /// True for the program of an autoimport alias resolver
    /// (`new_alias_resolver_program`). Its resolver is in `ALIAS_RESOLVERS`.
    alias_resolver: bool,
    tables: TablesSlot,
}

/// The per-version program tables. Read the ones of the current program
/// with `with_tables`.
// PORT: Go frees them with the program. `GoProgram` and `ProgramState`
// stay leaked (checker code holds `&'static` borrows of them), so the
// tables are behind an `Arc` that `release_program` drops.
pub(crate) struct VersionTables {
    /// Go `Program.SourceFiles()`.
    source_files: Vec<Node>,
    /// Keeps the freeable files of an alias resolver program alive. The files
    /// of a frontend program are in `go`.
    _kept_files: Vec<Arc<SourceFile>>,
    /// Checker index for each file index (Go `fileAssociations`). Set when
    /// the checker pool is made. Only the check pass of fast mode
    /// (`fast_check`) and `restart_checkers` change an entry; Go never does.
    file_associations: OnceLock<Vec<AtomicUsize>>,
    /// Fast mode: the checker of each file in Go. Not in Go.
    go_split: ls_program::GoSplit,
    /// `go_split` by file index, with the place of the file in the program
    /// (`place_in_go`).
    places_in_go: OnceLock<Vec<(usize, usize)>>,
    /// As `places_in_go`, for Go with more checkers (`line_before`). None when
    /// the lines are the ones of `places_in_go`.
    places_in_lines: OnceLock<Option<Vec<(usize, usize)>>>,
    /// `is_small_program`.
    is_small: OnceLock<bool>,
    /// `has_rare_import`.
    rare_imports: OnceLock<FxHashSet<Node>>,
    /// Go `Program.declarationDiagnosticCache`.
    declaration_diagnostic_cache: Mutex<DeclarationDiagnostics>,
    /// In a program with a store: see `file_jobs::plan_emit`.
    planned_emit: Mutex<file_jobs::PlannedEmit>,
    /// The file system answers of Go `p.Host().FS()`, a `cachedvfs.FS`
    /// (compiler/host.go:52), that worker threads read
    /// (`go_frontend::file_exists`). Only its `file_exists` part is used.
    /// Each version has its own: Go watch gives each build a new host cache
    /// (execute/watcher.go:431 and :462 `cachedvfs.From`).
    host_fs_cache: crate::modulespecifiers::host::HostFsCache,
    /// The entries of the resolver's package.json cache that module
    /// specifier generation reads and fills on any thread
    /// (`with_host_fs_cache`). Only its package.json part is used. A version
    /// that keeps the frontend resolver of the version it was updated from
    /// shares it (`go_frontend::tables_of`): Go `ReuseProgram` keeps
    /// `processedFiles` (compiler/program.go:408), so the new program keeps
    /// the resolver and its cache (compiler/program.go:147-169).
    // PORT: two `HostFsCache`s, so a version can share the package.json
    // entries without the `file_exists` answers.
    package_json_cache: Arc<crate::modulespecifiers::host::HostFsCache>,
    /// The parts of the frontend program that every thread reads. A thread
    /// that holds the tables keeps the program files alive with it, so it can
    /// read them after the frontend program is freed. None for an alias
    /// resolver program. The frontend program itself is in `FRONTENDS`, on
    /// the loading thread only.
    go: Option<go_frontend::GoSharedState>,
    /// Set when the files of the program are bound (`bind_all`). A bind that
    /// panics leaves it unset.
    bound: OnceLock<BoundFiles>,
    /// Go `Program.packagesMap`, made on first use (`get_packages_map`).
    packages_map: OnceLock<Arc<FxHashMap<String, bool>>>,
    /// See `checked_files`.
    checked_files: OnceLock<Vec<Node>>,
}

/// The declaration diagnostics of files, and what the work for them has looked
/// up.
type DeclarationDiagnostics = FxHashMap<Node, (Vec<Diagnostic>, Lookups)>;

impl VersionTables {
    /// Tables with only the program files set.
    fn new(source_files: Vec<Node>) -> Self {
        VersionTables {
            source_files,
            _kept_files: Vec::new(),
            file_associations: OnceLock::new(),
            declaration_diagnostic_cache: Mutex::new(FxHashMap::default()),
            go_split: Default::default(),
            places_in_go: OnceLock::new(),
            places_in_lines: OnceLock::new(),
            is_small: OnceLock::new(),
            rare_imports: OnceLock::new(),
            planned_emit: Mutex::default(),
            host_fs_cache: Default::default(),
            package_json_cache: Arc::default(),
            go: None,
            bound: OnceLock::new(),
            packages_map: OnceLock::new(),
            checked_files: OnceLock::new(),
        }
    }

    fn go(&self) -> &go_frontend::GoSharedState {
        self.go
            .as_ref()
            .expect("Go frontend data of an alias resolver program")
    }

    /// The length of a table with an entry for each id of a program file.
    fn file_id_limit(&self) -> usize {
        let ids = self.source_files.iter().map(|file| file.file_index());
        ids.max().map_or(0, |last| last + 1)
    }
}

/// Where a program keeps its `VersionTables`.
enum TablesSlot {
    /// The program of a one-program process. It is never released, so its
    /// tables are leaked and read with no lock.
    Leaked(&'static VersionTables),
    /// A program version of a multi-program process. `release_program`
    /// takes the tables; they are freed when no thread holds a copy.
    Version(Mutex<Option<Arc<VersionTables>>>),
}

impl TablesSlot {
    /// `Leaked` for the program of a one-program process, else `Version`.
    fn new(tables: VersionTables, one_program: bool) -> Self {
        if one_program {
            TablesSlot::Leaked(Box::leak(Box::new(tables)))
        } else {
            TablesSlot::Version(Mutex::new(Some(Arc::new(tables))))
        }
    }
}

/// True when `GOPORT_KEEP_VERSION_TABLES=1`: a released program version
/// keeps its tables, as before lsshells M2a (for A/B runs, and as a field
/// fallback). Read once.
fn keep_version_tables() -> bool {
    crate::read_once!(
        bool,
        crate::switch::var("GOPORT_KEEP_VERSION_TABLES").is_some_and(|v| v == "1")
    )
}

thread_local! {
    /// This thread's copy of the tables of one program version: the one it
    /// read last, or the one from its `WorkerSeed`. A thread that holds the
    /// tables of a released version keeps them alive until it lets go.
    static TABLES: RefCell<Option<(u32, Arc<VersionTables>)>> = const { RefCell::new(None) };
}

/// Runs `f` with the tables of the current program (`prog()`). Panics when
/// the program is released and this thread holds no copy of its tables:
/// a stale read panics and never reads other data.
// PERF: a hit is a thread-local borrow and an id compare. `f` must not
// enter another program: a read of another program inside `f` locks that
// program's slot, because the cache is borrowed.
fn with_tables<R>(f: impl FnOnce(&VersionTables) -> R) -> R {
    let program = prog();
    // SIZE: the two arms below give each caller two copies of its `f`. A
    // lock costs nothing with one thread, so the module needs no cache.
    if cfg!(target_family = "wasm") {
        return f(&held_tables(program));
    }
    let slot = match &state_of(program).tables {
        TablesSlot::Leaked(tables) => return f(tables),
        TablesSlot::Version(slot) => slot,
    };
    let (mut f, mut result) = (Some(f), None);
    with_version_tables(program.id, slot, &mut |tables| {
        result = f.take().map(|f| f(tables));
    });
    result.expect("the function ran")
}

/// `with_tables` for a program version, one copy for all functions.
#[inline(never)]
fn with_version_tables(
    id: u32,
    slot: &Mutex<Option<Arc<VersionTables>>>,
    f: &mut dyn FnMut(&VersionTables),
) {
    TABLES.with(|cache| {
        if let Ok(cached) = cache.try_borrow()
            && let Some((cached_id, tables)) = &*cached
            && *cached_id == id
        {
            return f(tables);
        }
        let tables = slot_tables(id, slot);
        if let Ok(mut cached) = cache.try_borrow_mut() {
            *cached = Some((id, Arc::clone(&tables)));
        }
        f(&tables);
    });
}

/// The tables in `slot` of program version `id`. Panics when the version
/// is released.
fn slot_tables(id: u32, slot: &Mutex<Option<Arc<VersionTables>>>) -> Arc<VersionTables> {
    slot.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| std::panic!("program version {id} is released"))
}

/// A copy of the tables of the current program, for a new thread
/// (`WorkerSeed`). None for the program of a one-program process, also
/// before `build_program` gives it its state (`start_early_bind`).
fn current_tables() -> Option<(u32, Arc<VersionTables>)> {
    let program = prog();
    program.state.get()?;
    match held_tables(program) {
        HeldTables::Leaked(_) => None,
        HeldTables::Version(tables) => Some((program.id, tables)),
    }
}

/// The tables of one program version, held: the leaked tables of a
/// one-program process, or a copy of the `Arc` of a program version.
enum HeldTables {
    Leaked(&'static VersionTables),
    Version(Arc<VersionTables>),
}

impl Deref for HeldTables {
    type Target = VersionTables;

    fn deref(&self) -> &VersionTables {
        match self {
            HeldTables::Leaked(tables) => tables,
            HeldTables::Version(tables) => tables,
        }
    }
}

/// The tables of `program`: this thread's copy when it holds one, else the
/// ones in its slot. Panics when the program is released and this thread
/// holds no copy, as `with_tables`.
#[cfg_attr(target_family = "wasm", inline(never))]
fn held_tables(program: &'static GoProgram) -> HeldTables {
    let slot = match &state_of(program).tables {
        TablesSlot::Leaked(tables) => return HeldTables::Leaked(tables),
        TablesSlot::Version(slot) => slot,
    };
    let cached = TABLES.with(|cache| {
        cache
            .try_borrow()
            .ok()?
            .as_ref()
            .filter(|(id, _)| *id == program.id)
            .map(|(_, tables)| Arc::clone(tables))
    });
    HeldTables::Version(cached.unwrap_or_else(|| slot_tables(program.id, slot)))
}

impl GoProgram {
    /// Go `Program.SourceFiles()`: the program files in Go order. Each guard
    /// pins a freeable file while it lives (`ast::source_file`). The iterator
    /// holds the program tables. Panics when the program is released and this
    /// thread holds no copy of its tables, as `with_tables`.
    pub fn source_files(&'static self) -> impl Iterator<Item = crate::ast::FileRef<SourceFile>> {
        let tables = held_tables(self);
        (0..tables.source_files.len()).map(move |i| source_file(tables.source_files[i]))
    }

    // Go: compiler/program.go:657 (*Program).SingleThreaded
    #[must_use]
    #[inline]
    pub fn single_threaded(&self) -> bool {
        self.single_threaded
    }
}

/// The leaked copy of `options` that `GoProgram::options` keeps: one per
/// distinct value in the process, so the program versions of a language
/// server session share one copy. Two values are the same only when
/// `deep_equal` says so, so a copy keeps the `paths` order of its program.
// PERF: a linear search, once per program and once per build info read
// (`build_info_to_snapshot`). A process has about two values per project
// config: its program options and its build info options.
pub(crate) fn intern_compiler_options(options: &CompilerOptions) -> &'static CompilerOptions {
    static INTERNED: Mutex<Vec<&'static CompilerOptions>> = Mutex::new(Vec::new());
    let mut interned = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&found) = interned.iter().find(|found| found.deep_equal(options)) {
        return found;
    }
    let leaked: &'static CompilerOptions = Box::leak(Box::new(options.clone()));
    interned.push(leaked);
    leaked
}

/// `text` interned (`Name`): a program string that is leaked with the
/// program shell, once per distinct value.
fn intern_program_str(text: &str) -> &'static str {
    crate::core::Name::from(text).as_str()
}

/// Takes the tables of program `id` out of its slot and out of this
/// thread's cache. The caller frees them when it drops the result (other
/// threads can still hold them). With `keep_version_tables` they stay, and
/// only the declaration diagnostic cache is emptied.
fn release_tables(id: u32, state: &ProgramState) -> Option<Arc<VersionTables>> {
    let slot = match &state.tables {
        TablesSlot::Version(slot) if !keep_version_tables() => slot,
        TablesSlot::Version(slot) => {
            let tables = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(tables) = tables {
                clear_declaration_diagnostic_cache(&tables);
            }
            return None;
        }
        TablesSlot::Leaked(tables) => {
            clear_declaration_diagnostic_cache(tables);
            return None;
        }
    };
    let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    let cached = TABLES.with(|cache| {
        let mut cache = cache.try_borrow_mut().ok()?;
        cache.as_ref().filter(|(cached, _)| *cached == id)?;
        cache.take()
    });
    // Dropped after the lock and the borrow end.
    drop(cached);
    taken
}

fn clear_declaration_diagnostic_cache(tables: &VersionTables) {
    drop(std::mem::take(
        &mut *tables
            .declaration_diagnostic_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    ));
}

/// A weak handle to the tables of a program version. Tests use it to see
/// that a release frees them.
pub struct VersionTablesProbe(std::sync::Weak<VersionTables>);

impl VersionTablesProbe {
    /// True once no thread holds the tables.
    #[must_use]
    pub fn is_freed(&self) -> bool {
        self.0.strong_count() == 0
    }
}

/// A probe of the tables of `program`. None for the program of a
/// one-program process, or when `program` is released.
#[must_use]
pub fn version_tables_probe(program: &'static GoProgram) -> Option<VersionTablesProbe> {
    let TablesSlot::Version(slot) = &state_of(program).tables else {
        return None;
    };
    let tables = slot.lock().unwrap_or_else(PoisonError::into_inner);
    Some(VersionTablesProbe(Arc::downgrade(tables.as_ref()?)))
}

thread_local! {
    /// The Go frontend program of each program version, by `GoProgram::id`.
    /// Only the thread that loaded a program has it: the frontend data is
    /// not thread-safe. The checker reads `GoSharedState`.
    static FRONTENDS: RefCell<FxHashMap<u32, Rc<crate::frontend::compiler::NewProgram>>> =
        RefCell::new(FxHashMap::default());
}

/// The state of the current program (`prog()`).
fn state() -> &'static ProgramState {
    state_of(prog())
}

/// The state of `program`.
fn state_of(program: &'static GoProgram) -> &'static ProgramState {
    program.state.get().expect("program not loaded")
}

/// The Go frontend program of the current program when this thread loaded
/// it, else None (another thread, no current program, or an alias
/// resolver program). It never panics.
pub(crate) fn loading_thread_frontend() -> Option<Rc<crate::frontend::compiler::NewProgram>> {
    let id = try_prog()?.id;
    FRONTENDS.with(|frontends| frontends.borrow().get(&id).cloned())
}

/// The Go frontend program, or None for an alias resolver program. Panics
/// on a checker worker thread, which must use the copies in
/// `VersionTables::go`.
fn go_frontend() -> Option<Rc<crate::frontend::compiler::NewProgram>> {
    let id = prog().id;
    let frontend = FRONTENDS.with(|frontends| frontends.borrow().get(&id).cloned());
    if frontend.is_none() && with_tables(|tables| tables.go.is_some()) {
        std::panic!("the Go frontend program is read on the loading thread only");
    }
    frontend
}

/// Runs `f` with the Go frontend data of the current program
/// (`VersionTables::go`). Panics for an alias resolver program, which has
/// none.
fn with_go<R>(f: impl FnOnce(&go_frontend::GoSharedState) -> R) -> R {
    with_tables(|tables| f(tables.go()))
}

// ---------------------------------------------------------------------------
// Alias resolver programs (Go ls/autoimport/aliasresolver.go)
// ---------------------------------------------------------------------------

/// The Go `checker.Program` methods of the autoimport alias resolver
/// (`ls/autoimport/aliasresolver.go`) that read the files and module
/// resolutions it adds while its checker runs. Go gives the other methods a
/// constant or panics, and the `program.rs` functions do the same for an
/// alias resolver program.
pub trait AliasResolverProgram {
    /// Go `GetSourceFile`.
    fn source_file(&self, file_name: &str) -> Node;
    /// Go `GetSourceFileForResolvedModule`.
    fn source_file_for_resolved_module(&self, resolved: &ResolvedModule) -> Node;
    /// Go `GetResolvedModule`.
    fn resolved_module(
        &self,
        file: Node,
        module_reference: &str,
        mode: ResolutionMode,
    ) -> Arc<ResolvedModule>;
}

thread_local! {
    /// The resolver of each alias resolver program of this thread, by
    /// `GoProgram::id`, while its `AliasResolverProgramScope` lives.
    static ALIAS_RESOLVERS: RefCell<FxHashMap<u32, Rc<dyn AliasResolverProgram>>> =
        RefCell::new(FxHashMap::default());
}

/// The resolver of the current program when it is an alias resolver program.
fn alias_resolver() -> Option<Rc<dyn AliasResolverProgram>> {
    if !state().alias_resolver {
        return None;
    }
    let id = prog().id;
    let resolver = ALIAS_RESOLVERS.with(|resolvers| resolvers.borrow().get(&id).cloned());
    Some(resolver.expect("an alias resolver program is read on its thread while its scope lives"))
}

/// Go `panic("unimplemented")`: the alias resolver's `checker.Program`
/// methods that Go does not implement (aliasresolver.go:141-230).
#[track_caller]
fn alias_resolver_unimplemented() {
    if state().alias_resolver {
        go_panic("unimplemented".to_string());
    }
}

/// From `new_alias_resolver_program`. The program is current on this thread
/// while the scope lives (an `ls_program::ProgramGuard`). On drop the
/// program forgets its resolver; do not use its checker after that.
pub struct AliasResolverProgramScope {
    program: &'static GoProgram,
    _guard: ls_program::ProgramGuard,
}

impl AliasResolverProgramScope {
    /// The alias resolver program.
    #[must_use]
    pub fn program(&self) -> &'static GoProgram {
        self.program
    }
}

impl Drop for AliasResolverProgramScope {
    fn drop(&mut self) {
        let id = self.program.id;
        let resolver = ALIAS_RESOLVERS.with(|resolvers| resolvers.borrow_mut().remove(&id));
        drop(resolver);
        release_tables(id, state_of(self.program));
    }
}

/// Go `checker.NewChecker(aliasResolver, nil)` (ls/autoimport): makes the
/// program that the checker reads and makes it current until the scope
/// drops. `root_files` are Go `aliasResolver.SourceFiles()`. `files` are
/// the files that the program keeps live (the root files too); they are
/// bound here if they are not yet. `options` are Go
/// `aliasResolver.Options()`, `current_directory` and
/// `use_case_sensitive_file_names` come from the resolver's host, and
/// `resolver` answers the lazy methods (`AliasResolverProgram`).
// PORT: Go needs no program: the resolver is the `checker.Program`. A
// checker here reads its program version (`prog()`). Go
// `GetResolvedModules` is nil, so the program has no resolved modules. The
// program shell stays leaked like other program versions (multi-program M2,
// M3); the scope frees its tables.
pub fn new_alias_resolver_program(
    options: CompilerOptions,
    root_files: &[Node],
    files: &[Node],
    current_directory: &str,
    use_case_sensitive_file_names: bool,
    resolver: Rc<dyn AliasResolverProgram>,
) -> AliasResolverProgramScope {
    let program: &'static GoProgram = Box::leak(Box::new(GoProgram {
        id: next_program_id(),
        options: intern_compiler_options(&options),
        single_threaded: options.single_threaded.is_true(),
        state: OnceLock::new(),
        checks_as_go: Default::default(),
        shares_cores: Default::default(),
        checks_again: Default::default(),
        run_context: Default::default(),
        checker_count: Default::default(),
        checker_gate: Default::default(),
        shares_files: false,
    }));
    let program_state = ProgramState {
        cwd: intern_program_str(current_directory),
        use_case_sensitive_file_names,
        common_source_directory: None,
        alias_resolver: true,
        tables: TablesSlot::new(
            VersionTables {
                _kept_files: crate::ast::live_file_versions(
                    files.iter().map(|file| file.file_index()),
                ),
                ..VersionTables::new(root_files.to_vec())
            },
            false,
        ),
    };
    assert!(program.state.set(program_state).is_ok());
    register_program_version(program);
    for &file in files {
        bind_source_file(file);
    }
    let notes = root_files.iter().map(|&file| BindNote::of(file));
    held_tables(program)
        .bound
        .get_or_init(|| BoundFiles::of(notes));
    ALIAS_RESOLVERS.with(|resolvers| resolvers.borrow_mut().insert(program.id, resolver));
    AliasResolverProgramScope {
        program,
        _guard: ls_program::enter_version(program),
    }
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// Loads the config graph at `config_path` and installs the program for the
/// process. Panics on a load error.
pub fn load(config_path: &str) -> &'static GoProgram {
    match try_load(config_path) {
        Ok(program) => program,
        Err(message) => std::panic!("cannot load program {config_path}: {message}"),
    }
}

/// `load` with the error returned. The program is leaked: it lives for the
/// rest of the process, like the Go program in `tsc`.
pub fn try_load(config_path: &str) -> Result<&'static GoProgram, String> {
    try_load_with(config_path, |_| {})
}

/// `try_load` with a hook that edits the compiler options before the load.
/// Use it for command line overrides, for example `--noEmit`.
pub fn try_load_with(
    config_path: &str,
    edit_options: impl FnOnce(&mut CompilerOptions),
) -> Result<&'static GoProgram, String> {
    try_load_timed(config_path, edit_options, &mut CompileTimes::default())
}

/// `try_load_with` that also records the Go `CompileTimes.ConfigTime` and
/// `ParseTime` (execute/tsc.go:214 and :306) in `times`.
pub fn try_load_timed(
    config_path: &str,
    edit_options: impl FnOnce(&mut CompilerOptions),
    times: &mut CompileTimes,
) -> Result<&'static GoProgram, String> {
    go_frontend::try_load_with(config_path, edit_options, times)
}

// Go: compiler/program.go:661 BindSourceFiles
// PORT: a bind makes the symbols and flow nodes in a heap of its file, so
// files bind on any thread in any order. Go gives symbol ids in the bind of
// a class with private names; here they come after the binds
// (`give_private_name_class_ids`). In a one-program `tsc` process the bind
// threads start when the load ends (`start_early_bind`), and this waits for
// them. The first `Checker::new` of a program calls it.
pub fn bind_all() {
    let program = prog();
    let tables = held_tables(program);
    tables.bound.get_or_init(|| {
        let mut early = EARLY_BIND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // PERF: a file of `bind_after_parse` is not read again, unless it has
        // a class for `give_private_name_class_ids`. A file of an earlier
        // program is read once.
        let after_parse = std::mem::take(&mut *bound_after_parse());
        let ids = if after_parse.is_empty() {
            0
        } else {
            tables.file_id_limit()
        };
        let mut by_id = vec![None; ids];
        for note in after_parse {
            if let Some(slot) = by_id.get_mut(note.file.file_index()) {
                *slot = Some(note);
            }
        }
        let mut new_files = Vec::new();
        let mut files = Vec::new();
        let note = |&file: &Node| -> Option<BindNote> {
            if let Some(&Some(note)) = by_id.get(file.file_index()) {
                if note.private_names {
                    new_files.push(file);
                }
                return Some(note);
            }
            let note = BindNote::known(file);
            if note.is_none() && !source_file_is_bound(file) {
                new_files.push(file);
                files.push(file);
            }
            note
        };
        let notes: Vec<Option<BindNote>> = tables.source_files.iter().map(note).collect();
        let shares_files =
            || loading_thread_frontend().is_some_and(|np| np.host().shared_loads().is_some());
        if files.is_empty() && early.is_none() {
            // All are bound.
        } else if program.shares_files {
            files.iter().copied().for_each(bind_shared_file);
        } else if program.single_threaded() || cfg!(target_family = "wasm") {
            // wasm has one thread.
            // Go `core.singleThreadedWorkGroup` runs the queued binds
            // last-queued-first (core/workgroup.go:67).
            for &file in files.iter().rev() {
                let _trace = trace_bind_source_file(file);
                bind_source_file(file);
            }
        } else {
            early
                .get_or_insert_with(|| BindThreads::start_by_size(&files))
                .finish();
            // The files that an early bind did not have.
            for &file in &files {
                bind_source_file(file);
            }
        }
        give_private_name_class_ids(&new_files);
        let notes = tables.source_files.iter().zip(notes);
        BoundFiles::of(notes.map(|(&file, note)| note.unwrap_or_else(|| BindNote::of(file))))
    });
}

/// What the start of a checker reads of the program files.
#[derive(Clone, Default)]
pub(crate) struct BoundFiles {
    /// The files that change the globals (`checker::changes_globals`), in
    /// program order.
    pub global_files: Vec<Node>,
    pub has_js_files: bool,
    /// The files that are no declaration files.
    source_files: Vec<Node>,
}

impl BoundFiles {
    /// `notes`: of each program file, in program order.
    fn of(notes: impl Iterator<Item = BindNote>) -> Self {
        let mut bound = BoundFiles::default();
        for note in notes {
            if note.changes_globals {
                bound.global_files.push(note.file);
            }
            bound.has_js_files |= note.is_js;
            if !note.is_declaration_file {
                bound.source_files.push(note.file);
            }
        }
        bound
    }
}

/// Binds the files of the current program (`bind_all`).
pub(crate) fn bound_files() -> BoundFiles {
    bind_all();
    let bound = held_tables(prog()).bound.get().cloned();
    bound.expect("the files are bound")
}

/// What the steps after the bind look for in a file.
// PERF: the thread that binds the file notes it, when the file is in its cache.
// To read each file again took one thread 2 ms for the 5,000 files of a web app,
// before the first check. The file keeps it for the program of the next edit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BindNote {
    file: Node,
    /// `give_private_name_class_ids` finds a class.
    private_names: bool,
    /// See `BoundFiles`.
    changes_globals: bool,
    is_js: bool,
    is_declaration_file: bool,
}

impl BindNote {
    /// The note of a file that an earlier program had.
    fn known(file: Node) -> Option<Self> {
        with_go_file(file.file_index(), |data| data.bind_note.get().copied())
    }

    /// The note of a bound file.
    fn of(file: Node) -> Self {
        with_go_file(file.file_index(), |data| {
            *data.bind_note.get_or_init(|| BindNote {
                file,
                private_names: !file_bind_data(file).private_name_classes.is_empty(),
                changes_globals: crate::checker::changes_globals(file),
                is_js: data.is_js(),
                is_declaration_file: data.is_declaration_file,
            })
        })
    }
}

/// Go binder.go:375: Go's bind gives each class with private names its
/// symbol id (`ast.GetSymbolId`) when it names the first private member.
/// The port's names hold a class key instead
/// (`Binder::get_private_name`), so this gives those ids after
/// the bind of `files`: in Go's `--singleThreaded` bind order,
/// last-queued-first (core/workgroup.go:67), and in binder order in each
/// file (`FileBindData::private_name_classes`). The port always takes this
/// order, also for a parallel bind. Go's default parallel bind races, so its
/// order changes from run to run (R227 reviewer).
fn give_private_name_class_ids(files: &[Node]) {
    for file in files.iter().rev() {
        let file = source_file(*file);
        for class in file
            .file_bind
            .get()
            .into_iter()
            .flat_map(|bind| &bind.private_name_classes)
        {
            crate::ast::get_symbol_id(class.symbol());
        }
    }
}

/// In a trace, binds `file` with no "bindSourceFile" event, before
/// `bind_all`: Go `fileAffectsGlobalScope`
/// (incremental/programtosnapshot.go:262).
pub fn bind_without_event(file: Node) {
    if crate::tracing::get().is_some() && !source_file_is_bound(file) {
        bind_source_file(file);
        give_private_name_class_ids(&[file]);
    }
}

/// Go program.go:450: the "bindSourceFile" event of one file, when tracing.
fn trace_bind_source_file(file: Node) -> Option<crate::tracing::Pop> {
    crate::tracing::push(
        crate::tracing::Phase::Bind,
        "bindSourceFile",
        &[("path", source_file_info(file).path())],
        true,
    )
}

/// Number of bind threads for `files` files to bind:
/// `ThreadBudget::bind_threads` of the last program load on this thread
/// (`note_program_load`). On `WIDE_CORES` physical cores (`wide_cores`), a
/// load with at least `WIDE_BIND_FILES` files to bind binds as a large load.
/// `GOPORT_BIND_THREADS` sets it (below 2 binds serially).
// PERF (perf11 W5, tscb `ab32`, dbook 32 threads, 20 paired rounds): the
// first program of the query chain build (`tsc -b`, 445 files, 27 root
// tasks) bound in 5.6 ms less wall time on 16 bind threads than on 4.
fn bind_thread_count(files: usize) -> usize {
    #[cfg(test)]
    if let Some(count) = TEST_BIND_THREADS.get() {
        return count;
    }
    if let Some(count) =
        crate::switch::var("GOPORT_BIND_THREADS").and_then(|value| value.parse().ok())
    {
        return count;
    }
    let large = LARGE_LOAD.get() || files >= WIDE_BIND_FILES && wide_cores();
    ThreadBudget::current().bind_threads(large)
}

#[cfg(test)]
thread_local! {
    /// While set, the bind thread count of the binds on this thread
    /// (`bind_thread_count`), in place of `GOPORT_BIND_THREADS` and the
    /// thread budget. A test sets it to compare a parallel bind with a
    /// serial one on any machine.
    pub(crate) static TEST_BIND_THREADS: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// From this many files to bind on, a load binds as a large load on
/// `WIDE_CORES` physical cores (`bind_thread_count`). Query (`-p`, 186
/// files) stays below it: there 8 bind threads were faster than 16.
const WIDE_BIND_FILES: usize = 300;

/// A program load with at least this many root tasks (root files, `lib`
/// entries and the automatic type directive task) is large.
// PERF (perf9 round 3, effect R3-E1): root tasks are query 27, hono 190,
// elysia 241, zod 324 and effect 459. At 16 threads, 7 parse workers
// parsed effect 12 ms and zod 9 ms faster than 4, and hono in the same
// time. A load that is not large parses on up to 12 threads
// (`ThreadBudget::ONE_PROGRAM`).
const LARGE_LOAD_ROOT_TASKS: usize = 128;

thread_local! {
    /// Whether the last program load on this thread was large
    /// (`note_program_load`). The bind of that program reads it.
    static LARGE_LOAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Records whether a program load on this thread with `root_tasks` root
/// tasks is large, and returns it. A large load can get more parse and bind
/// threads (`ThreadBudget`). Call it when the load starts.
pub(crate) fn note_program_load(root_tasks: usize) -> bool {
    let large = is_large_load(root_tasks);
    LARGE_LOAD.set(large);
    large
}

/// Whether a program load with `root_tasks` root tasks is large.
pub(crate) fn is_large_load(root_tasks: usize) -> bool {
    root_tasks >= LARGE_LOAD_ROOT_TASKS
}

/// The cores that this process may run on: Go `GOMAXPROCS`
/// (`gostd::runtime::gomaxprocs`, read once), so the `GOMAXPROCS` variable
/// and a cgroup CPU limit size the pools as they size Go's.
pub fn available_cores() -> usize {
    crate::gostd::runtime::gomaxprocs()
}

/// Starts a scoped thread named `name` that runs `f`, for port-only work
/// that the calling thread can do itself (not work Go runs on goroutines:
/// use `GoThread` for that). `None` when the OS refuses the thread: the
/// caller then does the work, and the result is the same.
// PORT: not in Go. The same fallback as the resolve and config prefetch
// workers (followups58: the serialgap1 threads). It is in goport_core, not
// beside `GoThread` in goport_util, so that its test hook is `cfg(test)`:
// its callers and their tests are all in this crate (followups60).
pub(crate) fn helper_thread<'scope, 'env, F, T>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    name: &str,
    f: F,
) -> Option<std::thread::ScopedJoinHandle<'scope, T>>
where
    F: FnOnce() -> T + Send + 'scope,
    T: Send + 'scope,
{
    #[cfg(test)]
    if REFUSE_HELPER_THREADS.get() {
        return None;
    }
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn_scoped(scope, crate::core::thread_main(f))
        .ok()
}

#[cfg(test)]
thread_local! {
    /// While set, `helper_thread` on this thread starts no thread
    /// (`refuse_helper_threads`).
    static REFUSE_HELPER_THREADS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` as if the OS refused every `helper_thread` that this thread
/// starts, so a test reaches the fallback.
#[cfg(test)]
pub(crate) fn refuse_helper_threads<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            REFUSE_HELPER_THREADS.set(self.0);
        }
    }
    let _restore = Restore(REFUSE_HELPER_THREADS.replace(true));
    f()
}

/// From this many physical cores on (`wide_cores`), a large program load
/// of a one-program process parses and binds on this many threads
/// (`ThreadBudget::ONE_PROGRAM`).
const WIDE_CORES: usize = 16;

/// True when this process may run on at least `WIDE_CORES` CPUs and
/// `WIDE_CORES` physical cores. The physical cores are read only when
/// `available_cores` is at least `WIDE_CORES`.
fn wide_cores() -> bool {
    available_cores() >= WIDE_CORES
        && physical_core_count().is_some_and(|cores| cores >= WIDE_CORES)
}

/// `physical_cores`, read once: it reads a sysfs file per core. Only a
/// large load (`ThreadBudget::widen`), a bind of `WIDE_BIND_FILES` files or
/// the emit pool reads it, and only on `WIDE_CORES` CPUs or more.
fn physical_core_count() -> Option<usize> {
    static PHYSICAL: OnceLock<Option<usize>> = OnceLock::new();
    *PHYSICAL.get_or_init(physical_cores)
}

/// The physical cores that this process may run on: the CPUs of
/// `Cpus_allowed_list` in `/proc/self/status`, where the SMT siblings of one
/// core (`topology/thread_siblings_list` in sysfs) count once. None when a
/// file cannot be read or does not parse (not Linux, no sysfs).
fn physical_cores() -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let allowed = status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))?;
    let mut covered: Vec<usize> = Vec::new();
    let mut cores = 0;
    for cpu in parse_cpu_list(allowed.trim())? {
        if covered.contains(&cpu) {
            continue;
        }
        let siblings = std::fs::read_to_string(format!(
            "/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list"
        ))
        .ok()?;
        covered.extend(parse_cpu_list(siblings.trim())?);
        covered.push(cpu);
        cores += 1;
    }
    Some(cores)
}

/// The CPUs of a Linux CPU list such as `0-3,8,10-11`. None when it does
/// not parse or names a CPU at or above 65,536.
fn parse_cpu_list(list: &str) -> Option<Vec<usize>> {
    const MAX_CPU: usize = 1 << 16;
    let mut cpus = Vec::new();
    for part in list.split(',') {
        let (first, last): (usize, usize) = match part.split_once('-') {
            Some((first, last)) => (first.parse().ok()?, last.parse().ok()?),
            None => {
                let cpu = part.parse().ok()?;
                (cpu, cpu)
            }
        };
        if first > last || last >= MAX_CPU {
            return None;
        }
        cpus.extend(first..=last);
    }
    Some(cpus)
}

/// The most workers that parse the files of a program, and the most threads
/// that bind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadBudget {
    /// The parse workers of a load on enough cores.
    parse: usize,
    /// When the process may run on `WIDE_CORES` physical cores
    /// (`wide_cores`), a large load (`note_program_load`) parses and binds
    /// on `WIDE_CORES` threads instead of `parse` and `BIND_THREADS`.
    widen: bool,
}

static THREAD_BUDGET: OnceLock<ThreadBudget> = OnceLock::new();

/// The bind threads of a program on enough cores.
const BIND_THREADS: usize = 8;

impl ThreadBudget {
    /// A process that loads several programs at once (`goport_build`: about
    /// 20 threads per program), and a process that installs no budget.
    pub const WIDE: ThreadBudget = ThreadBudget {
        parse: 8,
        widen: false,
    };

    /// A process that loads one program (`tsgo`, `goport`).
    // PERF (perf10 fix #4, effect-highcore.md section 8, env runs on dbook,
    // check mode): at 32 threads on 16 cores, 15 parse workers
    // (`GOPORT_PARSE_THREADS=15`) cut effect's parse from 38 to 31 ms and 16
    // bind threads its changes step from 20 to 16 ms (wall -6 to -10 ms).
    // At 16 threads on 8 cores (mini-743d) more threads gave nothing, so the
    // rule counts physical cores. Query is not a large load.
    // PERF (perf11 Q12, qprof `knobs2`, dbook, 60 rounds, env-only on the
    // perf10 release tsgo): query (not large) with 7 parse workers and 8
    // bind threads instead of 4 and 4: at 8 threads check -2.69 ms
    // [-3.21, -2.07] and emit -2.47 [-2.94, -2.08], at 16 and 32 threads
    // -2.4 to -2.7 ms, peak RSS -1.5 MiB. 15 workers and 16 bind threads
    // were slower there than 7 and 8 (-1.6 against -2.6 ms).
    // PERF (load): since then the loading thread only joins the files that
    // the workers loaded (`FilesParser`), so there is one worker per core
    // beside it, up to 12. With 2 cores tsc checks packages/server of tRPC in
    // 168 ms with 2 workers and in 199 ms with 1. On 16 cores 11 or 12 workers
    // are 3 ms faster than 7 there, and as fast for its smaller packages.
    // PERF (progstart1): the physical cores are read at the first large
    // load (`limit`), not here at process start: on 16 CPUs or more that
    // is one sysfs file per core, which `tsgo --version` and small projects
    // do not need.
    pub const ONE_PROGRAM: ThreadBudget = ThreadBudget {
        parse: 12,
        widen: true,
    };

    /// The workers that parse a program: one per core, up to the limit.
    pub fn threads(self, large: bool) -> usize {
        self.limit(large, self.parse)
    }

    /// The threads that bind a program: one per core, up to the limit.
    fn bind_threads(self, large: bool) -> usize {
        self.limit(large, BIND_THREADS)
    }

    fn limit(self, large: bool, count: usize) -> usize {
        available_cores().min(if large && self.widen && wide_cores() {
            WIDE_CORES
        } else {
            count
        })
    }

    /// Makes this the budget of the program loads of this process. The
    /// first install wins.
    pub fn install(self) {
        let _ = THREAD_BUDGET.set(self);
    }

    /// The installed budget, or `WIDE`.
    pub fn current() -> Self {
        THREAD_BUDGET.get().copied().unwrap_or(Self::WIDE)
    }
}

/// The files of a parallel bind. Each thread takes the next one.
struct BindQueue {
    /// The files, largest first, so a large file does not end the bind late.
    files: Vec<Node>,
    next: AtomicUsize,
    /// True when `bind_all` waits: from then on each thread installs the
    /// files that it bound.
    // PERF: the install touches several cache lines of each file. With the
    // old AST, one thread needed 7 ms for the 11,000 files of VS Code, after
    // the bind.
    install: AtomicBool,
}

impl BindQueue {
    fn new(files: &[Node]) -> Self {
        let mut files = files.to_vec();
        crate::gostd::slices::stable_sort_by_u32(&mut files, |&file| {
            !(source_file(file).node_count as u32)
        });
        BindQueue {
            files,
            next: AtomicUsize::new(0),
            install: AtomicBool::new(false),
        }
    }

    /// Binds files until none is left. The caller installs those that it
    /// gets.
    fn run(&self) -> Vec<BoundFile> {
        let mut bound = Vec::new();
        while let Some(&file) = self.files.get(self.next.fetch_add(1, Ordering::Relaxed)) {
            let _trace = trace_bind_source_file(file);
            bound.push(bind_source_file_detached(file));
        }
        if self.install.load(Ordering::Acquire) {
            bound.drain(..).for_each(BoundFile::install);
        }
        bound
    }
}

/// The threads of a parallel bind (`bind_all`).
struct BindThreads {
    queue: OfThreads<BindQueue>,
    threads: Vec<std::thread::JoinHandle<Vec<BoundFile>>>,
}

/// The bind threads that `start_early_bind` started, until `bind_all` takes
/// them.
static EARLY_BIND: Mutex<Option<BindThreads>> = Mutex::new(None);

impl BindThreads {
    /// Starts the bind of `files` on `bind_thread_count` threads, less the
    /// thread that calls `finish`.
    fn start(files: &[Node]) -> Self {
        Self::start_on(bind_thread_count(files.len()), files)
    }

    /// As `start`, with fewer threads for a small program.
    // PERF: a new thread helps only when 10,000 nodes are left for it.
    fn start_by_size(files: &[Node]) -> Self {
        let nodes = files.iter().map(|&file| source_file_info(file).node_count);
        let most = nodes.sum::<usize>() / 10_000 + 1;
        Self::start_on(bind_thread_count(files.len()).min(most), files)
    }

    fn start_on(count: usize, files: &[Node]) -> Self {
        let queue = OfThreads::new(BindQueue::new(files));
        let threads = (1..count.min(files.len()))
            .map(|_| {
                let queue = queue.clone();
                let seed = WorkerSeed::take_unbuilt();
                crate::core::GoThread::new()
                    .stack_size(crate::gostd::stack::max_stack_size())
                    .spawn(move || {
                        seed.install();
                        queue.run()
                    })
            })
            .collect();
        BindThreads { queue, threads }
    }

    /// Binds the files that are left on this thread too, and waits until every
    /// file is bound and installed. Raises a panic of a bind thread on this
    /// thread.
    fn finish(&mut self) {
        self.queue.install.store(true, Ordering::Release);
        // The bind threads do not read the shared state that the program
        // makes on first use (the symlink cache), so this thread builds it
        // while they bind. A later seed (the checker pool) finds it built.
        // Go builds it on first use (program.go:2616), and so does a program
        // of the language server: it can live long after the load, and the
        // cache must see the links of its first use.
        if go_frontend_program().is_some_and(|np| !np.host().binds_files()) {
            go_frontend::build_lazy_shared_state();
        }
        let own = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.queue.run()));
        let mut bound = Vec::new();
        let mut panic = None;
        // Every thread ends before a panic goes on, so a later bind of these
        // files does not run beside an old one.
        let others = self.threads.drain(..).map(std::thread::JoinHandle::join);
        for files in std::iter::once(own).chain(others) {
            match files {
                Ok(files) => bound.extend(files),
                Err(payload) => {
                    panic.get_or_insert(payload);
                }
            }
        }
        if let Some(payload) = panic {
            drop(bound);
            resume_work_group_panic(payload);
        }
        for file in bound {
            file.install();
        }
    }
}

/// Binds `files` on the bind threads alone. The result joins them.
#[cfg(test)]
pub(crate) fn test_bind_on_threads(files: &[Node]) -> impl FnOnce() + use<> {
    let mut threads = BindThreads::start(files);
    while threads.threads.iter().any(|thread| !thread.is_finished()) {
        std::thread::yield_now();
    }
    move || threads.finish()
}

/// True for the load of a one-program `tsc` process: a file is bound right
/// after its parse (`bind_after_parse`).
static BIND_AFTER_PARSE: AtomicBool = AtomicBool::new(false);

/// The files that `bind_after_parse` bound, until `bind_all`.
static BOUND_AFTER_PARSE: Mutex<Vec<BindNote>> = Mutex::new(Vec::new());

fn bound_after_parse() -> std::sync::MutexGuard<'static, Vec<BindNote>> {
    BOUND_AFTER_PARSE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// True when this process has no early bind: `GOPORT_EARLY_BIND=0`.
fn early_bind_is_off() -> bool {
    crate::switch::var("GOPORT_EARLY_BIND").is_some_and(|value| value == "0")
}

/// Turns `bind_after_parse` on. Call it before the one load of a `tsc`
/// process with `options`.
pub(crate) fn start_bind_after_parse(options: &CompilerOptions) {
    // A trace has the binds that `bind_all` makes.
    let on = options.generate_trace.is_empty() && !early_bind_is_off();
    BIND_AFTER_PARSE.store(on, Ordering::Relaxed);
}

pub(crate) fn binds_after_parse() -> bool {
    // On wasm the stack is smaller, and `bind_after_parse` cannot catch a
    // panic.
    !cfg!(target_family = "wasm") && BIND_AFTER_PARSE.load(Ordering::Relaxed)
}

/// Binds `file`, which this thread just parsed and no other code has seen,
/// when `binds_after_parse`. False: it has a part of the binder output, so
/// the caller must parse it again. `bind_all` binds that parse.
// PERF: the nodes are still in the cache of this core. At the end of the
// load each one is a cache miss (VS Code, one thread: 4% of all cycles).
// PORT: not in Go. `start_early_bind` says why the output is the same. Go
// binds no file when one has a syntax error, so the first one ends this.
#[must_use]
pub(crate) fn bind_after_parse(file: &SourceFile) -> bool {
    if !binds_after_parse() {
        return true;
    }
    if !file.diagnostics.is_empty() || !file.js_diagnostics.is_empty() {
        BIND_AFTER_PARSE.store(false, Ordering::Relaxed);
        return true;
    }
    let Some(bound) = bind_new_source_file(file.root) else {
        return false;
    };
    bound.install();
    let note = BindNote::of(file.root);
    bound_after_parse().push(note);
    true
}

/// Starts the parallel bind of `program_files`, the files of a one-program
/// `tsc` process, when they are loaded (`go_frontend::build_program`, after
/// `set_prog`), less those of `bind_after_parse`. `bind_all` waits for it, and
/// only then the files get their output. Off with `--singleThreaded`, with
/// tracing, with fewer than 2 bind threads, with `GOPORT_EARLY_BIND=0` and
/// when a file has a syntactic diagnostic.
// PORT: not in Go (bindgap1, go-note 5.2 B1). Go binds when the program is
// made (program.go:661 BindSourceFiles), and the bind reads only its file
// (binder.go:120 to :130, `file.BindOnce`), so an early bind gives the same
// output when nothing sees it before `bind_all`. The files that start here get
// their `file_bind` there. A file of `bind_after_parse` has it at once, so the
// two places that can come before `bind_all` ask if it ran: the "Symbols" sum
// (`symbol_count`) and the file format lines (`IncludeProcessor::program_bound`).
// A bind writes the binder fields of the nodes and the binder bits of their
// flags (`BINDER_ADDED_FLAGS`) while it runs; no code from the load to
// `bind_all` reads them (bindgap1 report section 2).
// Go binds a program with a syntactic diagnostic only to emit it or for
// `--diagnostics` (program.go:2066-2080), so such a program starts no
// early bind: an early bind could crash a program that Go never binds (a
// deep file overflows the bind thread stack; R235 reviewer B2). A program
// that does not reach `bind_all` (the `program_created` hook of
// `goport_emit` can stop it) keeps the binds until the process ends.
// PERF: the binds run while this thread makes the program state and the
// syntactic diagnostics.
pub(crate) fn start_early_bind(program_files: &[Arc<SourceFile>]) {
    if cfg!(target_family = "wasm")
        || single_threaded()
        || crate::tracing::get().is_some()
        || early_bind_is_off()
    {
        return;
    }
    // PERF: mostly no file is left. `bind_all` starts the threads when one is.
    if bound_after_parse().len() >= program_files.len() {
        return;
    }
    let options = &prog().options;
    let mut files: Vec<Node> = Vec::with_capacity(program_files.len());
    for file in program_files {
        if has_syntactic_diagnostics(file, options) {
            return;
        }
        if file.file_bind.get().is_none() {
            files.push(file.root);
        }
    }
    if bind_thread_count(files.len()).min(files.len()) < 2 {
        return;
    }
    let early = BindThreads::start_by_size(&files);
    let old = EARLY_BIND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(early);
    assert!(old.is_none(), "two early binds");
}

// ---------------------------------------------------------------------------
// Resolution modes (Go compiler/fileloader.go)
// ---------------------------------------------------------------------------

// Go: compiler/fileloader.go:1067 getDefaultResolutionModeForFile
fn get_default_resolution_mode_for_file_worker(
    file_name: &str,
    meta: &SourceFileMetaData,
    options: &CompilerOptions,
) -> ResolutionMode {
    if import_syntax_affects_module_resolution(options) {
        get_implied_node_format_for_emit_worker(file_name, options.get_emit_module_kind(), meta)
    } else {
        RESOLUTION_MODE_NONE
    }
}

// Go: compiler/fileloader.go:1075 getModeForUsageLocation
fn get_mode_for_usage_location_worker(
    file_name: &str,
    meta: &SourceFileMetaData,
    usage: Node,
    options: &CompilerOptions,
) -> ResolutionMode {
    let parent = usage.parent();
    if is_import_declaration(parent)
        || parent.kind() == SyntaxKind::JsImportDeclaration
        || is_export_declaration(parent)
        || parent.kind() == SyntaxKind::JsDocImportTag
    {
        let is_type_only = is_exclusively_type_only_import_or_export(parent);
        if is_type_only {
            let (override_, ok) = parent.attributes().get_resolution_mode_override(None);
            if ok {
                return override_;
            }
        }
    }
    if is_literal_type_node(parent) && is_import_type_node(parent.parent()) {
        let (override_, ok) = parent
            .parent()
            .attributes()
            .get_resolution_mode_override(None);
        if ok {
            return override_;
        }
    }
    if import_syntax_affects_module_resolution(options) {
        return get_emit_syntax_for_usage_location_worker(file_name, meta, usage, options);
    }
    RESOLUTION_MODE_NONE
}

// Go: compiler/fileloader.go:1107 importSyntaxAffectsModuleResolution
fn import_syntax_affects_module_resolution(options: &CompilerOptions) -> bool {
    let module_resolution = options.get_module_resolution_kind();
    ModuleResolutionKind::NODE16 <= module_resolution
        && module_resolution <= ModuleResolutionKind::NODE_NEXT
        || options.get_resolve_package_json_exports()
        || options.get_resolve_package_json_imports()
}

// Go: compiler/fileloader.go:1113 getEmitSyntaxForUsageLocationWorker
fn get_emit_syntax_for_usage_location_worker(
    file_name: &str,
    meta: &SourceFileMetaData,
    usage: Node,
    options: &CompilerOptions,
) -> ResolutionMode {
    let parent = usage.parent();
    if is_require_call(parent, false)
        || is_external_module_reference(parent) && is_import_equals_declaration(parent.parent())
    {
        return ModuleKind::COMMON_JS;
    }
    let file_emit_mode = get_emit_module_format_of_file_worker(file_name, options, meta);
    if is_import_call(walk_up_parenthesized_expressions(parent)) {
        return if should_transform_import_call(file_name, options, file_emit_mode) {
            ModuleKind::COMMON_JS
        } else {
            ModuleKind::ES_NEXT
        };
    }
    // If we're in --module preserve on an input file, we know that an import
    // is an import. But if this is a declaration file, we'd prefer to use the
    // impliedNodeFormat. Since we want things to be consistent between the two,
    // we need to issue errors when the user writes ESM syntax in a definitely-CJS
    // file, until/unless declaration emit can indicate a true ESM import. On the
    // other hand, writing CJS syntax in a definitely-ESM file is fine, since declaration
    // emit preserves the CJS syntax.
    if file_emit_mode == ModuleKind::COMMON_JS {
        return ModuleKind::COMMON_JS;
    }
    if file_emit_mode.is_non_node_esm() || file_emit_mode == ModuleKind::PRESERVE {
        return ModuleKind::ES_NEXT;
    }
    ModuleKind::NONE
}

// ---------------------------------------------------------------------------
// Program methods (Go compiler/program.go). The program is the current
// `prog()`; these are free functions.
// ---------------------------------------------------------------------------

// Go: compiler/program.go:152 FileExists
// Go: ls/autoimport/aliasresolver.go:173 FileExists (unimplemented)
pub fn file_exists(path: &str) -> bool {
    alias_resolver_unimplemented();
    go_frontend::file_exists(path)
}

/// PORT: not in Go. The client of the API gave a file at `path`. The threads of
/// the program do not know the client: `exists` is their answer of
/// `file_exists`.
pub fn note_client_file(path: &str, exists: bool) {
    with_tables(|tables| tables.host_fs_cache.file_exists(path, &|| exists));
}

/// Runs `f` with the package.json cache of module specifier generation of
/// the current program (`prog()`, `VersionTables::package_json_cache`),
/// which every thread of the program shares.
pub(crate) fn with_host_fs_cache<R>(
    f: impl FnOnce(&crate::modulespecifiers::host::HostFsCache) -> R,
) -> R {
    with_tables(|tables| f(&tables.package_json_cache))
}

// Go: compiler/program.go:161 GetCurrentDirectory
pub fn get_current_directory() -> &'static str {
    state().cwd
}

// Go: compiler/program.go:271 UseCaseSensitiveFileNames
pub fn use_case_sensitive_file_names() -> bool {
    state().use_case_sensitive_file_names
}

// Go: compiler/program.go:170 GetGlobalTypingsCacheLocation
pub(crate) fn get_global_typings_cache_location() -> String {
    // Go: ls/autoimport/aliasresolver.go:179 (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.get_global_typings_cache_location().to_string())
}

// Go: compiler/program.go:275 UsesUriStyleNodeCoreModules
// Go never assigns the program field (only UpdateProgram copies it), so the
// value is always unknown.
pub fn uses_uri_style_node_core_modules() -> Tristate {
    Tristate::Unknown
}

// Go: compiler/program.go:221 GetProjectReferenceFromSource
// PORT: the Go frontend program has the port.
pub fn get_project_reference_from_source(
    path: &Path,
) -> Option<Arc<SourceOutputAndProjectReference>> {
    // Go: ls/autoimport/aliasresolver.go:208 GetProjectReferenceFromSource (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.get_project_reference_from_source(path))
}

// Go: compiler/program.go:226 IsSourceFromProjectReference
pub fn is_source_from_project_reference(path: &Path) -> bool {
    // Go: ls/autoimport/aliasresolver.go:238 IsSourceFromProjectReference (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.is_source_from_project_reference(path))
}

// Go: compiler/program.go:230 GetProjectReferenceFromOutputDts
// PORT: see `get_project_reference_from_source`.
pub fn get_project_reference_from_output_dts(
    path: &Path,
) -> Option<Arc<SourceOutputAndProjectReference>> {
    // Go: ls/autoimport/aliasresolver.go:203 GetProjectReferenceFromOutputDts (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.get_project_reference_from_output_dts(path))
}

// Go: compiler/program.go:238 GetRedirectForResolution
// PORT: see `get_project_reference_from_source`.
pub fn get_redirect_for_resolution(file: Node) -> Option<Arc<ResolvedProjectReference>> {
    // Go: ls/autoimport/aliasresolver.go:213 GetRedirectForResolution (unimplemented)
    alias_resolver_unimplemented();
    let info = source_file_info(file);
    with_go(|go| go.get_redirect_for_resolution(info.path()).cloned())
}

// Go: compiler/projectreferencefilemapper.go:90 getCompilerOptionsForFile
// Go: module/resolver.go:336 GetCompilerOptionsWithRedirect
// Go: compiler/program.go:1935 GetSourceFileMetaData
// Runs `f` with the name that gives the module format (Go
// `getModuleFormatFileName`), the options of the project reference that owns
// the file (else the root options) and the metadata of the file. The per-file
// mode queries below use it for each import, so no value is copied.
fn with_file_options_and_meta<R>(
    file: Node,
    f: impl FnOnce(&str, &CompilerOptions, &SourceFileMetaData) -> R,
) -> R {
    use crate::frontend::core_ext::HasFileName as _;
    let info = source_file(file);
    with_go(|go| {
        let options = go
            .get_redirect_for_resolution(info.path())
            .map_or(prog().options, |redirect| redirect.compiler_options());
        f(
            info.module_format_file_name(),
            options,
            go.get_source_file_meta_data(info.path()),
        )
    })
}

// Go: compiler/program.go:252 GetResolvedProjectReferences
// PORT: see `get_project_reference_from_source`. A reference that did not
// load is None (Go nil).
pub fn get_resolved_project_references() -> Vec<Option<Arc<ResolvedProjectReference>>> {
    with_tables(|tables| {
        tables
            .go
            .as_ref()
            .map(go_frontend::GoSharedState::get_resolved_project_references)
            .unwrap_or_default()
    })
}

// Go: compiler/program.go:2616 GetSymlinkCache
pub fn get_symlink_cache() -> Arc<crate::modulespecifiers::symlinks::KnownSymlinks> {
    // Go: ls/autoimport/aliasresolver.go:150 GetSymlinkCache (unimplemented)
    alias_resolver_unimplemented();
    go_frontend::known_symlinks()
}

// Go: compiler/program.go:213 GetSourceOfProjectReferenceIfOutputIncluded
pub fn get_source_of_project_reference_if_output_included(file: Node) -> String {
    // Go: ls/autoimport/aliasresolver.go:228 GetSourceOfProjectReferenceIfOutputIncluded (unimplemented)
    alias_resolver_unimplemented();
    let info = source_file_info(file);
    with_go(|go| {
        go.get_source_of_project_reference_if_output_included(info.path())
            .unwrap_or_else(|| info.file_name())
            .to_string()
    })
}

/// Go `compiler.NewProgram` for a config that is already parsed, in a
/// one-program process (`tsc`, `goport`). It installs the program for the
/// process, so call it once. `opts.host` carries the trace writer. The
/// files start to bind when the load ends (`start_early_bind`): the caller
/// must not read their bind data before `bind_all`. A cancelled load
/// (ts#64085) gives `None` and installs no program. The checks and the emit
/// of the program stop when `ctx` is done (`GoProgram::run_context`).
pub fn install_new_program(
    ctx: &Context,
    opts: crate::frontend::compiler::ProgramOptions,
) -> Result<Option<&'static GoProgram>, String> {
    go_frontend::install_new_program_with_context(ctx, opts, true)
}

/// Go `compiler.NewProgram` for a multi-program process (watch, language
/// server, tests), with the Go frontend. It loads a new program version and
/// does not make it current: read it inside `core::enter_program`. Call it
/// on the loading thread, which keeps the frontend and the checker pool of
/// the version. `edit_options` is as in `try_load_with`. The version is
/// leaked; `release_program` frees its checker pool.
pub fn try_load_version(
    config_path: &str,
    edit_options: impl FnOnce(&mut CompilerOptions),
) -> Result<&'static GoProgram, String> {
    go_frontend::try_load_version(config_path, edit_options)
}

/// Go `Program.UpdateProgram`: a new version of `old` after an edit of
/// `changed_file` (a file name, relative to the current directory or
/// absolute). It reads `changed_file` from disk again. When the edit keeps
/// the imports and references, the new version shares every other file
/// version with `old` and the second value is true. Else every file is
/// parsed again. `old` stays usable. Loading thread only. With
/// `GOPORT_FREE_FILE_VERSIONS=1`, each new parse of a path that an older
/// version had is a freeable file (`ast::freeable_path`), as in the language
/// server and `tsc --watch`.
pub fn update_program_version(
    old: &'static GoProgram,
    changed_file: &str,
) -> (&'static GoProgram, bool) {
    go_frontend::update_program_version(old, changed_file)
}

/// Go `compiler.NewProgram` and `Program.UpdateProgram` for a
/// multi-program process whose caller builds the frontend program `np`
/// itself (the language server, watch mode). It makes the program version of
/// `np`. It does not make it current: read it inside `core::enter_program`.
/// `previous` is the version that `np` was updated from, if it is still
/// loaded. Call it on the loading thread, after `np` is built with no current
/// program.
pub fn new_program_version(
    np: &Rc<crate::frontend::compiler::NewProgram>,
    previous: Option<&'static GoProgram>,
) -> &'static GoProgram {
    go_frontend::new_program_version(np, previous)
}

/// Binds a file that programs on other threads can have too (`SharedLoads`).
/// Waits when another thread binds it.
pub(crate) fn bind_shared_file(file: Node) {
    if BindNote::known(file).is_none() {
        bind_source_file(file);
        BindNote::of(file);
    }
}

/// Go `binder.BindSourceFile` for a file that no program includes (Go
/// `BindOnce`: a program that includes it later does not bind it again).
pub fn bind_file_outside_program(file: Node) {
    let unbound = !source_file_is_bound(file);
    bind_source_file(file);
    if unbound {
        give_private_name_class_ids(&[file]);
    }
}

/// Frees what the loading thread keeps for `program`: it stops the checker
/// pool (and waits for its workers, which free their checkers and synthetic
/// nodes), removes the frontend program from this thread and takes the
/// program tables (`VersionTables`), which are freed when no other thread
/// holds them. Do not use `program` after this: a read of its tables
/// panics. The frontend program is freed with its last `Rc` holder. The
/// `GoProgram` and the static files stay leaked; a freeable file is freed
/// with its last holder (`ast/file_version.rs`). Panics when `program` is
/// current on this thread.
pub fn release_program(program: &'static GoProgram) {
    drop(release_program_with(program, CheckerPool::shut_down));
}

/// `release_program` that frees the frontend program and the tables only
/// when the result drops. The language server keeps the result until it
/// has sent the answer (`ls_program::release_now`), so these frees are not
/// in the answer time. The checker pool stops at once, as in
/// `release_program`, so the old checkers do not add to the memory of the
/// next program. Watch mode uses `release_program_in_background`.
pub fn release_program_later(program: &'static GoProgram) -> ReleasedProgram {
    release_program_with(program, CheckerPool::shut_down)
}

/// What a released program version keeps until it drops: its frontend
/// program (freed here when no other holder has it) and its tables (freed
/// when no other thread holds them). The version cannot be read in the
/// meantime: its slot is empty.
#[must_use = "dropping it frees the released program at once"]
pub struct ReleasedProgram {
    frontend: Option<Rc<crate::frontend::compiler::NewProgram>>,
    tables: Option<Arc<VersionTables>>,
}

impl Drop for ReleasedProgram {
    fn drop(&mut self) {
        drop(self.tables.take());
        crate::ast::end_pin_epoch();
        // The last holder of the program drops the pins (`ast::DropOldPins`).
        drop(self.frontend.take());
    }
}

/// `release_program` that does not wait for the checker workers: they free
/// their checkers and synthetic nodes on their own threads while the caller
/// goes on (Go frees a program in the background GC), and the program
/// tables go when the last of them ends. `tsc -b` and watch mode use it,
/// so the next project or rebuild does not wait for the free.
pub fn release_program_in_background(program: &'static GoProgram) {
    drop(release_program_with(
        program,
        CheckerPool::shut_down_in_background,
    ));
}

/// `release_program_in_background` that frees the frontend program only
/// when the result drops. The tables go at once, as in
/// `release_program_in_background`: the checker threads keep them until
/// they end, so the last of them frees them in the background. `tsc -b`
/// drops the result when its orchestrator thread would wait anyway.
pub fn release_program_in_background_later(program: &'static GoProgram) -> ReleasedProgram {
    let mut released = release_program_with(program, CheckerPool::shut_down_in_background);
    drop(released.tables.take());
    released
}

/// `release_program` with the pool stop that `shut_down` names. The caller
/// picks when the result drops.
fn release_program_with(
    program: &'static GoProgram,
    shut_down: fn(CheckerPool),
) -> ReleasedProgram {
    assert!(
        !try_prog().is_some_and(|current| std::ptr::eq(current, program)),
        "program {} is released while it is current",
        program.id
    );
    let pool = POOLS.with(|pools| pools.borrow_mut().remove(&program.id));
    if let Some(pool) = pool {
        shut_down(pool);
    }
    // The map borrow ends before the frontend program can be freed.
    let frontend = FRONTENDS.with(|frontends| frontends.borrow_mut().remove(&program.id));
    let tables = program
        .state
        .get()
        .and_then(|state| release_tables(program.id, state));
    ReleasedProgram { frontend, tables }
}

/// The Go frontend program, or None for an alias resolver program. Loading
/// thread only.
pub fn go_frontend_program() -> Option<Rc<crate::frontend::compiler::NewProgram>> {
    go_frontend()
}

// Go: compiler/program.go:2404 ExplainFiles
// ts#64159: Go takes the directory that the names are relative to, and tsc
// passes `Sys.GetCurrentDirectory()` (execute/tsc/emit.go:156).
// PORT: this passes the program host's current directory, which is the
// system's in tsc, so the build lane's caller (`execute/tsc/emit.rs`) keeps
// its call. `explain_files_relative_to` takes the directory.
pub fn explain_files(w: &mut dyn std::io::Write, locale: &crate::locale::Locale) {
    let program = go_frontend().expect("explain files of an alias resolver program");
    let current_directory = program.host().get_current_directory();
    program.explain_files(&prog().run_context(), w, locale, &current_directory);
}

// Go: compiler/program.go:2404 ExplainFiles (ts#64159), with the directory
// that the names are relative to.
pub fn explain_files_relative_to(
    w: &mut dyn std::io::Write,
    locale: &crate::locale::Locale,
    current_directory: &str,
) {
    go_frontend()
        .expect("explain files of an alias resolver program")
        .explain_files(&prog().run_context(), w, locale, current_directory);
}

// Go: compiler/program.go:592 SourceFiles
pub fn source_files() -> Vec<Node> {
    held_tables(prog()).source_files.clone()
}

// Go: compiler/program.go:594 Options
pub fn options() -> &'static CompilerOptions {
    &prog().options
}

// Go: compiler/program.go:609 ContentMapperExtensionForFileName (#4712, ts#65047)
/// The extension of the content mapper that takes the file, or "".
// PORT: the Go frontend program shares the matcher of its command line
// (`GoSharedState`), so checker threads can read it. An alias resolver
// program has none.
pub fn content_mapper_extension_for_file_name(file_name: &str) -> String {
    with_tables(|tables| {
        tables
            .go
            .as_ref()
            .map(|go| go.content_mapper_extension_for_file_name(file_name))
            .unwrap_or_default()
    })
}

// Go: compiler/program.go:613 ContentMapperExtensionRewrites (ts#64581)
/// The output extension rewrites of the content mappers.
// PORT: copied from the command line, so checker and emit threads can read
// them. An alias resolver program has none.
pub fn content_mapper_extension_rewrites() -> Vec<crate::frontend::tspath::ExtensionRewrite> {
    with_tables(|tables| {
        tables
            .go
            .as_ref()
            .map(|go| go.content_mapper_extension_rewrites().to_vec())
            .unwrap_or_default()
    })
}

/// Go `Program.contentMapperDiagnostics` (#4712): the program diagnostics
/// that the loader reports when a content mapper fails for good (Go
/// `processedFiles.contentMapperDiagnostics`). An alias resolver program
/// has none. Loading thread only.
fn content_mapper_diagnostics() -> Vec<Diagnostic> {
    go_frontend()
        .map(|go| go.content_mapper_diagnostics.clone())
        .unwrap_or_default()
}

/// Go `Program.contentMapperOptionDiagnostics` (#4712), made by
/// `collectContentMapperOptionDiagnostics` (see `go_frontend`). An alias
/// resolver program has none.
fn content_mapper_option_diagnostics() -> Vec<Diagnostic> {
    with_tables(|tables| {
        tables
            .go
            .as_ref()
            .map(|go| go.content_mapper_option_diagnostics().to_vec())
            .unwrap_or_default()
    })
}

// Go: compiler/program.go:619 GetConfigFileParsingDiagnostics
// PORT: an alias resolver program has no config, so its list is empty. Go
// has no such method on the alias resolver.
pub fn get_config_file_parsing_diagnostics() -> Vec<Diagnostic> {
    let Some(go) = go_frontend() else {
        return Vec::new();
    };
    go.get_config_file_parsing_diagnostics()
}

// Go: compiler/program.go:657 SingleThreaded, of the current program. Code
// that has a program reads `GoProgram::single_threaded` of it.
pub fn single_threaded() -> bool {
    prog().single_threaded()
}

/// A module resolution of the current program (`get_resolved_module`).
// PERF (chkport1): the leaked tables of a one-program process live to the
// end, so their resolution is borrowed with no reference count change. A
// program version or an alias resolver gives a copy of the `Arc`.
pub enum ResolvedModuleRef {
    Static(&'static ResolvedModule),
    Shared(Arc<ResolvedModule>),
}

impl Deref for ResolvedModuleRef {
    type Target = ResolvedModule;

    #[inline]
    fn deref(&self) -> &ResolvedModule {
        match self {
            ResolvedModuleRef::Static(module) => module,
            ResolvedModuleRef::Shared(module) => module,
        }
    }
}

// Go: compiler/program.go:720 GetResolvedModule
// PERF: the stored resolution is shared, not copied.
pub fn get_resolved_module(
    file: Node,
    module_reference: &str,
    mode: ResolutionMode,
) -> Option<ResolvedModuleRef> {
    // Go: ls/autoimport/aliasresolver.go:123 GetResolvedModule (never nil)
    if let Some(resolver) = alias_resolver() {
        return Some(ResolvedModuleRef::Shared(resolver.resolved_module(
            file,
            module_reference,
            mode,
        )));
    }
    if let TablesSlot::Leaked(tables) = &state().tables {
        return tables
            .go()
            .get_resolved_module(file, module_reference, mode)
            .map(|module| ResolvedModuleRef::Static(module));
    }
    with_go(|go| {
        go.get_resolved_module(file, module_reference, mode)
            .cloned()
    })
    .map(ResolvedModuleRef::Shared)
}

// Go: compiler/program.go:729 GetResolvedModuleFromModuleSpecifier
pub fn get_resolved_module_from_module_specifier(
    file: Node,
    module_specifier: Node,
) -> Option<ResolvedModule> {
    // Go: ls/autoimport/aliasresolver.go:223 GetResolvedModuleFromModuleSpecifier (unimplemented)
    alias_resolver_unimplemented();
    if !is_string_literal_like(module_specifier) {
        panic!("moduleSpecifier must be a StringLiteralLike");
    }
    let mode = get_mode_for_usage_location(file, module_specifier);
    get_resolved_module(file, module_specifier.text(), mode).map(|module| (*module).clone())
}

// Go: compiler/program.go:1935 GetSourceFileMetaData
pub fn get_source_file_meta_data(path: &Path) -> SourceFileMetaData {
    // Go: ls/autoimport/aliasresolver.go:155 GetSourceFileMetaData (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.get_source_file_meta_data(path).clone())
}

// Go: compiler/program.go:1939 GetEmitModuleFormatOfFile (ts#65432)
pub fn get_emit_module_format_of_file(source_file: Node) -> ModuleKind {
    // Go: ls/autoimport/aliasresolver.go:103 GetEmitModuleFormatOfFile
    if state().alias_resolver {
        return ModuleKind::ES_NEXT;
    }
    // PORT: Go `sourceFile.FileName()` dereferences a nil file, for example
    // the context file of a node builder with no enclosing declaration
    // (checker/nodebuilderimpl.go:687). The port's file info of nil has no
    // name.
    if source_file.is_nil() {
        // Go calls `(*SourceFile).FileName` through the `HasFileName` method
        // table (not inlined), which loads `parseOptions.FileName` (offset
        // 0x50) first: addr=0x50 (ast.go:2629).
        crate::core::go_nil_dereference_at(0x50);
    }
    with_file_options_and_meta(source_file, get_emit_module_format_of_file_worker)
}

// Go: compiler/program.go:1943 GetEmitSyntaxForUsageLocation (ts#65432)
pub fn get_emit_syntax_for_usage_location(source_file: Node, location: Node) -> ResolutionMode {
    // Go: ls/autoimport/aliasresolver.go:108 GetEmitSyntaxForUsageLocation
    if state().alias_resolver {
        return ModuleKind::ES_NEXT;
    }
    with_file_options_and_meta(source_file, |file_name, options, meta| {
        get_emit_syntax_for_usage_location_worker(file_name, meta, location, options)
    })
}

// Go: compiler/program.go:1947 GetImpliedNodeFormatForEmit (ts#65432)
pub fn get_implied_node_format_for_emit(source_file: Node) -> ResolutionMode {
    // Go: ls/autoimport/aliasresolver.go:113 GetImpliedNodeFormatForEmit
    if state().alias_resolver {
        return ModuleKind::ES_NEXT;
    }
    with_file_options_and_meta(source_file, |file_name, options, meta| {
        get_implied_node_format_for_emit_worker(file_name, options.get_emit_module_kind(), meta)
    })
}

// Go: compiler/program.go:1951 GetModeForUsageLocation (ts#65432)
pub fn get_mode_for_usage_location(source_file: Node, location: Node) -> ResolutionMode {
    // Go: ls/autoimport/aliasresolver.go:118 GetModeForUsageLocation
    if state().alias_resolver {
        return ModuleKind::ES_NEXT;
    }
    with_file_options_and_meta(source_file, |file_name, options, meta| {
        get_mode_for_usage_location_worker(file_name, meta, location, options)
    })
}

// Go: compiler/program.go:1972 GetDefaultResolutionModeForFile (ts#65432)
pub fn get_default_resolution_mode_for_file(source_file: Node) -> ResolutionMode {
    // Go: ls/autoimport/aliasresolver.go:98 GetDefaultResolutionModeForFile
    if state().alias_resolver {
        return ModuleKind::ES_NEXT;
    }
    with_file_options_and_meta(source_file, |file_name, options, meta| {
        get_default_resolution_mode_for_file_worker(file_name, meta, options)
    })
}

// Go: compiler/program.go:1976 IsSourceFileDefaultLibrary
// Go: ls/autoimport/aliasresolver.go:233 IsSourceFileDefaultLibrary (false)
pub fn is_source_file_default_library(path: &Path) -> bool {
    with_tables(|tables| {
        let go = tables.go.as_ref();
        go.is_some_and(|go| go.is_source_file_default_library(path))
    })
}

// Go: compiler/program.go:1995 CommonSourceDirectory
// PORT: the Go frontend sets it when it builds the program
// (`go_frontend::common_source_directory_of`).
pub fn common_source_directory() -> &'static str {
    // Go: ls/autoimport/aliasresolver.go:160 CommonSourceDirectory (unimplemented)
    alias_resolver_unimplemented();
    state()
        .common_source_directory
        .expect("the Go frontend sets the common source directory")
}

// Go: compiler/program.go:2510 IsSourceFileFromExternalLibrary
pub fn is_source_file_from_external_library(file: Node) -> bool {
    let info = source_file_info(file);
    with_go(|go| go.is_source_file_from_external_library(info.path()))
}

// Go: compiler/program.go:1582 IsEmitBlocked
pub fn is_emit_blocked(emit_file_name: &str) -> bool {
    with_go(|go| go.is_emit_blocked(emit_file_name))
}

// Go: compiler/program.go:2525 SourceFileMayBeEmitted
pub fn source_file_may_be_emitted(source_file: Node, force_dts_emit: bool) -> bool {
    // Go: ls/autoimport/aliasresolver.go:243 SourceFileMayBeEmitted (unimplemented)
    alias_resolver_unimplemented();
    source_file_may_be_emitted_worker(source_file, force_dts_emit, false)
}

// Go: compiler/emitter.go:498 sourceFileMayBeEmitted
fn source_file_may_be_emitted_worker(
    source_file: Node,
    force_dts_emit: bool,
    force_js_emit: bool,
) -> bool {
    let options = &prog().options;
    let info = source_file_info(source_file);
    // Js files are emitted only if option is enabled
    if !force_js_emit && options.no_emit_for_js_files.is_true() && is_source_file_js(source_file) {
        return false;
    }
    // Declaration files are not emitted
    if info.is_declaration_file {
        return false;
    }
    // #4712
    // Runtime output for content-mapped files is owned by the external content mapper or build tool. Only
    // include them in the emit set when their transformed TypeScript can produce declarations.
    if !source_file_content_mapper(source_file).is_empty()
        && !force_dts_emit
        && !options.get_emit_declarations()
    {
        return false;
    }
    // Source file from node_modules are not emitted
    if is_source_file_from_external_library(source_file) {
        return false;
    }
    // forcing dts emit => file needs to be emitted
    if force_dts_emit || force_js_emit {
        return true;
    }
    // Source files from referenced projects are not emitted
    if get_project_reference_from_source(info.path()).is_some() {
        return false;
    }
    // Any non json file should be emitted
    if !is_json_source_file(source_file) {
        return true;
    }
    json_file_may_be_emitted(
        info.file_name(),
        options,
        get_current_directory(),
        use_case_sensitive_file_names(),
    )
}

// Go: compiler/program.go:2344 GetSourceFile
pub fn get_source_file(file_name: &str) -> Node {
    // Go: ls/autoimport/aliasresolver.go:79 GetSourceFile
    if let Some(resolver) = alias_resolver() {
        return resolver.source_file(file_name);
    }
    let path = tspath::to_path(
        file_name,
        get_current_directory(),
        use_case_sensitive_file_names(),
    );
    get_source_file_by_path(&path)
}

// Go: compiler/program.go:2367 GetSourceFileByPath
pub fn get_source_file_by_path(path: &Path) -> Node {
    with_go(|go| go.get_source_file_by_path(path))
}

// Go: compiler/program.go:2348 GetSourceFileForResolvedModule
// ts#64159: a lookup by the resolution's path (`resolved_path`).
pub fn get_source_file_for_resolved_module(resolved: &ResolvedModule) -> Node {
    // Go: ls/autoimport/aliasresolver.go:137 GetSourceFileForResolvedModule
    if let Some(resolver) = alias_resolver() {
        return resolver.source_file_for_resolved_module(resolved);
    }
    with_go(|go| {
        go.get_source_file_with_redirect(&resolved.resolved_file_name, &resolved.resolved_path)
    })
}

// Go: compiler/program.go:205 GetRedirectTargets
pub fn get_redirect_targets(path: &Path) -> Vec<String> {
    // Go: ls/autoimport/aliasresolver.go:218 GetRedirectTargets (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.get_redirect_targets(path))
}

// Go: compiler/program.go:282 GetSourceFileFromReference
// PORT: Go has no such method on the alias resolver.
pub fn get_source_file_from_reference(origin: Node, r: &FileReference) -> Node {
    alias_resolver_unimplemented();
    with_go(|go| go.get_source_file_from_reference(origin, r))
}

// Go: outputpaths/outputpaths.go:53 GetOutputPathsFor, called by
// compiler/emitHost.go:91 emitHost.GetOutputPathsFor and Program.Emit with
// the program options.
// PORT: Go reads three fields of the source file (#4712: the content
// mapper). It is named for the emit host method so it does not clash with
// the frontend `get_output_paths_for` in the frontend prelude.
pub fn get_output_paths_for_source_file(
    file: Node,
    host: &dyn crate::frontend::outputpaths::OutputPathsHost,
    force: crate::frontend::outputpaths::ForceEmitPaths,
) -> crate::frontend::outputpaths::OutputPaths {
    let info = source_file_info(file);
    crate::frontend::outputpaths::get_output_paths_for_file(
        info.file_name(),
        info.script_kind,
        source_file_content_mapper(file),
        options(),
        host,
        force,
    )
}

// Go: compiler/program.go:2514 GetJSXRuntimeImportSpecifier
// Go: compiler/fileloader.go:162 jsxRuntimeImportSpecifier (the value the loader records)
// PORT: the Go frontend loader records the value and its synthetic import
// (Go `createSyntheticImport`).
pub fn get_jsx_runtime_import_specifier(path: &Path) -> (String, Node) {
    // Go: ls/autoimport/aliasresolver.go:188 GetJSXRuntimeImportSpecifier
    // (no specifier, ts#64417)
    if state().alias_resolver {
        return (String::new(), Node::NIL);
    }
    with_go(|go| go.get_jsx_runtime_import_specifier(path))
}

// Go: compiler/program.go:2521 GetImportHelpersImportSpecifier
// PORT: the Go frontend loader records the synthetic imports.
pub fn get_import_helpers_import_specifier(path: &Path) -> Node {
    // Go: ls/autoimport/aliasresolver.go:183 GetImportHelpersImportSpecifier (unimplemented)
    alias_resolver_unimplemented();
    with_go(|go| go.get_import_helpers_import_specifier(path))
}

// Go: compiler/program.go:750 GetPackagesMap
// PORT: made once per program version, as Go `packagesMapOnce`, and kept
// in its tables. The checker copies it (`Checker::get_packages_map`).
pub fn get_packages_map() -> Arc<FxHashMap<String, bool>> {
    with_tables(|tables| {
        Arc::clone(
            tables
                .packages_map
                .get_or_init(|| Arc::new(packages_map(tables))),
        )
    })
}

// Go: compiler/program.go:147 packagesMapOnce (the func it runs)
// Go: checker/utilities.go:1829 getPackagesMap (the same body)
// PORT: an alias resolver program has no resolutions
// (ls/autoimport/aliasresolver.go:142 GetResolvedModules gives nil).
fn packages_map(tables: &VersionTables) -> FxHashMap<String, bool> {
    let mut packages_map: FxHashMap<String, bool> = FxHashMap::default();
    let Some(go) = &tables.go else {
        return packages_map;
    };
    for module in go.resolved_modules() {
        let name = &module.package_id.name;
        if !name.is_empty() {
            *packages_map.entry(name.clone()).or_default() |= module.extension == ".d.ts";
        }
    }
    packages_map
}

// ---------------------------------------------------------------------------
// Checker pool (Go compiler/checkerpool.go)
// PORT: Go runs one goroutine task per checker on a work group. A Rust
// checker is not Send (it holds Rc and thread-local state), so each checker
// is made on its own worker thread and stays there. The loading thread
// sends jobs to the workers and waits for the results, which it merges in
// file order. Each checker sees only its own files, in file order, so the
// results match the Go grouping and do not depend on thread timing.
// ---------------------------------------------------------------------------

thread_local! {
    /// The checker pools of the loading thread, by `GoProgram::id`.
    static POOLS: RefCell<FxHashMap<u32, CheckerPool>> = RefCell::new(FxHashMap::default());
    /// The checker of a worker thread. It is in a box, because the binary
    /// holds the first value of each thread local and every thread copies it
    /// (9 KB for a `Checker`).
    static WORKER_CHECKER: RefCell<Option<Box<Checker>>> = const { RefCell::new(None) };
    /// The panic of `Checker::new` on a worker thread. Each job that needs the
    /// checker ends with it.
    static NEW_CHECKER_PANIC: std::cell::OnceCell<go_frontend::PanicCopy> =
        const { std::cell::OnceCell::new() };
    /// The pool index of the checker of a worker thread.
    static WORKER_INDEX: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Set on a worker thread when `CheckerPool::stop` freed its checker and
    /// synthetic nodes.
    static WORKER_RELEASED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Set on a worker thread after a job with a panic that ends the process
    /// of Go (`ends_other_goroutines`).
    #[cfg(not(target_family = "wasm"))]
    static WORKER_GO_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The thread-local state that a checker worker starts from: the current
/// program and its tables. The language server's cross-project search
/// threads start from it too (`ls/search_thread.rs`). The thread keeps the
/// program tables until it ends, so it can finish its work after the program
/// is released, as a Go goroutine that holds the program does.
pub struct WorkerSeed {
    program: &'static GoProgram,
    tables: Option<(u32, Arc<VersionTables>)>,
}

impl WorkerSeed {
    pub fn take() -> Self {
        // The new thread cannot build them: it has no frontend program.
        go_frontend::build_lazy_shared_state();
        Self::take_unbuilt()
    }

    /// `take` without building the shared state values that the program
    /// makes on first use (`go_frontend::build_lazy_shared_state`): for a
    /// bind thread, which does not read them, and for a search thread of the
    /// language server, which asks for them
    /// (`ls_program::ask_for_symlink_cache`).
    pub fn take_unbuilt() -> Self {
        Self {
            program: prog(),
            tables: current_tables(),
        }
    }

    pub fn install(self) {
        crate::core::set_thread_program(Some(self.program));
        if let Some(tables) = self.tables {
            TABLES.with(|cache| *cache.borrow_mut() = Some(tables));
        }
    }
}

/// Runs `f` on a new thread that starts from this thread's state and has
/// the Go stack size, as a checker, bind, emit or search thread does
/// (`WorkerSeed`). Tests use it.
pub fn spawn_seeded_thread<R: Send + 'static>(
    f: impl FnOnce() -> R + Send + 'static,
) -> std::thread::JoinHandle<R> {
    let seed = WorkerSeed::take();
    crate::core::GoThread::new()
        .stack_size(crate::gostd::stack::max_stack_size())
        .spawn(move || {
            seed.install();
            f()
        })
}

/// Sets the number of checkers of the current program, which has none yet. Returns the
/// number that it will have: the option `checkers` and `--singleThreaded` come first.
// PORT: not in Go.
pub fn set_checker_count(count: usize) -> usize {
    let is_first = prog().checker_count.set(count).is_ok();
    assert!(
        is_first && !checker_pool_created(),
        "the program has checkers"
    );
    checker_count()
}

/// What `set_checker_gate` sets.
pub type CheckerGate = Box<dyn Fn(usize) -> bool + Send + Sync>;

/// Each checker thread of the current program, which has none yet, calls `gate` with
/// the index of its checker before it makes the checker. So the thread can wait there.
/// False: nobody needs the checker, and a job for it panics.
// PORT: not in Go.
pub fn set_checker_gate(gate: CheckerGate) {
    let is_first = prog().checker_gate.set(gate).is_ok();
    assert!(
        is_first && !checker_pool_created(),
        "the program has checkers"
    );
}

fn checker_count() -> usize {
    let program = prog();
    let files = held_tables(program).source_files.len();
    if let Some(&count) = program.checker_count.get()
        && program.options.checkers.is_none()
        && !program.single_threaded()
    {
        return limit_checkers(count as i64, files);
    }
    let np = go_frontend_program();
    checker_count_of(
        program.single_threaded(),
        program.options.checkers,
        files,
        || {
            np.as_deref()
                .map_or_else(crate::fast_mode::Size::default, program_size)
        },
    )
}

/// What fast mode knows of a program before the check.
fn program_size(np: &crate::frontend::compiler::NewProgram) -> crate::fast_mode::Size {
    let mut size = crate::fast_mode::Size::default();
    for file in np.files.iter() {
        if !file.is_declaration_file {
            size.source_files += 1;
            size.source_nodes += file.node_count;
            size.largest_file = size.largest_file.max(file.node_count);
        }
    }
    size
}

/// `Size::pays_beside_others` of `np`.
pub fn pays_beside_others(np: &crate::frontend::compiler::NewProgram) -> bool {
    program_size(np).pays_beside_others()
}

/// PORT: not in Go. False when fast mode has nothing to share out: one checker,
/// few cores and no `--checkers` (`has_cores_for_store`), or a program that is too
/// small for a store (`Size::pays_for_store`). Then it is checked as in default
/// mode. So is one in a process that has made so many stores that the costs of
/// values can run out (`are_scarce`).
fn has_files_to_share(np: &crate::frontend::compiler::NewProgram) -> bool {
    if crate::fast_mode::enabled()
        && (goport_cell::cost::are_scarce()
            // A trace tells what each checker of Go does, and with which types.
            || crate::tracing::get().is_some())
    {
        return false;
    }
    crate::fast_mode::enabled() && crate::fast_mode::tests_store()
        || !np.single_threaded()
            && (np.options().checkers)
                .map_or_else(crate::fast_mode::has_cores_for_store, |count| count != 1)
            && program_size(np).pays_for_store()
}

// Go: compiler/checkerpool.go:310 newCheckerPoolWithTracing (the count)
fn checker_count_of(
    single_threaded: bool,
    checkers: Option<i64>,
    files: usize,
    size: impl FnOnce() -> crate::fast_mode::Size,
) -> usize {
    let mut checker_count: i64 = 4;
    let store_threads =
        || crate::fast_mode::store_threads().filter(|_| crate::fast_mode::enabled());
    if single_threaded {
        checker_count = 1;
    } else if let Some(threads) = store_threads() {
        checker_count = threads as i64;
    } else if let Some(count) = checkers {
        checker_count = count;
    } else if crate::fast_mode::enabled() {
        // PORT: not in Go (fastmode1): fast mode's count.
        checker_count = crate::fast_mode::checker_count(size()) as i64;
    }
    limit_checkers(checker_count, files)
}

/// The checker count of exact mode, also when the program is in fast mode.
fn go_checker_count(np: &crate::frontend::compiler::NewProgram) -> usize {
    let count = np.options().checkers.map_or(4, i64::from);
    let count = if np.single_threaded() { 1 } else { count };
    limit_checkers(count, np.files.len())
}

/// The count of Go for a program that wants `count` checkers.
fn limit_checkers(count: i64, files: usize) -> usize {
    count.min(files as i64).min(256).max(1) as usize
}

// Go: compiler/checkerpool.go:383 createCheckers
// PORT: binding runs first on this thread, so no worker binds and every
// worker starts from the same bound program and thread-local state.
// The file associations (#4313) come from the Go frontend program
// (`ls_program::take_checker_split`, which a thread may have made ahead).
// An alias resolver program has no frontend, so it keeps the round-robin
// order; Go gives it no checker pool.
// Go makes the checkers (checkerpool.go:370), then the associations
// (:383). PERF: the checker threads make their checkers while this thread
// makes the associations. A checker reads them only in a job, and the jobs
// come after this returns. Making the associations reads the program and
// changes no state that the threads copied (`WorkerSeed`).
// PORT: `restart_checkers` (not in Go) makes a second pool of the program.
fn create_checkers() -> CheckerPool {
    bind_all();
    // Go builds the include processor diagnostics at their first read, and
    // a checker reads them only after the bind that its creation runs. The
    // checker threads read the copy that this thread builds here, after the
    // bind (`go_frontend::fill_include_diagnostics`).
    if let Some(np) = go_frontend_program() {
        go_frontend::fill_include_diagnostics(&np);
    }
    let count = checker_count();
    let mut pool = start_checkers(count, uses_store(), Checker::new);
    let tables = held_tables(prog());
    let associations = match go_frontend_program() {
        Some(np) => {
            let (associations, split) = ls_program::take_checker_split(&np, count);
            if split.is_some() {
                (tables.go_split).plan(&np, go_checker_count(&np));
            }
            pool.split = split;
            associations
        }
        None => (0..tables.source_files.len()).map(|i| i % count).collect(),
    };
    let file_associations = tables.file_associations.get_or_init(|| {
        let mut checkers = Vec::new();
        checkers.resize_with(tables.file_id_limit(), AtomicUsize::default);
        checkers
    });
    for (file, checker) in tables.source_files.iter().zip(associations) {
        file_associations[file.file_index()].store(checker, Ordering::Relaxed);
    }
    pool
}

/// Fast mode: the checker of Go that has `file`, and the place of the file in the
/// program. The checker takes its files in the order of the program.
fn place_in_go(file: Node) -> (usize, usize) {
    with_tables(|tables| {
        let places = || places_with(tables, tables.go_split.checkers());
        tables.places_in_go.get_or_init(places)[file.file_index()]
    })
}

/// By file index: the entry of `checkers`, and the place of the file in the
/// program.
fn places_with(tables: &VersionTables, checkers: &[usize]) -> Vec<(usize, usize)> {
    let mut places = vec![(0, 0); tables.file_id_limit()];
    for (at, (file, &checker)) in tables.source_files.iter().zip(checkers).enumerate() {
        places[file.file_index()] = (checker, at);
    }
    places
}

/// Fast mode: how many files a checker of Go has at most in a line
/// (`line_before`), about, in a program with so many files that 16 checkers have
/// more.
const FILES_IN_LINE: usize = 16;

/// Fast mode: `files_to_check_before` takes the files of Go when they have so many
/// nodes more than the line, or fewer. The check of these takes about 5 ms.
const MORE_NODES_OF_GO: usize = 20_000;

/// Fast mode: with fewer nodes to check, the lines are the ones of Go. Its
/// checkers need about 30 ms for each. So the pass and the check of the whole
/// program (`second_check.rs`) give one answer.
const NODES_FOR_LINES: usize = 100_000;

/// Fast mode: as `place_in_go`, when Go has many checkers: 16, or more in a large
/// program. Then a checker has few files, and they belong together. This is its
/// line. In a program for which Go gives one answer with each number of
/// checkers, no other file can change what it says about `file`. In a small
/// program, and with `--checkers`, the lines are the ones of `place_in_go`.
fn place_in_line(file: Node) -> (usize, usize) {
    let place = |tables: &VersionTables| Some(places_in_lines(tables)?[file.file_index()]);
    with_tables(place).unwrap_or_else(|| place_in_go(file))
}

/// Fast mode: true when the line of a file has all files that can ask before it:
/// the lines are the ones of `place_in_go`, or there are few files.
fn is_in_line_of_go() -> bool {
    with_tables(|tables| places_in_lines(tables).is_none()) || is_small_program()
}

fn places_in_lines(tables: &VersionTables) -> Option<&Vec<(usize, usize)>> {
    let places = || {
        let files = tables.source_files.iter();
        let checked = files.filter(|&&file| !skip_type_checking(file, false));
        let (count, nodes) = checked.fold((0, 0), |(count, nodes), &file| {
            (count + 1, nodes + source_file_info(file).node_count)
        });
        let count = (count / FILES_IN_LINE).clamp(16, 256);
        (options().checkers.is_none() && nodes >= NODES_FOR_LINES).then(|| {
            let lines = tables.go_split.split(count);
            // All files of a line have one checker with Go's own number, too.
            let of_go = tables.go_split.checkers().iter().zip(lines);
            let lines: Vec<usize> = of_go.map(|(of_go, line)| of_go * count + line).collect();
            places_with(tables, &lines)
        })
    };
    tables.places_in_lines.get_or_init(places).as_ref()
}

/// Fast mode: the program has so few files that are no declaration files that each
/// one is alone in its line, or nearly.
pub(crate) fn is_small_program() -> bool {
    with_tables(|tables| {
        *tables.is_small.get_or_init(|| {
            let files = checked_files().into_iter();
            let files = files.filter(|&file| !source_file_info(file).is_declaration_file);
            files.count() <= FILES_IN_LINE
        })
    })
}

/// Fast mode: the files that are checked before `file` in its line.
pub(crate) fn line_before(file: Node) -> Vec<Node> {
    files_before(file, place_in_line)
}

fn files_before(file: Node, place: fn(Node) -> (usize, usize)) -> Vec<Node> {
    let (checker, at) = place(file);
    let before = with_tables(|tables| tables.source_files[..at].to_vec());
    before
        .into_iter()
        .filter(|&other| place(other).0 == checker && !skip_type_checking(other, false))
        .collect()
}

/// Fast mode: the files that a check of only `file` as Go does it needs before
/// it. True when they are all files that its checker of Go has before it. They
/// are when these are few. Else they are the ones of its line, and the check
/// says what Go says only when the order of the files does not show.
pub(crate) fn files_to_check_before(file: Node) -> (Vec<Node>, bool) {
    let line = line_before(file);
    if with_tables(|tables| places_in_lines(tables).is_none()) {
        return (line, true);
    }
    let of_go = files_before(file, place_in_go);
    let nodes = |files: &[Node]| -> usize {
        let nodes = files.iter().map(|&file| source_file_info(file).node_count);
        nodes.sum()
    };
    if nodes(&of_go) <= nodes(&line) + MORE_NODES_OF_GO {
        return (of_go, true);
    }
    (line, false)
}

/// Fast mode: true when a file imports `module` in the module kind (ESM or
/// CommonJS) that fewer imports of the program have.
pub fn has_rare_import(module: Node) -> bool {
    with_tables(|tables| {
        let rare = tables.rare_imports.get_or_init(|| {
            let go = tables.go();
            let (mut esm, mut common_js) = (Vec::new(), Vec::new());
            for (mode, module) in go.resolved_modules_by_mode() {
                match mode {
                    ModuleKind::ES_NEXT => esm.push(module),
                    ModuleKind::COMMON_JS => common_js.push(module),
                    _ => {}
                }
            }
            let is_esm = esm.len() < common_js.len();
            let rare = if is_esm { esm } else { common_js };
            let file = |module: &ResolvedModule| {
                go.get_source_file_with_redirect(&module.resolved_file_name, &module.resolved_path)
            };
            rare.into_iter().map(file).collect()
        });
        rare.contains(&module)
    })
}

/// Fast mode: true when one checker of Go checks both files, and `file` before
/// `other`.
pub fn goes_before(file: Node, other: Node) -> bool {
    let ((checker, at), (other_checker, other_at)) = (place_in_go(file), place_in_go(other));
    checker == other_checker && at < other_at
}

/// Fast mode: true when `file` is checked before `other` in the line of both.
pub fn comes_before(file: Node, other: Node) -> bool {
    let ((line, at), (other_line, other_at)) = (place_in_line(file), place_in_line(other));
    line == other_line && at < other_at
}

/// True when the checkers of the current program are workers of a store
/// (`checker/worker.rs`). They forget what belongs to a file with the job of
/// the file, so each later question about a file is a job of its own, and the
/// jobs of the check make the outputs (`file_jobs`).
pub(crate) fn uses_store() -> bool {
    crate::fast_mode::enabled()
}

/// PORT: not in Go. Starts the split that the current program needs when it
/// leaves its store before it has checkers (`leave_store`).
pub(crate) fn start_go_split() {
    if let Some(np) = go_frontend_program() {
        ls_program::start_checker_associations(&np);
    }
}

/// PORT: not in Go. The current program has the checkers of Go's default split
/// from now on, and no store. Before the first checker is made this costs
/// nothing.
pub(crate) fn leave_store() {
    if !uses_store() {
        return;
    }
    let id = prog().id;
    if POOLS.with(|pools| pools.borrow().contains_key(&id)) {
        restart_checkers();
    } else {
        crate::fast_mode::check_as_go(prog());
    }
}

/// PORT: not in Go. Ends the checkers of the current program and makes new
/// ones, which check with Go's default split (`fast_mode::check_as_go`).
fn restart_checkers() {
    if prog().is_cancelled() {
        // The checks and the emit that follow do nothing.
        return;
    }
    end_checkers();
    // Makes the new ones: a file has another checker now.
    with_pool(|_| ());
}

/// The first half of `restart_checkers`.
fn end_checkers() {
    // The workers of a store use the objects of each other, so none can go
    // while one still checks a file.
    for_each_checker_parallel(|_, _| ());
    goport_cell::writers::stop();
    crate::fast_mode::check_as_go(prog());
    prog().checks_again.store(true, Ordering::Relaxed);
    let id = prog().id;
    let pool = POOLS.with(|pools| pools.borrow_mut().remove(&id));
    // This waits, so the old checkers do not see the new state.
    pool.expect("checker pool").shut_down();
    with_declaration_diagnostic_cache(FxHashMap::clear);
    file_jobs::drop_planned_emit();
}

/// What the first checker of a store gives to the others.
#[cfg(not(target_family = "wasm"))]
type FirstStart = Result<crate::checker::worker::Start, go_frontend::PanicCopy>;

/// The checker of worker `index`, or the panic that ended its start. The
/// first one of a store also gives its start to the others.
#[cfg(not(target_family = "wasm"))]
fn new_worker_checker(
    index: usize,
    store: bool,
    new: fn(usize) -> Checker,
    start: Option<goport_cell::channel::Receiver<FirstStart>>,
    give: Vec<goport_cell::channel::Sender<FirstStart>>,
) -> Result<Box<Checker>, go_frontend::PanicCopy> {
    let start = match start {
        Some(start) => Some(start.recv().expect("the start of the first checker")?),
        None => None,
    };
    let is_first = store && index == 0;
    let new = std::panic::AssertUnwindSafe(|| match start {
        Some(start) => Box::new(Checker::with_start(index, start)),
        None => {
            let mut checker = Box::new(new(index));
            if is_first {
                checker.end_start();
            }
            checker
        }
    });
    let checker =
        std::panic::catch_unwind(new).map_err(|payload| go_frontend::PanicCopy::of(&*payload));
    for give in give {
        let _ = give.send(match &checker {
            Ok(checker) => Ok(checker.start()),
            Err(panic) => Err(panic.copy()),
        });
    }
    Ok(if is_first {
        checker?.into_worker()
    } else {
        checker?
    })
}

/// Starts `count` checker workers, each on its own thread with its own
/// checker, and returns the pool. `new` makes the checkers that do not go on
/// after the start of another one.
#[cfg(not(target_family = "wasm"))]
fn start_checkers(count: usize, store: bool, new: fn(usize) -> Checker) -> CheckerPool {
    // The checkers of a store go on after one start, which the first makes.
    let others = if store { count - 1 } else { 0 };
    let (mut give, take): (Vec<_>, Vec<_>) = (0..others)
        .map(|_| goport_cell::channel::channel::<FirstStart>())
        .unzip();
    let mut take = take.into_iter();
    let (workers, threads): (Vec<_>, Vec<_>) = (0..count)
        .map(|index| {
            let (sender, receiver) = goport_cell::channel::channel::<Job>();
            let seed = WorkerSeed::take();
            let start = if index > 0 { take.next() } else { None };
            let give = std::mem::take(&mut give);
            let thread = crate::core::GoThread::new()
                .name(format!("checker-{index}"))
                .stack_size(crate::gostd::stack::max_stack_size())
                .spawn(move || {
                    seed.install();
                    let gate = prog().checker_gate.get();
                    if gate.is_none_or(|gate| gate(index)) {
                        match new_worker_checker(index, store, new, start, give) {
                            Ok(checker) => WORKER_CHECKER.set(Some(checker)),
                            Err(panic) => NEW_CHECKER_PANIC.with(|slot| drop(slot.set(panic))),
                        }
                    }
                    WORKER_INDEX.with(|slot| slot.set(Some(index)));
                    for job in receiver {
                        job();
                    }
                    // In a one-program process the queue closes only when
                    // the loading thread ends, after every job sent its
                    // result, so this runs once per checker, at the end of
                    // the process. Like Go, which never frees a checker, the
                    // checker and its synthetic nodes are not dropped: that
                    // cost 0.83% of query CPU. `release_program` frees them
                    // first (`CheckerPool::stop`), so a released program does
                    // not leak them.
                    if !WORKER_RELEASED.with(std::cell::Cell::get) {
                        std::mem::forget(WORKER_CHECKER.with(|slot| slot.borrow_mut().take()));
                        forget_ended_checkers();
                        forget_synthetic_nodes();
                    }
                });
            (sender, thread)
        })
        .unzip();
    CheckerPool {
        workers,
        threads,
        emit: None,
        split: None,
        pass: None,
        next_pass: None,
        store: StoreOnly::new(store, StoreAnswers::default),
    }
}

/// wasm has one thread: each checker is made on the loading thread by its
/// first job (`InlineChecker::into_checker`).
#[cfg(target_family = "wasm")]
fn start_checkers(count: usize, _store: bool, _new: fn(usize) -> Checker) -> CheckerPool {
    CheckerPool {
        checkers: (0..count).map(|_| InlineChecker::Unmade).collect(),
        split: None,
        pass: None,
        next_pass: None,
        store: StoreOnly::default(),
    }
}

/// wasm: a checker of the inline pool. Making it on its first job, and
/// dropping it when the caller is done with it (`release_checker`), keeps
/// only the checkers in use alive: the jobs run one after the other.
#[cfg(target_family = "wasm")]
enum InlineChecker {
    /// No job has run yet.
    Unmade,
    Made(Box<Checker>),
    /// A job runs with the checker.
    Busy,
    /// `release_checker` dropped it.
    Released,
}

#[cfg(target_family = "wasm")]
impl InlineChecker {
    /// The checker for a job: checker `index`, made first when no job has
    /// run yet. Its slot is `Busy` until the caller puts it back.
    fn into_checker(self, index: usize) -> Box<Checker> {
        match self {
            InlineChecker::Unmade => Box::new(Checker::new(index)),
            InlineChecker::Made(checker) => checker,
            InlineChecker::Busy => std::panic!("checker {index} in use"),
            InlineChecker::Released => std::panic!("checker {index} used after its release"),
        }
    }
}

/// wasm: drops checker `index` of the current program's pool, as its
/// worker would when the program is released, so its tables are freed
/// before the next checker is made. A later job for it panics. Native
/// checkers live until the program is released, or `end_checker`.
#[cfg(target_family = "wasm")]
pub fn release_checker(index: usize) {
    let id = prog().id;
    let slot = POOLS.with(|pools| {
        let mut pools = pools.borrow_mut();
        let slot = pools.get_mut(&id)?.checkers.get_mut(index)?;
        Some(std::mem::replace(slot, InlineChecker::Released))
    });
    // The drop runs outside the pool borrow.
    if let Some(InlineChecker::Busy) = slot {
        std::panic!("checker {index} released while in use");
    }
}

/// Frees checker `index` of the current program behind the jobs that were sent to it.
/// Do not call it for a store, whose workers use the memory of each other. A later job
/// for the checker panics.
#[cfg(not(target_family = "wasm"))]
pub fn end_checker(index: usize) {
    assert!(!pool_has_store(), "a store ends as a whole");
    drop(send_thread_job(index, || {
        drop(WORKER_CHECKER.with(|slot| slot.borrow_mut().take()));
        free_synthetic_nodes();
    }));
}

/// PORT: not in Go (perf). Sends each checker thread of the current
/// program a job that borrows no checker and drops a value that `signal`
/// makes. It runs after the jobs sent to that thread before. When the
/// program has an emit pool, one more value drops when the emits that
/// started before have ended (`EmitPoolSender::token`). So when every value
/// has dropped, the check and emit jobs sent before are done; a value also
/// drops when its job can no longer run (the thread ended). All values drop
/// after a panic that ends the process of Go: another checker can run on until
/// its stack is full (see `wait_jobs`). Returns how many values it made: 0 when
/// the program has no checker pool on this thread.
/// `tsc -b` learns this way that the check and emit that a task started are
/// done (build/orchestrator.rs `build_all_tasks`).
#[cfg(not(target_family = "wasm"))]
pub fn send_checker_barrier<T: Send + 'static>(signal: impl Fn() -> T) -> usize {
    let id = prog().id;
    POOLS.with(|pools| {
        let mut pools = pools.borrow_mut();
        let Some(pool) = pools.get_mut(&id) else {
            return 0;
        };
        let count = pool.workers.len() + usize::from(pool.emit.is_some());
        let values = Arc::new(Mutex::new((0..count).map(|_| signal()).collect()));
        let value = || BarrierValue(Arc::clone(&values));
        for worker in &pool.workers {
            let value = value();
            worker
                .send(Box::new(move || {
                    if WORKER_GO_PANIC.with(std::cell::Cell::get) {
                        value.drop_all();
                    }
                }))
                .expect("checker thread stopped");
        }
        if let Some(emit) = &mut pool.emit {
            let token = std::mem::take(&mut emit.sender.token);
            token
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Box::new(value()));
        }
        count
    })
}

/// A holder of one of the values of a barrier (`send_checker_barrier`), which
/// drops with it.
#[cfg(not(target_family = "wasm"))]
struct BarrierValue<T>(Arc<Mutex<Vec<T>>>);

#[cfg(not(target_family = "wasm"))]
impl<T> BarrierValue<T> {
    fn values(&self) -> std::sync::MutexGuard<'_, Vec<T>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drops the values of the other holders too.
    fn drop_all(&self) {
        let values = std::mem::take(&mut *self.values());
        drop(values);
    }
}

#[cfg(not(target_family = "wasm"))]
impl<T> Drop for BarrierValue<T> {
    fn drop(&mut self) {
        let value = self.values().pop();
        drop(value);
    }
}

/// wasm: every job already ran when it was sent (`send_thread_job`), so
/// there is nothing to wait for.
#[cfg(target_family = "wasm")]
pub fn send_checker_barrier<T: Send + 'static>(_signal: impl Fn() -> T) -> usize {
    0
}

/// Runs `f` with the checker pool of the current program, made first when
/// it has none (`create_checkers`).
fn with_pool<R>(f: impl FnOnce(&mut CheckerPool) -> R) -> R {
    let id = prog().id;
    make_pool(id);
    POOLS.with(|pools| f(pools.borrow_mut().get_mut(&id).expect("checker pool")))
}

/// Makes the checkers of the current program when it has none.
pub fn make_checkers() {
    make_pool(prog().id);
}

/// Makes the checker pool of program `id`, the current one, when it has none.
#[inline(never)]
fn make_pool(id: u32) {
    if !POOLS.with(|pools| pools.borrow().contains_key(&id)) {
        let pool = create_checkers();
        POOLS.with(|pools| pools.borrow_mut().insert(id, pool));
    }
}

/// Starts `f` with checker `index` on its thread and returns where the
/// result arrives. Jobs for one checker run in the order they are sent.
fn send_job<R: Send + 'static>(
    index: usize,
    f: impl FnOnce(&mut Checker) -> R + Send + 'static,
) -> JobReceiver<R> {
    send_thread_job(index, move || with_checker_at(index, f))
}

/// `send_job` for work that borrows the checker itself (`with_checker_at`)
/// when it needs it.
#[cfg(not(target_family = "wasm"))]
fn send_thread_job<R: Send + 'static>(
    index: usize,
    f: impl FnOnce() -> R + Send + 'static,
) -> JobReceiver<R> {
    with_pool(|pool| send_to_pool(pool, index, f))
}

#[cfg(not(target_family = "wasm"))]
fn send_to_pool<R: Send + 'static>(
    pool: &mut CheckerPool,
    index: usize,
    f: impl FnOnce() -> R + Send + 'static,
) -> JobReceiver<R> {
    let (sender, receiver) = goport_cell::channel::channel();
    let job: Job = Box::new(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        if let Err(payload) = &result {
            let ends_all = crate::core::ends_other_goroutines(&**payload);
            WORKER_GO_PANIC.with(|slot| slot.set(slot.get() || ends_all));
        }
        let _ = sender.send(result);
    });
    pool.workers[index]
        .send(job)
        .expect("checker thread stopped");
    receiver
}

/// wasm: runs `f` now, on the loading thread, as the worker of checker
/// `index` would: with the checker as this thread's worker checker
/// (`with_checker_at`). The returned
/// `JobReceiver` holds the result. A panic aborts on wasm, so there is no
/// panic payload to keep.
#[cfg(target_family = "wasm")]
fn send_thread_job<R: Send + 'static>(
    index: usize,
    f: impl FnOnce() -> R + Send + 'static,
) -> JobReceiver<R> {
    let program = enter_worker(index);
    let result = f();
    leave_worker(program, index);
    JobReceiver(result)
}

/// Makes checker `index` the worker checker of this thread. Returns the id
/// of its program.
#[cfg(target_family = "wasm")]
fn enter_worker(index: usize) -> u32 {
    assert!(
        worker_index().is_none(),
        "checker job sent from a checker job"
    );
    let id = prog().id;
    // The pool borrow ends before the checker is made and before the job
    // runs: a job reads the pool (`checker_index_for_file`).
    let slot = with_pool(|pool| std::mem::replace(&mut pool.checkers[index], InlineChecker::Busy));
    let checker = slot.into_checker(index);
    WORKER_CHECKER.with(|slot| *slot.borrow_mut() = Some(checker));
    WORKER_INDEX.with(|slot| slot.set(Some(index)));
    id
}

/// Gives the worker checker of this thread back to the pool of `program`.
#[cfg(target_family = "wasm")]
fn leave_worker(program: u32, index: usize) {
    WORKER_INDEX.with(|slot| slot.set(None));
    let checker = WORKER_CHECKER
        .with(|slot| slot.borrow_mut().take())
        .expect("worker checker");
    POOLS.with(|pools| {
        if let Some(pool) = pools.borrow_mut().get_mut(&program) {
            pool.checkers[index] = InlineChecker::Made(checker);
        }
    });
}

/// Waits for a job result. A panic in the job continues on this thread. The
/// callers are the loops of an incremental program, which Go runs on work
/// groups too (incremental/programtosnapshot.go:99,
/// affectedfileshandler.go:365).
fn wait_job<R: 'static>(receiver: JobReceiver<R>) -> R {
    job_result(receiver).unwrap_or_else(|payload| resume_work_group_panic(payload))
}

/// Waits for every job, then returns the results in order. The jobs are the
/// tasks of one Go work group. In Go a panic in one ends the process at once,
/// so it continues on this thread before the other jobs end: one of them can
/// run out of stack, or for hours. Another panic (`ends_other_goroutines`)
/// waits for all jobs, and then the first in job order continues.
#[cfg(not(target_family = "wasm"))]
fn wait_jobs<R: 'static>(receivers: Vec<JobReceiver<R>>) -> Vec<R> {
    use goport_cell::channel::RecvTimeoutError;
    let mut results: Vec<Option<R>> = receivers.iter().map(|_| None).collect();
    wait_in_turns(
        receivers.len(),
        &mut |job, time| match receivers[job].recv_timeout(time) {
            Ok(result) => Some(result.map(|result| results[job] = Some(result))),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => std::panic!("checker thread stopped"),
        },
    );
    results
        .into_iter()
        .map(|result| result.expect("each job ended"))
        .collect()
}

/// How a job ended, or None when it still runs.
#[cfg(not(target_family = "wasm"))]
type JobEnd = Option<std::thread::Result<()>>;

/// The part of `wait_jobs` for all types of results. `receive` waits for the end
/// of one job, but not longer than a time.
#[cfg(not(target_family = "wasm"))]
fn wait_in_turns(jobs: usize, receive: &mut dyn FnMut(usize, Duration) -> JobEnd) {
    let mut receive = |job, time| match receive(job, time) {
        Some(Err(payload)) if crate::core::ends_other_goroutines(&*payload) => {
            resume_work_group_panic(payload)
        }
        end => end,
    };
    let mut ends: Vec<JobEnd> = (0..jobs).map(|_| None).collect();
    for job in 0..jobs {
        while ends[job].is_none() {
            ends[job] = receive(job, Duration::from_millis(50));
            if ends[job].is_none() {
                // This job takes long. Has a later one a panic?
                for later in job + 1..jobs {
                    if ends[later].is_none() {
                        ends[later] = receive(later, Duration::ZERO);
                    }
                }
            }
        }
    }
    if let Some(payload) = ends.into_iter().flatten().find_map(Result::err) {
        resume_work_group_panic(payload)
    }
}

/// wasm: every job ended when it was sent.
#[cfg(target_family = "wasm")]
fn wait_jobs<R>(receivers: Vec<JobReceiver<R>>) -> Vec<R> {
    receivers.into_iter().map(|receiver| receiver.0).collect()
}

/// Continues the panic of a task of Go `core.NewWorkGroup(p.SingleThreaded())`
/// on the thread that waits for the group.
#[cold]
fn resume_work_group_panic(payload: Box<dyn std::any::Any + Send>) -> ! {
    if single_threaded() {
        std::panic::resume_unwind(payload)
    }
    crate::core::go_work_group_task(|| std::panic::resume_unwind(payload))
}

/// True once the checker pool of the current program exists.
/// `crate::tracing` dumps the checkers' types only then, so that stopping a
/// trace does not make the pool.
pub fn checker_pool_created() -> bool {
    let created = |tables: &VersionTables| tables.file_associations.get().is_some();
    let Some(program_state) = crate::core::try_prog().and_then(|program| program.state.get())
    else {
        return false;
    };
    match &program_state.tables {
        TablesSlot::Leaked(tables) => created(tables),
        TablesSlot::Version(slot) => slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            .is_some_and(created),
    }
}

/// The pool index of this thread's checker, or None off the worker threads.
fn worker_index() -> Option<usize> {
    WORKER_INDEX.with(std::cell::Cell::get)
}

/// The checker index of `file` (Go `fileAssociations[file]`).
pub fn checker_index_for_file(file: Node) -> usize {
    let index = |tables: &VersionTables| {
        Some(tables.file_associations.get()?[file.file_index()].load(Ordering::Relaxed))
    };
    if let Some(index) = with_tables(index) {
        return index;
    }
    with_pool(|_| ());
    with_tables(index).expect("checker pool not made")
}

// Go: compiler/checkerpool.go:362 getCheckerForFileNonExclusive
// PORT: Go returns the checker and a release function. Here the checker is
// lent to `f` for the call, on the checker's own thread.
pub fn with_type_checker_for_file<R: Send + 'static>(
    file: Node,
    f: impl FnOnce(&mut Checker) -> R + Send + 'static,
) -> R {
    let index = checker_index_for_file(file);
    if worker_index().is_some() {
        return with_checker_at(index, f);
    }
    wait_job(send_question(index, file, f))
}

/// True when the checkers of the current program are workers of a store. It
/// makes them when there are none.
fn pool_has_store() -> bool {
    HAS_STORE && with_pool(|pool| pool.store.is_some())
}

/// `send_job` for a question about `file`. In a store it is a job of the file
/// (`checker/file_job.rs`).
fn send_question<R: Send + 'static>(
    index: usize,
    file: Node,
    f: impl FnOnce(&mut Checker) -> R + Send + 'static,
) -> JobReceiver<R> {
    if !pool_has_store() {
        return send_job(index, f);
    }
    send_job(index, move |checker| {
        checker.begin_file(file);
        let answer = f(checker);
        checker.keep_errors();
        checker.end_file();
        answer
    })
}

/// A job sent to the checker thread of a file by `send_type_checker_job_for_file`.
/// `CheckerJob::Inline` holds the result when the caller is itself a checker
/// thread, where the job ran at once.
pub enum CheckerJob<R> {
    Sent(JobReceiver<R>),
    Inline(R),
}

impl<R: 'static> CheckerJob<R> {
    /// Waits for the result. A panic in the job continues on this thread.
    pub fn wait(self) -> R {
        match self {
            CheckerJob::Sent(receiver) => wait_job(receiver),
            CheckerJob::Inline(value) => value,
        }
    }
}

/// Sends `f` to the thread of checker `index`, behind the jobs that were sent to it.
/// `f` can ask for the checker with `with_checker_at`. Not for a store.
#[cfg(not(target_family = "wasm"))]
pub fn send_checker_thread_job<R: Send + 'static>(
    index: usize,
    f: impl FnOnce() -> R + Send + 'static,
) -> CheckerJob<R> {
    assert!(!pool_has_store(), "a job of a store has a file");
    CheckerJob::Sent(send_thread_job(index, f))
}

/// `with_type_checker_for_file` without the wait: jobs for several files can
/// run on their checker threads at the same time (Go runs such loops in a
/// `WorkGroup`). Jobs for one checker still run in the order they are sent.
pub fn send_type_checker_job_for_file<R: Send + 'static>(
    file: Node,
    f: impl FnOnce(&mut Checker) -> R + Send + 'static,
) -> CheckerJob<R> {
    let index = checker_index_for_file(file);
    if worker_index().is_some() {
        return CheckerJob::Inline(with_checker_at(index, f));
    }
    CheckerJob::Sent(send_question(index, file, f))
}

// PORT: replaces EmitResolver.checkerMu. Lends checker `index` to `f`. Only
// the worker thread of that checker can do this; the checker is borrowed
// for the call, so `f` must not ask for it again.
pub fn with_checker_at<R>(index: usize, f: impl FnOnce(&mut Checker) -> R) -> R {
    let Some(worker) = worker_index() else {
        std::panic!("checker {index} used off its worker thread");
    };
    assert!(
        worker == index,
        "checker {index} used on the thread of checker {worker}"
    );
    WORKER_CHECKER.with(|slot| match slot.borrow_mut().as_deref_mut() {
        Some(checker) => f(checker),
        None => resume_new_checker_panic(),
    })
}

/// Continues the panic of this thread's `Checker::new` in a job. Go makes the
/// checkers on a work group (compiler/checkerpool.go:370).
#[cold]
fn resume_new_checker_panic() -> ! {
    let panic = NEW_CHECKER_PANIC.with(|slot| slot.get().map(go_frontend::PanicCopy::copy));
    resume_work_group_panic(panic.expect("worker checker").into_payload())
}

// Go: compiler/checkerpool.go:470 forEachCheckerParallel
pub fn for_each_checker_parallel<R: Send + 'static>(cb: fn(usize, &mut Checker) -> R) -> Vec<R> {
    let count = checker_count();
    let receivers = (0..count)
        .map(|index| send_job(index, move |checker| cb(index, checker)))
        .collect();
    wait_jobs(receivers)
}

// Go: compiler/checkerpool.go:483 GetGlobalDiagnostics
fn pool_get_global_diagnostics() -> Vec<Diagnostic> {
    if pool_has_store() {
        let start = send_job(0, |checker| checker.start_global_diagnostics());
        // PERF: most often the check of all files comes next, so its queue is
        // made while the first checker is. The check of VS Code and Sentry
        // starts 3 ms earlier.
        if with_pool(|pool| pool.pass.is_none() && pool.next_pass.is_none()) {
            let pass = new_pass(&source_files());
            with_pool(|pool| pool.next_pass = pass);
        }
        let mut found = wait_job(start);
        with_pool(|pool| {
            found.extend(pool.pass.iter().flat_map(|pass| pass.globals()));
            found.extend(
                pool.store
                    .get()
                    .into_iter()
                    .flat_map(|store| store.late_globals.clone()),
            );
        });
        return sort_and_deduplicate_diagnostics(found);
    }
    let found = for_each_checker_parallel(|_, checker| checker.get_global_diagnostics());
    sort_and_deduplicate_diagnostics(found.concat())
}

// Go: compiler/checkerpool.go:495 forEachCheckerGroupDo
// PORT: returns the results of `cb` by file position instead of passing the
// position to `cb`. A file with no result keeps an empty list.
fn for_each_checker_group_do(
    files: &[Node],
    cb: fn(&mut Checker, Node) -> Vec<Diagnostic>,
) -> Vec<Vec<Diagnostic>> {
    start_checker_group_do(files, cb).wait()
}

/// `for_each_checker_group_do` whose jobs are sent and not waited for yet.
// PORT: not in Go. A Go caller that does not wait runs the group on its
// own goroutine. Here the loading thread sends the jobs and reads the
// results later. Jobs for one checker run in the order they are sent, so
// the results are the same as with an immediate wait.
struct PendingCheckerGroup {
    /// Fast mode: the pass that checks the files, and its check of a file.
    pass: Option<(OfThreads<fast_check::Pass>, fast_check::Check)>,
    /// What the pass has found (`end_pass`).
    found: Option<Vec<Vec<Diagnostic>>>,
    files: Arc<Vec<Node>>,
    receivers: Vec<JobReceiver<Vec<(usize, Vec<Diagnostic>)>>>,
}

impl PendingCheckerGroup {
    /// Waits for every checker and returns the results of `cb` by file
    /// position (see `for_each_checker_group_do`).
    fn wait(mut self) -> Vec<Vec<Diagnostic>> {
        while self.end_pass() {}
        if let Some(diagnostics) = self.found {
            return diagnostics;
        }
        let mut diagnostics = vec![Vec::new(); self.files.len()];
        for (i, result) in wait_jobs(self.receivers).into_iter().flatten() {
            diagnostics[i] = result;
        }
        diagnostics
    }

    /// Waits for the pass. True when it has no answer, because the order of the
    /// files decides. Then this group is the check of the same files by the
    /// checkers of Go, which has started.
    fn end_pass(&mut self) -> bool {
        let Some((pass, cb)) = self.pass.take() else {
            return false;
        };
        #[cfg(not(target_family = "wasm"))]
        let second = (pass.wait_for_doubt()).then(|| SecondCheck::start(&self.files, cb));
        let Some(diagnostics) = pass.wait(cb) else {
            #[cfg(not(target_family = "wasm"))]
            if let Some(second) = second {
                self.found = Some(second.finish(&self.files, cb));
                return false;
            }
            restart_checkers();
            *self = start_checker_group_do(&self.files, cb);
            return true;
        };
        #[cfg(not(target_family = "wasm"))]
        if let Some(second) = second {
            second.stop();
        }
        if options().no_emit_on_error.is_true() {
            keep_checked(&self.files, cb, &diagnostics);
        }
        self.found = Some(diagnostics);
        false
    }
}

/// The pass of a check of `files`, when the check has one (`fast_check`).
fn new_pass(files: &[Node]) -> Option<fast_check::Pass> {
    if cfg!(target_family = "wasm") {
        return None;
    }
    let split = with_pool(|pool| pool.split.take())?;
    let pass = fast_check::Pass::new(Arc::new(files.to_vec()), &split);
    // Each check of files is a pass.
    with_pool(|pool| pool.split = Some(split));
    Some(pass)
}

/// The first half of `for_each_checker_group_do`: sends one job to each
/// checker of the current program and returns without waiting. The jobs stop
/// when the program is cancelled (`GoProgram::is_cancelled`, ts#64085).
fn start_checker_group_do(
    files: &[Node],
    cb: fn(&mut Checker, Node) -> Vec<Diagnostic>,
) -> PendingCheckerGroup {
    if prog().is_cancelled() {
        return PendingCheckerGroup {
            pass: None,
            found: None,
            files: Arc::new(files.to_vec()),
            receivers: Vec::new(),
        };
    }
    let count = checker_count();
    let next_pass = with_pool(|pool| pool.next_pass.take());
    let next_pass = next_pass.filter(|pass| *pass.files == files);
    if let Some(mut pass) = next_pass.or_else(|| new_pass(files)) {
        pass.emit = file_jobs::begin_planned_emit();
        let files = Arc::clone(&pass.files);
        let pass = OfThreads::new(pass);
        with_pool(|pool| pool.pass = Some(pass.clone()));
        for index in 0..count {
            let pass = pass.clone();
            // The result comes from `Pass::wait`.
            drop(send_thread_job(index, move || pass.run(index, cb)));
        }
        return PendingCheckerGroup {
            pass: Some((pass, cb)),
            found: None,
            files,
            receivers: Vec::new(),
        };
    }
    let files: Arc<Vec<Node>> = Arc::new(files.to_vec());
    let receivers = (0..count)
        .map(|checker_index| {
            let files = Arc::clone(&files);
            send_job(checker_index, move |checker| {
                let mine: Vec<(usize, Node)> = with_tables(|tables| {
                    let associations = tables
                        .file_associations
                        .get()
                        .expect("checker pool not made");
                    files
                        .iter()
                        .copied()
                        .enumerate()
                        .filter(|(_, file)| {
                            associations[file.file_index()].load(Ordering::Relaxed) == checker_index
                        })
                        .collect()
                });
                mine.into_iter()
                    .take_while(|_| !prog().is_cancelled())
                    .map(|(i, file)| (i, cb(checker, file)))
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    PendingCheckerGroup {
        pass: None,
        found: None,
        files,
        receivers,
    }
}

/// True when the check moves files between the checkers of the current
/// program (`fast_check`). The early emit waits for the check then
/// (`emitter::program_emit::early_emit_options_allow`): an emit job goes to
/// the checker of its file when it is sent. Loading thread only.
pub(crate) fn checkers_share_files() -> bool {
    crate::fast_mode::enabled() && !options().no_check.is_true()
}

// ---------------------------------------------------------------------------
// Diagnostics (Go compiler/program.go)
// ---------------------------------------------------------------------------

// Go: compiler/program.go:767 collectDiagnostics
// PORT: the per-file work runs serially (see the checker pool note).
fn collect_diagnostics(
    file: Node,
    collect: &mut dyn FnMut(Node) -> Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    let result = if file.is_some() {
        collect(file)
    } else {
        prog()
            .source_files()
            .take_while(|_| !prog().is_cancelled())
            .flat_map(|f| collect(f.root))
            .collect()
    };
    // #4712
    filter_and_sort_diagnostics(result)
}

// Go: compiler/program.go:801 collectCheckerDiagnostics (ts#64085)
/// Collects diagnostics for one file (or all files when `file` is nil) with
/// the checker that owns each file. The bin uses this to guard each file.
pub fn collect_checker_diagnostics_with(
    file: Node,
    collect: fn(&mut Checker, Node) -> Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    if prog().is_cancelled() {
        return Vec::new();
    }
    if file.is_some() {
        if skip_type_checking(file, false) {
            return Vec::new();
        }
        let result = match known_diagnostics(&[file], collect) {
            Some(known) => known.concat(),
            // Each check of files is a pass there.
            None if pool_has_store() => for_each_checker_group_do(&[file], collect).concat(),
            None => with_type_checker_for_file(file, move |c| collect(c, file)),
        };
        // #4712
        return filter_and_sort_diagnostics(result);
    }
    let files = source_files();
    let diagnostics = known_diagnostics(&files, collect)
        .unwrap_or_else(|| collect_checker_diagnostics_from_files(&files, collect));
    filter_and_sort_diagnostics(diagnostics.into_iter().flatten().collect())
}

/// PORT: not in Go. In a store, after a check of `files` with `check`: keeps
/// what `check_file_of_program` says about them (`known_diagnostics`).
fn keep_checked(files: &[Node], check: fast_check::Check, diagnostics: &[Vec<Diagnostic>]) {
    let is = |other: fast_check::Check| std::ptr::fn_addr_eq(check, other);
    let (is_same, is_near) = (is(check_file_of_program), is(check_file_for_incremental));
    let answer = |(&file, found): (&Node, &Vec<Diagnostic>)| {
        if is_same {
            return Some((file, found.clone()));
        }
        let is_known = is_near && found.is_empty();
        is_known.then(|| (file, get_include_processor_diagnostics(file)))
    };
    if pool_has_store() {
        let answers: Vec<_> = files.iter().zip(diagnostics).filter_map(answer).collect();
        with_pool(|pool| {
            pool.store
                .get_mut()
                .map(|store| store.checked.extend(answers))
        });
    }
}

/// PORT: not in Go. In a store with `noEmitOnError`, the emit asks for the
/// diagnostics of the check. What `check` says about `files`, when a check of
/// them has ended.
fn known_diagnostics(files: &[Node], check: fast_check::Check) -> Option<Vec<Vec<Diagnostic>>> {
    if !HAS_STORE {
        return None;
    }
    with_pool(|pool| {
        let checked = &pool.store.get()?.checked;
        let is_known = std::ptr::fn_addr_eq(check, check_file_of_program as fast_check::Check);
        let known = files.iter().map(|file| checked.get(file).cloned());
        if is_known { known.collect() } else { None }
    })
}

// Go: compiler/program.go:820 filterAndSortDiagnostics (#4712)
fn filter_and_sort_diagnostics(mut diags: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diags.retain(|diag| {
        let file = diag.file;
        if !diag.reports_unnecessary || file.is_nil() || !diag.source().is_empty() {
            return true;
        }
        let Some(span_map) = source_file_span_map(file) else {
            return true;
        };
        let (_, fidelity) = crate::spanmap::SpanMap::virtual_to_original_span(
            Some(span_map),
            TextRange::new(diag.pos, diag.end),
        );
        fidelity != crate::spanmap::Fidelity::NONE
    });
    sort_and_deduplicate_diagnostics(diags)
}

// Go: compiler/program.go:832 collectCheckerDiagnosticsFromFiles
fn collect_checker_diagnostics_from_files(
    source_files: &[Node],
    collect: fn(&mut Checker, Node) -> Vec<Diagnostic>,
) -> Vec<Vec<Diagnostic>> {
    for_each_checker_group_do(source_files, collect)
}

// Go: compiler/program.go:864 GetSyntacticDiagnostics (ts#65432)
pub fn get_syntactic_diagnostics(source_file: Node) -> Vec<Diagnostic> {
    let options = &prog().options;
    // PERF: mostly no file has one. This test reads less of each file.
    if source_file.is_nil()
        && !prog()
            .source_files()
            .any(|file| has_syntactic_diagnostics(&file, options))
    {
        return Vec::new();
    }
    collect_diagnostics(source_file, &mut |file| {
        let info = source_file_info(file);
        let mut diags: Vec<Diagnostic> = info
            .diagnostics
            .iter()
            .chain(info.js_diagnostics.iter())
            .cloned()
            .collect();
        diags.extend(go_frontend::content_mapper_module_format_diagnostic(
            &crate::ast::source_file(file),
        ));
        // For JS files that won't be checked by the checker (no checkJs/ts-check), we need
        // program-level syntactic checks that require compiler options. This mirrors Strada's
        // getJSSyntacticDiagnosticsForFile in program.ts.
        if is_source_file_js(file) && !is_check_js_enabled_for_file(file, options) {
            diags.extend(get_additional_js_syntactic_diagnostics(file, options));
        }
        diags
    })
}

/// True when `get_syntactic_diagnostics` of `file`, a file of the current
/// program, is not empty. The parse gives every list but the error of a
/// content-mapped file (`content_mapper_module_format_diagnostic`) and the
/// list of `get_additional_js_syntactic_diagnostics` (a decorated parameter
/// of an unchecked JS file). That list can only be non-empty when the parse made
/// a decorated parameter (`SourceFile::has_decorated_parameter`), so
/// only such a file is walked. The walk reads the subtree facts of each
/// top-level statement, which computes the facts of the whole file.
/// `start_early_bind` uses it.
// PORT: Go `GetSyntacticDiagnostics` filters the list (`filterAndSortDiagnostics`
// drops some unnecessary-code suggestions of a mapped file). This does not,
// so it can be true where Go's list is empty; then a program only binds late.
// PERF: bindgapcost1. Without the parse mark, every unchecked JS file had
// its facts computed here (jsheavy, 2,285 files: +38 ms of parse time,
// bindgap1r2 skeptic on dbook-lan).
fn has_syntactic_diagnostics(file: &SourceFile, options: &CompilerOptions) -> bool {
    !file.diagnostics.is_empty()
        || !file.js_diagnostics.is_empty()
        || go_frontend::content_mapper_module_format_diagnostic(file).is_some()
        || file.has_decorated_parameter
            && matches!(file.script_kind, ScriptKind::JS | ScriptKind::JSX)
            && !is_check_js_enabled_for_file(file.root, options)
            && !get_additional_js_syntactic_diagnostics(file.root, options).is_empty()
}

// Go: compiler/program.go:922 getAdditionalJSSyntacticDiagnostics
fn get_additional_js_syntactic_diagnostics(
    file: Node,
    options: &CompilerOptions,
) -> Vec<Diagnostic> {
    if options.experimental_decorators.is_true() {
        return Vec::new();
    }
    let mut diags = Vec::new();
    // Parameter decorators are only valid with experimentalDecorators. Without it,
    // the checker would report this, but the checker doesn't run on unchecked JS files.
    fn walk(node: Node, file: Node, diags: &mut Vec<Diagnostic>) -> bool {
        if !node
            .subtree_facts()
            .intersects(SubtreeFacts::SUBTREE_CONTAINS_DECORATORS)
        {
            return false;
        }
        if node.kind() == SyntaxKind::Parameter && has_decorators(node) {
            if let Some(decorator) = node.modifier_nodes().into_iter().find(|n| is_decorator(*n)) {
                diags.push(new_diagnostic(
                    file,
                    decorator.loc(),
                    diag::Decorators_are_not_valid_here,
                    Vec::new(),
                ));
            }
        }
        node.for_each_child(|child| walk(child, file, diags));
        false
    }
    file.for_each_child(|child| walk(child, file, &mut diags));
    diags
}

// Go: compiler/program.go:947 GetBindDiagnostics
// PORT: Go binds one file when given one. This binds every file: bind
// threads can be at work on the files (`start_early_bind`).
pub fn get_bind_diagnostics(source_file: Node) -> Vec<Diagnostic> {
    bind_all();
    collect_diagnostics(source_file, &mut |file| {
        file_bind_data(file).bind_diagnostics.clone()
    })
}

// Go: compiler/program.go:961 GetSemanticDiagnostics
// PORT: Go passes the context of the run; the program has it (`run_context`).
// The same holds for the two functions below.
pub fn get_semantic_diagnostics(source_file: Node) -> Vec<Diagnostic> {
    collect_checker_diagnostics_with(source_file, check_file_of_program)
}

fn check_file_of_program(c: &mut Checker, file: Node) -> Vec<Diagnostic> {
    get_semantic_diagnostics_with_checker(&prog().run_context(), c, file)
}

/// PORT: not in Go. In a store, with `noEmitOnError`: checks `files` together,
/// before the emit of each one asks for its diagnostics.
pub(crate) fn check_before_emit(files: &[Node]) {
    let files = files.iter().copied();
    let is_new = |file: &Node| known_diagnostics(&[*file], check_file_of_program).is_none();
    let files: Vec<Node> = files.filter(is_new).collect();
    for_each_checker_group_do(&files, check_file_of_program);
}

// Go: compiler/program.go:967 GetSemanticDiagnosticsForIncremental
// GetSemanticDiagnosticsForIncremental includes newly discovered globals in each
// file's cached diagnostics and leaves noEmit filtering to the builder.
pub fn get_semantic_diagnostics_for_incremental(
    source_files: &[Node],
) -> FxHashMap<Node, Vec<Diagnostic>> {
    start_semantic_diagnostics_for_incremental(source_files).wait()
}

/// A `get_semantic_diagnostics_for_incremental` check that runs on the
/// checker threads while the caller goes on.
pub struct PendingSemanticDiagnostics(PendingCheckerGroup);

impl PendingSemanticDiagnostics {
    /// The files that are checked, in the order they were given.
    #[must_use]
    pub fn files(&self) -> &[Node] {
        &self.0.files
    }

    /// `PendingCheckerGroup::end_pass`.
    pub fn check_again(&mut self) -> bool {
        self.0.end_pass()
    }

    /// Waits for the check. Same result as
    /// `get_semantic_diagnostics_for_incremental`.
    #[must_use]
    pub fn wait(self) -> FxHashMap<Node, Vec<Diagnostic>> {
        let files = Arc::clone(&self.0.files);
        files
            .iter()
            .zip(self.0.wait())
            // #4712
            .map(|(&file, diags)| (file, filter_and_sort_diagnostics(diags)))
            .collect()
    }
}

/// Sends the `get_semantic_diagnostics_for_incremental` check of
/// `source_files` to the checkers of the current program and returns
/// without waiting (Go `collectCheckerDiagnosticsFromFiles` with
/// `getBindAndCheckDiagnosticsWithChecker(.., true /*includeDeferredGlobals*/)`).
pub fn start_semantic_diagnostics_for_incremental(
    source_files: &[Node],
) -> PendingSemanticDiagnostics {
    PendingSemanticDiagnostics(start_checker_group_do(
        source_files,
        check_file_for_incremental,
    ))
}

fn check_file_for_incremental(c: &mut Checker, file: Node) -> Vec<Diagnostic> {
    get_bind_and_check_diagnostics_with_checker(
        &prog().run_context(),
        c,
        file,
        true, /*includeDeferredGlobals*/
    )
}

// Go: compiler/program.go:978 GetSuggestionDiagnostics
pub fn get_suggestion_diagnostics(source_file: Node) -> Vec<Diagnostic> {
    collect_checker_diagnostics_with(source_file, |c, f| {
        get_suggestion_diagnostics_with_checker(&prog().run_context(), c, f)
    })
}

// Go: compiler/program.go:982 GetProgramDiagnostics
// PORT: an alias resolver program has no frontend program, so its list is
// empty. Go has no such method on the alias resolver.
pub fn get_program_diagnostics() -> Vec<Diagnostic> {
    let Some(go) = go_frontend() else {
        return Vec::new();
    };
    // Go builds the include processor diagnostics here.
    go.include_processor.mark_diagnostics_read();
    go_frontend::fill_include_diagnostics(&go);
    let mut diagnostics = go.program_diagnostics.clone();
    // #4712
    diagnostics.extend(content_mapper_diagnostics());
    diagnostics.extend(content_mapper_option_diagnostics());
    diagnostics.extend(
        go.include_processor
            .get_diagnostics(&go)
            .borrow_mut()
            .get_global_diagnostics(),
    );
    sort_and_deduplicate_diagnostics(diagnostics)
}

// Go: compiler/program.go:1024 GetIncludeProcessorDiagnostics
// PORT: an alias resolver program has no include diagnostics.
pub fn get_include_processor_diagnostics(source_file: Node) -> Vec<Diagnostic> {
    if skip_type_checking(source_file, false) {
        return Vec::new();
    }
    let diagnostics = with_tables(|tables| match &tables.go {
        Some(go) => go.get_include_processor_diagnostics(source_file),
        None => Vec::new(),
    });
    let (filtered, _) = get_diagnostics_with_preceding_directives(source_file, diagnostics);
    filtered
}

// Go: compiler/program.go:1032 SkipTypeChecking
pub fn skip_type_checking(source_file: Node, ignore_no_check: bool) -> bool {
    let options = &prog().options;
    let info = source_file_info(source_file);
    (!ignore_no_check && options.no_check.is_true())
        || options.skip_lib_check.is_true() && info.is_declaration_file
        || options.skip_default_lib_check.is_true() && is_source_file_default_library(info.path())
        || is_source_from_project_reference(info.path())
        || !can_include_bind_and_check_diagnostics(source_file)
}

/// The files of the current program that a full check has: those without
/// `skip_type_checking`, in program order.
pub(crate) fn checked_files() -> Vec<Node> {
    let tables = held_tables(prog());
    let find = || {
        let mut files = if options().skip_lib_check.is_true() {
            bound_files().source_files
        } else {
            tables.source_files.clone()
        };
        files.retain(|&file| !skip_type_checking(file, false));
        files
    };
    tables.checked_files.get_or_init(find).clone()
}

// Go: compiler/program.go:1040 canIncludeBindAndCheckDiagnostics
fn can_include_bind_and_check_diagnostics(source_file: Node) -> bool {
    let options = &prog().options;
    let info = source_file_info(source_file);
    if info.check_js_directive.is_some_and(|d| !d.enabled) {
        return false;
    }
    // #4712: no ScriptKindExternal.
    if info.script_kind == ScriptKind::TS || info.script_kind == ScriptKind::TSX {
        return true;
    }
    let is_js = info.script_kind == ScriptKind::JS || info.script_kind == ScriptKind::JSX;
    let is_check_js = is_js && is_check_js_enabled_for_file(source_file, options);
    let is_plain_js = is_plain_js_file(source_file, options.check_js);
    // By default, only type-check .ts, .tsx, plain JS, and checked JS
    // - plain JS: .js files with no // ts-check and checkJs: undefined
    // - check JS: .js files with either // ts-check or checkJs: true
    // #4712: no ScriptKindDeferred.
    is_plain_js || is_check_js
}

// Go: compiler/program.go:1647 GetGlobalDiagnostics (ts#64085)
// PORT: Go binds the files here and tests the context again before it makes
// the checkers. Here the making of a checker waits for the bind of all files.
/// Sends one job to each checker of the current program and waits for them.
/// Each checker runs it after the jobs sent to it before, so the read sees
/// what those jobs added. Loading thread only.
pub fn get_global_diagnostics() -> Vec<Diagnostic> {
    if prog().is_cancelled() || with_tables(|tables| tables.source_files.is_empty()) {
        return Vec::new();
    }
    pool_get_global_diagnostics()
}

// Go: compiler/program.go:1663 GetDeclarationDiagnostics
// PORT: each file's work runs on the thread of the file's checker, where its
// emit resolver can reach that checker. Files of different checkers run in
// parallel; the results merge in file order.
pub fn get_declaration_diagnostics(source_file: Node) -> Vec<Diagnostic> {
    let files = if source_file.is_some() {
        vec![source_file]
    } else {
        source_files()
    };
    // PERF: in fast mode the check has found most of them (`fast_check`). A job
    // for each file took 9 ms for the 3,300 files of TypeORM.
    let known = |&file: &Node| known_declaration_diagnostics(file);
    let mut results: Vec<Option<Vec<Diagnostic>>> = files.iter().map(known).collect();
    let unknown = files.iter().zip(&results);
    let unknown = unknown.filter_map(|(&file, known)| known.is_none().then_some(file));
    find_declaration_diagnostics(unknown);
    // Go `collectDiagnosticsFromFiles` (program.go:702 at N') queues one job
    // per file. With --singleThreaded its `core.singleThreadedWorkGroup` runs
    // them last-queued-first (core/workgroup.go:67, pop :78), so the files
    // are checked for declaration diagnostics in reverse file order. The
    // order decides which file's declaration emit first resolves a shared
    // type, and so the checker's Symbols count. The results stay in file
    // order.
    let mut queued: Vec<usize> = (0..files.len()).collect();
    last_to_front(&mut queued);
    if single_threaded() {
        queued.reverse();
    }
    queued.retain(|&index| results[index].is_none());
    let jobs = queued.iter().map(|&index| files[index]);
    let found = if worker_index().is_some() {
        jobs.map(get_declaration_diagnostics_for_file).collect()
    } else {
        let send = |file| {
            send_thread_job(checker_index_for_file(file), move || {
                get_declaration_diagnostics_for_file(file)
            })
        };
        wait_jobs(jobs.map(send).collect())
    };
    for (index, found) in queued.into_iter().zip(found) {
        results[index] = Some(found);
    }
    sort_and_deduplicate_diagnostics(results.into_iter().flatten().flatten().collect())
}

/// Puts jobs, one for each file, in the order in which goroutines mostly run
/// them. A work group of Go (`core.NewWorkGroup`) starts one for each job, and
/// each takes the checker of its file for itself. The one that Go starts last
/// runs first, because its thread goes on with it when the group waits, and
/// then the others in order. The order decides which file first resolves a
/// shared type or alias, and so the count of symbols. With `--singleThreaded`
/// there are no goroutines: nothing changes here.
pub(crate) fn last_to_front<T>(jobs: &mut [T]) {
    if !single_threaded() {
        jobs.rotate_right(jobs.len().min(1));
    }
}

/// `get_declaration_diagnostics` of each file alone, in the order of `files`,
/// before `sort_and_deduplicate_diagnostics`.
pub fn get_declaration_diagnostics_per_file(files: &[Node]) -> Vec<Vec<Diagnostic>> {
    run_on_checker_threads_for_files(files, get_declaration_diagnostics_for_file)
}

/// PORT: not in Go. In a program with a store, each of `files` gets a job that
/// finds its declaration diagnostics. The questions for them then find the
/// answers in the cache.
pub fn find_declaration_diagnostics(files: impl Iterator<Item = Node>) {
    if uses_store() {
        run_file_jobs(
            &files.collect::<Vec<_>>(),
            get_declaration_diagnostics_for_file,
        );
    }
}

/// `get_declaration_diagnostics_for_file` without a checker, when the file has
/// none, or when they are in the cache.
fn known_declaration_diagnostics(source_file: Node) -> Option<Vec<Diagnostic>> {
    if source_file_info(source_file).is_declaration_file {
        return Some(Vec::new());
    }
    let (cached, lookups) =
        with_declaration_diagnostic_cache(|cache| cache.get(&source_file).cloned())?;
    use_lookups(&lookups);
    Some(cached)
}

// Go: compiler/program.go:1814 getDeclarationDiagnosticsForFile
pub fn get_declaration_diagnostics_for_file(source_file: Node) -> Vec<Diagnostic> {
    if let Some(known) = known_declaration_diagnostics(source_file) {
        return known;
    }
    if prog().is_cancelled() {
        return Vec::new();
    }

    let work = || make_declaration_diagnostics(source_file);
    let (diagnostics, lookups) = with_lookups(|| {
        file_jobs::answer_in_job(source_file, work, |a, b| fast_check::is_equal(a, b))
    });
    use_lookups(&lookups);
    // Go `LoadOrStore`: keep the first stored value.
    with_declaration_diagnostic_cache(|cache| {
        let entry = cache.entry(source_file).or_insert((diagnostics, lookups));
        entry.0.clone()
    })
}

/// Go `getDeclarationDiagnostics` on the checker of this thread.
fn make_declaration_diagnostics(file: Node) -> Vec<Diagnostic> {
    let host = new_emit_host(file);
    run_as_statement(|_| get_declaration_diagnostics_worker(host.clone(), file))
}

/// Runs `f` with Go `Program.declarationDiagnosticCache`, locked.
fn with_declaration_diagnostic_cache<R>(f: impl FnOnce(&mut DeclarationDiagnostics) -> R) -> R {
    with_tables(|tables| {
        f(&mut tables
            .declaration_diagnostic_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    })
}

// Go: compiler/emitter.go:560 getSourceFilesToEmit
// PORT: Go takes a `SourceFileMayBeEmittedHost`; the program functions are that host.
// Go `Program.getSourceFilesToEmit` caches the result for nil targets and no
// force; this computes it each time. Go nil `targetSourceFiles` is `None`.
pub(crate) fn get_source_files_to_emit(
    target_source_files: Option<&[Node]>,
    force_dts_emit: bool,
    force_js_emit: bool,
) -> Vec<Node> {
    let target_source_files = match target_source_files {
        Some(files) => files.to_vec(),
        None => source_files(),
    };
    target_source_files
        .into_iter()
        .filter(|&source_file| {
            source_file_may_be_emitted_worker(source_file, force_dts_emit, force_js_emit)
        })
        .collect()
}

// Go: compiler/emitter.go:569 isSourceFileNotJson
fn is_source_file_not_json(file: Node) -> bool {
    !is_json_source_file(file)
}

// Go: compiler/emitter.go:573 getDeclarationDiagnostics
// PORT: renamed from Go `getDeclarationDiagnostics`, because the exported
// `GetDeclarationDiagnostics` above already has the snake name.
fn get_declaration_diagnostics_worker(host: Rc<EmitHost>, file: Node) -> Vec<Diagnostic> {
    // TODO: use p.getSourceFilesToEmit cache
    // Go `core.SingleElementSlice(file)`: nil for a nil file.
    let target = [file];
    let target_source_files = file.is_some().then_some(&target[..]);
    let full_files: Vec<Node> = get_source_files_to_emit(target_source_files, false, false)
        .into_iter()
        .filter(|&f| is_source_file_not_json(f))
        .collect();
    if !full_files.iter().any(|&f| f == file) {
        return Vec::new();
    }
    // PORT: Go calls host.Options(), which returns host.program.Options()
    // (emitHost.go:104). The trait method borrows `host`, but the transformer
    // needs `&'static`, so read the program options directly.
    let options = options();
    // ts#64649 (emitter.go:558): a new emit resolver for a new emit context.
    let emit_context = new_emit_context_with_memory(NodeMemory::of_job());
    let emit_resolver = host.new_emit_resolver(emit_context);
    let mut transform =
        crate::declarations::new_declaration_transformer(host, &emit_resolver, options, "");
    visit_source_file(&mut transform, file);
    transform.get_diagnostics()
}

// Go: compiler/emitHost.go:34 emitHost
// NOTE: emitHost operations must be thread-safe
// ts#64649: the host keeps the file checker's `NewEmitResolver`, not one
// resolver, and each emit makes its own resolver for its emit context
// (`new_emit_resolver`), so its node builder is cached for that emit.
pub struct EmitHost {
    /// Go `newEmitResolver`: a new emit resolver of the file's checker for
    /// an emit context.
    new_emit_resolver: Rc<dyn Fn(Rc<EmitContext>) -> Rc<dyn crate::printer::EmitResolver>>,
}

// Go: compiler/emitHost.go:39 newEmitHost
// PORT: Go gets the file's checker and a `done` func that releases it. The
// resolvers that `new_emit_resolver` makes reach their checker themselves
// (`with_checker_at`), so call it on the thread of the file's checker.
pub fn new_emit_host(file: Node) -> Rc<EmitHost> {
    let checker_index = checker_index_for_file(file);
    new_emit_host_with(Rc::new(move |emit_context| {
        let resolver: Rc<dyn crate::printer::EmitResolver> =
            with_checker_at(checker_index, |c| c.new_emit_resolver(emit_context));
        resolver
    }))
}

/// PORT: not in Go. The emit host of a thread of the emit pool, which has no
/// checker. Its emit resolvers panic on every call except `emit_context`
/// (`emitter::no_checker`).
pub fn new_emit_host_without_checker() -> Rc<EmitHost> {
    new_emit_host_with(Rc::new(|emit_context| {
        let resolver: Rc<dyn crate::printer::EmitResolver> =
            Rc::new(crate::emitter::no_checker::NoCheckerEmitResolver { emit_context });
        resolver
    }))
}

/// An emit host whose `new_emit_resolver` is `new_emit_resolver` (Go
/// `checker.NewEmitResolver` of the file's checker, emitHost.go:43).
pub fn new_emit_host_with(
    new_emit_resolver: Rc<dyn Fn(Rc<EmitContext>) -> Rc<dyn crate::printer::EmitResolver>>,
) -> Rc<EmitHost> {
    Rc::new(EmitHost { new_emit_resolver })
}

impl EmitHost {
    // Go: compiler/emitHost.go:134 emitHost.NewEmitResolver (ts#64649)
    #[must_use]
    pub fn new_emit_resolver(
        &self,
        emit_context: Rc<EmitContext>,
    ) -> Rc<dyn crate::printer::EmitResolver> {
        (self.new_emit_resolver)(emit_context)
    }
}

impl crate::frontend::outputpaths::OutputPathsHost for EmitHost {
    // Go: compiler/emitHost.go:110 emitHost.CommonSourceDirectory
    fn common_source_directory(&self) -> String {
        common_source_directory().to_string()
    }

    // Go: compiler/emitHost.go:114 emitHost.ContentMapperExtensionForFileName (#4712, ts#65047)
    fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String {
        content_mapper_extension_for_file_name(file_name)
    }

    // Go: compiler/emitHost.go:118 emitHost.ContentMapperExtensionRewrites (ts#64581)
    fn content_mapper_extension_rewrites(&self) -> Vec<crate::frontend::tspath::ExtensionRewrite> {
        content_mapper_extension_rewrites()
    }

    // Go: compiler/emitHost.go:109 emitHost.GetCurrentDirectory (at 673a5f17d713; ts#64159 makes it BaseDirectory, compiler/emitHost.go:106)
    fn get_current_directory(&self) -> String {
        get_current_directory().to_string()
    }

    // Go: compiler/emitHost.go:116 emitHost.UseCaseSensitiveFileNames (at 673a5f17d713; ts#64159 makes it CaseSensitivity, compiler/emitHost.go:122)
    fn use_case_sensitive_file_names(&self) -> bool {
        use_case_sensitive_file_names()
    }
}

// PORT: Go `emitHost` also implements `modulespecifiers.ModuleSpecifierGenerationHost`
// (GetModeForUsageLocation, GetResolvedModuleFromModuleSpecifier,
// GetDefaultResolutionModeForFile, FileExists, GetGlobalTypingsCacheLocation,
// GetNearestAncestorDirectoryWithPackageJson, GetPackageJsonInfo,
// GetSourceOfProjectReferenceIfOutputIncluded, GetProjectReferenceFromSource,
// GetRedirectTargets, GetSymlinkCache, ResolveModuleName). That interface is
// not ported, so those methods are left out until it is.
impl crate::declarations::DeclarationEmitHost for EmitHost {
    // Go: compiler/emitHost.go:109 emitHost.GetCurrentDirectory (at 673a5f17d713; ts#64159 makes it BaseDirectory, compiler/emitHost.go:106)
    fn get_current_directory(&self) -> String {
        get_current_directory().to_string()
    }

    // Go: compiler/emitHost.go:114 emitHost.ContentMapperExtensionForFileName (#4712, ts#65047)
    fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String {
        content_mapper_extension_for_file_name(file_name)
    }

    // Go: compiler/emitHost.go:118 emitHost.ContentMapperExtensionRewrites (ts#64581)
    fn content_mapper_extension_rewrites(&self) -> Vec<crate::frontend::tspath::ExtensionRewrite> {
        content_mapper_extension_rewrites()
    }

    // Go: compiler/emitHost.go:116 emitHost.UseCaseSensitiveFileNames (at 673a5f17d713; ts#64159 makes it CaseSensitivity, compiler/emitHost.go:122)
    fn use_case_sensitive_file_names(&self) -> bool {
        use_case_sensitive_file_names()
    }

    // Go: compiler/emitHost.go:100 emitHost.GetSourceFileFromReference
    fn get_source_file_from_reference(&self, origin: Node, r#ref: &FileReference) -> Node {
        get_source_file_from_reference(origin, r#ref)
    }

    // Go: compiler/emitHost.go:91 emitHost.GetOutputPathsFor
    fn get_output_paths_for(
        &self,
        file: Node,
        force_dts_paths: bool,
    ) -> Box<dyn crate::declarations::OutputPaths> {
        // TODO: cache
        Box::new(get_output_paths_for_source_file(
            file,
            self,
            // #4699: Go `outputpaths.ForceEmitPaths{Dts: forceDtsPaths}`.
            crate::frontend::outputpaths::ForceEmitPaths {
                dts: force_dts_paths,
                js: false,
                declaration_map: false,
            },
        ))
    }

    // Go: compiler/emitHost.go:96 emitHost.SourceFileMayBeEmitted (#4712)
    fn source_file_may_be_emitted(&self, file: Node, force_dts_emit: bool) -> bool {
        source_file_may_be_emitted_worker(file, force_dts_emit, false)
    }
}

impl crate::printer::EmitHost for EmitHost {
    // Go: compiler/emitHost.go:104 emitHost.Options
    fn options(&self) -> &CompilerOptions {
        options()
    }

    // Go: compiler/emitHost.go:105 emitHost.SourceFiles
    fn source_files(&self) -> Vec<Node> {
        source_files()
    }

    // Go: compiler/emitHost.go:114 emitHost.ContentMapperExtensionForFileName (#4712, ts#65047)
    fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String {
        content_mapper_extension_for_file_name(file_name)
    }

    // Go: compiler/emitHost.go:118 emitHost.ContentMapperExtensionRewrites (ts#64581)
    fn content_mapper_extension_rewrites(&self) -> Vec<crate::frontend::tspath::ExtensionRewrite> {
        content_mapper_extension_rewrites()
    }

    // Go: compiler/emitHost.go:116 emitHost.UseCaseSensitiveFileNames (at 673a5f17d713; ts#64159 makes it CaseSensitivity, compiler/emitHost.go:122)
    fn use_case_sensitive_file_names(&self) -> bool {
        use_case_sensitive_file_names()
    }

    // Go: compiler/emitHost.go:109 emitHost.GetCurrentDirectory (at 673a5f17d713; ts#64159 makes it BaseDirectory, compiler/emitHost.go:106)
    fn get_current_directory(&self) -> String {
        get_current_directory().to_string()
    }

    // Go: compiler/emitHost.go:110 emitHost.CommonSourceDirectory
    fn common_source_directory(&self) -> String {
        common_source_directory().to_string()
    }

    // Go: compiler/emitHost.go:126 emitHost.IsEmitBlocked
    fn is_emit_blocked(&self, file: &str) -> bool {
        is_emit_blocked(file)
    }

    // Go: compiler/emitHost.go:130 emitHost.WriteFile
    // PORT: Go writes through the program host file system. Here the emit
    // caller always passes `EmitOptions.write_file`; without one the
    // write fails instead of touching the disk.
    fn write_file(&self, file_name: &str, _text: &str) -> Result<(), String> {
        Err(format!("no WriteFile callback for {file_name}"))
    }

    // Go: compiler/emitHost.go:59 emitHost.GetEmitModuleFormatOfFile
    fn get_emit_module_format_of_file(&self, file: Node) -> ModuleKind {
        get_emit_module_format_of_file(crate::emitter::emitter::parsed_source_file(file))
    }

    // Go: compiler/emitHost.go:134 emitHost.NewEmitResolver (ts#64649)
    fn new_emit_resolver(
        &self,
        emit_context: Rc<EmitContext>,
    ) -> Rc<dyn crate::printer::EmitResolver> {
        EmitHost::new_emit_resolver(self, emit_context)
    }

    // Go: compiler/emitHost.go:138 emitHost.IsSourceFileFromExternalLibrary
    fn is_source_file_from_external_library(&self, file: Node) -> bool {
        is_source_file_from_external_library(file)
    }
}

// Go: compiler/program.go:1667 FilterNoEmitSemanticDiagnostics
pub fn filter_no_emit_semantic_diagnostics(
    mut diagnostics: Vec<Diagnostic>,
    options: &CompilerOptions,
) -> Vec<Diagnostic> {
    if !options.no_emit.is_true() {
        return diagnostics;
    }
    diagnostics.retain(|d| !d.skipped_on_no_emit());
    diagnostics
}

// Go: compiler/program.go:1676 getSemanticDiagnosticsWithChecker
pub fn get_semantic_diagnostics_with_checker(
    ctx: &Context,
    c: &mut Checker,
    source_file: Node,
) -> Vec<Diagnostic> {
    let mut diags = filter_no_emit_semantic_diagnostics(
        get_bind_and_check_diagnostics_with_checker(
            ctx,
            c,
            source_file,
            false, /*includeDeferredGlobals*/
        ),
        &prog().options,
    );
    diags.extend(get_include_processor_diagnostics(source_file));
    diags
}

// Go: compiler/program.go:1686 getBindAndCheckDiagnosticsWithChecker
// getBindAndCheckDiagnosticsWithChecker gets semantic diagnostics for a single file using a
// caller-provided checker, including bind diagnostics, checker diagnostics, and handling
// of @ts-ignore/@ts-expect-error directives.
pub fn get_bind_and_check_diagnostics_with_checker(
    ctx: &Context,
    file_checker: &mut Checker,
    source_file: Node,
    include_deferred_globals: bool,
) -> Vec<Diagnostic> {
    let compiler_options = &prog().options;
    if skip_type_checking(source_file, false) {
        return Vec::new();
    }
    let previous_globals = if include_deferred_globals {
        file_checker.get_global_diagnostics()
    } else {
        Vec::new()
    };

    // Checker creation forces binding, so bind diagnostics will be populated.
    bind_all();
    let mut diags = file_bind_data(source_file).bind_diagnostics.clone();
    diags.extend(file_checker.get_diagnostics_exported(ctx, source_file));

    if include_deferred_globals {
        if file_checker.was_canceled() {
            return Vec::new();
        }
        let current_globals = file_checker.get_global_diagnostics();
        if current_globals.len() > previous_globals.len() {
            for diagnostic in current_globals {
                let (_, found) = crate::gostd::slices::binary_search_func(
                    &previous_globals,
                    &diagnostic,
                    |previous: &Diagnostic, diagnostic: &&Diagnostic| {
                        compare_diagnostics(previous, diagnostic)
                    },
                );
                if !found {
                    diags.push(diagnostic);
                }
            }
        }
    }

    let is_plain_js = is_plain_js_file(source_file, compiler_options.check_js);
    if is_plain_js {
        diags.retain(|d| is_plain_js_error(d.code));
        return diags;
    }

    let info = source_file_info(source_file);
    let is_js = info.script_kind == ScriptKind::JS || info.script_kind == ScriptKind::JSX;
    let is_check_js = is_js && is_check_js_enabled_for_file(source_file, compiler_options);
    if is_check_js {
        diags.extend(info.jsdoc_diagnostics.iter().cloned());
    }

    let (mut filtered, directives_by_line) =
        get_diagnostics_with_preceding_directives(source_file, diags);
    for directive in directives_by_line.values() {
        // Above we changed all used directive kinds to @ts-ignore, so any @ts-expect-error directives that
        // remain are unused and thus errors.
        if directive.kind == CommentDirectiveKind::EXPECT_ERROR {
            filtered.push(new_diagnostic(
                source_file,
                directive.loc,
                diag::Unused_ts_expect_error_directive,
                Vec::new(),
            ));
        }
    }
    // #4712
    apply_content_mapper_diagnostic_directives(source_file, filtered)
}

// Go: compiler/program.go:1739 applyContentMapperDiagnosticDirectives (#4712)
fn apply_content_mapper_diagnostic_directives(
    source_file: Node,
    diags: Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    let directives = source_file_diagnostic_directives(source_file);
    if directives.is_empty() {
        return diags;
    }
    let mut used = vec![false; directives.len()];
    let mut mark_used = |diag: &Diagnostic| -> bool {
        if diag.file != source_file || !diag.source().is_empty() || is_hidden_error(diag) {
            return false;
        }
        for (i, directive) in directives.iter().enumerate() {
            if diag.pos >= directive.virtual_range.pos() && diag.pos < directive.virtual_range.end()
            {
                used[i] = true;
                return true;
            }
        }
        false
    };
    let mut filtered: Vec<Diagnostic> = diags.into_iter().filter(|diag| !mark_used(diag)).collect();
    for (i, directive) in directives.iter().enumerate() {
        if directive.policy == crate::ast::MappedDiagnosticDirectivePolicy::EXPECT && !used[i] {
            filtered.push(crate::ast::new_external_diagnostic(
                source_file,
                directive.original_range,
                &directive.source,
                crate::diagnostics::Category::Error,
                directive.unused_code,
                &directive.unused_message_text,
            ));
        }
    }
    filtered
}

/// The shared store reports the circles also without `noImplicitAny`
/// (`Checker::reports_circles`). Such an error does not use a directive.
fn is_hidden_error(diagnostic: &Diagnostic) -> bool {
    let options = &prog().options;
    crate::checker::file_job::IMPLICIT_ANY_CODES.contains(&diagnostic.code)
        && !options.get_strict_option_value(options.no_implicit_any)
}

// Go: compiler/program.go:1775 getDiagnosticsWithPrecedingDirectives
// PORT: Go returns a map by line; its iteration order is random and the
// caller sorts the result later. A `SortedMap` gives a fixed order.
fn get_diagnostics_with_preceding_directives(
    source_file: Node,
    diags: Vec<Diagnostic>,
) -> (
    Vec<Diagnostic>,
    goport_cell::sorted_map::SortedMap<i32, CommentDirective>,
) {
    let mut directives_by_line = goport_cell::sorted_map::SortedMap::new();
    let info = source_file_info(source_file);
    if info.comment_directives.is_empty() {
        return (diags, directives_by_line);
    }
    // Build map of directives by line number
    for directive in &info.comment_directives {
        let line = get_ecma_line_of_position(source_file, directive.loc.pos());
        directives_by_line.insert(line, *directive);
    }
    let line_starts = &*get_ecma_line_starts(source_file);
    let text = source_file_text(source_file);
    let mut filtered = Vec::with_capacity(diags.len());
    for diagnostic in diags {
        let mut ignore_diagnostic = false;
        if diagnostic.file != source_file || is_hidden_error(&diagnostic) {
            filtered.push(diagnostic);
            continue;
        }
        let mut line = compute_line_of_position(line_starts, diagnostic.pos) - 1;
        while line >= 0 {
            // If line contains a @ts-ignore or @ts-expect-error directive, ignore this diagnostic and change
            // the directive kind to @ts-ignore to indicate it was used.
            if let Some(directive) = directives_by_line.get_mut(&line) {
                ignore_diagnostic = true;
                directive.kind = CommentDirectiveKind::IGNORE;
                break;
            }
            // Stop searching backwards when we encounter a line that isn't blank or a comment.
            if !is_comment_or_blank_line(&text, line_starts[line as usize] as usize) {
                break;
            }
            line -= 1;
        }
        // Effect-TS/tsgo patch 006: never suppress Effect diagnostics (377xxx)
        // with @ts-expect-error/@ts-ignore. Effect has its own directives.
        if ignore_diagnostic && crate::effect::is_effect_code(diagnostic.code) {
            ignore_diagnostic = false;
        }
        if !ignore_diagnostic {
            filtered.push(diagnostic);
        }
    }
    (filtered, directives_by_line)
}

// Go: compiler/program.go:1830 getSuggestionDiagnosticsWithChecker
fn get_suggestion_diagnostics_with_checker(
    ctx: &Context,
    file_checker: &mut Checker,
    source_file: Node,
) -> Vec<Diagnostic> {
    // `Checker::check_unmatched_js_doc_parameters` makes no suggestions there.
    assert!(is_multi_program(), "suggestions in a one-program process");
    if skip_type_checking(source_file, false) {
        return Vec::new();
    }

    // #4776: no bind suggestion diagnostics.
    file_checker.get_suggestion_diagnostics(ctx, source_file)
}

// Go: compiler/program.go:1838 isCommentOrBlankLine
fn is_comment_or_blank_line(text: &str, mut pos: usize) -> bool {
    let text = text.as_bytes();
    while pos < text.len() && (text[pos] == b' ' || text[pos] == b'\t') {
        pos += 1;
    }
    pos == text.len()
        || pos < text.len() && (text[pos] == b'\r' || text[pos] == b'\n')
        || pos + 1 < text.len() && text[pos] == b'/' && text[pos + 1] == b'/'
}

// Go: compiler/program.go:1847 SortAndDeduplicateDiagnostics
pub fn sort_and_deduplicate_diagnostics(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    crate::gostd::slices::sort_func(&mut diagnostics, compare_diagnostics);
    compact_and_merge_related_infos(diagnostics)
}

// Go: compiler/program.go:1855 compactAndMergeRelatedInfos
// Remove duplicate diagnostics and, for sequences of diagnostics that differ only by related information,
// create a single diagnostic with sorted and deduplicated related information.
fn compact_and_merge_related_infos(diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let mut result = Vec::with_capacity(diagnostics.len());
    let mut diagnostics = diagnostics.into_iter().peekable();
    while let Some(mut d) = diagnostics.next() {
        let mut n = 1;
        while let Some(other) =
            diagnostics.next_if(|other| equal_diagnostics_no_related_info(&d, other))
        {
            d.related_information
                .extend(other.related_information.iter().cloned());
            n += 1;
        }
        if n > 1 {
            // Go: compiler/program.go:1714 slices.SortFunc(relatedInfos, ast.CompareDiagnostics)
            let related: &mut Vec<Diagnostic> = &mut d.related_information;
            crate::gostd::slices::sort_func(related, compare_diagnostics);
            related.dedup_by(|b, a| equal_diagnostics(a, b));
        }
        result.push(d);
    }
    result
}

// Go: compiler/program.go:1886 LineCount
pub fn line_count() -> i32 {
    let mut count = 0;
    for file in prog().source_files() {
        count += file.ecma_line_map().len() as i32;
    }
    count
}

// Go: compiler/program.go:1894 IdentifierCount
// PORT: Go `int`, so `i64`: the sum can pass 2^31 (idcount64). Go's `int`
// wraps past 2^63, so the adds wrap too: a debug build gives the release
// result and does not panic.
pub fn identifier_count() -> i64 {
    let mut count: i64 = 0;
    for file in prog().source_files() {
        count = count.wrapping_add(file.identifier_count);
    }
    count
}

// Go: compiler/program.go:1902 SymbolCount
// PORT: an unbound file (the program had syntactic errors) has the Go zero
// value.
pub fn symbol_count() -> i32 {
    let mut count: u32 = 0;
    // Go has not bound the files of `bind_after_parse` before `bind_all`.
    let is_bound = held_tables(prog()).bound.get().is_some() || bound_after_parse().is_empty();
    for file in prog().source_files().filter(|_| is_bound) {
        count += file
            .file_bind
            .get()
            .map_or(0, |data| data.symbol_count as u32);
    }
    for value in for_each_checker_parallel(|_, c| c.symbol_count) {
        count = count.wrapping_add(value);
    }
    count as i32
}

// Go: compiler/program.go:1915 TypeCount
pub fn type_count() -> i32 {
    let mut val: u32 = 0;
    for value in for_each_checker_parallel(|_, c| c.type_count) {
        val = val.wrapping_add(value);
    }
    val as i32
}

// Go: compiler/program.go:1923 InstantiationCount
pub fn instantiation_count() -> i32 {
    let mut val: u32 = 0;
    for value in for_each_checker_parallel(|_, c| c.total_instantiation_count) {
        val = val.wrapping_add(value);
    }
    val as i32
}

// Go: compiler/program.go:2274 GetDiagnosticsOfAnyProgram (ts#64085)
// PORT: Go calls `program.GetGlobalDiagnostics` and
// `program.GetDeclarationDiagnostics` directly. They are callbacks here so a
// caller can guard them the same way as the bind and semantic callbacks.
// Go nil `files` is `None` (#4699). `is_compiler_program` is the Go type
// assertion `program.(*Program)`: true for a plain program, false for an
// incremental one.
// PERF: Go passes `GetBindDiagnostics` and drops its list, so a caller passes
// the bind here.
pub fn get_diagnostics_of_any_program(
    files: Option<&[Node]>,
    skip_no_emit_check_for_dts_diagnostics: bool,
    bind_source_files: &mut dyn FnMut(),
    get_semantic_diagnostics: &mut dyn FnMut(Node) -> Vec<Diagnostic>,
    get_global_diagnostics: &mut dyn FnMut() -> Vec<Diagnostic>,
    get_declaration_diagnostics: &mut dyn FnMut(Node) -> Vec<Diagnostic>,
    is_compiler_program: bool,
) -> Vec<Diagnostic> {
    // Go `appendDiagnosticsForAllFiles` (a closure over `files`).
    fn append_diagnostics_for_all_files(
        files: Option<&[Node]>,
        diagnostics: &mut Vec<Diagnostic>,
        get_diagnostics: &mut dyn FnMut(Node) -> Vec<Diagnostic>,
    ) {
        for &file in files.unwrap_or(&[Node::NIL]) {
            if prog().is_cancelled() {
                break;
            }
            diagnostics.extend(get_diagnostics(file));
        }
    }

    if prog().is_cancelled() {
        return Vec::new();
    }
    let options = &prog().options;
    let mut all_diagnostics = get_config_file_parsing_diagnostics();
    let config_file_parsing_diagnostics_length = all_diagnostics.len();

    // #4712
    let mut syntactic_diagnostics = Vec::new();
    append_diagnostics_for_all_files(
        files,
        &mut syntactic_diagnostics,
        &mut get_syntactic_diagnostics,
    );
    if !syntactic_diagnostics.is_empty() {
        // Per-file content mapper failures are syntactic diagnostics, but the locationless diagnostic
        // that disables a repeatedly failing mapper must still be reported.
        all_diagnostics.extend(content_mapper_diagnostics());
    }
    all_diagnostics.extend(syntactic_diagnostics);

    if all_diagnostics.len() != config_file_parsing_diagnostics_length {
        // PORT: not in Go. Without a check, the outputs of a file can depend on
        // the outputs that its checker has made before, so no store makes them.
        leave_store();
    }

    // If we didn't have any syntactic errors, then also try getting the program (options),
    // global and semantic errors.
    if all_diagnostics.len() == config_file_parsing_diagnostics_length {
        all_diagnostics.extend(get_program_diagnostics());
        if all_diagnostics.len() != config_file_parsing_diagnostics_length {
            // PORT: as above.
            leave_store();
        }

        // Do binding early so we can track the time.
        if !prog().is_cancelled() {
            bind_source_files();
        }

        if options.list_files_only.is_false_or_unknown() {
            all_diagnostics.extend(get_global_diagnostics());

            if all_diagnostics.len() == config_file_parsing_diagnostics_length {
                append_diagnostics_for_all_files(
                    files,
                    &mut all_diagnostics,
                    get_semantic_diagnostics,
                );
                if is_compiler_program {
                    // Incremental programs cache checking globals with file diagnostics;
                    // a late sweep would also collect incidental signature-generation globals.
                    all_diagnostics.extend(get_global_diagnostics());
                }
            }

            if (skip_no_emit_check_for_dts_diagnostics || options.no_emit.is_true())
                && options.get_emit_declarations()
                && all_diagnostics.len() == config_file_parsing_diagnostics_length
            {
                append_diagnostics_for_all_files(
                    files,
                    &mut all_diagnostics,
                    get_declaration_diagnostics,
                );
            }
        }
    }
    // Effect-TS/tsgo patch 009: Effect diagnostics ignored for the exit code
    // do not block emit under noEmitOnError.
    if skip_no_emit_check_for_dts_diagnostics {
        if let Some(effect) = options.effect.as_deref() {
            all_diagnostics =
                crate::effect::filter_diagnostics_for_exit_code(Some(effect), &all_diagnostics)
                    .into_owned();
        }
    }
    all_diagnostics
}

// Go: compiler/program.go:2690 plainJSErrors
// PORT: built on each call from the generated message statics (a static set
// cannot read them at compile time). It is only used for plain JS files.
fn is_plain_js_error(code: i32) -> bool {
    let messages: [&'static crate::diagnostics::Message; 98] = [
        // binder errors
        diag::Cannot_redeclare_block_scoped_variable_0,
        diag::A_module_cannot_have_multiple_default_exports,
        diag::Another_export_default_is_here,
        diag::The_first_export_default_is_here,
        diag::Identifier_expected_0_is_a_reserved_word_at_the_top_level_of_a_module,
        diag::Identifier_expected_0_is_a_reserved_word_in_strict_mode_Modules_are_automatically_in_strict_mode,
        diag::Identifier_expected_0_is_a_reserved_word_that_cannot_be_used_here,
        diag::X_constructor_is_a_reserved_word,
        diag::X_delete_cannot_be_called_on_an_identifier_in_strict_mode,
        diag::Code_contained_in_a_class_is_evaluated_in_JavaScript_s_strict_mode_which_does_not_allow_this_use_of_0_For_more_information_see_https_Colon_Slash_Slashdeveloper_mozilla_org_Slashen_US_Slashdocs_SlashWeb_SlashJavaScript_SlashReference_SlashStrict_mode,
        diag::Invalid_use_of_0_Modules_are_automatically_in_strict_mode,
        diag::Invalid_use_of_0_in_strict_mode,
        diag::A_label_is_not_allowed_here,
        diag::X_with_statements_are_not_allowed_in_strict_mode,
        // grammar errors
        diag::A_break_statement_can_only_be_used_within_an_enclosing_iteration_or_switch_statement,
        diag::A_break_statement_can_only_jump_to_a_label_of_an_enclosing_statement,
        diag::A_class_declaration_without_the_default_modifier_must_have_a_name,
        diag::A_class_member_cannot_have_the_0_keyword,
        diag::A_comma_expression_is_not_allowed_in_a_computed_property_name,
        diag::A_continue_statement_can_only_be_used_within_an_enclosing_iteration_statement,
        diag::A_continue_statement_can_only_jump_to_a_label_of_an_enclosing_iteration_statement,
        diag::A_default_clause_cannot_appear_more_than_once_in_a_switch_statement,
        diag::A_default_export_must_be_at_the_top_level_of_a_file_or_module_declaration,
        // ts#64640
        diag::A_deferred_import_must_specify_a_namespace_binding,
        diag::A_definite_assignment_assertion_is_not_permitted_in_this_context,
        diag::A_destructuring_declaration_must_have_an_initializer,
        diag::A_get_accessor_cannot_have_parameters,
        diag::A_rest_element_cannot_contain_a_binding_pattern,
        diag::A_rest_element_cannot_have_a_property_name,
        diag::A_rest_element_cannot_have_an_initializer,
        diag::A_rest_element_must_be_last_in_a_destructuring_pattern,
        diag::A_rest_parameter_cannot_have_an_initializer,
        diag::A_rest_parameter_must_be_last_in_a_parameter_list,
        diag::A_rest_parameter_or_binding_pattern_may_not_have_a_trailing_comma,
        diag::A_return_statement_cannot_be_used_inside_a_class_static_block,
        diag::A_set_accessor_cannot_have_rest_parameter,
        diag::A_set_accessor_must_have_exactly_one_parameter,
        // ts#63915
        diag::A_source_phase_import_must_specify_a_local_binding,
        diag::An_export_declaration_can_only_be_used_at_the_top_level_of_a_module,
        diag::An_export_declaration_cannot_have_modifiers,
        diag::An_import_declaration_can_only_be_used_at_the_top_level_of_a_module,
        diag::An_import_declaration_cannot_have_modifiers,
        diag::An_object_member_cannot_be_declared_optional,
        diag::Argument_of_dynamic_import_cannot_be_spread_element,
        diag::Cannot_assign_to_private_method_0_Private_methods_are_not_writable,
        diag::Cannot_redeclare_identifier_0_in_catch_clause,
        diag::Catch_clause_variable_cannot_have_an_initializer,
        diag::Class_decorators_can_t_be_used_with_static_private_identifier_Consider_removing_the_experimental_decorator,
        diag::Classes_can_only_extend_a_single_class,
        diag::Classes_may_not_have_a_field_named_constructor,
        diag::Did_you_mean_to_use_a_Colon_An_can_only_follow_a_property_name_when_the_containing_object_literal_is_part_of_a_destructuring_pattern,
        diag::Duplicate_label_0,
        diag::Dynamic_imports_can_only_accept_a_module_specifier_and_an_optional_set_of_attributes_as_arguments,
        diag::X_for_await_loops_cannot_be_used_inside_a_class_static_block,
        diag::JSX_attributes_must_only_be_assigned_a_non_empty_expression,
        diag::JSX_elements_cannot_have_multiple_attributes_with_the_same_name,
        diag::JSX_expressions_may_not_use_the_comma_operator_Did_you_mean_to_write_an_array,
        diag::JSX_property_access_expressions_cannot_include_JSX_namespace_names,
        diag::Jump_target_cannot_cross_function_boundary,
        diag::Line_terminator_not_permitted_before_arrow,
        diag::Modifiers_cannot_appear_here,
        // ts#63915
        diag::Named_and_namespace_imports_are_not_allowed_in_a_source_phase_import,
        diag::Only_a_single_variable_declaration_is_allowed_in_a_for_in_statement,
        diag::Only_a_single_variable_declaration_is_allowed_in_a_for_of_statement,
        // ts#63915
        diag::Optional_chaining_cannot_be_used_with_import_source,
        diag::Private_identifiers_are_not_allowed_outside_class_bodies,
        diag::Private_identifiers_are_only_allowed_in_class_bodies_and_may_only_be_used_as_part_of_a_class_member_declaration_property_access_or_on_the_left_hand_side_of_an_in_expression,
        diag::Property_0_is_not_accessible_outside_class_1_because_it_has_a_private_identifier,
        // ts#63915
        diag::Source_phase_imports_are_not_allowed_on_statements_that_compile_to_CommonJS_require_calls,
        // ts#63915
        diag::Source_phase_imports_are_only_supported_when_the_module_option_is_set_to_esnext_nodenext_or_preserve,
        diag::Tagged_template_expressions_are_not_permitted_in_an_optional_chain,
        diag::The_left_hand_side_of_a_for_of_statement_may_not_be_async,
        diag::The_variable_declaration_of_a_for_in_statement_cannot_have_an_initializer,
        diag::The_variable_declaration_of_a_for_of_statement_cannot_have_an_initializer,
        diag::Trailing_comma_not_allowed,
        diag::Variable_declaration_list_cannot_be_empty,
        diag::X_0_and_1_operations_cannot_be_mixed_without_parentheses,
        diag::X_0_expected,
        // ts#63915
        diag::X_0_is_not_a_valid_meta_property_for_keyword_import_Did_you_mean_meta_defer_or_source,
        diag::X_0_is_not_a_valid_meta_property_for_keyword_1_Did_you_mean_2,
        diag::X_0_list_cannot_be_empty,
        diag::X_0_modifier_already_seen,
        diag::X_0_modifier_cannot_appear_on_a_constructor_declaration,
        diag::X_0_modifier_cannot_appear_on_a_module_or_namespace_element,
        diag::X_0_modifier_cannot_appear_on_a_parameter,
        diag::X_0_modifier_cannot_appear_on_class_elements_of_this_kind,
        diag::X_0_modifier_cannot_be_used_here,
        diag::X_0_modifier_must_precede_1_modifier,
        diag::X_0_declarations_can_only_be_declared_inside_a_block,
        diag::X_0_declarations_must_be_initialized,
        diag::X_extends_clause_already_seen,
        diag::X_let_is_not_allowed_to_be_used_as_a_name_in_let_or_const_declarations,
        diag::Class_constructor_may_not_be_a_generator,
        diag::Class_constructor_may_not_be_an_accessor,
        diag::X_await_expressions_are_only_allowed_within_async_functions_and_at_the_top_levels_of_modules,
        diag::X_await_using_statements_are_only_allowed_within_async_functions_and_at_the_top_levels_of_modules,
        diag::Private_field_0_must_be_declared_in_an_enclosing_class,
        // Type errors
        diag::This_condition_will_always_return_0_since_JavaScript_compares_objects_by_reference_not_value,
    ];
    messages.iter().any(|m| m.code() as i32 == code)
}

// ---------------------------------------------------------------------------
// Output (Go diagnosticwriter/diagnosticwriter.go, non-pretty)
// ---------------------------------------------------------------------------

// Go: diagnosticwriter/diagnosticwriter.go:576 WriteFormatDiagnostic
// PORT: Go writes to an io.Writer; this returns the text.
// PORT: Go wraps the diagnostic in `ASTDiagnostic`, whose `File` and `Pos`
// go through `resolve` (#4712): see `resolve_diagnostic_location`.
pub fn format_diagnostic(diagnostic: &Diagnostic) -> String {
    let mut output = String::new();
    if diagnostic.file.is_some() {
        let resolved = resolve_diagnostic_location(diagnostic);
        let (line, character) = if resolved.use_original {
            // Go `newOriginalTextFile`: the position is in the original text.
            ecma_line_and_utf16_character_of_text_position(
                &source_file_original_text(diagnostic.file),
                resolved.loc.pos(),
            )
        } else {
            get_ecma_line_and_utf16_character_of_position(diagnostic.file, resolved.loc.pos())
        };
        let info = source_file_info(diagnostic.file);
        output.push_str(&format!(
            "{}({},{}): ",
            tspath::relative_name_from_directory(
                &get_current_directory(),
                info.file_name(),
                use_case_sensitive_file_names()
            ),
            line + 1,
            character + 1
        ));
    }
    output.push_str(&format!(
        "{} {}{}: ",
        diagnostic.category.name(),
        diagnostic_prefix(diagnostic),
        diagnostic.code
    ));
    write_flattened_diagnostic_message(&mut output, diagnostic, "\n");
    output.push('\n');
    output
}

// Go: diagnosticwriter/diagnosticwriter.go:94 resolvedLocation (#4712)
// resolvedLocation describes how a diagnostic on a content-mapped file should be reported.
struct ResolvedLocation {
    loc: TextRange,
    use_original: bool, // render against the file's original, untransformed text
    synthesized: bool,  // the range is in virtual code with no corresponding original location
}

// Go: diagnosticwriter/diagnosticwriter.go:104 (*ASTDiagnostic).resolve (#4712)
// resolve determines where and against which text a diagnostic should be reported. A content mapper's
// own diagnostics already carry original ranges. A compiler diagnostic on a content-mapped file has its
// virtual range mapped back to the original; if it falls entirely within synthesized code, there is no
// original location, so it is shown against the virtual text and flagged as synthesized.
fn resolve_diagnostic_location(d: &Diagnostic) -> ResolvedLocation {
    let loc = TextRange::new(d.pos, d.end);
    let mut resolved = ResolvedLocation {
        loc,
        use_original: false,
        synthesized: false,
    };
    if d.file.is_nil() {
        return resolved;
    }
    if !d.source().is_empty() {
        resolved.use_original = true;
    } else if let Some(span_map) = source_file_span_map(d.file) {
        let (mapped, fidelity) =
            crate::spanmap::SpanMap::virtual_to_original_span(Some(span_map), loc);
        if fidelity == crate::spanmap::Fidelity::NONE {
            resolved.synthesized = true;
        } else {
            resolved.loc = mapped;
            resolved.use_original = true;
        }
    }
    resolved
}

/// Go `scanner.GetECMALineAndUTF16CharacterOfPosition` on the Go
/// `originalTextFile` of a content-mapped file (#4712), whose line map is
/// `core.ComputeECMALineStarts` of its original text.
// PORT: the original text has no file node, so this is the scanner code on
// the text (with Go's panics for a `pos` out of the text).
fn ecma_line_and_utf16_character_of_text_position(text: &str, pos: i32) -> (i32, i32) {
    crate::scanner_util::ecma_line_and_utf16_character_of_text_position(
        &compute_ecma_line_starts(text),
        text,
        pos,
    )
}

// Go: diagnosticwriter/diagnosticwriter.go:388 diagnosticPrefix (#4712)
// diagnosticPrefix returns the prefix shown before a diagnostic's code, e.g. "TS" for compiler
// diagnostics or a content mapper's custom source for its diagnostics.
fn diagnostic_prefix(diagnostic: &Diagnostic) -> &str {
    let source = diagnostic.source();
    if !source.is_empty() {
        return source;
    }
    "TS"
}

// Go: diagnosticwriter/diagnosticwriter.go:570 WriteFormatDiagnostics
pub fn write_format_diagnostics(output: &mut String, diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        output.push_str(&format_diagnostic(diagnostic));
    }
}

// Go: diagnosticwriter/diagnosticwriter.go:366 WriteFlattenedDiagnosticMessage
// PORT: this writer has no Go `FormattingOptions`, so the locale is
// Go `locale.Default` and the text is English (see execute/tsc/diagnostics.rs
// `write_format_diagnostic`).
fn write_flattened_diagnostic_message(writer: &mut String, diagnostic: &Diagnostic, newline: &str) {
    writer.push_str(&diagnostic.localize(&crate::locale::DEFAULT));
    for chain in ast_diagnostic_message_chain(diagnostic).iter() {
        flatten_diagnostic_message_chain(writer, chain, newline, 1);
    }
}

// Go: diagnosticwriter/diagnosticwriter.go:153 (*ASTDiagnostic).MessageChain
// PORT: Go wraps each chain entry in `ASTDiagnostic`; the entries are the
// diagnostics themselves here.
fn ast_diagnostic_message_chain(d: &Diagnostic) -> Cow<'_, [Diagnostic]> {
    // #4712
    if !resolve_diagnostic_location(d).synthesized {
        return Cow::Borrowed(&d.message_chain);
    }
    let mut result = Vec::with_capacity(d.message_chain.len() + 1);
    result.extend(d.message_chain.iter().cloned());
    // The diagnostic points into synthesized virtual code; make clear the shown location is not in the
    // original file, and which content mapper produced it.
    result.push(new_compiler_diagnostic(
        diag::This_location_is_in_virtual_code_produced_by_the_content_mapper_0_and_has_no_corresponding_location_in_the_original_file,
        args![source_file_content_mapper(d.file)],
    ));
    Cow::Owned(result)
}

// Go: diagnosticwriter/diagnosticwriter.go:374 flattenDiagnosticMessageChain
fn flatten_diagnostic_message_chain(
    writer: &mut String,
    chain: &Diagnostic,
    new_line: &str,
    level: usize,
) {
    writer.push_str(new_line);
    for _ in 0..level {
        writer.push_str("  ");
    }
    writer.push_str(&chain.localize(&crate::locale::DEFAULT));
    for child in ast_diagnostic_message_chain(chain).iter() {
        flatten_diagnostic_message_chain(writer, child, new_line, level + 1);
    }
}

// Emit support: run work on a file's checker thread without holding the checker.

/// Runs `f(file)` for each file on the thread of the file's checker, with
/// no checker borrowed, and returns the results in file order. The emit
/// resolver borrows its checker itself (`with_checker_at`), so emit runs
/// through this instead of `with_type_checker_for_file`.
pub fn run_on_checker_threads_for_files<R: Send + 'static>(
    files: &[Node],
    f: impl Fn(Node) -> R + Send + Sync + 'static,
) -> Vec<R> {
    send_on_checker_threads_for_files(files, f).wait()
}

/// `run_on_checker_threads_for_files` without the wait: sends `f(file)` for
/// each file to the thread of the file's checker and returns. Each checker
/// thread runs its jobs in the order they are sent, after the jobs sent to
/// it before. On a checker thread the jobs run here, at once.
pub fn send_on_checker_threads_for_files<R: Send + 'static>(
    files: &[Node],
    f: impl Fn(Node) -> R + Send + Sync + 'static,
) -> PendingCheckerJobs<R> {
    if worker_index().is_some() {
        return PendingCheckerJobs::Inline(files.iter().map(|&file| f(file)).collect());
    }
    let f = Arc::new(f);
    let send = |&file: &Node| {
        let f = Arc::clone(&f);
        send_thread_job(checker_index_for_file(file), move || f(file))
    };
    PendingCheckerJobs::Sent(files.iter().map(send).collect())
}

/// The jobs of `send_on_checker_threads_for_files`, one per file, or their
/// results when they ran on the thread of the caller.
pub enum PendingCheckerJobs<R> {
    Sent(Vec<JobReceiver<R>>),
    Inline(Vec<R>),
}

impl<R: 'static> PendingCheckerJobs<R> {
    /// Waits for the jobs and returns the results in file order (`wait_jobs`).
    pub fn wait(self) -> Vec<R> {
        match self {
            PendingCheckerJobs::Sent(receivers) => wait_jobs(receivers),
            PendingCheckerJobs::Inline(results) => results,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The merge of equal diagnostics gives the result of Go's loop in
    // `compactAndMergeRelatedInfos` (compiler/program.go:1855, `reference`).
    // The files include two parses with one name, so diagnostics that compare
    // equal but keep different file nodes show the tie order of the sort.
    #[test]
    fn sort_and_deduplicate_matches_the_value_sort() {
        use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
        fn reference(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
            crate::gostd::slices::sort_func(&mut diagnostics, compare_diagnostics);
            let mut result = Vec::new();
            let mut i = 0;
            while i < diagnostics.len() {
                let d = &diagnostics[i];
                let mut n = 1;
                while i + n < diagnostics.len()
                    && equal_diagnostics_no_related_info(d, &diagnostics[i + n])
                {
                    n += 1;
                }
                let mut merged = d.clone();
                if n > 1 {
                    let mut related: Vec<Diagnostic> = diagnostics[i..i + n]
                        .iter()
                        .flat_map(|x| x.related_information.iter().cloned())
                        .collect();
                    if !related.is_empty() {
                        crate::gostd::slices::sort_func(&mut related, compare_diagnostics);
                        related.dedup_by(|b, a| equal_diagnostics(a, b));
                        merged.set_related_info(related);
                    }
                }
                result.push(merged);
                i += n;
            }
            result
        }
        let parse = |name: &str| {
            let opts = SourceFileParseOptions {
                file_name: name.to_string(),
                ..Default::default()
            };
            parse_source_file(&opts, "let a = 1;\n", ScriptKind::TS).root
        };
        // "/B.ts" < "/a.ts" < "/a.ts" (another parse) < "/b.ts" < "/\u{e4}.ts" by bytes.
        let files = [
            Node::NIL,
            parse("/b.ts"),
            parse("/a.ts"),
            parse("/\u{e4}.ts"),
            parse("/B.ts"),
            parse("/a.ts"),
        ];
        let messages = [
            diag::Cannot_find_name_0,
            diag::Cannot_redeclare_block_scoped_variable_0,
            diag::Unused_ts_expect_error_directive,
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let mut make = |next: &mut dyn FnMut(u64) -> u64| {
            let file = files[next(files.len() as u64) as usize];
            let pos = next(4) as i32;
            let message = messages[next(messages.len() as u64) as usize];
            let args = vec![["x", "y"][next(2) as usize].to_string()];
            new_diagnostic(
                file,
                TextRange::new(pos, pos + next(2) as i32),
                message,
                args,
            )
        };
        let mut diagnostics = Vec::new();
        for _ in 0..3000 {
            let mut d = make(&mut next);
            for _ in 0..next(3).saturating_sub(1) {
                let related = make(&mut next);
                d.add_related_info(Some(related));
            }
            diagnostics.push(d);
        }
        let expected = reference(diagnostics.clone());
        let got = sort_and_deduplicate_diagnostics(diagnostics);
        assert!(expected.len() < 1000, "the list has duplicates to merge");
        assert!(
            expected.iter().any(|d| d.related_information.len() > 2),
            "some merges join related information"
        );
        let text = |list: &[Diagnostic]| list.iter().map(|d| format!("{d:?}")).collect::<Vec<_>>();
        assert_eq!(text(&got), text(&expected));
        assert!(sort_and_deduplicate_diagnostics(Vec::new()).is_empty());
    }

    // Options that differ only in the `paths` order are different values:
    // each program keeps its own order.
    #[test]
    fn interned_options_keep_the_paths_order() {
        let with_paths = |keys: [&str; 2]| CompilerOptions {
            config_file_path: "/interned_options_keep_the_paths_order/tsconfig.json".into(),
            paths: Some(
                keys.iter()
                    .map(|&key| (key.to_string(), Some(vec![format!("./{key}")])))
                    .collect(),
            ),
            ..CompilerOptions::default()
        };
        let a = with_paths(["a/*", "*"]);
        let b = with_paths(["*", "a/*"]);
        assert_eq!(a, b, "the derived == ignores the order");
        assert!(!a.deep_equal(&b));
        assert!(a.deep_equal(&a.clone()));

        let interned_a = intern_compiler_options(&a);
        let interned_b = intern_compiler_options(&b);
        assert!(!std::ptr::eq(interned_a, interned_b));
        let keys = |options: &CompilerOptions| {
            options
                .paths
                .as_ref()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(interned_a), ["a/*", "*"]);
        assert_eq!(keys(interned_b), ["*", "a/*"]);
        let again = intern_compiler_options(&b.clone());
        assert!(std::ptr::eq(again, interned_b));

        // The watch mode config check (Go `reflect.DeepEqual`) sees it too.
        use crate::frontend::tsoptions::parsed_options::ParsedOptions;
        let parsed = |options: CompilerOptions| ParsedOptions {
            compiler_options: std::sync::Arc::new(options),
            ..ParsedOptions::default()
        };
        assert!(parsed(a.clone()) != parsed(b));
        assert!(parsed(a.clone()) == parsed(a));
    }

    #[test]
    fn build_info_reads_intern_equal_options() {
        use crate::execute::incremental::build_info_to_snapshot::build_info_to_snapshot;
        use crate::execute::incremental::incremental::parse_build_info;
        use crate::frontend::compiler::new_compiler_host;
        use crate::frontend::tsoptions::new_parsed_command_line;
        use crate::frontend::vfs::osvfs_fs;

        let current_directory = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let fs = osvfs_fs();
        let config = new_parsed_command_line(
            Arc::new(CompilerOptions {
                ts_build_info_file: "interned_options.tsbuildinfo".into(),
                ..CompilerOptions::default()
            }),
            Vec::new(),
            None,
            tspath::ComparePathsOptions {
                use_case_sensitive_file_names: fs.use_case_sensitive_file_names(),
                current_directory: current_directory.clone(),
            },
        );
        let host = new_compiler_host(&current_directory, fs, "", None, None, None);
        let read = |text: &str| -> &'static CompilerOptions {
            let info = parse_build_info(text).unwrap();
            build_info_to_snapshot(&info, &config, host.as_ref()).options
        };
        let text = r#"{"options":{"strict":true,"noEmit":true}}"#;
        let first = read(text);
        let again = read(text);
        let different = read(r#"{"options":{"strict":false,"noEmit":true}}"#);
        let expected = CompilerOptions {
            strict: Tristate::True,
            no_emit: Tristate::True,
            ..CompilerOptions::default()
        };
        assert_eq!(first, &expected);
        assert_eq!(first, again);
        assert!(std::ptr::eq(first, again));
        assert!(std::ptr::eq(first, intern_compiler_options(&expected)));
        assert!(!std::ptr::eq(first, different));
        assert_eq!(
            different,
            &CompilerOptions {
                strict: Tristate::False,
                ..expected
            }
        );
    }

    // Go: compiler/emitter.go:518-537 sourceFileMayBeEmitted: the JSON file part. No Go test covers this part. The
    // expected values come from Go at pin B (16c25522e123): the same calls in
    // a Go test, and for the cases marked "oracle" also a `noEmit`
    // incremental tsgo run, where a JSON file that Go may emit is in
    // `affectedFilesPendingEmit`. ts#64159 changed three of them (marked
    // "pin 3e9236361fa9"): the same calls in a followups79 Go probe at that
    // pin (`TestFollowups79ProbeD`).
    #[test]
    fn json_file_may_be_emitted_matches_go() {
        // (file, outDir, rootDir, config file path, may be emitted)
        let cases = [
            // No outDir.
            ("/proj/src/data.json", "", "/proj/src", "", false),
            // No rootDir and no config file: the common directory is unknown.
            ("/proj/src/data.json", "/proj/dist", "", "", true),
            // oracle: under rootDir.
            ("/proj/src/data.json", "/proj/dist", "/proj/src", "", true),
            // oracle: outside rootDir, the output path is the file itself.
            ("/proj/data.json", "/proj/dist", "/proj/src", "", false),
            // pin 3e9236361fa9: outDir is rootDir, so the output path is the
            // file itself (pin B: true).
            ("/proj/src/data.json", "/proj/src", "/proj/src", "", false),
            // pin 3e9236361fa9: outDir is the config file directory (pin B:
            // true).
            (
                "/proj/src/data.json",
                "/proj",
                "",
                "/proj/tsconfig.json",
                false,
            ),
            // pin 3e9236361fa9: the path starts with rootDir, but not at a
            // separator, so it is outside rootDir (pin B: true).
            (
                "/proj/src-data/data.json",
                "/proj/dist",
                "/proj/src",
                "",
                false,
            ),
            // A root keeps its separator.
            ("/data.json", "/", "/", "", false),
        ];
        for (file, out_dir, root_dir, config_file_path, expected) in cases {
            let options = CompilerOptions {
                out_dir: out_dir.to_string(),
                root_dir: root_dir.to_string(),
                config_file_path: config_file_path.to_string(),
                ..Default::default()
            };
            assert_eq!(
                json_file_may_be_emitted(file, &options, "/proj", true),
                expected,
                "{file} outDir {out_dir:?} rootDir {root_dir:?} config {config_file_path:?}"
            );
        }
    }

    /// Loads a program version of `files` (name, text) with no lib files and
    /// `threads` bind threads, and runs `f` with it current, on a thread of
    /// its own.
    fn with_small_program<R: Send + 'static>(
        name: &str,
        threads: usize,
        files: &[(&str, &str)],
        f: impl FnOnce(&'static GoProgram) -> R + Send + 'static,
    ) -> R {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let names: Vec<&str> = files.iter().map(|&(name, _)| name).collect();
        let config = dir.join("tsconfig.json");
        std::fs::write(
            &config,
            format!(
                r#"{{ "compilerOptions": {{ "noLib": true, "types": [] }}, "files": {names:?} }}"#
            ),
        )
        .unwrap();
        let result = std::thread::spawn(move || {
            TEST_BIND_THREADS.set(Some(threads));
            let program = try_load_version(&config.to_string_lossy(), |_| {})
                .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
            let _program = crate::core::enter_program(Some(program));
            f(program)
        })
        .join();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
    }

    /// Runs `bind_all` on `threads` threads for a program of four files
    /// whose files `failing` panic in the bind, one bind each, and returns
    /// how many `bind_all` calls panicked before one bound every file.
    fn failed_binds(name: &str, threads: usize, failing: &'static [usize]) -> usize {
        let files = [
            ("a.ts", "export const a = 1;\n"),
            ("b.ts", "export const b = 1;\n"),
            ("c.ts", "export const c = 1;\n"),
            ("d.ts", "export const d = 1;\n"),
        ];
        with_small_program(name, threads, &files, move |program| {
            let roots: Vec<Node> = program.source_files().map(|file| file.root).collect();
            let mut failed = 0;
            for &file in failing {
                *crate::binder::TEST_PANIC_IN_BIND.lock().unwrap() =
                    Some((roots[file].file_index(), 1));
                let bind = std::panic::catch_unwind(bind_all);
                assert!(bind.is_err(), "the bind of file {file} panics");
                assert!(
                    !source_file_is_bound(roots[file]),
                    "file {file} is not bound"
                );
                failed += 1;
            }
            bind_all();
            for root in roots {
                assert!(source_file_is_bound(root));
                assert_eq!(root.locals().len(), 1, "one declaration");
            }
            failed
        })
    }

    // followups61 (R211 reviewer items a and b): a panic in one bind thread
    // does not stop the others, and `bind_all` raises it on the loading
    // thread.
    #[test]
    fn a_bind_chain_link_that_panics_leaves_the_binders() {
        let _guard = crate::binder::TEST_PANIC_BINDS.lock().unwrap();
        assert_eq!(failed_binds("goport-bind-chain", 4, &[2]), 1);
        assert_eq!(failed_binds("goport-bind-chain", 3, &[0]), 1);
        assert_eq!(failed_binds("goport-bind-chain", 1, &[1]), 1);
    }

    // followups61 round 2 (R211 reviewer item b, skeptic): more failed binds
    // of one program, one after the other, and a last one that binds the rest.
    // With two threads, a failed `bind_all` can keep the files that the other
    // thread bound, so the same file fails each time.
    #[test]
    fn a_bind_chain_link_whose_bind_failed_leaves_the_binders_once() {
        let _guard = crate::binder::TEST_PANIC_BINDS.lock().unwrap();
        assert_eq!(failed_binds("goport-bind-chain-failed", 1, &[3, 2, 1]), 3);
        assert_eq!(failed_binds("goport-bind-chain-failed", 2, &[3, 3, 3]), 3);
    }

    // bindgap1: the threads of an early bind (`start_early_bind`) bind every
    // file, and no file has its binder output until the join
    // (`BindThreads::finish`). Without the join no file is bound.
    #[test]
    fn a_held_bind_queue_holds_its_files_until_the_release() {
        let files = [
            ("a.ts", "export const a = 1;\n"),
            ("b.ts", "export const b = 1;\n"),
            ("c.ts", "export const c = 1;\n"),
            ("d.ts", "export const d = 1;\n"),
        ];
        for release in [true, false] {
            with_small_program("goport-bind-held", 3, &files, move |program| {
                let roots: Vec<Node> = program.source_files().map(|file| file.root).collect();
                let mut threads = BindThreads::start(&roots);
                assert_eq!(threads.threads.len(), 2);
                // Every file is bound, and none has its output.
                while threads.threads.iter().any(|thread| !thread.is_finished()) {
                    std::thread::yield_now();
                }
                assert!(threads.queue.next.load(Ordering::Relaxed) >= roots.len());
                assert!(!roots.iter().any(|&root| source_file_is_bound(root)));
                if release {
                    threads.finish();
                } else {
                    drop(threads);
                }
                assert!(
                    roots
                        .iter()
                        .all(|&root| source_file_is_bound(root) == release)
                );
            });
        }
    }

    // followups63 (R214 reviewer item 2): the binder names a pattern ambient
    // module with import attributes after the node id of the attributes (Go
    // binder.go:305 getDeclarationName, `ast.GetNodeId`). The ids are
    // process-wide, as in Go, so a bind on a bind thread gives each such
    // module its own name.
    #[test]
    fn a_bind_that_gives_a_node_id_on_a_bind_thread_matches_the_serial_bind() {
        let files = [
            ("a.d.ts", "declare const a: number;\n"),
            (
                "b.d.ts",
                "declare module \"*.b\" with { type: \"b\" } {\n    export const b: number;\n}\n",
            ),
            ("c.d.ts", "declare const c: number;\n"),
            (
                "d.d.ts",
                "declare module \"*.d\" with { type: \"d\" } {\n    export const d: number;\n}\n",
            ),
            ("e.d.ts", "declare const e: number;\n"),
        ];
        // The locals of each file (names) after a bind on `threads` threads.
        let bind = |threads: usize| {
            with_small_program("goport-bind-node-id", threads, &files, |program| {
                bind_all();
                program
                    .source_files()
                    .map(|file| {
                        let locals = file.root.locals();
                        locals.iter().map(|(name, _)| name.to_string()).collect()
                    })
                    .collect::<Vec<Vec<String>>>()
            })
        };
        /// `name` without the node id of a pattern module, and whether it had
        /// one.
        fn split(name: &str) -> (&str, bool) {
            match name.split_once("pattern@") {
                Some((prefix, id)) => {
                    assert!(id.bytes().any(|b| b.is_ascii_digit()), "no node id: {name}");
                    (prefix, true)
                }
                None => (name, false),
            }
        }
        let (serial, parallel) = (bind(1), bind(4));
        for locals in [&serial, &parallel] {
            let mut patterns: Vec<&String> = locals
                .iter()
                .flatten()
                .filter(|name| split(name).1)
                .collect();
            assert_eq!(patterns.len(), 2, "named after node ids: {locals:?}");
            patterns.dedup();
            assert_eq!(patterns.len(), 2, "each has its own id: {locals:?}");
        }
        let shape = |locals: &[Vec<String>]| -> Vec<Vec<(String, bool)>> {
            let split = |name: &String| {
                let (name, pattern) = split(name);
                (name.to_string(), pattern)
            };
            locals
                .iter()
                .map(|file| file.iter().map(split).collect())
                .collect()
        };
        assert_eq!(shape(&parallel), shape(&serial));
    }

    /// The classes with private names of the bound files of `program`, in
    /// binder order, with their symbol ids.
    fn private_name_class_ids(program: &'static GoProgram) -> Vec<Vec<(String, u64)>> {
        program
            .source_files()
            .map(|file| {
                let bind = file.file_bind.get().expect("file is bound");
                bind.private_name_classes
                    .iter()
                    .map(|class| {
                        let id = crate::ast::symbol_number(class.symbol());
                        let name = class.name();
                        let name = if name.is_nil() { "" } else { name.text() };
                        (name.to_string(), id)
                    })
                    .collect()
            })
            .collect()
    }

    // privname1 (Bun corpus case 05-P4): Go's bind gives each class with
    // private names its symbol id when it names the first private member
    // (binder.go:375), and the node builder prints that id in the name
    // (`(typeof D)["\uFFFD#1@#d"]`). `bind_all` gives the ids after the bind,
    // in Go's `--singleThreaded` order: b.ts first, then a.ts in binder
    // order (function declarations first). The serial, parallel and
    // `--singleThreaded` binds of the port give the same ids. Go with
    // `--singleThreaded` prints the two lines below with ids 1 and 4. Go's
    // default parallel bind races: it printed other ids (B=3, D=4) in 6 of
    // 120 runs (R227 reviewer).
    #[test]
    fn bind_all_gives_private_name_classes_go_bind_ids() {
        let dir = std::env::temp_dir().join(format!("goport-private-ids-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let globals = "interface Array<T> {}\ninterface Boolean {}\ninterface CallableFunction {}\n\
                       interface Function {}\ninterface IArguments {}\ninterface NewableFunction {}\n\
                       interface Number {}\ninterface Object {}\ninterface RegExp {}\n\
                       interface String {}\n";
        let files = [
            ("globals.d.ts", globals),
            (
                "a.ts",
                "class A { #a = 1; x = class B { static readonly #b: unique symbol; \
                 static t() { const n: number = B.#b; } }; }\n\
                 function f() { class C { #c = 1; } }\n",
            ),
            (
                "b.ts",
                "class D { static readonly #d: unique symbol; \
                 static t() { const n: number = D.#d; } }\n",
            ),
        ];
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        // Loads, binds and checks the program on a new thread, with
        // `threads` bind threads and `singleThreaded` as given. Returns the
        // classes of each file with their ids, and the TS2322 messages. The
        // counter is process-wide and other tests run at the same time, so
        // the test looks at the order of the ids.
        let run = |name: &str, threads: usize, single_threaded: bool| {
            let config = dir.join(format!("{name}.json"));
            std::fs::write(
                &config,
                format!(
                    r#"{{ "compilerOptions": {{ "noLib": true, "types": [], "noEmit": true,
                         "singleThreaded": {single_threaded} }},
                         "files": ["globals.d.ts", "a.ts", "b.ts"] }}"#
                ),
            )
            .unwrap();
            std::thread::spawn(move || {
                TEST_BIND_THREADS.set(Some(threads));
                let program = try_load_version(&config.to_string_lossy(), |_| {})
                    .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
                let scope = crate::core::enter_program(Some(program));
                bind_all();
                let classes = private_name_class_ids(program);
                let messages: Vec<String> = program
                    .source_files()
                    .flat_map(|file| get_semantic_diagnostics(file.root))
                    .map(|d| format_diagnostic(&d))
                    .collect();
                drop(scope);
                release_program(program);
                (classes, messages)
            })
            .join()
            .unwrap()
        };
        let serial = run("serial", 1, false);
        let parallel = run("parallel", 4, false);
        let single = run("single", 1, true);
        let _ = std::fs::remove_dir_all(&dir);
        for (classes, messages) in [&serial, &parallel, &single] {
            let [globals, a, b] = classes.as_slice() else {
                panic!("three files");
            };
            assert!(globals.is_empty());
            let names = |classes: &[(String, u64)]| -> Vec<String> {
                classes.iter().map(|(name, _)| name.clone()).collect()
            };
            assert_eq!(names(a), ["C", "A", "B"], "the classes in binder order");
            assert_eq!(names(b), ["D"]);
            let ids = [b[0].1, a[0].1, a[1].1, a[2].1];
            assert!(
                ids.is_sorted(),
                "Go gives the ids in this order: {classes:?}"
            );
            // The literal has the escape of the internal prefix, as in Go.
            let (b, d) = (a[2].1, b[0].1);
            assert!(
                messages.len() == 2
                    && messages[0].contains(&format!(
                        "Type '(typeof B)[\"\\uFFFD#{b}@#b\"]' is not assignable"
                    ))
                    && messages[1].contains(&format!(
                        "Type '(typeof D)[\"\\uFFFD#{d}@#d\"]' is not assignable"
                    )),
                "the node builder prints Go's ids: {messages:?}"
            );
        }
    }

    // TS2783 prints `left.Name()` (checker.go:13626). For a private name Go
    // holds the class's symbol id there, which Go's bind gives (binder.go:375):
    // at pin 3e9236361fa9 Go prints `'\u{FFFD}#1@#x'`, `'\u{FFFD}#2@#y'` and
    // `'\u{FFFD}#3@#z'` for this file. The port's name holds a class key, so the
    // message must print Go's id, not the key. The member `[k]` has the name
    // from a literal type, and no private identifier declares it.
    #[test]
    fn spread_override_prints_go_private_name_ids() {
        let dir = std::env::temp_dir().join(format!("goport-ts2783-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let globals = "interface Array<T> {}\ninterface Boolean {}\ninterface CallableFunction {}\n\
                       interface Function {}\ninterface IArguments {}\ninterface NewableFunction {}\n\
                       interface Number {}\ninterface Object {}\ninterface RegExp {}\n\
                       interface String {}\n";
        let a = "class K { m() { return { #x: 1, ...{ #x: 2 } }; } }\n\
                 class L { #y = 1; n() { return { #y: 1, a: 1, ...{ #y: 2, a: 2 } }; } }\n\
                 class M { #z = { v: 1 }; }\n\
                 declare function infer<A>(x: { [K in keyof A]: { v: A[K] } }): A;\n\
                 const m = infer(new M());\n\
                 declare const k: keyof typeof m;\n\
                 const n = { [k]: 1, ...{ [k]: 2 } };\n";
        std::fs::write(dir.join("globals.d.ts"), globals).unwrap();
        std::fs::write(dir.join("a.ts"), a).unwrap();
        let config = dir.join("tsconfig.json");
        std::fs::write(
            &config,
            r#"{ "compilerOptions": { "noLib": true, "types": [], "noEmit": true },
                 "files": ["globals.d.ts", "a.ts"] }"#,
        )
        .unwrap();
        let (messages, classes) = std::thread::spawn(move || {
            let program = try_load_version(&config.to_string_lossy(), |_| {})
                .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
            let scope = crate::core::enter_program(Some(program));
            bind_all();
            let classes = private_name_class_ids(program);
            let messages: Vec<String> = program
                .source_files()
                .flat_map(|file| get_semantic_diagnostics(file.root))
                .filter(|d| d.code() == 2783)
                .map(|d| format_diagnostic(&d))
                .collect();
            drop(scope);
            release_program(program);
            (messages, classes)
        })
        .join()
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let [(_, k), (_, l), (_, m)] = classes[1].as_slice() else {
            panic!("three classes: {classes:?}");
        };
        assert!(
            messages.len() == 4
                && messages[0].contains(&format!("'\u{FFFD}#{k}@#x' is specified more than once"))
                && messages[1].contains(&format!("'\u{FFFD}#{l}@#y' is specified more than once"))
                && messages[2].contains("'a' is specified more than once")
                && messages[3].contains(&format!("'\u{FFFD}#{m}@#z' is specified more than once")),
            "TS2783 prints Go's private name ids: {messages:?}"
        );
    }

    // TS4094 prints `propertySymbol.Name()` for a private or protected
    // member, and `ast.SymbolName` for a private name, which is
    // `symbol.Name()` for an object literal `#z` (nodebuilderimpl.go:2777,
    // 2780). Go holds the class's symbol id in such a name: at pin
    // 3e9236361fa9 Go prints the lines below with ids 2 (the class
    // expression) and 1 (`K`), in `--singleThreaded` and in default mode.
    // The port's name holds a class key, so the message must print Go's id.
    #[test]
    fn private_in_base_of_class_expression_prints_go_private_name_ids() {
        let dir = std::env::temp_dir().join(format!("goport-ts4094-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let globals = "interface Array<T> {}\ninterface Boolean {}\ninterface CallableFunction {}\n\
                       interface Function {}\ninterface IArguments {}\ninterface NewableFunction {}\n\
                       interface Number {}\ninterface Object {}\ninterface RegExp {}\n\
                       interface String {}\n";
        let a = "export const C = class { private #x = 1; protected #y = 2; };\n\
                 export function f() { class K { m() { return { #z: 1 }; } } return new K().m(); }\n";
        std::fs::write(dir.join("globals.d.ts"), globals).unwrap();
        std::fs::write(dir.join("a.ts"), a).unwrap();
        let config = dir.join("tsconfig.json");
        std::fs::write(
            &config,
            r#"{ "compilerOptions": { "noLib": true, "types": [], "target": "es2022",
                 "declaration": true, "emitDeclarationOnly": true },
                 "files": ["globals.d.ts", "a.ts"] }"#,
        )
        .unwrap();
        let (messages, classes) = std::thread::spawn(move || {
            let program = try_load_version(&config.to_string_lossy(), |_| {})
                .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
            let scope = crate::core::enter_program(Some(program));
            bind_all();
            let classes = private_name_class_ids(program);
            let messages: Vec<String> = program
                .source_files()
                .flat_map(|file| get_declaration_diagnostics(file.root))
                .filter(|d| d.code() == 4094)
                .map(|d| format_diagnostic(&d))
                .collect();
            drop(scope);
            release_program(program);
            (messages, classes)
        })
        .join()
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        // `K` is in a function declaration, which the binder binds first.
        let [(_, k), (_, c)] = classes[1].as_slice() else {
            panic!("two classes: {classes:?}");
        };
        let property = |name: &str| {
            format!("Property '{name}' of exported anonymous class type may not be private")
        };
        let want = [
            property("#x"),
            property("#y"),
            property(&format!("\u{FFFD}#{c}@#x")),
            property(&format!("\u{FFFD}#{c}@#y")),
            property(&format!("\u{FFFD}#{k}@#z")),
        ];
        assert!(
            messages.len() == want.len()
                && messages
                    .iter()
                    .zip(&want)
                    .all(|(m, w)| m.contains(w.as_str())),
            "TS4094 prints Go's private name ids: {messages:?}"
        );
    }

    #[test]
    fn json_file_may_be_emitted_case_insensitive() {
        let options = CompilerOptions {
            out_dir: "/proj/dist".to_string(),
            root_dir: "/proj/SRC".to_string(),
            ..Default::default()
        };
        assert!(json_file_may_be_emitted(
            "/proj/src/data.json",
            &options,
            "/proj",
            false
        ));
        assert!(!json_file_may_be_emitted(
            "/proj/src/data.json",
            &options,
            "/proj",
            true
        ));
    }

    // bindgapcost1: Go `getAdditionalJSSyntacticDiagnostics` reports only
    // decorated parameters, so `has_syntactic_diagnostics` walks only a file
    // whose parse made one (`SourceFile::has_decorated_parameter`).
    // Class and member decorators do not mark a file. A decorated `this`
    // parameter marks it, and the walk finds nothing (its facts are only
    // `SUBTREE_CONTAINS_TYPESCRIPT`, ast.go `ParameterDeclaration`).
    #[test]
    fn only_a_parse_with_a_decorated_parameter_has_additional_js_diagnostics() {
        use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
        // (text, the parse mark, the additional diagnostics)
        const CASES: [(&str, bool, usize); 6] = [
            ("export class B { m(@d x) {} }\n", true, 1),
            ("export class B { constructor(@d x, @e y) {} }\n", true, 2),
            (
                "export function f(@d x) { return function (@e y) { return x + y; }; }\n",
                true,
                2,
            ),
            ("export function f(@d this) {}\n", true, 0),
            (
                "@d export class B { @d m(x) {} @d accessor y = 1; }\n",
                false,
                0,
            ),
            ("export function f(x) { return (y) => x + y; }\n", false, 0),
        ];
        let options = CompilerOptions::default();
        for (text, mark, count) in CASES {
            let opts = SourceFileParseOptions {
                file_name: "/a.js".to_string(),
                ..Default::default()
            };
            let parsed = parse_source_file(&opts, text, ScriptKind::JS);
            assert_eq!(parsed.has_decorated_parameter, mark, "{text}");
            let found = get_additional_js_syntactic_diagnostics(parsed.root, &options);
            assert_eq!(found.len(), count, "{text}");
        }
    }
}
