use crate::contentmapper;
use crate::emitter::program_emit::{EmitOptions, WriteFile, WriteFileData};
use crate::execute::build::host::{BuildCompilerHost, WrittenPaths};
use crate::execute::build::orchestrator::Orchestrator;
use crate::execute::build::up_to_date_status::*;
use crate::execute::incremental::build_info::{
    BuildInfoRootInfoReader, build_info_version, content_mapper_identities,
    is_build_info_file_name_default_library,
};
use crate::execute::incremental::emit_files::{
    buffer_early_emit_writes, flush_writes_on_this_thread, fs_error_text,
};
use crate::execute::incremental::program::{
    NestedEmitNow, Program as IncrementalProgram, build_info_program,
    new_program as new_incremental_program,
};
use crate::execute::incremental::{BuildInfo, compute_hash};
use crate::execute::tsc::compile::{CompileTimes, System, Writer};
use crate::execute::tsc::diagnostics::{DiagnosticReporter, quiet_diagnostics_reporter};
use crate::execute::tsc::emit::{
    EmitInput, emit_and_report_statistics, get_trace_with_writer_from_sys,
};
use crate::execute::tsc::{ExitStatus, Statistics};
use crate::frontend::prelude::*;
use crate::gostd::{Context, GoError};
use crate::switch::{OfThreads, THREADS, Threads};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

// This file ports execute/build/buildtask.go.
//
// PORT: concurrency. `ParsedCommandLine` and the frontend program are not
// `Send`, so tasks are `Rc<RefCell<BuildTask>>` and run on one thread, the
// orchestrator thread. It is the loading thread of every program of the
// build. Go `done` and `built` channels and the mutexes are dropped.
// `buildProject` is split where `compileAndEmit` has made the program
// (`build_project_start`) and the rest
// (`build_project_finish`). The orchestrator starts a task after its
// upstream tasks are done, finishes it later, and calls `report` in
// `order` (see orchestrator.rs). The work that Go does on the task
// goroutines still runs at the same time: each program checks on its own
// checker threads from `build_project_start` on (`start_check`), emits on
// them when the check ends (the writes wait for `build_project_finish`),
// and frees them in the background (`release_task_program`).
//
// PORT: the watch-only `updateWatch` and `resetConfig` are in
// orchestrator_watch.rs, with the orchestrator watch code.
//
// PORT: the task keeps the statistics of `tsc.EmitAndReportStatistics` for
// the build aggregate, as Go does. `opts.Testing` is `None` outside tests.
//
// PORT: Go `time.Time` is `Option<SystemTime>` (`None` = zero), as in
// up_to_date_status.rs.

// Go: build/buildtask.go:25 buildKind
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuildKind {
    #[default]
    None,
    Pseudo,
    Program,
}

// Go: build/buildtask.go:33 upstreamTask
// PORT: Go `int` index into `ProjectReferences()` is `usize`.
pub struct UpstreamTask {
    pub task: Rc<RefCell<BuildTask>>,
    pub ref_index: usize,
}

// Go: build/buildtask.go:37 buildInfoEntry
// PORT: Go `*time.Time` is `Option<Option<SystemTime>>` (nil pointer vs a
// pointer to a possibly zero time). Go `*incremental.BuildInfo` is
// `Option<Arc<BuildInfo>>`: the emit gives its build info in an `Arc`
// (`WriteFileData::build_info`).
#[derive(Clone)]
pub struct BuildInfoEntry {
    pub build_info: Option<Arc<BuildInfo>>,
    /// ts#64159 (Go `fileName`, buildtask.go:39): the absolute build info
    /// file name. `path` is its path key.
    pub file_name: String,
    pub path: Path,
    pub m_time: Option<SystemTime>,
    pub dts_time: Option<Option<SystemTime>>,
    // PORT: not in Go (perf). What a prefetch thread made from
    // `build_info` for the up-to-date check (`StatusPrefetch`), until the
    // check takes it or the build ends (`BuildTask::drop_status_prefetch`).
    pub status_prefetch: Option<OfThreads<StatusPrefetch>>,
}

impl BuildInfoEntry {
    /// An entry for the build info file `file_name`, with no build info.
    fn new(orchestrator: &Orchestrator, file_name: &str) -> Self {
        BuildInfoEntry {
            build_info: None,
            file_name: get_normalized_absolute_path(
                file_name,
                &orchestrator.compare_paths_options.current_directory,
            ),
            path: orchestrator.to_path(file_name),
            m_time: None,
            dts_time: None,
            status_prefetch: None,
        }
    }
}

/// PORT: not in Go (perf). The parts of `getUpToDateStatus` that need only
/// the build info and the file lists. A prefetch thread computes them from
/// the build info that it read, ahead of the check (see `BuildInfoPrefetch`
/// in orchestrator.rs), else the check does. Go computes them in the check,
/// on the task's builder goroutine. The check uses those of a thread only
/// when they were made for its build info directory and file lists.
pub struct StatusPrefetch {
    /// The build info directory that the other fields are for.
    pub build_info_directory: String,
    /// Go `getBuildInfoRootInfoReader()`.
    pub root_info_reader: BuildInfoRootInfoReader,
    /// `toPath` of each root file (`resolved.FileNames()`), in order.
    pub input_paths: Vec<Path>,
    /// `GetNormalizedAbsolutePath(buildInfoFileName, buildInfoDirectory)`
    /// and its `toPath`, for each build info file name, in order.
    pub file_names: Vec<(String, Path)>,
    /// The set of `input_paths`: the check's `seenRoots` after its loop
    /// over the root files.
    pub input_path_set: FxHashSet<Path>,
    /// The check's `resolvedRoots`: the resolved path of each root of the
    /// root info reader.
    pub resolved_roots: FxHashSet<Path>,
    /// Go `buildInfo.GetPackageJsons(buildInfoDirectory)` and
    /// `GetMissingPackageJsons`, collected. The check takes them.
    pub package_jsons: Vec<String>,
    pub missing_package_jsons: Vec<String>,
    /// The mtime (`incremental.GetMTime`) of each root file, by its index
    /// in `input_paths`, and of each file of `file_names`, by its index
    /// there, that the thread read (`read_m_times`); None for a file that
    /// it did not read, and empty when the check made the parts. The check
    /// takes them where it would read the file system
    /// (`BuildHost::get_m_time_of_path`).
    pub input_m_times: Vec<Option<Option<SystemTime>>>,
    pub file_m_times: Vec<Option<Option<SystemTime>>>,
}

/// PORT: not in Go (perf). The options of a task that decide whether its
/// up-to-date check returns before it reads the mtimes of its inputs. A
/// prefetch thread reads for the check only what the check reads
/// (`reads_input_times`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct StatusCheckOptions {
    is_incremental: bool,
    emit_declarations: bool,
    no_check: bool,
    no_emit: bool,
    /// The Effect rules run (`BuildInfo::is_valid_version`).
    effect: bool,
}

impl StatusCheckOptions {
    pub fn new(options: &CompilerOptions) -> Self {
        StatusCheckOptions {
            is_incremental: options.is_incremental(),
            emit_declarations: options.get_emit_declarations(),
            no_check: options.no_check.is_true(),
            no_emit: options.no_emit.is_true(),
            effect: crate::effect::rulerunner::enabled_options(options).is_some(),
        }
    }

    /// False when `get_up_to_date_status` returns for `build_info` before
    /// it reads an input mtime: the version, error and pending emit checks
    /// that read only the build info and these options. True otherwise,
    /// also when the check may return early for another reason.
    pub fn reads_input_times(self, build_info: &BuildInfo) -> bool {
        if !build_info.is_valid_version(self.effect) {
            return false;
        }
        if build_info.errors
            || (!self.no_check && (build_info.semantic_errors || build_info.check_pending))
        {
            return false;
        }
        if self.is_incremental {
            if !build_info.is_incremental() {
                return false;
            }
            if (self.emit_declarations && build_info.emit_diagnostics_per_file.is_some())
                || (!self.no_check
                    && (build_info.change_file_set.is_some()
                        || build_info.semantic_diagnostics_per_file.is_some()))
            {
                return false;
            }
            if !self.no_emit
                && (build_info.change_file_set.is_some()
                    || build_info.affected_files_pending_emit.is_some())
            {
                return false;
            }
        }
        true
    }
}

impl StatusPrefetch {
    /// The check parts of `build_info`, read from `build_info_file_name`
    /// for a task with the root files `input_files`.
    pub fn new(
        build_info: &BuildInfo,
        build_info_file_name: &str,
        input_files: &[String],
        compare_paths_options: &ComparePathsOptions,
    ) -> Self {
        let to_path_fn = |file_name: &str| {
            to_path(
                file_name,
                &compare_paths_options.current_directory,
                compare_paths_options.use_case_sensitive_file_names,
            )
        };
        let build_info_directory = get_directory_path(&get_normalized_absolute_path(
            build_info_file_name,
            &compare_paths_options.current_directory,
        ));
        let root_info_reader = build_info
            .get_build_info_root_info_reader(&build_info_directory, compare_paths_options);
        let input_paths: Vec<Path> = input_files.iter().map(|file| to_path_fn(file)).collect();
        let input_path_set = input_paths.iter().cloned().collect();
        let resolved_roots = root_info_reader
            .roots()
            .filter_map(|root| {
                let (_, resolved) = root_info_reader.get_build_info_file_info(root);
                (!resolved.as_str().is_empty()).then_some(resolved)
            })
            .collect();
        let file_names = build_info
            .file_names
            .iter()
            .flatten()
            .map(|name| {
                let file = get_normalized_absolute_path(name, &build_info_directory);
                let path = to_path_fn(&file);
                (file, path)
            })
            .collect();
        let package_jsons = build_info
            .get_package_jsons(&build_info_directory)
            .collect();
        let missing_package_jsons = build_info
            .get_missing_package_jsons(&build_info_directory)
            .collect();
        StatusPrefetch {
            build_info_directory,
            root_info_reader,
            input_paths,
            file_names,
            input_path_set,
            resolved_roots,
            package_jsons,
            missing_package_jsons,
            input_m_times: Vec::new(),
            file_m_times: Vec::new(),
        }
    }

    /// Reads the mtimes (`input_m_times`, `file_m_times`) of the root files
    /// (`input_files`, the names of `input_paths`) and the files of the
    /// build info that are TypeScript sources (`is_typescript_source`), as
    /// `BuildHost::get_m_time` reads them (`incremental.GetMTime`) on `fs`.
    /// A build writes no TypeScript source as an output, so the mtime is
    /// most often the one that the check of the same build would read
    /// later. The exceptions, where a task writes the file (or its target)
    /// after this read and before the check, as Go reads it:
    /// - a build info file whose name has a TypeScript source extension
    ///   (`tsBuildInfoFile` `x.ts`). The check reads again each file that a
    ///   task of the build wrote (`BuildHost::get_m_time_of_path`).
    /// - a name that is a symbolic link to an output of another task. On
    ///   the OS file system a link is not read here
    ///   (`os_mod_times_of_non_links`), so the check reads it.
    /// - a link in a directory part of the name, to the output directory of
    ///   another task: not found, and the prefetched mtime stays.
    /// - a name that is a hard link to an output of another task (one file
    ///   with two names). The task writes the file in place under its own
    ///   name, and only that name is noted as written, so the prefetched
    ///   mtime of this name stays.
    /// The build drops what its checks did not take
    /// (`BuildTask::drop_status_prefetch`), so a later build reads the file
    /// system. Each path is read once: the build info lists the root files
    /// too. `os_fs`: `fs` is the wrapped OS file system (`is_wrapped_os_fs`),
    /// so the OS paths are read together.
    pub fn read_m_times(&mut self, fs: &dyn Fs, os_fs: bool, input_files: &[String]) {
        /// The index in `files` of the mtime of `file`, when it is read.
        fn index_of<'a>(
            files: &mut Vec<&'a str>,
            indexes: &mut FxHashMap<&'a Path, usize>,
            file: &'a str,
            path: &'a Path,
        ) -> Option<usize> {
            is_typescript_source(file).then(|| {
                *indexes.entry(path).or_insert_with(|| {
                    files.push(file);
                    files.len() - 1
                })
            })
        }
        let mut files = Vec::with_capacity(input_files.len());
        let mut indexes =
            FxHashMap::with_capacity_and_hasher(input_files.len(), Default::default());
        let input_indexes: Vec<Option<usize>> = input_files
            .iter()
            .zip(&self.input_paths)
            .map(|(file, path)| index_of(&mut files, &mut indexes, file, path))
            .collect();
        let file_indexes: Vec<Option<usize>> = self
            .file_names
            .iter()
            .map(|(file, path)| index_of(&mut files, &mut indexes, file, path))
            .collect();
        drop(indexes);
        let m_times: Vec<Option<Option<SystemTime>>> =
            if os_fs && files.iter().all(|file| file.starts_with('/')) {
                os_mod_times_of_non_links(files)
            } else {
                files
                    .iter()
                    .map(|file| Some(fs.stat(file).and_then(|stat| stat.mod_time())))
                    .collect()
            };
        let m_time_at = |index: &Option<usize>| index.and_then(|index| m_times[index]);
        self.input_m_times = input_indexes.iter().map(m_time_at).collect();
        self.file_m_times = file_indexes.iter().map(m_time_at).collect();
    }
}

