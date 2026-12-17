//! Port of the emit parts of Go `compiler/program.go` (`Emit`,
//! `CombineEmitResults`, `HandleNoEmitOptions`, the emit option and result
//! types). The emit host (`program::EmitHost`) and the output paths
//! (`program::get_output_paths_for_source_file`) are in `program.rs`, where
//! the declaration diagnostics use them too.

use crate::prelude::*;

use goport_cell::channel::{Receiver, sync_channel};
use goport_cell::once::OnceLock;
use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::emitter::{EmitOnly, Emitter, js_emit_needs_checker};
use crate::frontend::outputpaths::ForceEmitPaths;
use crate::frontend::tspath::{Path, has_extension, path_is_relative, to_path};
use crate::printer::emit_context::{ParseEmitNodes, PrintTables};
use crate::program::EmitHost;
use crate::sourcemap::generator::RawSourceMap;
use crate::switch::Threads;

// Go: compiler/program.go:1873 WriteFileData
#[derive(Clone, Debug, Default)]
pub struct WriteFileData {
    pub source_map_url_pos: i32,
    // PORT: Go uses `any` to avoid an import cycle. It is `Arc` because the
    // write callback is thread safe. Only the build info write sets it
    // (incremental `emit_build_info`).
    pub build_info: Option<Arc<crate::execute::incremental::BuildInfo>>,
    pub diagnostics: Vec<Diagnostic>,
    pub skipped_dts_write: bool,
    // #4699
    pub source_file: Node,
}

// Go: compiler/program.go:1881 WriteFile
// PORT: Go `error` is `Result<(), String>`. Emit runs on the checker
// threads and the emit pool, so the callback is shared and thread safe. The
// callback may set `skipped_dts_write`.
pub type WriteFile =
    Arc<dyn Fn(&str, &str, &mut WriteFileData) -> Result<(), String> + Send + Sync>;

// Go: compiler/program.go:1883 EmitOptions
// PORT: Go `TargetSourceFiles` nil is `None`. A Go non-nil empty slice is
// `Some` of an empty list, which emits no file (#4699).
#[derive(Clone, Default)]
pub struct EmitOptions {
    /// Source files to emit. If `None`, emits all files
    pub target_source_files: Option<Vec<Node>>,
    pub emit_only: EmitOnly,
    // #4699
    pub force_emit: bool,
    pub write_file: Option<WriteFile>,
}

/// The `EmitOptions` fields that each file's emitter gets (Go `emitter`
/// `emitOnly`, `forceEmit` and `writeFile`), and the force flags that Go
/// `Program.Emit` computes from them.
#[derive(Clone)]
pub struct EmitterOptions {
    pub emit_only: EmitOnly,
    pub force_emit: bool,
    pub write_file: Option<WriteFile>,
    pub(super) spare_memory: SpareMemory,
}

impl EmitterOptions {
    #[must_use]
    pub fn of(options: &EmitOptions) -> Self {
        Self {
            emit_only: options.emit_only,
            force_emit: options.force_emit,
            write_file: options.write_file.clone(),
            spare_memory: SpareMemory::default(),
        }
    }

    /// Go `forceDtsEmit` in `Program.Emit` (#4699, #4849).
    #[must_use]
    pub fn force_dts_emit(&self) -> bool {
        self.emit_only == EmitOnly::BuilderSignature
            || self.force_emit && self.emit_only == EmitOnly::Dts
    }

    /// Go `forceJsEmit` in `Program.Emit` (#4699).
    #[must_use]
    pub fn force_js_emit(&self) -> bool {
        self.force_emit && self.emit_only == EmitOnly::Js
    }

    /// Go `outputpaths.ForceEmitPaths` in `Program.Emit` (#4699).
    pub(super) fn force_emit_paths(&self) -> ForceEmitPaths {
        ForceEmitPaths {
            dts: self.force_dts_emit(),
            js: self.force_js_emit(),
            declaration_map: self.force_emit && self.emit_only == EmitOnly::Dts,
        }
    }
}

/// PORT: not in Go. The memory of the files of one emit that are done. The
/// next files take it, so they need no new pages from the operating system.
// PERF: the kernel time of an effect `--noCheck` emit goes down by 20%.
#[derive(Clone, Default)]
pub(super) struct SpareMemory(Arc<Mutex<Vec<NodeMemory>>>);

impl SpareMemory {
    fn list(&self) -> MutexGuard<'_, Vec<NodeMemory>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The emit context of the next file.
    pub(super) fn new_emit_context(&self) -> Rc<EmitContext> {
        let memory = self.list().pop().unwrap_or_else(NodeMemory::of_job);
        new_emit_context_with_memory(memory)
    }

    /// Frees the nodes of `context`, whose outputs are written.
    pub(super) fn end_emit_context(&self, context: &EmitContext) {
        let memory = context.factory().memory();
        let mut memory = memory.expect("a context that owns its nodes").take();
        memory.clear();
        self.list().push(memory);
    }
}

// Go: compiler/program.go:1890 EmitResult
#[derive(Clone, Debug, Default)]
pub struct EmitResult {
    pub emit_skipped: bool,
    /// Contains declaration emit diagnostics
    pub diagnostics: Vec<Diagnostic>,
    /// Array of files the compiler wrote to disk
    pub emitted_files: Vec<String>,
    /// Array of sourceMapData if compiler emitted sourcemaps
    pub source_maps: Vec<SourceMapEmitResult>,
}

