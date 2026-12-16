//! Go: compiler/filesparser.go (parse tasks, the files parser and
//! `getProcessedFiles`).

use super::file_loader::{ImportUsage, SyntheticImports, import_adds_file, import_usage};
use crate::frontend::prelude::*;
use crate::gostd::slices::stable_sort_by;
use crate::gostd::strings::memmem;
use crate::program::ThreadBudget;
use crate::switch::OfThreads;
use goport_cell::once::OnceLock;
use rustc_hash::FxBuildHasher;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::VecDeque;
use std::hash::BuildHasher;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex, Weak};

use crate::contentmapper::{ConcurrentTransform, PrefetchedTransform};

/// What the first reference to a file name makes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskKind {
    #[default]
    File,
    /// Go isForAutomaticTypeDirective.
    TypeDirectives,
    /// Go isContentMapperSupplemental (tsgo#4712): the supplemental file with
    /// this index of the file that has the reference.
    Supplemental(u32),
    /// Go failedLookup (ts#64159): a root file with the diagnostic at this
    /// index of `FileLoader::root_diagnostics`.
    FailedLookup(u32),
}

/// A reference to a file, from a root of the program or from another file.
// Go: filesparser.go:80 addSubTask (the new parseTask), fileloader.go resolvedRef
// PORT: Go makes a whole `parseTask` for each reference and loads only the
// first one to each file name. Here a reference is small, and the parser makes
// the task (`ParseTask`). VS Code has 11,000 files and 90,000 references.
// It is `Send`: a parse worker makes the references of its file (`FileLoad`).
#[derive(Clone, Default)]
pub struct SubTask {
    /// Go normalizedFilePath.
    pub file_name: Path,
    pub path: Path,
    pub lib_file: Option<Arc<LibFile>>,
    /// Go packageId: the resolution that has it.
    pub package: Option<Arc<ResolvedModule>>,
    pub include_reason: Option<FileIncludeReason>,
    pub kind: TaskKind,
    pub increase_depth: bool,
    pub elide_on_depth: bool,
    /// The task of the file name in `FilesParser::tasks` (Go loadedTask, or
    /// the task itself). `None` until `FilesParser::join`: then Go has no
    /// loaded task either.
    pub(super) task: Option<NonZeroUsize>,
    /// True when this reference made the task.
    pub(super) made_task: bool,
}

impl SubTask {
    /// A reference to `file_name`, whose path is `path`.
    pub fn new(file_name: &str, path: &Path, include_reason: FileIncludeReason) -> Self {
        SubTask {
            file_name: file_name_handle(file_name, path),
            path: path.clone(),
            include_reason: Some(include_reason),
            ..SubTask::default()
        }
    }

    /// A reference that a module or type reference resolved to.
    pub fn of_resolution(
        resolved: &Arc<ResolvedModule>,
        include_reason: FileIncludeReason,
    ) -> Self {
        SubTask {
            increase_depth: resolved.is_external_library_import,
            package: (!resolved.package_id.name.is_empty()).then(|| resolved.clone()),
            ..SubTask::new(
                &resolved.resolved_file_name,
                &resolved.resolved_path,
                include_reason,
            )
        }
    }
}

/// The handle of the normalized form of `file_name`, which mostly is its path.
pub(crate) fn file_name_handle(file_name: &str, path: &Path) -> Path {
    if path.as_str() == file_name {
        path.clone()
    } else if is_normalized_path(file_name) {
        Path::from(file_name)
    } else {
        Path::from(normalize_path(file_name))
    }
}

/// The load of one file name.
// Go: filesparser.go:20 parseTask
#[derive(Default)]
pub struct ParseTask {
    pub normalized_file_path: Path,
    pub path: Path,
    pub kind: TaskKind,
    pub file: Option<Arc<SourceFile>>,
    pub lib_file: Option<Arc<LibFile>>,
    /// Go redirectedParseTask != nil: the only sub task is the redirected
    /// file.
    pub redirected: bool,
    pub sub_tasks: Vec<SubTask>,
    pub loaded: bool,
    pub started_sub_tasks: bool,
    pub include_reason: Option<FileIncludeReason>,

    pub metadata: SourceFileMetaData,
    pub resolutions_in_file: ModeAwareCache<Arc<ResolvedModule>>,
    /// The resolutions that go to `ProcessedFiles::noted_resolutions`.
    pub noted: Vec<Arc<ResolvedModule>>,
    pub resolutions_trace: Vec<DiagAndArgs>,
    pub type_resolutions_in_file: ModeAwareCache<Rc<ResolvedTypeReferenceDirective>>,
    pub type_resolutions_trace: Vec<DiagAndArgs>,
    pub processing_diagnostics: Vec<Rc<ProcessingDiagnostic>>,
    pub import_helpers_import_specifier: Node,
    pub jsx_runtime_import_specifier: Option<JsxRuntimeImportSpecifier>,

    /// The load used `include_reason`, so its result depends on the reference
    /// that made the task.
    used_include_reason: bool,
    /// The hash of the path in lower case (`case_hash`).
    case_hash: u64,
    /// `is_outside_root` of the file.
    outside_root: bool,
    /// The index of the path in `FilesParser::data`.
    data: usize,
    /// `FilesParser::maps` has the metadata and the resolutions.
    is_in_maps: bool,
}