/// True for a TypeScript file that is not a declaration file. A build
/// writes one only as a build info file with such a name (its outputs are
/// JavaScript, declaration, map, JSON and build info files; see
/// `StatusPrefetch::read_m_times`).
fn is_typescript_source(file_name: &str) -> bool {
    file_extension_is_one_of(
        file_name,
        &[EXTENSION_TS, EXTENSION_TSX, EXTENSION_MTS, EXTENSION_CTS],
    ) && !is_declaration_file_name(file_name)
}

// Go: build/buildtask.go:45 taskResult
// PORT: Go `program *incremental.Program` is `program` (`None` = nil). In
// tests the task keeps it until it reports, for `Testing.OnProgram`, and
// the orchestrator releases it there (`release_task_program`), where Go
// drops `t.result`. Outside tests the orchestrator releases it when the
// task is built, where Go sets it to nil (ts#64220).
// `has_changed_dts_file` is its `HasChangedDtsFile()` after the emit,
// which `updateDownstream` reads. Go `*tsc.Statistics` is an `Option`
// (nil = `None`).
pub struct TaskResult {
    /// Go `strings.Builder`. The reporters of the task and its compile
    /// write to it.
    pub builder: Rc<RefCell<Vec<u8>>>,
    pub report_status: DiagnosticReporter,
    pub diagnostic_reporter: DiagnosticReporter,
    pub exit_status: ExitStatus,
    pub statistics: Option<Statistics>,
    pub program: Option<IncrementalProgram>,
    pub has_changed_dts_file: bool,
    pub build_kind: BuildKind,
    pub files_to_delete: Vec<String>,
}

/// Go drops the task's program when the task is built (outside tests) or
/// `t.result` after `report`.
/// This frees the checker pool and the frontend of the program. Its static
/// files stay, and the task holds the freeable file versions that
/// `t.errors` point at (`BuildTask::held_file_versions`), so the
/// diagnostics in `t.errors` can still be written.
// PORT: Go frees the program in the background GC. The checker threads
// free their checkers while the build goes on
// (`program::release_program_in_background_later`). The frontend program
// frees when the result drops; the orchestrator drops it when its thread
// would wait anyway (`Orchestrator::keep_released`).
pub fn release_task_program(program: IncrementalProgram) -> crate::program::ReleasedProgram {
    let go_program = program.get_program();
    // PORT: perf. The snapshot's maps free on a thread (`drop_in_background`).
    if let Some(snapshot) = program.into_snapshot() {
        drop_in_background(snapshot);
    }
    crate::program::release_program_in_background_later(go_program)
}

/// PORT: not in Go (perf). An optional value that frees on the thread of
/// `drop_in_background` when it drops.
struct DropInBackground<T: Send + 'static>(Option<T>);

impl<T: Send + 'static> std::ops::Deref for DropInBackground<T> {
    type Target = Option<T>;
    fn deref(&self) -> &Option<T> {
        &self.0
    }
}

impl<T: Send + 'static> std::ops::DerefMut for DropInBackground<T> {
    fn deref_mut(&mut self) -> &mut Option<T> {
        &mut self.0
    }
}

impl<T: Send + 'static> Drop for DropInBackground<T> {
    fn drop(&mut self) {
        if let Some(value) = self.0.take() {
            drop_in_background(value);
        }
    }
}

/// PORT: not in Go (perf). Frees `value` on a thread that frees the values
/// sent to it in order, as Go's GC frees memory beside the build. Frees it
/// here when that thread cannot start. A value still queued at exit is not
/// freed.
pub(crate) fn drop_in_background<T: Send + 'static>(value: T) {
    // wasm32-wasip1 has no threads, so the thread cannot start. Saying so
    // leaves the thread out of the wasm module.
    #[cfg(target_family = "wasm")]
    drop(value);
    #[cfg(not(target_family = "wasm"))]
    drop_box_in_background(Box::new(value));
}

/// `drop_in_background` with one copy for all types.
#[cfg(not(target_family = "wasm"))]
fn drop_box_in_background(value: Box<dyn Send>) {
    type Garbage = Box<dyn Send>;
    static QUEUE: goport_cell::once::OnceLock<
        Option<Mutex<goport_cell::channel::Sender<Garbage>>>,
    > = goport_cell::once::OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (send, receive) = goport_cell::channel::channel::<Garbage>();
        std::thread::Builder::new()
            .name("goport-free".to_string())
            .spawn(crate::core::thread_main(move || {
                receive.into_iter().for_each(drop)
            }))
            .ok()
            .map(|_| Mutex::new(send))
    });
    let unsent = match queue {
        Some(send) => send
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(value)
            .err()
            .map(|err| err.0),
        None => Some(value),
    };
    drop(unsent);
}

// Go: build/buildtask.go:56 BuildTask
// PORT: Go `*tsoptions.ParsedCommandLine` shared with the host cache is
// `Option<Rc<ParsedCommandLine>>`. Go `*upToDateStatus` is
// `Option<UpToDateStatus>`. `pending` is a plain bool (see top). Go
// `contentMapperProjectOnce` (a `sync.Once`) is a bool; Go nil project and
// error are `None`.
pub struct BuildTask {
    pub config: String,
    pub resolved: Option<Rc<ParsedCommandLine>>,
    pub up_stream: Vec<UpstreamTask>,
    pub down_stream: Vec<Rc<RefCell<BuildTask>>>, // Only set and used in watch mode
    pub status: Option<UpToDateStatus>,
    /// PORT: not in Go (fast mode). `Orchestrator::note_busy_depths`.
    pub other_projects_run: bool,

    // task reporting
    pub result: Option<TaskResult>,

    pub build_info_entry: Option<BuildInfoEntry>,
    /// PORT: not in Go. In watch mode, when the cycle began that last gave
    /// the outputs their times (`Orchestrator::cycle_start`). A file that
    /// was saved after that can be newer than what the build read, also
    /// when the outputs are newer than the file.
    pub inputs_read_from: Option<SystemTime>,
    pub package_jsons: Vec<String>, // Only set and used in watch mode

    pub errors: Vec<Diagnostic>,
    /// PORT: not in Go. The freeable file versions that `errors` point at
    /// (`ast::diagnostic_file_versions`). The task's program is released
    /// when the task is built, before the task and the build summary report
    /// `errors` (`tsc -b --watch`; watchfree1). It is set after the
    /// compile, and cleared with `errors` (`compile_and_emit_start`,
    /// `reset_status`).
    held_file_versions: Vec<Arc<SourceFile>>,
    pub pending: bool,
    pub is_initial_cycle: bool,
    pub dirty: bool,
    pub state: TaskState,

    content_mapper_project_once: bool,
    pub content_mapper_project: Option<Rc<dyn contentmapper::Project>>,
    pub content_mapper_project_err: Option<GoError>,

    // PORT: not in Go. The compile between `build_project_start` and
    // `build_project_finish`.
    compile: Option<PendingCompile>,

    // PORT: not in Go. A Go panic in this task's builder goroutine (see
    // `build_project_start`).
    go_panic: Option<TaskGoPanic>,
}

/// PORT: how far a task is in a build (`Orchestrator::build_all_tasks`), in
/// place of the Go `done` and `built` channels. A task that is not in the
/// build is `Done`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    NotTaken,
    Waiting,
    Compiling,
    Done,
}

/// PORT: a Go panic in a builder goroutine of Go `rangeTasks`. In Go the
/// report goroutine still writes the reports of the tasks that are built
/// before the panic ends the process. The port reports on the thread that
/// runs the tasks, so `build_project_start` keeps the panic and `report`
/// raises it: the tasks before this one in `order` report first.
enum TaskGoPanic {
    /// The task panicked with this `go_panic` payload.
    Panicked(Box<dyn std::any::Any + Send>),
    /// An upstream task panicked. Go's builder of this task waits on it
    /// (`waitOnUpstream`) until the process ends, so the task does nothing.
    Upstream,
}

// The state of Go `compileAndEmit` from `NewProgram` to
// `EmitAndReportStatistics`: the program is made and not emitted yet.
struct PendingCompile {
    program: &'static GoProgram,
    incremental_program: IncrementalProgram,
    // Go `t.reportDiagnostic`, and what it appends to `t.errors`.
    report_diagnostic: DiagnosticReporter,
    errors: Rc<RefCell<Vec<Diagnostic>>>,
    compile_times: Rc<RefCell<CompileTimes>>,
    // Go `t.writeFile`, and the build info that it wrote.
    write_file: WriteFile,
    written_build_info: WrittenBuildInfo,
    // The writes that wait for the orchestrator thread (`DeferredWrites`).
    deferred_writes: Option<DeferredWrites>,
    // `incremental_program.start_emit` ran (see `compile_and_emit_start`),
    // and when the started check and emit ended. `None` in tests and on
    // wasm, where the emit starts in `compile_and_emit_finish`.
    started_times: Option<StartedTimes>,
}

/// PORT: not in Go (`--extendedDiagnostics`). When the check and the emit
/// that `compile_and_emit_start` started on the checker threads ended.
/// Outside tests the orchestrator finishes the task after both
/// (`build_all_tasks`), so the calls of `EmitFilesAndReportErrors` find
/// them done and time no wait. `compile_and_emit_finish` adds the spans
/// instead: the check time runs to the end of the check, and the emit time
/// from there to the end of the emit, as the waits of `tsc -p` do.
struct StartedTimes {
    /// `start_check` returned: it sent the check.
    sent: Instant,
    /// The last checker ended the check: a checker barrier sent behind it.
    check_end: Arc<Mutex<Option<Instant>>>,
    /// The emit behind the check ended too: the barrier of
    /// `notify_when_compiled`.
    emit_end: Arc<Mutex<Option<Instant>>>,
    threads: Threads,
}

impl StartedTimes {
    /// Right after `start_check`, before the emit starts: sends the barrier
    /// that marks the end of the check.
    fn check_sent() -> Self {
        let sent = Instant::now();
        let check_end = Arc::default();
        crate::program::send_checker_barrier(|| EndMark(Arc::clone(&check_end)));
        StartedTimes {
            sent,
            check_end,
            emit_end: Arc::default(),
            threads: Threads::default(),
        }
    }
}

/// Starts the emit behind the check that `program` has just started.
fn start_early_emit(program: &IncrementalProgram, write_file: &WriteFile) -> StartedTimes {
    let times = StartedTimes::check_sent();
    buffer_early_emit_writes(|| {
        program.start_emit(EmitOptions {
            write_file: Some(write_file.clone()),
            ..EmitOptions::default()
        });
    });
    times
}

/// A value of a checker barrier (`program::send_checker_barrier`). Its drop
/// keeps the latest time at which a value of its barrier dropped.
struct EndMark(Arc<Mutex<Option<Instant>>>);

impl Drop for EndMark {
    fn drop(&mut self) {
        let now = Instant::now();
        let mut end = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *end = Some(end.map_or(now, |end| end.max(now)));
    }
}