// Go: compiler/program.go:1897 SourceMapEmitResult
#[derive(Clone, Debug, Default)]
pub struct SourceMapEmitResult {
    /// Input source file (which one can use on program to get the file), 1:1 mapping with the sourceMap.sources list
    pub input_source_file_names: Vec<String>,
    pub source_map: RawSourceMap,
    pub generated_file: String,
}

// Go: compiler/program.go:1903 Program.Emit
// PORT: Go queues one emit per file on a work group and locks the checker of
// the file only for each resolver call. Here the transforms of a file run on
// the thread of its checker, and the prints on the emit pool when it is on
// (`start_emit_files_with_pool`). The results combine in file order. Go
// `ctx.Err()` checks are not ported: the port has no context here.
pub fn emit(options: EmitOptions) -> EmitResult {
    emit_with(options, |emit_file| emit_file())
}

/// `emit` with `wrap` around each file's emit. `goport` uses it to guard
/// each file on its own.
pub fn emit_with(
    options: EmitOptions,
    wrap: fn(&dyn Fn() -> EmitResult) -> EmitResult,
) -> EmitResult {
    // collect results from emit, preserving input order
    combine_emit_results(emit_results_with(options, wrap))
}

/// `emit` without the final `combine_emit_results`: one result per file, in
/// file order, or the one result of `handle_no_emit_options`. The API emit
/// uses it to add its late write failures to the result of their file
/// (`add_write_failures`).
pub fn emit_file_results(options: EmitOptions) -> Vec<EmitResult> {
    emit_results_with(options, |emit_file| emit_file())
}

/// `emit_with` before it combines the results (`emit_file_results`).
fn emit_results_with(
    options: EmitOptions,
    wrap: fn(&dyn Fn() -> EmitResult) -> EmitResult,
) -> Vec<EmitResult> {
    let _trace = trace_emit();
    if !options.force_emit && options.emit_only != EmitOnly::BuilderSignature {
        // #4407: Go `HandleNoEmitOptions(ctx, p, options.TargetSourceFiles, nil)`.
        if let Some(result) = handle_no_emit_options(options.target_source_files.as_deref()) {
            return vec![result];
        }
    }

    let target = EmitterOptions::of(&options);
    let source_files = get_source_files_to_emit(
        options.target_source_files.as_deref(),
        target.force_dts_emit(),
        target.force_js_emit(),
    );
    if crate::program::uses_store() {
        let files = source_files.iter().map(|&file| (file, target.clone()));
        if let Some(results) = emit_with_store(&files.collect::<Vec<_>>()) {
            return results;
        }
    }
    let mut order = emit_order(&source_files, |_| &target);
    if single_threaded() {
        // Go `core.singleThreadedWorkGroup` runs the queued emits
        // last-queued-first (core/workgroup.go:67).
        order.reverse();
    }
    let queued = in_emit_order(&source_files, &order);
    let pooled =
        start_emit_files_with_pool(&queued, |_| target.clone(), wrap).map(PendingPoolEmit::wait);
    let results = match pooled {
        Some(results) => results,
        None => run_emit_jobs(&queued, move |source_file| {
            wrap(&|| emit_source_file(&new_emit_host(source_file), source_file, &target))
        }),
    };
    in_file_order(results, &order)
}

/// The order in which the emits of `files` (each with its `target`) go to
/// their checkers, as indices. Go starts a goroutine for each file, and each
/// writes its JS before its declarations ask the checker for types. So the
/// order is that of `last_to_front`, but of the files that run at about the
/// same time the long ones come last. The order decides which file first
/// resolves a shared type, and so the ids of types and the count of symbols.
/// With `--singleThreaded` it is the file order.
fn emit_order<'a>(files: &[Node], target: impl Fn(Node) -> &'a EmitterOptions) -> Vec<usize> {
    /// Go writes the JS of this much text in about the time in which all
    /// goroutines start. Measured on 16 cores, as the next one.
    const LONG_FILE: u64 = 8 * 1024;
    /// Of more files the next ones start mostly when others end.
    const FILES_AT_ONCE: usize = 64;

    let mut order: Vec<usize> = (0..files.len()).collect();
    if !single_threaded() {
        last_to_front(&mut order);
        for files_at_once in order.chunks_mut(FILES_AT_ONCE) {
            files_at_once.sort_by_cached_key(|&index| {
                let file = files[index];
                if emits_js(file, target(file)) {
                    source_file_text(file).len() as u64 / LONG_FILE
                } else {
                    0
                }
            });
        }
    }
    order
}

/// `files` in the order `order` (`emit_order`).
fn in_emit_order(files: &[Node], order: &[usize]) -> Vec<Node> {
    order.iter().map(|&index| files[index]).collect()
}

/// `in_emit_order` back: the results in file order.
fn in_file_order(results: Vec<EmitResult>, order: &[usize]) -> Vec<EmitResult> {
    let mut in_order = Vec::new();
    in_order.resize_with(results.len(), EmitResult::default);
    for (&index, result) in order.iter().zip(results) {
        in_order[index] = result;
    }
    in_order
}

