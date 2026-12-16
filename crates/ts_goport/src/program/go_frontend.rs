//! The goport program loader: Go tsc config parsing
//! (`tsoptions.GetParsedCommandLineOfConfigFile`), the Go program loader
//! (`compiler.NewProgram`: scanner, parser, module resolution, file order)
//! and the `GoProgram` of the frontend program that it makes.
//!
//! Go: execute/tsc.go:219 (config), tsc.go:307 (host), tsc.go:321 (program).

use super::*;
use crate::diagnostics::Message;
use crate::frontend::bundled;
use crate::frontend::compiler::{
    JsxRuntimeImportSpecifier, LibFile, NewProgram, ProgramOptions, TraceFn,
    find_source_file_from_reference, new_cached_fs_compiler_host, new_program,
    start_default_lib_prefetch, with_loader_state_forgotten,
};
use crate::frontend::module::ModeAwareCache;
use crate::frontend::tsoptions::{
    ParseConfigHost, ParsedCommandLine, get_parsed_command_line_of_config_file,
};
use crate::frontend::tspath::{self, Path};
use crate::frontend::vfs::{Fs, osvfs_fs};
use crate::switch::Threads;
use goport_cell::once::OnceLock;

/// The parts of the frontend program that checker code reads, for every
/// thread. Made once on the loading thread, before any checker exists.
// PORT: Go shares the `*Program` between checker goroutines. `NewProgram`
// has `Rc` and `RefCell` fields, so only its loading thread reads it. The
// maps of its `ProcessedFiles` are behind `Arc`: this shares them.
pub(super) struct GoSharedState {
    /// Go `processedFiles.filesByPath`. It keeps the program files alive.
    files_by_path: Arc<FxHashMap<Path, Arc<SourceFile>>>,
    /// Go `processedFiles.resolvedModules`.
    resolved_modules: Arc<FxHashMap<Path, ModeAwareCache<Arc<ResolvedModule>>>>,
    /// Go `processedFiles.sourceFileMetaDatas`.
    source_file_meta_datas: Arc<FxHashMap<Path, SourceFileMetaData>>,
    /// Go `processedFiles.jsxRuntimeImportSpecifiers`.
    jsx_runtime_import_specifiers: Option<Arc<FxHashMap<Path, JsxRuntimeImportSpecifier>>>,
    /// Go `processedFiles.importHelpersImportSpecifiers`.
    import_helpers_import_specifiers: Option<Arc<FxHashMap<Path, Node>>>,
    /// Keeps the nodes of the two maps above alive.
    _synthetic_imports: Arc<Mutex<crate::ast::NodeMemory>>,
    /// Go `processedFiles.libFiles`.
    lib_files: Arc<FxHashMap<Path, Arc<LibFile>>>,
    /// Go `processedFiles.sourceFilesFoundSearchingNodeModules`.
    source_files_found_searching_node_modules: Arc<FxHashSet<Path>>,
    /// Go `processedFiles.outputFileToProjectReferenceSource`.
    output_file_to_project_reference_source: Option<Arc<FxHashMap<Path, String>>>,
    /// Go `processedFiles.redirectTargetsMap`.
    redirect_targets_map: Option<Arc<FxHashMap<Path, Vec<String>>>>,
    /// Go `projectReferenceFileMapper`.
    project_references: Arc<ProjectReferences>,
    /// Go `Program.hasEmitBlockingDiagnostics`.
    has_emit_blocking_diagnostics: FxHashSet<Path>,
    /// The include processor diagnostics, by file name (Go
    /// `includeProcessor.getDiagnostics(p).fileDiagnostics`). Go builds them
    /// at the first read, and their file format lines read the bound CommonJS
    /// indicator. The loading thread builds them at such a read, or after the
    /// bind that comes before any checker read (`fill_include_diagnostics`).
    include_diagnostics: OnceLock<FxHashMap<&'static str, Vec<Diagnostic>>>,
    /// The frontend `IncludeProcessor::diagnostics_read`: set where Go builds
    /// the include processor diagnostics (`get_include_processor_diagnostics`).
    include_diagnostics_read: Arc<std::sync::atomic::AtomicBool>,
    /// The frontend `IncludeProcessor::program_bound`: set when the bind of
    /// this program ran (`mark_program_bound`).
    program_bound: Arc<std::sync::atomic::AtomicBool>,
    /// Go `Program.knownSymlinks`: set on first use (`known_symlinks`), or
    /// taken from the version that this one was updated from (Go `tryReuse`).
    known_symlinks: OnceLock<Arc<crate::modulespecifiers::symlinks::KnownSymlinks>>,
    /// The loading thread's part of `known_symlinks`, when another thread
    /// can finish it (`SymlinkSeed`, `build_lazy_shared_state`).
    symlink_seed: SymlinkSeedSlot,
    /// Go `Program.opts.TypingsLocation`.
    typings_location: String,
    /// Go `Program.toPath` inputs.
    current_directory: String,
    use_case_sensitive_file_names: bool,
    /// #4712: Go `Program.ContentMapperExtensions` (the extensions of the
    /// command line).
    content_mapper_extensions: Vec<String>,
    /// ts#64581: Go `Program.ContentMapperExtensionRewrites` (the output
    /// extension rewrites of the command line).
    content_mapper_extension_rewrites: Vec<crate::frontend::tspath::ExtensionRewrite>,
    /// #4712: Go `Program.contentMapperOptionDiagnostics`.
    // PORT: `NewProgram` has no field for it, so the program version keeps
    // it (see `GoSharedState::new`).
    content_mapper_option_diagnostics: Vec<Diagnostic>,
}

/// Go `projectReferenceFileMapper` after the load, for every thread.
/// PORT: a thread-safe copy. Go reads `CommonSourceDirectory` of a reference
/// only when it needs it (output names with outDir or declarationDir, the
/// checker for `rewriteRelativeImportExtensions`), and that call records
/// TS6059 errors on the reference. The copy needs the value now, so it reads
/// it without the check (`common_source_directory_unchecked`). The checker's
/// call on the copy marks the reference (`common_source_directory_read`), and
/// the next reader of the reference's errors records them, as Go does from
/// the checker thread.
struct ProjectReferences {
    source_to_project_reference: FxHashMap<Path, Arc<SourceOutputAndProjectReference>>,
    output_dts_to_project_reference: FxHashMap<Path, Arc<SourceOutputAndProjectReference>>,
    /// The entries with a source. Only the load adds entries (Go ts#64519,
    /// projectreferencefilemapper.go:197 resolveSymlink).
    realpath_dts_to_source: FxHashMap<Path, Arc<SourceOutputAndProjectReference>>,
    use_source_of_project_reference: bool,
    /// Go `getResolvedProjectReferences()`.
    resolved: Vec<Option<Arc<ResolvedProjectReference>>>,
}

impl ProjectReferences {
    fn of(p: &NewProgram) -> Self {
        // Go shares one `*ParsedCommandLine` per referenced project, so each
        // is copied once.
        let mut copies: FxHashMap<*const ParsedCommandLine, Arc<ResolvedProjectReference>> =
            FxHashMap::default();
        let mut copy = |parsed: &Rc<ParsedCommandLine>| {
            let copy = copies.entry(Rc::as_ptr(parsed)).or_insert_with(|| {
                Arc::new(ResolvedProjectReference::new(
                    parsed.compiler_options().clone(),
                    parsed.common_source_directory_unchecked(),
                    parsed.common_source_directory_read.clone(),
                ))
            });
            Arc::clone(copy)
        };
        let resolved = p
            .get_resolved_project_references()
            .iter()
            .map(|parsed| parsed.as_ref().map(&mut copy))
            .collect();
        let mut entry =
            |path: &Path, entry: &crate::frontend::tsoptions::SourceOutputAndProjectReference| {
                let parsed = entry
                    .resolved
                    .upgrade()
                    .expect("the referenced project command line is alive");
                let entry = Arc::new(SourceOutputAndProjectReference {
                    source: entry.source.clone(),
                    output_dts: entry.output_dts.clone(),
                    resolved: copy(&parsed),
                });
                (path.clone(), entry)
            };
        let mapper = p.mapper();
        ProjectReferences {
            source_to_project_reference: mapper
                .source_to_project_reference
                .iter()
                .map(|(path, reference)| entry(path, reference))
                .collect(),
            output_dts_to_project_reference: mapper
                .output_dts_to_project_reference
                .iter()
                .map(|(path, reference)| entry(path, reference))
                .collect(),
            realpath_dts_to_source: mapper
                .realpath_dts_to_source
                .borrow()
                .iter()
                .filter_map(|(path, reference)| Some(entry(path, reference.as_ref()?)))
                .collect(),
            use_source_of_project_reference: mapper.use_source_of_project_reference,
            resolved,
        }
    }
}

thread_local! {
    /// The file system of a checker worker thread (Go `host.FS()` without
    /// the cache; the program's `HostFsCache` caches its answers).
    static WORKER_FS: Rc<dyn Fs> = bundled::wrap_fs(osvfs_fs());
}

/// Go `tsc.System` as `ParseConfigHost` (FS and current directory).
struct System {
    fs: Rc<dyn Fs>,
    current_directory: String,
}

impl ParseConfigHost for System {
    fn fs(&self) -> Rc<dyn Fs> {
        self.fs.clone()
    }
    fn get_current_directory(&self) -> String {
        self.current_directory.clone()
    }
}

/// `try_load_with` for the Go frontend.
pub(super) fn try_load_with(
    config_path: &str,
    edit_options: impl FnOnce(&mut CompilerOptions),
    times: &mut CompileTimes,
) -> Result<&'static GoProgram, String> {
    let opts = load_config(config_path, edit_options, times)?;
    // Go: tsc.go:318 startTracingIfNeeded. PORT: the warning goes to stdout
    // (Go `sys.Writer()`) as Go bytes, like `trace_from_sys`. A program
    // version (`try_load_version`) does not trace, as Go tsc starts tracing
    // only here.
    if let Some(warning) = crate::tracing::start_tracing_if_needed(&opts.config, false) {
        let _ = crate::execute::tsc::write_go_output(
            &mut crate::execute::tsc::stdio::CliStdout,
            warning.as_bytes(),
        );
    }
    // Go: tsc.go:321 NewProgram, timed by :320 `parseStart`.
    let parse_start = std::time::Instant::now();
    // No early bind: a caller such as `astdump` reads node flags with no
    // bind.
    let program = install_new_program(opts, false);
    times.parse_time = parse_start.elapsed();
    program
}