/// The time in `end`, the latest drop of an `EndMark`.
fn end_time(end: &Mutex<Option<Instant>>) -> Option<Instant> {
    *end.lock().unwrap_or_else(PoisonError::into_inner)
}

impl BuildTask {
    // PORT: Go `&BuildTask{config: config, isInitialCycle: ...}` followed by
    // `task.pending.Store(true)` in createBuildTasks (orchestrator.go:139).
    pub fn new(config: String, is_initial_cycle: bool) -> Self {
        BuildTask {
            config,
            resolved: None,
            up_stream: Vec::new(),
            down_stream: Vec::new(),
            status: None,
            other_projects_run: false,
            result: None,
            build_info_entry: None,
            inputs_read_from: None,
            package_jsons: Vec::new(),
            errors: Vec::new(),
            held_file_versions: Vec::new(),
            pending: true,
            is_initial_cycle,
            dirty: false,
            state: TaskState::Done,
            content_mapper_project_once: false,
            content_mapper_project: None,
            content_mapper_project_err: None,
            compile: None,
            go_panic: None,
        }
    }

    // Go: build/buildtask.go:84 (*BuildTask).getContentMapperProject (tsgo#4712)
    pub(crate) fn get_content_mapper_project(
        &mut self,
        orchestrator: &Orchestrator,
    ) -> (Option<Rc<dyn contentmapper::Project>>, Option<GoError>) {
        if !self.content_mapper_project_once {
            self.content_mapper_project_once = true;
            if let (Some(host), Some(resolved)) =
                (&orchestrator.content_mapper_host, &self.resolved)
                && !resolved.content_mappers().is_empty()
            {
                self.content_mapper_project = host.project(contentmapper::ProjectSpec {
                    config_file_name: resolved.config_name().to_string(),
                    mappers: resolved.content_mappers().to_vec(),
                    compiler_options: Some(resolved.compiler_options().clone()),
                });
            }
        }
        (
            self.content_mapper_project.clone(),
            self.content_mapper_project_err.clone(),
        )
    }

    /// Go `if t.contentMapperProject != nil { _ = t.contentMapperProject.Close() }`.
    pub(crate) fn close_content_mapper_project(&self) {
        if let Some(project) = &self.content_mapper_project {
            let _ = project.close();
        }
    }

    // Go: build/buildtask.go:98 (*BuildTask).refreshContentMapperProject (tsgo#4712)
    pub(crate) fn refresh_content_mapper_project(&mut self) {
        if let Some(project) = &self.content_mapper_project {
            self.content_mapper_project_err = project.refresh().err();
        }
    }

    fn result_mut(&mut self) -> &mut TaskResult {
        self.result.as_mut().expect("task result is set")
    }

    fn resolved(&self) -> &Rc<ParsedCommandLine> {
        self.resolved.as_ref().expect("resolved config")
    }

    fn status(&self) -> &UpToDateStatus {
        self.status.as_ref().expect("status is set")
    }

    // Go: `t.result.reportStatus(ast.NewCompilerDiagnostic(message, args...))`
    fn report_status(&mut self, message: &'static Message, args: Vec<String>) {
        (self.result_mut().report_status)(&new_compiler_diagnostic(message, args));
    }

    // Go: build/buildtask.go:104 (*BuildTask).waitOnUpstream
    // PORT: no-op. The orchestrator starts a task only when its upstream
    // tasks are done (see top).
    pub fn wait_on_upstream(&self) {}

    // Go: build/buildtask.go:115 (*BuildTask).unblockDownstream
    pub fn unblock_downstream(&mut self) {
        self.pending = false;
        self.is_initial_cycle = false;
    }

    // Go: build/buildtask.go:121 (*BuildTask).reportDiagnostic
    pub fn report_diagnostic(&mut self, err: Diagnostic) {
        (self.result_mut().diagnostic_reporter)(&err);
        self.errors.push(err);
    }

    // Go: build/buildtask.go:126 (*BuildTask).report
    // PORT: the orchestrator calls it in `order` when the task is built
    // (ts#64220: Go no longer waits for the previous task here). Go writes
    // the buffered output to `Sys.Writer()` and merges into the
    // orchestrator's `OrchestratorResult` (ts#64158). That type belongs to the
    // orchestrator, so this takes the task result and errors and returns
    // them; the orchestrator must, in build order:
    //   - append `errors` to `buildResult.Errors` when not empty,
    //   - write `result.builder` to the writer,
    //   - raise `buildResult.Result.Status` to `result.exit_status` if higher,
    //   - aggregate `result.statistics` into `buildResult.Statistics` when set,
    //   - count `result.build_kind` (ProjectsBuilt / TimestampUpdates),
    //   - append `result.files_to_delete` to `buildResult.FilesToDelete`.
    // PORT: a Go panic that `build_project_start` kept ends the run here
    // (see `TaskGoPanic`).
    pub fn report(&mut self) -> (TaskResult, Vec<Diagnostic>) {
        if let Some(TaskGoPanic::Panicked(payload)) = self.go_panic.take() {
            std::panic::resume_unwind(payload);
        }
        let result = self.result.take().expect("task result is set");
        (result, self.errors.clone())
    }