/// PORT: not in Go. The API emit (`handle_emit`) writes the outputs after
/// the emit, on its own thread, because its file system is not shared with
/// the emit threads. In Go the write runs in the emitter, and its TS5033
/// goes into that file's diagnostics, which `emitter.emit` sorts. This adds
/// each failure `(output file name, diagnostic)` to the per-file result
/// (`emit_file_results`) that emitted the file, removes the file from its
/// emitted files and sorts its diagnostics again. A failure that no result
/// emitted goes last.
pub fn add_write_failures(results: &mut Vec<EmitResult>, failures: Vec<(String, Diagnostic)>) {
    let mut touched = vec![false; results.len()];
    let mut unmatched = Vec::new();
    for (file_name, diagnostic) in failures {
        let index = results
            .iter()
            .position(|result| result.emitted_files.contains(&file_name));
        match index {
            Some(index) => {
                let result = &mut results[index];
                result.emitted_files.retain(|emitted| *emitted != file_name);
                result.diagnostics.push(diagnostic);
                touched[index] = true;
            }
            None => unmatched.push(diagnostic),
        }
    }
    for (result, touched) in results.iter_mut().zip(touched) {
        if touched {
            let mut diagnostics = DiagnosticsCollection::default();
            for diagnostic in std::mem::take(&mut result.diagnostics) {
                diagnostics.add(diagnostic);
            }
            result.diagnostics = diagnostics.get_diagnostics();
        }
    }
    if !unmatched.is_empty() {
        results.push(EmitResult {
            diagnostics: unmatched,
            ..EmitResult::default()
        });
    }
}

/// `emit` for many targets at once, one result per target in input order.
pub fn emit_batch(targets: Vec<EmitOptions>) -> Vec<EmitResult> {
    start_emit_batch(targets).wait()
}

/// `emit_batch` without the wait (`start_emit_batch_with`).
pub fn start_emit_batch(targets: Vec<EmitOptions>) -> PendingEmitBatch {
    start_emit_batch_with(targets, |emit_file| emit_file())
}

/// An emit of many targets whose jobs are sent and not waited for yet
/// (`start_emit_batch_with`).
pub struct PendingEmitBatch(PendingBatch);

enum PendingBatch {
    /// `noEmitOnError`: every target emitted before the start returned, one
    /// result per target.
    Done(Vec<EmitResult>),
    /// The jobs of the files, and for each target whether it has a file.
    Sent {
        has_file: Vec<bool>,
        order: Vec<usize>,
        files: PendingFiles,
    },
}

/// The jobs of the files of a batch, one result per file in the order of
/// `emit_order`.
enum PendingFiles {
    Pool(PendingPoolEmit),
    Checkers(PendingCheckerJobs<EmitResult>),
}

impl PendingEmitBatch {
    /// Waits for every job and returns one result per target, in target
    /// order.
    #[must_use]
    pub fn wait(self) -> Vec<EmitResult> {
        let (has_file, order, files) = match self.0 {
            PendingBatch::Done(results) => return results,
            PendingBatch::Sent {
                has_file,
                order,
                files,
            } => (has_file, order, files),
        };
        let results = match files {
            PendingFiles::Pool(pool) => pool.wait(),
            PendingFiles::Checkers(jobs) => wait_emit_jobs(|| jobs.wait()),
        };
        let mut results = in_file_order(results, &order).into_iter();

        // `combine_emit_results` of one result is that result.
        has_file
            .into_iter()
            .map(|has_file| {
                if has_file {
                    results.next().expect("one emit result per batch file")
                } else {
                    combine_emit_results(Vec::new())
                }
            })
            .collect()
    }
}

/// `emit_with` for many targets at once: sends the jobs of every target to
/// the emit pool and the checker threads, and returns without waiting.
/// Each result is the same as `emit_with` of that target alone.
///
/// Go `emitFilesIncremental` calls `Program.Emit` for each pending file
/// inside a work group, so the files emit in parallel. The port builds one
/// `EmitOptions` per pending file and calls this once. Each checker thread
/// runs its files in the order of `emit_order`, after the jobs sent to it
/// before (the early emit: `execute::incremental::Program::start_emit`).
///
/// Each target must name one source file, and no file can be in the batch
/// twice. With `noEmitOnError` or `noEmit` (#4407) each target runs through
/// `emit_with`, one at a time, before this returns.
pub fn start_emit_batch_with(
    targets: Vec<EmitOptions>,
    wrap: fn(&dyn Fn() -> EmitResult) -> EmitResult,
) -> PendingEmitBatch {
    if let Some(results) = emit_batch_with_store(&targets) {
        return PendingEmitBatch(PendingBatch::Done(results));
    }
    // #4407: with `noEmit`, `handle_no_emit_options` returns a result for
    // a target too.
    if options().no_emit_on_error.is_true() || options().no_emit.is_true() {
        return PendingEmitBatch(PendingBatch::Done(
            targets
                .into_iter()
                .map(|target| emit_with(target, wrap))
                .collect(),
        ));
    }

    // Without `noEmit` and `noEmitOnError`, `handle_no_emit_options`
    // returns None, so `emit_with` of one target is only the emit of its 0
    // or 1 file.
    let mut files = Vec::new();
    let mut has_file = Vec::with_capacity(targets.len());
    let mut file_targets: FxHashMap<Node, EmitterOptions> = FxHashMap::default();
    let spare_memory = SpareMemory::default();
    for target in targets {
        let target_files = target.target_source_files.as_deref();
        debug_assert!(
            target_files.is_some_and(|files| files.len() == 1),
            "emit_batch target without one file"
        );
        let emitter_options = EmitterOptions {
            spare_memory: spare_memory.clone(),
            ..EmitterOptions::of(&target)
        };
        let file = get_source_files_to_emit(
            target_files,
            emitter_options.force_dts_emit(),
            emitter_options.force_js_emit(),
        )
        .first()
        .copied();
        has_file.push(file.is_some());
        match file {
            Some(file) => {
                let previous = file_targets.insert(file, emitter_options);
                debug_assert!(previous.is_none(), "file is in the emit batch twice");
                files.push(file);
            }
            // Go `Program.Emit` still traces a target that emits no file.
            None => drop(trace_emit()),
        }
    }

    // PORT: Go `emitFilesIncremental` queues the files in SyncMap Range order,
    // which is random. With goroutines the lengths of the files still give
    // them an order (`emit_order`). With `--singleThreaded` each order is one
    // of Go's, here that of `targets`.
    // With the pool, no trace is written (`emit_pool_enabled`), so there is
    // no trace event per target.
    let order = emit_order(&files, |file| &file_targets[&file]);
    let files = in_emit_order(&files, &order);
    let pooled = start_emit_files_with_pool(&files, |file| file_targets[&file].clone(), wrap);
    let jobs = match pooled {
        Some(pool) => PendingFiles::Pool(pool),
        None => {
            // The closure gets only the file, so it finds the file's target here.
            let file_targets = Arc::new(file_targets);
            PendingFiles::Checkers(send_on_checker_threads_for_files(
                &files,
                move |source_file| {
                    // One Go `Program.Emit` trace event per target, on the emit thread.
                    let _trace = trace_emit();
                    let target = &file_targets[&source_file];
                    wrap(&|| emit_source_file(&new_emit_host(source_file), source_file, target))
                },
            ))
        }
    };
    PendingEmitBatch(PendingBatch::Sent {
        has_file,
        order,
        files: jobs,
    })
}