// Go: filesparser.go:51 (*parseTask).FileName, filesparser.go:55 (*parseTask).PathKey
impl HasFileName for ParseTask {
    fn file_name(&self) -> &str {
        &self.normalized_file_path
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl ParseTask {
    // Go: filesparser.go:103 (*parseTask).load
    pub fn load(&mut self, loader: &FileLoader) {
        self.loaded = true;
        let mut worker_load = take_file_load(loader, self);
        self.case_hash = worker_load
            .as_ref()
            .map_or_else(|| case_hash(&self.path), |load| load.case_hash);
        match self.kind {
            TaskKind::TypeDirectives => {
                self.load_automatic_type_directives(loader);
                return;
            }
            TaskKind::FailedLookup(index) => {
                self.processing_diagnostics
                    .push(loader.root_diagnostics[index as usize].clone());
                return;
            }
            TaskKind::File | TaskKind::Supplemental(_) => {}
        }
        let _trace = crate::tracing::push(
            crate::tracing::Phase::Program,
            "findSourceFile",
            &[("fileName", self.normalized_file_path.as_str())],
            false,
        );
        let redirect = loader
            .project_reference_file_mapper
            .borrow()
            .get_parse_file_redirect(self);
        if !redirect.is_empty() {
            self.redirect(&redirect);
            return;
        }

        if self.kind == TaskKind::File && has_extension(&self.normalized_file_path) {
            let compiler_options = loader.opts.config.compiler_options();
            let allow_non_ts_extensions = compiler_options.allow_non_ts_extensions.is_true();
            if !allow_non_ts_extensions {
                let canonical_file_name = self.path.clone();
                if !loader.is_supported_extension(&canonical_file_name) {
                    self.used_include_reason = true;
                    if has_js_file_extension(&canonical_file_name) {
                        self.processing_diagnostics.push(new_explaining_processing_diagnostic(
                            self.include_reason.clone(),
                            diag::File_0_is_a_JavaScript_file_Did_you_mean_to_enable_the_allowJs_option,
                            args![self.normalized_file_path.as_str().to_string()],
                        ));
                    } else {
                        self.processing_diagnostics.push(new_explaining_processing_diagnostic(
                            self.include_reason.clone(),
                            diag::File_0_has_an_unsupported_extension_The_only_supported_extensions_are_1,
                            args![
                                self.normalized_file_path.as_str().to_string(),
                                format!("'{}'", join_flattened_extensions(&loader.supported_extensions))
                            ],
                        ));
                    }
                    return;
                }
            }
        }

        loader.count_file(self.lib_file.is_some());
        if self.lib_file.is_some() {
            self.metadata = SourceFileMetaData {
                implied_node_format: ModuleKind::COMMON_JS,
                ..Default::default()
            };
        } else {
            self.metadata = match &mut worker_load {
                Some(load) => {
                    loader.note_worker_logs(&load.meta_logs);
                    std::mem::take(&mut load.meta)
                }
                None => loader.load_source_file_meta_data(&self.normalized_file_path),
            };
        }
        // Not before the tests above, which a worker does not make: with the
        // options of a referenced project it can find a file that this
        // program does not support.
        if let Some(load) = &mut worker_load
            && load.complete
        {
            self.take_worker_load(loader, load);
            return;
        }
        // The project host parses the file for its content mapper
        // supplemental files (tsgo#4712).
        let file = match self.file.clone() {
            Some(file) => Some(file),
            None => loader.parse_source_file(self),
        };
        let Some(file) = file else {
            return;
        };

        self.file = Some(file.clone());
        self.outside_root = is_outside_root(
            loader.opts.config.compiler_options(),
            &file,
            loader.compare_paths_options.use_case_sensitive_file_names,
        );
        let virtual_file_name = file.virtual_file_name();
        if !virtual_file_name.is_empty() {
            self.metadata.implied_node_format = get_implied_node_format_for_file(
                virtual_file_name,
                &self.metadata.package_json_type,
            );
        }
        self.sub_tasks = Vec::with_capacity(
            file.referenced_files.len() + file.imports.len() + file.module_augmentations.len(),
        );

        let compiler_options = loader.opts.config.compiler_options();
        if !compiler_options.no_resolve.is_true() && !loader.opts.skip_module_resolution {
            for (index, ref_) in file.referenced_files.iter().enumerate() {
                let (resolved_ref, processing_diagnostic) = loader
                    .resolve_tripleslash_path_reference(
                        &ref_.file_name,
                        file.file_name(),
                        index as i32,
                    );
                if let Some(processing_diagnostic) = processing_diagnostic {
                    self.processing_diagnostics.push(processing_diagnostic);
                    continue;
                }
                self.sub_tasks
                    .push(resolved_ref.expect("resolved reference without a diagnostic"));
            }

            loader.resolve_type_reference_directives(self);
        }

        if compiler_options.no_lib != Tristate::True && !loader.opts.skip_module_resolution {
            for (index, lib) in file.lib_reference_directives.iter().enumerate() {
                let include_reason = new_file_include_reason(
                    FileIncludeKind::LIB_REFERENCE_DIRECTIVE,
                    FileIncludeData::ReferencedFile(ReferencedFileData {
                        file: self.path.clone(),
                        index: index as i32,
                        synthetic: Node::NIL,
                    }),
                );
                let (name, ok) = get_lib_file_name(&lib.file_name);
                if ok {
                    let lib_file = loader.path_for_lib_file(&name);
                    self.sub_tasks.push(SubTask {
                        lib_file: Some(lib_file.clone()),
                        ..SubTask::new(&lib_file.path, &lib_file.path_key, include_reason)
                    });
                } else {
                    self.processing_diagnostics
                        .push(new_unknown_reference_processing_diagnostic(include_reason));
                }
            }
        }

        loader.resolve_imports_and_module_augmentations(self);
        // tsgo#4712
        for (index, supplemental) in file.supplemental_source_files().iter().enumerate() {
            self.sub_tasks.push(SubTask {
                kind: TaskKind::Supplemental(index as u32),
                ..SubTask::new(
                    supplemental.file_name(),
                    &loader.to_path(supplemental.file_name()),
                    new_file_include_reason(
                        FileIncludeKind::CONTENT_MAPPER_SUPPLEMENTAL,
                        FileIncludeData::Path(self.path.clone()),
                    ),
                )
            });
        }
    }

    // Go: filesparser.go:243 (*parseTask).redirect
    pub fn redirect(&mut self, file_name: &str) {
        self.redirected = true;
        self.used_include_reason = true;
        self.sub_tasks = vec![SubTask {
            file_name: Path::from(normalize_path(file_name)),
            lib_file: self.lib_file.clone(),
            // increaseDepth and elideOnDepth are not copied to redirects, otherwise their depth would be double counted.
            include_reason: self.include_reason.clone(),
            ..SubTask::default()
        }];
    }

    // Go: filesparser.go:254 (*parseTask).loadAutomaticTypeDirectives
    pub fn load_automatic_type_directives(&mut self, loader: &FileLoader) {
        let _trace = crate::tracing::push(
            crate::tracing::Phase::Program,
            "processTypeReferences",
            &[],
            false,
        );
        let (to_parse_type_refs, type_resolutions_in_file, type_resolutions_trace, p_diagnostics) =
            loader.resolve_automatic_type_directives(&self.normalized_file_path);
        self.type_resolutions_in_file = type_resolutions_in_file;
        self.type_resolutions_trace = type_resolutions_trace;
        self.processing_diagnostics.extend(p_diagnostics);
        self.sub_tasks = to_parse_type_refs;
    }

    /// The rest of `load` with the complete load of a parse worker: this
    /// thread takes the file and makes the synthetic imports.
    // PORT: not in Go.
    fn take_worker_load(&mut self, loader: &FileLoader, load: &mut FileLoad) {
        self.file = loader.parse_source_file(self);
        let Some(file) = self.file.clone() else {
            return;
        };
        for logs in &load.logs {
            loader.note_worker_logs(logs);
        }
        self.outside_root = load.outside_root;
        self.sub_tasks = std::mem::take(&mut load.sub_tasks);
        self.resolutions_in_file = std::mem::take(&mut load.resolutions);
        self.noted = std::mem::take(&mut load.noted);
        let synthetic = loader.make_synthetic_imports(self, &load.synthetic, &file);
        for sub_task in self.sub_tasks.iter_mut().take(synthetic.len()) {
            if let Some(FileIncludeReason {
                data: FileIncludeData::ReferencedFile(data),
                ..
            }) = &mut sub_task.include_reason
                && data.index < 0
            {
                let from_end = data.index.unsigned_abs() as usize;
                data.synthetic = synthetic[synthetic.len() - from_end];
            }
        }
    }
}

/// `sub_tasks` as they were before `FilesParser::start`.
fn unstarted(mut sub_tasks: Vec<SubTask>) -> Vec<SubTask> {
    for sub_task in &mut sub_tasks {
        sub_task.task = None;
        sub_task.made_task = false;
    }
    sub_tasks
}

// Go: filesparser.go parseTaskData
struct ParseTaskData {
    /// The tasks of the file names of the path. On a case-sensitive file
    /// system there is one.
    first_task: usize,
    more_tasks: Vec<usize>,
    lowest_depth: i32,
    started_sub_tasks: bool,
    /// Go packageId, and its index in `FilesParser::packages`.
    package: Option<(Arc<ResolvedModule>, usize)>,
    /// Whether the depth limit drops the references of the path.
    elided: Option<bool>,
    /// What the references since the last `run_path` ask for: Go
    /// startSubtasks and lowered.
    start_sub_tasks: bool,
    lowered: bool,
    /// The path waits for the parse worker of its file.
    waits: bool,
}

impl ParseTaskData {
    fn tasks(&self) -> impl Iterator<Item = usize> {
        std::iter::once(self.first_task).chain(self.more_tasks.iter().copied())
    }
}

/// What waits for its turn: the function that Go `start` queues.
enum Queued {
    /// The reference `index` of the task `parent`, at Go currentDepth.
    /// `data` is the index of its path in `FilesParser::data`.
    Reference {
        parent: usize,
        index: usize,
        depth: i32,
        data: usize,
    },
    /// A path whose references joined it already (`FilesParser::in_order`).
    Path(usize),
}

// Go: filesparser.go filesParser
// PORT: Go runs each reference on a goroutine, or with `--singleThreaded` on a
// stack (core/workgroup.go). Here one thread runs them. The parses run in
// parallel, as in Go: a parse worker reads and parses a file, resolves its
// imports and asks for their files (`PrefetchWorker`). Tasks and paths are in
// lists, and an index takes the place of a pointer.
// PORT: the order of the references can decide the program: the package id of
// a file that has two, the files after one that the depth limit drops in some
// places only, and the include reasons with project references or two
// casings of one name. This parser then uses the order of
// `--singleThreaded`, so each mode and each run gives the same program. All
// other programs are the same for each order. So a reference joins its path at
// once, and the path runs when a worker has its file: that is faster. A
// reference that shows that the order decides makes the parser start again in
// order (`start_in_order`).
pub struct FilesParser {
    /// Go `singleThreadedWorkGroup.fns`.
    queue: Vec<Queued>,
    /// True when the references run in the order of `--singleThreaded`.
    in_order: bool,
    /// Set by a reference that shows that the order decides the program.
    order_decides: bool,
    /// The number of `data` entries that wait for a parse worker.
    waiting: usize,
    /// The loads that `start_in_order` keeps, by file name.
    loads: FxHashMap<PathId, ParseTask>,
    /// The index in `data` of each path.
    data_by_path: FxHashMap<PathId, usize>,
    data: Vec<ParseTaskData>,
    /// The first one has the roots of the program as its sub tasks.
    tasks: Frees<Vec<ParseTask>>,
    pub max_depth: i32,
    /// Go `singleThreaded`: no parse workers.
    pub single_threaded: bool,
    /// The parse workers whose loads this parser waits for.
    workers: Option<OfThreads<PrefetchShared>>,
    /// The number of references of all tasks.
    references: usize,
    /// The index of each package id. A file of a package mostly has its own.
    packages: FxHashMap<PackageId, usize>,
    /// What the loaded files give to the program, by path.
    maps: FileMaps,
    /// The hashes of the loaded paths in lower case.
    case_hashes: FxHashSet<u64>,
    /// True when two loaded paths can differ only in case.
    may_differ_in_case: bool,
    /// The lookups that the loader and the parse workers of `parse` shared
    /// (`HostStatCache::Load`), until `get_processed_files` moves them to
    /// the program.
    load_stats: Option<HostStatCache>,
}

/// The index of the task of the roots in `FilesParser::tasks`.
const ROOTS: usize = 0;

impl FilesParser {
    pub fn new(max_depth: i32, single_threaded: bool) -> Self {
        FilesParser {
            queue: Vec::new(),
            in_order: true,
            order_decides: false,
            waiting: 0,
            loads: FxHashMap::default(),
            references: 0,
            packages: FxHashMap::default(),
            maps: FileMaps::default(),
            data_by_path: FxHashMap::default(),
            data: Vec::new(),
            tasks: frees(Vec::new()),
            max_depth,
            single_threaded,
            workers: None,
            case_hashes: FxHashSet::default(),
            may_differ_in_case: false,
            load_stats: None,
        }
    }
}

/// Sets the path of a task that `FilesParser::start` queues: the one it
/// came with (Go `task.path`, ts#64159), else the loader's `to_path` of its
/// file name.
fn set_task_path(loader: &FileLoader, task: &mut SubTask) {
    // PERF: Go `loader.toPath` asks the host for its current directory
    // (a copy here) and case sensitivity; the loader keeps both.
    let path = |file_name: &str| {
        to_path(
            file_name,
            &loader.compare_paths_options.current_directory,
            loader.compare_paths_options.use_case_sensitive_file_names,
        )
    };
    if task.path.is_empty() {
        task.path = path(&task.file_name);
    }
    debug_assert_eq!(
        task.path,
        path(&task.file_name),
        "path of task {}",
        task.file_name
    );
}

/// True when `cached` has the file of every root task, and there is one,
/// for the parse options that the workers guess (`CachedFile::fits`). The
/// task of the automatic type directives has no file.
// PORT: not in Go (parse workers, `FilesParser::parse`).
fn all_roots_cached(
    loader: &FileLoader,
    tasks: &[SubTask],
    cached: &FxHashMap<String, CachedFile>,
) -> bool {
    let options = loader.opts.config.compiler_options();
    let mut files = tasks
        .iter()
        .filter(|task| task.kind != TaskKind::TypeDirectives)
        .peekable();
    files.peek().is_some()
        && files.all(|task| {
            let file_name = task.file_name.as_str();
            cached.get(file_name).is_some_and(|cached| {
                cached.fits(|| {
                    get_external_module_indicator_options(
                        file_name,
                        &options,
                        &SourceFileMetaData::default(),
                    )
                })
            })
        })
}

impl FilesParser {
    // Go: filesparser.go:268 (*filesParser).parse
    pub fn parse(&mut self, loader: &FileLoader, roots: Vec<SubTask>) {
        self.tasks.push(ParseTask {
            sub_tasks: roots,
            ..ParseTask::default()
        });
        if PREFETCH.with(|p| p.borrow().is_some()) {
            self.start(loader, ROOTS, 0);
            self.run_queue(loader, None);
            return;
        }
        let roots = &self.tasks[ROOTS].sub_tasks;
        // A large program gets more parse workers (below) and bind threads.
        let large = crate::program::note_program_load(roots.len());
        // Workers that `start_default_lib_prefetch` started for this load.
        let mut early = EARLY_POOL.with(|early| early.borrow_mut().take());
        // The worker parses of these paths are freeable
        // (`PrefetchQueue::freeable`). An early pool queued its jobs before
        // this set existed, so its parses would be static: it goes.
        let freeable = crate::ast::published_paths();
        if !freeable.is_empty()
            && let Some(early) = early.take()
        {
            early.discard();
        }
        // A host with its own file cache (`CompilerHost::prefetch_parses`)
        // gets no workers.
        let mut workers = if self.single_threaded || !loader.host.prefetch_parses() {
            0
        } else {
            prefetch_worker_count()
        };
        // PERF: a later `tsc -b` program gets its shared `.d.ts` and `.json`
        // files from the build host's cache, and a language server project
        // that is made again gets most files from the parse cache. A worker
        // parse of such a file is not used: it takes CPU, and the loader
        // waits for running parses at the end. The workers still resolve
        // their references, as Go parse tasks do for a file that the host
        // gives from its cache.
        let cached = if workers == 0 {
            FxHashMap::default()
        } else {
            loader.host.cached_source_files()
        };
        // When the host gives every root file from its cache, no worker
        // parse can be used, so no worker starts. The loader parses the
        // other files itself, as a load with no workers.
        if !cached.is_empty() && all_roots_cached(loader, roots, &cached) {
            CACHED_LOADS.fetch_add(1, AtomicOrdering::Relaxed);
            workers = 0;
        }
        if workers == 0 || cfg!(target_family = "wasm") {
            if let Some(early) = early {
                early.discard();
            }
            self.start(loader, ROOTS, 0);
            self.run_queue(loader, None);
            return;
        }
        POOL_LOADS.fetch_add(1, AtomicOrdering::Relaxed);
        let config = PrefetchConfig::of_loader(loader);
        // The workers use the cache of the loader's file system
        // (`SharedStatCache`). Only on the plain OS file system: another
        // file system caches other files than the workers read. It is set
        // before the resolve config, so a worker's resolver sees it
        // (`WorkerResolver::new`).
        let build_host_cache = loader
            .host
            .stat_cache()
            .filter(|_| loader.host.is_plain_os_fs());
        let resolve = WorkerResolveConfig::of_loader(loader);
        // An early pool whose workers resolve already (its root jobs) fits
        // only with the same config, and with no host cache, which they
        // did not see.
        let fits = |pool: &PrefetchPool| {
            pool.shared.config == config
                && pool.shared.resolve.get().is_none_or(|early| {
                    build_host_cache.is_none()
                        && match (early, &resolve) {
                            (Some(early), Some(resolve)) => early.same(resolve),
                            (early, resolve) => early.is_none() && resolve.is_none(),
                        }
                })
        };
        let mut pool = match early {
            Some(pool) if fits(&pool) => pool,
            other => {
                if let Some(other) = other {
                    other.discard();
                }
                PrefetchPool::new(config, false)
            }
        };
        pool.add_workers(workers);
        pool.shared
            .count(|c| c.loader_started = Some(std::time::Instant::now()));
        if let Some(cache) = build_host_cache {
            cache.start_load();
            let _ = pool.shared.stats.host.set(cache);
        }
        // An early pool with root jobs has this config already.
        let roots_queued = pool.shared.resolve.set(resolve).is_err();
        {
            let mut queue = lock(&pool.shared.queue);
            queue.cached = cached;
            queue.freeable = freeable;
        }
        // A program that does not use the sources of its references loads
        // their output `.d.ts` files in place of the sources (Go
        // `getParseFileRedirect`), so the workers parse those.
        if !loader.opts.can_use_project_reference_source() {
            let redirects: FxHashMap<String, (String, Path)> = loader
                .project_reference_file_mapper
                .borrow()
                .source_to_project_reference
                .values()
                .filter(|reference| !reference.output_dts.is_empty())
                .map(|reference| {
                    let output = reference.output_dts.clone();
                    let path = loader.to_path(&output);
                    (reference.source.clone(), (output, path))
                })
                .collect();
            lock(&pool.shared.queue).redirects = redirects;
        }
        let prefetch = PrefetchGuard::install(pool.shared.clone());
        // The OS can refuse every worker.
        if pool.workers > 0 {
            self.workers = Some(pool.shared.clone());
            // Only when the workers make whole loads. A content mapper sees
            // the order of the loads.
            self.in_order =
                loader.shared_resolution.is_none() || !loader.content_mapper_extensions.is_empty();
        }
        self.start(loader, ROOTS, 0);
        if !roots_queued {
            pool.shared.rank_roots(
                &self.tasks[ROOTS].sub_tasks,
                ROOT_RANK_PER_WORKER * pool.workers,
            );
        }
        // The root jobs are queued now, so the added workers start at once.
        pool.add_workers(workers + extra_worker_count(large));
        self.run_queue(loader, Some(&mut pool));
        self.workers = None;
        // Closes the queue, then waits for the workers.
        drop(prefetch);
        let shared = pool.shared.clone();
        drop(pool);
        // The program keeps the lookups of the plain OS host's load for the
        // thread that finishes its symlink cache (`HostStatCache`). A `tsc
        // -b` host keeps its own (`CompilerHost::stat_cache`).
        if loader.host.is_plain_os_fs() && shared.stats.host.get().is_none() {
            self.load_stats = Some(HostStatCache::Load(shared.stats.clone()));
        }
        // PERF: the state of the workers is freed beside the rest of the
        // load, as Go's GC frees it, or not at all, as the state of the loader.
        // The free thread (`goport-free`) is one for each process.
        if super::file_loader::keeps_loader_state() {
            std::mem::forget(shared);
        } else {
            crate::execute::build::build_task::drop_in_background(shared);
        }
    }

    // Go: core/workgroup.go singleThreadedWorkGroup.RunAndWait
    // PORT: with `go_work_group_task`, a Go panic in a queued func ends the
    // run as it does in Go.
    // PORT: with the parse workers (`pool`), a run that opened a mapper
    // project queues the content-mapped jobs (`queue_mapped_prefetch`).
    fn run_queue(&mut self, loader: &FileLoader, mut pool: Option<&mut PrefetchPool>) {
        loop {
            while let Some(queued) = self.queue.pop() {
                if let Queued::Path(data) = queued
                    && self.waits_for_worker(data)
                {
                    continue;
                }
                if self.single_threaded {
                    self.run(loader, queued);
                } else {
                    crate::core::go_work_group_task(|| self.run(loader, queued));
                }
                if self.order_decides && !self.in_order {
                    self.start_in_order(loader);
                }
                if let Some(pool) = pool.as_deref_mut()
                    && loader.mapped_prefetch_ready.replace(false)
                {
                    self.queue_mapped_prefetch(loader, pool);
                }
            }
            let Some(workers) = self.workers.as_ref().filter(|_| self.waiting > 0) else {
                return;
            };
            for path in workers.take_done() {
                if let Some(&data) = self.data_by_path.get(&path.id())
                    && std::mem::take(&mut self.data[data].waits)
                {
                    self.waiting -= 1;
                    self.queue.push(Queued::Path(data));
                }
            }
        }
    }

    /// Marks the path when a parse worker will end the job of its file. It
    /// has one file name (`order_decides`).
    fn waits_for_worker(&mut self, data: usize) -> bool {
        let path = &mut self.data[data];
        let task = &self.tasks[path.first_task];
        let runs = |workers: &PrefetchShared| workers.works_on(&task.normalized_file_path);
        if !path.waits && !task.loaded && self.workers.as_deref().is_some_and(runs) {
            path.waits = true;
            self.waiting += 1;
        }
        path.waits
    }

    /// Starts again in the order of `--singleThreaded`. The loads stay for
    /// the new tasks of their files (`load`).
    fn start_in_order(&mut self, loader: &FileLoader) {
        let mut tasks = std::mem::take(&mut self.tasks);
        for task in &mut tasks {
            self.maps.give_back(task);
        }
        let sub_tasks = unstarted(std::mem::take(&mut tasks[ROOTS].sub_tasks));
        *self = FilesParser {
            tasks: frees(vec![ParseTask {
                sub_tasks,
                ..ParseTask::default()
            }]),
            loads: (tasks.drain(..))
                .filter(|task| task.loaded)
                .map(|task| (task.normalized_file_path.id(), task))
                .collect(),
            workers: self.workers.take(),
            ..FilesParser::new(self.max_depth, self.single_threaded)
        };
        self.start(loader, ROOTS, 0);
    }

    /// Queues the worker jobs of the content-mapped files of the queued
    /// tasks once the loader's transform of a first file opened their
    /// mapper project (`FileLoader::note_content_mapper_transform`), and
    /// starts the workers of such jobs the first time. Later tasks get
    /// their jobs when they are queued (`start`), so the workers start
    /// also when no mapped task waits yet (the mapped files that later
    /// imports reach).
    // PORT: not in Go (see `PrefetchJob::mapped`).
    fn queue_mapped_prefetch(&self, loader: &FileLoader, pool: &mut PrefetchPool) {
        let mut seen = FxHashSet::default();
        let requests: Vec<PrefetchRequest> = self
            .queue
            .iter()
            .map(|queued| match queued {
                Queued::Reference { data, .. } | Queued::Path(data) => *data,
            })
            .filter(|data| seen.insert(*data))
            .flat_map(|data| self.data[data].tasks())
            .map(|task| &self.tasks[task])
            .filter(|task| !task.loaded)
            .filter_map(|task| self.prefetch_request(loader, task))
            .filter(|request| matches!(request, PrefetchRequest::Mapped(..)))
            .collect();
        pool.shared.queue_batch(requests);
        if !pool.mapped_workers {
            pool.mapped_workers = true;
            pool.add_mapped_workers(mapped_worker_count());
        }
    }

    /// Queues the references of the task `parent`.
    // Go: filesparser.go:273 (*filesParser).start
    fn start(&mut self, loader: &FileLoader, parent: usize, depth: i32) {
        let mut new_tasks = Vec::new();
        let mut sub_tasks = std::mem::take(&mut self.tasks[parent].sub_tasks);
        self.references += sub_tasks.len();
        for (index, sub_task) in sub_tasks.iter_mut().enumerate() {
            set_task_path(loader, sub_task);
            let depth = depth + i32::from(sub_task.increase_depth);
            let next = self.data.len();
            let data = *self.data_by_path.entry(sub_task.path.id()).or_insert(next);
            if data == next {
                let first_task = self.add_task(parent, sub_task, data);
                if !self.elides(sub_task, depth) {
                    new_tasks.push(first_task);
                }
                self.data.push(ParseTaskData {
                    first_task,
                    more_tasks: Vec::new(),
                    // PORT: Go `math.MaxInt`. Depths are small, so `i32::MAX` gives the same comparisons.
                    lowest_depth: i32::MAX,
                    started_sub_tasks: false,
                    package: None,
                    elided: None,
                    start_sub_tasks: false,
                    lowered: false,
                    waits: false,
                });
            }
            if self.in_order {
                self.queue.push(Queued::Reference {
                    parent,
                    index,
                    depth,
                    data,
                });
            } else if self.join(parent, sub_task, depth, data) && !self.data[data].waits {
                self.queue.push(Queued::Path(data));
            }
        }
        self.tasks[parent].sub_tasks = sub_tasks;
        let Some(shared) = PREFETCH.with(|p| p.borrow().clone()) else {
            return;
        };
        // The files with no job yet: a worker asks only for the references
        // that it reads itself.
        let requests: Vec<PrefetchRequest> = new_tasks
            .into_iter()
            .map(|task| &self.tasks[task])
            .filter(|task| shared.job(&task.normalized_file_path).is_none())
            .filter_map(|task| self.prefetch_request(loader, task))
            .collect();
        if !requests.is_empty() {
            shared.queue_batch(requests);
        }
    }

    /// The new task of `sub_task`, a reference of the task `parent`. `data` is
    /// the index of its path.
    fn add_task(&mut self, parent: usize, sub_task: &mut SubTask, data: usize) -> usize {
        let index = self.tasks.len();
        sub_task.task = NonZeroUsize::new(index);
        sub_task.made_task = true;
        let file = match sub_task.kind {
            TaskKind::Supplemental(index) => self.tasks[parent]
                .file
                .as_ref()
                .map(|file| file.supplemental_source_files()[index as usize].clone()),
            _ => None,
        };
        self.tasks.push(ParseTask {
            normalized_file_path: sub_task.file_name.clone(),
            path: sub_task.path.clone(),
            kind: sub_task.kind,
            file,
            lib_file: sub_task.lib_file.clone(),
            include_reason: sub_task.include_reason.clone(),
            data,
            ..ParseTask::default()
        });
        index
    }

    /// Go: the depth limit drops the reference.
    fn elides(&self, sub_task: &SubTask, depth: i32) -> bool {
        sub_task.elide_on_depth && depth > self.max_depth
    }

    // Go: filesparser.go:288 (*filesParser).start, the queued function
    fn run(&mut self, loader: &FileLoader, queued: Queued) {
        match queued {
            Queued::Reference {
                parent,
                index,
                depth,
                data,
            } => {
                let mut sub_task = std::mem::take(&mut self.tasks[parent].sub_tasks[index]);
                let has_work = self.join(parent, &mut sub_task, depth, data);
                self.tasks[parent].sub_tasks[index] = sub_task;
                if has_work {
                    self.run_path(loader, data);
                }
            }
            Queued::Path(data) => self.run_path(loader, data),
        }
    }

    /// Joins a reference of the task `parent` with its path. True when the
    /// path has something to do (`run_path`).
    // Go: filesparser.go:288 (*filesParser).start, the queued function up to
    // the loop over the tasks of the path
    fn join(&mut self, parent: usize, sub_task: &mut SubTask, depth: i32, data: usize) -> bool {
        let mut start_sub_tasks = false;
        if !sub_task.made_task {
            let existing = self.data[data]
                .tasks()
                .find(|&task| self.tasks[task].normalized_file_path == sub_task.file_name);
            if let Some(task) = existing {
                sub_task.task = NonZeroUsize::new(task);
                let task = &self.tasks[task];
                self.order_decides |=
                    task.kind != sub_task.kind || task.lib_file != sub_task.lib_file;
            } else {
                self.order_decides = true;
                let task = self.add_task(parent, sub_task, data);
                self.data[data].more_tasks.push(task);
                // This is new task for file name - so load subtasks if there was loading for any other casing
                start_sub_tasks = self.data[data].started_sub_tasks;
            }
        }

        let elided = self.elides(sub_task, depth);
        let path = &mut self.data[data];
        // Propagate packageId to data if we have one and data doesn't yet
        match (&path.package, &sub_task.package) {
            (None, Some(package)) => {
                let next = self.packages.len();
                let index = self.packages.entry(package.package_id.clone());
                path.package = Some((package.clone(), *index.or_insert(next)));
            }
            (Some((first, _)), Some(package)) => {
                self.order_decides |= first.package_id != package.package_id;
            }
            (_, None) => {}
        }

        let lowered = depth < path.lowest_depth;
        if lowered {
            // If we're seeing this task at a lower depth than before,
            // reprocess its subtasks to ensure they are loaded.
            path.lowest_depth = depth;
            start_sub_tasks = true;
            path.started_sub_tasks = true;
        }

        self.order_decides |= *path.elided.get_or_insert(elided) != elided;
        if elided {
            return false;
        }
        path.start_sub_tasks |= start_sub_tasks;
        path.lowered |= lowered;
        start_sub_tasks || path.tasks().any(|task| !self.tasks[task].loaded)
    }

    /// Loads the files of a path that are not loaded, and starts their
    /// references.
    // Go: filesparser.go:318 (*filesParser).start, the loop over the tasks
    // of the path
    fn run_path(&mut self, loader: &FileLoader, data: usize) {
        let path = &mut self.data[data];
        let start_sub_tasks = std::mem::take(&mut path.start_sub_tasks);
        let lowered = std::mem::take(&mut path.lowered);
        for at in 0..=self.data[data].more_tasks.len() {
            let task = match at {
                0 => self.data[data].first_task,
                at => self.data[data].more_tasks[at - 1],
            };
            let mut load_sub_tasks = start_sub_tasks;
            if !self.tasks[task].loaded {
                self.load(loader, task);
                let case_hash = self.tasks[task].case_hash;
                self.may_differ_in_case |= !self.case_hashes.insert(case_hash);
                self.order_decides |= self.tasks[task].used_include_reason;
                if self.tasks[task].redirected {
                    // Always load redirected task
                    load_sub_tasks = true;
                    self.data[data].started_sub_tasks = true;
                }
            }
            if load_sub_tasks && (lowered || !self.tasks[task].started_sub_tasks) {
                self.tasks[task].started_sub_tasks = true;
                self.start(loader, task, self.data[data].lowest_depth);
            }
        }
    }

    /// Loads the file of a task, or takes the load that it had before
    /// `start_in_order`.
    fn load(&mut self, loader: &FileLoader, task: usize) {
        let task = &mut self.tasks[task];
        if let Some(load) = self.loads.remove(&task.normalized_file_path.id())
            && load.kind == task.kind
            && load.lib_file == task.lib_file
            && !load.used_include_reason
        {
            *task = ParseTask {
                include_reason: task.include_reason.take(),
                started_sub_tasks: false,
                data: task.data,
                sub_tasks: unstarted(load.sub_tasks),
                ..load
            };
        } else {
            if let Some(workers) = self.workers.as_ref().filter(|_| self.in_order) {
                workers.finish(&task.normalized_file_path);
            }
            task.load(loader);
        }
        self.maps.take(task);
    }

    /// The parse of a task's file that the parse workers can do ahead of
    /// the loader. A wrong guess only costs worker time: the loader uses a
    /// worker parse only when it gives the same result (`take_prefetched`).
    fn prefetch_request(&self, loader: &FileLoader, task: &ParseTask) -> Option<PrefetchRequest> {
        // tsgo#4712: the loader never parses a content mapper supplemental
        // file (it comes with its task).
        if task.kind != TaskKind::File {
            return None;
        }
        let file_name = &task.normalized_file_path;
        // tsgo#4712: the host transforms a content-mapped file. PORT: a
        // worker sends its transform and parses the virtual text ahead,
        // once the loader's transform of a file of the mapper opened the
        // mapper project (`FileLoader::concurrent_content_mapper_transform`);
        // the host takes the result (`take_prefetched_mapped`).
        let mapped = if !loader.content_mapper_extensions.is_empty()
            && file_extension_is_one_of(
                file_name,
                &loader
                    .content_mapper_extensions
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            ) {
            Some(loader.concurrent_content_mapper_transform(file_name)?)
        } else {
            None
        };
        let script_kind = get_script_kind_from_file_name(file_name);
        if mapped.is_none()
            && (script_kind == ScriptKind::UNKNOWN
                || !has_extension(file_name)
                || !loader
                    .opts
                    .config
                    .compiler_options()
                    .allow_non_ts_extensions
                    .is_true()
                    && !loader.is_supported_extension(&get_canonical_file_name(
                        file_name,
                        loader.compare_paths_options.use_case_sensitive_file_names,
                    )))
        {
            return None;
        }
        let opts = SourceFileParseOptions {
            file_name: file_name.as_str().to_string(),
            path: task.path.clone(),
            // PORT: the metadata (package.json scope) is not known yet. Most
            // parses do not read these options; a parse that read other
            // options than the loader passes is not used.
            external_module_indicator_options: get_external_module_indicator_options(
                file_name,
                &loader.opts.config.compiler_options(),
                &SourceFileMetaData::default(),
            ),
        };
        Some(match mapped {
            Some(transform) => PrefetchRequest::Mapped(opts, transform),
            None => PrefetchRequest::New(opts, script_kind),
        })
    }

    // Go: filesparser.go:337 (*filesParser).getProcessedFiles
    pub fn get_processed_files(&mut self, loader: &FileLoader) -> ProcessedFiles {
        let total_file_count = loader.total_file_count.get() as usize;
        let lib_file_count = loader.lib_file_count.get() as usize;

        let mut missing_files: Vec<String> = Vec::new();
        let mut duplicate_source_files: Vec<DuplicateSourceFile> = Vec::new();
        let mut files: Vec<Arc<SourceFile>> = Vec::with_capacity(total_file_count - lib_file_count);
        let mut outside_root: Vec<Path> = Vec::new();
        // totalFileCount here since we append files to it later to construct the final list
        let mut lib_files: Vec<Arc<SourceFile>> = Vec::with_capacity(total_file_count);

        let mut files_by_path: FxHashMap<Path, Arc<SourceFile>> =
            FxHashMap::with_capacity_and_hasher(total_file_count, Default::default());
        let mut include_processor = IncludeProcessor::default();
        let mut output_file_to_project_reference_source: Option<FxHashMap<Path, String>> =
            if !loader.opts.can_use_project_reference_source() {
                Some(FxHashMap::default())
            } else {
                None
            };
        let mut type_resolutions_in_file: FxHashMap<
            Path,
            ModeAwareCache<Rc<ResolvedTypeReferenceDirective>>,
        > = FxHashMap::default();
        let mut jsx_runtime_import_specifiers: Option<FxHashMap<Path, JsxRuntimeImportSpecifier>> =
            None;
        let mut import_helpers_import_specifiers: Option<FxHashMap<Path, Node>> = None;
        let mut lib_files_map: FxHashMap<Path, Arc<LibFile>> =
            FxHashMap::with_capacity_and_hasher(lib_file_count, Default::default());

        let mut redirect_targets_map: Option<FxHashMap<Path, Vec<String>>> = None;
        let mut redirect_files_by_path: Option<FxHashMap<Path, RedirectsFile>> = None;
        // Go packageIdToSourceFile: the task of the first file of each package
        // id, by its index in `packages`.
        let mut package_id_to_source_file: Option<Vec<Option<usize>>> = None;
        if !loader
            .opts
            .config
            .compiler_options()
            .deduplicate_packages
            .is_false()
        {
            redirect_targets_map = Some(FxHashMap::default());
            package_id_to_source_file = Some(vec![None; self.packages.len()]);
        }

        // PORT: the Go closure `collectFiles` is a recursive method of the
        // walk state.
        const NO_PLACE: u32 = u32::MAX;
        struct Collector<'a> {
            loader: &'a FileLoader,
            parser: &'a mut FilesParser,
            /// Go `seen map[*parseTaskData]string`: for each path the task
            /// that was seen first.
            seen: Vec<Option<usize>>,
            missing_files: &'a mut Vec<String>,
            duplicate_source_files: &'a mut Vec<DuplicateSourceFile>,
            files: &'a mut Vec<Arc<SourceFile>>,
            outside_root: &'a mut Vec<Path>,
            lib_files: &'a mut Vec<Arc<SourceFile>>,
            files_by_path: &'a mut FxHashMap<Path, Arc<SourceFile>>,
            /// `None` when no two loaded paths differ only in case.
            tasks_seen_by_name_ignore_case: Option<FxHashMap<String, usize>>,
            include_processor: &'a mut IncludeProcessor,
            output_file_to_project_reference_source: &'a mut Option<FxHashMap<Path, String>>,
            noted_resolutions: &'a mut Vec<Arc<ResolvedModule>>,
            found_searching_node_modules: &'a mut FxHashSet<Path>,
            type_resolutions_in_file:
                &'a mut FxHashMap<Path, ModeAwareCache<Rc<ResolvedTypeReferenceDirective>>>,
            jsx_runtime_import_specifiers:
                &'a mut Option<FxHashMap<Path, JsxRuntimeImportSpecifier>>,
            import_helpers_import_specifiers: &'a mut Option<FxHashMap<Path, Node>>,
            lib_files_map: &'a mut FxHashMap<Path, Arc<LibFile>>,
            redirect_targets_map: &'a mut Option<FxHashMap<Path, Vec<String>>>,
            redirect_files_by_path: &'a mut Option<FxHashMap<Path, RedirectsFile>>,
            package_id_to_source_file: &'a mut Option<Vec<Option<usize>>>,
            /// In fast mode: the files that `files` import.
            import_graph: Option<ImportGraph>,
            /// For `import_graph`: the position in `files` of each task.
            places: Vec<u32>,
            /// Tasks that have the file of another task.
            same_places: Vec<(usize, usize)>,
            // PORT: Go `map[*parseTaskData]*collections.Set[string]`, made on first use.
            recorded_duplicates: FxHashMap<usize, FxHashSet<Path>>,
            total_file_count: usize,
        }

        impl Collector<'_> {
            /// Notes the imports of `task`, the file that comes next in
            /// `files`. Until `end_import_graph` they are tasks.
            fn add_imports(&mut self, task: usize, sub_tasks: &[SubTask]) {
                let Some(graph) = &mut self.import_graph else {
                    return;
                };
                self.places[task] = self.files.len() as u32;
                for sub_task in sub_tasks {
                    if let Some(reason) = &sub_task.include_reason
                        && reason.kind == FileIncludeKind::IMPORT
                        && let Some(import) = sub_task.task
                    {
                        graph.imports.push(import.get() as u32);
                    }
                }
                graph.ends.push(graph.imports.len() as u32);
            }

            /// The import graph.
            fn end_import_graph(mut self) -> ImportGraph {
                // They come before `files` in the program.
                let lib_files = self.lib_files.len();
                let graph = self.import_graph.take().unwrap_or_default();
                for (task, same) in self.same_places {
                    self.places[task] = self.places[same];
                }
                let mut result = ImportGraph::default();
                result.ends.resize(lib_files, 0);
                let mut start = 0;
                for (file, end) in graph.ends.into_iter().enumerate() {
                    let imports = graph.imports[start..end as usize].iter();
                    start = end as usize;
                    let places = imports.map(|&task| self.places[task as usize]);
                    let places = places.filter(|&at| at != NO_PLACE && at != file as u32);
                    let places = places.map(|at| at + lib_files as u32);
                    result.imports.extend(places);
                    result.ends.push(result.imports.len() as u32);
                }
                result
            }

            /// Go `append(duplicateSourceFiles, ..)` for the file of `task`.
            fn add_duplicate(&mut self, task: usize) {
                let Some(file) = &self.parser.tasks[task].file else {
                    return;
                };
                self.duplicate_source_files.push(DuplicateSourceFile {
                    parse_options: file.parse_options().clone(),
                    content_mapper_parse_options: file.content_mapper_parse_options().clone(),
                    text: file.text.clone(),
                    hash: file.hash.get().copied(),
                    script_kind: file.script_kind,
                    content_mapper: file.content_mapper().to_string(),
                    is_content_mapper_failure_stub: file.is_content_mapper_failure_stub(),
                });
            }

            /// `seen` and `task` name one file with different casing.
            fn add_casing_diagnostic(&mut self, seen: usize, task: usize, sub_task: &SubTask) {
                self.include_processor
                    .add_processing_diagnostics_for_file_casing(
                        &self.parser.tasks[seen].path,
                        &self.parser.tasks[seen].normalized_file_path,
                        &self.parser.tasks[task].normalized_file_path,
                        Rc::new(
                            sub_task
                                .include_reason
                                .clone()
                                .expect("nil pointer dereference: includeReason"),
                        ),
                    );
            }

            // Go: filesparser.go:598 (*filesParser).addIncludeReason
            fn add_include_reason(&mut self, mut task: usize, reason: &FileIncludeReason) {
                while self.parser.tasks[task].redirected {
                    // Go follows its own task of the output. It is not loaded
                    // when an earlier reference loaded the output.
                    match &self.parser.tasks[task].sub_tasks[0] {
                        SubTask {
                            task: Some(output),
                            made_task: true,
                            ..
                        } => task = output.get(),
                        _ => return,
                    }
                }
                let task = &self.parser.tasks[task];
                if task.loaded {
                    Rc::make_mut(&mut self.include_processor.file_include_reasons)
                        .add(&task.path, reason.clone());
                }
            }

            // Go: filesparser.go:386 collectFiles
            fn collect_files(&mut self, sub_tasks: &[SubTask]) {
                let loader = self.loader;
                for sub_task in sub_tasks {
                    // The references of its file did not start, so Go has only
                    // the task of the reference, which is not loaded.
                    let Some(id) = sub_task.task.map(NonZeroUsize::get) else {
                        continue;
                    };
                    let redirected = self.parser.tasks[id].redirected;
                    // Exclude automatic type directive tasks from include reason processing,
                    // as these are internal implementation details and should not contribute
                    // to the reasons for including files.
                    // PORT: a Go task with a redirect gives its reason to the
                    // redirected task (`redirect`), which the walk of its sub
                    // tasks adds.
                    if sub_task.kind != TaskKind::TypeDirectives
                        && !(redirected && sub_task.made_task)
                        && let Some(reason) = &sub_task.include_reason
                    {
                        self.add_include_reason(id, reason);
                    }
                    if !self.parser.tasks[id].loaded {
                        continue;
                    }
                    // ensure we only walk each task once
                    let data = self.parser.tasks[id].data;
                    match self.seen[data] {
                        Some(seen) if seen == id => continue,
                        Some(seen) => {
                            if self
                                .recorded_duplicates
                                .entry(data)
                                .or_default()
                                .insert(self.parser.tasks[id].normalized_file_path.clone())
                            {
                                self.add_duplicate(id);
                            }
                            // Check if it differs only in drive letters its ok to ignore that error:
                            if !loader
                                .opts
                                .config
                                .compiler_options()
                                .force_consistent_casing_in_file_names
                                .is_false()
                            {
                                let absolute = |task: usize| {
                                    get_normalized_absolute_path_without_root(
                                        &self.parser.tasks[task].normalized_file_path,
                                        &loader.compare_paths_options.current_directory,
                                    )
                                };
                                if absolute(seen) != absolute(id) {
                                    self.add_casing_diagnostic(seen, id, sub_task);
                                }
                            }
                            continue;
                        }
                        None => self.seen[data] = Some(id),
                    }
                    if let Some(tasks_seen) = &mut self.tasks_seen_by_name_ignore_case {
                        let path_lower_case = self.parser.tasks[id].path.case_insensitive_key();
                        match tasks_seen.entry(path_lower_case) {
                            hashbrown::hash_map::Entry::Occupied(entry) => {
                                let seen = *entry.get();
                                self.add_casing_diagnostic(seen, id, sub_task);
                            }
                            hashbrown::hash_map::Entry::Vacant(entry) => {
                                entry.insert(id);
                            }
                        }
                    }

                    let task = &mut self.parser.tasks[id];
                    for trace in task
                        .type_resolutions_trace
                        .iter()
                        .chain(&task.resolutions_trace)
                    {
                        loader.host.trace(trace.message, trace.args.clone());
                    }

                    let has_file = task.file.is_some();
                    let found_searching_node_modules = self.parser.data[data].lowest_depth > 0;
                    if let Some(package_id_to_source_file) = &mut self.package_id_to_source_file
                        && let Some((_, package)) = self.parser.data[data].package
                    {
                        let first = &mut package_id_to_source_file[package];
                        if let Some(first) = *first {
                            let package_id_file = self.parser.tasks[first].file.clone();
                            let package_id_file = package_id_file.expect("it has a file");
                            self.same_places.push((id, first));
                            self.add_duplicate(id);
                            let task = &self.parser.tasks[id];
                            self.redirect_targets_map
                                .as_mut()
                                .expect("redirectTargetsMap is set with packageIdToSourceFile")
                                .entry(package_id_file.path().clone())
                                .or_default()
                                .push(task.normalized_file_path.as_str().to_string());
                            let redirect_files_by_path =
                                self.redirect_files_by_path.get_or_insert_with(|| {
                                    FxHashMap::with_capacity_and_hasher(
                                        self.total_file_count,
                                        Default::default(),
                                    )
                                });
                            let index = (self.files.len() + redirect_files_by_path.len()) as i32;
                            redirect_files_by_path.insert(
                                task.path.clone(),
                                RedirectsFile {
                                    index,
                                    file_name: task.normalized_file_path.as_str().to_string(),
                                    path: task.path.clone(),
                                    target: package_id_file.path().clone(),
                                },
                            );
                            self.files_by_path
                                .insert(task.path.clone(), package_id_file);
                            if found_searching_node_modules {
                                self.found_searching_node_modules.insert(task.path.clone());
                            }
                            continue;
                        } else if has_file {
                            *first = Some(id);
                        }
                    }

                    // A reference back to a redirected task reads its one sub
                    // task (`add_include_reason`).
                    let sub_tasks = &mut self.parser.tasks[id].sub_tasks;
                    let sub_tasks = frees(if redirected {
                        sub_tasks.clone()
                    } else {
                        std::mem::take(sub_tasks)
                    });
                    self.collect_files(&sub_tasks);
                    // PERF: nothing reads a task after its file is collected,
                    // so its maps move out of it.
                    let task = &mut self.parser.tasks[id];
                    // Exclude automatic type directive tasks from include reason processing,
                    // as these are internal implementation details and should not contribute
                    // to the reasons for including files.
                    if redirected {
                        if !loader.opts.can_use_project_reference_source() {
                            self.output_file_to_project_reference_source
                                .as_mut()
                                .expect("outputFileToProjectReferenceSource is set when project reference source is not used")
                                .insert(
                                    sub_tasks[0].path.clone(),
                                    task.normalized_file_path.as_str().to_string(),
                                );
                        }
                        if let Some(output) = sub_tasks[0].task {
                            self.same_places.push((id, output.get()));
                        }
                        continue;
                    }
                    if task.kind != TaskKind::TypeDirectives
                        && task.file.is_some()
                        && task.lib_file.is_none()
                    {
                        self.add_imports(id, &sub_tasks);
                    }

                    let task = &mut self.parser.tasks[id];
                    let path = task.path.clone();
                    self.include_processor
                        .processing_diagnostics
                        .append(&mut task.processing_diagnostics);
                    if task.kind == TaskKind::TypeDirectives {
                        self.type_resolutions_in_file
                            .insert(path, std::mem::take(&mut task.type_resolutions_in_file));
                        continue;
                    }

                    let Some(file) = &task.file else {
                        // !!! sheetal file preprocessing diagnostic explaining getSourceFileFromReferenceWorker
                        self.include_processor
                            .processing_diagnostics
                            .extend(loader.missing_listed_root(task));
                        self.missing_files
                            .push(task.normalized_file_path.as_str().to_string());
                        continue;
                    };

                    // !!! sheetal todo porting
                    if let Some(lib_file) = &task.lib_file {
                        self.lib_files.push(file.clone());
                        self.lib_files_map.insert(path.clone(), lib_file.clone());
                    } else {
                        self.files.push(file.clone());
                    }
                    if task.outside_root {
                        self.outside_root.push(path.clone());
                    }
                    self.files_by_path.insert(path.clone(), file.clone());
                    // PORT: Go adds an empty map too, which no reader sees.
                    if !task.type_resolutions_in_file.is_empty() {
                        self.type_resolutions_in_file.insert(
                            path.clone(),
                            std::mem::take(&mut task.type_resolutions_in_file),
                        );
                    }
                    if let Some(specifier) = task.jsx_runtime_import_specifier.take() {
                        self.jsx_runtime_import_specifiers
                            .get_or_insert_with(FxHashMap::default)
                            .insert(path.clone(), specifier);
                    }
                    if task.import_helpers_import_specifier.is_some() {
                        self.import_helpers_import_specifiers
                            .get_or_insert_with(FxHashMap::default)
                            .insert(path.clone(), task.import_helpers_import_specifier);
                    }
                    self.noted_resolutions.append(&mut task.noted);
                    if found_searching_node_modules {
                        self.found_searching_node_modules.insert(path);
                    }
                    if !task.is_in_maps {
                        self.parser.maps.set(task);
                    }
                }
            }
        }

        let mut noted_resolutions = Vec::new();
        let mut found_searching_node_modules =
            FxHashSet::with_capacity_and_hasher(total_file_count, Default::default());
        let roots = std::mem::take(&mut self.tasks[ROOTS].sub_tasks);
        include_processor.file_include_reasons =
            Rc::new(FileIncludeReasons::with_capacity(self.references));
        let mut collector = Collector {
            loader,
            seen: vec![None; self.data.len()],
            tasks_seen_by_name_ignore_case: (self.may_differ_in_case
                && loader.compare_paths_options.use_case_sensitive_file_names)
                .then(FxHashMap::default),
            missing_files: &mut missing_files,
            duplicate_source_files: &mut duplicate_source_files,
            files: &mut files,
            outside_root: &mut outside_root,
            lib_files: &mut lib_files,
            files_by_path: &mut files_by_path,
            include_processor: &mut include_processor,
            output_file_to_project_reference_source: &mut output_file_to_project_reference_source,
            noted_resolutions: &mut noted_resolutions,
            found_searching_node_modules: &mut found_searching_node_modules,
            type_resolutions_in_file: &mut type_resolutions_in_file,
            jsx_runtime_import_specifiers: &mut jsx_runtime_import_specifiers,
            import_helpers_import_specifiers: &mut import_helpers_import_specifiers,
            lib_files_map: &mut lib_files_map,
            redirect_targets_map: &mut redirect_targets_map,
            redirect_files_by_path: &mut redirect_files_by_path,
            package_id_to_source_file: &mut package_id_to_source_file,
            recorded_duplicates: FxHashMap::default(),
            total_file_count,
            import_graph: crate::fast_mode::enabled().then(ImportGraph::default),
            places: vec![NO_PLACE; self.tasks.len()],
            same_places: Vec::new(),
            parser: self,
        };
        collector.collect_files(&roots);
        let import_graph = collector.end_import_graph();
        loader.sort_libs(&mut lib_files);

        let lib_files_len = lib_files.len() as i32;
        let mut all_files = lib_files;
        all_files.extend(files);
        let mut maps = std::mem::take(&mut self.maps);
        if maps.source_file_meta_datas.len() > all_files.len() {
            let paths: FxHashSet<PathId> = all_files.iter().map(|f| f.path().id()).collect();
            let has = |path: &Path| paths.contains(&path.id());
            maps.resolved_modules.retain(|path, _| has(path));
            maps.source_file_meta_datas.retain(|path, _| has(path));
        }
        if let Some(redirect_files_by_path) = redirect_files_by_path.as_mut() {
            for redirect_file in redirect_files_by_path.values_mut() {
                redirect_file.index += lib_files_len;
            }
        }

        let mut keys: Vec<Path> = loader
            .path_for_lib_file_resolutions
            .borrow()
            .keys()
            .cloned()
            .collect();
        // PORT: Go sorts by the bytes of the paths (see `compare_go_bytes`).
        stable_sort_by(&mut keys, |a, b| compare_go_bytes(a.as_str(), b.as_str()));
        for key in keys {
            let value = loader
                .path_for_lib_file_resolutions
                .borrow()
                .get(&key)
                .cloned()
                .expect("key from the map");
            let mut cache: ModeAwareCache<Arc<ResolvedModule>> = ModeAwareCache::default();
            cache.insert(
                ModeAwareCacheKey {
                    name: value.library_name.clone(),
                    mode: ModuleKind::COMMON_JS,
                },
                value.resolution.clone(),
            );
            noted_resolutions.extend(noted(&cache));
            maps.resolved_modules.insert(key, cache);
            for trace in &value.trace {
                loader.host.trace(trace.message, trace.args.clone());
            }
        }

        ProcessedFiles {
            synthetic_imports: Arc::new(Mutex::new(
                loader
                    .factory
                    .memory()
                    .map(NodeMemory::take)
                    .unwrap_or_default(),
            )),
            finished_processing: true,
            outside_root,
            load_stats: LoadStatCache(Cell::new(self.load_stats.take())),
            resolver: loader.resolver.clone(),
            files: Arc::new(all_files),
            duplicate_source_files,
            files_by_path: Arc::new(files_by_path),
            project_reference_file_mapper: Some(loader.project_reference_file_mapper.clone()),
            resolved_modules: Arc::new(maps.resolved_modules),
            noted_resolutions: Arc::new(noted_resolutions),
            type_resolutions_in_file: Rc::new(type_resolutions_in_file),
            source_file_meta_datas: Arc::new(maps.source_file_meta_datas),
            jsx_runtime_import_specifiers: jsx_runtime_import_specifiers.map(Arc::new),
            import_helpers_import_specifiers: import_helpers_import_specifiers.map(Arc::new),
            source_files_found_searching_node_modules: Arc::new(found_searching_node_modules),
            lib_files: Arc::new(lib_files_map),
            import_graph: Arc::new(import_graph),
            missing_files,
            include_processor,
            output_file_to_project_reference_source: output_file_to_project_reference_source
                .map(Arc::new),
            redirect_targets_map: redirect_targets_map.map(Arc::new),
            redirect_files_by_path: redirect_files_by_path.map(Rc::new),
            // tsgo#4712
            content_mapper_diagnostics: loader.content_mapper_diagnostics.borrow().clone(),
        }
    }
}