/// `try_load_version` (program.rs).
pub(super) fn try_load_version(
    config_path: &str,
    edit_options: impl FnOnce(&mut CompilerOptions),
) -> Result<&'static GoProgram, String> {
    // A new version parses with no current program, like the first load.
    let _scope = crate::core::enter_program(None);
    let cwd = current_directory()?;
    let opts = load_config(config_path, edit_options, &mut CompileTimes::default())?;
    let np = Rc::new(new_program(opts));
    Ok(build_program(&np, Entry::Version, cwd, None))
}

/// `update_program_version` (program.rs).
pub(super) fn update_program_version(
    old: &'static GoProgram,
    changed_file: &str,
) -> (&'static GoProgram, bool) {
    let old_np = FRONTENDS
        .with(|frontends| frontends.borrow().get(&old.id).cloned())
        .expect("the old program version has no frontend on this thread");
    let cwd = state_of(old).cwd.to_string();
    // A new version parses with no current program, like the first load.
    let _scope = crate::core::enter_program(None);
    // PORT: Go watch gives `UpdateProgram` a host whose cache no longer has
    // the changed file. A new cached host over the OS file system reads it
    // again.
    let host_cwd = old_np.host().get_current_directory();
    // #4712: no content mapper project (see `load_config`).
    let host = new_cached_fs_compiler_host(
        &host_cwd,
        bundled::wrap_fs(osvfs_fs()),
        &bundled::lib_path(),
        None,
        Some(trace_from_sys()),
        None,
    );
    let changed_path = crate::frontend::tspath::to_path(
        changed_file,
        &host_cwd,
        old_np.use_case_sensitive_file_names(),
    );
    let (np, _, reused) = old_np.update_program(&changed_path, host, None);
    let np = Rc::new(np);
    (build_program(&np, Entry::Version, cwd, Some(old)), reused)
}

// Go: compiler/program.go:2343 GetSymlinkCache (`get_symlink_cache`)
// PORT: Go builds the cache on first use, on any goroutine. The port
// builds it from the frontend program, which only the loading thread has,
// and keeps a thread-safe copy in the program's shared state. The loading
// thread builds it on first use. A thread seeded from it finishes the
// seed that the loading thread made when it seeded the thread
// (`build_lazy_shared_state`), or finds the cache built.
pub(super) fn known_symlinks() -> Arc<crate::modulespecifiers::symlinks::KnownSymlinks> {
    if let Some(built) = with_go(GoSharedState::built_known_symlinks) {
        return built;
    }
    let id = prog().id;
    let Some(frontend) = FRONTENDS.with(|frontends| frontends.borrow().get(&id).cloned()) else {
        // A seeded thread: the first one finishes the seed, and a thread
        // that asks meanwhile waits for it (`OnceLock::get_or_init`).
        return with_go(|go| finish_symlink_seed(go, SymlinkSeed::finish));
    };
    // PORT: the parallel bind seeds threads while the project host still
    // tracks its file system calls, before Go makes any use of the cache. A
    // Go first use after the host is frozen (project/compilerhost.go:57)
    // makes no tracked calls. So when the frontend has not built its value,
    // the copy is built with the tracking paused, and the frontend's own
    // value is left for its first use (the auto-import registry, which can
    // come before the freeze, as in Go). Else a node_modules/<dependency>
    // Created event marks the project dirty where Go only clones the
    // snapshot (editfuzz3 H3).
    let copy = match frontend.symlink_cache_if_built() {
        Some(built) => built,
        None => {
            let mut built = None;
            frontend
                .host()
                .without_fs_tracking(&mut || built = Some(frontend.build_symlink_cache()));
            Arc::new(built.expect("without_fs_tracking runs its callback"))
        }
    };
    with_go(|go| {
        let built = Arc::clone(go.known_symlinks.get_or_init(|| copy));
        // No thread finishes the seed now: free it and the load's lookups
        // that it keeps.
        go.symlink_seed.discard();
        built
    })
}

/// `known_symlinks` on a seeded thread: the cache, which the first caller
/// makes with `finish` from the loading thread's seed. A caller that comes
/// meanwhile waits for it (`OnceLock::get_or_init`).
fn finish_symlink_seed(
    go: &GoSharedState,
    finish: impl FnOnce(SymlinkSeed) -> crate::modulespecifiers::symlinks::KnownSymlinks,
) -> Arc<crate::modulespecifiers::symlinks::KnownSymlinks> {
    Arc::clone(
        go.known_symlinks
            .get_or_init(|| Arc::new(go.symlink_seed.finish(finish))),
    )
}

/// Makes the shared state values that the current program makes on first
/// use (`known_symlinks`) ready for a thread seeded from this one
/// (`WorkerSeed`), when this thread loaded the program: a seeded thread
/// cannot read the frontend program. For the symlink cache, that is its
/// seed (`SymlinkSeed`), which makes no file system call, so a program that
/// never uses the cache makes none of its `realpath` calls, as in Go. Where
/// a seed cannot be finished on another thread (`SymlinkSeed::of`), the
/// cache itself. Does nothing on another thread, which was seeded after
/// this, or for an alias resolver program.
// PERF (syscut1): the cache took 62 `realpath` calls (open, readlink,
// close) in a VS Code `--noEmit` check, where Go makes none.
pub(super) fn build_lazy_shared_state() {
    if cfg!(target_family = "wasm") {
        return;
    }
    let id = prog().id;
    let Some(frontend) = FRONTENDS.with(|frontends| frontends.borrow().get(&id).cloned()) else {
        return;
    };
    if !with_go(GoSharedState::is_without_symlinks) {
        return;
    }
    match SymlinkSeed::of(&frontend) {
        Some(seed) => with_go(|go| go.symlink_seed.set(SeedState::Ready(seed))),
        None => {
            let _ = known_symlinks();
        }
    }
}

/// Runs `start`, which seeds checker threads and gives them work, and makes
/// the seed of the symlink cache after it. A thread that needs the cache
/// before that waits for the seed (`SymlinkSeedSlot::finish`), so `start` must
/// not wait for a checker thread.
// PERF: the first check waits for `start`. Few checks need the symlinks, and
// their seed takes 4 ms for VS Code.
pub(super) fn with_later_symlink_seed<R>(start: impl FnOnce() -> R) -> R {
    /// After a panic of the loading thread, no thread waits for the seed.
    struct NoSeed;
    impl Drop for NoSeed {
        fn drop(&mut self) {
            with_go(|go| {
                if matches!(*go.symlink_seed.lock(), SeedState::Coming) {
                    let text = "the loading thread made no symlink cache seed";
                    let panic = PanicCopy::Text(text.to_string());
                    go.symlink_seed.set(SeedState::Panicked(panic));
                }
            });
        }
    }
    let frontend = super::loading_thread_frontend().filter(|frontend| {
        !cfg!(target_family = "wasm")
            && SymlinkSeed::is_possible(frontend)
            && with_go(GoSharedState::is_without_symlinks)
    });
    let Some(frontend) = frontend else {
        return start();
    };
    with_go(|go| go.symlink_seed.set(SeedState::Coming));
    let _no_seed = NoSeed;
    let result = start();
    if let Some(seed) = SymlinkSeed::of(&frontend) {
        with_go(|go| go.symlink_seed.set(SeedState::Ready(seed)));
    }
    result
}

/// The symlink cache seed of a program (`SymlinkSeed`), until the first
/// thread that uses the cache takes it to finish it (`finish`). A seed that
/// no thread finishes (the loading thread built the cache itself, or no
/// thread used it) frees with the load's lookups that it keeps on the free
/// thread (`SymlinkSeed::free`): when the cache is built (`discard`), or
/// when the program's shared state drops.
// PORT: not in Go (see `SymlinkSeed`).
#[derive(Default)]
pub(super) struct SymlinkSeedSlot {
    state: std::sync::Mutex<SeedState>,
    /// The state is not `SeedState::Coming` any more.
    came: std::sync::Condvar,
}

#[derive(Default)]
enum SeedState {
    /// The loading thread made no seed yet, or the seed is gone: a thread
    /// finished it, or the loading thread built the cache.
    #[default]
    Empty,
    /// The loading thread makes the seed soon (`with_later_symlink_seed`).
    Coming,
    Ready(SymlinkSeed),
    /// The finish of the seed panicked, and this is a copy of its payload.
    /// The seed is gone, so each later user of the cache raises it again.
    Panicked(PanicCopy),
}

impl SymlinkSeedSlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, SeedState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// True when the loading thread made the seed or makes it soon: it is
    /// here, it is coming, or its finish panicked.
    fn is_set(&self) -> bool {
        !matches!(*self.lock(), SeedState::Empty)
    }

    fn set(&self, state: SeedState) {
        *self.lock() = state;
        self.came.notify_all();
    }

    /// The symlink cache: the seed finished with `finish`, for the first
    /// thread that uses the cache. When `finish` panics, its panic goes on,
    /// and each later caller raises a copy of it: the seed is gone, and the
    /// first panic is the cause.
    fn finish(
        &self,
        finish: impl FnOnce(SymlinkSeed) -> crate::modulespecifiers::symlinks::KnownSymlinks,
    ) -> crate::modulespecifiers::symlinks::KnownSymlinks {
        let seed = {
            let mut state = self
                .came
                .wait_while(self.lock(), |state| matches!(state, SeedState::Coming))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match std::mem::take(&mut *state) {
                SeedState::Ready(seed) => seed,
                SeedState::Panicked(panic) => {
                    let again = panic.copy();
                    *state = SeedState::Panicked(panic);
                    drop(state);
                    again.raise()
                }
                SeedState::Empty | SeedState::Coming => {
                    drop(state);
                    panic!(
                        "the loading thread made the symlink cache seed (`build_lazy_shared_state`)"
                    )
                }
            }
        };
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| finish(seed))) {
            Ok(symlinks) => symlinks,
            Err(payload) => {
                *self.lock() = SeedState::Panicked(PanicCopy::of(&*payload));
                std::panic::resume_unwind(payload)
            }
        }
    }

    /// Lets go of the seed (`SymlinkSeed::free`): the cache is built.
    fn discard(&self) {
        let state = std::mem::take(&mut *self.lock());
        if let SeedState::Ready(seed) = state {
            seed.free();
        }
    }
}