/// PORT: not in Go (perf). True when `tsc -p` or `tsc -b` with an
/// incremental program may send the emit of the current program right
/// behind its check (`execute::incremental::Program::start_emit`): each
/// checker then emits when its own check ends, and the emit pool runs
/// during the check. Go waits for the whole check before it emits. Each
/// checker still
/// gets the same jobs in the same order, and all state that emit writes is
/// per thread, per checker, per emit, loading thread only or a pure cache,
/// except the file system: a check can probe files, and the emit writes
/// files and makes directories. Go never lets a check see the outputs of
/// this emit. These rules keep every check-time probe away from them
/// (perf10 `design.md` section 4):
///
/// - F1: the module resolution is not node16 or nodenext, or no checked
///   file has a relative module name without an extension (imports, module
///   augmentations, synthetic imports). This removes every import extension
///   probe (`Checker::get_suggested_import_extension`, TS2834 and TS2835).
/// - F2: no program file is inside `outDir` or `declarationDir`.
/// - F3: neither has a `node_modules` path segment. F2 and F3 keep the
///   probes for module specifiers in type text (`modulespecifiers::host`
///   `get_package_json_info_for_directory`,
///   `modulespecifiers::util::try_get_any_file_from_path`) away from the
///   outputs and the directories that the emit makes.
/// - F4: `preserveSymlinks` is off, so the program file paths of F2 are the
///   paths that the probes reach.
/// - No `outFile`.
///
/// A new file system read on a checker thread must be added to this list
/// and to the rules. The rules are in two parts: the options
/// (`early_emit_options_allow`, which also covers F4 and `outFile`) and the
/// program files (`check_cannot_see_outputs`, F1 to F3). Loading thread
/// only.
#[must_use]
pub fn emit_can_start_with_check() -> bool {
    early_emit_options_allow() && check_cannot_see_outputs()
}

/// The option part of `emit_can_start_with_check`. False with `noEmit`,
/// `--listFilesOnly` (Go emits nothing with either), `noEmitOnError` (the
/// emit needs every diagnostic first), `--singleThreaded`, a trace,
/// `preserveSymlinks` (F4), `outFile`, `GOPORT_EARLY_EMIT=0`, and a check
/// that moves files (fast mode, `crate::program::checkers_share_files`). Then
/// `tsc -p` keeps Go's order exactly: it does not start the check early
/// either. `tsc -b` starts each check early in
/// any case. When these rules and `check_cannot_see_outputs` allow it, it
/// also starts the emit behind the check and keeps the writes until the
/// task finishes (`buffer_early_emit_writes`); else it emits in Go's order.
#[must_use]
pub fn early_emit_options_allow() -> bool {
    let options = options();
    early_emit_enabled()
        && !crate::program::checkers_share_files()
        && !options.no_emit.is_true()
        && !options.list_files_only.is_true()
        && !options.no_emit_on_error.is_true()
        && !single_threaded()
        && crate::tracing::get().is_none()
        && !options.preserve_symlinks.is_true()
        && options.out_file.is_empty()
}

/// The program file part of `emit_can_start_with_check`: F1, F2 and F3.
/// It reads every program file, so `start_emit` runs it after
/// `start_check` sent the check.
#[must_use]
pub fn check_cannot_see_outputs() -> bool {
    let options = options();
    let output_dirs: Vec<Path> = [&options.out_dir, &options.declaration_dir]
        .into_iter()
        .filter(|dir| !dir.is_empty())
        .map(|dir| {
            to_path(
                dir,
                get_current_directory(),
                use_case_sensitive_file_names(),
            )
        })
        .collect();
    // F3
    if output_dirs
        .iter()
        .any(|dir| dir.split('/').any(|part| part == "node_modules"))
    {
        return false;
    }
    // F2
    let files = source_files();
    if !output_dirs.is_empty()
        && files.iter().any(|&file| {
            let info = source_file_info(file);
            output_dirs.iter().any(|dir| dir.contains_path(info.path()))
        })
    {
        return false;
    }
    // F1
    let resolution = options.get_module_resolution_kind();
    if resolution != ModuleResolutionKind::NODE16 && resolution != ModuleResolutionKind::NODE_NEXT {
        return true;
    }
    !files.into_iter().any(|file| {
        if skip_type_checking(file, false) {
            return false;
        }
        let info = source_file_info(file);
        let synthetic = [
            get_import_helpers_import_specifier(info.path()),
            get_jsx_runtime_import_specifier(info.path()).1,
        ];
        info.imports
            .iter()
            .chain(info.module_augmentations)
            .chain(synthetic.into_iter().filter(|name| name.is_some()))
            .any(|name| {
                let name = name.text();
                path_is_relative(name) && !has_extension(name)
            })
    })
}