/// The resolutions of a file that go to `ProcessedFiles::noted_resolutions`.
pub(super) fn noted(resolutions: &ModeAwareCache<Arc<ResolvedModule>>) -> Vec<Arc<ResolvedModule>> {
    let is_noted = |resolution: &&Arc<ResolvedModule>| {
        !resolution.original_path.is_empty() || !resolution.resolution_diagnostics.is_empty()
    };
    resolutions.values().filter(is_noted).cloned().collect()
}

/// Go `resolvedModules` and `sourceFileMetaDatas`.
// PERF: Go's `collectFiles` fills them. Here a file goes in when it is loaded:
// the loading thread mostly waits then, and each step after the last file
// delays the first check. `get_processed_files` removes the files that the
// program does not have.
#[derive(Default)]
struct FileMaps {
    resolved_modules: FxHashMap<Path, ModeAwareCache<Arc<ResolvedModule>>>,
    source_file_meta_datas: FxHashMap<Path, SourceFileMetaData>,
}

impl FileMaps {
    /// Moves the entries of a loaded task here. A second task of the path
    /// (another casing of the name) keeps its own.
    fn take(&mut self, task: &mut ParseTask) {
        if task.file.is_some() && !self.source_file_meta_datas.contains_key(&task.path) {
            task.is_in_maps = true;
            self.set(task);
        }
    }

    fn set(&mut self, task: &mut ParseTask) {
        let resolutions = std::mem::take(&mut task.resolutions_in_file);
        self.resolved_modules.insert(task.path.clone(), resolutions);
        let metadata = std::mem::take(&mut task.metadata);
        self.source_file_meta_datas
            .insert(task.path.clone(), metadata);
    }

    /// Undoes `take`.
    fn give_back(&mut self, task: &mut ParseTask) {
        if std::mem::take(&mut task.is_in_maps) {
            let resolutions = self.resolved_modules.remove(&task.path);
            task.resolutions_in_file = resolutions.unwrap_or_default();
            let metadata = self.source_file_meta_datas.remove(&task.path);
            task.metadata = metadata.unwrap_or_default();
        }
    }
}

/// Go `strings.Join(core.Flatten(supportedExtensions), "', '")`.
pub(crate) fn join_flattened_extensions(extensions: &[Vec<String>]) -> String {
    extensions
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("', '")
}

/// Go `&processingDiagnostic{kind: processingDiagnosticKindExplainingFileInclude, data: &includeExplainingDiagnostic{...}}`.
pub(crate) fn new_explaining_processing_diagnostic(
    diagnostic_reason: Option<FileIncludeReason>,
    message: &'static Message,
    args: Vec<String>,
) -> Rc<ProcessingDiagnostic> {
    Rc::new(ProcessingDiagnostic {
        kind: ProcessingDiagnosticKind::EXPLAINING_FILE_INCLUDE,
        data: ProcessingDiagnosticData::IncludeExplaining(IncludeExplainingDiagnostic {
            file: Path::default(),
            diagnostic_reason: diagnostic_reason.map(Rc::new),
            message,
            args,
        }),
    })
}

/// Go `&processingDiagnostic{kind: processingDiagnosticKindUnknownReference, data: includeReason}`.
pub(crate) fn new_unknown_reference_processing_diagnostic(
    include_reason: FileIncludeReason,
) -> Rc<ProcessingDiagnostic> {
    Rc::new(ProcessingDiagnostic {
        kind: ProcessingDiagnosticKind::UNKNOWN_REFERENCE,
        data: ProcessingDiagnosticData::FileIncludeReason(Rc::new(include_reason)),
    })
}

// ──────────────────────────────────────────────────────────────────────
// Parse prefetch
// ──────────────────────────────────────────────────────────────────────
//
// PORT: Go runs `parseTask.load` (read, parse, resolve, queue the subtasks)
// in one goroutine per task. Here a parse worker does that work for its file
// with its own resolver (`FileLoad`), and queues the files that it finds. One
// thread joins the loads (`FilesParser`), so its state needs no locks (`Rc`).
// It checks each worker result (`take_file_load`, `take_prefetched`). It makes
// the load itself when it cannot take one, with the answers that the workers
// resolved (`SharedResolutionCache`), so the output is the same.

/// Number of parse workers next to the loading thread at the start of a
/// load: those of a program that is not large (`ThreadBudget::threads`). The
/// loading thread mostly waits for them. With one core it makes the loads
/// itself. `GOPORT_PARSE_THREADS` sets it (0 turns prefetch off).
pub(crate) fn prefetch_worker_count() -> usize {
    if cfg!(target_family = "wasm") {
        return 0;
    }
    if let Some(count) = parse_threads_from_env() {
        return count;
    }
    match ThreadBudget::current().threads(false) {
        1 => 0,
        count => count,
    }
}

/// The workers for content-mapped jobs (`PrefetchPool::add_mapped_workers`):
/// as many as the other parse workers. `GOPORT_MAPPED_THREADS` sets it.
// PORT: not in Go (see `PrefetchJob::mapped`).
fn mapped_worker_count() -> usize {
    crate::switch::var("GOPORT_MAPPED_THREADS")
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(prefetch_worker_count)
}

/// The parse workers that `FilesParser::parse` adds for a large program
/// (`note_program_load`), up to `ThreadBudget::threads`. None when
/// `GOPORT_PARSE_THREADS` sets the count.
fn extra_worker_count(large: bool) -> usize {
    if parse_threads_from_env().is_some() {
        return 0;
    }
    let budget = ThreadBudget::current();
    budget.threads(large) - budget.threads(false)
}

/// The parse thread count that `GOPORT_PARSE_THREADS` sets, if any.
fn parse_threads_from_env() -> Option<usize> {
    crate::switch::var("GOPORT_PARSE_THREADS").and_then(|value| value.parse().ok())
}

/// True when a program load on this thread starts parse workers
/// (`FilesParser::parse`), unless the program is single threaded.
pub(crate) fn parse_workers_enabled() -> bool {
    prefetch_worker_count() > 0 && PREFETCH.with(|p| p.borrow().is_none())
}

/// How many of the largest root files per parse worker the workers parse
/// before the other jobs (`PrefetchShared::rank_roots`).
const ROOT_RANK_PER_WORKER: usize = 2;

/// The parse of one file by a parse worker.
struct PrefetchJob {
    /// The handle of `opts.file_name`.
    name: Path,
    opts: SourceFileParseOptions,
    script_kind: ScriptKind,
    /// The file, when the loader's host gives it from its cache
    /// (`CompilerHost::cached_source_files`). The worker does not parse
    /// such a file: it only resolves and queues its references.
    cached: Option<Weak<SourceFile>>,
    /// True when the file is freeable (`PrefetchQueue::freeable`): the
    /// worker parses it in `ast::enter_freeable_parse`, as the loader would.
    freeable: bool,
    state: Mutex<PrefetchState>,
    done: Condvar,
    /// Set with `state` locked when a loader waits on `done`
    /// (`PrefetchJob::wait_done`), so the worker that leaves the job wakes
    /// it (`PrefetchJob::settle`). A job that no loader waits for wakes
    /// none: a wake is a syscall even with no waiter.
    waited: AtomicBool,
    /// The transform of a content-mapped file: the worker parses the
    /// mapper's virtual text (`prefetch_mapped`).
    // PORT: not in Go, where the parse goroutines transform (tsgo#4712).
    mapped: Option<Arc<ConcurrentTransform>>,
}

impl PrefetchJob {
    /// The parse of the file `name`, which is `opts.file_name`.
    fn new(name: Path, opts: SourceFileParseOptions, script_kind: ScriptKind) -> Self {
        PrefetchJob {
            name,
            opts,
            script_kind,
            cached: None,
            freeable: false,
            state: Mutex::new(PrefetchState::Queued(None)),
            done: Condvar::new(),
            waited: AtomicBool::new(false),
            mapped: None,
        }
    }

    /// Waits on `done` with `state` locked, after it marks that a loader
    /// waits (`waited`).
    fn wait_done<'j>(
        &'j self,
        state: std::sync::MutexGuard<'j, PrefetchState>,
    ) -> std::sync::MutexGuard<'j, PrefetchState> {
        self.waited.store(true, AtomicOrdering::Relaxed);
        self.done
            .wait(state)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Sets the state of a job that its worker leaves, and wakes the
    /// loaders that wait for it (`wait_done`), if any.
    fn settle(&self, result: Option<PrefetchResult>) {
        let mut state = lock(&self.state);
        *state = PrefetchState::Done(result);
        // `waited` is set with `state` locked, so it is read here with the
        // same lock.
        let waited = self.waited.load(AtomicOrdering::Relaxed);
        drop(state);
        if waited {
            self.done.notify_all();
        }
    }
}

enum PrefetchState {
    /// With the text of the file when a worker has read it
    /// (`PrefetchWorker::queue_roots`).
    Queued(Option<String>),
    Running,
    /// What the worker read and parsed. `None`: the file could not be read,
    /// the host has it in its cache, or the worker panicked. The loader then
    /// makes the load itself.
    Done(Option<PrefetchResult>),
    /// The loader took the job; a worker must not start it.
    Claimed,
}

/// What a parse worker made of one file.
struct PrefetchResult {
    /// The file text as the worker's OS file system read it.
    text: FileText,
    /// The parse of `text`. `None`: it panicked.
    parse: Option<WorkerParse>,
    /// The rest of the load, until the loader takes it (`take_file_load`).
    load: Option<Box<FileLoad>>,
    /// For a content-mapped file: the worker's transform result, whose
    /// virtual text `parse` parsed (`take_prefetched_mapped`).
    mapped: Option<MappedPrefetch>,
}

/// The parse of a worker.
enum WorkerParse {
    /// Freed when no loader takes it.
    New(ParsedFile),
    /// The worker bound it, when it could (`program::bind_after_parse`).
    Registered(Arc<SourceFile>),
}

impl std::ops::Deref for WorkerParse {
    type Target = SourceFileInfo;
    fn deref(&self) -> &SourceFileInfo {
        match self {
            WorkerParse::New(parse) => &parse.info,
            WorkerParse::Registered(file) => &file.info,
        }
    }
}