impl Drop for SymlinkSeedSlot {
    fn drop(&mut self) {
        self.discard();
    }
}

/// A copy of the payload of a panic that more than one thread or job reports
/// (`SymlinkSeedSlot::finish`, `program::NEW_CHECKER_PANIC`): a Go panic
/// (`GoPanic`), so that the run ends as Go ends it whoever reports it, or
/// the text of any other panic.
pub(super) enum PanicCopy {
    Go(crate::core::GoPanic),
    Text(String),
}

impl PanicCopy {
    pub(super) fn of(payload: &(dyn std::any::Any + Send)) -> Self {
        if let Some(panic) = payload.downcast_ref::<crate::core::GoPanic>() {
            return PanicCopy::Go(crate::core::GoPanic {
                message: panic.message.clone(),
                repanicked: panic.repanicked,
                recovered_before: panic.recovered_before.clone(),
                fault_address: panic.fault_address,
                location: panic.location,
            });
        }
        let text = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            // The text that Rust prints for any other payload.
            .unwrap_or_else(|| "Box<dyn Any>".to_string());
        PanicCopy::Text(text)
    }

    pub(super) fn copy(&self) -> Self {
        match self {
            PanicCopy::Go(panic) => PanicCopy::of(panic),
            PanicCopy::Text(text) => PanicCopy::Text(text.clone()),
        }
    }

    pub(super) fn into_payload(self) -> Box<dyn std::any::Any + Send> {
        match self {
            PanicCopy::Go(panic) => Box::new(panic),
            PanicCopy::Text(text) => Box::new(text),
        }
    }

    fn raise(self) -> ! {
        match self {
            PanicCopy::Go(panic) => std::panic::panic_any(panic),
            PanicCopy::Text(text) => std::panic::panic_any(text),
        }
    }
}

/// The loading thread's part of the symlink cache
/// (`NewProgram::symlink_cache_seed`), and what a resolver of the program
/// needs, so that the thread that first uses the cache finishes it with its
/// own resolver (`finish`).
// PORT: not in Go, where any goroutine reads the program (see
// `known_symlinks`).
pub(super) struct SymlinkSeed {
    seed: crate::frontend::compiler::SymlinkCacheSeed,
    options: crate::options::CompilerOptions,
    typings_location: String,
    project_name: String,
    current_directory: String,
    /// The lookups of the program's host (Go `p.Host().FS()`, a
    /// `cachedvfs`) that another thread can read. `None` when it has none
    /// (see `of`).
    stats: Option<crate::frontend::compiler::HostStatCache>,
    threads: Threads,
}

impl SymlinkSeed {
    /// Whether `of` gives a seed.
    fn is_possible(frontend: &NewProgram) -> bool {
        let options = frontend.options();
        frontend.host().is_plain_os_fs()
            && frontend.get_resolved_project_references().is_empty()
            && frontend.content_mapper_extensions().is_empty()
            && !(options.get_emit_declarations() && !options.no_emit.is_true())
    }

    /// The seed of `frontend`. `None` where the loading thread builds the
    /// cache itself: a host that does not show the plain OS file system (a
    /// new resolver of another thread would not see its files), project
    /// references and content mappers (the program resolver's host maps
    /// files that the OS file system does not show), and a program that
    /// emits declarations, which uses the cache.
    ///
    /// A load with no parse workers leaves its lookups only in the host's
    /// `CachedFs`, which only the loading thread reads. These are
    /// `--singleThreaded` (`FilesParser::parse` starts no workers; its one
    /// checker has a thread of its own), and the loads where
    /// `parse_workers_enabled` is false: a thread budget of 1 CPU,
    /// `GOPORT_PARSE_THREADS=0` and a load inside another load's prefetch.
    /// Its seed has none, so the finish makes the lookups that it needs
    /// (`HostStatCache::empty`). This is nearer to Go, which builds the
    /// cache on first use in every mode (program.go:2330 `GetSymlinkCache`).
    // PERF (followups66): the eager build of a `--singleThreaded` VS Code
    // `--noEmit` check made 61 more readlink calls than the default mode.
    fn of(frontend: &NewProgram) -> Option<Self> {
        use crate::frontend::compiler::HostStatCache;
        let stats = frontend
            .host()
            .stat_cache()
            .map(HostStatCache::Build)
            .or_else(|| frontend.load_stats.take());
        if !Self::is_possible(frontend) {
            if let Some(stats) = stats {
                stats.free();
            }
            return None;
        }
        Some(SymlinkSeed {
            seed: frontend.symlink_cache_seed(),
            options: frontend.options().clone(),
            typings_location: frontend.get_global_typings_cache_location(),
            project_name: frontend.opts.project_name.clone(),
            current_directory: frontend.host().get_current_directory(),
            stats,
            threads: Threads::default(),
        })
    }

    /// Lets go of a seed that no thread finishes (`SymlinkSeedSlot::discard`):
    /// the loading thread built the cache itself, or the program's tables
    /// dropped with the seed unused. A seed with lookups goes to the free
    /// thread (`drop_in_background`). A load's lookups
    /// (`HostStatCache::Load`) come only from a load with parse workers,
    /// which started that thread. A seed with no lookups (a load with no
    /// parse workers, see `of`) is small and drops here, so that run starts
    /// no thread for it.
    ///
    /// In `tsc -b` the seed holds only a reference to the build host's
    /// lookups (`HostStatCache::Build`), and the host keeps them for the
    /// whole build. The seed goes to the free thread too, and only the seed
    /// and that reference free there (`HostStatCache::free` drops a `Build`
    /// in place). The orchestrator releases a task's program when the task
    /// is built (`release_task_program`). The tables drop then, or when the
    /// last checker thread that holds them ends.
    fn free(self) {
        if self.stats.is_some() {
            crate::execute::build::build_task::drop_in_background(self);
        }
    }

    /// The symlink cache: the seed finished with a new resolver of the
    /// program on the OS file system of this thread, with the lookups of
    /// the host (Go `newResolver`, program.go:191, on the host's
    /// `cachedvfs`).
    fn finish(self) -> crate::modulespecifiers::symlinks::KnownSymlinks {
        use crate::frontend::module::{ResolutionHost, ResolverOptions, new_resolver};
        struct OsHost {
            fs: Rc<dyn Fs>,
            current_directory: String,
        }
        impl ResolutionHost for OsHost {
            fn fs(&self) -> &dyn Fs {
                &*self.fs
            }
            fn get_current_directory(&self) -> &str {
                &self.current_directory
            }
        }
        // The finish's own lookups, when the host has none that this thread
        // can read, are few: they drop here with the resolver.
        let stats = self.stats.clone();
        let resolver = new_resolver(ResolverOptions {
            host: Some(Rc::new(OsHost {
                fs: Rc::new(crate::frontend::compiler::HostStatFs::new(
                    self.stats
                        .unwrap_or_else(crate::frontend::compiler::HostStatCache::empty),
                )),
                current_directory: self.current_directory,
            })),
            compiler_options: Some(Arc::new(self.options)),
            typings_location: self.typings_location,
            project_name: self.project_name,
            extra_extensions: Vec::new(),
            package_json_cache: None,
        });
        let symlinks = self.seed.finish(|dep, package_json_name| {
            resolver.resolve_package_directory(
                dep,
                package_json_name,
                crate::options::RESOLUTION_MODE_COMMON_JS,
                None,
            )
        });
        drop(resolver);
        if let Some(stats) = stats {
            stats.free();
        }
        symlinks
    }
}

/// `new_program_version` (program.rs).
pub(super) fn new_program_version(
    np: &Rc<NewProgram>,
    previous: Option<&'static GoProgram>,
) -> &'static GoProgram {
    // `build_program` makes the new version current for its state.
    let _scope = crate::core::enter_program(None);
    // The path keys of the frontend program are made against the host's
    // current directory, as the loader made them (`NewProgram::to_path`).
    build_program(
        np,
        Entry::Version,
        np.host().get_current_directory(),
        previous,
    )
}

/// Builds the include processor diagnostics of `p`, the current program,
/// where Go first reads them (`GetProgramDiagnostics`), or after the bind
/// that comes before any checker read (`create_checkers`, and the bind of a
/// project version). Does nothing when they are built.
pub(super) fn fill_include_diagnostics(p: &NewProgram) {
    with_go(|go| go.fill_include_diagnostics(p));
}

// Go: compiler/program.go:146 FileExists (the Go frontend program)
// PORT: the loading thread asks the program host (with its cache). Another
// thread (a checker worker) cannot read that cache. It asks the program's
// thread-safe cache (Go `cachedvfs.FS`, compiler/host.go:49), which asks
// this thread's copy of the file system on a miss. Module specifier
// generation probes the same paths for many types (`tryGetAnyFileFromPath`):
// realworld3 lexical made 8.6M uncached stat calls, Go 8,768.
pub(super) fn file_exists(path: &str) -> bool {
    let id = prog().id;
    if let Some(go) = FRONTENDS.with(|frontends| frontends.borrow().get(&id).cloned()) {
        return go.file_exists(path);
    }
    super::with_tables(|tables| {
        tables
            .host_fs_cache
            .file_exists(path, || WORKER_FS.with(|fs| fs.file_exists(path)))
    })
}