/// False when `GOPORT_EARLY_EMIT` is `0`: the emit then waits for the whole
/// check, as in Go (`emit_can_start_with_check`). For tests and timing on
/// one binary. Read once. Always false on wasm: with one thread no emit
/// can run beside the check.
fn early_emit_enabled() -> bool {
    !cfg!(target_family = "wasm")
        && crate::read_once!(
            bool,
            crate::switch::var("GOPORT_EARLY_EMIT").as_deref() != Some("0")
        )
}

/// Go `tr.Push(tracing.PhaseEmit, "emit", nil, true)` at the start of
/// `Program.Emit`. The event ends when the returned value drops.
fn trace_emit() -> Option<crate::tracing::Pop> {
    crate::tracing::push(crate::tracing::Phase::Emit, "emit", &[], true)
}

/// Runs `job(file)` for each file on the file's checker thread and returns
/// the results in the order of `files`. Each checker thread runs its jobs in
/// the order they are sent (FIFO).
fn run_emit_jobs(
    files: &[Node],
    job: impl Fn(Node) -> EmitResult + Send + Sync + 'static,
) -> Vec<EmitResult> {
    // With `--singleThreaded` a Go panic ends the process, so the files that
    // are queued after it write nothing. On the parallel group it depends on
    // the run what they write.
    let one_goroutine = single_threaded();
    let panicked = AtomicBool::new(false);
    let job = move |file| {
        if panicked.load(Ordering::Relaxed) {
            return EmitResult::default();
        }
        catch_unwind(AssertUnwindSafe(|| job(file))).unwrap_or_else(|payload| {
            panicked.store(
                one_goroutine && payload.is::<crate::core::GoPanic>(),
                Ordering::Relaxed,
            );
            resume_unwind(payload)
        })
    };
    wait_emit_jobs(|| run_on_checker_threads_for_files(files, job))
}

/// Runs `wait`, a wait for emit jobs, and returns its result. Go
/// `Program.Emit` queues each file's emit on
/// `core.NewWorkGroup(p.SingleThreaded())` (compiler/program.go:1926,
/// :1929). On a parallel group the emit is a `sync.WaitGroup.Go`
/// goroutine, so a Go panic in it ends the process with
/// ` [recovered, repanicked]`, and no `recover` of the caller sees it (Go
/// N' fed0bf24149f: the d.ts signature after a failed write,
/// incremental/snapshot.go:411). The port gets a job's panic where it
/// waits for the job, so the wait runs under `core::go_work_group_task`.
/// Single-threaded, Go runs the emit on the caller's goroutine.
fn wait_emit_jobs<R>(wait: impl FnOnce() -> R) -> R {
    if single_threaded() {
        wait()
    } else {
        crate::core::go_work_group_task(wait)
    }
}

/// The `wrap` of `emit_with` and `start_emit_batch_with`.
type Wrap = fn(&dyn Fn() -> EmitResult) -> EmitResult;

/// Where one file's emit runs when the emit pool is on (`file_emit`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileEmit {
    /// The transforms on the file's checker thread, then the prints on the
    /// pool.
    OnChecker,
    /// The JS part on the pool. The transforms of the d.ts part on the
    /// checker thread, then its print on the pool.
    Split,
    /// All of it on the pool: it has a JS part and no d.ts part.
    OnPool,
}

/// PORT: not in Go. Where the emit of `source_file` with `target` runs.
/// A JS part goes to the emit pool when its transforms make no checker call
/// (`js_emit_needs_checker`). The d.ts transforms always need the checker.
/// A split emit never has `force_emit` (#4699, the API), so its parts get
/// the paths of the whole emit.
fn file_emit(source_file: Node, target: &EmitterOptions) -> FileEmit {
    if target.force_emit {
        return FileEmit::OnChecker;
    }
    if !emits_js(source_file, target) || js_emit_needs_checker(source_file) {
        return FileEmit::OnChecker;
    }
    // `get_output_paths_for_file` gives a d.ts path only with declarations
    // on, and never to a JSON file.
    let has_dts = target.emit_only == EmitOnly::All
        && options().get_emit_declarations()
        && !is_json_source_file(source_file);
    if has_dts {
        FileEmit::Split
    } else {
        FileEmit::OnPool
    }
}

/// Whether the emit of `source_file` with `target` has a JS part that writes.
fn emits_js(source_file: Node, target: &EmitterOptions) -> bool {
    let options = options();
    // With `noEmit` the JS part only sets `emit_skipped`: not worth a job.
    // #4712: a content-mapped file has no JS output path
    // (`get_output_paths_for_file`).
    matches!(target.emit_only, EmitOnly::All | EmitOnly::Js)
        && !options.emit_declaration_only.is_true()
        && !options.no_emit.is_true()
        && source_file_content_mapper(source_file).is_empty()
}