/// The load of a file (`ParseTask::load`) that its parse worker made.
// PORT: Go runs the whole load in the goroutine of the parse task. So does a
// worker here, but for a file with a special case, whose load the loader makes
// (`complete`).
#[derive(Default)]
pub(crate) struct FileLoad {
    /// Go loadSourceFileMetaData. The worker parsed with it.
    meta: SourceFileMetaData,
    /// The lookups behind `meta`.
    meta_logs: LookupLogs,
    /// The config file and the source file of the project reference whose
    /// options and place the resolutions use.
    redirect: Option<(String, String)>,
    case_hash: u64,
    outside_root: bool,
    synthetic: SyntheticImports,
    /// Go resolutionsInFile.
    resolutions: ModeAwareCache<Arc<ResolvedModule>>,
    /// `ParseTask::noted`.
    noted: Vec<Arc<ResolvedModule>>,
    /// Go subTasks. The first ones are those of the synthetic imports.
    sub_tasks: Vec<SubTask>,
    /// False when the file has another reference than an import, or when an
    /// import needs a diagnostic or a test that only the loader makes. Then
    /// only `meta` is of use.
    complete: bool,
    /// The lookups behind `resolutions`.
    logs: Vec<LookupLogs>,
}

/// The package.json lookups of a shared answer, and its file system lookups
/// when the `tsc -b` host wants them (`SharedResolution`).
pub(super) type LookupLogs = (Arc<[PackageJsonLookup]>, Option<Arc<[StatLookup]>>);

impl FileLoad {
    /// Adds the import `index` (less than 0: a synthetic import) of the file
    /// `path` with its resolution. `adds` is Go's test of the import node in
    /// `shouldAddFile`.
    // Go: fileloader.go:863 resolveImportsAndModuleAugmentations (the loop)
    fn add_import(
        &mut self,
        path: &Path,
        index: i32,
        name: &str,
        mode: ResolutionMode,
        answer: SharedResolution<Arc<ResolvedModule>>,
        adds: bool,
        config: &WorkerResolveConfig,
        options: &CompilerOptions,
    ) {
        let resolved = answer.value;
        if !answer.package_jsons.is_empty() || answer.lookups.is_some() {
            self.logs.push((answer.package_jsons, answer.lookups));
        }
        if resolved.is_resolved() {
            // Go `GetResolutionDiagnostic` and the test of a JS file, for
            // the extensions that need no other fact.
            let no_diagnostic = match resolved.extension.as_str() {
                EXTENSION_TS | EXTENSION_DTS | EXTENSION_MTS | EXTENSION_DMTS | EXTENSION_CTS
                | EXTENSION_DCTS => true,
                EXTENSION_TSX => options.jsx != JsxEmit::NONE,
                EXTENSION_JSON => options.get_resolve_json_module(),
                EXTENSION_JS | EXTENSION_JSX | EXTENSION_MJS | EXTENSION_CJS
                    if !options.get_allow_js() && config.references.is_empty() =>
                {
                    false
                }
                _ => {
                    self.complete = false;
                    false
                }
            };
            self.complete &= !resolved.resolved_using_extra_extensions;
            if adds && no_diagnostic {
                self.sub_tasks.push(SubTask::of_resolution(
                    &resolved,
                    new_file_include_reason(
                        FileIncludeKind::IMPORT,
                        FileIncludeData::ReferencedFile(ReferencedFileData {
                            file: path.clone(),
                            index,
                            synthetic: Node::NIL,
                        }),
                    ),
                ));
            }
        }
        self.resolutions.insert(
            ModeAwareCacheKey {
                name: name.to_string(),
                mode,
            },
            resolved,
        );
    }
}

/// The transform result of a content-mapped job (`prefetch_mapped`).
// PORT: not in Go (see `PrefetchJob::mapped`).
struct MappedPrefetch {
    result: Result<crate::contentmapper::Result, crate::gostd::GoError>,
}

/// Two paths that differ only in case have the same hash.
fn case_hash(path: &Path) -> u64 {
    FxBuildHasher.hash_one(path.case_insensitive_key())
}

/// Takes the load that the parse worker of `task` made, when the loader takes
/// worker answers and would find the same. Waits for a running worker, as
/// `take_prefetched` does.
fn take_file_load(loader: &FileLoader, task: &ParseTask) -> Option<Box<FileLoad>> {
    if task.kind != TaskKind::File
        || task.lib_file.is_some()
        || loader.shared_resolution.is_none()
        || loader.opts.skip_module_resolution
    {
        return None;
    }
    let shared = PREFETCH.with(|p| p.borrow().clone())?;
    let job = shared.job(&task.normalized_file_path)?;
    let mut load = {
        let mut state = lock(&job.state);
        while matches!(*state, PrefetchState::Running) {
            state = job.wait_done(state);
        }
        match &mut *state {
            PrefetchState::Done(Some(result)) => result.load.take()?,
            _ => return None,
        }
    };
    let mapper = loader.project_reference_file_mapper.borrow();
    if load.complete && !mapper.is_empty() {
        let (redirect, file_name) = mapper.get_redirect_for_resolution(task);
        let redirect = redirect.map(|redirect| (redirect.config_name().to_string(), file_name));
        load.complete = load.redirect == redirect;
    }
    load.complete &= crate::tracing::get().is_none();
    #[cfg(test)]
    LOADS_TAKEN.with(|loads| {
        loads.borrow_mut().push((
            task.normalized_file_path.as_str().to_string(),
            load.complete,
        ));
    });
    shared.count(|c| {
        c.loads_taken += usize::from(load.complete);
        c.loads_partial += usize::from(!load.complete);
    });
    Some(load)
}

#[cfg(test)]
thread_local! {
    /// The files whose worker load this thread took, and whether the load was
    /// complete.
    pub(crate) static LOADS_TAKEN: RefCell<Vec<(String, bool)>> = const { RefCell::new(Vec::new()) };
}

thread_local! {
    /// Tests: whether parse workers make loads. `None`: the environment
    /// decides (`load_prep_enabled`).
    static LOAD_PREP: Cell<Option<bool>> = const { Cell::new(None) };
}

/// False with `GOPORT_LOAD_PREP=0` (an A/B switch): the parse workers make no
/// loads.
fn load_prep_enabled() -> bool {
    LOAD_PREP
        .with(Cell::get)
        .unwrap_or_else(|| crate::switch::var("GOPORT_LOAD_PREP").is_none_or(|value| value != "0"))
}

#[cfg(test)]
pub(crate) fn set_load_prep(on: Option<bool>) {
    LOAD_PREP.with(|prep| prep.set(on));
}

/// What the loader can take from the parse workers for one file
/// (`take_prefetched`).
pub enum Prefetched {
    /// A worker parse of the file. It equals what `parse_source_file` would
    /// make here now.
    Parse(Arc<SourceFile>),
    /// The text that a worker read, when its parse is not usable.
    Text(FileText),
    /// No worker read the file, the read failed, or the worker text is not
    /// the text that the loader read.
    Nothing,
}

/// A parse that `FilesParser::start` asks the parse workers for
/// (`FilesParser::prefetch_request`).
enum PrefetchRequest {
    /// The file of the first task of a path: a new job, unless the file
    /// has one.
    New(SourceFileParseOptions, ScriptKind),
    /// The first task of a content-mapped file: a job that transforms it.
    // PORT: not in Go (see `PrefetchJob::mapped`).
    Mapped(SourceFileParseOptions, Arc<ConcurrentTransform>),
}

/// The parse jobs by file name (`PrefetchQueue::by_name`), in shards, so the
/// loader and the workers find a job without the queue lock. A file name gets
/// one job, and no job is removed.
// PORT: Go has no parse jobs. The map is like Go's `taskDataByPath`
// (a `collections.SyncMap`, filesparser.go:235), but by file name.
struct JobMap {
    shards: Box<[Mutex<FxHashMap<PathId, Arc<PrefetchJob>>>]>,
}

impl Default for JobMap {
    fn default() -> Self {
        JobMap {
            shards: (0..64).map(|_| Mutex::default()).collect(),
        }
    }
}

impl JobMap {
    fn shard(
        &self,
        file_name: &Path,
    ) -> std::sync::MutexGuard<'_, FxHashMap<PathId, Arc<PrefetchJob>>> {
        lock(&self.shards[file_name.content_hash() as usize % self.shards.len()])
    }

    fn get(&self, file_name: &Path) -> Option<Arc<PrefetchJob>> {
        self.shard(file_name).get(&file_name.id()).cloned()
    }

    fn contains(&self, file_name: &Path) -> bool {
        self.shard(file_name).contains_key(&file_name.id())
    }

    /// Adds `job` by its file name. False: the name has a job.
    fn insert(&self, job: &Arc<PrefetchJob>) -> bool {
        let mut shard = self.shard(&job.name);
        let is_new = !shard.contains_key(&job.name.id());
        if is_new {
            shard.insert(job.name.id(), job.clone());
        }
        is_new
    }

    fn for_each(&self, mut f: impl FnMut(&Arc<PrefetchJob>)) {
        for shard in &self.shards {
            lock(shard).values().for_each(&mut f);
        }
    }
}

/// The root files that an early pool gets before its loader starts.
struct EarlyRoots {
    /// The names that no worker has taken yet.
    names: Vec<String>,
    /// The workers that make jobs of the names that they took
    /// (`PrefetchShared::queue_roots`).
    makers: usize,
    jobs: Vec<Arc<PrefetchJob>>,
    /// How many of the largest files move up (`PrefetchShared::rank_largest`).
    largest: usize,
}

impl EarlyRoots {
    /// The next names for a worker.
    fn take(&mut self) -> Vec<String> {
        const COUNT: usize = 64;
        self.makers += 1;
        self.names.split_off(self.names.len().saturating_sub(COUNT))
    }
}

#[derive(Default)]
struct PrefetchQueue {
    /// Jobs no worker has taken yet. Workers take the newest first, but
    /// take `lib.dom.d.ts` before all others. A job that moves up
    /// (`rank_largest`) is pushed again, so it can be in the list twice; a
    /// worker skips a job that is no longer queued.
    pending: VecDeque<Arc<PrefetchJob>>,
    /// The content-mapped jobs no worker has taken yet, newest first too.
    /// The workers of `PrefetchPool::add_mapped_workers` take only these;
    /// the other workers take them when `pending` is empty.
    // PORT: not in Go (see `PrefetchJob::mapped`).
    mapped: Vec<Arc<PrefetchJob>>,
    /// The queued `lib.dom.d.ts` job. It is the largest file of most
    /// programs, so its parse starts first to end before the loader needs it.
    first: Option<Arc<PrefetchJob>>,
    /// The root file jobs for the next free worker to rank by file size,
    /// and how many of the largest to move up (`PrefetchShared::rank_roots`).
    rank: Option<(Vec<Arc<PrefetchJob>>, usize)>,
    /// The root files of an early pool, until all have a job.
    roots: Option<EarlyRoots>,
    /// The workers that run a job or make jobs.
    busy: usize,
    /// Every job by file name. A file name is queued once. The same map
    /// as `PrefetchShared::jobs`.
    by_name: Arc<JobMap>,
    /// The files that the loader's host gives from its cache
    /// (`CompilerHost::cached_source_files`). Their jobs parse nothing
    /// (`PrefetchJob::cached`), unless the cached parse does not fit the
    /// job's options (`CachedFile::fits`).
    cached: FxHashMap<String, CachedFile>,
    /// The paths whose new parse is freeable (`ast::freeable_path`, which
    /// reads the state of the loading thread). Empty in the CLI.
    freeable: Arc<FxHashSet<String>>,
    /// The source files of the project references whose output `.d.ts`
    /// file the loader loads in their place, by source file name, and the
    /// output file name and path (`get_parse_file_redirect`, a program
    /// that does not use the sources of its references). A request for
    /// such a source queues its output.
    redirects: FxHashMap<String, (String, Path)>,
    closed: bool,
    /// The workers that wait on `PrefetchShared::ready` and no wake has
    /// reached yet (`PrefetchShared::wake`).
    sleepers: usize,
    /// True once the workers of `PrefetchPool::add_mapped_workers` start.
    /// They wait on `ready` too (`PrefetchShared::wake`).
    // PORT: not in Go (see `PrefetchJob::mapped`).
    mapped_workers: bool,
}

impl PrefetchQueue {
    /// Makes the job of a file that has none and records it by name. A
    /// `lib.dom.d.ts` job that parses goes to `first`; the caller pushes
    /// other jobs. `None` when the file has a job, or when the queue is
    /// closed.
    fn add(
        &mut self,
        opts: SourceFileParseOptions,
        script_kind: ScriptKind,
        mapped: Option<Arc<ConcurrentTransform>>,
    ) -> Option<Arc<PrefetchJob>> {
        if self.closed {
            return None;
        }
        let (opts, script_kind) = self.redirected(opts, script_kind);
        let name = file_name_handle(&opts.file_name, &opts.path);
        if self.by_name.contains(&name) {
            return None;
        }
        let cached = self
            .cached
            .get(&opts.file_name)
            .filter(|cached| {
                mapped.is_none() && cached.fits(|| opts.external_module_indicator_options)
            })
            .map(|cached| cached.file.clone());
        let freeable = !self.freeable.is_empty() && self.freeable.contains(&*opts.path);
        let job = Arc::new(PrefetchJob {
            cached,
            freeable,
            mapped,
            ..PrefetchJob::new(name, opts, script_kind)
        });
        if !self.by_name.insert(&job) {
            return None;
        }
        // A program can have more than one file of this name.
        if self.first.is_none()
            && job.cached.is_none()
            && job.opts.file_name.ends_with("/lib.dom.d.ts")
        {
            self.first = Some(job.clone());
        }
        Some(job)
    }

    /// The new job of the file of `request`. `None` as in `add`.
    fn job_of(&mut self, request: PrefetchRequest) -> Option<Arc<PrefetchJob>> {
        match request {
            PrefetchRequest::New(opts, script_kind) => self.add(opts, script_kind, None),
            // The loader loads the output `.d.ts` file of a redirected
            // source (`redirects`), and sends no transform for it.
            PrefetchRequest::Mapped(opts, _) if self.redirects.contains_key(&opts.file_name) => {
                None
            }
            // The script kind is the one of the virtual text, which the
            // worker finds.
            PrefetchRequest::Mapped(opts, transform) => {
                self.add(opts, ScriptKind::UNKNOWN, Some(transform))
            }
        }
    }

    /// Puts a job that no worker has taken on its stack. The `first` job
    /// has its own place.
    fn push_pending(&mut self, job: Arc<PrefetchJob>) {
        if self
            .first
            .as_ref()
            .is_some_and(|first| Arc::ptr_eq(first, &job))
        {
            return;
        }
        if job.mapped.is_some() {
            self.mapped.push(job);
        } else {
            self.pending.push_back(job);
        }
    }

    /// The parse that the loader makes for a request of `opts`: of the
    /// output `.d.ts` file of a redirected source (`redirects`), with the
    /// guessed options of `queue_names`, else of `opts`.
    fn redirected(
        &self,
        opts: SourceFileParseOptions,
        script_kind: ScriptKind,
    ) -> (SourceFileParseOptions, ScriptKind) {
        match self.redirects.get(&opts.file_name) {
            Some((file_name, path)) => (
                SourceFileParseOptions {
                    file_name: file_name.clone(),
                    path: path.clone(),
                    external_module_indicator_options: ExternalModuleIndicatorOptions::default(),
                },
                get_script_kind_from_file_name(file_name),
            ),
            None => (opts, script_kind),
        }
    }
}

/// What a parse worker needs to guess the files that a parsed file
/// references (`queue_references`). The loader takes workers only with its
/// own config (`FilesParser::parse`).
#[derive(Clone, PartialEq, Eq)]
struct PrefetchConfig {
    current_directory: String,
    use_case_sensitive_file_names: bool,
    /// Go `defaultLibraryPath`. Empty when `libReplacement` can move lib
    /// files, so lib references are not guessed.
    default_library_path: String,
}

impl PrefetchConfig {
    /// The config of the program that `loader` loads.
    fn of_loader(loader: &FileLoader) -> Self {
        let lib_replacement = loader
            .opts
            .config
            .compiler_options()
            .lib_replacement
            .is_true();
        PrefetchConfig {
            current_directory: loader.host.get_current_directory(),
            use_case_sensitive_file_names: loader.host.fs().use_case_sensitive_file_names(),
            default_library_path: if lib_replacement {
                String::new()
            } else {
                loader.default_library_path.clone()
            },
        }
    }
}

/// What a parse worker needs to resolve the imports and type reference
/// directives of the files it parses, as each Go parse task does with the
/// program resolver.
struct WorkerResolveConfig {
    options: Arc<CompilerOptions>,
    typings_location: String,
    project_name: String,
    /// Go `opts.Config.ContentMapperExtensions()`, the resolver's extra
    /// extensions (tsgo#4712).
    extra_extensions: Vec<String>,
    /// The cache that the loader's resolver reads (`FileLoader::shared_resolution`).
    /// `None`: the worker answers are only hints for the parse queue.
    shared: Option<OfThreads<SharedResolutionCache>>,
    /// The package.json entries of `shared`. With `None`, those of the workers.
    package_jsons: OfThreads<SharedInfoCache>,
    /// The project references of the files in `redirects`: config name
    /// and options.
    references: Vec<(String, Arc<CompilerOptions>)>,
    /// The source and output `.d.ts` files of the project references, by
    /// path: the source file name and the index in `references`. Go
    /// resolves the references of such a file with the reference's
    /// options, from its source file (`getRedirectForResolution`).
    // PORT: Go's third rule, the real path of a `.d.ts` file under
    // node_modules with `preserveSymlinks`, is not here: the worker
    // resolves such a file without a redirect, and the loader, which
    // resolves it with one, takes none of those answers (`FileLoad::redirect`
    // and the cache key).
    redirects: FxHashMap<Path, (String, usize)>,
    /// True when the workers find the metadata of each file and resolve
    /// its names for the loader (`FileLoad`): the loader takes worker
    /// answers, and `GOPORT_LOAD_PREP` is not `0`.
    prep: bool,
}

impl WorkerResolveConfig {
    /// The config of `loader`. `None` when workers do not resolve.
    fn of_loader(loader: &FileLoader) -> Option<Self> {
        Self::of_loader_with(loader, loader.shared_resolution.clone())
    }

    /// `of_loader` with `shared` as the loader's shared resolution cache,
    /// before the loader keeps it (`early_shared_resolution`).
    fn of_loader_with(
        loader: &FileLoader,
        shared: Option<OfThreads<SharedResolutionCache>>,
    ) -> Option<Self> {
        let options = loader.opts.config.compiler_options();
        // PORT: see `skip_module_resolution` and `create_module_resolver` in
        // `process_all_program_files`.
        if !super::file_loader::workers_resolve_imports(options)
            || loader.opts.skip_module_resolution
            || loader.custom_module_resolver
        {
            return None;
        }
        // Only a loader that takes worker answers needs the redirects: the
        // answer of a redirected file is another cache key.
        let mut references = Vec::new();
        let mut redirects = FxHashMap::default();
        if shared.is_some() {
            let mapper = loader.project_reference_file_mapper.borrow();
            let mut index_of: FxHashMap<*const ParsedCommandLine, usize> = FxHashMap::default();
            // Go `getRedirectForResolution` tries the sources first, so a
            // source entry replaces an output entry of the same path.
            let outputs = mapper.output_dts_to_project_reference.iter();
            let sources = mapper.source_to_project_reference.iter();
            for (path, reference) in outputs.chain(sources) {
                let Some(resolved) = reference.resolved.upgrade() else {
                    continue;
                };
                let index = *index_of.entry(Rc::as_ptr(&resolved)).or_insert_with(|| {
                    references.push((
                        resolved.config_name().to_string(),
                        resolved.compiler_options().clone(),
                    ));
                    references.len() - 1
                });
                redirects.insert(path.clone(), (reference.source.clone(), index));
            }
        }
        Some(WorkerResolveConfig {
            options: options.clone(),
            typings_location: loader.opts.typings_location.clone(),
            project_name: loader.opts.project_name.clone(),
            extra_extensions: loader.content_mapper_extensions.clone(),
            prep: shared.is_some() && load_prep_enabled(),
            package_jsons: shared
                .as_ref()
                .map_or_else(OfThreads::default, |shared| shared.package_jsons.clone()),
            shared,
            references,
            redirects,
        })
    }

    /// The config of the early pool of `config` (`start_default_lib_prefetch`):
    /// `of_loader` of a tsc loader with no project references, no content
    /// mappers and a new shared resolution cache. `None` when such a loader
    /// shares no resolution cache (`process_all_program_files`).
    fn of_config(config: &ParsedCommandLine) -> Option<Self> {
        let options = config.compiler_options();
        if !super::file_loader::workers_resolve_imports(options)
            || options.trace_resolution == Tristate::True
            || config.has_project_references()
            || !config.content_mappers().is_empty()
        {
            return None;
        }
        let shared: OfThreads<SharedResolutionCache> = OfThreads::default();
        Some(WorkerResolveConfig {
            options: options.clone(),
            typings_location: String::new(),
            project_name: String::new(),
            extra_extensions: Vec::new(),
            package_jsons: shared.package_jsons.clone(),
            shared: Some(shared),
            references: Vec::new(),
            redirects: FxHashMap::default(),
            prep: load_prep_enabled(),
        })
    }