    // Go: build/buildtask.go:152 (*BuildTask).buildProject, up to the
    // program that `compileAndEmit` makes (`compile_and_emit_start`).
    // PORT: Go runs up to `numRoutines` tasks at the same time, and a task
    // that runs beside others makes its program before they write their
    // outputs. The orchestrator keeps that order on one thread (see
    // orchestrator.rs), so `buildProject` is split here. It returns true
    // when the task compiles: then the caller must call
    // `build_project_finish`. When it returns false the task is done
    // (downstream unblocked).
    // PORT: a `go_panic` in the task is kept for `report` (see
    // `TaskGoPanic`). Other panics are port gaps and continue.
    // Go calls `unblockDownstream` with `defer`; it is here for a task that
    // does not compile, and in `build_project_finish` for the others.
    pub fn build_project_start(&mut self, ctx: &Context, orchestrator: &Orchestrator) -> bool {
        if self
            .up_stream
            .iter()
            .any(|upstream| upstream.task.borrow().go_panic.is_some())
        {
            self.go_panic = Some(TaskGoPanic::Upstream);
            return false;
        }
        let payload = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.build_project_start_task(ctx, orchestrator)
        })) {
            Ok(compiles) => {
                if !compiles {
                    self.unblock_downstream();
                }
                return compiles;
            }
            Err(payload) => payload,
        };
        self.keep_go_panic(orchestrator, payload);
        false
    }

    /// Keeps a `go_panic` of this task's builder goroutine for `report`
    /// (see `TaskGoPanic`). Any other panic is a port gap and continues.
    fn keep_go_panic(
        &mut self,
        orchestrator: &Orchestrator,
        mut payload: Box<dyn std::any::Any + Send>,
    ) {
        let Some(panic) = payload.downcast_mut::<crate::core::GoPanic>() else {
            std::panic::resume_unwind(payload);
        };
        // Go: orchestrator.go:1055 `wg.Queue(runTask)` unless one builder
        // runs (`numRoutines`, see `Orchestrator::num_routines`). The
        // goroutine of `sync.WaitGroup.Go` panics again (see
        // `go_wait_group_task`).
        panic.repanicked |= orchestrator.num_routines() != 1;
        self.go_panic = Some(TaskGoPanic::Panicked(payload));
    }

    /// True when the run is cancelled. The task then ends with that status.
    fn ends_cancelled(&mut self, ctx: &Context) -> bool {
        let cancelled = ctx.err().is_some();
        if cancelled {
            self.result_mut().exit_status = ExitStatus::Cancelled;
        }
        cancelled
    }

    fn build_project_start_task(&mut self, ctx: &Context, orchestrator: &Orchestrator) -> bool {
        // Wait on upstream tasks to complete
        self.wait_on_upstream();
        if self.ends_cancelled(ctx) {
            return false;
        }
        if self.pending {
            // Go: the start of `getUpToDateStatus`: a status that the task has stays.
            if self.status.is_none() {
                let status = self.get_up_to_date_status(ctx, orchestrator);
                if self.ends_cancelled(ctx) {
                    return false;
                }
                self.status = Some(status);
            }
            self.report_up_to_date_status(orchestrator);
            let handled = self.handle_status_that_doesnt_require_build(ctx, orchestrator);
            if self.ends_cancelled(ctx) {
                return false;
            }
            if !handled {
                if self.compile_and_emit_start(ctx, orchestrator) {
                    return true;
                }
                // Go `compileAndEmit` returned before the program (the
                // content mapper project failed); then `updateDownstream`.
                if ctx.err().is_none() {
                    self.update_downstream(orchestrator);
                }
            } else {
                if let Some(resolved) = self.resolved.clone() {
                    for diagnostic in resolved.get_config_file_parsing_diagnostics() {
                        self.report_diagnostic(diagnostic);
                    }
                }
                if !self.errors.is_empty() {
                    self.result_mut().exit_status = ExitStatus::DiagnosticsPresentOutputsSkipped;
                }
            }
        } else if !self.errors.is_empty() {
            self.report_up_to_date_status(orchestrator);
            // Should not add the diagnostics so just reporting
            let report = self.result_mut().diagnostic_reporter.clone();
            for err in &self.errors {
                report(err);
            }
        }
        false
    }

    /// PORT: not in Go (perf). After `build_project_start` returned true:
    /// sends values that `signal` makes behind the check and emit jobs that
    /// the task's program started (`program::send_checker_barrier`), and
    /// returns how many there are. When all have dropped, those jobs are
    /// done. 0 when the program has no checker pool, so no job runs (no
    /// check and no early emit started). Each value also marks the end of
    /// the emit (`StartedTimes`): the mark drops first, so it is set when
    /// the last value of `signal` drops.
    pub fn notify_when_compiled<T: Send + 'static>(&self, signal: impl Fn() -> T) -> usize {
        let compile = self.compile.as_ref().expect("compile_and_emit_start ran");
        let _scope = crate::core::enter_program(Some(compile.program));
        match &compile.started_times {
            Some(times) => crate::program::send_checker_barrier(|| {
                (EndMark(Arc::clone(&times.emit_end)), signal())
            }),
            None => crate::program::send_checker_barrier(signal),
        }
    }

    // Go: build/buildtask.go:152 (*BuildTask).buildProject, from the emit
    // of `compileAndEmit` on (see `build_project_start`).
    // PORT: a `go_panic` here (a bad diagnostic of a `.tsbuildinfo` panics
    // when it is reported) is kept for `report` too.
    // PORT: false when the task has not finished, because its check has started
    // again (`check_again`). The caller waits for it as for the first one.
    pub fn build_project_finish(&mut self, ctx: &Context, orchestrator: &Orchestrator) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if self.check_again() {
                return false;
            }
            self.compile_and_emit_finish(ctx, orchestrator);
            if ctx.err().is_none() {
                self.update_downstream(orchestrator);
            }
            self.unblock_downstream();
            true
        }))
        .unwrap_or_else(|payload| {
            self.keep_go_panic(orchestrator, payload);
            true
        })
    }

    /// PORT: not in Go (fast mode). True when the order of the files decides in
    /// the check that `compile_and_emit_start` started. Then the check and the
    /// emit have started again, with the checkers of Go. Tests and wasm start no
    /// emit there, so `compile_and_emit_finish` does this for them.
    // PERF: the other projects go on meanwhile. When the thread of the
    // orchestrator waited here, the checks of all such projects ran one after the
    // other, and no project started. That took 3 of 9 s in the repo of Effect.
    fn check_again(&mut self) -> bool {
        let Some(compile) = &mut self.compile else {
            return false;
        };
        let Some(times) = &mut compile.started_times else {
            return false;
        };
        let _scope = crate::core::enter_program(Some(compile.program));
        let starts_again = compile.incremental_program.check_again();
        if starts_again {
            // The check time has both checks.
            let sent = times.sent;
            *times = start_early_emit(&compile.incremental_program, &compile.write_file);
            times.sent = sent;
        }
        starts_again
    }

    // Go: build/buildtask.go:199 (*BuildTask).updateDownstream
    // PORT: only watch mode has downstream tasks (`down_stream`).
    pub fn update_downstream(&mut self, orchestrator: &Orchestrator) {
        if self.is_initial_cycle || !orchestrator.watches() {
            return;
        }
        if orchestrator
            .opts
            .command
            .build_options
            .stop_build_on_errors
            .is_true()
            && self.status().is_error()
        {
            return;
        }

        let result = self.result.as_ref().expect("task result is set");
        if result.program.is_none() {
            for down_stream in &self.down_stream {
                let mut down_stream = down_stream.borrow_mut();
                down_stream.reset_status();
                down_stream.pending = true;
            }
            return;
        }

        for down_stream in &self.down_stream {
            let mut down_stream = down_stream.borrow_mut();
            if let Some(status) = &mut down_stream.status {
                // PORT: the Go `fallthrough` from UpToDate into the
                // pseudo-build case is written out.
                match status.kind {
                    UpToDateStatusType::UpToDate
                    | UpToDateStatusType::UpToDateWithUpstreamTypes
                    | UpToDateStatusType::UpToDateWithInputFileText => {
                        if result.has_changed_dts_file {
                            *status = UpToDateStatus::of_files(
                                UpToDateStatusType::InputFileNewer,
                                &self.config,
                                status.oldest_output_file_name(),
                            );
                        } else if status.kind == UpToDateStatusType::UpToDate {
                            status.kind = UpToDateStatusType::UpToDateWithUpstreamTypes;
                        }
                    }
                    UpToDateStatusType::UpstreamErrors => {
                        let ref_config =
                            resolve_config_file_name_of_project_reference(&status.input);
                        if orchestrator.to_path(&ref_config) == orchestrator.to_path(&self.config) {
                            down_stream.reset_status();
                        }
                    }
                    _ => {}
                }
            }
            down_stream.pending = true;
        }
    }

    // Go: build/buildtask.go:244 (*BuildTask).compileAndEmit, up to
    // `incremental.NewProgram` (see `build_project_start`). It returns
    // false when Go returns before the program (the content mapper project
    // failed, or the run is cancelled): then there is nothing for
    // `compile_and_emit_finish`.
    // PORT: the program is a program version of this multi-program process
    // (`program::new_program_version`), made on this thread, the loading
    // thread of every program of the build. It is current
    // (`core::enter_program`) while it is used, because the `program.rs`
    // functions read `prog()`.
    pub fn compile_and_emit_start(&mut self, ctx: &Context, orchestrator: &Orchestrator) -> bool {
        self.errors = Vec::new();
        self.held_file_versions = Vec::new();
        let command = &orchestrator.opts.command;
        if command.build_options.verbose.is_true() {
            self.report_status(
                diag::Building_project_0,
                args![orchestrator.relative_file_name(&self.config)],
            );
        }

        let sys = orchestrator.opts.sys.clone();
        let host = orchestrator.host.clone();
        let testing = orchestrator.opts.testing.clone();
        let resolved = self.resolved().clone();
        // Go: build/buildtask.go:121 (*BuildTask).reportDiagnostic. The
        // diagnostics go to `t.errors` in `compile_and_emit_finish`.
        let errors: Rc<RefCell<Vec<Diagnostic>>> = Rc::default();
        let report_diagnostic: DiagnosticReporter = {
            let errors = errors.clone();
            let report = self.result_mut().diagnostic_reporter.clone();
            Rc::new(move |err: &Diagnostic| {
                errors.borrow_mut().push(err.clone());
                report(err);
            })
        };

        // Real build
        let compile_times = Rc::new(RefCell::new(CompileTimes::default()));
        let config_time = host
            .config_times
            .borrow()
            .get(&orchestrator.to_path(&self.config))
            .copied()
            .unwrap_or_default();
        compile_times.borrow_mut().config_time = config_time;
        // PORT: perf, as `tsc -p` does: the parse of the default lib files
        // starts before the build info read and the program load. Only for
        // a program that loads while the build host caches no parse (the
        // first one of a build cycle): later programs take the lib files
        // from that cache, and the workers would parse them for nothing.
        // Not when the load gets no parse workers (`BuildHost::prefetch`). And
        // not in a watch cycle after the first build: a lib parse there is
        // freeable, which these early workers cannot make
        // (`FilesParser::parse` drops them), and a cycle with a config
        // change keeps the lib parses anyway.
        if THREADS
            && host.prefetch.get()
            && !host.has_parses()
            && crate::ast::published_paths().is_empty()
        {
            crate::execute::execute_tsc::start_lib_prefetch(
                &*sys,
                &resolved,
                testing.is_some(),
                false,
            );
        }
        let build_info_read_start = sys.now();
        let mut old_program = None;
        let (content_mapper_project, err) = self.get_content_mapper_project(orchestrator);
        if let Some(err) = err {
            self.report_diagnostic(content_mapper_project_diagnostic(&err));
            self.status = Some(UpToDateStatus::new(UpToDateStatusType::BuildErrors));
            self.result_mut().exit_status = ExitStatus::DiagnosticsPresentOutputsSkipped;
            return false;
        }
        let compiler_host = Rc::new(BuildCompilerHost {
            host: host.clone(),
            trace: get_trace_with_writer_from_sys(
                self.result_mut().builder.clone(),
                command.locale(),
                testing.clone(),
            ),
            content_mapper_project,
        });
        if !command.build_options.force.is_true() {
            // Go: `ReadBuildInfoProgram(t.resolved, o.host, compilerHost)`.
            // Its `o.host.ReadBuildInfo(t.resolved)` (build/host.go:77) is
            // this task's `loadOrStoreBuildInfo`, and the rest is
            // `build_info_program`, which reads that build info in place.
            let (build_info, _) =
                self.load_or_store_build_info(orchestrator, &resolved.get_build_info_file_name());
            old_program = build_info
                .and_then(|build_info| build_info_program(&resolved, &build_info, &*compiler_host));
        }
        compile_times.borrow_mut().build_info_read_time = elapsed(&*sys, build_info_read_start);
        let parse_start = sys.now();
        // Go: compiler.NewProgram(compiler.ProgramOptions{Config, Host})
        // PORT: in `tsc -b --watch` the new parses of files that an earlier
        // build parsed are freeable file versions (watchfree1,
        // `ast::set_watch_process`).
        let np = crate::execute::execute_tsc::new_frontend_program(ctx, compiler_host, resolved);
        if self.ends_cancelled(ctx) {
            return false;
        }
        let np = np.expect("only a cancelled run has no program");
        let program = crate::program::new_program_version(&np, None);
        program.set_run_context(ctx);
        if self.other_projects_run {
            program.shares_cores.store(true, Ordering::Relaxed);
            if !crate::program::pays_beside_others(&np) {
                crate::fast_mode::check_as_go(program);
            }
        }
        drop(np);
        compile_times.borrow_mut().parse_time = elapsed(&*sys, parse_start);
        let written_build_info: WrittenBuildInfo = Arc::default();
        let deferred_writes = (!sys.emit_writes_through_osvfs()).then(DeferredWrites::default);
        let write_file = new_task_write_file(
            written_build_info.clone(),
            deferred_writes.clone(),
            self.store_output_time_stamp(orchestrator),
            host.m_times.clone(),
            host.written.clone(),
            orchestrator.compare_paths_options.clone(),
        );
        let changes_compute_start = sys.now();
        let (incremental_program, started_times) = {
            let _scope = crate::core::enter_program(Some(program));
            // Go: orchestrator.opts.Sys.Now
            let nested_emit_now: NestedEmitNow = {
                let sys = sys.clone();
                Rc::new(move || sys.now())
            };
            let incremental_program = new_incremental_program(
                old_program.as_ref(),
                Some(nested_emit_now),
                testing.is_some(),
            );
            compile_times.borrow_mut().changes_compute_time = elapsed(&*sys, changes_compute_start);
            // PORT: Go checks and emits this project on its goroutine
            // while other tasks make their programs and emit. Here the
            // check starts on this program's checker threads now, and so
            // does the emit, behind the check, as in `tsc -p` (when the
            // rules of `Program::start_emit` allow it; else the emit runs
            // in `compile_and_emit_finish`). A task that checks nothing
            // (cached semantic diagnostics, `noCheck`, or syntactic, program
            // or global diagnostics) starts its emit there too, so it ends
            // when its emit ends, as its Go goroutine does. The emit keeps
            // its writes
            // until `compile_and_emit_finish`, which writes them first
            // (`buffer_early_emit_writes`). So the task writes when the
            // orchestrator finishes it (in the order the checks and emits
            // end, or in build order when tasks share outputs, see
            // `build_all_tasks`), and a task that runs beside others reads
            // the file system before they write. The statistics' check time
            // is the time that `start_check` spent on the affected files
            // (`Program::take_started_check_time`) plus the time to the end
            // of the check, and the emit time adds the time from there to
            // the end of the emit (`StartedTimes`).
            // PORT: testing. A test finishes the task at once, and its emit
            // starts there, as without the early start. Its waits time the
            // check and the emit.
            incremental_program.start_check();
            // PORT: wasm. One thread checks and then emits, as Go does.
            let starts_emit = THREADS && testing.is_none();
            let started_times =
                starts_emit.then(|| start_early_emit(&incremental_program, &write_file));
            (incremental_program, started_times)
        };
        self.compile = Some(PendingCompile {
            program,
            incremental_program,
            report_diagnostic,
            errors,
            compile_times,
            write_file,
            written_build_info,
            deferred_writes,
            started_times,
        });
        true
    }

    // Go: build/buildtask.go:244 (*BuildTask).compileAndEmit, from
    // `EmitAndReportStatistics` on (see `compile_and_emit_start`).
    pub fn compile_and_emit_finish(&mut self, ctx: &Context, orchestrator: &Orchestrator) {
        let PendingCompile {
            program,
            incremental_program,
            report_diagnostic,
            errors,
            compile_times,
            write_file,
            written_build_info,
            deferred_writes,
            started_times,
        } = self.compile.take().expect("compile_and_emit_start ran");
        let sys = orchestrator.opts.sys.clone();
        let resolved = self.resolved().clone();
        let writer: Writer = self.result_mut().builder.clone();
        let (mut result, statistics) = {
            let _scope = crate::core::enter_program(Some(program));
            WRITE_FILE_SYS.with(|write_file_sys| *write_file_sys.borrow_mut() = Some(sys.clone()));
            // PORT: perf. Each checker emits when its own check ends, as in
            // `tsc -p` (`Program::start_check_and_emit`), with the options of
            // the emit call in `EmitFilesAndReportErrors` (the same
            // `WriteFile`). `EmitAndReportStatistics` makes the same calls
            // as in Go and waits for that work. Outside tests the emit
            // started with the program (`compile_and_emit_start`).
            if started_times.is_none() {
                incremental_program.start_emit(EmitOptions {
                    write_file: Some(write_file.clone()),
                    ..EmitOptions::default()
                });
            }
            // Both times are final: the orchestrator finishes the task after
            // the values of `notify_when_compiled` dropped, and those of the
            // check's barrier dropped before them. No barrier value (no
            // checker pool) adds nothing.
            if let Some(times) = &started_times
                && let Some(check_end) = end_time(&times.check_end)
            {
                incremental_program
                    .add_started_check_time(check_end.saturating_duration_since(times.sent));
                if let Some(emit_end) = end_time(&times.emit_end) {
                    compile_times.borrow_mut().emit_time +=
                        emit_end.saturating_duration_since(check_end);
                }
            }
            let emit = || {
                emit_and_report_statistics(
                    ctx,
                    &EmitInput {
                        sys: &*sys,
                        program_like: &incremental_program,
                        config: Some(&resolved),
                        report_diagnostic,
                        report_error_summary: quiet_diagnostics_reporter(),
                        writer,
                        write_file: Some(write_file),
                        compile_times,
                        testing: orchestrator.opts.testing.clone(),
                        testing_m_times_cache: Some(&*orchestrator.host.m_times),
                    },
                )
            };
            // PORT: when only this thread reaches the file system
            // (`DeferredWrites`), the emit keeps its writes, early or not,
            // and this thread makes them (`flush_writes_on_this_thread`), so
            // a failed write is in its file's result, as in Go.
            let emitted = if deferred_writes.is_some() {
                flush_writes_on_this_thread(sys.client_writes(), emit)
            } else {
                emit()
            };
            if let Some(deferred_writes) = &deferred_writes {
                write_deferred(deferred_writes, &*sys.fs());
            }
            WRITE_FILE_SYS.with(|write_file_sys| *write_file_sys.borrow_mut() = None);
            if ctx.err().is_some() {
                incremental_program.end_started_work();
            }
            emitted
        };
        assert!(
            incremental_program.start_check_used(),
            "{}: the emit did not use the check that started with the program",
            self.config
        );
        let has_changed_dts_file = incremental_program.has_changed_dts_file();
        // Go appends to `t.errors` while `EmitAndReportStatistics` reports.
        self.errors.extend(errors.take());
        self.held_file_versions = crate::ast::diagnostic_file_versions(&self.errors);
        {
            let task_result = self.result_mut();
            task_result.has_changed_dts_file = has_changed_dts_file;
            task_result.program = Some(incremental_program);
        }
        // PORT: see `DeferredWrites`. Go's emitter reports a failed write as
        // TS5033; here a write that waited fails after the emit. The emit
        // makes its writes on this thread, so none is known to wait.
        let failed = deferred_writes.map_or_else(Vec::new, |deferred| {
            std::mem::take(
                &mut deferred
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .failed,
            )
        });
        for (file_name, err) in failed {
            self.report_diagnostic(new_compiler_diagnostic(
                diag::Could_not_write_file_0_Colon_1,
                args![file_name, err],
            ));
            if result.status == ExitStatus::Success {
                result.status = ExitStatus::DiagnosticsPresentOutputsGenerated;
            }
        }
        // Go: build/buildtask.go:1044 (*BuildTask).writeFile, the build info
        // part (`onBuildInfoEmit`), with the time of the write.
        // PORT: it runs when the emit is done (see `new_task_write_file`).
        // The build info is the last file that the emit writes, so
        // `HasChangedDtsFile()` has its final value in Go too.
        let written = written_build_info
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((build_info_file_name, build_info, m_time)) = written {
            self.on_build_info_emit(
                orchestrator,
                &build_info_file_name,
                build_info,
                has_changed_dts_file,
                m_time,
            );
        }

        self.result_mut().exit_status = result.status;
        self.result_mut().statistics = statistics;
        if ctx.err().is_some() {
            return;
        }
        // Go: build/buildtask.go:306 `t.packageJsons = t.result.program.PackageJsonLookupPaths()`.
        // It reads `prog()`, so the task's program is current.
        if orchestrator.watches() {
            let _scope = crate::core::enter_program(Some(program));
            self.package_jsons = self
                .result
                .as_ref()
                .and_then(|result| result.program.as_ref())
                .expect("compile_and_emit_finish set the program")
                .package_json_lookup_paths();
        }
        let emitted_files = &result.emit_result.emitted_files;
        if (!resolved.compiler_options().no_emit_on_error.is_true()
            || result.diagnostics.is_empty())
            && (!emitted_files.is_empty()
                || self.status().kind != UpToDateStatusType::OutOfDateBuildInfoWithErrors)
        {
            // Update time stamps for rest of the outputs
            self.update_time_stamps(
                ctx,
                orchestrator,
                emitted_files,
                diag::Updating_unchanged_output_timestamps_of_project_0,
            );
        }
        if self.ends_cancelled(ctx) {
            return;
        }
        self.result_mut().build_kind = BuildKind::Program;
        if result.status == ExitStatus::DiagnosticsPresentOutputsSkipped
            || result.status == ExitStatus::DiagnosticsPresentOutputsGenerated
        {
            self.status = Some(UpToDateStatus::new(UpToDateStatusType::BuildErrors));
        } else {
            let oldest_output_file_name = match emitted_files.first() {
                Some(first) => first.clone(),
                None => resolved.get_output_file_names().next().unwrap_or_default(),
            };
            self.status = Some(UpToDateStatus::of_file(
                UpToDateStatusType::UpToDate,
                &oldest_output_file_name,
            ));
        }
    }

    // Go: build/buildtask.go:330 (*BuildTask).handleStatusThatDoesntRequireBuild
    pub fn handle_status_that_doesnt_require_build(
        &mut self,
        ctx: &Context,
        orchestrator: &Orchestrator,
    ) -> bool {
        if ctx.err().is_some() {
            return true;
        }
        let build_options = &orchestrator.opts.command.build_options;
        let dry = build_options.dry.is_true();
        let config = args![self.config.clone()];
        let status = self.status();
        let pseudo_build = status.is_pseudo_build();
        match status.kind {
            UpToDateStatusType::UpToDate => {
                if dry {
                    self.report_status(diag::Project_0_is_up_to_date, config);
                }
                return true;
            }
            UpToDateStatusType::UpstreamErrors => {
                if build_options.verbose.is_true() {
                    let message = if status.ref_has_upstream_errors {
                        diag::Skipping_build_of_project_0_because_its_dependency_1_was_not_built
                    } else {
                        diag::Skipping_build_of_project_0_because_its_dependency_1_has_errors
                    };
                    let args = args![
                        orchestrator.relative_file_name(&self.config),
                        orchestrator.relative_file_name(&status.input)
                    ];
                    self.report_status(message, args);
                }
                return true;
            }
            UpToDateStatusType::Solution => return true,
            UpToDateStatusType::ConfigFileNotFound => {
                self.report_diagnostic(new_compiler_diagnostic(diag::File_0_not_found, config));
                return true;
            }
            _ => {}
        }

        if dry {
            self.report_status(
                if pseudo_build {
                    diag::A_non_dry_build_would_update_timestamps_for_output_of_project_0
                } else {
                    diag::A_non_dry_build_would_build_project_0
                },
                config,
            );
            self.status = Some(UpToDateStatus::new(UpToDateStatusType::UpToDate));
            return true;
        }

        // update timestamps
        if pseudo_build {
            self.update_time_stamps(
                ctx,
                orchestrator,
                &[],
                diag::Updating_output_timestamps_of_project_0,
            );
            if ctx.err().is_some() {
                return true;
            }
            self.status.as_mut().expect("status is set").kind = UpToDateStatusType::UpToDate;
            self.result_mut().build_kind = BuildKind::Pseudo;
        }
        pseudo_build
    }

    // Go: build/buildtask.go:387 (*BuildTask).getUpToDateStatus
    // PORT: the caller keeps the status of a task that has one. When ctx is
    // cancelled Go returns nil, and here the status means nothing: the caller
    // must check before it keeps it.
    fn get_up_to_date_status(
        &mut self,
        ctx: &Context,
        orchestrator: &Orchestrator,
    ) -> UpToDateStatus {
        let cancelled = || {
            let err = ctx.err();
            err.map(|_| UpToDateStatus::new(UpToDateStatusType::ForceBuild))
        };
        // Config file not found
        let Some(resolved) = self.resolved.clone() else {
            return UpToDateStatus::new(UpToDateStatusType::ConfigFileNotFound);
        };

        // Solution - nothing to build
        if resolved.file_names().is_empty() && resolved.has_project_references() {
            return UpToDateStatus::new(UpToDateStatusType::Solution);
        }

        let build_options = &orchestrator.opts.command.build_options;
        let reference = |upstream: &UpstreamTask| {
            resolved.project_references()[upstream.ref_index]
                .path
                .as_str()
        };
        for upstream in &self.up_stream {
            let upstream_task = upstream.task.borrow();
            let upstream_status = upstream_task.status();
            if build_options.stop_build_on_errors.is_true() && upstream_status.is_error() {
                // Upstream project has errors, so we cannot build this project
                return UpToDateStatus {
                    ref_has_upstream_errors: upstream_status.kind
                        == UpToDateStatusType::UpstreamErrors,
                    ..UpToDateStatus::with_data(
                        UpToDateStatusType::UpstreamErrors,
                        StatusData::UpstreamErrors,
                        reference(upstream),
                        "",
                    )
                };
            }
        }

        if build_options.force.is_true() {
            return UpToDateStatus::new(UpToDateStatusType::ForceBuild);
        }

        // Check the build info
        let build_info_path = resolved.get_build_info_file_name();
        let of_build_info =
            |kind: UpToDateStatusType| UpToDateStatus::of_file(kind, &build_info_path);
        let (build_info, build_info_time) =
            self.load_or_store_build_info(orchestrator, &build_info_path);
        if let Some(status) = cancelled() {
            return status;
        }
        let Some(build_info) = build_info else {
            return of_build_info(UpToDateStatusType::OutputMissing);
        };

        // build info version
        if !build_info.is_valid_version(
            crate::effect::rulerunner::enabled_options(resolved.compiler_options()).is_some(),
        ) {
            return UpToDateStatus::of_file(
                UpToDateStatusType::TsVersionOutputOfDate,
                &build_info.version,
            );
        }

        // If a configured content mapper's identity has changed, files it produced may be stale.
        // (tsgo#4712)
        let (content_mapper_project, err) = self.get_content_mapper_project(orchestrator);
        let identities = content_mapper_identities(content_mapper_project.as_deref());
        if let Some(status) = cancelled() {
            return status;
        }
        let identities_match = match identities {
            Ok(identities) => {
                err.is_none() && build_info.content_mapper_identities_match(identities.as_deref())
            }
            Err(identity_err) => {
                self.content_mapper_project_err = Some(identity_err);
                false
            }
        };
        if !identities_match {
            return of_build_info(UpToDateStatusType::OutOfDateOptions);
        }

        let options = resolved.compiler_options();
        let no_check = options.no_check.is_true();
        let build_info_directory = get_directory_path(&get_normalized_absolute_path(
            &build_info_path,
            &orchestrator.compare_paths_options.current_directory,
        ));
        let incremental = options.is_incremental();
        let out_of_date = if build_info.errors || // Errors that need to be reported irrespective of "--noCheck"
            (!no_check && (build_info.semantic_errors || build_info.check_pending))
        {
            // Report errors if build info indicates errors
            Some(UpToDateStatusType::OutOfDateBuildInfoWithErrors)
        } else if !incremental {
            None
        } else if !build_info.is_incremental() {
            // Program options out of date
            Some(UpToDateStatusType::OutOfDateOptions)
        } else if (options.get_emit_declarations()
            && build_info.emit_diagnostics_per_file.is_some()) || // Always reported errors
            (!no_check && // Semantic errors if not --noCheck
                (build_info.change_file_set.is_some()
                    || build_info.semantic_diagnostics_per_file.is_some()))
        {
            // Errors need to be reported if build info has errors
            // PORT: Go `!= nil` on these slices is `is_some()`. Go json
            // leaves them nil when the key is absent (`omitzero`).
            Some(UpToDateStatusType::OutOfDateBuildInfoWithErrors)
        } else if !options.no_emit.is_true()
            && (build_info.change_file_set.is_some()
                || build_info.affected_files_pending_emit.is_some())
        {
            // Pending emit files
            Some(UpToDateStatusType::OutOfDateBuildInfoWithPendingEmit)
        } else if build_info.is_emit_pending(&resolved, &build_info_directory) {
            // Some of the emit files like source map or dts etc are not yet done
            Some(UpToDateStatusType::OutOfDateOptions)
        } else {
            None
        };
        if let Some(kind) = out_of_date {
            return of_build_info(kind);
        }

        // PORT: perf. The parts that a prefetch thread computed, when they
        // are for this directory and these file lists, else they are
        // computed here. Those of a thread free on a thread when the check
        // returns (`DropInBackground`).
        let prefetched = DropInBackground(
            self.build_info_entry
                .as_mut()
                .and_then(|entry| entry.status_prefetch.take())
                .filter(|parts| {
                    parts.build_info_directory == build_info_directory
                        && parts.input_paths.len() == resolved.file_names().len()
                        && parts.file_names.len()
                            == build_info.file_names.as_ref().map_or(0, Vec::len)
                }),
        );
        let made_here;
        let parts: &StatusPrefetch = match &*prefetched {
            Some(parts) => parts,
            None => {
                made_here = StatusPrefetch::new(
                    &build_info,
                    &build_info_path,
                    resolved.file_names(),
                    &orchestrator.compare_paths_options,
                );
                &made_here
            }
        };
        let m_time_of =
            |file: &str, path: &Path, m_times: &[Option<Option<SystemTime>>], index: usize| {
                let prefetched = m_times.get(index).copied().flatten();
                orchestrator.host.get_m_time_of_path(file, path, prefetched)
            };
        // The file with the text that the build info has the `version` of
        let has_version = |file: &str, version: &str| {
            let (text, ok) = CompilerHost::fs(&*orchestrator.host).read_file(file);
            ok && version == compute_hash(&text, orchestrator.opts.testing.is_some())
        };

        // PORT: not in Go (`inputs_read_from`). Go compares only with the
        // outputs, so it does not see a file that was saved during the
        // build that wrote them.
        let read_from = self.inputs_read_from;
        let saved_during_build =
            |input_time: Option<SystemTime>| read_from.is_some() && input_time > read_from;

        let mut input_text_unchanged = false;
        let mut newest_input: (&str, Option<SystemTime>) = ("", None);
        let reader = &parts.root_info_reader;
        for (index, input_file) in resolved.file_names().iter().enumerate() {
            if let Some(status) = cancelled() {
                return status;
            }
            let input_path = &parts.input_paths[index];
            let input_time = m_time_of(input_file, input_path, &parts.input_m_times, index);
            if let Some(status) = cancelled() {
                return status;
            }
            if input_time.is_none() {
                return UpToDateStatus::of_file(UpToDateStatusType::InputFileMissing, input_file);
            }
            if input_time > build_info_time || saved_during_build(input_time) {
                let mut same_text = false;
                if build_info.is_incremental() {
                    let (file_id, resolved_input_path) =
                        reader.get_build_info_file_info(input_path);
                    same_text = build_info.file_info(file_id).is_some_and(|file_info| {
                        let version = file_info.get_file_info().version();
                        !version.is_empty() && has_version(resolved_input_path.as_str(), version)
                    });
                }
                if !same_text {
                    return UpToDateStatus::of_files(
                        UpToDateStatusType::InputFileNewer,
                        input_file,
                        &build_info_path,
                    );
                }
                input_text_unchanged |= input_time > build_info_time;
            }
            if input_time > newest_input.1 {
                newest_input = (input_file, input_time);
            }
        }

        for root in reader.roots() {
            if !parts.input_path_set.contains(root) {
                // File was root file when project was built but its not any more
                // ts#64159: the message names the root as the build info
                // spells it, not its path key (buildtask.go:470).
                return UpToDateStatus::of_files(
                    UpToDateStatusType::OutOfDateRoots,
                    reader.root_file_name(root),
                    &build_info_path,
                );
            }
        }

        if build_info.is_incremental() {
            let file_names = build_info.file_names.as_deref().unwrap_or_default();
            for (index, file_info) in build_info.file_infos.iter().flatten().enumerate() {
                if let Some(status) = cancelled() {
                    return status;
                }
                // Lib files bundled with the compiler can change only with the version of the compiler,
                // which is already verified with buildInfo.Version
                let file_name = go_index(file_names, index as i64);
                if is_build_info_file_name_default_library(file_name) {
                    continue;
                }
                let (input_file, input_path) = &parts.file_names[index];
                // Root files are already checked
                if parts.input_path_set.contains(input_path)
                    || parts.resolved_roots.contains(input_path)
                {
                    continue;
                }
                // ts#63936: a supplemental file that exists is an input like any other.
                if is_content_mapper_virtual_file_path(input_path, reader)
                    && !CompilerHost::fs(&*orchestrator.host).file_exists(input_file)
                {
                    continue;
                }
                let input_time = m_time_of(input_file, input_path, &parts.file_m_times, index);
                if let Some(status) = cancelled() {
                    return status;
                }
                if input_time.is_none() {
                    // Input file that was part of the program is missing (eg: dependency was removed)
                    return UpToDateStatus::of_file(
                        UpToDateStatusType::InputFileMissing,
                        input_file,
                    );
                }
                if input_time > build_info_time || saved_during_build(input_time) {
                    let version = file_info.get_file_info().version();
                    if version.is_empty() || !has_version(input_file, version) {
                        return UpToDateStatus::of_files(
                            UpToDateStatusType::InputFileNewer,
                            input_file,
                            &build_info_path,
                        );
                    }
                    input_text_unchanged |= input_time > build_info_time;
                }
            }
        }

        let mut oldest_output = FileAndTime {
            file: build_info_path.clone(),
            time: build_info_time,
        };
        if !incremental {
            // Check output file stamps
            for output_file in resolved.get_output_file_names() {
                if let Some(status) = cancelled() {
                    return status;
                }
                let output_time = orchestrator.host.get_m_time(&output_file);
                if output_time.is_none() {
                    // Output file missing
                    return UpToDateStatus::of_file(
                        UpToDateStatusType::OutputMissing,
                        &output_file,
                    );
                }

                if output_time < newest_input.1 {
                    // Output file is older than input file
                    return UpToDateStatus::of_files(
                        UpToDateStatusType::InputFileNewer,
                        newest_input.0,
                        &output_file,
                    );
                }

                if output_time < oldest_output.time {
                    oldest_output = FileAndTime {
                        file: output_file,
                        time: output_time,
                    };
                }
            }
        }
        let newer_than_output = |input: &str| {
            UpToDateStatus::of_files(
                UpToDateStatusType::InputFileNewer,
                input,
                &oldest_output.file,
            )
        };

        let mut ref_dts_unchanged = false;
        for upstream in &self.up_stream {
            if let Some(status) = cancelled() {
                return status;
            }
            {
                let upstream_task = upstream.task.borrow();
                let status = upstream_task.status();
                if status.kind == UpToDateStatusType::Solution {
                    // Not dependent on the status or this upstream project
                    // (eg: expected cycle was detected and hence skipped, or is solution)
                    continue;
                }

                // If the upstream project's newest file is older than our oldest output,
                // we can't be out of date because of it
                // inputTime will not be present if we just built this project or updated timestamps
                // - in that case we do want to either build or update timestamps
                if status.data == StatusData::InputOutputFileAndTime
                    && status.input_time.is_some()
                    && status.input_time < oldest_output.time
                {
                    continue;
                }
            }

            // Check if tsbuildinfo path is shared, then we need to rebuild
            if !self.has_conflicting_build_info(&upstream.task.borrow()) {
                // If the upstream project has only change .d.ts files, and we've built
                // *after* those files, then we're "pseudo up to date" and eligible for a fast rebuild
                let newest_dts_change_time = upstream
                    .task
                    .borrow_mut()
                    .get_latest_changed_dts_m_time(orchestrator);
                if newest_dts_change_time.is_some() && newest_dts_change_time < oldest_output.time {
                    ref_dts_unchanged = true;
                    continue;
                }
            }

            // We have an output older than an upstream output - we are out of date
            return newer_than_output(reference(upstream));
        }

        // Go: `checkInputFileTime`. Output file is older than input file
        let is_newer = |input: &str| {
            let input_time = orchestrator.host.get_m_time(input);
            input_time > oldest_output.time || saved_during_build(input_time)
        };
        if is_newer(&self.config) {
            return newer_than_output(&self.config);
        }

        for extended_config in resolved.extended_source_files() {
            if let Some(status) = cancelled() {
                return status;
            }
            if is_newer(extended_config) {
                return newer_than_output(extended_config);
            }
        }

        for package_json in &parts.package_jsons {
            if let Some(status) = cancelled() {
                return status;
            }
            if orchestrator.host.get_m_time(package_json).is_none() {
                return UpToDateStatus::of_file(UpToDateStatusType::InputFileMissing, package_json);
            }
            if is_newer(package_json) {
                return newer_than_output(package_json);
            }
        }
        for package_json in &parts.missing_package_jsons {
            if let Some(status) = cancelled() {
                return status;
            }
            if orchestrator.host.get_m_time(package_json).is_some() {
                return newer_than_output(package_json);
            }
        }
        if let Some(status) = cancelled() {
            return status;
        }
        if orchestrator.watches() {
            self.package_jsons = [&*parts.package_jsons, &*parts.missing_package_jsons].concat();
        }
        UpToDateStatus {
            input_time: newest_input.1,
            ..UpToDateStatus::with_data(
                if ref_dts_unchanged {
                    UpToDateStatusType::UpToDateWithUpstreamTypes
                } else if input_text_unchanged {
                    UpToDateStatusType::UpToDateWithInputFileText
                } else {
                    UpToDateStatusType::UpToDate
                },
                StatusData::InputOutputFileAndTime,
                newest_input.0,
                &oldest_output.file,
            )
        }
    }

    // Go: build/buildtask.go:746 (*BuildTask).reportUpToDateStatus
    pub fn report_up_to_date_status(&mut self, orchestrator: &Orchestrator) {
        if !orchestrator.opts.command.build_options.verbose.is_true() {
            return;
        }
        let status = self.status();
        let (input, output) = (&status.input, &status.output);
        // The message, and the files that its text names after the project.
        let (message, files): (&'static Message, &[&String]) = match status.kind {
            UpToDateStatusType::ConfigFileNotFound => (
                diag::Project_0_is_out_of_date_because_config_file_does_not_exist,
                &[],
            ),
            UpToDateStatusType::UpstreamErrors => (
                if status.ref_has_upstream_errors {
                    diag::Project_0_can_t_be_built_because_its_dependency_1_was_not_built
                } else {
                    diag::Project_0_can_t_be_built_because_its_dependency_1_has_errors
                },
                &[input],
            ),
            UpToDateStatusType::BuildErrors => {
                (diag::Project_0_is_out_of_date_because_it_has_errors, &[])
            }
            UpToDateStatusType::UpToDate => {
                // This is to ensure skipping verbose log for projects that were built,
                // and then some other package changed but this package doesnt need update
                if status.data != StatusData::InputOutputFileAndTime {
                    return;
                }
                (
                    diag::Project_0_is_up_to_date_because_newest_input_1_is_older_than_output_2,
                    &[input, output],
                )
            }
            UpToDateStatusType::UpToDateWithUpstreamTypes => (
                diag::Project_0_is_up_to_date_with_d_ts_files_from_its_dependencies,
                &[],
            ),
            UpToDateStatusType::UpToDateWithInputFileText => (
                diag::Project_0_is_up_to_date_but_needs_to_update_timestamps_of_output_files_that_are_older_than_input_files,
                &[],
            ),
            UpToDateStatusType::InputFileMissing => (
                diag::Project_0_is_out_of_date_because_input_1_does_not_exist,
                &[output],
            ),
            UpToDateStatusType::OutputMissing => (
                diag::Project_0_is_out_of_date_because_output_file_1_does_not_exist,
                &[output],
            ),
            UpToDateStatusType::InputFileNewer => (
                diag::Project_0_is_out_of_date_because_output_1_is_older_than_input_2,
                &[output, input],
            ),
            UpToDateStatusType::OutOfDateBuildInfoWithPendingEmit => (
                diag::Project_0_is_out_of_date_because_buildinfo_file_1_indicates_that_some_of_the_changes_were_not_emitted,
                &[output],
            ),
            UpToDateStatusType::OutOfDateBuildInfoWithErrors => (
                diag::Project_0_is_out_of_date_because_buildinfo_file_1_indicates_that_program_needs_to_report_errors,
                &[output],
            ),
            UpToDateStatusType::OutOfDateOptions => (
                diag::Project_0_is_out_of_date_because_buildinfo_file_1_indicates_there_is_change_in_compilerOptions,
                &[output],
            ),
            UpToDateStatusType::OutOfDateRoots => (
                diag::Project_0_is_out_of_date_because_buildinfo_file_1_indicates_that_file_2_was_root_file_of_compilation_but_not_any_more,
                &[output, input],
            ),
            UpToDateStatusType::TsVersionOutputOfDate => (
                diag::Project_0_is_out_of_date_because_output_for_it_was_generated_with_version_1_that_differs_with_current_version_2,
                &[],
            ),
            UpToDateStatusType::ForceBuild => (diag::Project_0_is_being_forcibly_rebuilt, &[]),
            UpToDateStatusType::Solution => {
                // Does not need to report status
                return;
            }
        };
        let mut args = args![orchestrator.relative_file_name(&self.config)];
        args.extend(
            files
                .iter()
                .map(|file| orchestrator.relative_file_name(file)),
        );
        if status.kind == UpToDateStatusType::TsVersionOutputOfDate {
            // ts#64159: the build info version as it is (buildtask.go:737).
            args.push(output.clone());
            args.push(
                build_info_version(self.resolved.as_ref().is_some_and(|r| {
                    crate::effect::rulerunner::enabled_options(r.compiler_options()).is_some()
                }))
                .to_string(),
            );
        }
        self.report_status(message, args);
    }

    // Go: build/buildtask.go:862 (*BuildTask).updateTimeStamps
    pub fn update_time_stamps(
        &mut self,
        ctx: &Context,
        orchestrator: &Orchestrator,
        emitted_files: &[String],
        verbose_message: &'static Message,
    ) {
        if ctx.err().is_some() {
            return;
        }
        let emitted: FxHashSet<&str> = emitted_files.iter().map(String::as_str).collect();
        let mut verbose = orchestrator.opts.command.build_options.verbose.is_true();
        let resolved = self.resolved().clone();
        let build_info_name = resolved.get_build_info_file_name();
        let now = orchestrator.opts.sys.now();
        self.inputs_read_from = orchestrator.cycle_start;
        // Go: `updateTimeStamp`
        let mut update_time_stamp = |file: &str| {
            if ctx.err().is_some() || emitted.contains(file) {
                return;
            }
            if verbose {
                verbose = false;
                let config = orchestrator.relative_file_name(&self.config);
                self.report_status(verbose_message, args![config]);
            }
            if ctx.err().is_some() {
                return;
            }
            if orchestrator.host.set_m_time(file, Some(now)).is_ok() {
                if file == build_info_name {
                    if let Some(entry) = &mut self.build_info_entry {
                        entry.m_time = Some(now);
                    }
                } else if self.store_output_time_stamp(orchestrator) {
                    orchestrator.host.store_m_time(file, Some(now));
                }
            }
        };

        // Go: `canUpdateJsDtsOutputTimestamps`
        if can_update_js_dts_output_timestamps(resolved.compiler_options()) {
            for output_file in resolved.get_output_file_names() {
                if ctx.err().is_some() {
                    return;
                }
                update_time_stamp(&output_file);
            }
        }
        update_time_stamp(&build_info_name);
    }

    // Go: build/buildtask.go:906 (*BuildTask).cleanProject
    pub fn clean_project(&mut self, ctx: &Context, orchestrator: &Orchestrator) {
        if self.ends_cancelled(ctx) {
            return;
        }
        let Some(resolved) = self.resolved.clone() else {
            self.report_diagnostic(new_compiler_diagnostic(
                diag::File_0_not_found,
                args![self.config.clone()],
            ));
            self.result_mut().exit_status = ExitStatus::DiagnosticsPresentOutputsSkipped;
            return;
        };

        let inputs: FxHashSet<Path> = resolved
            .file_names()
            .iter()
            .map(|file_name| orchestrator.to_path(file_name))
            .collect();
        for output_file in resolved.get_output_file_names() {
            if ctx.err().is_some() {
                break;
            }
            self.clean_project_output(ctx, orchestrator, output_file, &inputs);
        }
        self.clean_project_output(
            ctx,
            orchestrator,
            resolved.get_build_info_file_name(),
            &inputs,
        );
        self.ends_cancelled(ctx);
    }

    // Go: build/buildtask.go:932 (*BuildTask).cleanProjectOutput
    fn clean_project_output(
        &mut self,
        ctx: &Context,
        orchestrator: &Orchestrator,
        output_file: String,
        inputs: &FxHashSet<Path>,
    ) {
        // If output name is same as input file name, do not delete and ignore the error
        if ctx.err().is_some() || inputs.contains(&orchestrator.to_path(&output_file)) {
            return;
        }
        let fs = CompilerHost::fs(&*orchestrator.host);
        if fs.file_exists(&output_file) && ctx.err().is_none() {
            if orchestrator.opts.command.build_options.dry.is_true() {
                self.result_mut().files_to_delete.push(output_file);
            } else if fs.remove(&output_file).is_err() {
                self.report_diagnostic(new_compiler_diagnostic(
                    diag::Failed_to_delete_file_0,
                    args![output_file],
                ));
            }
        }
    }

    // Go: build/buildtask.go:956 (*BuildTask).updateWatch
    // PORT: in orchestrator_watch.rs.

    /// PORT: not in Go (perf). Drops what a prefetch thread made for the
    /// check of this task (`BuildInfoEntry::status_prefetch`) when the check
    /// did not take it: it returned before (a content mapper error, errors
    /// in the build info), or only the compile read the build info. The
    /// entry can outlive the build (watch reuses it when the compile writes
    /// no build info), and the mtimes in it are of this build: the check of
    /// a later build reads the file system, as Go's does
    /// (build/host.go:98 loadOrStoreMTime, with the new mtime cache of
    /// build/orchestrator.go:580 updateWatch). The orchestrator calls this
    /// for each task at the end of a build.
    pub fn drop_status_prefetch(&mut self) {
        if let Some(prefetch) = self
            .build_info_entry
            .as_mut()
            .and_then(|entry| entry.status_prefetch.take())
        {
            drop_in_background(prefetch);
        }
    }

    // Go: build/buildtask.go:966 (*BuildTask).resetStatus
    pub fn reset_status(&mut self) {
        self.status = None;
        self.pending = true;
        self.errors = Vec::new();
        // PORT: Go's GC frees a file that only `t.errors` held. The versions
        // that `errors` held go with them, also when the task is not built
        // again in this cycle (a dependency with errors).
        self.held_file_versions = Vec::new();
    }

    // Go: build/buildtask.go:972 (*BuildTask).resetConfig
    // PORT: in orchestrator_watch.rs.

    // Go: build/buildtask.go:977 (*BuildTask).loadOrStoreBuildInfo
    pub fn load_or_store_build_info(
        &mut self,
        orchestrator: &Orchestrator,
        build_info_file_name: &str,
    ) -> (Option<Arc<BuildInfo>>, Option<SystemTime>) {
        let mut entry = BuildInfoEntry::new(orchestrator, build_info_file_name);
        if let Some(existing) = &self.build_info_entry
            && existing.path == entry.path
        {
            return (existing.build_info.clone(), existing.m_time);
        }
        (entry.build_info, entry.status_prefetch) =
            orchestrator.read_build_info_file(self.resolved());
        if entry.build_info.is_some() {
            entry.m_time = orchestrator.host.get_m_time(build_info_file_name);
        }
        let build_info = (entry.build_info.clone(), entry.m_time);
        self.build_info_entry = Some(entry);
        build_info
    }

    // Go: build/buildtask.go:997 (*BuildTask).onBuildInfoEmit
    // PORT: Go takes `mTime := orchestrator.opts.Sys.Now()` here, in the
    // `writeFile` call of the build info, before the test `OnEmittedFiles`
    // stamps the emitted files. `new_task_write_file` takes the time at
    // that write, and the caller passes it as `m_time`.
    pub fn on_build_info_emit(
        &mut self,
        orchestrator: &Orchestrator,
        build_info_file_name: &str,
        build_info: Arc<BuildInfo>,
        has_changed_dts_file: bool,
        m_time: SystemTime,
    ) {
        let mut entry = BuildInfoEntry::new(orchestrator, build_info_file_name);
        entry.build_info = Some(build_info);
        entry.m_time = Some(m_time);
        entry.dts_time = if has_changed_dts_file {
            Some(Some(m_time))
        } else {
            self.build_info_entry
                .as_ref()
                .and_then(|entry| entry.dts_time)
        };
        self.build_info_entry = Some(entry);
        self.inputs_read_from = orchestrator.cycle_start;
    }

    // Go: build/buildtask.go:1016 (*BuildTask).hasConflictingBuildInfo
    pub fn has_conflicting_build_info(&self, upstream: &BuildTask) -> bool {
        if let (Some(entry), Some(upstream_entry)) =
            (&self.build_info_entry, &upstream.build_info_entry)
        {
            return entry.path == upstream_entry.path;
        }
        false
    }

    // Go: build/buildtask.go:1023 (*BuildTask).getLatestChangedDtsMTime
    pub fn get_latest_changed_dts_m_time(
        &mut self,
        orchestrator: &Orchestrator,
    ) -> Option<SystemTime> {
        // Go reads `t.buildInfoEntry.dtsTime` and panics on a nil entry (an
        // upstream task whose config file is gone or cannot be read, so its
        // check never loaded a build info).
        let Some(entry) = self.build_info_entry.as_mut() else {
            // Go loads `buildInfoEntry.dtsTime` (offset 0x40): addr=0x40 (buildtask.go:895).
            crate::core::go_nil_dereference_at(0x40)
        };
        if let Some(dts_time) = entry.dts_time {
            return dts_time;
        }
        // Go reads `t.buildInfoEntry.buildInfo.LatestChangedDtsFile` and
        // panics on a nil build info (an upstream build info that cannot be
        // read).
        let Some(build_info) = entry.build_info.as_ref() else {
            // Go loads `buildInfo.LatestChangedDtsFile` (offset 0x140): addr=0x140
            // (buildtask.go:900).
            crate::core::go_nil_dereference_at(0x140)
        };
        // ts#64159: `incremental.ResolveBuildInfoFileName` against the build
        // info file's directory, not its path key's (buildtask.go:898-904).
        // An empty name (no .d.ts emitted yet) is a default library name: it
        // gives the default library directory, whose bundled `Stat` has the
        // zero mtime.
        let dts_time = orchestrator
            .host
            .get_m_time(&orchestrator.resolve_build_info_file_name(
                &build_info.latest_changed_dts_file,
                &get_directory_path(&entry.file_name),
            ));
        entry.dts_time = Some(dts_time);
        dts_time
    }

    // Go: build/buildtask.go:1040 (*BuildTask).storeOutputTimeStamp
    pub fn store_output_time_stamp(&self, orchestrator: &Orchestrator) -> bool {
        orchestrator.watches() && !self.resolved().compiler_options().is_incremental()
    }

    // Go: build/buildtask.go:1044 (*BuildTask).writeFile
    // PORT: see `new_task_write_file`.
}