/// The process current directory, normalized. The error is Go's
/// `os.Getwd` text (`*os.SyscallError` "getwd: <errno text>").
fn current_directory() -> Result<String, String> {
    let cwd = crate::frontend::vfs::os_current_dir()
        .map_err(|e| format!("getwd: {}", crate::fswatch::syscall::io_error_text(&e)))?;
    Ok(tspath::normalize_path(&cwd))
}

/// Go tsc config parsing and compiler host (tsc.go:213 and :293): the
/// program options of a load. It records the config time in `times`.
fn load_config(
    config_path: &str,
    edit_options: impl FnOnce(&mut CompilerOptions),
    times: &mut CompileTimes,
) -> Result<ProgramOptions, String> {
    let cwd = current_directory()?;
    // Go: sys.FS() is bundled.WrapFS(osvfs.FS()).
    let fs = bundled::wrap_fs(osvfs_fs());
    let mut config_abs = tspath::resolve_path(&cwd, &[config_path]);
    // Go tsc `-p <dir>` reads `<dir>/tsconfig.json`.
    if fs.directory_exists(&config_abs) {
        config_abs = tspath::combine_paths(&config_abs, &["tsconfig.json"]);
    }

    // Go: tsc.go:219 GetParsedCommandLineOfConfigFilePath with the command line
    // options. PORT: the command line raw map only marks explicit nulls,
    // and the command line here has none, so it is nil.
    let mut command_line_options = CompilerOptions::default();
    edit_options(&mut command_line_options);
    let sys = System {
        fs: fs.clone(),
        current_directory: cwd.clone(),
    };
    let config_start = std::time::Instant::now();
    let (config, errors) = get_parsed_command_line_of_config_file(
        &config_abs,
        Some(&command_line_options),
        None,
        &sys,
        None,
    );
    times.config_time = config_start.elapsed();
    if !errors.is_empty() {
        // Go reports these unrecoverable errors and exits.
        let messages: Vec<String> = errors
            .iter()
            .map(|d| {
                format!(
                    "error TS{}: {}",
                    d.code,
                    d.localize(&crate::locale::DEFAULT)
                )
            })
            .collect();
        return Err(messages.join("\n"));
    }
    let config = config.ok_or_else(|| format!("cannot parse {config_abs}"))?;
    // PERF: the default lib and root file parses start now, before the
    // host and the loader exist (`start_default_lib_prefetch`).
    start_default_lib_prefetch(
        &config,
        &cwd,
        fs.use_case_sensitive_file_names(),
        &bundled::lib_path(),
        true,
    );

    // Go: tsc.go:307 NewCachedFSCompilerHost, tsc.go:321 NewProgram.
    // #4712: the last argument is Go `contentMapperProject` (tsc.go:303
    // `getContentMapperProject(tsc.NewContentMapperHost(ctx, sys, options),
    // config)`).
    // PORT: Go makes a content mapper host only with `runExternalCode`, and
    // the host spawns the mapper processes through `sys.Spawn`. The port has
    // no OS spawner here, so the host has no content mapper project: Go's
    // value without `runExternalCode`. A content-mapped file then fails its
    // transform with `ErrProjectUnavailable`, as in Go without that option.
    let host = new_cached_fs_compiler_host(
        &cwd,
        fs,
        &bundled::lib_path(),
        None,
        Some(trace_from_sys()),
        None,
    );
    Ok(ProgramOptions {
        host,
        config: Rc::new(config),
        use_source_of_project_reference: false,
        single_threaded: Tristate::Unknown,
        typings_location: String::new(),
        project_name: String::new(),
        create_module_resolver: None,
        skip_module_resolution: false,
    })
}

/// Go `compiler.NewProgram` for a config that is already parsed. It installs
/// the program for the process. Call it once. With `early_bind` the files
/// start to bind here (`program::start_early_bind`).
pub(super) fn install_new_program(
    opts: ProgramOptions,
    early_bind: bool,
) -> Result<&'static GoProgram, String> {
    let cwd = current_directory()?;
    // PERF: the program of a one-program process is never freed, so its
    // loader state is not freed either (`with_loader_state_forgotten`). The
    // forgotten clone keeps the program when `FRONTENDS` drops at process
    // exit, so the exit does not free it either.
    let new_program = Rc::new(with_loader_state_forgotten(|| new_program(opts)));
    std::mem::forget(Rc::clone(&new_program));
    Ok(build_program(
        &new_program,
        Entry::Only { early_bind },
        cwd,
        None,
    ))
}

/// How `build_program` makes a program known.
enum Entry {
    /// The program of a one-program process (`core::set_prog`). With
    /// `early_bind` its files start to bind (`program::start_early_bind`).
    Only { early_bind: bool },
    /// A program version of a multi-program process
    /// (`core::register_program_version`). The caller parses and builds it
    /// inside `core::enter_program(None)`.
    Version,
}

/// Makes the `GoProgram` of `np` with its state. `cwd` is the current
/// directory of the process. `previous` is the version that `np` was updated
/// from, if it is still loaded; the new version shares what Go `ReuseProgram`
/// keeps (`GoSharedState::new`).
fn build_program(
    np: &Rc<NewProgram>,
    entry: Entry,
    cwd: String,
    previous: Option<&'static GoProgram>,
) -> &'static GoProgram {
    let one_program = matches!(entry, Entry::Only { .. });
    let checks_as_go = || {
        crate::effect::rulerunner::depends_on_split(np.options()) || !super::has_files_to_share(np)
    };
    // PERF (serialgap1): the checker split of a one-program process runs
    // beside the rest of the load and the bind (`start_checker_associations`).
    if one_program {
        if crate::fast_mode::enabled() && checks_as_go() {
            crate::fast_mode::turn_off();
        }
        super::ls_program::start_checker_associations(np);
    }
    let previous = previous.and_then(previous_version);
    let previous = previous.as_ref().map(|(np, tables)| (&**np, &**tables));
    note_published_paths(np, previous.map(|(old, _)| old));
    let program: &'static GoProgram = Box::leak(Box::new(GoProgram {
        id: next_program_id(),
        options: crate::program::intern_compiler_options(np.options()),
        state: OnceLock::new(),
        checks_as_go: Default::default(),
    }));
    FRONTENDS.with(|frontends| {
        let old = frontends.borrow_mut().insert(program.id, Rc::clone(np));
        assert!(old.is_none(), "program {} already loaded", program.id);
    });
    match entry {
        Entry::Only { early_bind } => {
            set_prog(program);
            if early_bind {
                super::start_early_bind(np.source_files());
            }
        }
        Entry::Version => register_program_version(program),
    }
    // The state is made with the program current, like the lazy Go reads
    // that it replaces.
    let _scope = (!one_program).then(|| crate::core::enter_program(Some(program)));
    let program_state = ProgramState {
        cwd: intern_program_str(&cwd),
        use_case_sensitive_file_names: osvfs_fs().use_case_sensitive_file_names(),
        common_source_directory: Some(intern_program_str(&common_source_directory_of(np))),
        alias_resolver: false,
        tables: TablesSlot::new(tables_of(np, previous), one_program),
    };
    assert!(program.state.set(program_state).is_ok());
    if !one_program && crate::fast_mode::store() && checks_as_go() {
        crate::fast_mode::check_as_go(program);
    }
    program
}

/// Notes the path of each file of `np` that `old`, the program that `np` was
/// updated from, does not have: the next parse of the path on this thread is
/// a freeable file (`ast::freeable_path`).
fn note_published_paths(np: &NewProgram, old: Option<&NewProgram>) {
    if !crate::ast::free_file_versions() {
        return;
    }
    let old = old.map_or(&[][..], |old| old.source_files());
    for (i, file) in np.source_files().iter().enumerate() {
        if !old.get(i).is_some_and(|old| Arc::ptr_eq(old, file)) {
            crate::ast::note_published_path(file.path());
        }
    }
}

/// The frontend program and the tables of `old`, or None when this thread
/// did not load it or when it is released.
fn previous_version(old: &'static GoProgram) -> Option<(Rc<NewProgram>, Arc<VersionTables>)> {
    let np = FRONTENDS.with(|frontends| frontends.borrow().get(&old.id).cloned())?;
    let TablesSlot::Version(slot) = &old.state.get()?.tables else {
        return None;
    };
    let tables = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    Some((np, tables))
}

/// The tables of `np`. `previous` is the version that `np` was updated from.
fn tables_of(np: &NewProgram, previous: Option<(&NewProgram, &VersionTables)>) -> VersionTables {
    let previous_go = previous.and_then(|(old, tables)| Some((old, tables.go.as_ref()?)));
    let mut tables = VersionTables {
        go: Some(GoSharedState::new(np, previous_go)),
        ..VersionTables::new(np.source_files().iter().map(|file| file.root).collect())
    };
    // Go: compiler/program.go:360 ReuseProgram keeps `processedFiles`, so
    // the new program keeps the resolver and the package.json lookups of
    // module specifier generation in its cache (program.go:168-185).
    if let Some((old, old_tables)) = previous
        && let (Some(resolver), Some(old_resolver)) = (&np.resolver, &old.resolver)
        && Rc::ptr_eq(resolver, old_resolver)
    {
        tables.package_json_cache = Arc::clone(&old_tables.package_json_cache);
    }
    tables
}

// Go: compiler/program.go:1836 CommonSourceDirectory.
// PORT: Go computes it on first use, and `checkSourceFilesBelongToPath`
// then adds include diagnostics. Go uses it first either in
// `verifyCompilerOptions`, which the frontend program has already run, or
// during emit, after the program diagnostics are reported. So the value is
// computed when the program is built, without the check, which adds
// nothing.
fn common_source_directory_of(p: &NewProgram) -> String {
    let files = &p.processed_files;
    crate::frontend::outputpaths::get_common_source_directory(
        p.options(),
        || {
            files
                .files
                .iter()
                .filter(|file| {
                    p.source_file_may_be_emitted(file, false) && !file.is_declaration_file
                })
                .map(|file| file.file_name().to_string())
                .collect()
        },
        &p.get_current_directory(),
        p.use_case_sensitive_file_names(),
        None,
    )
}