    /// True when the workers resolve the same with both configs: equal
    /// fields and the same shared resolution cache.
    fn same(&self, other: &Self) -> bool {
        let shared = match (&self.shared, &other.shared) {
            (Some(a), Some(b)) => OfThreads::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        shared
            && self.options == other.options
            && self.typings_location == other.typings_location
            && self.project_name == other.project_name
            && self.extra_extensions == other.extra_extensions
            && self.references == other.references
            && self.redirects == other.redirects
            && self.prep == other.prep
    }
}

/// The jobs that the loading thread and the parse workers share.
struct PrefetchShared {
    queue: Mutex<PrefetchQueue>,
    /// `PrefetchQueue::by_name`, which is read without the queue lock.
    jobs: Arc<JobMap>,
    ready: Condvar,
    /// The paths of the jobs that ended since the loader looked last
    /// (`take_done`).
    ended: Mutex<Vec<Path>>,
    /// Wakes the loader when a worker finds no more work.
    idle: Condvar,
    /// Tells `PrefetchPool::wait` that no worker runs a job any more.
    stopped: Condvar,
    /// `queue.closed`, which a worker reads between resolutions.
    closed: AtomicBool,
    config: PrefetchConfig,
    /// The workers use only files that they open (`files::own_table`): a
    /// content mapper has pipes that another thread opens.
    own_files: bool,
    /// The stat cache of the workers' file systems (`WorkerFs`).
    stats: OfThreads<SharedStatCache>,
    /// Set when the loader takes the workers (`FilesParser::parse`), or
    /// before the loader exists by an early pool with root jobs
    /// (`start_default_lib_prefetch`), which the loader takes only with an
    /// equal config (`early_shared_resolution`, `FilesParser::parse`).
    /// Until it is set, and with `None` inside, the workers do not resolve.
    resolve: OnceLock<Option<WorkerResolveConfig>>,
    /// Debug counts of `take_prefetched`, kept when `GOPORT_PREFETCH_STATS`
    /// is set and printed to stderr when the pool stops.
    counts: Option<Mutex<PrefetchStats>>,
}

/// What `take_prefetched` gave the loader during one program load.
#[derive(Default)]
pub(crate) struct PrefetchStats {
    /// Worker parses that the loader took.
    taken: usize,
    /// The files that the loader parsed itself, and why: no worker had
    /// started the job (the loader claims it), no job was queued, or the
    /// worker parse was not usable.
    claimed: Vec<String>,
    not_queued: Vec<String>,
    unusable: Vec<String>,
    /// Running worker parses that the loader waited for, and the time.
    waited: usize,
    wait: std::time::Duration,
    /// Worker reads and parses that the loader did not take, and their
    /// text bytes (`PrefetchShared::untaken`).
    untaken: usize,
    untaken_bytes: u64,
    /// Worker loads that the loader took (`take_file_load`): complete ones, and
    /// those with only the metadata.
    loads_taken: usize,
    loads_partial: usize,
    /// When the pool started, the workers, and their time on jobs.
    started: Option<std::time::Instant>,
    workers: usize,
    busy: std::time::Duration,
    /// When the loader took the pool (`FilesParser::parse`), and the root
    /// jobs that an early pool queued (`queue_roots`).
    loader_started: Option<std::time::Instant>,
    early_roots: usize,
}

impl PrefetchStats {
    /// Prints the counts to stderr. The sizes are read here, so only a
    /// debug run pays for them. The numbers are integers, so that the float
    /// formatter of std (14 KB) is not in the binary.
    fn print(&self) {
        let size = |name: &String| {
            crate::frontend::bundled::bundled_text(name).map_or_else(
                || std::fs::metadata(name).map_or(0, |m| m.len()),
                |text| text.len() as u64,
            )
        };
        let mut own: Vec<(u64, &String)> = self
            .claimed
            .iter()
            .chain(&self.not_queued)
            .chain(&self.unusable)
            .map(|name| (size(name), name))
            .collect();
        // Largest first.
        stable_sort_by(&mut own, |a, b| b.0.cmp(&a.0));
        let bytes: u64 = own.iter().map(|(size, _)| size).sum();
        eprintln!(
            "goport prefetch: loader parsed {} files ({} KB): claimed {}, not queued {}, unusable {}; took {} worker parses; untaken {} ({} KB); waited {} times ({} us); largest: {}",
            own.len(),
            bytes / 1024,
            self.claimed.len(),
            self.not_queued.len(),
            self.unusable.len(),
            self.taken,
            self.untaken,
            self.untaken_bytes / 1024,
            self.waited,
            self.wait.as_micros(),
            own.iter()
                .take(5)
                .map(|(size, name)| format!("{name} {} KB", size / 1024))
                .collect::<Vec<_>>()
                .join(", "),
        );
        eprintln!(
            "goport prefetch: took {} complete worker loads, {} with only the metadata",
            self.loads_taken, self.loads_partial,
        );
        if let (Some(started), Some(loader)) = (self.started, self.loader_started) {
            eprintln!(
                "goport prefetch: pool started {} us before the loader with {} root jobs",
                loader.duration_since(started).as_micros(),
                self.early_roots,
            );
        }
        if let Some(started) = self.started {
            eprintln!(
                "goport prefetch: {} workers busy {} us of {} us",
                self.workers,
                self.busy.as_micros(),
                started.elapsed().as_micros(),
            );
        }
    }
}

/// Program loads of this process that started parse workers, and that
/// started none because the host gave every root file from its cache
/// (`FilesParser::parse`). Worker reads (`run_prefetch_worker`), and the
/// reads and their text bytes that no loader took (`PrefetchPool::drop`).
static POOL_LOADS: AtomicUsize = AtomicUsize::new(0);
static CACHED_LOADS: AtomicUsize = AtomicUsize::new(0);
static WORKER_READS: AtomicUsize = AtomicUsize::new(0);
static UNTAKEN_READS: AtomicUsize = AtomicUsize::new(0);
static UNTAKEN_BYTES: AtomicU64 = AtomicU64::new(0);

/// What the parse workers of this process read and parsed, and what of it
/// no program load took. `untaken` should stay 0 for loads that get their
/// files from a cache (`CompilerHost::cached_source_files`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrefetchCounts {
    /// Program loads that started parse workers.
    pub pool_loads: usize,
    /// Program loads that started none because the host gave every root
    /// file from its cache.
    pub cached_loads: usize,
    /// Files that a worker read (and parsed, when it could).
    pub reads: usize,
    /// Reads that the loader did not take when its pool stopped.
    pub untaken: usize,
    /// The text bytes of the untaken reads.
    pub untaken_bytes: u64,
}

/// The counts of `PrefetchCounts` so far. The workers of a discarded early
/// pool (`start_default_lib_prefetch`) are not in `untaken`.
// PORT: not in Go (parse workers). For tests and debug runs.
pub fn prefetch_counts() -> PrefetchCounts {
    PrefetchCounts {
        pool_loads: POOL_LOADS.load(AtomicOrdering::Relaxed),
        cached_loads: CACHED_LOADS.load(AtomicOrdering::Relaxed),
        reads: WORKER_READS.load(AtomicOrdering::Relaxed),
        untaken: UNTAKEN_READS.load(AtomicOrdering::Relaxed),
        untaken_bytes: UNTAKEN_BYTES.load(AtomicOrdering::Relaxed),
    }
}

thread_local! {
    /// Set on the loading thread while parse workers run.
    static PREFETCH: RefCell<Option<OfThreads<PrefetchShared>>> = const { RefCell::new(None) };

    /// Parse workers that `start_default_lib_prefetch` started before the
    /// loader exists. The next `FilesParser::parse` on this thread takes
    /// them.
    static EARLY_POOL: RefCell<Option<PrefetchPool>> = const { RefCell::new(None) };

    /// The `LoaderStatFs` made on this thread so far: the next one gets this
    /// number (`PrefetchPool::host`).
    static LOADER_HOSTS: Cell<u64> = const { Cell::new(0) };
}

impl PrefetchShared {
    fn new(config: PrefetchConfig, own_files: bool) -> Self {
        let jobs = Arc::new(JobMap::default());
        Self {
            queue: Mutex::new(PrefetchQueue {
                by_name: jobs.clone(),
                ..PrefetchQueue::default()
            }),
            jobs,
            ready: Condvar::new(),
            ended: Mutex::default(),
            idle: Condvar::new(),
            stopped: Condvar::new(),
            closed: AtomicBool::new(false),
            config,
            own_files,
            stats: OfThreads::new(SharedStatCache::default()),
            resolve: OnceLock::new(),
            counts: crate::switch::var("GOPORT_PREFETCH_STATS").map(|_| {
                Mutex::new(PrefetchStats {
                    started: Some(std::time::Instant::now()),
                    ..PrefetchStats::default()
                })
            }),
        }
    }

    /// Closes the queue: the workers stop after their current job.
    fn close(&self) {
        let mut queue = lock(&self.queue);
        queue.closed = true;
        queue.sleepers = 0;
        self.closed.store(true, AtomicOrdering::Relaxed);
        self.ready.notify_all();
    }

    fn is_closed(&self) -> bool {
        self.closed.load(AtomicOrdering::Relaxed)
    }

    /// Updates the debug counts, when they are kept (`GOPORT_PREFETCH_STATS`).
    fn count(&self, update: impl FnOnce(&mut PrefetchStats)) {
        if let Some(counts) = &self.counts {
            update(&mut lock(counts));
        }
    }

    /// The jobs that a worker read (and parsed) and the loader did not
    /// take, and their text bytes. Call it after the workers ended.
    fn untaken(&self) -> (usize, u64) {
        let mut untaken = (0, 0);
        self.jobs.for_each(|job| {
            if let PrefetchState::Done(Some(result)) = &*lock(&job.state) {
                untaken.0 += 1;
                untaken.1 += result.text.len() as u64;
            }
        });
        untaken
    }

    /// Asks the next free worker to move the largest `count` of the root
    /// files up (`rank_largest`).
    fn rank_roots(&self, tasks: &[SubTask], count: usize) {
        let jobs: Vec<_> = tasks
            .iter()
            .filter_map(|task| self.jobs.get(&task.file_name))
            .collect();
        self.rank(&mut lock(&self.queue), jobs, count);
    }

    fn rank(&self, queue: &mut PrefetchQueue, jobs: Vec<Arc<PrefetchJob>>, count: usize) {
        if jobs.len() < 2 || count == 0 {
            return;
        }
        queue.rank = Some((jobs, count));
        self.wake(queue, 1);
    }

    /// Pushes the `count` largest of `jobs` that are still queued on top of
    /// the queue, the largest last so it is taken first. A worker runs it,
    /// so the loader does not wait for the `stat` calls.
    fn rank_largest(&self, fs: &dyn Fs, jobs: Vec<Arc<PrefetchJob>>, count: usize) {
        let queued = |job: &Arc<PrefetchJob>| matches!(*lock(&job.state), PrefetchState::Queued(_));
        let mut sized: Vec<(i64, Arc<PrefetchJob>)> = jobs
            .into_iter()
            .filter(|job| queued(job))
            .filter_map(|job| {
                let (_, size) = self.stats.node(fs, &job.opts.file_name)?;
                Some((size, job))
            })
            .collect();
        // Stable: files of one size keep the root order.
        crate::gostd::slices::stable_sort_by(&mut sized, |(a, _), (b, _)| a.cmp(b));
        let largest = sized.split_off(sized.len().saturating_sub(count));
        let mut queue = lock(&self.queue);
        let mut pushed = 0;
        for (_, job) in largest {
            if queued(&job) {
                queue.push_pending(job);
                pushed += 1;
            }
        }
        self.wake(&mut queue, pushed);
    }

    /// Queues the parses of one `FilesParser::start` batch, the last one on
    /// top.
    fn queue_batch(&self, requests: Vec<PrefetchRequest>) {
        let mut queue = lock(&self.queue);
        let mut new = 0;
        for request in requests {
            if let Some(job) = queue.job_of(request) {
                new += 1;
                queue.push_pending(job);
            }
        }
        self.wake(&mut queue, new);
    }

    /// The job of the file `file_name`.
    fn job(&self, file_name: &Path) -> Option<Arc<PrefetchJob>> {
        self.jobs.get(file_name)
    }

    /// True when a worker will end a job of the file `file_name`, which
    /// `take_done` then gives.
    fn works_on(&self, file_name: &Path) -> bool {
        self.job(file_name).is_some_and(|job| {
            matches!(
                *lock(&job.state),
                PrefetchState::Queued(_) | PrefetchState::Running
            )
        })
    }

    /// The files whose jobs ended since the last call. Waits for one.
    // PERF: it looks again after a short time. When a worker has more work,
    // it does not wake the loader for each file, which costs it more than
    // the loader needs for the file.
    fn take_done(&self) -> Vec<Path> {
        let mut ended = lock(&self.ended);
        while ended.is_empty() {
            ended = self
                .idle
                .wait_timeout(ended, std::time::Duration::from_micros(100))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        std::mem::take(&mut ended)
    }

    /// Waits until a worker ended the job of the file `file_name`, if there is
    /// one. A job that no worker has started goes to the next free one.
    fn finish(&self, file_name: &Path) {
        let Some(job) = self.job(file_name).filter(|job| job.mapped.is_none()) else {
            return;
        };
        if matches!(*lock(&job.state), PrefetchState::Queued(_)) {
            let mut queue = lock(&self.queue);
            queue.push_pending(Arc::clone(&job));
            self.wake(&mut queue, 1);
        }
        let mut state = lock(&job.state);
        let mut waited = None;
        while matches!(*state, PrefetchState::Queued(_) | PrefetchState::Running) {
            waited.get_or_insert_with(std::time::Instant::now);
            state = job.wait_done(state);
        }
        drop(state);
        if let Some(start) = waited {
            self.count(|c| {
                c.waited += 1;
                c.wait += start.elapsed();
            });
        }
    }

    /// Wakes the workers for `jobs` new jobs, with the queue lock held: a
    /// job wakes one sleeping worker, and no wake is made when no worker
    /// sleeps (`PrefetchQueue::sleepers`), as a wake is a syscall even with
    /// no waiter. Go runs each queued task on a goroutine of its own
    /// (core/workgroup.go:34 parallelWorkGroup.Queue), and its scheduler
    /// wakes an idle thread for a new goroutine only when a thread is idle
    /// (runtime/proc.go `wakep`). Once the workers of content-mapped jobs
    /// started, they wait on `ready` too, and one wake could reach a worker
    /// that cannot take the job, so all wake. The lock keeps a worker from
    /// starting to wait between the check and the wake.
    // PORT: not in Go (see `PrefetchJob::mapped`).
    // PERF (syscut1): a VS Code load made about 10,000 wakes with no
    // worker asleep, most of them the loader's (`queue_batch`).
    fn wake(&self, queue: &mut PrefetchQueue, jobs: usize) {
        let woken = jobs.min(queue.sleepers);
        if woken == 0 {
            return;
        }
        if queue.mapped_workers {
            queue.sleepers = 0;
            self.ready.notify_all();
        } else {
            queue.sleepers -= woken;
            for _ in 0..woken {
                self.ready.notify_one();
            }
        }
    }

    /// Queues the parses of `names` that have no job.
    fn queue_names(&self, names: Vec<Path>) {
        let requests: Vec<_> = names
            .into_iter()
            .filter(|name| !self.jobs.contains(name))
            .filter_map(|name| self.parse_options(&name))
            .map(|(opts, script_kind)| PrefetchRequest::New(opts, script_kind))
            .collect();
        if !requests.is_empty() {
            self.queue_batch(requests);
        }
    }

    /// The parse that a worker asks for of a file that its file names.
    /// `None`: the file has no parse, or its name is not normal.
    fn parse_options(&self, name: &Path) -> Option<(SourceFileParseOptions, ScriptKind)> {
        let config = &self.config;
        let file_name = name.as_str();
        // `FilesParser::prefetch_request` makes the same tests.
        let script_kind = get_script_kind_from_file_name(file_name);
        if script_kind == ScriptKind::UNKNOWN
            || !has_extension(file_name)
            || get_encoded_root_length(file_name) == 0
            || !is_normalized_path(file_name)
            || crate::frontend::nativepath::is_network_path(file_name)
        {
            return None;
        }
        // PORT: the options are a guess (see `FilesParser::prefetch_request`).
        let external_module_indicator_options = match self.resolve.get() {
            Some(Some(resolve)) => get_external_module_indicator_options(
                file_name,
                &resolve.options,
                &SourceFileMetaData::default(),
            ),
            _ => ExternalModuleIndicatorOptions::default(),
        };
        let opts = SourceFileParseOptions {
            file_name: file_name.to_string(),
            path: to_path(
                file_name,
                &config.current_directory,
                config.use_case_sensitive_file_names,
            ),
            external_module_indicator_options,
        };
        Some((opts, script_kind))
    }

    /// Queues the files that a parsed file references, so their parses do
    /// not wait until the loader loads that file: `/// <reference path>`
    /// and `/// <reference lib>` files, then the files that the worker
    /// resolver finds for the imports and type reference directives, or
    /// without a resolver the relative imports that name an existing TS
    /// file. This follows `ParseTask::load` (`resolve_tripleslash_path_reference`,
    /// `path_for_lib_file`, module resolution); the loader checks every
    /// guess.
    /// With `input` it gives the load of the file.
    fn queue_references(
        &self,
        fs: &dyn Fs,
        file: &SourceFileInfo,
        resolver: Option<&WorkerResolver>,
        input: Option<LoadInput>,
    ) -> Option<Box<FileLoad>> {
        let config = &self.config;
        let mut names = Vec::new();
        for reference in &file.referenced_files {
            // Go: fileloader.go resolveTripleslashPathReference
            names.push(Path::from(
                resolve_path_without_trailing_directory_separator(
                    &get_directory_path(file.file_name()),
                    &[&reference.file_name],
                ),
            ));
        }
        if !config.default_library_path.is_empty() {
            for lib in &file.lib_reference_directives {
                let (name, ok) = get_lib_file_name(&lib.file_name);
                if ok {
                    names.push(Path::from(normalize_path(&combine_paths(
                        &config.default_library_path,
                        &[&name],
                    ))));
                }
            }
        }
        let Some(resolver) = resolver else {
            for import in file.imports {
                if let Some(name) = guess_relative_import(fs, file.file_name(), import.text()) {
                    names.push(Path::from(name));
                }
            }
            self.queue_names(names);
            return None;
        };
        // These need no resolution, so another worker can start them now.
        self.queue_names(std::mem::take(&mut names));
        let mut load = input.map(|input| {
            Box::new(FileLoad {
                meta: input.meta,
                case_hash: case_hash(file.path()),
                outside_root: input.outside_root,
                synthetic: input.synthetic,
                meta_logs: input.logs,
                ..FileLoad::default()
            })
        });
        if resolver
            .resolve(self, file, load.as_deref_mut(), &mut names)
            .is_none()
            && let Some(load) = &mut load
        {
            load.complete = false;
        }
        self.queue_names(names);
        if let Some(load) = &mut load {
            load.noted = noted(&load.resolutions);
        }
        load
    }
}

/// The parse workers of one program load and their jobs. Dropping it
/// closes the queue and waits for the workers.
struct PrefetchPool {
    shared: OfThreads<PrefetchShared>,
    /// The number of workers that started.
    workers: usize,
    /// True once the workers of content-mapped jobs started
    /// (`FilesParser::queue_mapped_prefetch`).
    mapped_workers: bool,
    /// True when a loader took the shared resolution cache of this early
    /// pool (`early_shared_resolution`). Its workers write that cache, so
    /// `discard` waits for them.
    handed: bool,
    /// The number of the next `LoaderStatFs` on this thread when the pool
    /// started (`LOADER_HOSTS`). An early pool goes to that host
    /// (`worker_stats`).
    host: u64,
}

impl PrefetchPool {
    /// A pool with no workers yet.
    fn new(config: PrefetchConfig, own_files: bool) -> Self {
        Self {
            shared: OfThreads::new(PrefetchShared::new(config, own_files)),
            workers: 0,
            mapped_workers: false,
            handed: false,
            host: LOADER_HOSTS.with(Cell::get),
        }
    }

    /// Starts parse workers until this pool has `workers`.
    fn add_workers(&mut self, workers: usize) {
        self.spawn_workers(workers.saturating_sub(self.workers), false);
    }

    /// Starts `workers` workers that only take content-mapped jobs. Such a
    /// job mostly waits for the mapper, so these do not take CPU from the
    /// parses of the other workers, and the mapper gets as many requests at
    /// once as the parse goroutines of Go send.
    // PORT: not in Go (see `PrefetchJob::mapped`).
    fn add_mapped_workers(&mut self, workers: usize) {
        lock(&self.shared.queue).mapped_workers = true;
        self.spawn_workers(workers, true);
    }

    fn spawn_workers(&mut self, workers: usize, mapped_only: bool) {
        for _ in 0..workers {
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("goport-parse".to_string())
                .stack_size(crate::gostd::stack::max_stack_size())
                .spawn(crate::core::thread_main(move || {
                    run_prefetch_worker(&shared, mapped_only)
                }));
            if spawned.is_err() {
                // The parse is only less parallel.
                return;
            }
            self.workers += 1;
        }
    }

    /// Stops an unused pool: each worker ends after its current job. It
    /// waits for the workers only when a loader reads their resolution
    /// cache (`handed`), so that no worker writes that cache after the
    /// load, as Go waits for every parse task of a load (filesparser.go:270
    /// `w.wg.RunAndWait()`).
    fn discard(mut self) {
        self.shared.close();
        if self.handed {
            self.wait();
        }
        // The drop of a pool with no workers does not wait or count.
        self.workers = 0;
    }