// Go: build/buildtask.go:858 (*BuildTask).canUpdateJsDtsOutputTimestamps
pub fn can_update_js_dts_output_timestamps(options: &CompilerOptions) -> bool {
    !options.no_emit.is_true() && !options.is_incremental()
}

// Go: build/buildtask.go:725 isContentMapperVirtualFilePath (ts#64898)
/// Whether `input_path` names a file that a content mapper makes for a root of
/// the build info: `<root>.<number><extension>`.
// PORT: Go `strconv.Atoi(index) == nil` is `index.parse::<i64>().is_ok()`:
// both take an optional sign and decimal digits, and fail on an empty text and
// on overflow of a 64-bit int. It comes before the look for the root here, so
// only a path with a number makes a `Path`.
fn is_content_mapper_virtual_file_path(input_path: &Path, roots: &BuildInfoRootInfoReader) -> bool {
    let input_path = input_path.as_str();
    let extension = try_get_extension_from_path(input_path);
    if !contentmapper::is_supported_virtual_extension(extension) {
        return false;
    }
    let path_without_extension = remove_extension(input_path, extension);
    path_without_extension
        .rsplit_once('.')
        .is_some_and(|(root, index)| index.parse::<i64>().is_ok() && roots.has_root(&root.into()))
}

/// The build info that the emit wrote: its file name, Go
/// `WriteFileData.BuildInfo`, and the Go `Sys.Now()` of `onBuildInfoEmit`,
/// taken at the write.
type WrittenBuildInfo = Arc<Mutex<Option<(String, Arc<BuildInfo>, SystemTime)>>>;