// Go: compiler/program.go:857 collectContentMapperOptionDiagnostics (#4712)
// PORT: returns the list; Go sets `p.contentMapperOptionDiagnostics`.
fn collect_content_mapper_option_diagnostics(p: &NewProgram) -> Vec<Diagnostic> {
    // Go: compiler/program.go:159 ContentMapperProject
    let Some(project) = p.host().content_mapper_project() else {
        return Vec::new();
    };
    let option_diagnostics = project.diagnostics();
    option_diagnostics
        .iter()
        .map(|diagnostic| {
            let (file, loc) =
                crate::frontend::tsoptions::get_content_mapper_option_diagnostic_location(
                    Some(p.command_line().as_ref()),
                    &diagnostic.mapper,
                    &diagnostic.path,
                );
            crate::ast::new_external_diagnostic(
                file,
                loc,
                &diagnostic.source,
                crate::diagnostics::Category::Error,
                diagnostic.code,
                &diagnostic.message_text,
            )
        })
        .collect()
}

/// Go `getTraceFromSys` (tsc.go:280) with no testing hooks:
/// `tsc.GetTraceWithWriterFromSys` (tsc/emit.go:20) writes each localized
/// trace message and a newline to `sys.Writer()`, which is stdout.
fn trace_from_sys() -> TraceFn {
    Rc::new(|msg: &'static Message, args: Vec<String>| {
        let text = format_message(msg, &args);
        // PORT: `text` is in the port form (see
        // `scanner_util::GO_STRING_MARKER`); stdout gets its Go bytes.
        let _ = crate::execute::tsc::write_go_output(
            &mut crate::execute::tsc::stdio::CliStdout,
            format!("{text}\n").as_bytes(),
        );
    })
}

impl GoSharedState {
    /// The shared state of `p`. `previous` is the frontend program and the
    /// shared state of the version that `p` was updated from. The include
    /// processor diagnostics come later (`fill_include_diagnostics`).
    fn new(p: &NewProgram, previous: Option<(&NewProgram, &GoSharedState)>) -> Self {
        let files = &p.processed_files;
        let project_references = match previous {
            Some((old, shared))
                if files
                    .project_reference_file_mapper
                    .as_ref()
                    .zip(old.project_reference_file_mapper.as_ref())
                    .is_some_and(|(mapper, old)| Rc::ptr_eq(mapper, old)) =>
            {
                Arc::clone(&shared.project_references)
            }
            _ => Arc::new(ProjectReferences::of(p)),
        };
        // Go `ReuseProgram`: `p` replaced files of the old program in place,
        // and shares its resolutions.
        let reused = previous
            .filter(|(old, _)| Arc::ptr_eq(&files.resolved_modules, &old.resolved_modules))
            .map(|(_, shared)| shared);
        // #4712: Go `NewProgram` collects the content mapper option
        // diagnostics (`collectContentMapperOptionDiagnostics`), and
        // `ReuseProgram` clones the list of the program it reuses.
        let content_mapper_option_diagnostics = match reused {
            Some(old) => old.content_mapper_option_diagnostics.clone(),
            None => collect_content_mapper_option_diagnostics(p),
        };
        // Go `ReuseProgram` takes the old program's symlink cache when it is
        // built (`tryReuse`, program.go:415).
        // PORT: the shared copy can be built while the frontend's own value
        // is not (`known_symlinks` builds it with the fs tracking paused, H3).
        let known_symlinks = reused
            .and_then(|old| old.known_symlinks.get())
            .map_or_else(OnceLock::new, |built| OnceLock::from(Arc::clone(built)));
        Self {
            files_by_path: Arc::clone(&files.files_by_path),
            resolved_modules: Arc::clone(&files.resolved_modules),
            source_file_meta_datas: Arc::clone(&files.source_file_meta_datas),
            jsx_runtime_import_specifiers: files.jsx_runtime_import_specifiers.clone(),
            import_helpers_import_specifiers: files.import_helpers_import_specifiers.clone(),
            _synthetic_imports: Arc::clone(&files.synthetic_imports),
            lib_files: Arc::clone(&files.lib_files),
            source_files_found_searching_node_modules: Arc::clone(
                &files.source_files_found_searching_node_modules,
            ),
            output_file_to_project_reference_source: files
                .output_file_to_project_reference_source
                .clone(),
            redirect_targets_map: files.redirect_targets_map.clone(),
            project_references,
            has_emit_blocking_diagnostics: p.has_emit_blocking_diagnostics.clone(),
            include_diagnostics: OnceLock::new(),
            include_diagnostics_read: Arc::clone(&p.include_processor.diagnostics_read),
            program_bound: Arc::clone(&p.include_processor.program_bound),
            known_symlinks,
            symlink_seed: SymlinkSeedSlot::default(),
            typings_location: p.get_global_typings_cache_location(),
            // The directory of the program's path keys (`NewProgram::to_path`).
            current_directory: p.host().get_current_directory(),
            use_case_sensitive_file_names: p.use_case_sensitive_file_names(),
            // #4712
            content_mapper_extensions: p.command_line().content_mapper_extensions(),
            // ts#64581
            content_mapper_extension_rewrites: p.content_mapper_extension_rewrites().to_vec(),
            content_mapper_option_diagnostics,
        }
    }

    // Go: compiler/program.go:2130 GetSourceFileByPath
    pub(super) fn get_source_file_by_path(&self, path: &Path) -> Node {
        self.files_by_path
            .get(path)
            .map_or(Node::NIL, |file| file.root)
    }

    // Go: compiler/program.go:2115 getSourceFileWithRedirect
    pub(super) fn get_source_file_with_redirect(&self, file_name: &str, path: &Path) -> Node {
        let file = self.get_source_file_by_path(path);
        if file.is_nil()
            && let Some(redirect) = self.get_parse_file_redirect(file_name)
        {
            return self.get_source_file_by_path(&self.to_path(redirect));
        }
        file
    }

    // Go: compiler/program.go:276 GetSourceFileFromReference
    pub(super) fn get_source_file_from_reference(&self, origin: Node, r: &FileReference) -> Node {
        find_source_file_from_reference(
            source_file_info(origin).file_name(),
            r,
            options(),
            &self.content_mapper_extensions,
            self.use_case_sensitive_file_names,
            |file_name| {
                let file = self.get_source_file_with_redirect(file_name, &self.to_path(file_name));
                file.is_some().then_some(file)
            },
        )
        .unwrap_or(Node::NIL)
    }

    // Go: compiler/program.go:1776 GetSourceFileMetaData
    pub(super) fn get_source_file_meta_data(&self, path: &Path) -> &SourceFileMetaData {
        static MISSING: SourceFileMetaData = SourceFileMetaData {
            package_json_type: String::new(),
            package_json_directory: String::new(),
            implied_node_format: ModuleKind::NONE,
        };
        self.source_file_meta_datas.get(path).unwrap_or(&MISSING)
    }

    // Go: compiler/program.go:1817 IsSourceFileDefaultLibrary
    pub(super) fn is_source_file_default_library(&self, path: &Path) -> bool {
        self.lib_files.contains_key(path)
    }

    // Go: compiler/program.go:550 ContentMapperExtensions (#4712)
    pub(super) fn content_mapper_extensions(&self) -> &[String] {
        &self.content_mapper_extensions
    }

    // Go: compiler/program.go:552 ContentMapperExtensionRewrites (ts#64581)
    pub(super) fn content_mapper_extension_rewrites(
        &self,
    ) -> &[crate::frontend::tspath::ExtensionRewrite] {
        &self.content_mapper_extension_rewrites
    }

    /// Go `Program.contentMapperOptionDiagnostics` (#4712).
    pub(super) fn content_mapper_option_diagnostics(&self) -> &[Diagnostic] {
        &self.content_mapper_option_diagnostics
    }

    // Go: compiler/program.go:207 GetSourceOfProjectReferenceIfOutputIncluded
    // (the map lookup; the caller falls back to the file name)
    pub(super) fn get_source_of_project_reference_if_output_included(
        &self,
        path: &Path,
    ) -> Option<&str> {
        let sources = self.output_file_to_project_reference_source.as_ref()?;
        sources.get(path).map(String::as_str)
    }

    // Go: compiler/projectreferencefilemapper.go:78 getProjectReferenceFromSource
    pub(super) fn get_project_reference_from_source(
        &self,
        path: &Path,
    ) -> Option<Arc<SourceOutputAndProjectReference>> {
        self.project_references
            .source_to_project_reference
            .get(path)
            .cloned()
    }

    // Go: compiler/projectreferencefilemapper.go:82 getProjectReferenceFromOutputDts
    pub(super) fn get_project_reference_from_output_dts(
        &self,
        path: &Path,
    ) -> Option<Arc<SourceOutputAndProjectReference>> {
        self.project_references
            .output_dts_to_project_reference
            .get(path)
            .cloned()
    }

    // Go: compiler/projectreferencefilemapper.go:86 isSourceFromProjectReference
    pub(super) fn is_source_from_project_reference(&self, path: &Path) -> bool {
        let references = &*self.project_references;
        references.use_source_of_project_reference
            && references.source_to_project_reference.contains_key(path)
    }

    // Go: compiler/program.go:232 GetRedirectForResolution
    // Go: compiler/projectreferencefilemapper.go:107 getRedirectForResolution
    pub(super) fn get_redirect_for_resolution(
        &self,
        path: &Path,
    ) -> Option<&Arc<ResolvedProjectReference>> {
        let references = &*self.project_references;
        references
            // Check if outputdts of source file from project reference
            .source_to_project_reference
            .get(path)
            // Source file from project reference
            .or_else(|| references.output_dts_to_project_reference.get(path))
            .or_else(|| references.realpath_dts_to_source.get(path))
            .map(|reference| &reference.resolved)
    }

    // Go: compiler/program.go:164 GetGlobalTypingsCacheLocation
    pub(super) fn get_global_typings_cache_location(&self) -> &str {
        &self.typings_location
    }

    // Go: compiler/program.go:246 GetResolvedProjectReferences
    pub(super) fn get_resolved_project_references(
        &self,
    ) -> Vec<Option<Arc<ResolvedProjectReference>>> {
        self.project_references.resolved.clone()
    }