    /// Waits until no worker runs a job, after `PrefetchShared::close`.
    // PERF: not until each worker has ended: the workers with no job must wake
    // first.
    fn wait(&self) {
        drop(
            self.shared
                .stopped
                .wait_while(lock(&self.shared.queue), |queue| queue.busy > 0)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }
}

impl Drop for PrefetchPool {
    fn drop(&mut self) {
        self.shared.close();
        if self.workers == 0 {
            return;
        }
        self.wait();
        let (untaken, untaken_bytes) = self.shared.untaken();
        UNTAKEN_READS.fetch_add(untaken, AtomicOrdering::Relaxed);
        UNTAKEN_BYTES.fetch_add(untaken_bytes, AtomicOrdering::Relaxed);
        self.shared.count(|c| {
            c.untaken = untaken;
            c.untaken_bytes = untaken_bytes;
            c.workers = self.workers;
            c.print();
        });
    }
}

/// Starts the parse workers of the next program load on this thread and
/// queues the parses of the default lib files of `config` (the root lib
/// files and the libs they reference, `lib.dom.d.ts` first), before the
/// compiler host, the build info read and the loader setup. Call it right
/// after the config parse, on the thread that loads the program. The loader
/// takes the workers when its config matches (`FilesParser::parse`) and
/// checks each parse, as for every worker parse; else they stop unused.
///
/// With `roots`, for a tsc program whose loader shares a resolution cache
/// with its workers (`WorkerResolveConfig::of_config`), the workers also
/// parse the root files and resolve their imports with that cache, which
/// the loader takes (`early_shared_resolution`). Pass it only for a host
/// with no stat cache of its own (not `tsc -b`). `GOPORT_EARLY_ROOTS=0`
/// turns it off.
// PORT: not in Go. Go starts the lib parses when `NewProgram` queues its
// root tasks; here the lib.dom parse is the longest path of small
// programs, so it starts earlier. PERF (parload2): the root parses start
// before the loader setup too.
pub fn start_default_lib_prefetch(
    config: &ParsedCommandLine,
    current_directory: &str,
    use_case_sensitive_file_names: bool,
    default_library_path: &str,
    roots: bool,
) {
    let options = config.compiler_options();
    // Go `processAllProgramFiles` loads lib files only for a program with
    // root files and without noLib.
    if options.single_threaded.is_true()
        || options.lib_replacement.is_true()
        || !options.no_lib.is_false_or_unknown()
        || config.file_names().is_empty()
        || !parse_workers_enabled()
    {
        return;
    }
    let default_library_path =
        get_normalized_absolute_path(default_library_path, current_directory);
    // Go: fileloader.go:213 (root lib tasks)
    let mut names: Vec<String> = match &options.lib {
        Some(libs) => libs
            .iter()
            .filter_map(|lib| {
                let (name, ok) = get_lib_file_name(lib);
                ok.then_some(name)
            })
            .collect(),
        None => vec![get_default_lib_file_name(options)],
    };
    // The libs that bundled lib texts reference, so lib.dom is queued now
    // and not after the parse of the lib that references it.
    let mut index = 0;
    while index < names.len() {
        let file_name = combine_paths(&default_library_path, &[&names[index]]);
        if let Some(text) = bundled_text(&file_name) {
            for lib in bundled_lib_references(text) {
                let (name, ok) = get_lib_file_name(lib);
                if ok && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        index += 1;
    }
    let pool_config = PrefetchConfig {
        current_directory: current_directory.to_string(),
        use_case_sensitive_file_names,
        default_library_path: default_library_path.clone(),
    };
    let own_files = roots && config.content_mappers().is_empty();
    let mut pool = PrefetchPool::new(pool_config, own_files);
    let workers = prefetch_worker_count();
    // Set before the root jobs, so the workers resolve and parse them with
    // the program options.
    if roots
        && early_roots_enabled()
        && let Some(resolve) = WorkerResolveConfig::of_config(config)
    {
        let _ = pool.shared.resolve.set(Some(resolve));
        lock(&pool.shared.queue).roots = Some(EarlyRoots {
            names: config.file_names().to_vec(),
            makers: 0,
            jobs: Vec::new(),
            largest: ROOT_RANK_PER_WORKER * workers,
        });
    }
    pool.shared.queue_names(
        names
            .iter()
            .map(|name| normalize_path(&combine_paths(&default_library_path, &[name])).into())
            .collect(),
    );
    // PERF: the first worker starts with `lib.dom.d.ts`, while this thread
    // starts the others.
    pool.add_workers(workers);
    if roots {
        let large = crate::program::is_large_load(config.file_names().len());
        pool.add_workers(workers + extra_worker_count(large));
    }
    // A pool that no load took stops here.
    if let Some(old) = EARLY_POOL.with(|early| early.borrow_mut().replace(pool)) {
        old.discard();
    }
}

/// False when `GOPORT_EARLY_ROOTS=0`: an early pool parses no root files
/// (`start_default_lib_prefetch`). An A/B switch.
fn early_roots_enabled() -> bool {
    crate::read_once!(
        bool,
        crate::switch::var("GOPORT_EARLY_ROOTS").is_none_or(|value| value != "0")
    )
}

/// The shared resolution cache of the early pool of this thread, for the
/// loader that makes its shared cache now (`process_all_program_files`),
/// when the early workers run with this loader's config: the same
/// `PrefetchConfig` and `WorkerResolveConfig::same`, as
/// `FilesParser::parse` checks before it takes the pool. Else the early
/// pool stops, so that no worker answers with another config, and the
/// loader makes a new cache. When `parse` stops a pool that gave its cache
/// here, it waits for the workers (`PrefetchPool::discard`).
// PORT: not in Go (see `start_default_lib_prefetch`).
pub(crate) fn early_shared_resolution(
    loader: &FileLoader,
) -> Option<OfThreads<SharedResolutionCache>> {
    EARLY_POOL.with(|early| {
        let mut early = early.borrow_mut();
        let pool = early.as_ref()?;
        let fits = match pool.shared.resolve.get() {
            Some(Some(config)) => config.shared.clone().filter(|shared| {
                loader.host.stat_cache().is_none()
                    && pool.shared.config == PrefetchConfig::of_loader(loader)
                    && WorkerResolveConfig::of_loader_with(loader, Some(shared.clone()))
                        .is_some_and(|loader_config| loader_config.same(config))
            }),
            // An early pool with no root jobs: the loader sets its config.
            _ => return None,
        };
        if fits.is_none() {
            if let Some(pool) = early.take() {
                pool.discard();
            }
        } else if let Some(pool) = early.as_mut() {
            pool.handed = true;
        }
        #[cfg(test)]
        if fits.is_some() {
            EARLY_POOLS_TAKEN.with(|taken| taken.set(taken.get() + 1));
        }
        fits
    })
}

#[cfg(test)]
thread_local! {
    /// The early shared caches that loads on this thread took, for tests.
    static EARLY_POOLS_TAKEN: Cell<usize> = const { Cell::new(0) };
}

/// The early shared caches that loads on this thread took
/// (`early_shared_resolution`), for tests.
#[cfg(test)]
pub(crate) fn early_pools_taken() -> usize {
    EARLY_POOLS_TAKEN.with(Cell::get)
}

/// The `/// <reference lib="..." />` names at the top of a bundled lib
/// text, after its license comment. A guess for `start_default_lib_prefetch`.
fn bundled_lib_references(text: &'static str) -> Vec<&'static str> {
    const LIB: &str = "<reference lib=\"";
    let rest = if text.starts_with("/*") {
        text.find("*/").map_or("", |end| &text[end + 2..])
    } else {
        text
    };
    let mut names = Vec::new();
    for line in rest.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(directive) = line.strip_prefix("///") else {
            break;
        };
        if let Some(start) = directive.find(LIB) {
            let value = &directive[start + LIB.len()..];
            if let Some(end) = value.find('"') {
                names.push(&value[..end]);
            }
        }
    }
    names
}

/// Installs `PREFETCH` for the loading thread. Dropping it closes the
/// queue, so the workers stop (also when the loader panics).
struct PrefetchGuard(OfThreads<PrefetchShared>);

impl PrefetchGuard {
    fn install(shared: OfThreads<PrefetchShared>) -> Self {
        PREFETCH.with(|p| *p.borrow_mut() = Some(shared.clone()));
        Self(shared)
    }
}

impl Drop for PrefetchGuard {
    fn drop(&mut self) {
        PREFETCH.with(|p| p.borrow_mut().take());
        self.0.close();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The file whose worker job panics after it starts, for the tests of
/// `run_prefetch_worker`. Any thread's load sees it, so a test names a file of its
/// own temp dir.
#[cfg(test)]
pub(crate) static PANIC_IN_JOB: Mutex<Option<String>> = Mutex::new(None);

/// The worker transforms that loads took (`take_prefetched_mapped`), for
/// the tests: the file name, and whether a worker parse of the virtual text
/// came with the transform.
#[cfg(test)]
pub(crate) static MAPPED_TAKEN: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// Content-mapped files whose worker job the loader does not claim, for
/// the tests: `take_prefetched_mapped` waits up to 60 s for a worker to
/// start it, so a worker sends its transform. Any thread's load sees it,
/// so a test names files of its own temp dir.
#[cfg(test)]
pub(crate) static MAPPED_WAIT_FOR_WORKER: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Runs the queued jobs until the queue closes. `mapped_only`: a worker of
/// `add_mapped_workers`, which takes only the content-mapped jobs.
fn run_prefetch_worker(shared: &PrefetchShared, mapped_only: bool) {
    if shared.own_files {
        goport_cell::files::own_table();
    }
    let mut worker = PrefetchWorker::new(shared);
    while let Some((job, text)) = worker.next_job(mapped_only) {
        let started = shared.counts.is_some().then(std::time::Instant::now);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            #[cfg(test)]
            if lock(&PANIC_IN_JOB).as_deref() == Some(job.opts.file_name.as_str()) {
                panic!("test panic in the worker job of {}", job.opts.file_name);
            }
            worker.run_job(&job, text)
        }));
        // After a panic the loader makes the load itself, so a Go panic comes
        // from the loader.
        let result = result.unwrap_or_else(|_| {
            worker = PrefetchWorker::new(shared);
            None
        });
        job.settle(result);
        lock(&shared.ended).push(job.opts.path.clone());
        if let Some(started) = started {
            shared.count(|c| c.busy += started.elapsed());
        }
    }
}

/// The state of one parse worker.
struct PrefetchWorker<'s> {
    shared: &'s PrefetchShared,
    /// Go `bundled.WrapFS(osvfs.FS())`.
    os_fs: Rc<dyn Fs>,
    /// `os_fs` with the lookups of all workers.
    fs: Rc<dyn Fs>,
    /// Made with the first job after the loader set `resolve`.
    resolver: Option<WorkerResolver>,
    /// `PrefetchQueue::busy` counts this worker.
    is_busy: Cell<bool>,
}

/// A worker that ends with a panic is not busy, so nobody waits for it.
impl Drop for PrefetchWorker<'_> {
    fn drop(&mut self) {
        if self.is_busy.get() {
            self.end_work(&mut lock(&self.shared.queue));
        }
    }
}

impl<'s> PrefetchWorker<'s> {
    fn new(shared: &'s PrefetchShared) -> Self {
        let os_fs = crate::frontend::bundled::wrap_fs(crate::frontend::vfs::osvfs_fs());
        PrefetchWorker {
            shared,
            fs: Rc::new(WorkerFs {
                fs: os_fs.clone(),
                stats: shared.stats.clone(),
            }),
            os_fs,
            resolver: None,
            is_busy: Cell::new(false),
        }
    }

    /// This worker runs a job or makes jobs now, until `end_work`.
    fn begin_work(&self, queue: &mut PrefetchQueue) {
        queue.busy += 1;
        self.is_busy.set(true);
    }

    fn end_work(&self, queue: &mut PrefetchQueue) {
        queue.busy -= usize::from(self.is_busy.take());
        if queue.closed && queue.busy == 0 {
            self.shared.stopped.notify_all();
        }
    }

    /// The resolver, when the loader or the early pool has set its config.
    fn resolver(&mut self) -> Option<&WorkerResolver> {
        let shared = self.shared;
        if self.resolver.is_none()
            && let Some(Some(config)) = shared.resolve.get()
        {
            let resolver_fs: Rc<dyn Fs> = Rc::new(WorkerFs {
                fs: self.os_fs.clone(),
                stats: shared.stats.clone(),
            });
            self.resolver = Some(WorkerResolver::new(
                config,
                resolver_fs,
                &shared.config.current_directory,
                shared.stats.host.get().is_some(),
            ));
        }
        self.resolver.as_ref()
    }

    /// Queues the root files `names` of an early pool below the other jobs,
    /// and the packages that they import on top. The last call for the pool has
    /// all root files ranked (`rank_largest`).
    // PERF: the workers do this while the main thread still makes the program.
    // The main thread then finds each root file with a job. The jobs are made
    // without the lock of the queue: one worker alone takes 7 ms for the 7,000
    // files of VS Code, and the others have no work.
    fn queue_roots(&mut self, names: &[String]) {
        let shared = self.shared;
        let jobs: Vec<_> = names
            .iter()
            .filter_map(|name| {
                let name = Path::from(name.as_str());
                let (opts, script_kind) = shared.parse_options(&name)?;
                Some(Arc::new(PrefetchJob::new(name, opts, script_kind)))
            })
            .filter(|job| shared.jobs.insert(job))
            .collect();
        // Without them, the parse of a file finds its packages.
        let packages = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.read_roots(&jobs)
        }));
        let mut queue = lock(&shared.queue);
        for job in jobs.iter().rev() {
            queue.pending.push_front(job.clone());
        }
        shared.wake(&mut queue, jobs.len());
        if let Some(roots) = &mut queue.roots {
            roots.jobs.extend(jobs);
            roots.makers -= 1;
            if roots.makers == 0
                && roots.names.is_empty()
                && let Some(roots) = queue.roots.take()
            {
                shared.count(|c| c.early_roots = roots.jobs.len());
                shared.rank(&mut queue, roots.jobs, roots.largest);
            }
        }
        drop(queue);
        shared.queue_names(packages.unwrap_or_default());
    }

    /// Reads the files of `jobs` and gives the files of the packages that they
    /// import.
    // PERF: a package can be the start of a long chain of files, and only one
    // file of the chain is known at a time. When the last root files named it,
    // the chain ran alone at the end of the load: redis took 22 ms on t3-server.
    fn read_roots(&mut self, jobs: &[Arc<PrefetchJob>]) -> Vec<Path> {
        let shared = self.shared;
        let fs = self.fs.clone();
        let mut names = Vec::new();
        let Some((resolver, config)) = self
            .resolver()
            .zip(shared.resolve.get().and_then(Option::as_ref))
        else {
            return names;
        };
        let mut seen = FxHashSet::default();
        for job in jobs {
            let file_name = &job.opts.file_name;
            let (text, true) = fs.read_file(file_name) else {
                continue;
            };
            let is_new = |package: &&str| !seen.contains(*package);
            let packages: Vec<_> = imported_packages(&text).filter(is_new).collect();
            if !packages.is_empty()
                && let Some((meta, _)) = resolver.meta(config, file_name)
            {
                for package in packages {
                    names.extend(resolver.file_of_package(package, file_name, &meta));
                    seen.insert(package.to_string());
                }
            }
            if let PrefetchState::Queued(early) = &mut *lock(&job.state) {
                *early = Some(text);
            }
        }
        names
    }

    /// Ends the last job and takes the next one, with its text when it is read.
    /// Waits for one. `None`: the queue is closed.
    fn next_job(&mut self, mapped_only: bool) -> Option<(Arc<PrefetchJob>, Option<String>)> {
        let shared = self.shared;
        let mut queue = lock(&shared.queue);
        loop {
            self.end_work(&mut queue);
            if queue.closed {
                return None;
            }
            let mut job = None;
            if !mapped_only {
                job = queue.first.take();
                if job.is_none()
                    && let Some(roots) = queue.roots.as_mut().filter(|r| !r.names.is_empty())
                {
                    let names = roots.take();
                    self.begin_work(&mut queue);
                    drop(queue);
                    self.queue_roots(&names);
                    queue = lock(&shared.queue);
                    continue;
                }
                if job.is_none()
                    && let Some((jobs, count)) = queue.rank.take()
                {
                    self.begin_work(&mut queue);
                    drop(queue);
                    shared.rank_largest(&*self.fs, jobs, count);
                    queue = lock(&shared.queue);
                    continue;
                }
                job = job.or_else(|| queue.pending.pop_back());
            }
            let Some(job) = job.or_else(|| queue.mapped.pop()) else {
                shared.idle.notify_one();
                queue.sleepers += 1;
                queue = shared
                    .ready
                    .wait(queue)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                continue;
            };
            let mut state = lock(&job.state);
            // A job that moved up is in the list twice.
            if let PrefetchState::Queued(text) = &mut *state {
                let text = text.take();
                *state = PrefetchState::Running;
                drop(state);
                self.begin_work(&mut queue);
                return Some((job, text));
            }
        }
    }

    /// Reads and parses the file of a job, resolves its references and
    /// queues their files.
    fn run_job(&mut self, job: &PrefetchJob, text: Option<String>) -> Option<PrefetchResult> {
        let shared = self.shared;
        let fs = self.fs.clone();
        if let Some(transform) = &job.mapped {
            return prefetch_mapped(&*fs, job, transform);
        }
        let resolver = self.resolver();
        // The job of a cached file reads nothing. When the loader asks for the
        // file (the host does not give it), the loader parses it.
        if let Some(cached) = &job.cached {
            if let Some(file) = cached.upgrade() {
                shared.queue_references(&*fs, &file, resolver, None);
            }
            return None;
        }
        // The loader takes the metadata of the file, so the parse uses it. A
        // bundled lib has none.
        let load = resolver
            .zip(shared.resolve.get().and_then(Option::as_ref))
            .filter(|(_, config)| config.prep && bundled_text(&job.opts.file_name).is_none());
        let meta = load.and_then(|(resolver, config)| resolver.meta(config, &job.opts.file_name));
        let opts = load
            .zip(meta.as_ref())
            .map(|((_, config), (meta, _))| SourceFileParseOptions {
                external_module_indicator_options: get_external_module_indicator_options(
                    &job.opts.file_name,
                    &config.options,
                    meta,
                ),
                ..job.opts.clone()
            });
        let mut result = prefetch_parse(&*fs, job, text, opts.as_ref().unwrap_or(&job.opts))?;
        WORKER_READS.fetch_add(1, AtomicOrdering::Relaxed);
        if let Some(parse) = &result.parse {
            let input = load
                .zip(meta)
                .map(|((resolver, config), (meta, logs))| LoadInput {
                    meta,
                    logs,
                    synthetic: resolver.synthetic_imports(config, parse),
                    outside_root: is_outside_root(
                        &config.options,
                        parse,
                        shared.config.use_case_sensitive_file_names,
                    ),
                });
            result.load = shared.queue_references(&*fs, parse, resolver, input);
        }
        // Other workers have the files that this one references now.
        if crate::program::binds_after_parse()
            && !job.freeable
            && let Some(WorkerParse::New(parse)) = result.parse.take()
        {
            let parse_options = parse.info.parse_options.clone();
            let file = parse.register();
            result.parse = Some(if crate::program::bind_after_parse(&file) {
                WorkerParse::Registered(file)
            } else {
                WorkerParse::New(parse_file(
                    &parse_options,
                    result.text.clone(),
                    job.script_kind,
                ))
            });
        }
        Some(result)
    }
}

/// A parse worker's resolver: the program resolver of a Go parse task,
/// on the worker's file system.
struct WorkerResolver {
    resolver: DefaultResolver,
    options: Arc<CompilerOptions>,
    /// The project reference redirects of `WorkerResolveConfig::references`,
    /// made on first use.
    redirects: RefCell<Vec<Option<Rc<WorkerRedirect>>>>,
}

/// Go `module.ResolvedProjectReference` of a project reference, for a
/// parse worker: the reference's config name and options.
struct WorkerRedirect {
    config_name: String,
    options: Arc<CompilerOptions>,
    /// `traceResolution` of the reference: `options` does not have it.
    traces: bool,
}

impl ModuleResolvedProjectReference for WorkerRedirect {
    fn config_name(&self) -> &str {
        &self.config_name
    }

    fn compiler_options(&self) -> Option<Arc<CompilerOptions>> {
        Some(self.options.clone())
    }
}

/// Go `module.ResolutionHost` of a worker resolver.
struct WorkerResolutionHost {
    fs: Rc<dyn Fs>,
    current_directory: String,
}

impl ResolutionHost for WorkerResolutionHost {
    fn fs(&self) -> &dyn Fs {
        &*self.fs
    }

    fn get_current_directory(&self) -> &str {
        &self.current_directory
    }
}

/// `options` for a worker resolver: the loader's resolver writes the
/// traces; a worker makes none.
fn worker_options(options: &CompilerOptions) -> Arc<CompilerOptions> {
    let mut options = options.clone();
    options.trace_resolution = Tristate::Unknown;
    Arc::new(options)
}

impl WorkerResolver {
    fn new(
        config: &WorkerResolveConfig,
        fs: Rc<dyn Fs>,
        current_directory: &str,
        log_lookups: bool,
    ) -> Self {
        let options = worker_options(&config.options);
        let host: Rc<dyn ResolutionHost> = Rc::new(WorkerResolutionHost {
            fs,
            current_directory: current_directory.to_string(),
        });
        let mut resolver = new_resolver(ResolverOptions {
            host: Some(host),
            compiler_options: Some(options.clone()),
            typings_location: config.typings_location.clone(),
            project_name: config.project_name.clone(),
            extra_extensions: config.extra_extensions.clone(),
            package_json_cache: None,
        });
        resolver.caches.shared = config.shared.clone().map(|cache| SharedResolutionLink {
            cache,
            publish: true,
            by_root: !log_lookups,
        });
        resolver
            .package_json_info_cache
            .share(config.package_jsons.clone());
        set_worker_lookup_log(log_lookups);
        WorkerResolver {
            resolver,
            options,
            redirects: RefCell::new(vec![None; config.references.len()]),
        }
    }

    /// The redirect of reference `index` of `config`.
    fn redirect(&self, config: &WorkerResolveConfig, index: usize) -> Rc<WorkerRedirect> {
        self.redirects.borrow_mut()[index]
            .get_or_insert_with(|| {
                let (config_name, options) = &config.references[index];
                Rc::new(WorkerRedirect {
                    config_name: config_name.clone(),
                    options: worker_options(options),
                    traces: options.trace_resolution.is_true(),
                })
            })
            .clone()
    }

    /// The project reference redirect of the file of `path`: the source
    /// file and the redirect. Go resolves the references of a source file
    /// or an output `.d.ts` file of a project reference with the
    /// reference's options, from its source file
    /// (`getRedirectForResolution`).
    fn redirect_of<'c>(
        &self,
        config: &'c WorkerResolveConfig,
        path: &Path,
    ) -> Option<(&'c str, Rc<WorkerRedirect>)> {
        config
            .redirects
            .get(path)
            .map(|(source, index)| (source.as_str(), self.redirect(config, *index)))
    }

    /// Go `loadSourceFileMetaData` of `file_name` with the program's
    /// options: the scope of its directory comes from the shared cache, or
    /// the worker finds it and stores it there with its lookup logs.
    fn meta(
        &self,
        config: &WorkerResolveConfig,
        file_name: &str,
    ) -> Option<(SourceFileMetaData, LookupLogs)> {
        let cache = config.shared.as_ref()?;
        let directory = get_directory_path(file_name);
        let scope = match cache.get_scope(&directory) {
            Some(scope) => scope,
            None => {
                let caches = &self.resolver.caches;
                caches.start_package_json_log();
                let value = PackageScope::of(
                    self.resolver
                        .get_package_scope_for_path(&directory)
                        .as_deref(),
                );
                let package_jsons = caches.take_package_json_log();
                let lookups = caches.take_worker_lookup_log();
                cache.store_scope(
                    &directory,
                    SharedResolution {
                        value,
                        package_jsons,
                        lookups,
                        ahead: None,
                    },
                )
            }
        };
        Some((
            super::file_loader::meta_of_package_scope(scope.value, &self.options, file_name),
            (scope.package_jsons, scope.lookups),
        ))
    }

    /// The file that `import .. from "package"` in the root file `file_name`
    /// adds to the program. A guess: it does not read the project references.
    fn file_of_package(
        &self,
        package: &str,
        file_name: &str,
        meta: &SourceFileMetaData,
    ) -> Option<Path> {
        if !super::file_loader::workers_resolve_imports(&self.options) {
            return None;
        }
        let options = Some(&*self.options);
        let usage = ImportUsage::Other;
        let mode =
            super::file_loader::mode_for_import_usage(usage, file_name, meta, options, &mut None);
        let resolver = &self.resolver;
        let answer = resolver.resolve_module_name_shared(package, file_name, mode, None)?;
        let file = &answer.value;
        let is_typescript = file.is_resolved()
            && file_extension_is_one_of(
                &file.resolved_file_name,
                SUPPORTED_TS_EXTENSIONS_WITH_JSON_FLAT,
            );
        is_typescript.then(|| file_name_handle(&file.resolved_file_name, &file.resolved_path))
    }

    /// The synthetic imports of `file`, with the options of its redirect.
    fn synthetic_imports(
        &self,
        config: &WorkerResolveConfig,
        file: &SourceFileInfo,
    ) -> SyntheticImports {
        match self.redirect_of(config, file.path()) {
            Some((_, redirect)) => SyntheticImports::of(file, &redirect.options),
            None => SyntheticImports::of(file, &self.options),
        }
    }

    /// Resolves the type references and imports of a parsed file, as the
    /// loader's `resolve_type_reference_directives` and
    /// `resolve_imports_and_module_augmentations` do, and adds the names of
    /// the resolved files to `names`. The resolver publishes the answers to
    /// the shared cache. With `load`, the imports go into it, and it is
    /// complete when they are all that the file needs.
    fn resolve(
        &self,
        shared: &PrefetchShared,
        file: &SourceFileInfo,
        load: Option<&mut FileLoad>,
        names: &mut Vec<Path>,
    ) -> Option<()> {
        let Some(Some(config)) = shared.resolve.get() else {
            return None;
        };
        let file_name = file.file_name();
        let redirect = self.redirect_of(config, file.path());
        let (containing_file, options) = match &redirect {
            Some((source, redirect)) => (*source, redirect.options.clone()),
            None => (file_name, self.options.clone()),
        };
        // Another module resolution kind panics in the resolver.
        if !super::file_loader::workers_resolve_imports(&options) {
            return None;
        }
        let redirect_ref = redirect
            .as_ref()
            .map(|(_, redirect)| &**redirect as &dyn ModuleResolvedProjectReference);
        let mut own = FileLoad::default();
        let load = match load {
            Some(load) => {
                load.redirect = redirect
                    .as_ref()
                    .map(|(source, redirect)| (redirect.config_name.clone(), source.to_string()));
                load
            }
            // Go `loadSourceFileMetaData` reads the program's options.
            None => {
                own.meta = super::file_loader::source_file_meta_data(
                    &self.resolver,
                    &self.options,
                    file_name,
                );
                &mut own
            }
        };
        for reference in &file.type_reference_directives {
            if shared.is_closed() {
                return None;
            }
            // Go: fileloader.go:1038 getModeForTypeReferenceDirectiveInFile
            let mode = if reference.resolution_mode != RESOLUTION_MODE_NONE {
                reference.resolution_mode
            } else {
                super::file_loader::get_default_resolution_mode_for_file(
                    file_name, &load.meta, &options,
                )
            };
            let (resolved, _) = self.resolver.resolve_type_reference_directive(
                &reference.file_name,
                containing_file,
                mode,
                redirect_ref,
            );
            if resolved.is_resolved() {
                names.push(file_name_handle(
                    &resolved.resolved_file_name,
                    &resolved.resolved_path,
                ));
            }
        }
        let synthetic = load.synthetic.clone();
        let first_import = synthetic.names().count();
        let read = |name: Node, adds: bool| {
            let is_source_phase = is_source_phase_import(name.parent());
            (name.text(), import_usage(name), adds, is_source_phase)
        };
        // The module names in the order of the loader
        // (`resolve_imports_and_module_augmentations`). A synthetic import is
        // a plain `import .. from`, and a module augmentation adds no file.
        let module_names: Vec<_> = synthetic
            .names()
            .map(|name| (name, ImportUsage::Other, true, false))
            .chain((file.imports.iter()).map(|import| read(import, import_adds_file(import))))
            .chain(
                (file.module_augmentations.iter())
                    .filter(|name| name.kind() == SyntaxKind::StringLiteral)
                    .map(|name| read(name, false)),
            )
            .collect();
        load.complete = file.type_reference_directives.is_empty()
            && file.referenced_files.is_empty()
            && file.lib_reference_directives.is_empty();
        load.resolutions.reserve(module_names.len());
        let mut file_emit_mode = None;
        for (index, (specifier, usage, adds, is_source_phase)) in
            module_names.into_iter().enumerate()
        {
            if shared.is_closed() {
                return None;
            }
            // ts#63915: the loader does not resolve a source phase import.
            if specifier.is_empty() || is_source_phase {
                continue;
            }
            let mode = super::file_loader::mode_for_import_usage(
                usage,
                file_name,
                &load.meta,
                Some(&options),
                &mut file_emit_mode,
            );
            // ts#64491: nor an ambient module that the file declares; it
            // maps the name to an empty resolution (fileloader.go:887).
            if file
                .ambient_module_names
                .iter()
                .any(|name| name == specifier)
            {
                let key = ModeAwareCacheKey {
                    name: specifier.to_string(),
                    mode,
                };
                load.resolutions.insert(key, Arc::default());
                // The loader writes the trace of the name.
                load.complete &= !redirect.as_ref().is_some_and(|(_, to)| to.traces);
                continue;
            }
            let answer = self.resolver.resolve_module_name_shared(
                specifier,
                containing_file,
                mode,
                redirect_ref,
            )?;
            let resolved = &answer.value;
            // The loader adds a JS file only with allowJs, and not from
            // node_modules at the default depth (`should_add_file`).
            if adds
                && resolved.is_resolved()
                && (file_extension_is_one_of(
                    &resolved.resolved_file_name,
                    SUPPORTED_TS_EXTENSIONS_WITH_JSON_FLAT,
                ) || options.get_allow_js() && !resolved.is_external_library_import)
            {
                names.push(file_name_handle(
                    &resolved.resolved_file_name,
                    &resolved.resolved_path,
                ));
            }
            load.add_import(
                file.path(),
                index as i32 - first_import as i32,
                specifier,
                mode,
                answer,
                adds,
                config,
                &options,
            );
        }
        Some(())
    }
}