// Go: build/buildtask.go:1044 (*BuildTask).writeFile
// PORT: emit writes the source outputs on the checker threads, so the
// callback is `Send` and cannot hold the task, the `Rc` system or the `Rc`
// file system. Go writes through `orchestrator.host.FS()` (cachedvfs over
// bundled over osvfs); both wrappers pass a write of a real path to osvfs
// (cachedvfs.go:145 WriteFile), so this writes with the osvfs of the
// calling thread. The build info branch keeps what `onBuildInfoEmit` needs
// in `written`, and `compile_and_emit_finish` calls it after the emit. The
// watch-only `storeMTime` branch stores into the build host `m_times` at
// once (Go `SyncMap`), before the test `OnEmittedFiles` reads it.
// With `deferred` (`System::emit_writes_through_osvfs` is false) it writes
// through the system file system instead (see `DeferredWrites`). Each
// written path goes into `written_paths`, the build host's `written` (not
// in Go).
fn new_task_write_file(
    written: WrittenBuildInfo,
    deferred: Option<DeferredWrites>,
    store_output_time_stamp: bool,
    m_times: Arc<Mutex<FxHashMap<Path, Option<SystemTime>>>>,
    written_paths: Arc<WrittenPaths>,
    compare_paths_options: ComparePathsOptions,
) -> WriteFile {
    Arc::new(
        move |file_name: &str, text: &str, data: &mut WriteFileData| -> Result<(), String> {
            let path = || {
                to_path(
                    file_name,
                    &compare_paths_options.current_directory,
                    compare_paths_options.use_case_sensitive_file_names,
                )
            };
            written_paths.insert(path);
            match &deferred {
                None => osvfs_fs()
                    .write_file(file_name, text)
                    .map_err(|err| fs_error_text(&err))?,
                Some(deferred) => write_or_defer(deferred, file_name, text)?,
            }
            if let Some(build_info) = data.build_info.take() {
                *written.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((file_name.to_string(), build_info, task_write_file_now()));
            } else if THREADS && store_output_time_stamp {
                // Store time stamps
                // Go: orchestrator.host.storeMTime(fileName, orchestrator.opts.Sys.Now())
                let m_time = task_write_file_now();
                m_times
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(path(), Some(m_time));
            }
            Ok(())
        },
    )
}