    /// The copy of Go `Program.GetSymlinkCache` when it is built
    /// (`known_symlinks`).
    fn built_known_symlinks(
        &self,
    ) -> Option<Arc<crate::modulespecifiers::symlinks::KnownSymlinks>> {
        self.known_symlinks.get().cloned()
    }

    /// Whether there is no symlink cache and no seed of it.
    fn is_without_symlinks(&self) -> bool {
        self.known_symlinks.get().is_none() && !self.symlink_seed.is_set()
    }

    // Go: compiler/program.go:237 GetParseFileRedirect
    // Go: compiler/projectreferencefilemapper.go:45 getParseFileRedirect
    // PORT: after the load, so `getSourceToDtsIfSymlink` only reads
    // `realpathDtsToSource`. None is the Go "".
    // PERF: with no project reference entries there is no redirect, and
    // the path is not made.
    pub(super) fn get_parse_file_redirect(&self, file_name: &str) -> Option<&str> {
        let references = &*self.project_references;
        let redirect = if references.use_source_of_project_reference {
            // Map to source file from project reference
            if references.output_dts_to_project_reference.is_empty()
                && references.realpath_dts_to_source.is_empty()
            {
                return None;
            }
            let path = self.to_path(file_name);
            let source = references
                .output_dts_to_project_reference
                .get(&path)
                .or_else(|| references.realpath_dts_to_source.get(&path))?;
            source.source.as_str()
        } else {
            // Map to dts file from project reference
            if references.source_to_project_reference.is_empty() {
                return None;
            }
            references
                .source_to_project_reference
                .get(&self.to_path(file_name))?
                .output_dts
                .as_str()
        };
        (!redirect.is_empty()).then_some(redirect)
    }

    // Go: compiler/program.go:2102 toPath
    fn to_path(&self, file_name: &str) -> Path {
        tspath::to_path(
            file_name,
            &self.current_directory,
            self.use_case_sensitive_file_names,
        )
    }

    // Go: compiler/program.go:199 GetRedirectTargets
    pub(super) fn get_redirect_targets(&self, path: &Path) -> Vec<String> {
        self.redirect_targets_map
            .as_ref()
            .and_then(|targets| targets.get(path))
            .cloned()
            .unwrap_or_default()
    }

    // Go: compiler/program.go:649 GetResolvedModule
    // PERF: returns a borrow, and looks the name up as `&str`. A name has at
    // most one entry per mode, so the mode scan finds the Go map entry.
    pub(super) fn get_resolved_module(
        &self,
        file: Node,
        module_reference: &str,
        mode: ResolutionMode,
    ) -> Option<&Arc<ResolvedModule>> {
        self.resolved_modules_of(source_file_info(file).path())?
            .get(&(module_reference, mode) as &dyn crate::frontend::module::ModeAwareKey)
    }

    /// Go `p.resolvedModules[path]`.
    pub(super) fn resolved_modules_of(
        &self,
        path: &Path,
    ) -> Option<&ModeAwareCache<Arc<ResolvedModule>>> {
        self.resolved_modules.get(path)
    }