/// The packages that the imports at the top of `text` name. A guess from the
/// text: `from ".."` in a line that starts as an import or an export, or with
/// the end of its list.
fn imported_packages(text: &str) -> impl Iterator<Item = &str> {
    const TOP: usize = 8 << 10;
    const FROM: &str = " from ";
    let top = &text.as_bytes()[..text.len().min(TOP)];
    let from = memmem::Finder::new(FROM);
    let mut start = 0;
    let ends = std::iter::from_fn(move || {
        start += from.find(&top[start..])? + FROM.len();
        Some(start)
    });
    ends.filter_map(move |end| {
        let line = memchr::memrchr(b'\n', &top[..end]).map_or(0, |at| at + 1);
        let starts = |start: &str| top[line..].starts_with(start.as_bytes());
        if !(starts("import ") || starts("export ") || starts("}")) {
            return None;
        }
        let name = &text[end..];
        let quote = name.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (name, _) = name[1..].split_once(quote)?;
        (!name.starts_with(['.', '/'])).then_some(name)
    })
}

/// What a parse worker knows of its file before it resolves the imports.
struct LoadInput {
    meta: SourceFileMetaData,
    logs: LookupLogs,
    synthetic: SyntheticImports,
    outside_root: bool,
}

/// True when `file` can be a source file outside the root directory of a
/// program with `options`. With no root directory and no config file, the
/// files give the directory, and this is true for each source file.
// PERF: Go makes the list of all source files and tests each one
// (`checkSourceFilesBelongToPath`). A file is not in the cache then: this
// took 4 ms on VS Code. The thread that loads the file knows the answer.
fn is_outside_root(
    options: &CompilerOptions,
    file: &SourceFileInfo,
    use_case_sensitive_file_names: bool,
) -> bool {
    let root = if options.root_dir.is_empty() {
        Cow::Owned(get_directory_path(&options.config_file_path))
    } else {
        Cow::Borrowed(options.root_dir.as_str())
    };
    !file.is_declaration_file
        && !contains_rooted_path(&root, file.file_name(), use_case_sensitive_file_names)
}

/// The lookups that Go `cachedvfs` caches (all but `Stat`), in maps that
/// other threads can read. The parse workers of one load share one
/// (`SharedStatCache`). The `tsc -b` host's cached file system keeps its
/// cache in them too (`BuildStatCache`).
#[derive(Default)]
pub struct StatCache {
    file_exists: StatMap<bool>,
    directory_exists: StatMap<bool>,
    realpath: StatMap<String>,
    entries: StatMap<Entries>,
}

/// The shards of a `StatMap`.
const STAT_MAP_SHARDS: usize = 64;

/// How long a lookup waits for the thread that loads the same path
/// (`StatMap::get_or_load`) before it loads the path itself.
const STAT_MAP_WAIT: std::time::Duration = std::time::Duration::from_micros(20);

/// Go `collections.SyncMap` of one `cachedvfs` lookup, for threads: one map
/// per shard of the path hash. The parse workers of a directory ask for
/// the same package.json scope and `node_modules` lookups together, so a
/// miss marks its path as loading (`StatSlot::Loading`): a thread that asks
/// for that path meanwhile waits for the answer (`STAT_MAP_WAIT`, spinning:
/// a lock wait costs more than the call) and makes no call of its own.
// PORT: Go `cachedvfs` loads outside the map (cachedvfs.go:56, in
// `DirectoryExists` at :49), so two goroutines can both call the file
// system for one path. The answer is the same.
struct StatMap<V> {
    shards: Box<[Mutex<FxHashMap<String, StatSlot<V>>>]>,
}

enum StatSlot<V> {
    Ready(V),
    /// A thread loads the value now. It sets the cell, then makes the slot
    /// `Ready`.
    Loading(Arc<OnceLock<V>>),
}

impl<V: Clone> StatSlot<V> {
    fn value(&self) -> Option<V> {
        match self {
            StatSlot::Ready(value) => Some(value.clone()),
            StatSlot::Loading(cell) => cell.get().cloned(),
        }
    }
}

impl<V> Default for StatMap<V> {
    fn default() -> Self {
        StatMap {
            shards: (0..STAT_MAP_SHARDS).map(|_| Mutex::default()).collect(),
        }
    }
}

impl<V: Clone> StatMap<V> {
    fn shard(&self, path: &str) -> &Mutex<FxHashMap<String, StatSlot<V>>> {
        use std::hash::BuildHasher;
        const _: () = assert!(STAT_MAP_SHARDS == 64);
        let hash = rustc_hash::FxBuildHasher.hash_one(path);
        &self.shards[crate::frontend::module::shard_index(hash)]
    }

    /// The cached value of `path`.
    fn get(&self, path: &str) -> Option<V> {
        lock(self.shard(path)).get(path).and_then(StatSlot::value)
    }

    /// The cached value of `path`, or `load()` stored as it.
    fn get_or_load(&self, path: &str, load: impl FnOnce() -> V) -> V {
        let mut load = Some(load);
        self.get_or_load_dyn(path, &mut || (load.take().expect("one load"))())
    }

    /// `get_or_load` with one copy for each type of value.
    #[inline(never)]
    fn get_or_load_dyn(&self, path: &str, load: &mut dyn FnMut() -> V) -> V {
        let loading = {
            let mut shard = lock(self.shard(path));
            match shard.get(path) {
                Some(StatSlot::Ready(value)) => return value.clone(),
                Some(StatSlot::Loading(cell)) => Some(cell.clone()),
                None => {
                    shard.insert(path.to_string(), StatSlot::Loading(Arc::default()));
                    None
                }
            }
        };
        if let Some(cell) = loading {
            let start = std::time::Instant::now();
            loop {
                if let Some(value) = cell.get() {
                    return value.clone();
                }
                for _ in 0..32 {
                    std::hint::spin_loop();
                }
                if start.elapsed() > STAT_MAP_WAIT {
                    // The loading thread is slow (or descheduled): the
                    // answer is the same.
                    return load();
                }
            }
        }
        let value = load();
        self.insert_if_absent(path, value)
    }

    /// Stores `value` as the value of `path` when there is none (or only
    /// a load of it). Returns the value that the map has.
    fn insert_if_absent(&self, path: &str, value: V) -> V {
        let mut shard = lock(self.shard(path));
        match shard.get_mut(path) {
            Some(StatSlot::Ready(old)) => old.clone(),
            Some(slot) => {
                if let StatSlot::Loading(cell) = slot {
                    let _ = cell.set(value.clone());
                }
                *slot = StatSlot::Ready(value.clone());
                value
            }
            None => {
                shard.insert(path.to_string(), StatSlot::Ready(value.clone()));
                value
            }
        }
    }

    fn clear(&self) {
        for shard in &self.shards {
            lock(shard).clear();
        }
    }
}

/// Stores the value of `path` in `from` in `to`, when `to` has none.
fn copy_stat<V: Clone>(from: &StatMap<V>, to: &StatMap<V>, path: &str) {
    if let Some(value) = from.get(path) {
        to.insert_if_absent(path, value);
    }
}

/// Stores each value of `from` in `to`, when `to` has none for its path.
/// `from` is empty after.
fn merge_stats<V: Clone>(from: &StatMap<V>, to: &StatMap<V>) {
    for shard in &from.shards {
        let slots = std::mem::take(&mut *lock(shard));
        for (path, slot) in slots {
            if let Some(value) = slot.value() {
                to.insert_if_absent(&path, value);
            }
        }
    }
}

impl StatCache {
    /// The cached `FileExists(path)`, or `load()` stored as it.
    pub fn file_exists(&self, path: &str, load: impl FnOnce() -> bool) -> bool {
        self.file_exists.get_or_load(path, load)
    }

    /// The cached `DirectoryExists(path)`, or `load()` stored as it.
    pub fn directory_exists(&self, path: &str, load: impl FnOnce() -> bool) -> bool {
        self.directory_exists.get_or_load(path, load)
    }

    /// The cached `Realpath(path)`, or `load()` stored as it.
    pub fn realpath(&self, path: &str, load: impl FnOnce() -> String) -> String {
        self.realpath.get_or_load(path, load)
    }

    /// The cached `GetAccessibleEntries(path)`, or `load()` stored as it.
    pub fn entries(&self, path: &str, load: impl FnOnce() -> Entries) -> Entries {
        self.entries.get_or_load(path, load)
    }

    /// Stores the value of `lookup` in `from` here, when this cache has
    /// none.
    fn copy_from(&self, from: &StatCache, lookup: &StatLookup) {
        let path = lookup.path.as_str();
        match lookup.kind {
            StatKind::FileExists => copy_stat(&from.file_exists, &self.file_exists, path),
            StatKind::DirectoryExists => {
                copy_stat(&from.directory_exists, &self.directory_exists, path);
            }
            StatKind::Realpath => copy_stat(&from.realpath, &self.realpath, path),
            StatKind::Entries => copy_stat(&from.entries, &self.entries, path),
        }
    }

    /// Go `cachedvfs.FS.ClearCache` for these lookups.
    pub fn clear(&self) {
        self.file_exists.clear();
        self.directory_exists.clear();
        self.realpath.clear();
        self.entries.clear();
    }
}

/// The lookup cache of the `tsc -b` host's file system
/// (`CompilerHost::stat_cache`), shared with the parse workers of its
/// program loads.
///
/// PORT: Go parse tasks share the host's cachedvfs, which lasts for the
/// whole build, and a write does not update it (cachedvfs.go:145). So each
/// lookup that a program makes before the build writes that path stays
/// for the later programs. The parse workers here also resolve guesses:
/// imports with a guessed resolution mode, files that the loader may not
/// load. A lookup of a guess must not stay, because Go does not make it.
/// So the workers read `cached` and keep their own lookups in `load`,
/// which the load clears at its end (`end_load`). What stays in `cached`
/// is what Go caches:
/// - the lookups of the host's file system (the loader and the
///   orchestrator). A lookup that a worker of the load made already is
///   taken from `load` (the build writes nothing during a load);
/// - the lookups of the worker answers that the loader takes
///   (`SharedResolution::lookups`), which the load adds at its end;
/// - the lookups of the config matches that config threads made for the
///   orchestrator (`add`).
#[derive(Default)]
pub struct BuildStatCache {
    /// Go `cachedvfs`: kept for the whole build.
    cached: StatCache,
    /// The lookups of the parse workers of the load that runs now, which
    /// `cached` did not have.
    load: StatCache,
}

impl BuildStatCache {
    /// A lookup of the host's file system: the value in `cached`, else the
    /// value that a worker of this load found, else `load()`, stored in
    /// `cached`, as Go `cachedvfs` stores each lookup.
    fn host_lookup<V: Clone>(
        &self,
        map: impl Fn(&StatCache) -> &StatMap<V>,
        path: &str,
        load: impl FnOnce() -> V,
    ) -> V {
        let cached = map(&self.cached);
        if let Some(value) = cached.get(path) {
            return value;
        }
        let value = map(&self.load).get(path).unwrap_or_else(load);
        cached.insert_if_absent(path, value)
    }

    /// A parse worker's lookup: the value in `cached`, else in `load`, else
    /// `load()` stored in `load`. A lookup that `cached` does not have goes
    /// into the log of the resolution that runs (`note_worker_lookup`).
    fn worker_lookup<V: Clone>(
        &self,
        map: impl Fn(&StatCache) -> &StatMap<V>,
        kind: StatKind,
        path: &str,
        load: impl FnOnce() -> V,
    ) -> V {
        if let Some(value) = map(&self.cached).get(path) {
            return value;
        }
        note_worker_lookup(kind, path);
        map(&self.load).get_or_load(path, load)
    }

    /// The host's `FileExists(path)` (see `host_lookup`).
    pub fn file_exists(&self, path: &str, load: impl FnOnce() -> bool) -> bool {
        self.host_lookup(|c| &c.file_exists, path, load)
    }

    /// The host's `DirectoryExists(path)` (see `host_lookup`).
    pub fn directory_exists(&self, path: &str, load: impl FnOnce() -> bool) -> bool {
        self.host_lookup(|c| &c.directory_exists, path, load)
    }

    /// The host's `Realpath(path)` (see `host_lookup`).
    pub fn realpath(&self, path: &str, load: impl FnOnce() -> String) -> String {
        self.host_lookup(|c| &c.realpath, path, load)
    }

    /// The host's `GetAccessibleEntries(path)` (see `host_lookup`).
    pub fn entries(&self, path: &str, load: impl FnOnce() -> Entries) -> Entries {
        self.host_lookup(|c| &c.entries, path, load)
    }

    /// Moves the lookups in `lookups` that `cached` does not have into
    /// `cached`: the lookups that another thread made for the host's file
    /// system, when the host takes that thread's result
    /// (config_prefetch.rs). `lookups` is empty after.
    pub fn add(&self, lookups: &StatCache) {
        merge_stats(&lookups.file_exists, &self.cached.file_exists);
        merge_stats(&lookups.directory_exists, &self.cached.directory_exists);
        merge_stats(&lookups.realpath, &self.cached.realpath);
        merge_stats(&lookups.entries, &self.cached.entries);
    }

    /// Starts a program load whose parse workers use this cache.
    fn start_load(&self) {
        self.load.clear();
    }

    /// Ends a program load, after its parse workers ended: adds to `cached`
    /// the lookups of the worker answers that the loader took
    /// (`DefaultResolver::take_worker_lookups`), and drops the other worker
    /// lookups.
    pub fn end_load(&self, taken: &[Arc<[StatLookup]>]) {
        for lookup in taken.iter().flat_map(|lookups| lookups.iter()) {
            self.cached.copy_from(&self.load, lookup);
        }
        self.load.clear();
    }

    /// Go `cachedvfs.FS.ClearCache` for these lookups.
    pub fn clear(&self) {
        self.cached.clear();
        self.load.clear();
    }
}

/// Go `cachedvfs` for the parse workers: the lookups that `CachedFs`
/// caches, shared by the workers of one load. Module resolution and import
/// guesses ask for the same paths many times.
///
/// PORT: Go parse tasks share the host's cachedvfs. When the loader's host
/// keeps its cache in a `BuildStatCache` (`CompilerHost::stat_cache`, the
/// `tsc -b` host), the workers use that cache (`host`) in place of `own`:
/// they read what the build has cached, and the host's file system reads
/// what they found.
#[derive(Default)]
pub(crate) struct SharedStatCache {
    own: StatCache,
    host: OnceLock<OfThreads<BuildStatCache>>,
    /// The OS stat of each path that a `FileExists`, `DirectoryExists` or
    /// root file size (`PrefetchShared::rank_largest`) asked for in the load,
    /// as (is a directory, size), when there is no host cache. Go
    /// `vfs.Common` answers each of the two lookups with a stat
    /// (internal.go:59, :64), so here one stat answers all three. Not for
    /// the lookups of a bundled path (`exists`).
    // PORT: Go `cachedvfs` caches `DirectoryExists` and `FileExists` in two
    // maps (cachedvfs.go:49, :65), so Go makes one stat per lookup kind: 2
    // stats for a path that it asks both of. Here the first lookup of a
    // path fixes both answers for the load, and for the program's symlink
    // cache, which reads them after the load (`HostStatCache::Load`,
    // `HostStatFs`). So the port makes fewer stats than Go. The answers
    // are Go's unless the file system changes between Go's two stats of
    // one path. The load writes no file, so the output of the load is the
    // same.
    nodes: StatMap<Option<(bool, i64)>>,
}

impl SharedStatCache {
    /// The cached value of `path` in the host's cache (when there is one,
    /// `BuildStatCache::worker_lookup`) or else in the workers' own cache,
    /// or `load()` stored there.
    fn lookup<V: Clone>(
        &self,
        map: impl Fn(&StatCache) -> &StatMap<V>,
        kind: StatKind,
        path: &str,
        load: impl FnOnce() -> V,
    ) -> V {
        match self.host.get() {
            Some(host) => host.worker_lookup(map, kind, path, load),
            None => map(&self.own).get_or_load(path, load),
        }
    }

    /// The OS stat of `path` on `fs` (see `nodes`).
    fn node(&self, fs: &dyn Fs, path: &str) -> Option<(bool, i64)> {
        self.nodes.get_or_load(path, || {
            fs.stat(path).map(|info| (info.is_dir(), info.size()))
        })
    }

    /// `FileExists` (or with `directory`, `DirectoryExists`) of `path` on
    /// `fs`, the bundled wrapper of the OS file system. For an OS path it is
    /// Go `vfs.Common.FileExists` or `DirectoryExists`, each a stat, so one
    /// stat in `nodes` answers both (see the PORT note there). A bundled
    /// path is answered by `fs` itself (no syscall): there the stat and the
    /// lookups differ (Go embed.go:66 and :85: `Stat("bundled:///")` is a
    /// directory, but `DirectoryExists("bundled:///")` is false). `None`
    /// with a host cache: its lookups of each kind stay for later programs,
    /// so they must not answer each other (`BuildStatCache`).
    fn exists(&self, fs: &dyn Fs, path: &str, directory: bool) -> Option<bool> {
        if self.host.get().is_some() {
            return None;
        }
        if crate::frontend::bundled::is_bundled(path) {
            return Some(if directory {
                fs.directory_exists(path)
            } else {
                fs.file_exists(path)
            });
        }
        Some(
            self.node(fs, path)
                .is_some_and(|(is_dir, _)| is_dir == directory),
        )
    }
}

/// A parse worker's file system: the OS file system of its thread with the
/// shared stat cache.
struct WorkerFs {
    fs: Rc<dyn Fs>,
    stats: OfThreads<SharedStatCache>,
}

impl Fs for WorkerFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.fs.use_case_sensitive_file_names()
    }

    fn file_exists(&self, path: &str) -> bool {
        if let Some(exists) = self.stats.exists(&*self.fs, path, false) {
            return exists;
        }
        self.stats.lookup(
            |c| &c.file_exists,
            StatKind::FileExists,
            path,
            || self.fs.file_exists(path),
        )
    }

    fn read_file(&self, path: &str) -> (String, bool) {
        self.fs.read_file(path)
    }

    fn write_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.write_file(path, data)
    }

    fn append_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.append_file(path, data)
    }

    fn remove(&self, path: &str) -> Result<(), FsError> {
        self.fs.remove(path)
    }

    fn chtimes(
        &self,
        path: &str,
        a_time: Option<std::time::SystemTime>,
        m_time: Option<std::time::SystemTime>,
    ) -> Result<(), FsError> {
        self.fs.chtimes(path, a_time, m_time)
    }

    fn directory_exists(&self, path: &str) -> bool {
        if let Some(exists) = self.stats.exists(&*self.fs, path, true) {
            return exists;
        }
        self.stats.lookup(
            |c| &c.directory_exists,
            StatKind::DirectoryExists,
            path,
            || self.fs.directory_exists(path),
        )
    }

    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.stats.lookup(
            |c| &c.entries,
            StatKind::Entries,
            path,
            || self.fs.get_accessible_entries(path),
        )
    }

    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.fs.stat(path)
    }

    fn realpath(&self, path: &str) -> String {
        self.stats.lookup(
            |c| &c.realpath,
            StatKind::Realpath,
            path,
            || self.fs.realpath(path),
        )
    }
}

/// The base file system of a compiler host on the plain OS file system
/// (`new_cached_fs_compiler_host`, under its `cachedvfs`): its
/// `FileExists`, `DirectoryExists`, `Realpath` and `GetAccessibleEntries`
/// calls on this thread go through the stat cache of the parse workers of
/// this thread's load or of its own load's early pool (`worker_stats`,
/// `SharedStatCache::own`), as Go parse tasks and the loader share the
/// host's cachedvfs. The loader then makes no call that a worker made
/// already, and a worker makes none that the loader made (for example the
/// root file checks of `addRootFileTask`, which the workers' import
/// lookups ask for again). Every other call goes to `fs`.
// PORT: not in Go (see `SharedStatCache`). The workers read the same OS
// file system (`CompilerHost::is_plain_os_fs`), so a worker's answer is
// the answer of `fs`.
pub(crate) struct LoaderStatFs {
    fs: Rc<dyn Fs>,
    /// The number of this host on its thread (`LOADER_HOSTS`).
    host: u64,
}

impl LoaderStatFs {
    pub(crate) fn new(fs: Rc<dyn Fs>) -> Self {
        let host = LOADER_HOSTS.with(|hosts| {
            let host = hosts.get();
            hosts.set(host + 1);
            host
        });
        LoaderStatFs { fs, host }
    }

    /// `load()`, or the value of `path` in the workers' cache of this
    /// thread's load (else of its early pool), where `load()` is stored
    /// when the cache has none. Only a cache of the workers' own (no
    /// `tsc -b` host cache).
    fn shared<V: Clone>(
        &self,
        map: impl Fn(&StatCache) -> &StatMap<V>,
        path: &str,
        load: impl FnOnce() -> V,
    ) -> V {
        match worker_stats(self.host) {
            Some(stats) => map(&stats.own).get_or_load(path, load),
            None => load(),
        }
    }

    /// `FileExists` (or with `directory`, `DirectoryExists`) of `path`
    /// (see `SharedStatCache::exists`), else the call on `fs`.
    fn exists(&self, path: &str, directory: bool) -> bool {
        if let Some(exists) =
            worker_stats(self.host).and_then(|stats| stats.exists(&*self.fs, path, directory))
        {
            return exists;
        }
        if directory {
            self.fs.directory_exists(path)
        } else {
            self.fs.file_exists(path)
        }
    }
}

/// The stat cache of the parse workers of this thread's load, else of the
/// early pool of `host`'s load (`host` is a `LoaderStatFs` number), when
/// the cache is their own (no `tsc -b` host cache).
///
/// An early pool's cache keeps the OS answers from when its workers ran.
/// Each flow that starts an early pool makes its host next and loads with
/// that host, and the load takes the pool (`FilesParser::parse`), except
/// `tsc -b`: it starts an early pool but makes no `LoaderStatFs` (its host
/// is `new_compiler_host_over`), and its load gives the pool the build
/// host's stat cache, which this does not give. So the pool's answers are
/// those of the host's own load. An early pool goes
/// only to the first host made after it (`PrefetchPool::host`): a later
/// host does not read the pool of a host that never loaded. A flow that
/// makes no host after it starts a pool leaves the pool to the next host
/// on the thread, until a load takes the pool or a new pool replaces it.
fn worker_stats(host: u64) -> Option<OfThreads<SharedStatCache>> {
    let shared = PREFETCH.with(|p| p.borrow().clone()).or_else(|| {
        EARLY_POOL.with(|early| {
            early
                .borrow()
                .as_ref()
                .filter(|pool| pool.host == host)
                .map(|pool| pool.shared.clone())
        })
    })?;
    shared
        .stats
        .host
        .get()
        .is_none()
        .then(|| shared.stats.clone())
}