/// PORT: not in Go. The emit writes of a task whose system file system only
/// the orchestrator thread can reach (`System::emit_writes_through_osvfs`,
/// the API build orchestrator). Go's `writeFile` writes through
/// `orchestrator.host.FS()` from the emit goroutines. Here a write on the
/// orchestrator thread goes to that file system at once, after the waiting
/// ones. That is the build info, and every source output: the emit keeps
/// them and makes them on that thread (`flush_writes_on_this_thread`), so a
/// failed write gets Go's TS5033 in its file's result. A write on another
/// thread (a checker thread) waits in `writes`, and the next write on the
/// orchestrator thread, or the end of the task's emit, makes it. A waiting
/// write that fails is kept in `failed` for a TS5033 after the emit
/// (`compile_and_emit_finish`).
#[derive(Default)]
struct PendingWrites {
    writes: Vec<(String, String)>,
    failed: Vec<(String, String)>,
}

// wasm has one thread, so no write waits for another one there.
type DeferredWrites = OfThreads<Mutex<PendingWrites>>;

/// The `DeferredWrites` part of the task `writeFile`: writes through the
/// orchestrator system on the orchestrator thread, else keeps the write.
fn write_or_defer(deferred: &DeferredWrites, file_name: &str, text: &str) -> Result<(), String> {
    let fs = WRITE_FILE_SYS.with(|sys| sys.borrow().as_ref().map(|sys| sys.fs()));
    match fs {
        Some(fs) => {
            write_deferred(deferred, &*fs);
            fs.write_file(file_name, text)
                .map_err(|err| fs_error_text(&err))
        }
        None => {
            deferred
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .writes
                .push((file_name.to_string(), text.to_string()));
            Ok(())
        }
    }
}