/// The JS part of a split file, as its d.ts part sees it.
struct JsPart {
    job: EmitPoolJob<EmitResult>,
    /// ts#64649: what the JS transforms wrote on parse-tree nodes. Nothing
    /// comes when they do not run (skipped, blocked) or panic.
    emit_nodes: Receiver<ParseEmitNodes>,
}

/// PORT: not in Go. Starts `emit_with` and `start_emit_batch_with` of `files`
/// (each with its `target`) with the emit pool, and returns without waiting.
/// None, before any work, when the pool is off (`emit_pool_enabled`) or
/// brings nothing: the caller then runs every file on its checker thread.
///
/// Each checker thread gets its files in the order of `files` and runs the
/// transforms of a file, JS first, so each checker gets the same calls in the
/// same order with and without the pool. Then a pool job prints and writes the
/// outputs in Go's order (`FilePrint`).
///
/// It always ends: a JS part waits for nothing, and it runs when another job
/// waits for it. The d.ts transforms of a split file wait for its JS
/// transforms, and the d.ts print for the JS part.
///
/// One case is different from Go: a panic in the JS print comes after the
/// checker calls of the d.ts transforms. They can add to the caches of the
/// checker and make types. The writes and the result are the same.
#[cfg(not(target_family = "wasm"))]
fn start_emit_files_with_pool(
    files: &[Node],
    target: impl Fn(Node) -> EmitterOptions,
    wrap: Wrap,
) -> Option<PendingPoolEmit> {
    if files.is_empty() || !emit_pool_enabled() {
        return None;
    }
    // `file_emit` reads the binder data.
    bind_all();
    if let &[file] = files
        && file_emit(file, &target(file)) == FileEmit::OnChecker
    {
        return None;
    }

    let pool = emit_pool_sender(files.len());
    let mut jobs = Vec::with_capacity(files.len());
    let mut checker_files = Vec::new();
    let mut checker_parts = FxHashMap::default();
    for &file in files {
        let mut target = target(file);
        let mut js_part = None;
        match file_emit(file, &target) {
            FileEmit::OnPool => {
                jobs.push(Some(pool.send(move || {
                    count_emit(|counts| counts.transforms += 1);
                    wrap(&|| emit_source_file(&new_emit_host_without_checker(), file, &target))
                })));
                continue;
            }
            FileEmit::Split => {
                target.emit_only = EmitOnly::Js;
                let js_target = target.clone();
                target.emit_only = EmitOnly::Dts;
                let (sender, emit_nodes) = sync_channel(1);
                let job = pool.send(move || {
                    count_emit(|counts| counts.transforms += 1);
                    let emitter = Emitter::new(file, &js_target);
                    emitter.emit(&new_emit_host_without_checker(), |emit_context| {
                        let _ = sender.send(emit_context.export_parse_emit_nodes());
                    })
                });
                js_part = Some(JsPart { job, emit_nodes });
            }
            FileEmit::OnChecker => {}
        }
        jobs.push(None);
        checker_files.push(file);
        checker_parts.insert(file, (target, js_part));
    }

    // The closure gets only the file, so it takes the file's part here.
    let checker_parts = Mutex::new(checker_parts);
    let checker = send_on_checker_threads_for_files(&checker_files, move |file| {
        let (target, js_part) = checker_parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&file)
            .expect("one checker part per file");
        let print = transform_file(file, &target, js_part);
        let ends_now = matches!(print.outputs.last(), Some(Transformed::Panicked(payload))
            if crate::core::ends_other_goroutines(&**payload));
        let print = Cell::new(Some(print));
        let run = move || wrap(&|| print.take().expect("a file prints once").run());
        if ends_now {
            // The panic ends this job, and the wait for the jobs ends with it.
            // A `wrap` that catches it gives a result.
            let result = run();
            return pool.send_first(move || result);
        }
        // First, so that the trees that wait take little memory.
        pool.send_first(run)
    });
    Some(PendingPoolEmit {
        jobs,
        checker,
        threads: Threads::default(),
    })
}

/// wasm has one thread, so no emit pool.
#[cfg(target_family = "wasm")]
fn start_emit_files_with_pool(
    _: &[Node],
    _: impl Fn(Node) -> EmitterOptions,
    _: Wrap,
) -> Option<PendingPoolEmit> {
    None
}

/// The jobs that `start_emit_files_with_pool` sent.
struct PendingPoolEmit {
    /// The job of each file. `None`: its checker thread makes the job.
    jobs: Vec<Option<EmitPoolJob<EmitResult>>>,
    checker: PendingCheckerJobs<EmitPoolJob<EmitResult>>,
    threads: Threads,
}

impl PendingPoolEmit {
    /// Waits for every job and returns one result per file, in the order they
    /// were sent. A Go panic of the transforms goes on at once (`wait_jobs`),
    /// and any other panic when every job ended.
    fn wait(self) -> Vec<EmitResult> {
        wait_emit_jobs(|| {
            let mut checker_jobs = self.checker.wait().into_iter();
            let results: Vec<_> = self
                .jobs
                .into_iter()
                .map(|job| {
                    job.unwrap_or_else(|| checker_jobs.next().expect("a job per checker file"))
                        .join()
                })
                .collect();
            results
                .into_iter()
                .map(|result| result.unwrap_or_else(|payload| resume_unwind(payload)))
                .collect()
        })
    }
}

/// A file after its transforms (`transform_file`). Any thread can print it.
struct FilePrint {
    emitter: Emitter,
    /// In Go's order: JS first.
    outputs: Vec<Transformed>,
    tables: PrintTables,
}