impl Fs for LoaderStatFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.fs.use_case_sensitive_file_names()
    }

    fn file_exists(&self, path: &str) -> bool {
        self.exists(path, false)
    }

    fn read_file(&self, path: &str) -> (String, bool) {
        self.fs.read_file(path)
    }

    fn write_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.write_file(path, data)
    }

    fn append_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.append_file(path, data)
    }

    fn remove(&self, path: &str) -> Result<(), FsError> {
        self.fs.remove(path)
    }

    fn chtimes(
        &self,
        path: &str,
        a_time: Option<std::time::SystemTime>,
        m_time: Option<std::time::SystemTime>,
    ) -> Result<(), FsError> {
        self.fs.chtimes(path, a_time, m_time)
    }

    fn directory_exists(&self, path: &str) -> bool {
        self.exists(path, true)
    }

    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.shared(
            |c| &c.entries,
            path,
            || self.fs.get_accessible_entries(path),
        )
    }

    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.fs.stat(path)
    }

    fn realpath(&self, path: &str) -> String {
        self.shared(|c| &c.realpath, path, || self.fs.realpath(path))
    }
}

/// The thread-safe lookup cache of a program host's file system, which a
/// thread other than the loading one can read (`HostStatFs`).
// PORT: not in Go, where each goroutine reads the host's `cachedvfs`
// (`p.Host().FS()`). The port's `tsc` host caches in `CachedFs`, which
// only the loading thread reads. These are the caches that it shares.
#[derive(Clone)]
pub(crate) enum HostStatCache {
    /// The lookups that the loader (`LoaderStatFs`) and the parse workers
    /// of a load on the plain OS file system made (`SharedStatCache`).
    /// They answer for the host: every answer is the OS answer, and the
    /// load writes no file. Empty for a load that made none that another
    /// thread can read (`empty`).
    Load(OfThreads<SharedStatCache>),
    /// The cache of the `tsc -b` host (`CompilerHost::stat_cache`).
    Build(OfThreads<BuildStatCache>),
}

impl HostStatCache {
    /// No lookups, for a load on the plain OS file system with no parse
    /// workers (as with `--singleThreaded`): its lookups are in the host's
    /// `CachedFs`, which only the loading thread reads. A `HostStatFs` on
    /// it makes each lookup that it needs, once.
    pub(crate) fn empty() -> Self {
        HostStatCache::Load(OfThreads::default())
    }

    /// Lets go of these lookups. A load's lookups go to the free thread
    /// (`drop_in_background`, which the load started), so this thread does
    /// not free them; the `tsc -b` host keeps its own.
    pub(crate) fn free(self) {
        if let HostStatCache::Load(stats) = self {
            crate::execute::build::build_task::drop_in_background(stats);
        }
    }
}

/// The lookups of a program's load (`HostStatCache::Load`), until the
/// thread that finishes the program's symlink cache takes them
/// (program/go_frontend.rs `SymlinkSeed`). A copy of the files (Go
/// `UpdateProgram`) has none: the file system can change after the load.
#[derive(Default)]
pub struct LoadStatCache(Cell<Option<HostStatCache>>);

impl LoadStatCache {
    pub(crate) fn take(&self) -> Option<HostStatCache> {
        self.0.take()
    }
}

impl Clone for LoadStatCache {
    fn clone(&self) -> Self {
        LoadStatCache::default()
    }
}

/// The OS file system of this thread with the `FileExists`,
/// `DirectoryExists`, `Realpath` and `GetAccessibleEntries` lookups of a
/// program's host (`HostStatCache`): a lookup that the host made is not
/// made again, and a new one is stored there, as Go `cachedvfs` does for
/// each goroutine (cachedvfs.go:49, :65). Every other call goes to the OS
/// file system.
pub(crate) struct HostStatFs {
    fs: Rc<dyn Fs>,
    cache: HostStatCache,
}

impl HostStatFs {
    pub(crate) fn new(cache: HostStatCache) -> Self {
        HostStatFs {
            fs: crate::frontend::bundled::wrap_fs(crate::frontend::vfs::osvfs_fs()),
            cache,
        }
    }

    /// `FileExists` (or with `directory`, `DirectoryExists`) of `path`.
    fn exists(&self, path: &str, directory: bool) -> bool {
        let load = || {
            if directory {
                self.fs.directory_exists(path)
            } else {
                self.fs.file_exists(path)
            }
        };
        match &self.cache {
            HostStatCache::Load(stats) => stats
                .exists(&*self.fs, path, directory)
                .unwrap_or_else(load),
            HostStatCache::Build(stats) if directory => stats.directory_exists(path, load),
            HostStatCache::Build(stats) => stats.file_exists(path, load),
        }
    }
}

impl Fs for HostStatFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.fs.use_case_sensitive_file_names()
    }

    fn file_exists(&self, path: &str) -> bool {
        self.exists(path, false)
    }

    fn read_file(&self, path: &str) -> (String, bool) {
        self.fs.read_file(path)
    }

    fn write_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.write_file(path, data)
    }

    fn append_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.append_file(path, data)
    }

    fn remove(&self, path: &str) -> Result<(), FsError> {
        self.fs.remove(path)
    }

    fn chtimes(
        &self,
        path: &str,
        a_time: Option<std::time::SystemTime>,
        m_time: Option<std::time::SystemTime>,
    ) -> Result<(), FsError> {
        self.fs.chtimes(path, a_time, m_time)
    }

    fn directory_exists(&self, path: &str) -> bool {
        self.exists(path, true)
    }

    fn get_accessible_entries(&self, path: &str) -> Entries {
        let load = || self.fs.get_accessible_entries(path);
        match &self.cache {
            HostStatCache::Load(stats) => stats.own.entries(path, load),
            HostStatCache::Build(stats) => stats.entries(path, load),
        }
    }

    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.fs.stat(path)
    }

    fn realpath(&self, path: &str) -> String {
        let load = || self.fs.realpath(path);
        match &self.cache {
            HostStatCache::Load(stats) => stats.own.realpath(path, load),
            HostStatCache::Build(stats) => stats.realpath(path, load),
        }
    }
}

#[cfg(test)]
mod host_stat_fs_tests {
    use super::*;

    // syscut1 round 2: the symlink cache's resolver on another thread
    // reads the lookups of the program's load and makes no call that the
    // load made (Go: the host's `cachedvfs`), and stores its own there.
    #[test]
    fn host_stat_fs_answers_from_the_load() {
        let dir = std::env::temp_dir().join(format!("goport-host-stat-fs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_string_lossy().replace('\\', "/");
        let gone = format!("{dir}/node_modules/gone");
        let stats = OfThreads::new(SharedStatCache::default());
        // The load found `gone`, which does not exist now: an answer from
        // the cache shows that no call was made.
        stats.nodes.insert_if_absent(&gone, Some((true, 0)));
        stats
            .own
            .realpath
            .insert_if_absent(&gone, format!("{dir}/real/gone"));
        let fs = HostStatFs::new(HostStatCache::Load(stats.clone()));
        assert!(fs.directory_exists(&gone));
        assert!(!fs.file_exists(&gone));
        assert_eq!(fs.realpath(&gone), format!("{dir}/real/gone"));
        // A new lookup is stored for the next one.
        let here = format!("{dir}/node_modules");
        assert!(!fs.directory_exists(&here));
        assert_eq!(stats.nodes.get(&here), Some(None));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The TS file that a relative import (`./x`, `../x.js`) of `containing`
/// most likely resolves to: the first existing file in module resolution's
/// extension order. `None` for other specifiers.
fn guess_relative_import(fs: &dyn Fs, containing: &str, specifier: &str) -> Option<String> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let base = normalize_path(&combine_paths(
        &get_directory_path(containing),
        &[specifier],
    ));
    let with = |stem: &str, extensions: &[&str]| -> Vec<String> {
        extensions
            .iter()
            .map(|e| normalize_path(&format!("{stem}{e}")))
            .collect()
    };
    let candidates = if let Some(stem) = base.strip_suffix(EXTENSION_JS) {
        with(stem, &[EXTENSION_TS, EXTENSION_TSX, EXTENSION_DTS])
    } else if let Some(stem) = base.strip_suffix(EXTENSION_MJS) {
        with(stem, &[EXTENSION_MTS, EXTENSION_DMTS])
    } else if let Some(stem) = base.strip_suffix(EXTENSION_CJS) {
        with(stem, &[EXTENSION_CTS, EXTENSION_DCTS])
    } else if [EXTENSION_TS, EXTENSION_TSX, EXTENSION_MTS, EXTENSION_CTS]
        .iter()
        .any(|e| base.ends_with(e))
    {
        vec![base]
    } else if get_base_file_name(&base).contains('.') {
        return None;
    } else {
        let index = combine_paths(&base, &["index"]);
        let mut candidates = with(&base, &[EXTENSION_TS, EXTENSION_TSX, EXTENSION_DTS]);
        candidates.extend(with(&index, &[EXTENSION_TS, EXTENSION_TSX, EXTENSION_DTS]));
        candidates
    };
    candidates.into_iter().find(|name| fs.file_exists(name))
}

/// Reads the file of `job`, when `text` is not its text, and parses it with
/// `opts` (the job's file name and path). `None` when the file cannot be read.
fn prefetch_parse(
    fs: &dyn Fs,
    job: &PrefetchJob,
    text: Option<String>,
    opts: &SourceFileParseOptions,
) -> Option<PrefetchResult> {
    // A bundled lib text is embedded, so it needs no copy. Another text is
    // leaked, as the loader's is, except the text of a freeable file
    // version (`FileText::new`).
    let bundled = crate::frontend::bundled::bundled_text(&job.opts.file_name);
    let text: FileText = match (bundled, text) {
        (Some(text), _) => text.into(),
        (None, Some(text)) => FileText::new(text, job.freeable),
        (None, None) => {
            let (text, ok) = fs.read_file(&job.opts.file_name);
            if !ok {
                return None;
            }
            FileText::new(text, job.freeable)
        }
    };
    // A parse that panics panics on the loader too.
    let parse = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _freeable = job.freeable.then(crate::ast::enter_freeable_parse);
        WorkerParse::New(parse_file(opts, text.clone(), job.script_kind))
    }));
    Some(PrefetchResult {
        text,
        parse: parse.ok(),
        load: None,
        mapped: None,
    })
}

/// A parse worker's transform of a content-mapped file: the transform
/// request that `Project::transform` sends, and the parse of the virtual text
/// that `contentmapper::parse_result` would make. As in Go, the parse runs
/// only for a result whose mappings and virtual extension pass the checks
/// before it (`contentmapper::parses_canonical_output`). The loader takes both
/// (`take_prefetched_mapped`): it reports an error and attaches the other
/// outputs, so each file gets one request, as in Go. `None` when the file
/// cannot be read (Go sends no request then either), or when the loader
/// must send the request itself (`ConcurrentTransform::transform`).
// PORT: not in Go (see `PrefetchJob::mapped`).
fn prefetch_mapped(
    fs: &dyn Fs,
    job: &PrefetchJob,
    transform: &ConcurrentTransform,
) -> Option<PrefetchResult> {
    let (content, ok) = fs.read_file(&job.opts.file_name);
    if !ok {
        return None;
    }
    let result = transform.transform(&job.opts.file_name, &content)?;
    let parse = match &result {
        Ok(result) if crate::contentmapper::parses_canonical_output(result, &content) => {
            let mut opts = job.opts.clone();
            if crate::contentmapper::is_module_virtual_extension(&result.virtual_extension) {
                opts.external_module_indicator_options.force = true;
            }
            let script_kind = get_script_kind_from_file_name(&format!(
                "{}{}",
                job.opts.file_name, result.virtual_extension
            ));
            // The virtual text is leaked, as the loader leaks it
            // (`contentmapper::parse_result`).
            let virtual_text = FileText::new(result.text.clone(), false);
            let parse = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                WorkerParse::New(parse_file(&opts, virtual_text, script_kind))
            }));
            parse.ok()
        }
        _ => None,
    };
    Some(PrefetchResult {
        text: FileText::Shared(Arc::from(content.as_str())),
        parse,
        load: None,
        mapped: Some(MappedPrefetch { result }),
    })
}

/// What the loader takes from the parse workers for the content-mapped
/// file of `opts`, whose text it read as `content`: the worker's transform
/// result, and its parse of the virtual text when that parse equals what
/// `contentmapper::parse_result` would make here now. Waits for a running
/// worker. `None`, so that the loader sends the transform itself: no worker
/// started the job (the loader takes it), the worker read other text, or it
/// sent nothing.
// PORT: not in Go (see `PrefetchJob::mapped`).
pub(crate) fn take_prefetched_mapped(
    opts: &SourceFileParseOptions,
    content: &str,
) -> Option<PrefetchedTransform> {
    let shared = PREFETCH.with(|p| p.borrow().clone())?;
    let job = shared.job(&Path::find(&opts.file_name)?)?;
    job.mapped.as_ref()?;
    let mut state = lock(&job.state);
    #[cfg(test)]
    if lock(&MAPPED_WAIT_FOR_WORKER).contains(&opts.file_name) {
        job.waited.store(true, AtomicOrdering::Relaxed);
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        while matches!(*state, PrefetchState::Queued(_)) && std::time::Instant::now() < deadline {
            // A worker sets `Running` without a wake, so this polls.
            state = job
                .done
                .wait_timeout(state, std::time::Duration::from_millis(5))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
    let mut waited: Option<std::time::Instant> = None;
    let result = loop {
        match std::mem::replace(&mut *state, PrefetchState::Claimed) {
            PrefetchState::Queued(_) | PrefetchState::Claimed => {
                shared.count(|c| c.claimed.push(opts.file_name.clone()));
                return None;
            }
            PrefetchState::Running => {
                *state = PrefetchState::Running;
                waited.get_or_insert_with(std::time::Instant::now);
                state = job.wait_done(state);
            }
            PrefetchState::Done(result) => break result,
        }
    };
    drop(state);
    if let Some(start) = waited {
        shared.count(|c| {
            c.waited += 1;
            c.wait += start.elapsed();
        });
    }
    let unusable = || shared.count(|c| c.unusable.push(opts.file_name.clone()));
    let Some(PrefetchResult {
        text,
        parse,
        mapped: Some(MappedPrefetch { result }),
        ..
    }) = result
    else {
        unusable();
        return None;
    };
    if &*text != content {
        unusable();
        return None;
    }
    let parse = parse.zip(result.as_ref().ok()).and_then(|(parse, result)| {
        let WorkerParse::New(mut parse) = parse else {
            return None;
        };
        let mut want = opts.clone();
        if crate::contentmapper::is_module_virtual_extension(&result.virtual_extension) {
            want.external_module_indicator_options.force = true;
        }
        if !parse.info.is_parse_with(&want) {
            unusable();
            return None;
        }
        shared.count(|c| c.taken += 1);
        parse.info.parse_options = want;
        Some(parse)
    });
    #[cfg(test)]
    lock(&MAPPED_TAKEN).push((opts.file_name.clone(), parse.is_some()));
    Some(PrefetchedTransform { result, parse })
}

/// True while a loader with parse workers runs on this thread.
pub(super) fn has_parse_workers() -> bool {
    PREFETCH.with(|p| p.borrow().is_some())
}

/// What the loader can take from the parse workers for the file of
/// `opts`: the worker parse, when it equals what
/// `parse_source_file(opts, text, script_kind)` would make now, or else the
/// text the worker read. Waits for a running worker parse. `text` is the
/// loader's own read of the file, which the worker's text must equal;
/// `None` takes the worker's read as the file text (the host shows the
/// plain OS file system, `CompilerHost::is_plain_os_fs`).
pub fn take_prefetched(
    opts: &SourceFileParseOptions,
    script_kind: ScriptKind,
    text: Option<&str>,
) -> Prefetched {
    let Some(shared) = PREFETCH.with(|p| p.borrow().clone()) else {
        return Prefetched::Nothing;
    };
    let Some(job) = Path::find(&opts.file_name).and_then(|name| shared.job(&name)) else {
        shared.count(|c| c.not_queued.push(opts.file_name.clone()));
        return Prefetched::Nothing;
    };
    let mut state = lock(&job.state);
    let mut waited: Option<std::time::Instant> = None;
    let result = loop {
        match std::mem::replace(&mut *state, PrefetchState::Claimed) {
            PrefetchState::Queued(_) | PrefetchState::Claimed => {
                shared.count(|c| c.claimed.push(opts.file_name.clone()));
                return Prefetched::Nothing;
            }
            PrefetchState::Running => {
                *state = PrefetchState::Running;
                waited.get_or_insert_with(std::time::Instant::now);
                state = job.wait_done(state);
            }
            PrefetchState::Done(result) => break result,
        }
    };
    drop(state);
    if let Some(start) = waited {
        shared.count(|c| {
            c.waited += 1;
            c.wait += start.elapsed();
        });
    }
    let Some(PrefetchResult {
        text: worker_text,
        parse,
        ..
    }) = result
    else {
        return Prefetched::Nothing;
    };
    let unusable = || shared.count(|c| c.unusable.push(opts.file_name.clone()));
    if text.is_some_and(|text| text != &*worker_text) {
        unusable();
        return Prefetched::Nothing;
    }
    let file = match parse.filter(|_| job.script_kind == script_kind) {
        Some(WorkerParse::New(mut parse)) if parse.info.is_parse_with(opts) => {
            parse.info.parse_options = opts.clone();
            parse.register()
        }
        Some(WorkerParse::Registered(file)) if file.parse_options == *opts => file,
        _ => {
            unusable();
            return Prefetched::Text(worker_text);
        }
    };
    shared.count(|c| c.taken += 1);
    Prefetched::Parse(file)
}

#[cfg(test)]
mod stat_cache_tests {
    use super::*;

    // statcut1 round 2 (skeptic): one stat answers `FileExists` and
    // `DirectoryExists` only where the file system answers them from that
    // stat. The bundled wrapper does not for `bundled:///`: its stat is a
    // directory, but `DirectoryExists` is false (Go embed.go:66, :85). Each
    // answer of the workers' cache must be the file system's own.
    #[test]
    fn one_stat_answers_as_the_file_system() {
        let fs = crate::frontend::bundled::wrap_fs(crate::frontend::vfs::osvfs_fs());
        let dir = std::env::temp_dir().join(format!("ts_goport_statcut_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.ts"), "").unwrap();
        let root = normalize_slashes(&dir.to_string_lossy());
        let lib = format!("{}/lib.es5.d.ts", crate::frontend::bundled::lib_path());
        let paths = [
            "bundled:///".to_string(),
            "bundled:///libs".to_string(),
            "bundled:///libs/".to_string(),
            "bundled:///nope".to_string(),
            lib,
            root.clone(),
            format!("{root}/"),
            format!("{root}/a.ts"),
            format!("{root}/b.ts"),
        ];
        let stats = SharedStatCache::default();
        for path in &paths {
            // The stat of a root file size comes first, as in a load
            // (`PrefetchShared::rank_largest`).
            let _ = stats.node(&*fs, path);
            assert_eq!(
                stats.exists(&*fs, path, false),
                Some(fs.file_exists(path)),
                "FileExists({path})"
            );
            assert_eq!(
                stats.exists(&*fs, path, true),
                Some(fs.directory_exists(path)),
                "DirectoryExists({path})"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A lookup of a path that another thread loads waits at most
    /// `STAT_MAP_WAIT`, then loads the path itself and stores nothing: the
    /// value of the path stays the loader's.
    #[test]
    fn stat_map_waiter_loads_itself() {
        use goport_cell::channel as mpsc;
        let map = &StatMap::<u32>::default();
        std::thread::scope(|scope| {
            let (started, on_start) = mpsc::channel();
            let (finish, on_finish) = mpsc::channel::<()>();
            let loader = scope.spawn(move || {
                map.get_or_load("p", || {
                    started.send(()).unwrap();
                    // Until `finish` is dropped.
                    let _ = on_finish.recv();
                    1
                })
            });
            on_start.recv().unwrap();
            let (waited, on_wait) = mpsc::channel();
            scope.spawn(move || waited.send(map.get_or_load("p", || 2)));
            // A waiter that waited for the loader would get 1, after
            // `finish`.
            let wait = on_wait.recv_timeout(std::time::Duration::from_secs(10));
            let stored = map.get("p");
            drop(finish);
            assert_eq!(wait, Ok(2));
            assert_eq!(stored, None);
            assert_eq!(loader.join().unwrap(), 1);
        });
        assert_eq!(map.get("p"), Some(1));
    }

    /// A load that never finishes (it panics) leaves its slot `Loading`.
    /// Each lookup of the path then loads it itself, and an insert stores
    /// its value there.
    #[test]
    fn stat_map_load_that_never_finishes() {
        let map = Arc::new(StatMap::<u32>::default());
        let load = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            map.get_or_load("p", || panic!("the load fails"))
        }));
        assert!(load.is_err());
        assert_eq!(map.get("p"), None);
        // On another thread, so that a lookup that waits for the slot
        // fails the test and does not stop it.
        let (looked, on_look) = goport_cell::channel::channel();
        std::thread::spawn({
            let map = map.clone();
            move || looked.send((map.get_or_load("p", || 1), map.get_or_load("p", || 2)))
        });
        let looks = on_look.recv_timeout(std::time::Duration::from_secs(10));
        assert_eq!(looks, Ok((1, 2)));
        assert_eq!(map.insert_if_absent("p", 3), 3);
        assert_eq!(map.get_or_load("p", || 4), 3);
    }

    /// A clear drops the values and the slots of the loads that run, as Go
    /// `ClearCache`. The value of a load that runs over the clear is then
    /// stored, as Go's `Store` after `ClearCache`.
    #[test]
    fn stat_map_insert_after_clear() {
        use goport_cell::channel as mpsc;
        let map = &StatMap::<u32>::default();
        assert_eq!(map.get_or_load("p", || 1), 1);
        map.clear();
        assert_eq!(map.get("p"), None);
        assert_eq!(map.insert_if_absent("p", 2), 2);
        assert_eq!(map.get_or_load("p", || 3), 2);
        std::thread::scope(|scope| {
            let (started, on_start) = mpsc::channel();
            let (finish, on_finish) = mpsc::channel::<()>();
            let loader = scope.spawn(move || {
                map.get_or_load("q", || {
                    started.send(()).unwrap();
                    let _ = on_finish.recv();
                    4
                })
            });
            on_start.recv().unwrap();
            map.clear();
            drop(finish);
            assert_eq!(loader.join().unwrap(), 4);
        });
        assert_eq!(map.get("q"), Some(4));
        assert_eq!(map.get_or_load("q", || 5), 4);
    }

    /// An early pool's stat cache goes only to the first `LoaderStatFs`
    /// made on its thread after the pool started (`worker_stats`).
    #[test]
    fn early_pool_stats_go_to_the_next_host() {
        let new_host = || LoaderStatFs::new(crate::frontend::vfs::osvfs_fs()).host;
        let before = new_host();
        let pool = PrefetchPool::new(PrefetchConfig {
            current_directory: "/".to_string(),
            use_case_sensitive_file_names: true,
            default_library_path: String::new(),
        }, false);
        let stats = pool.shared.stats.clone();
        if let Some(old) = EARLY_POOL.with(|early| early.borrow_mut().replace(pool)) {
            old.discard();
        }
        let first = new_host();
        let later = new_host();
        let reads = |host| worker_stats(host).is_some_and(|got| OfThreads::ptr_eq(&got, &stats));
        let read = [reads(before), reads(first), reads(later)];
        if let Some(pool) = EARLY_POOL.with(|early| early.borrow_mut().take()) {
            pool.discard();
        }
        assert_eq!(read, [false, true, false], "before, first, later");
    }
}