    // Go: compiler/program.go:669 GetResolvedModules (ranged over: every
    // resolution of every file)
    // PERF: borrows the version's own map, as Go returns `p.resolvedModules`
    // with no copy. The order is the map order; Go ranges over maps in a
    // random order.
    pub(super) fn resolved_modules(&self) -> impl Iterator<Item = &ResolvedModule> + '_ {
        self.resolved_modules
            .values()
            .flat_map(|cache| cache.values())
            .map(|resolved| &**resolved)
    }

    // Go: compiler/program.go:2241 GetJSXRuntimeImportSpecifier
    pub(super) fn get_jsx_runtime_import_specifier(&self, path: &Path) -> (String, Node) {
        self.jsx_runtime_import_specifiers
            .as_ref()
            .and_then(|specifiers| specifiers.get(path))
            .map_or((String::new(), Node::NIL), |result| {
                (result.module_reference.clone(), result.specifier)
            })
    }

    // Go: compiler/program.go:1427 IsEmitBlocked
    pub(super) fn is_emit_blocked(&self, emit_file_name: &str) -> bool {
        self.has_emit_blocking_diagnostics
            .contains(&self.to_path(emit_file_name))
    }

    // Go: compiler/program.go:2237 IsSourceFileFromExternalLibrary
    pub(super) fn is_source_file_from_external_library(&self, path: &Path) -> bool {
        self.source_files_found_searching_node_modules
            .contains(path)
    }

    // Go: compiler/program.go:2248 GetImportHelpersImportSpecifier
    pub(super) fn get_import_helpers_import_specifier(&self, path: &Path) -> Node {
        self.import_helpers_import_specifiers
            .as_ref()
            .and_then(|specifiers| specifiers.get(path).copied())
            .unwrap_or(Node::NIL)
    }

    /// Marks the bind of this program as run (`program::bind_all`, any
    /// thread). From then on the file format lines of the include processor
    /// read the bound CommonJS indicator (`IncludeProcessor::program_bound`).
    pub(super) fn mark_program_bound(&self) {
        self.program_bound
            .store(true, std::sync::atomic::Ordering::Release);
    }

    // Go: compiler/program.go:869 GetIncludeProcessorDiagnostics (the
    // include processor part)
    // PORT: a read on the loading thread builds them. A checker thread reads
    // them after the loading thread built them (`fill_include_diagnostics`);
    // a first read on a checker thread panics (`go_frontend`). The test
    // `include_diagnostics_are_built_before_checker_threads_read` pins it.
    pub(super) fn get_include_processor_diagnostics(&self, file: Node) -> Vec<Diagnostic> {
        // Go builds the collection here (`includeProcessor.getDiagnostics`).
        self.include_diagnostics_read
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if self.include_diagnostics.get().is_none()
            && let Some(p) = go_frontend()
        {
            self.fill_include_diagnostics(&p);
        }
        self.include_diagnostics
            .get()
            .expect("include processor diagnostics read before they are built")
            .get(source_file_info(file).file_name())
            .cloned()
            .unwrap_or_default()
    }

    /// True when the include processor diagnostics are built.
    #[cfg(test)]
    pub(super) fn include_diagnostics_built(&self) -> bool {
        self.include_diagnostics.get().is_some()
    }

    /// Builds the include processor diagnostics of `p`, the frontend
    /// program of this state, once.
    fn fill_include_diagnostics(&self, p: &NewProgram) {
        self.include_diagnostics.get_or_init(|| {
            let mut collection = p.include_processor.get_diagnostics(p).borrow_mut();
            let names: Vec<&'static str> = collection.file_names().collect();
            names
                .into_iter()
                .map(|name| (name, collection.get_diagnostics_for_file_name(name)))
                .collect()
        });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A program whose `index.ts` imports two packages, each with its own
    /// copy of pkg@1.0.0: a package redirect group. The second copy's path
    /// is a redirect path, and the first copy is its target. `name` names
    /// the fixture dir. The caller enters the program scope. The split
    /// tests (`ls_program`) use it too.
    pub(in crate::program) fn redirect_group_program(name: &str) -> NewProgram {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = r#"{"name":"pkg","version":"1.0.0","types":"index.d.ts"}"#;
        let files = [
            ("tsconfig.json", r#"{"compilerOptions":{"types":[]}}"#),
            (
                "index.ts",
                "import { a } from \"a\";\nimport { b } from \"b\";\nexport const x = a + b;\n",
            ),
            (
                "node_modules/a/package.json",
                r#"{"name":"a","types":"index.d.ts"}"#,
            ),
            (
                "node_modules/a/index.d.ts",
                "import { p } from \"pkg\";\nexport declare const a: typeof p;\n",
            ),
            ("node_modules/a/node_modules/pkg/package.json", pkg),
            (
                "node_modules/a/node_modules/pkg/index.d.ts",
                "export declare const p: number;\n",
            ),
            (
                "node_modules/b/package.json",
                r#"{"name":"b","types":"index.d.ts"}"#,
            ),
            (
                "node_modules/b/index.d.ts",
                "import { p } from \"pkg\";\nexport declare const b: typeof p;\n",
            ),
            ("node_modules/b/node_modules/pkg/package.json", pkg),
            (
                "node_modules/b/node_modules/pkg/index.d.ts",
                "export declare const p: number;\n",
            ),
        ];
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let config = format!("{}/tsconfig.json", dir.to_string_lossy().replace('\\', "/"));
        let opts = load_config(&config, |_| {}, &mut CompileTimes::default()).unwrap();
        let np = new_program(opts);
        let _ = std::fs::remove_dir_all(&dir);
        np
    }

    /// A project in a new dir under the system temp dir: `index.ts`
    /// imports `pkg`, and `node_modules/pkg` is a symlink to `real/pkg`, so
    /// the resolution goes through the symlink. Returns the dir with `/`
    /// separators. `name` names the dir.
    #[cfg(unix)]
    fn symlinked_package_project(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = [
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"types":[]},"files":["index.ts"]}"#,
            ),
            (
                "index.ts",
                "import { p } from \"pkg\";\nexport const x = p;\n",
            ),
            (
                "real/pkg/package.json",
                r#"{"name":"pkg","types":"index.d.ts"}"#,
            ),
            ("real/pkg/index.d.ts", "export declare const p: number;\n"),
        ];
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::os::unix::fs::symlink("../real/pkg", dir.join("node_modules/pkg")).unwrap();
        dir.to_string_lossy().replace('\\', "/")
    }

    /// The frontend program of `version` on this thread.
    fn frontend_of(version: &GoProgram) -> Rc<NewProgram> {
        FRONTENDS
            .with(|frontends| frontends.borrow().get(&version.id).cloned())
            .expect("a version loaded on this thread")
    }

    // progtables1: Go builds the symlink cache on first use
    // (program.go:2330 GetSymlinkCache, a `lazyValue`). A load does not
    // build it. A seeded thread cannot read the frontend program, so the
    // loading thread makes the cache's seed when it seeds one, and both
    // read the same copy.
    #[cfg(unix)]
    #[test]
    fn symlink_cache_is_built_on_first_use() {
        let dir = symlinked_package_project("goport-lazy-symlinks");
        let program = crate::program::try_load_version(&format!("{dir}/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        let frontend = frontend_of(program);
        assert!(
            frontend.known_symlinks.get().is_none(),
            "the load built the symlink cache"
        );
        let (seeded, built) = {
            let _scope = crate::core::enter_program(Some(program));
            let seeded =
                crate::program::spawn_seeded_thread(|| crate::program::get_symlink_cache())
                    .join()
                    .expect("the seeded thread reads the cache");
            let built = crate::program::get_symlink_cache();
            (seeded, built)
        };
        assert!(Arc::ptr_eq(&seeded, &built), "two copies of the cache");
        let directories = |symlinks: &crate::modulespecifiers::symlinks::KnownSymlinks| {
            symlinks.directories().keys().cloned().collect::<Vec<_>>()
        };
        assert_eq!(
            directories(&built),
            directories(&frontend.get_symlink_cache())
        );
        assert!(
            directories(&built)
                .iter()
                .any(|path| path.ends_with("/node_modules/pkg/")),
            "node_modules/pkg is not a known symlink"
        );
        drop(frontend);
        crate::program::release_program(program);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // syscut1: seeding a thread does not build the symlink cache, so a
    // program that never uses it makes none of its `realpath` calls, as in
    // Go. The seeded thread that first uses it finishes the loading
    // thread's seed (`SymlinkSeed`) and finds the symlink of a runtime
    // dependency that nothing imports (`dep`, found only by
    // `ResolvePackageDirectory`, program.go:2367) as the frontend does.
    #[cfg(unix)]
    #[test]
    fn seeded_thread_finishes_the_symlink_cache() {
        assert_seeded_thread_finishes_the_symlink_cache("goport-seed-symlinks", false);
    }

    // followups66: a `--singleThreaded` load has no parse workers, so no
    // other thread can read its lookups. Its one checker runs on a seeded
    // thread, which finishes the seed with lookups of its own: the load
    // does not build the cache, as in Go (`GetSymlinkCache` is a
    // `lazyValue` in every mode).
    #[cfg(unix)]
    #[test]
    fn single_threaded_seeded_thread_finishes_the_symlink_cache() {
        assert_seeded_thread_finishes_the_symlink_cache("goport-seed-symlinks-st", true);
    }

    /// The body of `seeded_thread_finishes_the_symlink_cache`, for a
    /// project dir named `name`, `--singleThreaded` when `single_threaded`.
    #[cfg(unix)]
    fn assert_seeded_thread_finishes_the_symlink_cache(name: &str, single_threaded: bool) {
        let dir = symlinked_package_project(name);
        if single_threaded {
            std::fs::write(
                format!("{dir}/tsconfig.json"),
                r#"{"compilerOptions":{"types":[],"singleThreaded":true},"files":["index.ts"]}"#,
            )
            .unwrap();
        }
        std::fs::write(
            format!("{dir}/package.json"),
            r#"{"name":"app","dependencies":{"pkg":"1.0.0","dep":"1.0.0"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(format!("{dir}/real/dep")).unwrap();
        std::fs::write(
            format!("{dir}/real/dep/package.json"),
            r#"{"name":"dep","types":"index.d.ts"}"#,
        )
        .unwrap();
        std::fs::write(
            format!("{dir}/real/dep/index.d.ts"),
            "export declare const d: number;\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("../real/dep", format!("{dir}/node_modules/dep")).unwrap();
        let program = crate::program::try_load_version(&format!("{dir}/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        let frontend = frontend_of(program);
        let seeded = {
            let _scope = crate::core::enter_program(Some(program));
            assert_eq!(crate::program::single_threaded(), single_threaded);
            crate::program::spawn_seeded_thread(|| ())
                .join()
                .expect("the seeded thread ends");
            assert!(
                with_go(|go| go.known_symlinks.get().is_none()),
                "seeding a thread built the symlink cache"
            );
            crate::program::spawn_seeded_thread(|| crate::program::get_symlink_cache())
                .join()
                .expect("the seeded thread reads the cache")
        };
        let directories = |symlinks: &crate::modulespecifiers::symlinks::KnownSymlinks| {
            symlinks.directories().keys().cloned().collect::<Vec<_>>()
        };
        assert_eq!(
            directories(&seeded),
            directories(&frontend.build_symlink_cache())
        );
        for name in ["pkg", "dep"] {
            assert!(
                directories(&seeded)
                    .iter()
                    .any(|path| path.ends_with(&format!("/node_modules/{name}/"))),
                "node_modules/{name} is not a known symlink"
            );
        }
        drop(frontend);
        crate::program::release_program(program);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // followups66: when the loading thread builds the symlink cache itself
    // (here after it seeded a thread that did not use it), no thread
    // finishes the seed, so the seed and the load's lookups that it keeps
    // go at once (`SymlinkSeedSlot::discard`), not when the program drops.
    #[cfg(unix)]
    #[test]
    fn loading_thread_build_frees_the_symlink_seed() {
        let dir = symlinked_package_project("goport-seed-discard");
        let program = crate::program::try_load_version(&format!("{dir}/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        {
            let _scope = crate::core::enter_program(Some(program));
            crate::program::spawn_seeded_thread(|| ())
                .join()
                .expect("the seeded thread ends");
            assert!(
                with_go(|go| go.symlink_seed.is_set()),
                "seeding a thread made no symlink cache seed"
            );
            let _ = crate::program::get_symlink_cache();
            assert!(
                !with_go(|go| go.symlink_seed.is_set()),
                "the symlink cache seed outlived the cache"
            );
        }
        crate::program::release_program(program);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // followups66: a panic in the finish of the symlink cache seed takes
    // the seed with it. The next thread that uses the cache raises the same
    // panic again (here a Go panic, so the run still ends as Go ends it),
    // not a panic about a missing seed.
    #[cfg(unix)]
    #[test]
    fn symlink_seed_finish_panic_is_raised_again() {
        let dir = symlinked_package_project("goport-seed-panic");
        let program = crate::program::try_load_version(&format!("{dir}/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        let go_panic_message = |result: std::thread::Result<()>| {
            let payload = result.expect_err("the cache use panics");
            payload
                .downcast_ref::<crate::core::GoPanic>()
                .map(|panic| panic.message.clone())
                .unwrap_or_else(|| panic!("not a Go panic"))
        };
        let (first, again) = {
            let _scope = crate::core::enter_program(Some(program));
            type Finish = fn(SymlinkSeed) -> crate::modulespecifiers::symlinks::KnownSymlinks;
            let use_cache = |finish: Option<Finish>| {
                crate::program::spawn_seeded_thread(move || {
                    std::panic::catch_unwind(|| match finish {
                        Some(finish) => drop(with_go(|go| finish_symlink_seed(go, finish))),
                        None => drop(crate::program::get_symlink_cache()),
                    })
                })
                .join()
                .expect("the seeded thread ends")
            };
            let first = use_cache(Some(|_| {
                crate::core::go_panic("the first cause".to_string())
            }));
            (go_panic_message(first), go_panic_message(use_cache(None)))
        };
        assert_eq!(first, "the first cause");
        assert_eq!(again, "the first cause");
        crate::program::release_program(program);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // progtables1: Go `ReuseProgram` takes the old program's symlink cache
    // when it is built (`tryReuse`, program.go:415), and keeps it unbuilt
    // when it is not.
    #[cfg(unix)]
    #[test]
    fn reused_program_shares_a_built_symlink_cache() {
        let dir = symlinked_package_project("goport-reused-symlinks");
        let index = format!("{dir}/index.ts");
        let v1 = crate::program::try_load_version(&format!("{dir}/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        let body_edit = |old, digit: &str| {
            std::fs::write(
                &index,
                format!("import {{ p }} from \"pkg\";\nexport const x = p + {digit};\n"),
            )
            .unwrap();
            let (version, reused) = crate::program::update_program_version(old, &index);
            assert!(reused, "a body edit replaces the file in place");
            version
        };
        let v2 = body_edit(v1, "1");
        assert!(frontend_of(v2).known_symlinks.get().is_none());
        let built = {
            let _scope = crate::core::enter_program(Some(v2));
            crate::program::get_symlink_cache()
        };
        let v3 = body_edit(v2, "2");
        let shared = {
            let _scope = crate::core::enter_program(Some(v3));
            crate::program::get_symlink_cache()
        };
        assert!(
            Arc::ptr_eq(&built, &shared),
            "the reused program built its own copy"
        );
        for version in [v1, v2, v3] {
            crate::program::release_program(version);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // progtables1: Go reads a parse file redirect per call (program.go:211
    // GetParseFileRedirect). The copy answers per call from the project
    // reference maps, as the frontend program does. Here b references a,
    // so a's source file redirects to its output d.ts (tsc does not use
    // the source of a project reference).
    #[test]
    fn parse_file_redirects_match_the_frontend() {
        let dir =
            std::env::temp_dir().join(format!("goport-parse-redirects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = [
            (
                "a/tsconfig.json",
                r#"{"compilerOptions":{"composite":true,"outDir":"out","types":[]}}"#,
            ),
            ("a/index.ts", "export const a = 1;\n"),
            ("a/out/index.d.ts", "export declare const a = 1;\n"),
            (
                "b/tsconfig.json",
                r#"{"compilerOptions":{"types":[]},"references":[{"path":"../a"}],"files":["index.ts"]}"#,
            ),
            (
                "b/index.ts",
                "import { a } from \"../a/index\";\nexport const b = a;\n",
            ),
        ];
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let dir = dir.to_string_lossy().replace('\\', "/");
        let program = crate::program::try_load_version(&format!("{dir}/b/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        let frontend = frontend_of(program);
        let mut names: Vec<String> = frontend
            .resolved_modules
            .values()
            .flat_map(|cache| cache.values())
            .map(|resolved| resolved.resolved_file_name.clone())
            .filter(|name| !name.is_empty())
            .collect();
        names.extend([format!("{dir}/a/index.ts"), format!("{dir}/b/index.ts")]);
        let mut redirected = 0;
        {
            let _scope = crate::core::enter_program(Some(program));
            for name in &names {
                let want = frontend.get_parse_file_redirect(name);
                let got = with_go(|go| go.get_parse_file_redirect(name).map(str::to_string));
                assert_eq!(got.unwrap_or_default(), want, "redirect of {name}");
                redirected += usize::from(!want.is_empty());
            }
        }
        assert!(redirected > 0, "no name has a redirect");
        drop(frontend);
        crate::program::release_program(program);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The path of a package redirect is not the path of a program file, and
    // a lookup of it finds the target of the redirect (Go `filesByPath`).
    #[test]
    fn redirect_paths_are_not_program_files() {
        let _scope = crate::core::enter_program(None);
        let np = redirect_group_program("goport-redirect-paths");
        let redirects = np
            .redirect_files_by_path
            .as_ref()
            .expect("a redirect path for the second copy of pkg");
        assert!(
            redirects
                .keys()
                .any(|path| path.ends_with("/node_modules/b/node_modules/pkg/index.d.ts")),
            "the second copy of pkg is not a redirect path"
        );
        let files = np.source_files();
        assert!(
            files.iter().any(|file| file
                .path()
                .ends_with("/node_modules/a/node_modules/pkg/index.d.ts")),
            "the first copy of pkg is not a program file"
        );
        for file in files {
            assert!(
                !redirects.contains_key(file.path()),
                "program file {} has a redirect path",
                file.path()
            );
        }
        for (path, redirect) in redirects.iter() {
            let target = np
                .files_by_path()
                .get(path)
                .expect("a file at the redirect path");
            assert_eq!(target.path(), &redirect.target);
        }
    }

    /// Writes `files` (path, text) to a new dir under the system temp dir
    /// and returns the dir with `/` separators. `name` names the dir.
    fn write_project(name: &str, files: &[(&str, &str)]) -> String {
        let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir.to_string_lossy().replace('\\', "/")
    }

    // specstat1 (realworld3 gap 1): a thread without the frontend program
    // (a checker worker) asks the program's `HostFsCache`, as Go checkers
    // ask the program host's `cachedvfs.FS` (compiler/host.go:52). So the
    // first answer for a path stays for the program version. Before, each
    // call asked the disk: lexical made 8.6M stat calls, Go 8,768.
    #[test]
    fn worker_file_exists_keeps_the_first_answer() {
        let dir = write_project(
            "goport-worker-file-exists",
            &[
                (
                    "tsconfig.json",
                    r#"{"compilerOptions":{"types":[]},"files":["index.ts"]}"#,
                ),
                ("index.ts", "export const x = 1;\n"),
            ],
        );
        let program = crate::program::try_load_version(&format!("{dir}/tsconfig.json"), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {dir}: {e}"));
        let probe = |path: String| {
            std::thread::spawn(move || {
                crate::core::set_thread_program(Some(program));
                crate::program::file_exists(&path)
            })
            .join()
            .unwrap()
        };
        let later = format!("{dir}/later.ts");
        assert!(!probe(later.clone()));
        std::fs::write(&later, "").unwrap();
        let after_write = probe(later);
        let index = probe(format!("{dir}/index.ts"));
        crate::program::release_program(program);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            !after_write,
            "a worker asked the disk again: the program cache keeps the first answer"
        );
        assert!(index);
    }

    /// Set in the child process of
    /// `a_program_with_a_syntactic_diagnostic_starts_no_early_bind`: its case.
    const EARLY_BIND_CHILD: &str = "GOPORT_TEST_EARLY_BIND_CASE";
    const EARLY_BIND_TEST: &str =
        "program::go_frontend::tests::a_program_with_a_syntactic_diagnostic_starts_no_early_bind";

    // bindgap1 round 2 (R235 reviewer B2): Go binds a program with a
    // syntactic diagnostic only to emit it or for `--diagnostics`
    // (program.go:2066-2080), so the `tsc` install starts no early bind for
    // it (`start_early_bind`). The cases: a parse error, a JS-only syntax
    // error, and a parameter decorator in an unchecked JS file, which only
    // the decorator check of the program finds (Go TS1206). A program with
    // none starts one. A process installs one program, so each case runs in
    // a child process.
    #[test]
    fn a_program_with_a_syntactic_diagnostic_starts_no_early_bind() {
        // (case, second file, its text, early bind)
        const CASES: [(&str, &str, &str, bool); 4] = [
            ("none", "b.ts", "export const b = 1;\n", true),
            ("parse error", "b.ts", "export const b = (1 + ;\n", false),
            (
                "JS syntax",
                "b.js",
                "export const b = (x: number) => x;\n",
                false,
            ),
            (
                "JS decorator",
                "b.js",
                "export class B { m(@d x) {} }\n",
                false,
            ),
        ];
        if let Ok(case) = std::env::var(EARLY_BIND_CHILD) {
            let &(_, file, text, early) = CASES.iter().find(|c| c.0 == case).unwrap();
            let config = format!(
                r#"{{"compilerOptions":{{"noLib":true,"types":[],"allowJs":true,"noEmit":true}},"files":["a.ts","{file}"]}}"#
            );
            let dir = write_project(
                "goport-early-bind-syntax",
                &[
                    ("tsconfig.json", &config),
                    ("a.ts", "export const a = 1;\n"),
                    (file, text),
                ],
            );
            let opts = load_config(
                &format!("{dir}/tsconfig.json"),
                |_| {},
                &mut CompileTimes::default(),
            )
            .unwrap();
            crate::program::TEST_BIND_THREADS.set(Some(2));
            install_new_program(opts, true).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            if case == "JS decorator" {
                assert!(
                    prog().source_files().all(|file| {
                        let info = source_file_info(file.root);
                        info.diagnostics.is_empty() && info.js_diagnostics.is_empty()
                    }),
                    "the parse found the decorator"
                );
            }
            let started = crate::program::EARLY_BIND
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some();
            assert_eq!(started, early, "{case}: early bind");
            return;
        }
        // `/proc/self/exe` still names this binary when a build replaces it.
        let proc_exe = std::path::Path::new("/proc/self/exe");
        let exe = if proc_exe.exists() {
            proc_exe.to_path_buf()
        } else {
            std::env::current_exe().expect("test binary")
        };
        for (case, ..) in CASES {
            let output = std::process::Command::new(&exe)
                .args([
                    "--exact",
                    EARLY_BIND_TEST,
                    "--nocapture",
                    "--test-threads",
                    "1",
                ])
                .env(EARLY_BIND_CHILD, case)
                .env_remove("GOPORT_EARLY_BIND")
                .stdin(std::process::Stdio::null())
                .output()
                .expect("run the child test");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{case} ({}):\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    // followups82 (R238 reviewer, loadparity2): Go builds the include
    // processor diagnostics at their first read (includeprocessor.go:37
    // getDiagnostics, a sync.Once that any goroutine can run). A checker
    // reads them only after the bind that its creation runs (checker.go:936
    // NewChecker calls BindSourceFiles), so on any goroutine that first
    // read gives the bound collection. The port reads the frontend program on the loading thread
    // only (`program::go_frontend`), so it builds that same collection
    // there, after the bind and before a checker thread can read it:
    // `create_checkers` (tsc) and `bind_source_files` (LSP). This pins the
    // rule: a load builds nothing, each path builds, and the checker threads
    // read the built copy (a first read there would panic).
    #[test]
    fn include_diagnostics_are_built_before_checker_threads_read() {
        let dir = std::env::temp_dir().join(format!("goport-include-diags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let globals = "interface Array<T> {}\ninterface Boolean {}\ninterface CallableFunction {}\n\
                       interface Function {}\ninterface IArguments {}\ninterface NewableFunction {}\n\
                       interface Number {}\ninterface Object {}\ninterface RegExp {}\n\
                       interface String {}\n";
        let files = [
            ("globals.d.ts", globals),
            (
                "a.ts",
                "/// <reference path=\"missing.ts\" />\nexport const a = 1;\n",
            ),
            ("b.ts", "export const b = 2;\n"),
        ];
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let config_of = |name: &str, single_threaded: bool| -> String {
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
            config.to_string_lossy().replace('\\', "/")
        };
        // tsc: `create_checkers` builds them after its bind, with one
        // checker thread and with more.
        for (name, single_threaded) in [("tsc-single", true), ("tsc", false)] {
            let config = config_of(name, single_threaded);
            let messages = std::thread::spawn(move || {
                let built = || with_go(GoSharedState::include_diagnostics_built);
                let program = try_load_version(&config, |_| {})
                    .unwrap_or_else(|e| panic!("cannot load {config}: {e}"));
                let scope = crate::core::enter_program(Some(program));
                assert!(!built(), "{config}: the load built them");
                let messages: Vec<String> = program
                    .source_files()
                    .flat_map(|file| get_semantic_diagnostics(file.root))
                    .map(|d| format_diagnostic(&d))
                    .collect();
                assert!(built(), "{config}: the check did not build them");
                drop(scope);
                release_program(program);
                messages
            })
            .join()
            .unwrap();
            assert!(
                messages.len() == 1 && messages[0].contains("TS6053"),
                "{name}: the checker thread reads the include diagnostic: {messages:?}"
            );
        }
        // LSP: `bind_source_files` builds them after its bind.
        let config = config_of("lsp", false);
        std::thread::spawn(move || {
            let opts = load_config(&config, |_| {}, &mut CompileTimes::default()).unwrap();
            let p = super::super::ls_program::new_program(opts, None);
            let version = super::super::ls_program::program_version(&p);
            let built = || {
                held_tables(version)
                    .go
                    .as_ref()
                    .is_some_and(GoSharedState::include_diagnostics_built)
            };
            assert!(!built(), "the LSP program version built them");
            super::super::ls_program::bind_source_files(&p);
            assert!(built(), "bind_source_files did not build them");
        })
        .join()
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