/// What the transforms of one output of a file gave.
enum Transformed {
    Js(Node),
    /// `Emitter::run_declaration_transformers`
    Declarations(Node, Vec<Diagnostic>),
    /// The transforms panicked. The panic goes on after the outputs before it
    /// are written, as in Go.
    Panicked(Box<dyn Any + Send>),
}

/// The transforms of a file, on its checker thread: Go `emitter.emit` without
/// its prints. For a split file, `target` is that of its d.ts part.
fn transform_file(
    source_file: Node,
    target: &EmitterOptions,
    js_part: Option<JsPart>,
) -> FilePrint {
    let host = new_emit_host(source_file);
    let mut emitter = Emitter::new(source_file, target);
    let emit_context = target.spare_memory.new_emit_context();
    if let Some(JsPart { job, emit_nodes }) = js_part {
        emitter.js_part = Some(job);
        // Go runs both parts in one context.
        if let Ok(emit_nodes) = emit_nodes.recv() {
            emit_context.import_parse_emit_nodes(emit_nodes);
        }
    }
    let mut outputs = Vec::new();
    let transforms = catch_unwind(AssertUnwindSafe(|| {
        let emit_resolver = host.new_emit_resolver(emit_context.clone());
        if emitter.emits_js() {
            let source_file = emitter.run_script_transformers(&host, &emit_resolver);
            outputs.push(Transformed::Js(source_file));
        }
        if emitter.emits_declarations() {
            let (source_file, diags) = emitter.run_declaration_transformers(&host, &emit_resolver);
            outputs.push(Transformed::Declarations(source_file, diags));
        }
    }));
    if let Err(payload) = transforms {
        outputs.push(Transformed::Panicked(payload));
    }
    FilePrint {
        emitter,
        outputs,
        tables: emit_context.take_print_tables(),
    }
}

impl FilePrint {
    /// Prints and writes the outputs, and frees the nodes of the transforms.
    fn run(self) -> EmitResult {
        self.print().finish()
    }

    /// `run` without the end of the emit: the emitter can keep the outputs.
    fn print(self) -> Emitter {
        let Self {
            mut emitter,
            outputs,
            tables,
        } = self;
        let emit_context = EmitContext::from_print_tables(tables);
        for output in outputs {
            match output {
                Transformed::Js(source_file) => {
                    count_emit(|counts| counts.js_prints += 1);
                    emitter.print_js_file(source_file, &emit_context);
                }
                Transformed::Declarations(source_file, diags) => {
                    count_emit(|counts| counts.declaration_prints += 1);
                    emitter.print_declaration_file(source_file, diags, &emit_context);
                }
                Transformed::Panicked(payload) => {
                    let _js = emitter.finish();
                    resume_unwind(payload);
                }
            }
        }
        emitter.spare_memory.end_emit_context(&emit_context);
        emitter
    }
}

/// PORT: not in Go. A file whose outputs are printed and not written: the emit
/// of a program with a store (`crate::program::file_jobs`).
pub struct PrintedFile(Emitter);

impl PrintedFile {
    /// The transforms and the prints of `source_file`, in the job of the file
    /// on a worker of the store.
    pub(crate) fn new(source_file: Node, target: &EmitterOptions) -> Self {
        let mut print = crate::program::run_as_statement(|lost: Option<FilePrint>| {
            if let Some(lost) = lost {
                let memory = &target.spare_memory;
                memory.end_emit_context(&EmitContext::from_print_tables(lost.tables));
            }
            let mut print = transform_file(source_file, target, None);
            let panic = |output: &mut Transformed| matches!(output, Transformed::Panicked(_));
            if let Some(Transformed::Panicked(payload)) = print.outputs.pop_if(panic) {
                resume_unwind(payload);
            }
            print
        });
        print.emitter.keep_outputs();
        Self(print.print())
    }

    /// True when `other` has the same outputs and errors.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let errors = |file: &Self| file.0.emitter_diagnostics.get_diagnostics();
        let (a, b) = (errors(self), errors(other));
        self.0.kept == other.0.kept
            && a.len() == b.len()
            && a.iter().zip(&b).all(|(a, b)| equal_diagnostics(a, b))
    }

    /// True when these are the outputs that an emit of the file with `target`
    /// makes.
    pub(crate) fn is_for(&self, target: &EmitterOptions) -> bool {
        self.0.emit_only == target.emit_only && self.0.force_emit == target.force_emit
    }

    /// Writes the outputs, and ends the emit of the file.
    fn write(self, target: &EmitterOptions) -> EmitResult {
        self.0.write_kept(target.write_file.clone())
    }
}

/// PORT: not in Go. In a program with a store, the jobs that check the files
/// also make the outputs of `emit(EmitOptions::default())`. Call it before the
/// check of the program starts.
pub fn plan_program_emit() {
    let options = options();
    if crate::program::uses_store()
        && !options.no_emit.is_true()
        && !options.list_files_only.is_true()
    {
        let target = EmitterOptions::of(&EmitOptions::default());
        let files = get_source_files_to_emit(None, false, false).into_iter();
        crate::program::plan_emit(files.map(|file| (file, target.clone())).collect());
    }
}

/// `plan_program_emit` for `start_emit_batch` of these files.
pub fn plan_batch_emit(files: impl Iterator<Item = (Node, EmitOnly)>) {
    let target = EmitterOptions::of(&EmitOptions::default());
    let files = files.map(|(file, emit_only)| {
        let target = target.clone();
        (
            file,
            EmitterOptions {
                emit_only,
                ..target
            },
        )
    });
    crate::program::plan_emit(files.collect());
}