/// Makes the waiting writes of `deferred` through `fs`, in order.
fn write_deferred(deferred: &DeferredWrites, fs: &dyn Fs) {
    let writes = std::mem::take(
        &mut deferred
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .writes,
    );
    for (file_name, text) in writes {
        if let Err(err) = fs.write_file(&file_name, &text) {
            deferred
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .failed
                .push((file_name, fs_error_text(&err)));
        }
    }
}

thread_local! {
    // Go `orchestrator.opts.Sys` of the task `writeFile`: the orchestrator
    // system, on the orchestrator thread, while a task emits (see
    // `task_write_file_now`).
    static WRITE_FILE_SYS: RefCell<Option<Rc<dyn System>>> = const { RefCell::new(None) };
}

// Go `orchestrator.opts.Sys.Now()` in the task `writeFile`.
// PORT: emit writes the source files' outputs on the checker threads,
// which cannot hold the `Rc` system; there it is the OS system's `Now`
// (`SystemTime::now`). The build info write runs on the orchestrator thread
// (incremental `emitBuildInfo`), so its time comes from the orchestrator
// system, in the same order as Go with the test `OnEmittedFiles` times.
fn task_write_file_now() -> SystemTime {
    WRITE_FILE_SYS
        .with(|sys| sys.borrow().as_ref().map(|sys| sys.now()))
        .unwrap_or_else(SystemTime::now)
}

/// Go `o.opts.Sys.Now().Sub(start)`.
fn elapsed(sys: &dyn System, start: SystemTime) -> std::time::Duration {
    sys.now().duration_since(start).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execute::build::BuildOptions;
    use crate::execute::build::command_line::ParsedBuildCommandLine;
    use crate::execute::build::orchestrator::{Options, new_orchestrator};
    use crate::execute::incremental::build_info::{
        BuildInfoFileId, BuildInfoResolvedRoot, BuildInfoRoot,
    };
    use crate::execute::tsc::compile::tests::TimingTestSystem;
    use crate::frontend::tsoptions::new_parsed_command_line;
    use crate::frontend::vfs::{Replacements, osvfs_fs, wrapvfs_wrap};
    use crate::gostd::context;
    use std::cell::OnceCell;

    // Go: build/buildtask_test.go:35 TestTimestampUpdatesStopOnCancellation (ts#64085)
    #[test]
    fn test_timestamp_updates_stop_on_cancellation() {
        for before in [false, true] {
            let (ctx, cancel) = context::with_cancel(&context::background());
            if before {
                cancel();
            }
            // Go: cancellingTimestampFS
            let files: Rc<RefCell<Vec<String>>> = Rc::default();
            let replacements = Replacements {
                use_case_sensitive_file_names: Some(Box::new(|| true)),
                chtimes: Some(Box::new({
                    let files = files.clone();
                    move |file, _, _| {
                        files.borrow_mut().push(file.to_string());
                        cancel();
                        Ok(())
                    }
                })),
                ..Replacements::default()
            };
            let options = Arc::new(CompilerOptions {
                build: Tristate::True,
                declaration: Tristate::True,
                config_file_path: "/src/tsconfig.json".to_string(),
                ..CompilerOptions::default()
            });
            let compare_paths_options = ComparePathsOptions {
                use_case_sensitive_file_names: true,
                current_directory: "/src".to_string(),
            };
            let orchestrator = new_orchestrator(Options {
                sys: Rc::new(TimingTestSystem::new(wrapvfs_wrap(
                    osvfs_fs(),
                    replacements,
                ))),
                command: Rc::new(ParsedBuildCommandLine {
                    build_options: BuildOptions::default(),
                    compiler_options: options.clone(),
                    projects: Vec::new(),
                    errors: Vec::new(),
                    raw: CompilerOptionsValue::Nil,
                    compare_paths_options: compare_paths_options.clone(),
                    resolved_project_paths: OnceCell::new(),
                    locale: OnceCell::new(),
                }),
                testing: None,
            });
            let mut task = BuildTask::new("/src/tsconfig.json".to_string(), true);
            task.resolved = Some(Rc::new(new_parsed_command_line(
                options,
                ["/src/a.ts", "/src/b.ts"].map(String::from).to_vec(),
                None,
                compare_paths_options,
            )));

            task.update_time_stamps(
                &ctx,
                &orchestrator,
                &[],
                diag::Updating_output_timestamps_of_project_0,
            );

            assert!(ctx.err().is_some());
            assert_eq!(files.borrow().len(), usize::from(!before));
            assert!(
                !files
                    .borrow()
                    .contains(&"/src/tsconfig.tsbuildinfo".to_string())
            );
        }
    }

    /// Go `buildInfo.GetBuildInfoRootInfoReader("/", tspath.CaseSensitive)`.
    fn root_reader(build_info: &BuildInfo) -> BuildInfoRootInfoReader {
        let options = ComparePathsOptions {
            use_case_sensitive_file_names: true,
            current_directory: "/".to_string(),
        };
        build_info.get_build_info_root_info_reader("/", &options)
    }

    // Go: build/buildtask_contentmapper_test.go:12 TestContentMapperVirtualFilePaths (ts#64898)
    #[test]
    fn test_content_mapper_virtual_file_paths() {
        let root = |name: &str| BuildInfoRoot {
            non_incremental: name.to_string(),
            ..BuildInfoRoot::default()
        };
        let roots = root_reader(&BuildInfo {
            root: Some(
                ["/src/a.vue", "/src/b.ts", "/src/a.vue.0"]
                    .map(root)
                    .to_vec(),
            ),
            ..BuildInfo::default()
        });
        for (path, is_virtual) in [
            ("/src/a.vue.0.ts", true),
            ("/src/a.vue.1.tsx", true),
            ("/src/a.vue.12.mts", true),
            ("/src/a.vue.2.cts", true),
            ("/src/a.vue.0.js", true),
            ("/src/a.vue.0.jsx", true),
            ("/src/a.vue.0.mjs", true),
            ("/src/a.vue.0.cjs", true),
            ("/src/a.vue.0.json", true),
            ("/src/b.ts.0.ts", true),
            ("/src/a.vue.0.1.ts", true),
            ("/src/a.vue.+1.ts", true),
            ("/src/a.vue.-1.ts", true),
            ("/src/a.vue.001.ts", true),
            ("/src/a.vue.ts", false),
            ("/src/a.vue.0.txt", false),
            ("/src/a.vue.0.d.ts", false),
            ("/src/a.vue.0.d.mts", false),
            ("/src/a.vue.0.d.cts", false),
            ("/src/a.vue.0", false),
            ("/src/a.vue..ts", false),
            ("/src/a.vue.x.ts", false),
            ("/src/a.vue.99999999999999999999.ts", false),
            ("/src/a.vue.1.0.ts", false),
            ("/src/b.vue.0.ts", false),
            ("/src/a.vuex.0.ts", false),
            ("/src/a.ts", false),
            ("/src/.0.ts", false),
            ("/src/..0.ts", false),
        ] {
            let result = is_content_mapper_virtual_file_path(&Path::from(path), &roots);
            assert_eq!(result, is_virtual, "{path}");
        }
    }

    // Go: build/buildtask_contentmapper_test.go:54 TestContentMapperVirtualFilePathsUseOriginalRoots (ts#64898)
    #[test]
    fn test_content_mapper_virtual_file_paths_use_original_roots() {
        let roots = root_reader(&BuildInfo {
            file_names: Some(["./src/a.vue", "./src/b.vue"].map(str::to_string).to_vec()),
            root: Some(vec![BuildInfoRoot {
                start: BuildInfoFileId(2),
                ..BuildInfoRoot::default()
            }]),
            resolved_root: Some(vec![BuildInfoResolvedRoot {
                resolved: BuildInfoFileId(2),
                root: BuildInfoFileId(1),
            }]),
            ..BuildInfo::default()
        });
        for (path, is_virtual) in [("/src/a.vue.0.ts", true), ("/src/b.vue.0.ts", false)] {
            let result = is_content_mapper_virtual_file_path(&Path::from(path), &roots);
            assert_eq!(result, is_virtual, "{path}");
        }
    }
}