/// PORT: not in Go. The emit of `files` (each with its target) in a program
/// with a store: the workers print the files that the jobs of the check have
/// not printed, then they write all outputs. One result per file. None when the
/// program has no store any more: then nothing is written.
fn emit_with_store(files: &[(Node, EmitterOptions)]) -> Option<Vec<EmitResult>> {
    let printed = crate::program::print_files(files)?;
    let targets: Vec<EmitterOptions> = files.iter().map(|(_, target)| target.clone()).collect();
    let count = printed.len();
    let files: Vec<_> = printed
        .into_iter()
        .map(|file| Mutex::new(Some(file)))
        .collect();
    let write = move |at: usize| {
        let file = files[at]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        file.expect("each file is written once").write(&targets[at])
    };
    Some(wait_emit_jobs(|| {
        crate::program::run_on_workers(count, write)
    }))
}

/// `start_emit_batch_with` in a program with a store. None when the program has
/// none, and as in `emit_with_store`.
fn emit_batch_with_store(targets: &[EmitOptions]) -> Option<Vec<EmitResult>> {
    if !crate::program::uses_store() {
        return None;
    }
    if options().no_emit_on_error.is_true() && !options().no_emit.is_true() {
        let files = targets
            .iter()
            .flat_map(|target| &target.target_source_files);
        crate::program::check_before_emit(&files.flatten().copied().collect::<Vec<_>>());
    }
    let mut files = Vec::new();
    let spare_memory = SpareMemory::default();
    // None: it is in `files`.
    let mut results: Vec<Option<EmitResult>> = Vec::with_capacity(targets.len());
    for target in targets {
        let target_files = target.target_source_files.as_deref();
        let result = handle_no_emit_options(target_files);
        if result.is_some() {
            results.push(result);
            continue;
        }
        let options = EmitterOptions {
            spare_memory: spare_memory.clone(),
            ..EmitterOptions::of(target)
        };
        let source_files = get_source_files_to_emit(
            target_files,
            options.force_dts_emit(),
            options.force_js_emit(),
        );
        let no_file = source_files.is_empty();
        results.push(no_file.then(|| combine_emit_results(Vec::new())));
        files.extend(source_files.into_iter().map(|file| (file, options.clone())));
    }
    let mut emitted = emit_with_store(&files)?.into_iter();
    let results = results.into_iter();
    results
        .map(|result| result.or_else(|| emitted.next()))
        .collect()
}

/// What the emit pool did in this process (`emit_pool_counts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EmitPoolCounts {
    /// The JS parts and the whole files whose transforms ran on the pool.
    pub transforms: usize,
    /// The JS outputs that it printed after their transforms on a checker.
    pub js_prints: usize,
    /// The same for the declaration outputs.
    pub declaration_prints: usize,
}

static EMIT_POOL_COUNTS: Mutex<EmitPoolCounts> = Mutex::new(EmitPoolCounts {
    transforms: 0,
    js_prints: 0,
    declaration_prints: 0,
});

fn count_emit(count: impl FnOnce(&mut EmitPoolCounts)) {
    count(
        &mut EMIT_POOL_COUNTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    );
}

/// For tests: they use it to see that the pool ran.
#[must_use]
pub fn emit_pool_counts() -> EmitPoolCounts {
    *EMIT_POOL_COUNTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The body of the Go `wg.Queue` closure in `Program.Emit`.
#[must_use]
pub fn emit_source_file(
    host: &Rc<EmitHost>,
    source_file: Node,
    target: &EmitterOptions,
) -> EmitResult {
    Emitter::new(source_file, target).emit(host, |_| {})
}

// Go: compiler/program.go:1975 CombineEmitResults
pub fn combine_emit_results(results: Vec<EmitResult>) -> EmitResult {
    let mut result = EmitResult::default();
    for emit_result in results {
        if emit_result.emit_skipped {
            result.emit_skipped = true;
        }
        result.diagnostics.extend(emit_result.diagnostics);
        result.emitted_files.extend(emit_result.emitted_files);
        result.source_maps.extend(emit_result.source_maps);
    }
    result
}

// Go: compiler/program.go:2012 HandleNoEmitOptions
// HandleNoEmitOptions mirrors tsc's handleNoEmitOptions.
// PORT: #4407 replaced Go `HandleNoEmitOnError`. This is the plain program
// form, for `Program.Emit`, which passes a nil `emitBuildInfo`, so it has no
// such parameter. The incremental program has its own form
// (`execute::incremental::program`).
pub fn handle_no_emit_options(files: Option<&[Node]>) -> Option<EmitResult> {
    let options = options();
    if !options.no_emit.is_true() {
        if !options.no_emit_on_error.is_true() {
            return None; // NoEmit is false and NoEmitOnError is also false, so we can proceed with normal emit
        }

        let diagnostics = get_diagnostics_of_any_program(
            files,
            true,
            &mut bind_all,
            &mut get_semantic_diagnostics,
            &mut get_global_diagnostics,
            &mut get_declaration_diagnostics,
            // ts#64452: Go `program.(*Program)` holds for the plain program.
            true,
        );
        if diagnostics.is_empty() {
            return None; // NoEmitOnError is enabled, but no diagnostics were found, so we can proceed with emitting
        }
        return Some(EmitResult {
            diagnostics,
            emit_skipped: true,
            ..EmitResult::default()
        });
    }
    if files.is_some() {
        return Some(EmitResult {
            emit_skipped: true,
            ..EmitResult::default()
        });
    }
    Some(EmitResult::default())
}
