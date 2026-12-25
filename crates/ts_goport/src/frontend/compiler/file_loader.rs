//! Go: compiler/fileloader.go (the file loader that finds, parses and
//! resolves every program file).
//!
//! PORT: Go `opts.Tracing` is the process tracing session
//! (`crate::tracing::get`).

use crate::contentmapper::{
    ConcurrentTransform, DiagnosticDirectiveError, DiagnosticDirectiveErrorKind, FileMatcher,
    InitializeError, InitializeErrorKind, InvalidVirtualExtensionError, Mapper, ProjectError,
    ProjectErrorKind, SupplementalFileCollisionError, TransformError, TransformErrorKind,
};
use crate::frontend::prelude::*;
use crate::gostd::context::Context;
use crate::gostd::{GoError, errors};
use crate::spanmap::{MappingError, MappingErrorKind};
use crate::switch::{OfThreads, THREADS};
use std::borrow::Cow;
use std::cell::Cell;
use std::sync::{Arc, Mutex};

// Go: fileloader.go:37 maxContentMapperFailures (tsgo#4712)
// maxContentMapperFailures is the number of transform failures a single content mapper may accumulate
// before it is disabled for the rest of the program.
const MAX_CONTENT_MAPPER_FAILURES: i32 = 5;

// Go: fileloader.go:29 libResolution
pub struct LibResolution {
    pub library_name: String,
    pub resolution: Arc<ResolvedModule>,
    pub trace: Vec<DiagAndArgs>,
}

// Go: fileloader.go:39 LibFile
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LibFile {
    pub name: String,
    pub path: String,
    /// ts#64159 (Go N' `LibFile.pathKey`): the path of `path`.
    pub path_key: Path,
    pub replaced: bool,
}

// Go: fileloader.go:46 sourceFileFromReferenceDiagnostic
pub struct SourceFileFromReferenceDiagnostic {
    pub message: &'static Message,
    pub args: Vec<String>,
}

// Go: fileloader.go:51 fileLoader
// PORT: the Go loader is shared by the parse work group. The port is single
// threaded (contract 10), so the atomics and sync maps are `Cell` and
// `RefCell`, and `factoryMu` is not needed. `resolver` is `None` only until
// `process_all_program_files` sets it, as in Go.
// Go: fileloader.go:51 fileLoader (ts#64519: `opts ProgramConfig`, `host`,
// `tracing`). PORT: `tracing` is the process session.
pub struct FileLoader {
    /// The context of the load (Go passes it as a parameter, ts#64085).
    pub ctx: Context,
    pub opts: ProgramConfig,
    pub host: Rc<dyn CompilerHost>,
    /// The program has a `create_module_resolver` factory.
    // PORT: not in Go, which only calls the factory. Parse workers resolve
    // ahead only for the default resolver (PERF, `process_all_program_files`).
    pub custom_module_resolver: bool,
    pub resolver: Option<Rc<dyn Resolver>>,
    pub default_library_path: String,
    pub compare_paths_options: ComparePathsOptions,
    pub supported_extensions: Vec<Vec<String>>,
    pub supported_extensions_with_json_if_resolve_json_module: Vec<Vec<String>>,
    /// ts#65047: which files the content mappers take. `None`: there are no content mappers.
    pub content_mapper_file_matcher: Option<Arc<FileMatcher>>,

    pub root_tasks: Vec<SubTask>,
    /// The diagnostics of the root files that failed (`TaskKind::FailedLookup`).
    pub root_diagnostics: Vec<Rc<ProcessingDiagnostic>>,
    /// The root files from this index on got no stat (`missing_listed_root`).
    first_listed_root: usize,

    pub total_file_count: Cell<i32>,
    pub lib_file_count: Cell<i32>,

    /// Makes the synthetic imports, in a memory of its own.
    pub factory: NodeFactory,

    pub project_reference_file_mapper: Rc<RefCell<ProjectReferenceFileMapper>>,

    pub path_for_lib_file_cache: RefCell<FxHashMap<String, Arc<LibFile>>>,
    pub path_for_lib_file_resolutions: RefCell<FxHashMap<Path, Rc<LibResolution>>>,

    /// The resolution cache that `resolver` shares with the parse workers
    /// (`SharedResolutionCache`), when the program shares one.
    pub shared_resolution: Option<OfThreads<SharedResolutionCache>>,
    /// The lookup logs of the worker answers that the load took
    /// (`FileLoad`), by the address of each log: each is noted once
    /// (`note_worker_logs`). The shared cache holds every such log during the
    /// load, so no address is used twice.
    // PORT: not in Go.
    pub noted_worker_logs: RefCell<FxHashSet<usize>>,

    // contentMapperMu guards the content-mapper bookkeeping below, which is written concurrently as
    // content-mapped files are parsed across worker goroutines.
    // tsgo#4712. PORT: the loader is single threaded (see above), so there
    // is no mutex. Go keys the maps by `*contentmapper.Mapper`; the key here
    // is `Rc::as_ptr` of the mapper, which the program config keeps alive.
    pub content_mapper_failures: RefCell<FxHashMap<*const Mapper, i32>>,
    pub content_mapper_init_failed: RefCell<FxHashSet<*const Mapper>>,
    pub content_mapper_diagnostics: RefCell<Vec<Diagnostic>>,
    /// What the parse workers send the transforms of each mapper's files
    /// with, from the loader's first transform of a file of the mapper on
    /// (`note_content_mapper_transform`). Keyed as the maps above: two
    /// mappers of one package and version have their own options, and so
    /// their own project.
    // PORT: not in Go, where the parse goroutines transform.
    pub concurrent_transforms: RefCell<FxHashMap<*const Mapper, Arc<ConcurrentTransform>>>,
    /// Set when `concurrent_transforms` gets a mapper, so that the files
    /// parser queues the worker jobs of the files of that mapper that wait
    /// in its queue (`FilesParser::queue_mapped_prefetch`).
    // PORT: not in Go (see `concurrent_transforms`).
    pub mapped_prefetch_ready: Cell<bool>,
    // ts#64299. PORT: Go `moduleResolutionErrorOnce` plus the error is an
    // `Option` that keeps the first error.
    pub module_resolution_error: RefCell<Option<GoError>>,
}

// Go: fileloader.go:85 redirectsFile
#[derive(Clone, Debug, Default)]
pub struct RedirectsFile {
    // Index of file at which this redirect file needs to be iterated
    pub index: i32,
    pub file_name: String,
    pub path: Path,
    pub target: Path,
}

// Go: fileloader.go:93 DuplicateSourceFile
// PORT: Go keeps `Hash xxh3.Uint128` for the language server parse cache.
// Here `hash` is the hash that a parse cache set on the file
// (`SourceFile::hash`), and `text` is kept so the language server can
// hash it when none was set (`source_hash`), as Go `fh.Hash()`.
#[derive(Clone, Debug)]
pub struct DuplicateSourceFile {
    pub parse_options: SourceFileParseOptions,
    // ContentMapperParseOptions are the acquire-time options for a content-mapped parse-cache entry.
    // tsgo#4712
    pub content_mapper_parse_options: SourceFileParseOptions,
    pub text: FileText,
    pub hash: Option<u128>,
    pub script_kind: ScriptKind,
    // ContentMapper is the identity of the content mapper that produced this file,
    // or "" if the file is not content-mapped.
    // tsgo#4712
    pub content_mapper: String,
    // IsContentMapperFailureStub reports whether the file is an empty placeholder
    // from a failed transform.
    // tsgo#4712
    pub is_content_mapper_failure_stub: bool,
}

impl DuplicateSourceFile {
    /// Go `file.Hash`: `hash`, else the xxh3-128 of the text (see
    /// `SourceFile::source_hash`).
    #[must_use]
    pub fn source_hash(&self) -> u128 {
        self.hash
            .unwrap_or_else(|| xxhash_rust::xxh3::xxh3_128(self.text.as_bytes()))
    }
}

// Go: fileloader.go:109 (*redirectsFile).FileName, fileloader.go:113 (*redirectsFile).PathKey
impl HasFileName for RedirectsFile {
    fn file_name(&self) -> &str {
        &self.file_name
    }
    fn path(&self) -> &Path {
        &self.path
    }
}

/// The program files that each program file imports, by their positions in
/// `ProcessedFiles::files`. Not in Go: the queue of a store asks for it
/// (`fast_check`).
#[derive(Default)]
pub struct ImportGraph {
    /// The end of the part of each file in `imports`.
    pub(super) ends: Vec<u32>,
    pub(super) imports: Vec<u32>,
}

impl ImportGraph {
    pub fn of(&self, file: usize) -> &[u32] {
        let Some(&end) = self.ends.get(file) else {
            return &[];
        };
        let start = if file == 0 { 0 } else { self.ends[file - 1] };
        &self.imports[start as usize..end as usize]
    }
}

/// The memory of the synthetic imports of a program.
// PORT: not in Go, whose garbage collector owns them.
#[derive(Clone)]
pub struct SyntheticImportMemory {
    loaded: Arc<Mutex<NodeMemory>>,
    /// That of each file that `NewProgram::reuse_program` replaced. A later
    /// program with a newer version of the file does not keep it.
    replaced: FxHashMap<Path, Arc<Mutex<NodeMemory>>>,
}

impl SyntheticImportMemory {
    /// The memory of the synthetic imports that the loader made.
    pub(super) fn of(factory: &NodeFactory) -> Self {
        Self {
            loaded: Self::take(factory),
            replaced: FxHashMap::default(),
        }
    }

    /// `factory` made the synthetic imports of a new version of the file `path`.
    pub(super) fn replace(&mut self, path: &Path, factory: &NodeFactory) {
        self.replaced.insert(path.clone(), Self::take(factory));
    }

    fn take(factory: &NodeFactory) -> Arc<Mutex<NodeMemory>> {
        let memory = factory.memory().map(NodeMemory::take);
        Arc::new(Mutex::new(memory.unwrap_or_default()))
    }
}

// Go: fileloader.go:117 processedFiles
// PORT: Go nil maps that stay nil until first use are `Option`. Go
// `*includeProcessor` is owned by value. Go `UpdateProgram` copies this
// struct and so shares its maps with the old program; the shared pointers
// do the same. `files` and `files_by_path` are copied before the write of a
// changed file (`Arc::make_mut`, Go `slices.Clone` and `maps.Clone`). The
// checker threads read the maps that are behind `Arc`.
#[derive(Clone)]
pub struct ProcessedFiles {
    /// The loader's resolver, only for the package.json lookups of the parse
    /// workers (`NewProgram::package_json_cache_entries`). A program makes its
    /// resolvers from its `resolution_data`.
    // PORT: not in Go since ts#64519.
    pub resolver: Option<Rc<dyn Resolver>>,
    /// The source files outside the root directory, in the order of `files`
    /// (`is_outside_root`).
    pub(super) outside_root: Vec<Path>,
    pub files: Arc<Vec<Arc<SourceFile>>>,
    // duplicateSourceFiles tracks parsed files loaded during program construction
    // that were later dropped from the final program, such as losing filename
    // casing variants for the same path or files hidden behind package redirect
    // deduplication. Their parse-cache acquires still need to be balanced when
    // the program is disposed.
    pub duplicate_source_files: Vec<DuplicateSourceFile>,
    pub files_by_path: Arc<FxHashMap<Path, Arc<SourceFile>>>,
    pub project_reference_file_mapper: Option<Rc<RefCell<ProjectReferenceFileMapper>>>,
    pub missing_files: Vec<String>,
    pub resolved_modules: Arc<FxHashMap<Path, ModeAwareCache<Arc<ResolvedModule>>>>,
    /// The values of `resolved_modules` that have a symlink or a diagnostic.
    // PERF: Go walks the whole map for each of these two (VS Code: 3 ms each).
    pub noted_resolutions: Arc<Vec<Arc<ResolvedModule>>>,
    pub type_resolutions_in_file:
        Rc<FxHashMap<Path, ModeAwareCache<Rc<ResolvedTypeReferenceDirective>>>>,
    pub source_file_meta_datas: Arc<FxHashMap<Path, SourceFileMetaData>>,
    pub jsx_runtime_import_specifiers: Option<Arc<FxHashMap<Path, JsxRuntimeImportSpecifier>>>,
    pub import_helpers_import_specifiers: Option<Arc<FxHashMap<Path, Node>>>,
    /// Keeps the nodes of the two maps above alive. Whoever shares the maps shares it too.
    pub synthetic_imports: SyntheticImportMemory,
    pub lib_files: Arc<FxHashMap<Path, Arc<LibFile>>>,
    /// Empty without fast mode.
    pub import_graph: Arc<ImportGraph>,
    // List of present unsupported extensions
    pub source_files_found_searching_node_modules: Arc<FxHashSet<Path>>,
    pub include_processor: IncludeProcessor,
    // if file was included using source file and its output is actually part of program
    // this contains mapping from output to source file
    pub output_file_to_project_reference_source: Option<Arc<FxHashMap<Path, String>>>,
    // Key is a file path. Value is the list of files that redirect to it (same package, different install location)
    pub redirect_targets_map: Option<Arc<FxHashMap<Path, Vec<String>>>>,
    // filesByPath for redirect files
    pub redirect_files_by_path: Option<Rc<FxHashMap<Path, RedirectsFile>>>,
    // Program-level diagnostics reported when a content mapper fails fatally (reported once per mapper).
    // tsgo#4712
    pub content_mapper_diagnostics: Vec<Diagnostic>,
    // Go `moduleResolutionError` (ts#64299) is a `Program` field since
    // ts#64519 (`NewProgram::module_resolution_error`).
    pub finished_processing: bool,
    /// The lookups of the load on the plain OS file system, for the thread
    /// that finishes the symlink cache (`LoadStatCache`).
    // PORT: not in Go (see `HostStatCache`).
    pub load_stats: super::files_parser::LoadStatCache,
}

// Go: fileloader.go:162 jsxRuntimeImportSpecifier
#[derive(Clone, Debug)]
pub struct JsxRuntimeImportSpecifier {
    pub module_reference: String,
    pub specifier: Node,
}

// Go: fileloader.go:167 processAllProgramFiles (ts#64085)
// PORT: when `ctx` is done, Go returns its error as the module resolution
// error; here it is `Err`.
pub fn process_all_program_files(
    ctx: &Context,
    opts: ProgramConfig,
    hosts: ProgramHosts,
    factories: ProgramFactories,
    single_threaded: bool,
) -> Result<(ProcessedFiles, Rc<ResolutionData>, Option<GoError>), GoError> {
    let ProgramHosts { host } = hosts;
    let compiler_options = opts.config.compiler_options().clone();
    // PERF (buildprog1): the root names are read from the config, as Go
    // reads `opts.Config.FileNames()`, not from a copy of the list.
    let config = Rc::clone(&opts.config);
    let root_files: &[String] = config.file_names();
    let supported_extensions =
        get_supported_extensions(&compiler_options, &opts.config.content_mapper_extensions());
    let supported_extensions_with_json_if_resolve_json_module =
        get_supported_extensions_with_json_if_resolve_json_module(
            Some(&compiler_options),
            supported_extensions.clone(),
        );
    let mut max_node_module_js_depth = 0;
    if let Some(p) = opts.config.compiler_options().max_node_module_js_depth {
        // PORT: Go `int` (64-bit). The loader depth is `i32`; the file depth
        // is small and not negative, so a saturated limit compares the same.
        max_node_module_js_depth =
            i32::try_from(p).unwrap_or(if p < 0 { i32::MIN } else { i32::MAX });
    }
    let current_directory = host.get_current_directory();
    let mut loader = FileLoader {
        ctx: ctx.clone(),
        default_library_path: get_normalized_absolute_path(
            &host.default_library_path(),
            &current_directory,
        ),
        compare_paths_options: ComparePathsOptions {
            use_case_sensitive_file_names: host.fs().use_case_sensitive_file_names(),
            current_directory: current_directory.clone(),
        },
        root_tasks: Vec::with_capacity(
            root_files.len() + compiler_options.lib.as_ref().map_or(0, Vec::len),
        ),
        root_diagnostics: Vec::new(),
        first_listed_root: root_files.len(),
        supported_extensions,
        supported_extensions_with_json_if_resolve_json_module,
        content_mapper_file_matcher: (!opts.config.content_mappers().is_empty())
            .then(|| opts.config.content_mapper_file_matcher().clone()),
        resolver: None,
        total_file_count: Cell::new(0),
        lib_file_count: Cell::new(0),
        // PORT: Go uses the zero `ast.NodeFactory`, which makes synthetic nodes.
        factory: NodeFactory::with_memory(NodeMemory::default()),
        project_reference_file_mapper: Rc::new(RefCell::new(ProjectReferenceFileMapper::new(
            &opts,
            host.clone(),
        ))),
        path_for_lib_file_cache: RefCell::new(FxHashMap::default()),
        path_for_lib_file_resolutions: RefCell::new(FxHashMap::default()),
        shared_resolution: None,
        noted_worker_logs: RefCell::new(FxHashSet::default()),
        content_mapper_failures: RefCell::new(FxHashMap::default()),
        content_mapper_init_failed: RefCell::new(FxHashSet::default()),
        content_mapper_diagnostics: RefCell::new(Vec::new()),
        concurrent_transforms: RefCell::new(FxHashMap::default()),
        mapped_prefetch_ready: Cell::new(false),
        module_resolution_error: RefCell::new(None),
        custom_module_resolver: factories.create_module_resolver.is_some(),
        opts,
        host,
    };
    loader.add_project_reference_tasks(single_threaded);
    if let Some(err) = ctx.err() {
        return Err(err);
    }
    let resolver_host: Rc<dyn ResolutionHost> = loader
        .project_reference_file_mapper
        .borrow()
        .host
        .clone()
        .expect("projectReferenceFileMapper.host is set until processing ends");
    let mut resolve_ahead = None;
    let mut roots_are_listed = false;
    let resolver_options = ResolverOptions {
        host: Some(resolver_host),
        compiler_options: Some(compiler_options.clone()),
        typings_location: loader.opts.typings_location.clone(),
        project_name: loader.opts.project_name.clone(),
        extra_extensions: loader.opts.config.content_mapper_extensions(),
        content_mapper_file_matcher: loader.content_mapper_file_matcher.clone(),
        package_json_cache: None,
    };
    if let Some(create_module_resolver) = factories.create_module_resolver {
        loader.resolver = Some(create_module_resolver(resolver_options));
    } else {
        let mut resolver = new_resolver(resolver_options);
        // PERF: Go resolves in all parse tasks with one shared cache. Here the
        // parse workers resolve ahead of the loader, and the loader reads their
        // answers. Only when every resolver sees the same files: the plain OS
        // file system (for `tsc -b`, the workers read the host's cache,
        // `BuildStatCache`), no project reference faking host (only a
        // program that uses the sources of its references has one, when it has
        // references: `resolution_host`) and no
        // traced resolution (Go then skips the cache too). A worker resolves
        // the files of a project reference with its redirect, from the
        // source file, as the loader does (Go `getRedirectForResolution`,
        // `WorkerResolveConfig::redirects`); the redirect is part of the
        // cache key, and the loader takes a file's answers only when the
        // worker used its redirect and containing file (`FileLoad::redirect`).
        // Only for the default resolver: a parse worker cannot run a
        // `create_module_resolver` one.
        // PORT: with `skip_module_resolution` the loader resolves nothing
        // (ts#64024), so the workers do not either.
        if !single_threaded
            && super::files_parser::parse_workers_enabled()
            && workers_resolve_imports(&compiler_options)
            && !loader.opts.skip_module_resolution
            && loader.host.is_plain_os_fs()
            && compiler_options.trace_resolution != Tristate::True
            && (!loader.opts.can_use_project_reference_source()
                || loader.project_reference_file_mapper.borrow().is_empty())
        {
            // PERF (parload2): the cache of the early workers, which
            // resolved the root files with this config already.
            let loads = loader.host.shared_loads();
            let early = match loads {
                Some(_) => None,
                None => super::files_parser::early_shared_resolution(&loader),
            };
            // A redirect of a project reference comes after Go's stat.
            roots_are_listed = early.is_some()
                && loader
                    .opts
                    .config
                    .resolved_project_reference_paths()
                    .is_empty();
            let shared = early.unwrap_or_else(|| match loads {
                Some(loads) => {
                    OfThreads::new(loads.resolutions(&loader.opts.config, &current_directory))
                }
                None => OfThreads::default(),
            });
            resolver
                .package_json_info_cache
                .share(shared.package_jsons.clone());
            resolver.caches.shared = Some(SharedResolutionLink {
                cache: shared.clone(),
                publish: false,
                by_root: loader.host.stat_cache().is_none(),
            });
            loader.shared_resolution = Some(shared);
        } else if let Some(loads) = loader.host.shared_loads()
            && loader.project_reference_file_mapper.borrow().is_empty()
            && compiler_options.trace_resolution != Tristate::True
        {
            // No workers: this thread resolves for the other programs too.
            let shared = loads.resolutions(&loader.opts.config, &current_directory);
            let shared = OfThreads::new(shared);
            resolver
                .package_json_info_cache
                .share(shared.package_jsons.clone());
            resolver.caches.shared = Some(SharedResolutionLink {
                cache: shared,
                publish: true,
                by_root: true,
            });
        } else if !cfg!(target_family = "wasm")
            && !single_threaded
            && super::resolve_ahead::mode() != super::resolve_ahead::Mode::Off
            && workers_resolve_imports(&compiler_options)
            && !loader.opts.skip_module_resolution
            && compiler_options.trace_resolution != Tristate::True
            && loader
                .opts
                .config
                .resolved_project_reference_paths()
                .is_empty()
            && let Some(host) = loader.host.resolve_ahead()
        {
            // PERF: a language server load after the first: workers resolve
            // the keys of the previous load ahead of the loader
            // (resolve_ahead.rs). Same conditions as above, but the host's
            // file system is not the plain OS one: the host checks each
            // answer before the loader takes it. No project references, so
            // no key has a redirect and the resolver host fakes no file.
            resolve_ahead = Some(super::resolve_ahead::ResolveAhead::start(host, &resolver));
        }
        loader.resolver = Some(Rc::new(resolver));
    }
    let _trace = crate::tracing::get().map(|tr| {
        tr.push(
            crate::tracing::Phase::Program,
            "processRootFiles",
            vec![("count", root_files.len().into())],
            false,
        )
    });
    // PERF: an early pool starts right after the config parse. So the glob
    // listed its files just now, and a file that can be read needs no stat.
    // The others get it later (`missing_listed_root`). VS Code has 7,000
    // files: 10 ms.
    if roots_are_listed {
        loader.first_listed_root -= config.globbed_file_names().len();
    }
    for (index, root_file) in root_files.iter().enumerate() {
        if loader.is_cancelled() {
            break;
        }
        // ts#64159 (Go N' fileloader.go:210): the diagnostics name a root
        // file as the command line gave it.
        let reference_text = config.root_file_name_for_diagnostic(index);
        loader.add_root_file_task(
            root_file,
            reference_text,
            index >= loader.first_listed_root,
            None,
            new_file_include_reason(
                FileIncludeKind::ROOT_FILE,
                FileIncludeData::Index(index as i32),
            ),
        );
    }
    if !root_files.is_empty() && compiler_options.no_lib.is_false_or_unknown() {
        if let Some(libs) = &compiler_options.lib {
            for (index, lib) in libs.iter().enumerate() {
                let (name, ok) = get_lib_file_name(lib);
                if ok {
                    let lib_file = loader.path_for_lib_file(&name);
                    loader.add_root_task(
                        &lib_file.path,
                        Some(lib_file.clone()),
                        new_file_include_reason(
                            FileIncludeKind::LIB_FILE,
                            FileIncludeData::Index(index as i32),
                        ),
                    );
                }
                // !!! error on unknown name
            }
        } else {
            let name = get_default_lib_file_name(&compiler_options);
            let lib_file = loader.path_for_lib_file(&name);
            loader.add_root_task(
                &lib_file.path,
                Some(lib_file.clone()),
                new_file_include_reason(FileIncludeKind::LIB_FILE, FileIncludeData::None),
            );
        }
    }

    if !root_files.is_empty() && !loader.opts.skip_module_resolution {
        loader.add_automatic_type_directive_tasks();
    }

    let root_tasks = std::mem::take(&mut loader.root_tasks);
    let mut files_parser = FilesParser::new(max_node_module_js_depth, single_threaded);
    files_parser.parse(&loader, root_tasks);
    if let Some(resolve_ahead) = resolve_ahead
        && let Some(resolver) = loader
            .resolver
            .as_ref()
            .and_then(|resolver| resolver.as_default_resolver())
    {
        resolve_ahead.finish(resolver);
    }
    // The parse workers have ended. The `tsc -b` host's cache keeps the
    // lookups of the worker answers that the loader took, as Go's cache
    // keeps the lookups of its parse tasks, and drops the other worker
    // lookups (`BuildStatCache`). Only the default resolver takes worker
    // answers.
    if let Some(stats) = loader.host.stat_cache() {
        let taken = loader
            .resolver
            .as_ref()
            .and_then(|resolver| resolver.as_default_resolver())
            .map(|resolver| resolver.take_worker_lookups())
            .unwrap_or_default();
        stats.end_load(&taken);
    }

    // The parse workers have ended: the program resolver's package.json
    // cache keeps what only they read.
    if let Some(resolver) = loader
        .resolver
        .as_ref()
        .and_then(|resolver| resolver.as_default_resolver())
        && loader.host.shared_loads().is_none()
    {
        resolver.package_json_info_cache.end_load();
    }

    // PORT: Go ts#64519 keeps the loader and the host in a
    // `projectReferenceFileMapperBuilder`, and the program gets only its
    // mapper. Here the mapper holds them while loading, and loses them now.
    {
        let mut mapper = loader.project_reference_file_mapper.borrow_mut();
        mapper.loader = None;
        mapper.host = None;
    }
    if let Some(err) = ctx.err() {
        return Err(err);
    }

    let processed_files = files_parser.get_processed_files(&loader);
    let resolution_data = loader.resolver().get_resolution_data();
    let module_resolution_error = loader.module_resolution_error.borrow().clone();
    // PERF: in a one-program process the loader state (every parse task)
    // lives until the process ends anyway; freeing it is serial work before
    // the bind. Go leaves it to the garbage collector.
    if keeps_loader_state() {
        std::mem::forget((loader, files_parser));
    }
    Ok((processed_files, resolution_data, module_resolution_error))
}

/// `process_all_program_files` of the flat options, for the tests.
#[cfg(test)]
fn process_all_program_files_of(opts: ProgramOptions, single_threaded: bool) -> ProcessedFiles {
    let (config, hosts, factories) = opts.split();
    let ctx = crate::gostd::context::background();
    process_all_program_files(&ctx, config, hosts, factories, single_threaded)
        .expect("nothing cancels the load")
        .0
}

thread_local! {
    /// Set while `with_loader_state_forgotten` runs.
    static FORGET_LOADER_STATE: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread loads the program of a one-program process.
pub(super) fn keeps_loader_state() -> bool {
    FORGET_LOADER_STATE.with(Cell::get)
}

/// Runs `f`, in which `process_all_program_files` does not free the loader
/// state (see there). Only for the program of a one-program process, which
/// is never freed.
pub fn with_loader_state_forgotten<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            FORGET_LOADER_STATE.with(|forget| forget.set(self.0));
        }
    }
    let _restore = Restore(FORGET_LOADER_STATE.with(|forget| forget.replace(true)));
    f()
}

// Go: fileloader.go:483 contentMapperTransformDiagnostic (tsgo#4712)
// PORT: Go `*ast.SourceFile` is the file's SourceFile node. Go
// `errors.AsType` on a found `*TransformError` searches that error and the
// errors it wraps (`TransformError::to_go_error`).
// `THREADS`: no mapper runs on wasm, so only the errors of a project that
// did not open come there.
fn content_mapper_transform_diagnostic(file: Node, label: &str, err: &GoError) -> Diagnostic {
    if THREADS && let Some(collision) = errors::as_type::<SupplementalFileCollisionError>(err) {
        return content_mapper_transform_diagnostic_chain(
            file,
            label,
            diag::Content_mapper_supplemental_output_file_0_conflicts_with_an_existing_file,
            args![collision.file_name],
        );
    }
    if let Some(transform_error) = errors::as_type::<TransformError>(err) {
        let transform_err = transform_error.to_go_error();
        match transform_error.kind {
            TransformErrorKind::PROJECT => {
                return content_mapper_transform_diagnostic_chain(
                    file,
                    label,
                    content_mapper_project_error_diagnostic(&transform_err),
                    args![],
                );
            }
            _ if !THREADS => {}
            TransformErrorKind::INITIALIZE => {
                if let Some(initialize_error) = errors::as_type::<InitializeError>(&transform_err) {
                    match initialize_error.kind {
                        InitializeErrorKind::POSITION_ENCODING => {
                            return content_mapper_transform_diagnostic_chain(
                                file,
                                label,
                                diag::The_content_mapper_selected_unsupported_position_encoding_0,
                                args![initialize_error.position_encoding.0],
                            );
                        }
                        InitializeErrorKind::EMPTY_DIAGNOSTIC_SOURCE => {
                            return content_mapper_transform_diagnostic_chain(
                                file,
                                label,
                                diag::The_content_mapper_diagnostic_source_must_not_be_empty,
                                args![],
                            );
                        }
                        InitializeErrorKind::RESERVED_DIAGNOSTIC_SOURCE => {
                            return content_mapper_transform_diagnostic_chain(
                                file,
                                label,
                                diag::The_content_mapper_diagnostic_source_0_is_reserved_by_TypeScript,
                                args![initialize_error.diagnostic_source],
                            );
                        }
                        _ => {}
                    }
                }
                return content_mapper_transform_diagnostic_chain(
                    file,
                    label,
                    diag::The_content_mapper_process_could_not_be_started_or_initialized,
                    args![],
                );
            }
            TransformErrorKind::REQUEST => {
                return content_mapper_transform_diagnostic_chain(
                    file,
                    label,
                    diag::The_content_mapper_process_failed_while_handling_the_transform_request,
                    args![],
                );
            }
            TransformErrorKind::RESPONSE => {
                if let Some(extension_error) =
                    errors::as_type::<InvalidVirtualExtensionError>(&transform_err)
                {
                    return content_mapper_transform_diagnostic_chain(
                        file,
                        label,
                        diag::The_content_mapper_returned_an_output_with_unsupported_virtual_extension_0,
                        args![extension_error.extension],
                    );
                }
                if let Some(directive_error) =
                    errors::as_type::<DiagnosticDirectiveError>(&transform_err)
                {
                    let detail = match directive_error.kind {
                        DiagnosticDirectiveErrorKind::INVALID_RANGE => Some(new_compiler_diagnostic(
                            diag::Diagnostic_directive_0_returned_by_the_content_mapper_has_an_invalid_range,
                            args![directive_error.index],
                        )),
                        DiagnosticDirectiveErrorKind::INVALID_POLICY => Some(new_compiler_diagnostic(
                            diag::The_content_mapper_returned_a_diagnostic_directive_with_invalid_policy_0,
                            args![directive_error.policy.0],
                        )),
                        DiagnosticDirectiveErrorKind::EXPECT_MISSING_UNUSED_DIAGNOSTIC => {
                            Some(new_compiler_diagnostic(
                                diag::Diagnostic_directive_0_returned_by_the_content_mapper_must_specify_unusedExpectDirectiveIndex_when_there_is_not_exactly_one_unusedExpectDirectiveDiagnostics_entry,
                                args![directive_error.index],
                            ))
                        }
                        DiagnosticDirectiveErrorKind::INVALID_UNUSED_DIAGNOSTIC_INDEX => {
                            Some(new_compiler_diagnostic(
                                diag::Diagnostic_directive_0_returned_by_the_content_mapper_has_an_invalid_unusedExpectDirectiveIndex,
                                args![directive_error.index],
                            ))
                        }
                        DiagnosticDirectiveErrorKind::OVERLAP => Some(new_compiler_diagnostic(
                            diag::The_content_mapper_returned_diagnostic_directives_with_overlapping_virtual_ranges,
                            args![],
                        )),
                        _ => None,
                    };
                    if let Some(mut detail) = detail {
                        if directive_error.supplemental_index >= 0 {
                            detail = new_diagnostic_chain(
                                Some(detail),
                                diag::The_invalid_diagnostic_directive_is_in_supplemental_output_0_returned_by_the_content_mapper,
                                args![directive_error.supplemental_index],
                            );
                        }
                        return content_mapper_transform_diagnostic_with_detail(
                            file, label, detail,
                        );
                    }
                }
                return content_mapper_transform_diagnostic_chain(
                    file,
                    label,
                    diag::The_content_mapper_returned_an_invalid_transform_response,
                    args![],
                );
            }
            TransformErrorKind::MAPPINGS => {
                return new_diagnostic(
                    file,
                    TextRange::new(0, 0),
                    diag::The_content_mapper_0_did_not_provide_the_required_position_mappings,
                    args![label],
                );
            }
            _ => {}
        }
    }
    new_diagnostic(
        file,
        TextRange::new(0, 0),
        diag::The_content_mapper_0_failed_to_transform_this_file,
        args![label],
    )
}

// Go: fileloader.go:539 ContentMapperProjectErrorDiagnostic (tsgo#4712)
// ContentMapperProjectErrorDiagnostic returns the localized diagnostic message for a project setup error.
pub fn content_mapper_project_error_diagnostic(err: &GoError) -> &'static Message {
    if THREADS && let Some(project_error) = errors::as_type::<ProjectError>(err) {
        match project_error.kind {
            ProjectErrorKind::MALFORMED_RESPONSE => {
                return diag::The_content_mapper_returned_a_project_response_that_could_not_be_decoded;
            }
            ProjectErrorKind::MISSING_CONFIG_IDENTITY => {
                return diag::The_content_mapper_did_not_return_configIdentity_which_is_required_when_the_content_mapper_has_dynamicConfig_Colon_true_in_its_package_json;
            }
            ProjectErrorKind::NON_ABSOLUTE_WATCHED_FILE => {
                return diag::The_content_mapper_returned_a_non_absolute_path_in_watchedFiles;
            }
            ProjectErrorKind::UNEXPECTED_CONFIG_IDENTITY => {
                return diag::The_content_mapper_returned_configIdentity_which_is_only_allowed_when_it_declares_dynamicConfig_Colon_true_in_its_package_json;
            }
            ProjectErrorKind::UNEXPECTED_WATCHED_FILES => {
                return diag::The_content_mapper_returned_watchedFiles_which_is_only_allowed_when_it_declares_dynamicConfig_Colon_true_in_its_package_json;
            }
            _ => {}
        }
    }
    diag::The_content_mapper_process_failed_while_handling_the_project_request
}

// Go: fileloader.go:557 contentMapperTransformDiagnosticChain (tsgo#4712)
fn content_mapper_transform_diagnostic_chain(
    file: Node,
    label: &str,
    message: &'static Message,
    args: Vec<String>,
) -> Diagnostic {
    content_mapper_transform_diagnostic_with_detail(
        file,
        label,
        new_compiler_diagnostic(message, args),
    )
}

// Go: fileloader.go:561 contentMapperTransformDiagnosticWithDetail (tsgo#4712)
fn content_mapper_transform_diagnostic_with_detail(
    file: Node,
    label: &str,
    detail: Diagnostic,
) -> Diagnostic {
    let mut diagnostic = new_diagnostic(
        file,
        TextRange::new(0, 0),
        diag::The_content_mapper_0_failed_to_transform_this_file,
        args![label],
    );
    diagnostic.add_message_chain(Some(detail));
    diagnostic
}

// Go: fileloader.go:572 contentMapperMappingDiagnostic (tsgo#4712)
// contentMapperMappingDiagnostic builds the diagnostic reported against a mapper that produced an
// invalid span map, including the offsets involved so the mapper's author can locate the problem.
fn content_mapper_mapping_diagnostic(
    file: Node,
    label: &str,
    problem: &MappingError,
) -> Diagnostic {
    let loc = TextRange::new(0, 0);
    match problem.kind {
        MappingErrorKind::OVERLAP => new_diagnostic(
            file,
            loc,
            diag::The_content_mapper_0_produced_overlapping_or_out_of_order_position_mappings_near_virtual_offset_1,
            args![label, problem.virtual_pos],
        ),
        MappingErrorKind::OUT_OF_BOUNDS => new_diagnostic(
            file,
            loc,
            diag::The_content_mapper_0_produced_a_position_mapping_that_points_outside_the_original_content_original_offset_1,
            args![label, problem.original_pos],
        ),
        MappingErrorKind::VERBATIM_MISMATCH => new_diagnostic(
            file,
            loc,
            diag::The_content_mapper_0_produced_a_verbatim_mapping_that_does_not_match_the_original_content_virtual_offset_1_original_offset_2,
            args![label, problem.virtual_pos, problem.original_pos],
        ),
        MappingErrorKind::KIND => new_diagnostic(
            file,
            loc,
            diag::The_content_mapper_0_produced_a_position_mapping_with_an_invalid_kind_near_virtual_offset_1,
            args![label, problem.virtual_pos],
        ),
        MappingErrorKind::FEATURE => new_diagnostic(
            file,
            loc,
            diag::The_content_mapper_0_produced_invalid_mapping_features_near_original_offset_1,
            args![label, problem.original_pos],
        ),
        _ => new_diagnostic(
            file,
            loc,
            diag::The_content_mapper_0_did_not_provide_the_required_position_mappings,
            args![label],
        ),
    }
}

// Go: fileloader.go:617 ContentMapperInitializationDiagnostic (tsgo#4712)
// ContentMapperInitializationDiagnostic returns a fileless diagnostic for a mapper initialization failure.
pub fn content_mapper_initialization_diagnostic(label: &str, err: &GoError) -> Diagnostic {
    let initialize_error = errors::as_type::<InitializeError>(err);
    let label = match &initialize_error {
        Some(initialize_error) if label.is_empty() => initialize_error.mapper_name.clone(),
        _ => label.to_string(),
    };
    let mut diagnostic = new_compiler_diagnostic(
        diag::The_content_mapper_0_could_not_be_initialized,
        args![label],
    );
    let detail = initialize_error.and_then(|initialize_error| match initialize_error.kind {
        InitializeErrorKind::PROCESS_START => Some(new_compiler_diagnostic(
            diag::The_content_mapper_command_0_could_not_be_started_Colon_1,
            args![initialize_error.command, initialize_error.detail],
        )),
        _ if !THREADS => None,
        InitializeErrorKind::PROCESS_EXIT => Some(new_compiler_diagnostic(
            diag::The_content_mapper_process_exited_before_responding_to_the_initialize_request_exit_code_0,
            args![initialize_error.exit_code],
        )),
        InitializeErrorKind::NO_RESPONSE => Some(new_compiler_diagnostic(
            diag::The_content_mapper_did_not_respond_to_the_initialize_request_within_0_seconds,
            args![initialize_error.timeout_seconds],
        )),
        InitializeErrorKind::INVALID_RESPONSE => Some(new_compiler_diagnostic(
            diag::The_content_mapper_returned_an_initialize_response_that_could_not_be_decoded_Colon_0,
            args![initialize_error.detail],
        )),
        InitializeErrorKind::REQUEST => Some(new_compiler_diagnostic(
            diag::The_content_mapper_s_initialize_request_failed_Colon_0,
            args![initialize_error.detail],
        )),
        InitializeErrorKind::POSITION_ENCODING => Some(new_compiler_diagnostic(
            diag::The_content_mapper_selected_unsupported_position_encoding_0,
            args![initialize_error.position_encoding.0],
        )),
        InitializeErrorKind::EMPTY_DIAGNOSTIC_SOURCE => Some(new_compiler_diagnostic(
            diag::The_content_mapper_diagnostic_source_must_not_be_empty,
            args![],
        )),
        InitializeErrorKind::RESERVED_DIAGNOSTIC_SOURCE => Some(new_compiler_diagnostic(
            diag::The_content_mapper_diagnostic_source_0_is_reserved_by_TypeScript,
            args![initialize_error.diagnostic_source],
        )),
        _ => None,
    });
    let detail = detail.unwrap_or_else(|| {
        new_compiler_diagnostic(
            diag::The_content_mapper_process_could_not_be_started_or_initialized,
            args![],
        )
    });
    diagnostic.add_message_chain(Some(detail));
    diagnostic
}

// Go: fileloader.go:646 ContentMapperProjectDiagnostic (tsgo#4712)
// ContentMapperProjectDiagnostic returns a fileless diagnostic for project setup or mapper initialization.
pub fn content_mapper_project_diagnostic(err: &GoError) -> Diagnostic {
    if errors::as_type::<InitializeError>(err).is_some() {
        return content_mapper_initialization_diagnostic("", err);
    }
    new_compiler_diagnostic(content_mapper_project_error_diagnostic(err), args![])
}

impl FileLoader {
    // Go: fileloader.go:249 (*fileLoader).toPath
    pub fn to_path(&self, file: &str) -> Path {
        to_path(
            file,
            &self.host.get_current_directory(),
            self.host.fs().use_case_sensitive_file_names(),
        )
    }

    /// Go `resolved.ResolvedPath` of a resolved module (ts#64159). Debug
    /// builds check it against the loader's `to_path` of its name.
    pub fn resolved_path<'r>(&self, resolved: &'r ResolvedModule) -> &'r Path {
        debug_assert_eq!(
            resolved.resolved_path,
            self.to_path(&resolved.resolved_file_name),
            "resolved path of {}",
            resolved.resolved_file_name
        );
        &resolved.resolved_path
    }

    // Go: fileloader.go:253 (*fileLoader).addRootTask
    pub fn add_root_task(
        &mut self,
        file_name: &str,
        lib_file: Option<Arc<LibFile>>,
        include_reason: FileIncludeReason,
    ) {
        let abs_path = get_normalized_absolute_path(file_name, &self.host.get_current_directory());
        if self
            .opts
            .config
            .compiler_options()
            .allow_non_ts_extensions
            .is_true()
            || has_extension(&abs_path)
        {
            self.root_tasks.push(SubTask {
                lib_file,
                ..SubTask::new(&abs_path, &self.to_path(&abs_path), include_reason)
            });
        }
    }

    // Go: fileloader.go:264 (*fileLoader).addRootFileTask
    // ts#64159: `reference_text` is the diagnostic text of the root file.
    pub fn add_root_file_task(
        &mut self,
        file_name: &str,
        reference_text: &str,
        exists: bool,
        lib_file: Option<Arc<LibFile>>,
        include_reason: FileIncludeReason,
    ) {
        // PERF (buildprog1): the loader's copy of the host's directory
        // (`set_task_path`), not a copy for each root file.
        let abs_path =
            get_normalized_absolute_path(file_name, &self.compare_paths_options.current_directory);
        let (resolved_file, diagnostic) =
            self.get_source_file_from_reference(&abs_path, reference_text, exists);
        // A borrowed result is `abs_path` itself (or empty with a
        // diagnostic), so the task takes `abs_path` and no copy is made.
        let resolved_file = match resolved_file {
            Cow::Owned(resolved_file) if diagnostic.is_none() => Some(resolved_file),
            _ => None,
        };
        let file_name = resolved_file.unwrap_or(abs_path);
        let path = to_path(
            &file_name,
            &self.compare_paths_options.current_directory,
            self.compare_paths_options.use_case_sensitive_file_names,
        );
        let mut root_task = SubTask {
            lib_file,
            ..SubTask::new(&file_name, &path, include_reason)
        };
        if let Some(diagnostic) = diagnostic {
            root_task.kind = TaskKind::FailedLookup(self.root_diagnostics.len() as u32);
            self.root_diagnostics
                .push(new_explaining_processing_diagnostic(
                    root_task.include_reason.clone(),
                    diagnostic.message,
                    diagnostic.args,
                ));
        }
        self.root_tasks.push(root_task);
    }

    /// The diagnostic of `task`, which has no file, when it is a root file
    /// that got no stat (`first_listed_root`): the stat of
    /// `add_root_file_task` comes now. A listed file is not always there: its
    /// name can have a backslash or bytes that are not UTF-8, or its
    /// directory allows no access.
    // PORT: not in Go.
    pub fn missing_listed_root(&self, task: &ParseTask) -> Option<Rc<ProcessingDiagnostic>> {
        let reason = task.include_reason.as_ref()?;
        let FileIncludeData::Index(index) = reason.data else {
            return None;
        };
        let index = index as usize;
        // A `FailedLookup` has its diagnostic already.
        if task.kind != TaskKind::File
            || reason.kind != FileIncludeKind::ROOT_FILE
            || index < self.first_listed_root
        {
            return None;
        }
        let reference_text = self.opts.config.root_file_name_for_diagnostic(index);
        let (_, diagnostic) =
            self.get_source_file_from_reference(&task.normalized_file_path, reference_text, false);
        diagnostic.map(|diagnostic| {
            new_explaining_processing_diagnostic(
                task.include_reason.clone(),
                diagnostic.message,
                diagnostic.args,
            )
        })
    }

    // Go: fileloader.go:289 (*fileLoader).addAutomaticTypeDirectiveTasks
    pub fn add_automatic_type_directive_tasks(&mut self) {
        let containing_directory;
        let compiler_options = self.opts.config.compiler_options();
        if !compiler_options.config_file_path.is_empty() {
            containing_directory = get_directory_path(&compiler_options.config_file_path);
        } else {
            containing_directory = self.host.get_current_directory();
        }
        let containing_file_name =
            combine_paths(&containing_directory, &[INFERRED_TYPES_CONTAINING_FILE]);
        self.root_tasks.push(SubTask {
            file_name: Path::from(containing_file_name),
            kind: TaskKind::TypeDirectives,
            ..SubTask::default()
        });
    }

    // Go: fileloader.go:298 (*fileLoader).resolveAutomaticTypeDirectives
    #[allow(clippy::type_complexity)]
    pub fn resolve_automatic_type_directives(
        &self,
        containing_file_name: &str,
    ) -> (
        Vec<SubTask>,
        ModeAwareCache<Rc<ResolvedTypeReferenceDirective>>,
        Vec<DiagAndArgs>,
        Vec<Rc<ProcessingDiagnostic>>,
    ) {
        let mut to_parse: Vec<SubTask> = Vec::new();
        let mut type_resolutions_in_file: ModeAwareCache<Rc<ResolvedTypeReferenceDirective>> =
            ModeAwareCache::default();
        let mut type_resolutions_trace: Vec<DiagAndArgs> = Vec::new();
        let mut p_diagnostics: Vec<Rc<ProcessingDiagnostic>> = Vec::new();
        // PORT: Go passes the compiler host as a `module.ResolutionHost`.
        let host = CompilerResolutionHost::new(self.host.clone());
        let host: &dyn ResolutionHost = &host;
        let automatic_type_directive_names =
            get_automatic_type_directive_names(self.opts.config.compiler_options(), host);
        if !automatic_type_directive_names.is_empty() {
            to_parse.reserve(automatic_type_directive_names.len());
            for name in &automatic_type_directive_names {
                if self.is_cancelled() {
                    break;
                }
                // Under node16/nodenext module resolution, load `types`/ata include names as cjs resolution results by passing an `undefined` mode.
                // Under bundler module resolution, this also triggers the "import" condition to be used.
                let resolution_mode = RESOLUTION_MODE_NONE;
                let (resolved, trace) = self.resolver().resolve_type_reference_directive(
                    name,
                    containing_file_name,
                    resolution_mode,
                    None,
                );
                let trace_done = crate::tracing::get().map(|tr| {
                    tr.push(
                        crate::tracing::Phase::Program,
                        "processTypeReferenceDirective",
                        vec![
                            ("directive", name.clone().into()),
                            ("hasResolved", resolved.is_resolved().into()),
                            (
                                "refKind",
                                FileIncludeKind::AUTOMATIC_TYPE_DIRECTIVE_FILE.0.into(),
                            ),
                        ],
                        false,
                    )
                });
                type_resolutions_in_file.insert(
                    ModeAwareCacheKey {
                        name: name.clone(),
                        mode: resolution_mode,
                    },
                    resolved.clone(),
                );
                type_resolutions_trace.extend(trace);
                if resolved.is_resolved() {
                    to_parse.push(sub_task_of_type_reference(
                        &resolved,
                        new_file_include_reason(
                            FileIncludeKind::AUTOMATIC_TYPE_DIRECTIVE_FILE,
                            FileIncludeData::AutomaticTypeDirectiveFile(Box::new(
                                AutomaticTypeDirectiveFileData {
                                    type_reference: name.clone(),
                                    package_id: resolved.package_id.clone(),
                                },
                            )),
                        ),
                    ));
                } else {
                    p_diagnostics.push(new_explaining_processing_diagnostic(
                        Some(new_file_include_reason(
                            FileIncludeKind::AUTOMATIC_TYPE_DIRECTIVE_FILE,
                            FileIncludeData::AutomaticTypeDirectiveFile(Box::new(
                                AutomaticTypeDirectiveFileData {
                                    type_reference: name.clone(),
                                    package_id: PackageId::default(),
                                },
                            )),
                        )),
                        diag::Cannot_find_type_definition_file_for_0,
                        args![name],
                    ));
                }
                drop(trace_done);
            }
        }
        (
            to_parse,
            type_resolutions_in_file,
            type_resolutions_trace,
            p_diagnostics,
        )
    }

    // Go: fileloader.go:355 (*fileLoader).addProjectReferenceTasks
    // PORT: Go makes the project reference file mapper here. The port makes
    // it in `process_all_program_files`, because the loader struct needs a
    // value for the field. It is made from the same `opts` and host, so the
    // result is the same.
    pub fn add_project_reference_tasks(&mut self, single_threaded: bool) {
        let project_references = self.opts.config.resolved_project_reference_paths().to_vec();
        if project_references.is_empty() {
            return;
        }

        let mut parser = ProjectReferenceParser::new(self, single_threaded);
        let root_tasks = create_project_reference_parse_tasks(&project_references);
        parser.parse(root_tasks);
    }

    /// Go `ctx.Err() != nil` (ts#64085).
    pub fn is_cancelled(&self) -> bool {
        self.ctx.err().is_some()
    }

    // Go: fileloader.go:376 (*fileLoader).sortLibs
    // ts#64693: a stable sort, so libs with the same priority (a lib
    // replacement and the libs it replaces) keep their order.
    pub fn sort_libs(&self, lib_files: &mut [Arc<SourceFile>]) {
        // Go: fileloader.go:363 slices.SortStableFunc(libFiles, cmp.Compare on the priorities)
        crate::gostd::slices::sort_stable_func(lib_files, |f1, f2| {
            self.get_default_lib_file_priority(f1)
                .cmp(&self.get_default_lib_file_priority(f2)) as i32
        });
    }

    // Go: fileloader.go:382 (*fileLoader).getDefaultLibFilePriority
    pub fn get_default_lib_file_priority(&self, a: &SourceFile) -> usize {
        // defaultLibraryPath and a.FileName() are absolute and normalized; a prefix check should suffice.
        let default_library_path = remove_trailing_directory_separator(&self.default_library_path);
        let a_file_name = a.file_name();

        if a_file_name.starts_with(default_library_path)
            && a_file_name.len() > default_library_path.len()
            && a_file_name.as_bytes()[default_library_path.len()] == DIRECTORY_SEPARATOR
        {
            // avoid tspath.GetBaseFileName; we know these paths are already absolute and normalized.
            let basename = &a_file_name[a_file_name
                .rfind(DIRECTORY_SEPARATOR as char)
                .map_or(0, |i| i + 1)..];
            if basename == "lib.d.ts" || basename == "lib.es6.d.ts" {
                return 0;
            }
            let without_prefix = basename.strip_prefix("lib.").unwrap_or(basename);
            let name = without_prefix
                .strip_suffix(".d.ts")
                .unwrap_or(without_prefix);
            if let Some(index) = libs().position(|lib| lib == name) {
                return index + 1;
            }
        }
        libs().len() + 2
    }

    // Go: fileloader.go:397 (*fileLoader).loadSourceFileMetaData
    pub fn load_source_file_meta_data(&self, file_name: &str) -> SourceFileMetaData {
        if self.opts.skip_module_resolution {
            return SourceFileMetaData {
                implied_node_format: get_implied_node_format_for_file(file_name, ""),
                ..SourceFileMetaData::default()
            };
        }

        source_file_meta_data(
            self.resolver(),
            self.opts.config.compiler_options(),
            file_name,
        )
    }

    // Go: fileloader.go:427 (*fileLoader).parseSourceFile
    pub fn parse_source_file(&self, t: &ParseTask) -> Option<Arc<SourceFile>> {
        if self.is_cancelled() {
            return None;
        }
        let _trace = crate::tracing::push(
            crate::tracing::Phase::Parse,
            "createSourceFile",
            &[("path", t.normalized_file_path.as_str())],
            true,
        );
        let options = self
            .project_reference_file_mapper
            .borrow()
            .get_compiler_options_for_file(t);
        let parse_options = SourceFileParseOptions {
            file_name: t.normalized_file_path.as_str().to_string(),
            path: t.path.clone(),
            external_module_indicator_options: get_external_module_indicator_options(
                &t.normalized_file_path,
                &options,
                &t.metadata,
            ),
        };
        // tsgo#4712
        if self.is_content_mapped_file(&t.normalized_file_path) {
            return self.parse_content_mapped_file(parse_options);
        }
        self.host.get_source_file(&parse_options)
    }

    /// A content mapper takes the file: Go `GetContentMapperForFileName(fileName) != nil`
    /// (ts#65047).
    pub fn is_content_mapped_file(&self, file_name: &str) -> bool {
        self.content_mapper_file_matcher
            .as_ref()
            .is_some_and(|matcher| matcher.find(file_name).is_some())
    }

    // Go: fileloader.go:454 (*fileLoader).parseContentMappedFile (tsgo#4712)
    // parseContentMappedFile produces a content-mapped virtual source file via the host's content
    // mapper, preserving the original file name and retaining the untransformed text on the
    // source file. Content mapper extensions only reach the parser when content mappers are configured.
    //
    // When initialization fails, one program diagnostic is reported and the mapper is not attempted for
    // subsequent files. Other failures produce per-file diagnostics and count toward a failure budget; after
    // maxContentMapperFailures, one program diagnostic reports that the mapper was disabled and subsequent
    // files are silently substituted with empty files. It returns nil only if the file cannot be read.
    // PORT: the content mapper host is dispatch-thread state
    // (`contentmapper` module docs), so the host transforms on this (the
    // loading) thread. Once that opened the mapper project, the parse
    // workers send the transforms of the later files, and the host takes
    // their results (`note_content_mapper_transform`).
    pub fn parse_content_mapped_file(
        &self,
        opts: SourceFileParseOptions,
    ) -> Option<Arc<SourceFile>> {
        // PORT: Go calls methods on the (never nil) mapper, which panics
        // for nil.
        let mapper = self
            .opts
            .config
            .get_content_mapper_for_file_name(&opts.file_name)
            .expect("nil pointer dereference: content mapper");
        let label = mapper.diagnostic_name();
        let transform_identity = self.get_content_mapper_transform_identity(&mapper);
        if self.content_mapper_unavailable(Some(&mapper)) {
            // The mapper failed initialization or exceeded its failure budget; add the file empty without re-reporting.
            return Some(self.empty_content_mapped_file(
                &opts,
                &mapper.identity(),
                &transform_identity,
                || None,
            ));
        }
        let files = self.host.get_content_mapped_source_files(&opts, &mapper);
        self.note_content_mapper_transform(&mapper);
        let err = match files {
            Ok(files) => return files.canonical,
            Err(err) => err,
        };
        let diagnostic = || {
            if let Some(transform_error) = errors::as_type::<TransformError>(&err)
                && transform_error.kind == TransformErrorKind::INITIALIZE
            {
                self.record_content_mapper_initialization_failure(
                    &mapper,
                    &label,
                    &transform_error.to_go_error(),
                );
                return None;
            }
            if !self.record_content_mapper_failure(&mapper, &label) {
                return None;
            }
            if THREADS && let Some(problem) = errors::as_type::<MappingError>(&err) {
                return Some(content_mapper_mapping_diagnostic(
                    Node::NIL,
                    &label,
                    &problem,
                ));
            }
            Some(content_mapper_transform_diagnostic(Node::NIL, &label, &err))
        };
        Some(self.empty_content_mapped_file(
            &opts,
            &mapper.identity(),
            &transform_identity,
            diagnostic,
        ))
    }

    // Go: fileloader.go:594 (*fileLoader).getContentMapperTransformIdentity (tsgo#4712)
    // PORT: Go `fmt.Sprintf("%x", u.Bytes())` of the `xxh3.Uint128` is the
    // 32 hex digits of the `u128`.
    fn get_content_mapper_transform_identity(&self, mapper: &Rc<Mapper>) -> String {
        if let Some(project) = self.host.content_mapper_project()
            && let Ok(identity) = project.identity(mapper)
        {
            return identity;
        }
        format!(
            "{:032x}",
            mapper.transform_identity(Some(&**self.opts.config.compiler_options()))
        )
    }

    // Go: fileloader.go:603 (*fileLoader).emptyContentMappedFile (tsgo#4712)
    // emptyContentMappedFile produces an empty TypeScript source file for a content-mapped file whose
    // transform could not be used, retaining the original content for diagnostics. Importers see it as an
    // empty module rather than triggering a "cannot find module" error. It is still marked as content-mapped
    // so it is excluded from emit like a successfully mapped file.
    // (Go has this comment above getContentMapperTransformIdentity.)
    // PORT: Go adds the diagnostic after the call (`SetDiagnostics`). Here
    // `diagnostic` makes it without a file, before the file is registered.
    fn empty_content_mapped_file(
        &self,
        opts: &SourceFileParseOptions,
        mapper_identity: &str,
        transform_identity: &str,
        diagnostic: impl FnOnce() -> Option<Diagnostic>,
    ) -> Arc<SourceFile> {
        let (content, _) = self.host.fs().read_file(&opts.file_name);
        let mut source_file = parse_file(opts, "", ScriptKind::TS);
        if let Some(mut diagnostic) = diagnostic() {
            diagnostic.set_file(source_file.root, Name::from(&opts.file_name).as_str());
            source_file.info.diagnostics.push(diagnostic);
        }
        let source_file = source_file.register();
        source_file.set_content_mapper_info(crate::ast::ContentMapperSourceFileInfo {
            content_mapper: mapper_identity.to_string(),
            transform_identity: transform_identity.to_string(),
            parse_options: opts.clone(),
            virtual_file_name: format!("{}{}", opts.file_name, EXTENSION_TS),
            original_text: content,
            span_map: None,
            diagnostic_directives: Vec::new(),
            supplemental_source_files: Vec::new(),
            canonical_source_file: None,
        });
        source_file
    }

    /// What a parse worker sends the transform of the content-mapped file
    /// `file_name` with (`FilesParser::prefetch_request`): `None` until
    /// the loader's transform of a file of its mapper opened the mapper
    /// project, and after the mapper is disabled.
    // PORT: not in Go, where the parse goroutines transform (tsgo#4712).
    pub(crate) fn concurrent_content_mapper_transform(
        &self,
        file_name: &str,
    ) -> Option<Arc<ConcurrentTransform>> {
        let transforms = self.concurrent_transforms.borrow();
        if transforms.is_empty() {
            return None;
        }
        let mapper = self
            .opts
            .config
            .get_content_mapper_for_file_name(file_name)?;
        if self.content_mapper_unavailable(Some(&mapper)) {
            return None;
        }
        transforms.get(&Rc::as_ptr(&mapper)).cloned()
    }

    /// After the loader's transform of a file of `mapper`: when the host
    /// lets the parse workers transform (`prefetch_content_mapped`) and the
    /// transform opened the mapper project, keeps what the workers send
    /// the later transforms with. Go opens the project on the first
    /// transform too, so no request goes out that Go does not send.
    /// `GOPORT_MAPPED_PREFETCH=0` turns it off (an A/B switch).
    // PORT: not in Go (see `concurrent_transforms`).
    fn note_content_mapper_transform(&self, mapper: &Rc<Mapper>) {
        let key = Rc::as_ptr(mapper);
        if !THREADS
            || self.concurrent_transforms.borrow().contains_key(&key)
            || !self.host.prefetch_content_mapped()
            || crate::switch::var("GOPORT_MAPPED_PREFETCH").is_some_and(|value| value == "0")
        {
            return;
        }
        let Some(transform) = self
            .host
            .content_mapper_project()
            .and_then(|project| project.concurrent_transform(mapper))
        else {
            return;
        };
        self.concurrent_transforms
            .borrow_mut()
            .insert(key, transform);
        self.mapped_prefetch_ready.set(true);
    }

    /// Stops the worker transforms of a mapper that the loader disabled.
    // PORT: not in Go (see `concurrent_transforms`).
    fn disable_concurrent_transform(&self, mapper: &Rc<Mapper>) {
        if THREADS
            && let Some(transform) = self.concurrent_transforms.borrow().get(&Rc::as_ptr(mapper))
        {
            transform.disable();
        }
    }

    // Go: fileloader.go:654 (*fileLoader).contentMapperUnavailable (tsgo#4712)
    // contentMapperUnavailable reports whether mapper failed initialization or exceeded its failure budget.
    fn content_mapper_unavailable(&self, mapper: Option<&Rc<Mapper>>) -> bool {
        let Some(mapper) = mapper else {
            return false;
        };
        let key = Rc::as_ptr(mapper);
        self.content_mapper_init_failed.borrow().contains(&key)
            || self
                .content_mapper_failures
                .borrow()
                .get(&key)
                .copied()
                .unwrap_or(0)
                >= MAX_CONTENT_MAPPER_FAILURES
    }

    // Go: fileloader.go:663 (*fileLoader).recordContentMapperInitializationFailure (tsgo#4712)
    fn record_content_mapper_initialization_failure(
        &self,
        mapper: &Rc<Mapper>,
        label: &str,
        err: &GoError,
    ) {
        if !self
            .content_mapper_init_failed
            .borrow_mut()
            .insert(Rc::as_ptr(mapper))
        {
            return;
        }
        self.content_mapper_diagnostics
            .borrow_mut()
            .push(content_mapper_initialization_diagnostic(label, err));
        self.disable_concurrent_transform(mapper);
    }

    // Go: fileloader.go:676 (*fileLoader).recordContentMapperFailure (tsgo#4712)
    // recordContentMapperFailure counts a transform failure for mapper. It returns whether the failure
    // should be reported for this file (false once the mapper is already disabled). On the failure that
    // reaches maxContentMapperFailures it appends a single program diagnostic disabling the mapper.
    fn record_content_mapper_failure(&self, mapper: &Rc<Mapper>, label: &str) -> bool {
        let mut failures = self.content_mapper_failures.borrow_mut();
        let count = failures.entry(Rc::as_ptr(mapper)).or_insert(0);
        if *count >= MAX_CONTENT_MAPPER_FAILURES {
            return false;
        }
        *count += 1;
        if *count >= MAX_CONTENT_MAPPER_FAILURES {
            self.content_mapper_diagnostics
                .borrow_mut()
                .push(new_compiler_diagnostic(
                    diag::The_content_mapper_0_failed_1_times_and_will_not_be_used,
                    args![label, MAX_CONTENT_MAPPER_FAILURES],
                ));
            drop(failures);
            self.disable_concurrent_transform(mapper);
        }
        true
    }

    // Go: fileloader.go:696 (*fileLoader).isSupportedExtension
    pub fn is_supported_extension(&self, canonical_file_name: &str) -> bool {
        // PERF (buildprog1): Go `ExtensionIsOneOf` on each group, with no
        // list of borrowed names made for each group.
        self.supported_extensions_with_json_if_resolve_json_module
            .iter()
            .any(|group| {
                group
                    .iter()
                    .any(|extension| file_extension_is(canonical_file_name, extension))
            })
    }

    // Go: fileloader.go:700 (*fileLoader).getSourceFileFromReference
    // ts#64159: the "A file cannot have a reference to itself" check moved
    // to `resolve_tripleslash_path_reference`, after the extension lookup.
    // PERF (buildprog1): the file is `file_name` itself (borrowed) or a
    // name with an added extension (owned), and an empty borrowed name with
    // a diagnostic, so a caller that owns `file_name` copies no name (Go
    // returns its string).
    // The canonical name and the diagnostic text are made only when read.
    // `exists`: the caller knows that `file_name` exists.
    pub fn get_source_file_from_reference<'a>(
        &self,
        file_name: &'a str,
        reference_text: &str,
        exists: bool,
    ) -> (Cow<'a, str>, Option<SourceFileFromReferenceDiagnostic>) {
        let options = self.opts.config.compiler_options();
        let allow_non_ts_extensions = options.allow_non_ts_extensions.is_true();
        let diagnostic_file_name = || normalize_slashes(reference_text);
        let fs = self.host.fs();
        let failed = |diagnostic| (Cow::Borrowed(""), Some(diagnostic));

        // ts#64832
        if crate::frontend::nativepath::is_network_path(file_name) {
            return failed(SourceFileFromReferenceDiagnostic {
                message: diag::Network_path_0_is_not_supported,
                args: args![diagnostic_file_name()],
            });
        }

        if has_extension(file_name) {
            // Go `PathKey`: the name itself when the file system is case
            // sensitive (`get_canonical_file_name`).
            let canonical_file_name: Cow<str> = if fs.use_case_sensitive_file_names() {
                Cow::Borrowed(file_name)
            } else {
                Cow::Owned(get_canonical_file_name(file_name, false))
            };
            if !allow_non_ts_extensions && !self.is_supported_extension(&canonical_file_name) {
                if has_js_file_extension(&canonical_file_name) {
                    return failed(SourceFileFromReferenceDiagnostic {
                        message: diag::File_0_is_a_JavaScript_file_Did_you_mean_to_enable_the_allowJs_option,
                        args: args![diagnostic_file_name()],
                    });
                }
                return failed(SourceFileFromReferenceDiagnostic {
                    message: diag::File_0_has_an_unsupported_extension_The_only_supported_extensions_are_1,
                    args: args![
                        diagnostic_file_name(),
                        format!("'{}'", join_flattened_extensions(&self.supported_extensions))
                    ],
                });
            }

            if !exists && !fs.file_exists(file_name) {
                return failed(SourceFileFromReferenceDiagnostic {
                    message: diag::File_0_not_found,
                    args: args![diagnostic_file_name()],
                });
            }
            return (Cow::Borrowed(file_name), None);
        }

        if allow_non_ts_extensions && fs.file_exists(file_name) {
            return (Cow::Borrowed(file_name), None);
        }

        if allow_non_ts_extensions {
            return failed(SourceFileFromReferenceDiagnostic {
                message: diag::File_0_not_found,
                args: args![diagnostic_file_name()],
            });
        }

        for ext in &self.supported_extensions[0] {
            let candidate = format!("{file_name}{ext}");
            if fs.file_exists(&candidate) {
                return (Cow::Owned(candidate), None);
            }
        }

        failed(SourceFileFromReferenceDiagnostic {
            message: diag::Could_not_resolve_the_path_0_with_the_extensions_Colon_1,
            args: args![
                diagnostic_file_name(),
                format!(
                    "'{}'",
                    join_flattened_extensions(&self.supported_extensions)
                )
            ],
        })
    }

    // Go: fileloader.go:745 (*fileLoader).resolveTripleslashPathReference
    pub fn resolve_tripleslash_path_reference(
        &self,
        module_name: &str,
        containing_file: &str,
        index: i32,
    ) -> (Option<SubTask>, Option<Rc<ProcessingDiagnostic>>) {
        // ts#64159 (fileloader.go:724): Go
        // `containingFile.Directory().ResolveFile(moduleName)` normalizes the
        // name and drops a trailing separator, so `/// <reference
        // path="other/" />` finds other.ts. N kept the separator.
        let normalized_file_name = resolve_path_without_trailing_directory_separator(
            &get_directory_path(containing_file),
            &[module_name],
        );
        let containing_path = self.to_path(containing_file);
        let include_reason = new_file_include_reason(
            FileIncludeKind::REFERENCE_FILE,
            FileIncludeData::ReferencedFile(ReferencedFileData {
                file: containing_path.clone(),
                index,
                synthetic: SyntheticImportKind::None,
            }),
        );

        let (resolved_file_name, diagnostic) =
            self.get_source_file_from_reference(&normalized_file_name, module_name, false);
        if let Some(diagnostic) = diagnostic {
            return (
                None,
                Some(new_explaining_processing_diagnostic(
                    Some(include_reason),
                    diagnostic.message,
                    diagnostic.args,
                )),
            );
        }
        // ts#64159 (fileloader.go:747): the check is on the resolved file,
        // so `/// <reference path="a" />` in a.ts (found as "a" + ".ts")
        // is an error too. N checked only a name with an extension.
        let resolved_file_name = resolved_file_name.into_owned();
        let resolved_path = self.to_path(&resolved_file_name);
        if containing_path == resolved_path {
            return (
                None,
                Some(new_explaining_processing_diagnostic(
                    Some(include_reason),
                    diag::A_file_cannot_have_a_reference_to_itself,
                    Vec::new(),
                )),
            );
        }

        (
            Some(SubTask::new(
                &resolved_file_name,
                &resolved_path,
                include_reason,
            )),
            None,
        )
    }

    // Go: fileloader.go:781 (*fileLoader).resolveTypeReferenceDirectives
    pub fn resolve_type_reference_directives(&self, t: &mut ParseTask) {
        let file = t
            .file
            .clone()
            .expect("resolveTypeReferenceDirectives runs on a parsed file");
        if file.type_reference_directives.is_empty() {
            return;
        }
        let _trace = crate::tracing::push(
            crate::tracing::Phase::Program,
            "resolveTypeReferenceDirectiveNamesWorker",
            &[("containingFileName", file.file_name())],
            false,
        );
        let meta = t.metadata.clone();

        let mut type_resolutions_in_file: ModeAwareCache<Rc<ResolvedTypeReferenceDirective>> =
            ModeAwareCache::default();
        type_resolutions_in_file.reserve(file.type_reference_directives.len());
        let mut type_resolutions_trace: Vec<DiagAndArgs> = Vec::new();
        for (index, ref_) in file.type_reference_directives.iter().enumerate() {
            if self.is_cancelled() {
                break;
            }
            let (redirect, file_name) = self
                .project_reference_file_mapper
                .borrow()
                .get_redirect_for_resolution(&*file);
            let redirect_ref = redirect
                .as_deref()
                .map(|r| r as &dyn ModuleResolvedProjectReference);
            let resolution_mode = get_mode_for_type_reference_directive_in_file(
                ref_,
                &file,
                &meta,
                &get_compiler_options_with_redirect(
                    self.opts.config.compiler_options(),
                    redirect_ref,
                ),
            );
            let (resolved, trace) = self.resolver().resolve_type_reference_directive(
                &ref_.file_name,
                &file_name,
                resolution_mode,
                redirect_ref,
            );
            let trace_done = crate::tracing::get().map(|tr| {
                tr.push(
                    crate::tracing::Phase::Program,
                    "processTypeReferenceDirective",
                    vec![
                        ("directive", ref_.file_name.clone().into()),
                        ("hasResolved", resolved.is_resolved().into()),
                        (
                            "refKind",
                            FileIncludeKind::TYPE_REFERENCE_DIRECTIVE.0.into(),
                        ),
                        ("refPath", t.path.to_string().into()),
                    ],
                    false,
                )
            });
            type_resolutions_in_file.insert(
                ModeAwareCacheKey {
                    name: ref_.file_name.clone(),
                    mode: resolution_mode,
                },
                resolved.clone(),
            );
            let include_reason = new_file_include_reason(
                FileIncludeKind::TYPE_REFERENCE_DIRECTIVE,
                FileIncludeData::ReferencedFile(ReferencedFileData {
                    file: t.path.clone(),
                    index: index as i32,
                    synthetic: SyntheticImportKind::None,
                }),
            );
            type_resolutions_trace.extend(trace);

            if resolved.is_resolved() {
                t.sub_tasks
                    .push(sub_task_of_type_reference(&resolved, include_reason));
            } else {
                t.processing_diagnostics
                    .push(new_unknown_reference_processing_diagnostic(include_reason));
            }
            drop(trace_done);
        }

        t.type_resolutions_in_file = type_resolutions_in_file;
        t.type_resolutions_trace = type_resolutions_trace;
    }

    // Go: fileloader.go:832 externalHelpersModuleNameText
    // PORT: the Go constant is `EXTERNAL_HELPERS_MODULE_NAME_TEXT` in
    // checker/types.rs. It is reused here.

    // Go: fileloader.go:834 (*fileLoader).resolveImportsAndModuleAugmentations
    pub(crate) fn resolve_imports_and_module_augmentations(&self, t: &mut ParseTask) {
        let file = t
            .file
            .clone()
            .expect("resolveImportsAndModuleAugmentations runs on a parsed file");
        let _trace = crate::tracing::push(
            crate::tracing::Phase::Program,
            "resolveModuleNamesWorker",
            &[("containingFileName", file.file_name())],
            false,
        );
        let meta = t.metadata.clone();

        let mut module_names: Vec<Node> =
            Vec::with_capacity(file.imports.len() + file.module_augmentations.len() + 2);

        let (redirect, file_name) = self
            .project_reference_file_mapper
            .borrow()
            .get_redirect_for_resolution(&*file);
        let redirect_ref = redirect
            .as_deref()
            .map(|r| r as &dyn ModuleResolvedProjectReference);
        let options_for_file =
            get_compiler_options_with_redirect(self.opts.config.compiler_options(), redirect_ref);
        let synthetic = SyntheticImports::of(&file, &options_for_file);
        module_names.extend(self.make_synthetic_imports(t, &synthetic, &file));

        let imports_start = module_names.len() as i32;

        module_names.extend_from_slice(&file.imports);
        for imp in file.module_augmentations {
            if imp.kind() == SyntaxKind::StringLiteral {
                module_names.push(imp);
            }
            // Do nothing if it's an Identifier; we don't need to do module resolution for `declare global`.
        }

        if self.opts.skip_module_resolution {
            return;
        }

        if !module_names.is_empty() {
            if t.lib_file.is_some()
                && let Some(resolver) = self.resolver().as_default_resolver()
            {
                resolver.resolve_from_own_directory(&get_directory_path(&file_name));
            }
            let mut resolutions_trace: Vec<DiagAndArgs> = Vec::new();
            let mut file_emit_mode = None;
            let mut resolutions_in_file = ModeAwareCache::default();
            resolutions_in_file.reserve(module_names.len());

            for (index, entry) in module_names.iter().copied().enumerate() {
                if self.is_cancelled() {
                    break;
                }
                let module_name = entry.text();
                // ts#63915: a source phase import is not resolved
                // (fileloader.go:880).
                if module_name.is_empty() || is_source_phase_import(entry.parent()) {
                    continue;
                }

                // Go `getModeForUsageLocation(getModuleFormatFileName(file), meta, entry,
                // optionsForFile)`. The emit format of the file is found once.
                let mode = mode_for_import_usage(
                    import_usage(entry),
                    file.module_format_file_name(),
                    &meta,
                    Some(&options_for_file),
                    &mut file_emit_mode,
                );
                // Go: fileloader.go:887 (ts#64491) We know moduleName resolves to an ambient
                // module provided that moduleName:
                // - is in the list of ambient modules locally declared in the current source file.
                if file
                    .ambient_module_names
                    .iter()
                    .any(|name| name == module_name)
                {
                    if options_for_file.trace_resolution.is_true() {
                        resolutions_trace.push(DiagAndArgs {
                            message:
                                diag::Module_0_was_resolved_as_locally_declared_ambient_module_in_file_1,
                            args: vec![module_name.to_string(), file.file_name().to_string()],
                        });
                    }
                    resolutions_in_file.insert(
                        ModeAwareCacheKey {
                            name: module_name.to_string(),
                            mode,
                        },
                        Arc::new(ResolvedModule::default()),
                    );
                    continue;
                }
                let (resolved_module, trace, err) = self.resolver().resolve_module_name(
                    module_name,
                    &file_name,
                    mode,
                    redirect_ref,
                );
                if let Some(err) = err {
                    self.note_module_resolution_error(err);
                }
                resolutions_trace.extend(trace);
                let resolved_module =
                    resolved_module.unwrap_or_else(|| Arc::new(ResolvedModule::default()));
                resolutions_in_file.insert(
                    ModeAwareCacheKey {
                        name: module_name.to_string(),
                        mode,
                    },
                    resolved_module.clone(),
                );

                if !resolved_module.is_resolved() {
                    continue;
                }

                let resolved_file_name = &resolved_module.resolved_file_name;
                // The JS file test and the subtask both read it.
                let resolved_path = self.resolved_path(&resolved_module);
                let is_from_node_modules_search = resolved_module.is_external_library_import;
                // Don't treat redirected files as JS files.
                // tsgo#4712: nor files resolved through a content mapper extension.
                let is_js_file = !resolved_module.resolved_using_extra_extensions
                    && !file_extension_is_one_of(
                        resolved_file_name,
                        SUPPORTED_TS_EXTENSIONS_WITH_JSON_FLAT,
                    )
                    && self
                        .project_reference_file_mapper
                        .borrow()
                        .get_redirect_parsed_command_line_for_resolution(&new_has_file_name(
                            resolved_file_name,
                            resolved_path,
                        ))
                        .is_none();
                let is_js_file_from_node_modules = is_from_node_modules_search
                    && is_js_file
                    && resolved_file_name.contains("/node_modules/");

                // add file to program only if:
                // - resolution was successful
                // - noResolve is falsy
                // - module name comes from the list of imports
                // - it's not a top level JavaScript module that exceeded the search max

                let import_index = index as i32 - imports_start;

                let should_add_file = !module_name.is_empty()
                    && get_resolution_diagnostic(
                        &options_for_file,
                        &resolved_module,
                        file.is_declaration_file,
                    )
                    .is_none()
                    && !options_for_file.no_resolve.is_true()
                    && !(is_js_file && !options_for_file.get_allow_js())
                    && (import_index < 0
                        || (import_index as usize) < file.imports.len() && import_adds_file(entry));

                if should_add_file {
                    t.sub_tasks.push(SubTask {
                        elide_on_depth: is_js_file_from_node_modules,
                        ..SubTask::of_resolution(
                            &resolved_module,
                            new_file_include_reason(
                                FileIncludeKind::IMPORT,
                                FileIncludeData::ReferencedFile(ReferencedFileData {
                                    file: t.path.clone(),
                                    index: import_index,
                                    synthetic: synthetic.kind_of(import_index),
                                }),
                            ),
                        )
                    });
                }
            }

            t.noted = super::files_parser::noted(&resolutions_in_file);
            t.resolutions_in_file = resolutions_in_file;
            t.resolutions_trace = resolutions_trace;
        }
    }

    /// Makes the synthetic imports of `file` for `t`.
    // Go: fileloader.go:834 (*fileLoader).resolveImportsAndModuleAugmentations
    // (the first part)
    pub(crate) fn make_synthetic_imports(
        &self,
        t: &mut ParseTask,
        synthetic: &SyntheticImports,
        file: &SourceFile,
    ) -> Vec<Node> {
        let mut specifiers = Vec::new();
        if synthetic.helpers {
            let specifier = self.create_synthetic_import(EXTERNAL_HELPERS_MODULE_NAME_TEXT, file);
            specifiers.push(specifier);
            t.import_helpers_import_specifier = specifier;
        }
        if !synthetic.jsx.is_empty() {
            let specifier = self.create_synthetic_import(&synthetic.jsx, file);
            specifiers.push(specifier);
            t.jsx_runtime_import_specifier = Some(JsxRuntimeImportSpecifier {
                module_reference: synthetic.jsx.clone(),
                specifier,
            });
        }
        specifiers
    }

    /// Notes the lookup logs of a worker answer that the loader uses
    /// (`FileLoad`), once per log (`noted_worker_logs`): the
    /// package.json lookups for the build info, and the `tsc -b` stat
    /// lookups for the build host's cache, as the resolver notes a shared
    /// answer that it reads. Go makes no lookup for an answer that it does
    /// not use, so do not note one.
    // PORT: not in Go (loadpar1).
    pub(super) fn note_worker_logs(
        &self,
        (package_jsons, lookups): &super::files_parser::LookupLogs,
    ) {
        let Some(resolver) = self
            .resolver
            .as_ref()
            .and_then(|resolver| resolver.as_default_resolver())
        else {
            return;
        };
        let new = |logs: *const ()| self.noted_worker_logs.borrow_mut().insert(logs as usize);
        if let Some(lookups) = lookups
            && !lookups.is_empty()
            && new(Arc::as_ptr(lookups).cast())
        {
            resolver.caches.note_worker_lookups(&Some(lookups.clone()));
        }
        if !package_jsons.is_empty() && new(Arc::as_ptr(package_jsons).cast()) {
            resolver.caches.note_worker_package_jsons(package_jsons);
        }
    }

    /// Counts a file of the program (Go totalFileCount, libFileCount).
    pub(crate) fn count_file(&self, is_lib: bool) {
        self.total_file_count.set(self.total_file_count.get() + 1);
        self.lib_file_count
            .set(self.lib_file_count.get() + i32::from(is_lib));
    }

    // Go: fileloader.go:968 (*fileLoader).createSyntheticImport (ts#65104)
    pub fn create_synthetic_import(&self, text: &str, file: &SourceFile) -> Node {
        new_synthetic_import(&self.factory, text, file)
    }

    // Go: fileloader.go:982 (*fileLoader).pathForLibFile
    pub fn path_for_lib_file(&self, name: &str) -> Arc<LibFile> {
        if let Some(cached) = self.path_for_lib_file_cache.borrow().get(name) {
            return cached.clone();
        }

        let mut path = combine_paths(&self.default_library_path, &[name]);
        let mut path_key = None;
        let mut replaced = false;
        if !self.opts.skip_module_resolution
            && self
                .opts
                .config
                .compiler_options()
                .lib_replacement
                .is_true()
            && name != "lib.d.ts"
        {
            let library_name = get_library_name_from_lib_file_name(name);
            let resolve_from = get_inferred_library_name_resolve_from(
                self.opts.config.compiler_options(),
                &self.host.get_current_directory(),
                name,
            );
            let (resolution, trace) = self.resolve_library(&library_name, &resolve_from);
            if resolution.is_resolved() {
                path = resolution.resolved_file_name.clone();
                path_key = Some(self.resolved_path(&resolution).clone());
                replaced = true;
            }
            self.path_for_lib_file_resolutions
                .borrow_mut()
                .entry(self.to_path(&resolve_from))
                .or_insert_with(|| {
                    Rc::new(LibResolution {
                        library_name,
                        resolution,
                        trace,
                    })
                });
        }

        self.path_for_lib_file_cache
            .borrow_mut()
            .entry(name.to_string())
            .or_insert_with(|| {
                Arc::new(LibFile {
                    name: name.to_string(),
                    path_key: path_key.unwrap_or_else(|| self.to_path(&path)),
                    path,
                    replaced,
                })
            })
            .clone()
    }

    // Go: fileloader.go:1010 (*fileLoader).resolveLibrary
    pub fn resolve_library(
        &self,
        library_name: &str,
        resolve_from: &str,
    ) -> (Arc<ResolvedModule>, Vec<DiagAndArgs>) {
        let _trace = crate::tracing::push(
            crate::tracing::Phase::Program,
            "resolveLibrary",
            &[("resolveFrom", resolve_from)],
            false,
        );
        if let Some(resolver) = self.resolver().as_default_resolver() {
            resolver.resolve_from_own_directory(&get_directory_path(resolve_from));
        }
        let (resolved, trace, err) = self.resolver().resolve_module_name(
            library_name,
            resolve_from,
            ModuleKind::COMMON_JS,
            None,
        );
        if let Some(err) = err {
            self.note_module_resolution_error(err);
        }
        // PORT: Go returns a nil result from a `create_module_resolver`
        // resolver as is; its callers only ask `IsResolved`, which is false
        // for nil, as for an empty result.
        (
            resolved.unwrap_or_else(|| Arc::new(ResolvedModule::default())),
            trace,
        )
    }

    /// Go `p.moduleResolutionErrorOnce.Do(func() { p.moduleResolutionError = err })`
    /// (ts#64299): keeps the first error.
    fn note_module_resolution_error(&self, err: GoError) {
        let mut module_resolution_error = self.module_resolution_error.borrow_mut();
        if module_resolution_error.is_none() {
            *module_resolution_error = Some(err);
        }
    }

    /// Go `p.resolver`. It is set before any file is loaded.
    fn resolver(&self) -> &dyn Resolver {
        self.resolver
            .as_deref()
            .expect("fileLoader.resolver is set before loading")
    }
}

/// Whether Go `loadSourceFileMetaData` takes the package.json `type` of the
/// scope of `file_name` (fileloader.go:397 to :400): for node16 to nodenext
/// module resolution (not for `.mts`, `.cts`, `.mjs` and `.cjs` files), or
/// for a path under `/node_modules/`.
pub fn package_json_type_applies(
    file_name: &str,
    module_resolution_kind: ModuleResolutionKind,
) -> bool {
    !file_extension_is_one_of(
        file_name,
        &[EXTENSION_MTS, EXTENSION_CTS, EXTENSION_MJS, EXTENSION_CJS],
    ) && ModuleResolutionKind::NODE16 <= module_resolution_kind
        && module_resolution_kind <= ModuleResolutionKind::NODE_NEXT
        || file_name.contains("/node_modules/")
}

/// The body of Go `(*fileLoader).loadSourceFileMetaData` with the loader's
/// resolver and options as parameters, so a parse worker can run it with
/// its own resolver (`files_parser.rs`).
// Go: fileloader.go:397 (*fileLoader).loadSourceFileMetaData
// PORT: the scope is the parts of it that this function reads
// (`PackageScope`). In a resolve-ahead load, the loader takes the scope that
// the workers found, or the scope that it found for the directory before
// (`Caches::package_scope_ahead`).
pub(crate) fn source_file_meta_data(
    resolver: &dyn Resolver,
    options: &CompilerOptions,
    file_name: &str,
) -> SourceFileMetaData {
    let directory = get_directory_path(file_name);
    let find = || PackageScope::of(resolver.get_package_scope_for_path(&directory).as_deref());
    let package_json_scope = resolver
        .as_default_resolver()
        .and_then(|default| {
            let package_jsons = &default.package_json_info_cache;
            default
                .caches
                .package_scope_ahead(&directory, package_jsons, find)
        })
        .unwrap_or_else(find);
    meta_of_package_scope(package_json_scope, options, file_name)
}

/// The metadata of `file_name` in the package scope `package_json_scope`
/// (`source_file_meta_data` after its scope lookup). A parse worker finds
/// the scope of a directory once for all its files (`WorkerResolver::meta`).
// Go: fileloader.go:397 (*fileLoader).loadSourceFileMetaData
pub(crate) fn meta_of_package_scope(
    package_json_scope: Option<PackageScope>,
    options: &CompilerOptions,
    file_name: &str,
) -> SourceFileMetaData {
    let module_resolution_kind = options.get_module_resolution_kind();

    let mut package_json_type = String::new();
    let mut package_json_directory = Arc::default();
    if let Some(scope) = package_json_scope {
        package_json_directory = scope.package_directory;
        if let Some(value) = scope.type_
            && package_json_type_applies(file_name, module_resolution_kind)
        {
            package_json_type = value;
        }
    }

    let implied_node_format = get_implied_node_format_for_file(file_name, &package_json_type);
    SourceFileMetaData {
        package_json_type,
        package_json_directory,
        implied_node_format,
    }
}

/// True when parse workers resolve the imports of the files they parse
/// with `options`: the loader adds resolved files (no `noResolve`), and Go
/// `ResolveModuleName` supports the module resolution kind (the others
/// panic, on the loader too).
pub(crate) fn workers_resolve_imports(options: &CompilerOptions) -> bool {
    let kind = options.get_module_resolution_kind();
    !options.no_resolve.is_true()
        && (kind == ModuleResolutionKind::NODE16
            || kind == ModuleResolutionKind::NODE_NEXT
            || kind == ModuleResolutionKind::BUNDLER)
}

// Go: fileloader.go:1023 getLibraryNameFromLibFileName
pub fn get_library_name_from_lib_file_name(lib_file_name: &str) -> String {
    // Support resolving to lib.dom.d.ts -> @typescript/lib-dom, and
    //                      lib.dom.iterable.d.ts -> @typescript/lib-dom/iterable
    //                      lib.es2015.symbol.wellknown.d.ts -> @typescript/lib-es2015/symbol-wellknown
    let components: Vec<&str> = lib_file_name.split('.').collect();
    let mut path = String::from("@typescript/lib-");
    if components.len() > 1 {
        path.push_str(components[1]);
    }
    let mut i = 2;
    while i < components.len() && !components[i].is_empty() && components[i] != "d" {
        if i == 2 {
            path.push('/');
        } else {
            path.push('-');
        }
        path.push_str(components[i]);
        i += 1;
    }
    path
}

// Go: fileloader.go:1046 getInferredLibraryNameResolveFrom
pub fn get_inferred_library_name_resolve_from(
    options: &CompilerOptions,
    current_directory: &str,
    lib_file_name: &str,
) -> String {
    let containing_directory = if !options.config_file_path.is_empty() {
        get_directory_path(&options.config_file_path)
    } else {
        current_directory.to_string()
    };
    combine_paths(
        &containing_directory,
        &[&format!("__lib_node_modules_lookup_{lib_file_name}__.ts")],
    )
}

// Go: fileloader.go:1050 getModeForTypeReferenceDirectiveInFile (ts#65432)
pub fn get_mode_for_type_reference_directive_in_file(
    ref_: &FileReference,
    file: &SourceFile,
    meta: &SourceFileMetaData,
    options: &CompilerOptions,
) -> ResolutionMode {
    if ref_.resolution_mode != RESOLUTION_MODE_NONE {
        ref_.resolution_mode
    } else {
        get_default_resolution_mode_for_file(file.module_format_file_name(), meta, options)
    }
}

// Go: fileloader.go:1067 getDefaultResolutionModeForFile
// PORT: private, because program.rs has a public
// `get_default_resolution_mode_for_file` (Go program.go) with another shape.
pub(crate) fn get_default_resolution_mode_for_file(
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

// Go: fileloader.go:1075 getModeForUsageLocation
// PORT: private, because program.rs has a public `get_mode_for_usage_location`
// (Go program.go) with another shape. Go `options` can be nil (`None`). The
// node reads are `import_usage`, and the rest is `mode_for_import_usage`:
// a parse worker needs the mode of a synthetic import, which has no node
// there (`WorkerResolver::resolve`).
pub(crate) fn get_mode_for_usage_location(
    file_name: &str,
    meta: &SourceFileMetaData,
    usage: Node,
    options: Option<&CompilerOptions>,
) -> ResolutionMode {
    mode_for_import_usage(import_usage(usage), file_name, meta, options, &mut None)
}

/// What Go `getModeForUsageLocation` reads of a module name node: a
/// resolution-mode override, or the kind of usage that
/// `getEmitSyntaxForUsageLocationWorker` tells apart (`import_usage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImportUsage {
    /// The `resolution-mode` of a type-only import or export, or of an
    /// import type.
    Override(ResolutionMode),
    /// `require(...)`, or `import x = require(...)`.
    Require,
    /// `import(...)`.
    ImportCall,
    /// `import.source(...)` (ts#63915).
    SourcePhaseImportCall,
    /// Any other module name.
    Other,
}

/// The node reads of Go `getModeForUsageLocation` for the module name
/// `usage`, in their order, and those of
/// `getEmitSyntaxForUsageLocationWorker` (`emit_usage`).
// Go: fileloader.go:1075 getModeForUsageLocation
pub(super) fn import_usage(usage: Node) -> ImportUsage {
    let parent = usage.parent();
    if is_import_declaration(parent)
        || parent.kind() == SyntaxKind::JsImportDeclaration
        || is_export_declaration(parent)
        || is_js_doc_import_tag(parent)
    {
        let is_type_only = is_exclusively_type_only_import_or_export(parent);
        if is_type_only {
            // PORT: the Go switch on the parent kind reads `Attributes` of
            // the import declaration, export declaration or JSDoc import tag.
            // `Node::attributes` reads the field of each of these kinds.
            let (override_, ok) = match parent.kind() {
                SyntaxKind::ImportDeclaration
                | SyntaxKind::JsImportDeclaration
                | SyntaxKind::ExportDeclaration
                | SyntaxKind::JsDocImportTag => {
                    parent.attributes().get_resolution_mode_override(None)
                }
                _ => (RESOLUTION_MODE_NONE, false),
            };
            if ok {
                return ImportUsage::Override(override_);
            }
        }
    }
    if is_literal_type_node(parent) && is_import_type_node(parent.parent()) {
        let (override_, ok) = parent
            .parent()
            .attributes()
            .get_resolution_mode_override(None);
        if ok {
            return ImportUsage::Override(override_);
        }
    }
    emit_usage(parent)
}

/// The node reads of Go `getEmitSyntaxForUsageLocationWorker` for a module
/// name whose parent is `parent`.
// Go: fileloader.go:1113 getEmitSyntaxForUsageLocationWorker
fn emit_usage(parent: Node) -> ImportUsage {
    if is_require_call(parent, false /*requireStringLiteralLikeArgument*/)
        || is_external_module_reference(parent) && is_import_equals_declaration(parent.parent())
    {
        return ImportUsage::Require;
    }
    let call = walk_up_parenthesized_expressions(parent);
    if is_import_call(call) {
        // ts#63915
        if is_source_phase_import_call(call) {
            return ImportUsage::SourcePhaseImportCall;
        }
        return ImportUsage::ImportCall;
    }
    ImportUsage::Other
}

/// Go `getModeForUsageLocation` for a module name of `usage` in
/// `file_name`. `file_emit_mode` keeps the file's emit format for the other
/// names of the file (`emit_syntax_for_usage`).
// Go: fileloader.go:1075 getModeForUsageLocation
pub(crate) fn mode_for_import_usage(
    usage: ImportUsage,
    file_name: &str,
    meta: &SourceFileMetaData,
    options: Option<&CompilerOptions>,
    file_emit_mode: &mut Option<ModuleKind>,
) -> ResolutionMode {
    if let ImportUsage::Override(mode) = usage {
        return mode;
    }
    if let Some(options) = options {
        if import_syntax_affects_module_resolution(options) {
            return emit_syntax_for_usage(usage, file_name, meta, options, file_emit_mode);
        }
    }

    RESOLUTION_MODE_NONE
}

/// Whether an import adds its file to the program, as far as the node
/// tells (Go `resolveImportsAndModuleAugmentations`: a JSDoc import of a TS
/// file adds no file).
// Go: fileloader.go (*fileLoader).resolveImportsAndModuleAugmentations, the
// importIndex condition (fileloader.go:934)
pub(super) fn import_adds_file(import: Node) -> bool {
    is_in_js_file(import) || !import.flags().intersects(NodeFlags::JS_DOC)
}

// Go: fileloader.go:1107 importSyntaxAffectsModuleResolution
fn import_syntax_affects_module_resolution(options: &CompilerOptions) -> bool {
    let module_resolution = options.get_module_resolution_kind();
    ModuleResolutionKind::NODE16 <= module_resolution
        && module_resolution <= ModuleResolutionKind::NODE_NEXT
        || options.get_resolve_package_json_exports()
        || options.get_resolve_package_json_imports()
}

// Go: fileloader.go:1113 getEmitSyntaxForUsageLocationWorker
pub(crate) fn get_emit_syntax_for_usage_location_worker(
    file_name: &str,
    meta: &SourceFileMetaData,
    usage: Node,
    options: &CompilerOptions,
) -> ResolutionMode {
    emit_syntax_for_usage(
        emit_usage(usage.parent()),
        file_name,
        meta,
        options,
        &mut None,
    )
}

/// Go `getEmitSyntaxForUsageLocationWorker` for a module name of `usage`
/// (`emit_usage`). `file_emit_mode` keeps Go `GetEmitModuleFormatOfFileWorker`
/// of the file, which reads only the file name, the options and the
/// metadata, for the other names of the file.
// Go: fileloader.go:1113 getEmitSyntaxForUsageLocationWorker
fn emit_syntax_for_usage(
    usage: ImportUsage,
    file_name: &str,
    meta: &SourceFileMetaData,
    options: &CompilerOptions,
    file_emit_mode: &mut Option<ModuleKind>,
) -> ResolutionMode {
    if usage == ImportUsage::Require {
        return ModuleKind::COMMON_JS;
    }
    let file_emit_mode = *file_emit_mode
        .get_or_insert_with(|| get_emit_module_format_of_file_worker(file_name, options, meta));
    // ts#63915: `import.source(...)` is ESNext syntax (fileloader.go:1092).
    if usage == ImportUsage::SourcePhaseImportCall {
        return ModuleKind::ES_NEXT;
    }
    if usage == ImportUsage::ImportCall {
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
    } else if file_emit_mode.is_non_node_esm() || file_emit_mode == ModuleKind::PRESERVE {
        return ModuleKind::ES_NEXT;
    }
    ModuleKind::NONE
}

/// The reference to the file of a type reference directive.
fn sub_task_of_type_reference(
    resolved: &ResolvedTypeReferenceDirective,
    include_reason: FileIncludeReason,
) -> SubTask {
    SubTask {
        increase_depth: resolved.is_external_library_import,
        // A package id comes with a module (`SubTask::package`).
        package: (!resolved.package_id.name.is_empty()).then(|| {
            Arc::new(ResolvedModule {
                package_id: resolved.package_id.clone(),
                ..ResolvedModule::default()
            })
        }),
        ..SubTask::new(
            &resolved.resolved_file_name,
            &resolved.resolved_path,
            include_reason,
        )
    }
}

// Go: fileloader.go:974 newSyntheticImport (ts#65104)
pub(crate) fn new_synthetic_import(factory: &NodeFactory, text: &str, file: &SourceFile) -> Node {
    let module_reference = factory.new_string_literal(text, TokenFlags::NONE);
    let import_decl =
        factory.new_import_declaration(ModifierList::NIL, Node::NIL, module_reference, Node::NIL);
    set_node_parent(module_reference, import_decl);
    set_node_parent(import_decl, file.root);
    module_reference
}

/// The synthetic imports of a file (Go `resolveImportsAndModuleAugmentations`,
/// before its imports): `tslib` for `importHelpers`, then the JSX runtime
/// import. The parse worker of the file resolves them too (`FileLoad`).
// Go: fileloader.go:835 to :858 (resolveImportsAndModuleAugmentations)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyntheticImports {
    /// The file gets the `tslib` import (`EXTERNAL_HELPERS_MODULE_NAME_TEXT`).
    pub helpers: bool,
    /// The JSX runtime import, or empty.
    pub jsx: String,
}

impl SyntheticImports {
    /// The synthetic imports of `file` with the options of the file
    /// (with its project reference redirect).
    pub(crate) fn of(file: &SourceFileInfo, options_for_file: &CompilerOptions) -> Self {
        let is_java_script_file = file.is_js();
        let is_external_module_file = file.external_module_indicator.is_some();
        let helpers = (is_java_script_file
            || (!file.is_declaration_file
                && (options_for_file.get_isolated_modules() || is_external_module_file)))
            && options_for_file.import_helpers.is_true();
        let jsx = if is_java_script_file || file.script_kind == ScriptKind::TSX {
            get_jsx_runtime_import(
                &get_jsx_implicit_import_base(options_for_file, file),
                options_for_file,
            )
        } else {
            String::new()
        };
        SyntheticImports { helpers, jsx }
    }

    /// The kind of the import `index` of an include reason: those of the
    /// synthetic imports are less than 0, in the order of `names`.
    pub(crate) fn kind_of(&self, index: i32) -> SyntheticImportKind {
        if index >= 0 {
            SyntheticImportKind::None
        } else if self.helpers && index == -(self.names().count() as i32) {
            SyntheticImportKind::Helpers
        } else {
            SyntheticImportKind::JsxRuntime
        }
    }

    /// The module names, in their order.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.helpers
            .then_some(EXTERNAL_HELPERS_MODULE_NAME_TEXT)
            .into_iter()
            .chain((!self.jsx.is_empty()).then_some(self.jsx.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::files_parser::{
        LOADS_TAKEN, early_pools_taken, set_load_prep, start_default_lib_prefetch,
    };
    use super::*;
    use crate::frontend::bundled;
    use crate::frontend::module::cache::set_answer_wait;
    use crate::frontend::tsoptions::{ParseConfigHost, get_parsed_command_line_of_config_file};
    use crate::frontend::vfs::osvfs_fs;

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

    /// Writes `files` (path, text) and a tsconfig.json with `tsconfig` to a
    /// temp dir, loads the program and returns its file names in program
    /// order: paths relative to the dir, or the base name for a lib file.
    fn program_file_names(label: &str, tsconfig: &str, files: &[(&str, &str)]) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!(
            "ts_goport_file_loader_{label}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("tsconfig.json"), tsconfig).unwrap();
        let cwd = dir.to_string_lossy().replace('\\', "/");
        let fs = bundled::wrap_fs(osvfs_fs());
        let sys = System {
            fs: fs.clone(),
            current_directory: cwd.clone(),
        };
        let (config, errors) = get_parsed_command_line_of_config_file(
            &format!("{cwd}/tsconfig.json"),
            None,
            None,
            &sys,
            None,
        );
        assert!(errors.is_empty());
        let host = new_cached_fs_compiler_host(&cwd, fs, &bundled::lib_path(), None, None, None);
        let processed = process_all_program_files_of(
            ProgramOptions {
                host,
                config: Rc::new(config.unwrap()),
                use_source_of_project_reference: false,
                single_threaded: Tristate::True,
                typings_location: String::new(),
                project_name: String::new(),
                create_module_resolver: None,
                skip_module_resolution: false,
            },
            true,
        );
        let _ = std::fs::remove_dir_all(&dir);
        let prefix = format!("{cwd}/");
        processed
            .files
            .iter()
            .map(|file| match file.file_name().strip_prefix(&prefix) {
                Some(relative) => relative.to_string(),
                None => get_base_file_name(file.file_name()),
            })
            .collect()
    }

    /// Writes `files` and a tsconfig.json with `tsconfig` to a temp dir,
    /// loads the program with parse workers (not single threaded), and
    /// returns what the load found (`load_text`).
    fn parallel_load(label: &str, tsconfig: &str, files: &[(&str, &str)]) -> String {
        load_text(label, tsconfig, files, false, None)
    }

    /// Writes `files` and a tsconfig.json with `tsconfig` to a temp dir,
    /// loads the program, and returns what the load found, as text: the
    /// files in program order, the metadata, module and type reference
    /// resolutions (in map order) and include reasons of each file, the
    /// synthetic imports, the processing diagnostics, the missing files,
    /// the package.json entries of the resolver and the host traces. With `early_lib`, an
    /// early pool with that default lib path starts on the root files after
    /// the config parse, as in tsc (`start_default_lib_prefetch`).
    fn load_text(
        label: &str,
        tsconfig: &str,
        files: &[(&str, &str)],
        single_threaded: bool,
        early_lib: Option<&str>,
    ) -> String {
        use std::fmt::Write as _;
        let dir = std::env::temp_dir().join(format!(
            "ts_goport_file_loader_{label}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("tsconfig.json"), tsconfig).unwrap();
        let cwd = dir.to_string_lossy().replace('\\', "/");
        // Taken while the dir exists: the real path of a removed dir is the
        // path itself.
        let real = osvfs_fs().realpath(&cwd);
        let fs = bundled::wrap_fs(osvfs_fs());
        let sys = System {
            fs: fs.clone(),
            current_directory: cwd.clone(),
        };
        let (config, errors) = get_parsed_command_line_of_config_file(
            &format!("{cwd}/tsconfig.json"),
            None,
            None,
            &sys,
            None,
        );
        assert!(errors.is_empty());
        let config = config.unwrap();
        if let Some(early_lib) = early_lib {
            start_default_lib_prefetch(
                &config,
                &cwd,
                fs.use_case_sensitive_file_names(),
                early_lib,
                true,
            );
        }
        let traces: Rc<RefCell<Vec<(u32, Vec<String>)>>> = Rc::default();
        let trace: TraceFn = {
            let traces = traces.clone();
            Rc::new(move |message: &'static Message, args: Vec<String>| {
                traces.borrow_mut().push((message.code(), args));
            })
        };
        let host =
            new_cached_fs_compiler_host(&cwd, fs, &bundled::lib_path(), None, Some(trace), None);
        let processed = process_all_program_files_of(
            ProgramOptions {
                host,
                config: Rc::new(config),
                use_source_of_project_reference: false,
                single_threaded: if single_threaded {
                    Tristate::True
                } else {
                    Tristate::False
                },
                typings_location: String::new(),
                project_name: String::new(),
                create_module_resolver: None,
                skip_module_resolution: false,
            },
            single_threaded,
        );
        let _ = std::fs::remove_dir_all(&dir);
        let mut out = String::new();
        // The include reasons name files by path (Go `tspath.Path`), which
        // is in lower case on a case-insensitive file system (macOS).
        let case_sensitive = osvfs_fs().use_case_sensitive_file_names();
        let cwd_path = to_path(&cwd, "", case_sensitive).as_str();
        // A node_modules file is named by its real path (Go
        // `resolutionState.realPath`, module/resolver.go:1859). On macOS the
        // temp dir is under /var, a symlink to /private/var, and the real
        // path contains the plain one, so it is replaced first.
        let real_path = to_path(&real, "", case_sensitive).as_str();
        let name = |file_name: &str| {
            file_name
                .replace(&real, "<dir>")
                .replace(real_path, "<dir>")
                .replace(&cwd, "<dir>")
                .replace(cwd_path, "<dir>")
        };
        for file in processed.files.iter() {
            let path = file.path();
            writeln!(out, "file {}", name(file.file_name())).unwrap();
            let meta = format!("{:?}", processed.source_file_meta_datas.get(path));
            writeln!(out, "  meta {}", name(&meta)).unwrap();
            for (key, resolved) in processed.resolved_modules.get(path).into_iter().flatten() {
                writeln!(
                    out,
                    "  module {:?} {:?} -> {} {:?} external {} package {}",
                    key.name,
                    key.mode,
                    name(&resolved.resolved_file_name),
                    resolved.extension,
                    resolved.is_external_library_import,
                    resolved.package_id.string(),
                )
                .unwrap();
            }
            for (key, resolved) in processed
                .type_resolutions_in_file
                .get(path)
                .into_iter()
                .flatten()
            {
                writeln!(
                    out,
                    "  type {:?} {:?} -> {}",
                    key.name,
                    key.mode,
                    name(&resolved.resolved_file_name)
                )
                .unwrap();
            }
            for reason in processed
                .include_processor
                .file_include_reasons
                .get(path)
                .into_iter()
                .flatten()
            {
                let data = match &reason.data {
                    FileIncludeData::ReferencedFile(data) => format!(
                        "{} #{} synthetic {}",
                        name(&data.file),
                        data.index,
                        data.synthetic != SyntheticImportKind::None
                    ),
                    other => format!("{other:?}"),
                };
                writeln!(out, "  reason {:?} {data}", reason.kind).unwrap();
            }
            let jsx = processed
                .jsx_runtime_import_specifiers
                .as_ref()
                .and_then(|map| map.get(path))
                .map(|jsx| jsx.module_reference.clone());
            let helpers = processed
                .import_helpers_import_specifiers
                .as_ref()
                .is_some_and(|map| map.contains_key(path));
            writeln!(out, "  jsx {jsx:?} helpers {helpers}").unwrap();
        }
        for diagnostic in &processed.include_processor.processing_diagnostics {
            writeln!(out, "processing diagnostic {:?}", diagnostic.kind.0).unwrap();
        }
        writeln!(out, "missing {:?}", processed.missing_files).unwrap();
        let mut package_jsons = Vec::new();
        if let Some(resolver) = processed
            .resolver
            .as_ref()
            .and_then(|resolver| resolver.as_default_resolver())
        {
            resolver.package_json_cache_entries(&resolver.resolution_data, |_, entry| {
                package_jsons.push(format!(
                    "{} {} {}",
                    name(entry.package_directory),
                    entry.directory_exists,
                    entry.exists
                ));
                true
            });
        }
        crate::gostd::slices::stable_sort_by(&mut package_jsons, Ord::cmp);
        package_jsons.dedup();
        writeln!(out, "package.json {package_jsons:?}").unwrap();
        for (code, args) in traces.borrow().iter() {
            let args: Vec<String> = args.iter().map(|arg| name(arg)).collect();
            writeln!(out, "trace TS{code} {args:?}").unwrap();
        }
        out
    }

    // loadpar1: the parse workers resolve each file's synthetic imports and
    // imports for the loader (`FileLoad`). A load that takes their answers
    // finds what a load that resolves every name itself finds, in the same
    // order: node16 modes from package.json `type`, `.cts` and `.mts`,
    // `require`, `import()` (another mode than the worker's), type-only
    // imports with `resolution-mode`, JSDoc imports in TS and JS files,
    // `importHelpers`, the JSX runtime import, `/// <reference types>` and
    // a module augmentation.
    #[test]
    fn worker_prep_gives_the_same_load() {
        let tsconfig = r#"{ "compilerOptions": { "module": "node16", "allowJs": true,
             "checkJs": true, "importHelpers": true, "jsx": "react-jsx", "types": [],
             "noEmit": true }, "include": ["src"] }"#;
        let files = [
            ("package.json", r#"{ "name": "app", "type": "commonjs" }"#),
            ("src/esm/package.json", r#"{ "type": "module" }"#),
            (
                "src/esm/a.ts",
                r#"import { b } from "../b.js";
import type { T } from "lib" with { "resolution-mode": "require" };
import { e } from "lib";
export const a = b + e;
export type U = T;
export const later = () => import("../c.cjs");
"#,
            ),
            (
                "src/b.ts",
                r#"/// <reference types="node-ish" />
import x = require("./c.cjs");
import { e } from "lib";
export const b: number = x.c + e;
export const lazy = () => import("lib");
declare module "lib" { export const extra: number; }
"#,
            ),
            ("src/c.cts", "export const c = 1;\n"),
            (
                "src/d.mts",
                "import { e } from \"lib\";\nexport const d = e;\n",
            ),
            (
                "src/j.js",
                r#"/** @import { T } from "lib" */
const { c } = require("./c.cjs");
/** @type {T} */
export const j = c;
"#,
            ),
            (
                "src/k.ts",
                "/** @import { T } from \"./c.cjs\" */\nexport const k = 1;\n",
            ),
            ("src/v.tsx", "export const v = <div />;\n"),
            (
                "node_modules/lib/package.json",
                r#"{ "name": "lib", "version": "1.0.0",
                   "exports": { ".": { "import": "./esm.d.mts", "require": "./cjs.d.cts" } } }"#,
            ),
            (
                "node_modules/lib/esm.d.mts",
                "export declare const e: number;\nexport type T = string;\n",
            ),
            (
                "node_modules/lib/cjs.d.cts",
                "export declare const e: number;\nexport type T = number;\n",
            ),
            (
                "node_modules/tslib/package.json",
                r#"{ "name": "tslib", "version": "2.0.0", "types": "tslib.d.ts" }"#,
            ),
            (
                "node_modules/tslib/tslib.d.ts",
                "export declare function __assign(t: any): any;\n",
            ),
            (
                "node_modules/react/package.json",
                r#"{ "name": "react", "version": "18.0.0",
                   "exports": { "./jsx-runtime": { "types": "./jsx-runtime.d.ts" } } }"#,
            ),
            (
                "node_modules/react/jsx-runtime.d.ts",
                r#"export declare function jsx(): any;
export declare namespace JSX { interface IntrinsicElements { [name: string]: any } }
"#,
            ),
            (
                "node_modules/@types/node-ish/package.json",
                r#"{ "name": "@types/node-ish", "version": "1.0.0", "types": "index.d.ts" }"#,
            ),
            (
                "node_modules/@types/node-ish/index.d.ts",
                "declare var nodeIsh: number;\n",
            ),
        ];
        set_load_prep(Some(true));
        take_loads();
        let with_prep = parallel_load("prep_on", tsconfig, &files);
        let taken = take_loads();
        set_load_prep(Some(false));
        let without_prep = parallel_load("prep_off", tsconfig, &files);
        set_load_prep(None);
        assert_eq!(with_prep, without_prep);
        assert!(with_prep.contains(r#"module "lib""#), "{with_prep}");
        // With no parse workers (one CPU, or `GOPORT_PARSE_THREADS=0`) the
        // loader resolves every name itself.
        if super::super::files_parser::parse_workers_enabled() {
            assert!(!taken.is_empty(), "no load taken:\n{with_prep}");
        }
    }

    /// The worker loads that this thread took since the last call: the file
    /// name, and whether the load was complete.
    fn take_loads() -> Vec<(String, bool)> {
        LOADS_TAKEN.with(|loads| std::mem::take(&mut *loads.borrow_mut()))
    }

    // The order of the references decides these programs (`FilesParser`): a
    // file that the depth limit drops in one place only, a file with two
    // package ids, and the output of a project reference that has more
    // references. Go gives other answers from run to run. Each load here gives
    // the one of `--singleThreaded`: these files, with so many include reasons.
    #[test]
    fn each_load_gives_the_program_of_a_single_threaded_load() {
        let index_d_ts = r#"{ "name": "pkg", "version": "1.0.0", "types": "index.d.ts" }"#;
        let inner = r#"{ "name": "inner", "version": "1.0.0", "types": "index.d.ts" }"#;
        let class = "export declare class C { private x: number; }";
        let reference = r#"{ "compilerOptions": { "composite": true, "outDir": "dist",
            "rootDir": ".", "noLib": true, "types": [] }, "files": ["index.ts", "two.ts"] }"#;
        let a_and_reference = r#"{ "compilerOptions": { "noLib": true, "types": [] },
            "references": [{ "path": "./ref" }], "files": ["a.ts"] }"#;
        let all_and_reference = r#"{ "compilerOptions": { "noLib": true, "types": [] },
            "references": [{ "path": "./ref" }] }"#;
        let root = r#"{ "compilerOptions": { "allowJs": true, "noLib": true, "types": [] },
            "files": ["a.ts"] }"#;
        type Program<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [(&'a str, usize)]);
        let programs: [Program; 5] = [
            (
                root,
                &[
                    ("a.ts", "import 'pkg'; import 'other/impl.js';"),
                    ("node_modules/other/impl.js", "require('./dep');"),
                    ("node_modules/other/dep.d.ts", "declare const dep: 1;"),
                    ("node_modules/pkg/package.json", index_d_ts),
                    (
                        "node_modules/pkg/index.d.ts",
                        "/// <reference path='../other/impl.js' />",
                    ),
                ],
                // The references of `impl.js` never start.
                &[
                    ("node_modules/other/impl.js", 2),
                    ("node_modules/pkg/index.d.ts", 1),
                    ("a.ts", 1),
                ],
            ),
            (
                root,
                &[
                    ("a.ts", "import 'pkg';"),
                    ("node_modules/pkg/package.json", index_d_ts),
                    (
                        "node_modules/pkg/index.d.ts",
                        "import './impl.js'; import './other';",
                    ),
                    (
                        "node_modules/pkg/other.d.ts",
                        "/// <reference path='./impl.js' />",
                    ),
                    ("node_modules/pkg/impl.js", "require('./dep');"),
                    ("node_modules/pkg/dep.d.ts", "export declare const d: 1;"),
                ],
                &[
                    ("node_modules/pkg/dep.d.ts", 1),
                    ("node_modules/pkg/impl.js", 2),
                    ("node_modules/pkg/other.d.ts", 1),
                    ("node_modules/pkg/index.d.ts", 1),
                    ("a.ts", 1),
                ],
            ),
            (
                root,
                &[
                    (
                        "a.ts",
                        "import 'pkg/sub/index'; import 'pkg/sub'; import 'other';",
                    ),
                    ("node_modules/pkg/package.json", index_d_ts),
                    ("node_modules/pkg/sub/package.json", inner),
                    ("node_modules/pkg/sub/index.d.ts", class),
                    ("node_modules/other/index.d.ts", "import 'inner';"),
                    ("node_modules/other/node_modules/inner/package.json", inner),
                    ("node_modules/other/node_modules/inner/index.d.ts", class),
                ],
                // The second `inner` is the first one: `pkg/sub` gave the id.
                &[
                    ("node_modules/pkg/sub/index.d.ts", 2),
                    ("node_modules/other/index.d.ts", 1),
                    ("a.ts", 1),
                ],
            ),
            (
                a_and_reference,
                &[
                    ("a.ts", "import './c'; import './ref/index';"),
                    ("c.ts", "import './d';"),
                    ("d.ts", "import './e'; import './ref/two';"),
                    ("e.ts", "import './ref/two';"),
                    ("ref/tsconfig.json", reference),
                    ("ref/index.ts", "export * from './two';"),
                    ("ref/two.ts", "export const two = 2;"),
                    ("ref/dist/index.d.ts", "export * from './two';"),
                    ("ref/dist/two.d.ts", "export declare const two = 2;"),
                ],
                &[
                    ("ref/dist/two.d.ts", 3),
                    ("e.ts", 1),
                    ("d.ts", 1),
                    ("c.ts", 1),
                    ("ref/dist/index.d.ts", 1),
                    ("a.ts", 1),
                ],
            ),
            (
                all_and_reference,
                &[
                    ("ref/tsconfig.json", reference),
                    ("ref/index.ts", "export * from './two';"),
                    ("ref/two.ts", "export const two = 2;"),
                    ("ref/dist/index.d.ts", "export * from './two';"),
                    ("ref/dist/two.d.ts", "export declare const two = 2;"),
                ],
                &[("ref/dist/two.d.ts", 2), ("ref/dist/index.d.ts", 2)],
            ),
        ];
        for (index, (tsconfig, files, expected)) in programs.iter().enumerate() {
            let label = format!("order_{index}");
            let single_threaded = load_text(&label, tsconfig, files, true, None);
            let mut found: Vec<(&str, usize)> = Vec::new();
            for line in single_threaded.lines() {
                if let Some(name) = line.strip_prefix("file <dir>/") {
                    found.push((name, 0));
                } else if line.starts_with("  reason ") {
                    found.last_mut().unwrap().1 += 1;
                }
            }
            assert_eq!(found, *expected, "{single_threaded}");
            for _ in 0..4 {
                assert_eq!(
                    parallel_load(&label, tsconfig, files),
                    single_threaded,
                    "program {index}"
                );
            }
        }
    }

    // The parse workers read the import names, usages and flags of each parse,
    // resolve each import with the mode of its usage, and make the references
    // of the file (`FileLoad`). A load that takes them finds what a load that
    // makes them itself finds: mixed modes in one file (`require`,
    // `import()`, `import type` with `resolution-mode` both ways, `export ..
    // from`) in node16 CJS and ESM files, JSDoc imports in TS and JS files, a
    // source phase import, synthetic imports, a module augmentation, `.tsx`
    // and `.json` answers, an ambient module name (ts#64491) and a name
    // imported twice. The loader makes the load of a file with a JS answer
    // (l.ts).
    #[test]
    fn worker_names_give_the_same_load() {
        let tsconfig = r#"{ "compilerOptions": { "module": "nodenext", "allowJs": true,
             "checkJs": true, "importHelpers": true, "jsx": "react-jsx", "types": [],
             "resolveJsonModule": true, "noEmit": true }, "include": ["src"] }"#;
        let files = [
            ("package.json", r#"{ "name": "app", "type": "commonjs" }"#),
            ("src/esm/package.json", r#"{ "type": "module" }"#),
            (
                "src/esm/a.ts",
                r#"import { b } from "../b.js";
import type { T } from "lib" with { "resolution-mode": "require" };
import type { T as U } from "lib" with { "resolution-mode": "import" };
export { e } from "lib";
import source wasm from "./m.wasm";
export const a = b;
export type V = T | U;
export const later = () => import("../c.cjs");
export const viaRequire: typeof import("lib", { with: { "resolution-mode": "require" } }) = null!;
"#,
            ),
            (
                "src/b.ts",
                r#"import x = require("./c.cjs");
import { e } from "lib";
export * from "./d.mjs";
import data = require("./data.json");
import { w } from "./w.js";
export const b: number = x.c + e + data.x + w;
export const lazy = () => import("lib");
export const v = <div />;
declare module "lib" { export const extra: number; }
"#,
            ),
            (
                "src/c.cts",
                "export const c = 1;\nexport const lazy = () => import(\"lib\");\n",
            ),
            (
                "src/d.mts",
                "import { e } from \"lib\";\nexport { e as e2 } from \"lib\";\nexport const d = e;\n",
            ),
            ("src/data.json", "{ \"x\": 1 }\n"),
            (
                "src/w.tsx",
                "export const w = 1;\nexport const div = <div />;\n",
            ),
            (
                "src/l.ts",
                "import { j } from \"./j.js\";\nexport const l = j;\n",
            ),
            (
                "src/amb.d.ts",
                r#"declare module "amb" { export const x: number; }
declare module "user" { import { x } from "amb"; export const y: typeof x; }
"#,
            ),
            (
                "src/j.js",
                r#"/** @import { T } from "lib" */
const { c } = require("./c.cjs");
/** @type {T} */
export const j = c;
"#,
            ),
            (
                "src/k.ts",
                "/** @import { T } from \"./c.cjs\" */\nexport const k = 1;\n",
            ),
            (
                "node_modules/lib/package.json",
                r#"{ "name": "lib", "version": "1.0.0",
                   "exports": { ".": { "import": "./esm.d.mts", "require": "./cjs.d.cts" } } }"#,
            ),
            (
                "node_modules/lib/esm.d.mts",
                "export declare const e: number;\nexport type T = string;\n",
            ),
            (
                "node_modules/lib/cjs.d.cts",
                "export declare const e: number;\nexport type T = number;\n",
            ),
            (
                "node_modules/tslib/package.json",
                r#"{ "name": "tslib", "version": "2.0.0", "types": "tslib.d.ts" }"#,
            ),
            (
                "node_modules/tslib/tslib.d.ts",
                "export declare function __assign(t: any): any;\n",
            ),
            (
                "node_modules/react/package.json",
                r#"{ "name": "react", "version": "18.0.0",
                   "exports": { "./jsx-runtime": { "types": "./jsx-runtime.d.ts" } } }"#,
            ),
            (
                "node_modules/react/jsx-runtime.d.ts",
                r#"export declare function jsx(): any;
export declare namespace JSX { interface IntrinsicElements { [name: string]: any } }
"#,
            ),
        ];
        // With no parse workers the loader reads every file itself.
        let workers = super::super::files_parser::parse_workers_enabled();
        set_load_prep(Some(true));
        take_loads();
        let with_names = parallel_load("names_on", tsconfig, &files);
        let taken = take_loads();
        set_load_prep(Some(false));
        let without_prep = parallel_load("names_prep_off", tsconfig, &files);
        set_load_prep(None);
        assert_eq!(with_names, without_prep);
        assert!(
            with_names.contains(r#"module "lib" ModuleKind(1)"#),
            "{with_names}"
        );
        for target in ["src/data.json", "src/w.tsx", "src/j.js"] {
            assert!(
                with_names.contains(&format!("file <dir>/{target}")),
                "{with_names}"
            );
        }
        assert!(with_names.contains(r#"module "amb""#), "{with_names}");
        assert!(
            with_names.contains(r#"module "lib" ModuleKind(99)"#),
            "{with_names}"
        );
        if workers {
            for (file, complete) in [
                ("/src/esm/a.ts", true),
                ("/src/b.ts", true),
                ("/src/amb.d.ts", true),
                ("/src/l.ts", false),
            ] {
                assert!(
                    taken
                        .iter()
                        .any(|(name, taken)| name.ends_with(file) && *taken == complete),
                    "{file}: {taken:?}"
                );
            }
        }
    }

    // parload2: an early pool parses the root files and resolves their
    // names before the loader exists (`start_default_lib_prefetch` with
    // roots), with the shared resolution cache that the loader then takes
    // (`early_shared_resolution`): node16 ESM and CJS files, a script file
    // (its parse reads the module indicator options), a package with
    // `import` and `require` conditions and an automatic type directive.
    // The load finds what a load without the early pool finds, and what a
    // single threaded load finds.
    #[test]
    fn early_root_jobs_give_the_same_load() {
        let tsconfig = r#"{ "compilerOptions": { "module": "node16",
             "types": ["node-ish"], "noEmit": true }, "include": ["src"] }"#;
        let files = [
            ("package.json", r#"{ "name": "app", "type": "module" }"#),
            (
                "src/a.ts",
                "import { b } from \"./b.js\";\nimport { e } from \"lib\";\nexport const a = b + e;\n",
            ),
            ("src/b.ts", "export const b = 1;\n"),
            (
                "src/c.cts",
                "import lib = require(\"lib\");\nexport const c = lib.e;\n",
            ),
            ("src/g.ts", "declare var g: number;\n"),
            (
                "node_modules/lib/package.json",
                r#"{ "name": "lib", "version": "1.0.0",
                   "exports": { ".": { "import": "./esm.d.mts", "require": "./cjs.d.cts" } } }"#,
            ),
            (
                "node_modules/lib/esm.d.mts",
                "export declare const e: number;\n",
            ),
            (
                "node_modules/lib/cjs.d.cts",
                "export declare const e: number;\n",
            ),
            (
                "node_modules/@types/node-ish/package.json",
                r#"{ "name": "@types/node-ish", "version": "1.0.0",
                   "exports": { ".": { "import": "./esm.d.mts", "require": "./index.d.ts" } } }"#,
            ),
            (
                "node_modules/@types/node-ish/index.d.ts",
                "declare var nodeIsh: number;\n",
            ),
            (
                "node_modules/@types/node-ish/esm.d.mts",
                "export declare const nodeIsh: number;\n",
            ),
        ];
        let single = load_text("early_st", tsconfig, &files, true, None);
        assert_eq!(parallel_load("early_off", tsconfig, &files), single);
        let before = early_pools_taken();
        let early = load_text(
            "early_on",
            tsconfig,
            &files,
            false,
            Some(&bundled::lib_path()),
        );
        assert_eq!(early, single);
        for name in [
            "lib/cjs.d.cts",
            "lib/esm.d.mts",
            "@types/node-ish/index.d.ts",
        ] {
            assert!(
                single.contains(&format!("file <dir>/node_modules/{name}")),
                "{single}"
            );
        }
        if super::super::files_parser::parse_workers_enabled() {
            assert_eq!(early_pools_taken() - before, 1);
        }
        // An early pool with another default lib path (`PrefetchConfig`)
        // gives the loader no cache: `FilesParser::parse` does not take
        // that pool, and its workers would write the loader's cache after
        // the load.
        let before = early_pools_taken();
        let other = load_text(
            "early_other_lib",
            tsconfig,
            &files,
            false,
            Some("/no/such/lib/dir"),
        );
        assert_eq!(other, single);
        assert_eq!(early_pools_taken() - before, 0);
    }

    /// A program with a project reference (`lib`) that it loads by the
    /// output `.d.ts` files (Go `getParseFileRedirect`, a program that does
    /// not use the sources of its references). The names in `lib/out` and
    /// in `lib/src/types.d.ts` (a source with no output) resolve with the
    /// options of `lib/tsconfig.json`, from their source files (Go
    /// `getRedirectForResolution`): its `paths` find `@lib/helper`, and its
    /// custom condition finds `dep/lib.d.ts`. `src/a.ts` resolves `dep`
    /// with the root options, to `dep/index.d.ts`.
    const REFERENCE_TSCONFIG: &str = r#"{ "compilerOptions": { "module": "esnext",
         "moduleResolution": "bundler", "types": [], "noEmit": true },
         "include": ["src"], "references": [{ "path": "./lib" }] }"#;
    const REFERENCE_FILES: [(&str, &str); 10] = [
        (
            "lib/tsconfig.json",
            r#"{ "compilerOptions": { "composite": true, "module": "esnext",
                 "moduleResolution": "bundler", "types": [], "rootDir": "src",
                 "outDir": "out", "paths": { "@lib/*": ["./src/*"] },
                 "customConditions": ["lib"] }, "include": ["src"] }"#,
        ),
        (
            "lib/src/index.ts",
            "export { h } from \"@lib/helper\";\nexport const x = 1;\n",
        ),
        ("lib/src/helper.ts", "export const h = 2;\n"),
        (
            "lib/src/types.d.ts",
            "import type { Dep } from \"dep\";\nimport type { h } from \"@lib/helper\";\nexport type T = Dep | typeof h;\n",
        ),
        (
            "lib/out/index.d.ts",
            "export { h } from \"@lib/helper\";\nexport declare const x = 1;\n",
        ),
        (
            "lib/out/helper.d.ts",
            "import type { Dep } from \"dep\";\nexport declare const h: Dep;\n",
        ),
        (
            "node_modules/dep/package.json",
            r#"{ "name": "dep", "version": "1.0.0",
               "exports": { ".": { "lib": "./lib.d.ts", "types": "./index.d.ts" } } }"#,
        ),
        ("node_modules/dep/lib.d.ts", "export type Dep = \"lib\";\n"),
        (
            "node_modules/dep/index.d.ts",
            "export type Dep = \"root\";\n",
        ),
        (
            "src/a.ts",
            r#"import { x, h } from "../lib/src/index";
import type { T } from "../lib/src/types";
import type { Dep } from "dep";
export const a: T | Dep | number = x + (h as never);
"#,
        ),
    ];

    // loadcrit2: with project references, the parse workers resolve each
    // file of a reference with the reference's options, from its source
    // file, as the loader does (Go `getRedirectForResolution`,
    // fileloader.go:833): the output `.d.ts` files and a `.d.ts` source.
    // The loader takes their loads (`FileLoad::redirect`), and the load finds
    // what a load that resolves every name itself finds, and what a single
    // threaded load finds.
    #[test]
    fn workers_resolve_with_the_reference_redirect_of_the_loader() {
        let load = |label: &str, prep: bool, single_threaded: bool| {
            set_load_prep(Some(prep));
            let text = load_text(
                label,
                REFERENCE_TSCONFIG,
                &REFERENCE_FILES,
                single_threaded,
                None,
            );
            set_load_prep(None);
            text
        };
        let single = load("refs_st", false, true);
        assert_eq!(load("refs_prep_off", false, false), single);
        for name in [
            "lib/out/index.d.ts",
            "lib/out/helper.d.ts",
            "lib/src/types.d.ts",
        ] {
            assert!(single.contains(&format!("file <dir>/{name}")), "{single}");
        }
        for target in ["dep/lib.d.ts", "dep/index.d.ts"] {
            assert!(
                single.contains(&format!("-> <dir>/node_modules/{target} ")),
                "{single}"
            );
        }
        take_loads();
        assert_eq!(load("refs_prep_on", true, false), single);
        let taken = take_loads();
        if super::super::files_parser::parse_workers_enabled() {
            for file in [
                "/lib/out/index.d.ts",
                "/lib/out/helper.d.ts",
                "/lib/src/types.d.ts",
            ] {
                assert!(
                    taken
                        .iter()
                        .any(|(name, complete)| name.ends_with(file) && *complete),
                    "{file}: {taken:?}"
                );
            }
        }
    }

    // loadpar3b (go-note-check R1): a project reference's own
    // `traceResolution` traces the ambient module names of its files: Go
    // reads the options of the file's redirect (fileloader.go:888). The
    // root options do not trace, so the workers resolve for the loader; the
    // loader makes the load of such a file and writes the trace.
    #[test]
    fn reference_trace_keeps_the_ambient_module_trace() {
        const AMBIENT: &str = r#"declare module "amb" { export const x: number; }
declare module "user" { import { x } from "amb"; export const y: typeof x; }
"#;
        let lib_tsconfig = REFERENCE_FILES[0].1.replace(
            r#""composite": true,"#,
            r#""composite": true, "traceResolution": true,"#,
        );
        let mut files = REFERENCE_FILES.to_vec();
        files[0].1 = &lib_tsconfig;
        files.extend([
            ("lib/src/amb.ts", AMBIENT),
            ("lib/out/amb.d.ts", AMBIENT),
            ("src/z.ts", "import \"../lib/src/amb\";\nexport {};\n"),
        ]);
        let load = |label: &str, prep: bool, single_threaded: bool| {
            set_load_prep(Some(prep));
            let text = load_text(label, REFERENCE_TSCONFIG, &files, single_threaded, None);
            set_load_prep(None);
            text
        };
        let single = load("ambient_trace_st", false, true);
        let trace = format!(
            "trace TS{} [\"amb\", \"<dir>/lib/out/amb.d.ts\"]",
            diag::Module_0_was_resolved_as_locally_declared_ambient_module_in_file_1.code()
        );
        assert!(single.contains(&trace), "{single}");
        take_loads();
        assert_eq!(load("ambient_trace_prep_on", true, false), single);
        let taken = take_loads();
        assert!(
            !taken
                .iter()
                .any(|(name, complete)| name.ends_with("/lib/out/amb.d.ts") && *complete),
            "{taken:?}"
        );
    }

    // Only `lib` has `allowJs`, so one of its files finds a JS file that the
    // program does not support. Go gives an error for that file and reads
    // nothing of it (filesparser.go:129). The loader does the same when a
    // worker has the load of the file: `other`, which the JS file imports, is
    // not in the package.json lookups of the build info.
    #[test]
    fn a_file_that_only_a_referenced_project_supports_is_an_error() {
        let lib_tsconfig = REFERENCE_FILES[0].1.replace(
            r#""composite": true,"#,
            r#""composite": true, "allowJs": true,"#,
        );
        let mut files = REFERENCE_FILES.to_vec();
        files[0].1 = &lib_tsconfig;
        files.extend([
            ("lib/src/js.d.ts", "import \"../../js/impl.js\";\n"),
            ("js/impl.js", "import \"other\";\n"),
            (
                "node_modules/other/package.json",
                r#"{ "name": "other", "version": "1.0.0", "types": "index.d.ts" }"#,
            ),
            ("node_modules/other/index.d.ts", "export {};\n"),
            ("src/z.ts", "import \"../lib/src/js\";\n"),
        ]);
        let load = |prep: bool, single_threaded: bool| {
            set_load_prep(Some(prep));
            let text = load_text("refused", REFERENCE_TSCONFIG, &files, single_threaded, None);
            set_load_prep(None);
            text
        };
        let single = load(false, true);
        assert!(single.contains("processing diagnostic"), "{single}");
        assert!(!single.contains("node_modules/other"), "{single}");
        assert_eq!(load(true, false), single);
    }

    /// Loads a one-file project with `compilerOptions` and returns the base
    /// names of the lib files in the program.
    fn lib_file_names(label: &str, compiler_options: &str) -> Vec<String> {
        program_file_names(
            label,
            &format!(r#"{{ "compilerOptions": {compiler_options}, "files": ["a.ts"] }}"#),
            &[("a.ts", "export const a = 1;\n")],
        )
        .into_iter()
        .filter(|name| name.starts_with("lib."))
        .collect()
    }

    /// Program files that are not lib files.
    fn user_file_names(label: &str, tsconfig: &str, files: &[(&str, &str)]) -> Vec<String> {
        program_file_names(label, tsconfig, files)
            .into_iter()
            .filter(|name| !name.starts_with("lib."))
            .collect()
    }

    // Go `compilerOptions.Lib == nil` loads the default lib. An explicit
    // empty list is not nil, so it loads no lib.
    #[test]
    fn empty_lib_list_loads_no_lib() {
        assert_eq!(
            lib_file_names("empty", r#"{ "lib": [] }"#),
            Vec::<String>::new()
        );
    }

    #[test]
    fn absent_lib_loads_default_lib() {
        let names = lib_file_names("absent", r#"{ "target": "es2015" }"#);
        assert!(names.iter().any(|name| name == "lib.es6.d.ts"), "{names:?}");
    }

    // Go fileloader.go:830 adds the implicit jsx-runtime import only to a
    // JS or JSX file (IsSourceFileJS reads the script kind) or a TSX file.
    // A JSON file also has the JAVA_SCRIPT_FILE flag, but gets no import.
    #[test]
    fn json_file_gets_no_jsx_runtime_import() {
        let names = user_file_names(
            "json_jsx",
            r#"{ "compilerOptions": { "jsx": "react-jsx", "jsxImportSource": "preact",
                 "module": "esnext", "moduleResolution": "bundler",
                 "resolveJsonModule": true, "types": [] },
                 "files": ["a.ts"] }"#,
            &[
                (
                    "a.ts",
                    "import d from \"./d.json\";\nexport const x = d.a;\n",
                ),
                ("d.json", "{ \"a\": 1 }\n"),
                (
                    "node_modules/preact/package.json",
                    "{ \"name\": \"preact\" }\n",
                ),
                ("node_modules/preact/jsx-runtime/index.d.ts", "export {};\n"),
            ],
        );
        assert_eq!(names, ["d.json", "a.ts"]);
    }

    // Go fileloader.go:852 adds the importHelpers tslib import to a JS file
    // or a non-declaration module, never to a JSON file.
    #[test]
    fn json_file_gets_no_tslib_import() {
        let names = user_file_names(
            "json_tslib",
            r#"{ "compilerOptions": { "importHelpers": true, "module": "esnext",
                 "moduleResolution": "bundler", "resolveJsonModule": true, "types": [] },
                 "files": ["a.ts", "d.json"] }"#,
            &[
                ("a.ts", "const x = 1;\n"),
                ("d.json", "{ \"a\": 1 }\n"),
                (
                    "node_modules/tslib/package.json",
                    "{ \"name\": \"tslib\", \"types\": \"tslib.d.ts\" }\n",
                ),
                ("node_modules/tslib/tslib.d.ts", "export {};\n"),
            ],
        );
        assert_eq!(names, ["a.ts", "d.json"]);
    }

    /// Writes `files` and a tsconfig.json with `tsconfig` to a temp dir and
    /// loads the program with parse workers (not single threaded). Returns
    /// the load, the dir and its name; the caller removes the dir.
    fn load_with_workers(
        label: &str,
        tsconfig: &str,
        files: &[(&str, &str)],
    ) -> (ProcessedFiles, std::path::PathBuf, String) {
        load_with_workers_on(label, tsconfig, files, bundled::wrap_fs(osvfs_fs()))
    }

    /// `load_with_workers` with `fs` as the loader's file system: the OS
    /// file system, maybe wrapped (`wrapvfs`). The parse workers read the
    /// OS file system (`run_prefetch_worker`).
    fn load_with_workers_on(
        label: &str,
        tsconfig: &str,
        files: &[(&str, &str)],
        fs: Rc<dyn Fs>,
    ) -> (ProcessedFiles, std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!(
            "ts_goport_file_loader_{label}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("tsconfig.json"), tsconfig).unwrap();
        let cwd = dir.to_string_lossy().replace('\\', "/");
        let sys = System {
            fs: bundled::wrap_fs(osvfs_fs()),
            current_directory: cwd.clone(),
        };
        let (config, errors) = get_parsed_command_line_of_config_file(
            &format!("{cwd}/tsconfig.json"),
            None,
            None,
            &sys,
            None,
        );
        assert!(errors.is_empty());
        // The parse workers run when the host shows the plain OS file
        // system (`CompilerHost::is_plain_os_fs`): `fs` reads it.
        let host = super::super::host::new_compiler_host_over(
            &cwd,
            crate::frontend::vfs::cachedvfs_from(fs),
            &bundled::wrap_fs(osvfs_fs()),
            &bundled::lib_path(),
        );
        let processed = process_all_program_files_of(
            ProgramOptions {
                host,
                config: Rc::new(config.unwrap()),
                use_source_of_project_reference: false,
                single_threaded: Tristate::False,
                typings_location: String::new(),
                project_name: String::new(),
                create_module_resolver: None,
                skip_module_resolution: false,
            },
            false,
        );
        (processed, dir, cwd)
    }

    // The parse workers find the package scope of each file for its
    // metadata, and the program resolver's cache finds the package.json
    // files that this walk read (`InfoCache::share`), as the Go loader finds
    // the metadata with the program's resolver (fileloader.go:389,
    // module/resolver.go:2051 getPackageJsonInfo, packagejson/cache.go:190
    // Set keeps the first). A lookup on the loading thread after the load
    // (Go `Program.GetPackageJsonInfo`, compiler/program.go:157) finds what
    // the load read, also when the files changed on disk since: the
    // project's package.json (the scope of `src/a.ts`) and the package
    // that `src/a.ts` imports (the scope of its `index.d.ts`).
    #[test]
    fn the_loader_keeps_the_package_json_files_that_workers_read() {
        let tsconfig = r#"{ "compilerOptions": { "module": "nodenext", "types": [],
             "noEmit": true }, "include": ["src"] }"#;
        let files = [
            ("package.json", r#"{ "name": "app", "type": "module" }"#),
            (
                "src/a.ts",
                "import { x } from \"lib\";\nexport const a = x;\n",
            ),
            (
                "node_modules/lib/package.json",
                r#"{ "name": "lib", "version": "1.0.0", "types": "index.d.ts" }"#,
            ),
            (
                "node_modules/lib/index.d.ts",
                "export declare const x: number;\n",
            ),
        ];
        // With no parse workers (one CPU, or `GOPORT_PARSE_THREADS=0`) the
        // loader reads every file itself.
        let workers = super::super::files_parser::parse_workers_enabled();
        for prep in [true, false] {
            set_load_prep(Some(prep));
            let before = crate::frontend::packagejson::found_shared();
            let (processed, dir, cwd) =
                load_with_workers(&format!("keeps_package_jsons_{prep}"), tsconfig, &files);
            for path in ["package.json", "node_modules/lib/package.json"] {
                std::fs::write(dir.join(path), r#"{ "name": "changed" }"#).unwrap();
            }
            let resolver = processed
                .resolver
                .as_ref()
                .and_then(|resolver| resolver.as_default_resolver())
                .expect("the default resolver");
            // The name in the package.json of the package scope of `path`.
            let name = |path: &str| {
                resolver
                    .get_package_scope_for_path(path)
                    .and_then(|entry| entry.contents.clone())
                    .map(|contents| contents.fields.header_fields.name.get_value().0)
            };
            // The resolver gives a node_modules file by its real path (Go
            // `resolutionState.realPath`, module/resolver.go:1859), so the
            // scope of `lib/index.d.ts` is under the real path of the dir.
            // On macOS the temp dir is under /var, a symlink to /private/var.
            let real = osvfs_fs().realpath(&cwd);
            let names = (
                name(&format!("{cwd}/src")),
                name(&format!("{real}/node_modules/lib")),
            );
            let found = crate::frontend::packagejson::found_shared() - before;
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(
                names,
                (Some("app".to_string()), Some("lib".to_string())),
                "prep {prep}"
            );
            if prep && workers {
                assert!(found > 0, "no worker package.json taken");
            }
        }
        set_load_prep(None);
    }

    // followups32: the program resolver's cache finds what a worker's package
    // scope walk read for the metadata of a file (`InfoCache::share`), so the
    // loader's own lookups later in the load do not read the files again, as
    // the Go loader finds the metadata with the program's resolver
    // (fileloader.go:389, module/resolver.go:2051 getPackageJsonInfo,
    // packagejson/cache.go:268 Set). The loader takes the
    // package scope of `src` with the load of `src/a.ts`. Its own lookup of
    // the scope after the load reads no file.
    #[test]
    fn the_loader_reads_no_package_json_that_a_taken_metadata_walk_read() {
        if !super::super::files_parser::parse_workers_enabled() {
            return;
        }
        let tsconfig = r#"{ "compilerOptions": { "module": "nodenext", "types": [],
             "noEmit": true }, "include": ["src"] }"#;
        let files = [
            ("package.json", r#"{ "name": "app", "type": "module" }"#),
            (
                "src/a.ts",
                "export const a = 1;\ndeclare module \"aug\" {}\n",
            ),
        ];
        // The package.json files that the loader reads.
        let reads = Rc::new(RefCell::new(Vec::<String>::new()));
        let os = bundled::wrap_fs(osvfs_fs());
        let read_file = {
            let (os, reads) = (os.clone(), reads.clone());
            move |path: &str| {
                if path.ends_with("/package.json") {
                    reads.borrow_mut().push(path.to_string());
                }
                os.read_file(path)
            }
        };
        let fs = crate::frontend::vfs::wrapvfs_wrap(
            os,
            crate::frontend::vfs::Replacements {
                read_file: Some(Box::new(read_file)),
                ..Default::default()
            },
        );
        set_load_prep(Some(true));
        let before = crate::frontend::packagejson::found_shared();
        let (processed, dir, cwd) =
            load_with_workers_on("no_package_json_reads", tsconfig, &files, fs);
        set_load_prep(None);
        let _ = std::fs::remove_dir_all(&dir);
        let resolver = processed
            .resolver
            .as_ref()
            .and_then(|resolver| resolver.as_default_resolver())
            .expect("the default resolver");
        let cache = &resolver.package_json_info_cache;
        let entry = cache.get(&format!("{cwd}/package.json"));
        let found = crate::frontend::packagejson::found_shared() - before;
        assert!(found > 0, "no worker package.json taken");
        assert!(
            entry.is_some_and(|entry| entry.exists()),
            "the loader's cache has no package scope of src"
        );
        assert_eq!(*reads.borrow(), Vec::<String>::new());
    }

    // A parse worker that panics after it starts a job ends the job
    // (`run_prefetch_worker`), so the loader that waits for it finds the
    // metadata and parses the file itself, and the load ends with the file.
    // Without that it would wait forever: the test fails after 60 s. Go has no
    // parse worker; its loader finds the metadata (fileloader.go:389).
    #[test]
    fn a_worker_panic_leaves_no_loader_waiting() {
        use super::super::files_parser::{PANIC_IN_JOB, parse_workers_enabled};
        if !parse_workers_enabled() {
            return;
        }
        let label = "worker_panic";
        let dir = std::env::temp_dir().join(format!(
            "ts_goport_file_loader_{label}_{}",
            std::process::id()
        ));
        let a = format!("{}/src/a.ts", dir.to_string_lossy().replace('\\', "/"));
        *PANIC_IN_JOB.lock().unwrap() = Some(a.clone());
        let (sender, receiver) = goport_cell::channel::channel();
        std::thread::spawn(move || {
            set_load_prep(Some(true));
            let tsconfig = r#"{ "compilerOptions": { "module": "nodenext", "types": [],
                 "noEmit": true }, "include": ["src"] }"#;
            let files = [
                ("package.json", r#"{ "name": "app", "type": "module" }"#),
                ("src/a.ts", "export const a = 1;\n"),
            ];
            let (processed, dir, _) = load_with_workers(label, tsconfig, &files);
            let _ = std::fs::remove_dir_all(&dir);
            let a = processed
                .files
                .iter()
                .find(|file| file.file_name().ends_with("/src/a.ts"))
                .map(|file| processed.source_file_meta_datas[file.path()].implied_node_format);
            let _ = sender.send(a);
        });
        let loaded = receiver.recv_timeout(std::time::Duration::from_mins(1));
        *PANIC_IN_JOB.lock().unwrap() = None;
        let loaded =
            loaded.expect("the loader still waits for the job of the worker that panicked");
        assert_eq!(loaded, Some(ModuleKind::ES_NEXT), "{a}");
    }

    // loadcrit2: the job of an output `.d.ts` file of a project reference,
    // which a worker parses in place of its source (`PrefetchQueue::redirects`)
    // and resolves with the reference's redirect. When its worker panics
    // after it starts the job, the loader that waits for it still loads the
    // file and resolves its names with the redirect. Without the wake the
    // test fails after 60 s.
    #[test]
    fn a_worker_panic_in_a_redirected_job_leaves_no_loader_waiting() {
        use super::super::files_parser::{PANIC_IN_JOB, parse_workers_enabled};
        if !parse_workers_enabled() {
            return;
        }
        let label = "worker_panic_redirect";
        let dir = std::env::temp_dir().join(format!(
            "ts_goport_file_loader_{label}_{}",
            std::process::id()
        ));
        let output = format!(
            "{}/lib/out/helper.d.ts",
            dir.to_string_lossy().replace('\\', "/")
        );
        *PANIC_IN_JOB.lock().unwrap() = Some(output.clone());
        let (sender, receiver) = goport_cell::channel::channel();
        std::thread::spawn(move || {
            set_load_prep(Some(true));
            let (processed, dir, _) =
                load_with_workers(label, REFERENCE_TSCONFIG, &REFERENCE_FILES);
            let _ = std::fs::remove_dir_all(&dir);
            let dep = processed
                .files
                .iter()
                .find(|file| file.file_name().ends_with("/lib/out/helper.d.ts"))
                .and_then(|file| processed.resolved_modules.get(file.path()))
                .and_then(|resolutions| {
                    resolutions
                        .iter()
                        .find(|(key, _)| key.name == "dep")
                        .map(|(_, resolved)| get_base_file_name(&resolved.resolved_file_name))
                });
            let _ = sender.send(dep);
        });
        let loaded = receiver.recv_timeout(std::time::Duration::from_mins(1));
        *PANIC_IN_JOB.lock().unwrap() = None;
        let loaded =
            loaded.expect("the loader still waits for the job of the worker that panicked");
        assert_eq!(loaded, Some("lib.d.ts".to_string()), "{output}");
    }

    // lazypj1: the parse workers also read package.json files for the
    // module answers that the loader takes. The program resolver's cache
    // finds those too, also after the load (`InfoCache::end_load`), as Go's
    // parse tasks put every read into the resolver's one cache
    // (module/resolver.go:2051 getPackageJsonInfo,
    // packagejson/cache.go:190 Set keeps the first). The package.json of
    // `lib` is in no file's package scope (its types are under `sub`, which
    // has its own package.json), so only the answer for "lib" reads it. A
    // lookup on the loading thread after the load finds what the load
    // read, also when the file changed on disk since. With the prep on, the
    // loader takes the answer for "lib" and does not read the file.
    #[test]
    fn the_loader_keeps_the_package_json_files_of_worker_module_answers() {
        let tsconfig = r#"{ "compilerOptions": { "module": "nodenext", "types": [],
             "noEmit": true }, "include": ["src"] }"#;
        let files = [
            ("package.json", r#"{ "name": "app", "type": "module" }"#),
            (
                "src/a.ts",
                "import { x } from \"lib\";\nexport const a = x;\n",
            ),
            (
                "node_modules/lib/package.json",
                r#"{ "name": "lib", "version": "1.0.0", "types": "sub/index.d.ts" }"#,
            ),
            ("node_modules/lib/sub/package.json", r#"{ "name": "sub" }"#),
            (
                "node_modules/lib/sub/index.d.ts",
                "export declare const x: number;\n",
            ),
        ];
        // With no parse workers the loader reads every file itself.
        let workers = super::super::files_parser::parse_workers_enabled();
        for prep in [true, false] {
            set_load_prep(Some(prep));
            set_answer_wait(prep && workers);
            let (processed, dir, cwd) = load_with_workers(
                &format!("keeps_answer_package_jsons_{prep}"),
                tsconfig,
                &files,
            );
            std::fs::write(
                dir.join("node_modules/lib/package.json"),
                r#"{ "name": "changed" }"#,
            )
            .unwrap();
            let resolver = processed
                .resolver
                .as_ref()
                .and_then(|resolver| resolver.as_default_resolver())
                .expect("the default resolver");
            let cache = &resolver.package_json_info_cache;
            let package_json = format!("{cwd}/node_modules/lib/package.json");
            // The loader took the answer for "lib" and did not read the file.
            let loader_read = cache.contains_key(&cache.key(&package_json));
            let name = resolver
                .get_package_scope_for_path(&format!("{cwd}/node_modules/lib"))
                .and_then(|entry| entry.contents.clone())
                .map(|contents| contents.fields.header_fields.name.get_value().0);
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(name, Some("lib".to_string()), "prep {prep}");
            if prep && workers {
                assert!(!loader_read, "the loader read the package.json of lib");
            }
        }
        set_load_prep(None);
        set_answer_wait(false);
    }

    /// A fake content mapper process over a socket pair (Go `net.Pipe` in
    /// the Go host tests). It answers `initialize` and `openProject` at
    /// once, and the transform requests newest first on another thread, so
    /// the answers come out of order when requests overlap. The text of a
    /// mapped file is TypeScript: `@diag` adds a mapper diagnostic, `@fail`
    /// answers with an error, `@badmap` gives a mapping that fails
    /// `SpanMap::validate`, `@supp` adds a supplemental output. After
    /// `exit_after` transform requests it closes the connection (a mapper
    /// crash). `transforms` gets the file name of each transform request.
    #[cfg(unix)]
    mod fake_mapper {
        use crate::contentmapper::{
            Diagnostic, InitializeResult, MappedOutput, OpenProjectResult, PositionEncoding,
            ProcessExitState, SupplementalOutput, TransformParams, TransformResult,
        };
        use crate::frontend::json::json_unmarshal;
        use crate::frontend::json_ext::{AnyValue, JsonValue};
        use crate::gostd::GoError;
        use crate::ipc::{self, Message, Protocol as _, ReadWriteCloser};
        use std::io::{Read, Write};
        use std::sync::{Arc, Condvar, Mutex};

        #[cfg(unix)]
        type Stream = std::os::unix::net::UnixStream;
        // Windows has no socket pair in std: a connected loopback TCP pair
        // gives the same two-ended byte stream.
        #[cfg(windows)]
        type Stream = std::net::TcpStream;

        #[cfg(unix)]
        fn stream_pair() -> std::io::Result<(Stream, Stream)> {
            Stream::pair()
        }

        #[cfg(windows)]
        fn stream_pair() -> std::io::Result<(Stream, Stream)> {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            let client = Stream::connect(listener.local_addr()?)?;
            let (server, _) = listener.accept()?;
            Ok((client, server))
        }

        struct End(Stream);

        impl ReadWriteCloser for End {
            fn read(&self, buf: &mut [u8]) -> std::io::Result<usize> {
                (&self.0).read(buf)
            }

            fn write(&self, buf: &[u8]) -> std::io::Result<usize> {
                (&self.0).write(buf)
            }

            fn flush(&self) -> std::io::Result<()> {
                (&self.0).flush()
            }

            fn close(&self) -> Result<(), GoError> {
                let _ = self.0.shutdown(std::net::Shutdown::Both);
                Ok(())
            }
        }

        impl ProcessExitState for End {}

        type Queue = Arc<(Mutex<(Vec<Message>, bool)>, Condvar)>;

        pub(super) fn spawn(
            transforms: Arc<Mutex<Vec<String>>>,
            exit_after: Option<usize>,
        ) -> Arc<dyn ProcessExitState> {
            let (client, server) = stream_pair().expect("socket pair");
            let server: Arc<dyn ReadWriteCloser> = Arc::new(End(server));
            let write = Arc::new(Mutex::new(()));
            let queue: Queue = Arc::default();
            let answer = {
                let (server, write) = (server.clone(), write.clone());
                move |msg: &Message, result: Option<AnyValue>| {
                    let _write = write.lock().unwrap();
                    let _ = ipc::new_jsonrpc_protocol(server.clone())
                        .write_response(msg.id.as_ref(), result);
                }
            };
            {
                let (server, write, queue) = (server.clone(), write, queue.clone());
                std::thread::spawn(move || {
                    loop {
                        let msg = {
                            let (lock, ready) = &*queue;
                            let mut queue = lock.lock().unwrap();
                            loop {
                                if let Some(msg) = queue.0.pop() {
                                    break msg;
                                }
                                if queue.1 {
                                    return;
                                }
                                queue = ready.wait(queue).unwrap();
                            }
                        };
                        let mut params = TransformParams::default();
                        json_unmarshal(&msg.params.0, &mut params, &[]).unwrap();
                        let _write = write.lock().unwrap();
                        let mut protocol = ipc::new_jsonrpc_protocol(server.clone());
                        if params.content.contains("@fail") {
                            let _ = protocol.write_error(
                                msg.id.as_ref(),
                                &crate::jsonrpc::ResponseError {
                                    code: crate::jsonrpc::CODE_INTERNAL_ERROR,
                                    message: "fake failure".to_string(),
                                    data: None,
                                },
                            );
                            continue;
                        }
                        let _ = protocol.write_response(msg.id.as_ref(), Some(transform(&params)));
                    }
                });
            }
            std::thread::spawn(move || {
                let mut protocol = ipc::new_jsonrpc_protocol(server.clone());
                let mut count = 0;
                while let Ok(msg) = protocol.read_message() {
                    match msg.method.as_str() {
                        "initialize" => answer(
                            &msg,
                            Some(AnyValue::new(InitializeResult {
                                position_encoding: PositionEncoding::UTF8,
                                diagnostic_source: "fake".to_string(),
                            })),
                        ),
                        "openProject" => {
                            answer(&msg, Some(AnyValue::new(OpenProjectResult::default())));
                        }
                        "closeProject" => answer(&msg, None),
                        "transform" => {
                            count += 1;
                            if exit_after.is_some_and(|limit| count > limit) {
                                let _ = server.close();
                                break;
                            }
                            let mut params = TransformParams::default();
                            json_unmarshal(&msg.params.0, &mut params, &[]).unwrap();
                            transforms.lock().unwrap().push(params.file_name);
                            let (lock, ready) = &*queue;
                            lock.lock().unwrap().0.push(msg);
                            ready.notify_one();
                        }
                        _ => {}
                    }
                }
                let (lock, ready) = &*queue;
                lock.lock().unwrap().1 = true;
                ready.notify_one();
            });
            Arc::new(End(client))
        }

        /// `text` mapped to itself, up to `end`.
        fn verbatim(text: &str, extension: &str, end: usize) -> MappedOutput {
            let mappings = crate::spanmap::new(&[crate::spanmap::Segment {
                virtual_end: end as i32,
                original_end: text.len() as i32,
                kind: crate::spanmap::Kind::VERBATIM,
                ..Default::default()
            }])
            .tuples();
            MappedOutput {
                text: text.to_string(),
                extension: extension.to_string(),
                mappings,
                diagnostic_directives: None,
            }
        }

        fn transform(params: &TransformParams) -> AnyValue {
            // `@badmap`: the verbatim mapping ends one byte before the
            // virtual text, so its two lengths differ. The decode of the
            // answer takes it, and `SpanMap::validate` fails it.
            let end = params.content.len() - usize::from(params.content.contains("@badmap"));
            let mut result = TransformResult {
                mapped_output: verbatim(&params.content, ".ts", end),
                ..Default::default()
            };
            if params.content.contains("@diag") {
                result.diagnostics.push(Diagnostic {
                    message_text: "fake diagnostic".to_string(),
                    start: 0,
                    length: 1,
                    code: 9001,
                });
            }
            if params.content.contains("@supp") {
                result.supplemental.push(SupplementalOutput {
                    mapped_output: MappedOutput {
                        text: "export const supplemental = 1;\n".to_string(),
                        extension: ".ts".to_string(),
                        mappings: Vec::new(),
                        diagnostic_directives: None,
                    },
                });
            }
            AnyValue::new(result)
        }
    }

    /// Loads a program of `files` in a temp dir with the fake mapper for
    /// `.vue` files. Returns each program file (name, text and parse
    /// diagnostics) and the content mapper diagnostics, one per line, the
    /// file name of each transform request, the transforms that the loader
    /// took from the parse workers (file name, and whether a worker parse
    /// came with it), and the spawns.
    #[cfg(unix)]
    fn load_mapped(
        label: &str,
        tsconfig: &str,
        files: &[(String, String)],
        single_threaded: bool,
        exit_after: Option<usize>,
    ) -> (Vec<String>, Vec<String>, Vec<(String, bool)>, usize) {
        use crate::contentmapper::{self, HostOptions, ProjectSpec, SpawnerFunc};
        let dir = std::path::PathBuf::from(mapped_dir(label));
        let _ = std::fs::remove_dir_all(&dir);
        let mapper_package = (
            "node_modules/fake-mapper/package.json".to_string(),
            r#"{ "name": "fake-mapper", "version": "1.0.0",
                 "typescript": { "contentMapper": { "exec": ["fake"] } } }"#
                .to_string(),
        );
        for (path, text) in files.iter().chain([&mapper_package]) {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("tsconfig.json"), tsconfig).unwrap();
        let cwd = dir.to_string_lossy().replace('\\', "/");
        let fs = bundled::wrap_fs(osvfs_fs());
        let sys = System {
            fs: fs.clone(),
            current_directory: cwd.clone(),
        };
        // Go `tsc --runExternalCode`.
        let options = CompilerOptions {
            run_external_code: Tristate::True,
            ..Default::default()
        };
        let (config, errors) = get_parsed_command_line_of_config_file(
            &format!("{cwd}/tsconfig.json"),
            Some(&options),
            None,
            &sys,
            None,
        );
        assert!(errors.is_empty());
        let config = Rc::new(config.unwrap());
        assert_eq!(config.content_mappers().len(), 1);
        let transforms = Arc::new(std::sync::Mutex::new(Vec::new()));
        let spawns = Rc::new(Cell::new(0));
        let spawner = {
            let (transforms, spawns) = (transforms.clone(), spawns.clone());
            SpawnerFunc(Box::new(move |_, _, _| {
                spawns.set(spawns.get() + 1);
                Ok(fake_mapper::spawn(transforms.clone(), exit_after))
            }))
        };
        let ctx = crate::gostd::context::background();
        let host = contentmapper::new_host_with_options(
            &ctx,
            Rc::new(spawner),
            crate::locale::DEFAULT,
            HostOptions { logger: None },
        );
        let project = host.project(ProjectSpec {
            config_file_name: config.config_name().to_string(),
            mappers: config.content_mappers().to_vec(),
            compiler_options: Some(config.compiler_options().clone()),
        });
        let compiler_host = new_cached_fs_compiler_host(
            &cwd,
            fs,
            &bundled::lib_path(),
            None,
            None,
            project.clone(),
        );
        let processed = process_all_program_files_of(
            ProgramOptions {
                host: compiler_host,
                config,
                use_source_of_project_reference: false,
                single_threaded: if single_threaded {
                    Tristate::True
                } else {
                    Tristate::False
                },
                typings_location: String::new(),
                project_name: String::new(),
                create_module_resolver: None,
                skip_module_resolution: false,
            },
            single_threaded,
        );
        if let Some(project) = project {
            let _ = project.close();
        }
        let _ = host.close();
        let _ = std::fs::remove_dir_all(&dir);
        let diagnostic = |d: &Diagnostic| {
            format!(
                "{:?}",
                (
                    d.pos,
                    d.end,
                    d.code,
                    &d.source,
                    &d.message_text,
                    &d.message_args
                )
            )
        };
        let mut lines: Vec<String> = processed
            .files
            .iter()
            .filter(|file| file.file_name().starts_with(&cwd))
            .map(|file| {
                let name = file.file_name().replace(&cwd, "");
                let diagnostics: Vec<String> = file.diagnostics.iter().map(diagnostic).collect();
                format!("{name} {:?} {diagnostics:?}", file.text())
            })
            .collect();
        lines.extend(processed.content_mapper_diagnostics.iter().map(diagnostic));
        let transforms = std::mem::take(&mut *transforms.lock().unwrap());
        let transforms = transforms
            .into_iter()
            .map(|name| name.replace(&cwd, ""))
            .collect();
        let taken = super::super::files_parser::MAPPED_TAKEN
            .lock()
            .unwrap()
            .extract_if(.., |(name, _)| name.starts_with(&cwd))
            .map(|(name, parsed)| (name.replace(&cwd, ""), parsed))
            .collect();
        (lines, transforms, taken, spawns.get())
    }

    /// The temp dir of the `load_mapped` run `label`, as the loader names it.
    #[cfg(unix)]
    fn mapped_dir(label: &str) -> String {
        std::env::temp_dir()
            .join(format!(
                "ts_goport_file_loader_{label}_{}",
                std::process::id()
            ))
            .to_string_lossy()
            .replace('\\', "/")
    }

    #[cfg(unix)]
    const MAPPED_TSCONFIG: &str = r#"{ "compilerOptions": { "module": "preserve",
         "moduleResolution": "bundler", "types": [], "noEmit": true },
         "include": ["src"],
         "contentMappers": [{ "package": "fake-mapper", "extensions": [".vue"] }] }"#;

    /// `count` mapped files that import the next one, with `marker` in
    /// file `i` when `marker(i)` names one.
    #[cfg(unix)]
    fn mapped_files(count: usize, marker: fn(usize) -> &'static str) -> Vec<(String, String)> {
        let mut files: Vec<(String, String)> = (0..count)
            .map(|i| {
                let next = (i + 1) % count;
                (
                    format!("src/C{i}.vue"),
                    format!(
                        "// {}\nimport {{ v{next} }} from \"./C{next}.vue\";\nexport const v{i} = v{next};\n",
                        marker(i)
                    ),
                )
            })
            .collect();
        files.push((
            "src/main.ts".to_string(),
            "import { v0 } from \"./C0.vue\";\nexport const main = v0;\n".to_string(),
        ));
        files
    }

    // cmpar1: once the loader's transform of the first mapped file opened
    // the mapper project, the parse workers send the transforms of the
    // other mapped files and parse the virtual texts, and the loader takes
    // their results. Each file gets one transform request, also with a
    // mapper diagnostic, an error response, a mapping that fails
    // `SpanMap::validate` (the worker does not parse it, and the loader
    // sends no second request for it) or a supplemental output, and
    // the program equals a load on one thread. The fake mapper answers the
    // newest request first, so answers come out of order when requests
    // overlap. Which files the workers take varies, so the loader leaves
    // the jobs of the `@badmap` file and of 3 plain files to the workers
    // (`MAPPED_WAIT_FOR_WORKER`): a worker sends their transforms and parses
    // the plain files, also on a loaded host where the loader would reach
    // them first. The parallel load still runs again, at most 10 times,
    // until a worker sent the transform of the `@badmap` file. Go sends the
    // transforms from its parse goroutines (fileloader.go:436
    // parseContentMappedFile), and parses only after the mapping check
    // (transform.go:48-58 ParseResult).
    #[cfg(unix)]
    #[test]
    fn workers_send_the_content_mapper_transforms() {
        use super::super::files_parser::{MAPPED_WAIT_FOR_WORKER, parse_workers_enabled};
        let files = mapped_files(40, |i| match i {
            3 | 17 | 31 => "@diag",
            9 | 26 => "@fail",
            21 => "@badmap",
            12 | 35 => "@supp",
            _ => "",
        });
        let (serial, mut serial_transforms, _, _) =
            load_mapped("mapped_serial", MAPPED_TSCONFIG, &files, true, None);
        // One request per mapped file: a file with two requests, or with
        // none, fails here.
        let mut want: Vec<String> = (0..40).map(|i| format!("/src/C{i}.vue")).collect();
        crate::gostd::slices::stable_sort_by(&mut want, Ord::cmp);
        crate::gostd::slices::stable_sort_by(&mut serial_transforms, Ord::cmp);
        assert_eq!(serial_transforms, want);
        for attempt in 0..10 {
            let label = format!("mapped_parallel_{attempt}");
            let held: Vec<String> = [21, 5, 15, 30]
                .iter()
                .map(|i| format!("{}/src/C{i}.vue", mapped_dir(&label)))
                .collect();
            if parse_workers_enabled() {
                MAPPED_WAIT_FOR_WORKER.lock().unwrap().extend(held.clone());
            }
            let (parallel, mut parallel_transforms, taken, _) =
                load_mapped(&label, MAPPED_TSCONFIG, &files, false, None);
            MAPPED_WAIT_FOR_WORKER
                .lock()
                .unwrap()
                .retain(|name| !held.contains(name));
            crate::gostd::slices::stable_sort_by(&mut parallel_transforms, Ord::cmp);
            assert_eq!(parallel_transforms, want, "one transform per file");
            assert_eq!(parallel.join("\n"), serial.join("\n"));
            if !parse_workers_enabled() {
                return;
            }
            assert!(
                taken.iter().any(|(_, parsed)| *parsed),
                "the loader took no worker parse: {taken:?}"
            );
            if let Some((_, parsed)) = taken.iter().find(|(name, _)| name == "/src/C21.vue") {
                assert!(
                    !parsed,
                    "a worker parsed the virtual text of a failed mapping"
                );
                return;
            }
        }
        panic!("no worker sent the transform of the @badmap file in 10 loads");
    }

    // A mapper that crashes during the load: the calls in flight and all
    // later calls fail, the first 5 failures in load order are reported,
    // then the mapper is disabled, and the load ends.
    #[cfg(unix)]
    #[test]
    fn a_mapper_crash_during_worker_transforms_ends_the_load() {
        let files = mapped_files(40, |_| "");
        for single_threaded in [true, false] {
            let (lines, _, _, _) = load_mapped(
                &format!("mapped_crash_{single_threaded}"),
                MAPPED_TSCONFIG,
                &files,
                single_threaded,
                Some(10),
            );
            let count = |code: u32| {
                lines
                    .iter()
                    .filter(|line| line.contains(&format!(", {code}, ")))
                    .count()
            };
            let failed = diag::The_content_mapper_0_failed_to_transform_this_file.code();
            let disabled = diag::The_content_mapper_0_failed_1_times_and_will_not_be_used.code();
            assert_eq!(
                (count(failed), count(disabled)),
                (5, 1),
                "single threaded {single_threaded}:\n{}",
                lines.join("\n")
            );
        }
    }

    // A mapped file that the program names but that does not exist sends
    // no request: the mapper does not start, so the project does not open
    // and reports no option diagnostics (Go program.go:828 reports them
    // only for opened projects).
    #[cfg(unix)]
    #[test]
    fn a_missing_mapped_file_starts_no_mapper() {
        let tsconfig = r#"{ "compilerOptions": { "types": [], "noEmit": true },
             "files": ["missing.vue", "a.ts"],
             "contentMappers": [{ "package": "fake-mapper", "extensions": [".vue"] }] }"#;
        let files = [("a.ts".to_string(), "export const a = 1;\n".to_string())];
        for single_threaded in [true, false] {
            let (_, transforms, _, spawns) = load_mapped(
                &format!("mapped_missing_{single_threaded}"),
                tsconfig,
                &files,
                single_threaded,
                None,
            );
            assert_eq!((transforms.len(), spawns), (0, 0));
        }
    }

    /// A temp dir with `files` and a `tsconfig.json` with `tsconfig`, its
    /// parsed config and a compiler host on it. The caller removes the dir.
    fn ts64519_project(
        label: &str,
        tsconfig: &str,
        files: &[(&str, &str)],
    ) -> (std::path::PathBuf, String, Rc<ParsedCommandLine>) {
        let dir =
            std::env::temp_dir().join(format!("ts_goport_ts64519_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("tsconfig.json"), tsconfig).unwrap();
        // The real path, as the resolver gives it: the temp dir of macOS is behind a symlink.
        let cwd = osvfs_fs().realpath(&dir.to_string_lossy().replace('\\', "/"));
        let dir = std::path::PathBuf::from(&cwd);
        let sys = System {
            fs: bundled::wrap_fs(osvfs_fs()),
            current_directory: cwd.clone(),
        };
        let (config, errors) = get_parsed_command_line_of_config_file(
            &format!("{cwd}/tsconfig.json"),
            None,
            None,
            &sys,
            None,
        );
        assert!(errors.is_empty());
        (dir, cwd, Rc::new(config.unwrap()))
    }

    /// A fresh compiler host on the OS file system in `cwd`.
    fn ts64519_host(cwd: &str) -> Rc<dyn CompilerHost> {
        new_cached_fs_compiler_host(
            cwd,
            bundled::wrap_fs(osvfs_fs()),
            &bundled::lib_path(),
            None,
            None,
            None,
        )
    }

    fn ts64519_options(
        host: Rc<dyn CompilerHost>,
        config: &Rc<ParsedCommandLine>,
        create_module_resolver: Option<CreateModuleResolver>,
    ) -> ProgramOptions {
        ProgramOptions {
            host,
            config: config.clone(),
            use_source_of_project_reference: false,
            single_threaded: Tristate::True,
            typings_location: String::new(),
            project_name: String::new(),
            create_module_resolver,
            skip_module_resolution: false,
        }
    }

    /// A module resolver that fails every module name, as an API resolver
    /// whose callback fails (ts#64299).
    struct FailingResolver(DefaultResolver);

    impl Resolver for FailingResolver {
        fn resolve_module_name(
            &self,
            _module_name: &str,
            _containing_file: &str,
            _resolution_mode: ResolutionMode,
            _redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
        ) -> (
            Option<Arc<ResolvedModule>>,
            Vec<DiagAndArgs>,
            Option<GoError>,
        ) {
            (None, Vec::new(), Some(errors::new("resolver failed")))
        }
        fn resolve_module_name_from_directory(
            &self,
            module_name: &str,
            containing_directory: &str,
            resolution_mode: ResolutionMode,
        ) -> (
            Option<Arc<ResolvedModule>>,
            Vec<DiagAndArgs>,
            Option<GoError>,
        ) {
            let (resolved, trace, err) = self.0.resolve_module_name_from_directory(
                module_name,
                containing_directory,
                resolution_mode,
            );
            (Some(resolved), trace, err)
        }
        fn resolve_type_reference_directive(
            &self,
            name: &str,
            containing_file: &str,
            resolution_mode: ResolutionMode,
            redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
        ) -> (Rc<ResolvedTypeReferenceDirective>, Vec<DiagAndArgs>) {
            self.0.resolve_type_reference_directive(
                name,
                containing_file,
                resolution_mode,
                redirected_reference,
            )
        }
        fn get_resolution_data(&self) -> Rc<ResolutionData> {
            self.0.get_resolution_data()
        }
        fn get_package_scope_for_path(&self, directory: &str) -> Option<Arc<InfoCacheEntry>> {
            self.0.get_package_scope_for_path(directory)
        }
    }

    // Go: compiler/program_test.go:122 TestIncludeReasonDiagnosticsAreProgramLocal
    // (ts#64519). PORT: Go compares the cached pointers of two programs; a
    // reused program here shares the reason, and each program caches its own
    // diagnostics.
    #[test]
    fn include_reason_diagnostics_are_program_local() {
        let (dir, cwd, config) = ts64519_project(
            "reasons",
            r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#,
            &[("index.ts", "export const a = 1;")],
        );
        let _scope = crate::core::enter_program(None);
        let old = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
        let path = old
            .get_source_file(&format!("{cwd}/index.ts"))
            .unwrap()
            .path()
            .clone();
        let (new, _, reused) = old.reuse_program(&path, ts64519_host(&cwd), None);
        assert!(reused);
        let new = new.unwrap();
        let reason = old.get_include_reasons()[&path][0].clone();
        assert!(Rc::ptr_eq(&reason, &new.get_include_reasons()[&path][0]));
        for relative in [false, true] {
            let old_diagnostic = reason.to_diagnostic(&old, relative, "");
            assert_eq!(
                old.include_processor.reason_diagnostics.borrow().len(),
                usize::from(relative) + 1
            );
            assert_eq!(
                new.include_processor.reason_diagnostics.borrow().len(),
                usize::from(relative)
            );
            let new_diagnostic = reason.to_diagnostic(&new, relative, "");
            assert_eq!(
                new.include_processor.reason_diagnostics.borrow().len(),
                usize::from(relative) + 1
            );
            assert_eq!(new_diagnostic.message_text(), old_diagnostic.message_text());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ts#65104: an edit of a file with synthetic imports keeps the program,
    // and the new imports have the new file as their parent. Go tests the
    // reuse in project/project_test.go (TestProjectProgramUpdateKind).
    #[test]
    fn an_edit_keeps_a_program_with_synthetic_imports() {
        let runtimes = ["react/jsx-runtime", "preact/jsx-runtime"];
        let (dir, cwd, config) = ts64519_project(
            "synthetic_imports",
            r#"{"compilerOptions":{"noLib":true,"jsx":"react-jsx","importHelpers":true,"module":"esnext","moduleResolution":"bundler","types":[]},"files":["app.tsx"]}"#,
            &[
                ("app.tsx", "export const a = <div/>;"),
                ("node_modules/react/jsx-runtime.d.ts", "export {};"),
                ("node_modules/preact/jsx-runtime.d.ts", "export {};"),
                ("node_modules/tslib/index.d.ts", "export {};"),
            ],
        );
        let _scope = crate::core::enter_program(None);
        let app = format!("{cwd}/app.tsx");
        let case_sensitive = osvfs_fs().use_case_sensitive_file_names();
        let path = to_path(&app, &cwd, case_sensitive);
        let check = |program: &NewProgram, runtime: &str| {
            let file = program.get_source_file(&app).unwrap();
            let helpers = program.get_import_helpers_import_specifier(&path);
            let (jsx_name, jsx) = program.get_jsx_runtime_import_specifier(&path);
            assert_eq!(jsx_name, runtime);
            for (specifier, name, import_file) in [
                (helpers, "tslib", "tslib/index.d.ts"),
                (jsx, runtime, &*format!("{runtime}.d.ts")),
            ] {
                assert_eq!(specifier.text(), name);
                assert_eq!(specifier.parent().parent(), file.root);
                let import = format!("{cwd}/node_modules/{import_file}");
                let reasons =
                    &program.get_include_reasons()[&to_path(&import, &cwd, case_sensitive)];
                let location = reasons[0].get_referenced_location(program);
                assert!(location.is_synthetic);
                assert_eq!(location.node, specifier);
                assert!(Arc::ptr_eq(&location.file, &file));
            }
        };
        let first = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
        check(&first, runtimes[0]);

        std::fs::write(dir.join("app.tsx"), "export const a = <div>2</div>;").unwrap();
        let (second, _, reused) = first.update_program(&path, ts64519_host(&cwd), None);
        assert!(reused);
        check(&second, runtimes[0]);
        check(&first, runtimes[0]);
        let (third, _, reused) = second.update_program(&path, ts64519_host(&cwd), None);
        assert!(reused);
        drop(second);
        check(&third, runtimes[0]);

        let preact = "/** @jsxImportSource preact */ export const a = <div>2</div>;";
        std::fs::write(dir.join("app.tsx"), preact).unwrap();
        let (fourth, _, reused) = third.update_program(&path, ts64519_host(&cwd), None);
        assert!(!reused);
        check(&fourth, runtimes[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Go: compiler/program.go:397 (ts#64519): a program whose module resolver
    // failed is never reused; it is built again.
    #[test]
    fn module_resolution_error_blocks_reuse() {
        let (dir, cwd, config) = ts64519_project(
            "resolver_error",
            r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#,
            &[
                (
                    "index.ts",
                    r#"import { b } from "./b"; export const a = b;"#,
                ),
                ("b.ts", "export const b = 1;"),
            ],
        );
        let _scope = crate::core::enter_program(None);
        let failing: CreateModuleResolver = Rc::new(|options: ResolverOptions| {
            let resolver: Rc<dyn Resolver> = Rc::new(FailingResolver(new_resolver(options)));
            resolver
        });
        let p = new_program(ts64519_options(ts64519_host(&cwd), &config, Some(failing)));
        assert!(p.module_resolution_error().is_some());
        let path = p
            .get_source_file(&format!("{cwd}/index.ts"))
            .unwrap()
            .path()
            .clone();
        let (cloned, new_file, reused) = p.reuse_program(&path, ts64519_host(&cwd), None);
        assert!(!reused && cloned.is_none() && new_file.is_some());
        // The full build with the default resolver resolves the import.
        let (rebuilt, _, reused) = p.update_program(&path, ts64519_host(&cwd), None);
        assert!(!reused);
        assert!(rebuilt.module_resolution_error().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Go: compiler/program_test.go:137 TestProgramHostsAndFactories (ts#64519):
    // a program does not keep its factories. A reuse calls none of them, and
    // an update that builds again uses only the factory that it is given. A
    // clone has its own package.json cache and reads its own host.
    // PORT: the checker pool factory is `ls_program`'s; this checks the
    // module resolver factory.
    #[test]
    fn program_does_not_keep_its_factories() {
        let (dir, cwd, config) = ts64519_project(
            "factories",
            r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#,
            &[
                (
                    "index.ts",
                    r#"import { b } from "./b"; export const a = b;"#,
                ),
                ("b.ts", "export const b = 1;"),
            ],
        );
        let _scope = crate::core::enter_program(None);
        let resolvers = Rc::new(Cell::new(0));
        let counting: CreateModuleResolver = {
            let resolvers = resolvers.clone();
            Rc::new(move |options: ResolverOptions| {
                resolvers.set(resolvers.get() + 1);
                let resolver: Rc<dyn Resolver> = Rc::new(new_resolver(options));
                resolver
            })
        };
        let p = new_program(ts64519_options(
            ts64519_host(&cwd),
            &config,
            Some(counting.clone()),
        ));
        assert_eq!(resolvers.get(), 1);
        let path = p
            .get_source_file(&format!("{cwd}/index.ts"))
            .unwrap()
            .path()
            .clone();
        let new_host = ts64519_host(&cwd);
        let (cloned, _, reused) = p.reuse_program(&path, new_host.clone(), Some(counting.clone()));
        assert!(reused);
        assert_eq!(resolvers.get(), 1);
        let cloned = cloned.unwrap();
        assert!(Rc::ptr_eq(cloned.host(), &new_host));
        let probe = format!("{cwd}/probe/package.json");
        assert!(p.get_package_json_info(&probe).is_none());
        std::fs::create_dir(dir.join("probe")).unwrap();
        std::fs::write(dir.join("probe/package.json"), r#"{"name":"new"}"#).unwrap();
        assert!(cloned.get_package_json_info(&probe).is_some());
        assert!(p.get_package_json_info(&probe).is_none());
        // An import change builds the program again.
        std::fs::write(dir.join("index.ts"), "export const a = 2;").unwrap();
        let (rebuilt, _, reused) = p.update_program(&path, ts64519_host(&cwd), None);
        assert!(!reused);
        assert_eq!(
            resolvers.get(),
            1,
            "the old program's factory is not used again"
        );
        let (_, _, reused) = rebuilt.update_program(&path, ts64519_host(&cwd), Some(counting));
        assert!(reused);
        assert_eq!(resolvers.get(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Go: compiler/program_test.go:247 TestClonedProgramProjectReferenceResolution
    // (ts#64519): a resolver of a cloned program shows the output files of
    // the references too.
    #[cfg(unix)]
    #[test]
    fn cloned_program_project_reference_resolution() {
        for preserve_symlinks in [false, true] {
            let (dir, cwd, config) = ts64519_project(
                &format!("reference_{preserve_symlinks}"),
                &format!(
                    r#"{{"compilerOptions":{{"noLib":true,"module":"nodenext","types":[],"preserveSymlinks":{preserve_symlinks}}},"files":["src/index.ts"],"references":[{{"path":"reference"}}]}}"#
                ),
                &[
                    (
                        "src/index.ts",
                        r#"import { value } from "reference"; export const result = value;"#,
                    ),
                    (
                        "reference/tsconfig.json",
                        r#"{"compilerOptions":{"composite":true,"outDir":"dist"},"files":["index.ts"]}"#,
                    ),
                    (
                        "reference/package.json",
                        r#"{"name":"reference","version":"1.0.0","types":"dist/index.d.ts"}"#,
                    ),
                    ("reference/index.ts", "export const value = 1;"),
                    ("node_modules/keep.txt", ""),
                ],
            );
            std::os::unix::fs::symlink("../reference", dir.join("node_modules/reference")).unwrap();
            let _scope = crate::core::enter_program(None);
            let mut options = ts64519_options(ts64519_host(&cwd), &config, None);
            options.use_source_of_project_reference = true;
            let p = new_program(options);
            let reference = format!("{cwd}/reference/index.ts");
            assert!(p.get_source_file(&reference).is_some());
            let case_sensitive = osvfs_fs().use_case_sensitive_file_names();
            let index = to_path(&format!("{cwd}/src/index.ts"), &cwd, case_sensitive);
            let (cloned, _, reused) = p.reuse_program(&index, ts64519_host(&cwd), None);
            assert!(reused);
            let cloned = cloned.unwrap();
            assert!(cloned.get_source_file(&reference).is_some());
            let (resolved, _, err) = cloned.new_resolver().resolve_module_name(
                "reference",
                &format!("{cwd}/src/nested/probe.ts"),
                ModuleKind::COMMON_JS,
                None,
            );
            assert!(err.is_none());
            let file_name = &resolved.resolved_file_name;
            assert!(file_name.ends_with("/dist/index.d.ts"), "{file_name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // Go: compiler/program_test.go:537 TestImportSourceProgram (ts#63915)
    #[test]
    fn import_source_program() {
        for (name, source, evaluation) in [
            (
                "static",
                r#"import source a from "./a.js";"#,
                r#"import { a as value } from "./a.js";"#,
            ),
            (
                "dynamic",
                r#"import.source("./a.js");"#,
                r#"import("./a.js");"#,
            ),
        ] {
            let content =
                format!(r#"{source}import source b from "missing"; import.source("other");"#);
            let (dir, cwd, config) = ts64519_project(
                &format!("import_source_{name}"),
                r#"{"compilerOptions":{"module":"esnext","noLib":true},"files":["index.ts"]}"#,
                &[("index.ts", &content), ("a.ts", "export const a = 1;")],
            );
            let _scope = crate::core::enter_program(None);
            let index = format!("{cwd}/index.ts");
            let a = format!("{cwd}/a.ts");
            let program = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
            let file = program.get_source_file(&index).unwrap();
            assert!(program.get_source_file(&a).is_none(), "{name}");
            assert!(
                program
                    .resolved_modules
                    .get(file.path())
                    .is_none_or(|resolutions| resolutions.is_empty()),
                "{name}"
            );
            assert!(program.get_unresolved_imports().is_empty(), "{name}");
            assert!(program.unresolved_package_names().is_empty(), "{name}");
            let path = file.path().clone();
            let assert_resolutions = |program: &NewProgram, file: &SourceFile| {
                for specifier in file.imports {
                    let resolved =
                        program.get_resolved_module_from_module_specifier(file, specifier);
                    assert_eq!(
                        resolved.is_some_and(|resolved| resolved.is_resolved()),
                        !is_source_phase_import(specifier.parent()),
                        "{name}"
                    );
                }
            };

            let edited = format!("{evaluation}{}", content.strip_prefix(source).unwrap());
            std::fs::write(dir.join("index.ts"), &edited).unwrap();
            let (program, file, reused) = program.update_program(&path, ts64519_host(&cwd), None);
            assert!(!reused, "{name}");
            assert!(program.get_source_file(&a).is_some(), "{name}");
            assert_resolutions(&program, &file.unwrap());

            std::fs::write(dir.join("index.ts"), &content).unwrap();
            let (program, _, reused) = program.update_program(&path, ts64519_host(&cwd), None);
            assert!(!reused, "{name}");
            assert!(program.get_source_file(&a).is_none(), "{name}");

            std::fs::write(dir.join("index.ts"), format!("{evaluation}{content}")).unwrap();
            let program = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
            let file = program.get_source_file(&index).unwrap();
            assert_resolutions(&program, &file);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // ts#64159 (fileloader.go:747): "A file cannot have a reference to
    // itself" is checked on the resolved file, so a reference without an
    // extension that resolves to its own file is TS1006 too. A reference to
    // another spelling that does not exist stays "not found".
    #[test]
    fn triple_slash_self_reference_is_checked_after_resolution() {
        let (dir, _cwd, config) = ts64519_project(
            "self_reference",
            r#"{"compilerOptions":{"noLib":true},"files":["a.ts","b.ts","c.ts"]}"#,
            &[
                (
                    "a.ts",
                    "/// <reference path=\"a\" />\nexport const a = 1;\n",
                ),
                (
                    "b.ts",
                    "/// <reference path=\"./b.ts\" />\nexport const b = 1;\n",
                ),
                (
                    "c.ts",
                    "/// <reference path=\"./C.ts\" />\nexport const c = 1;\n",
                ),
            ],
        );
        let _scope = crate::core::enter_program(None);
        let cwd = _cwd;
        let program = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
        let codes = |name: &str| {
            let file = program.get_source_file(&format!("{cwd}/{name}")).unwrap();
            program
                .include_processor
                .get_diagnostics(&program)
                .borrow_mut()
                .get_diagnostics_for_file(file.root)
                .iter()
                .map(Diagnostic::code)
                .collect::<Vec<_>>()
        };
        assert_eq!(codes("a.ts"), [1006]);
        assert_eq!(codes("b.ts"), [1006]);
        // On a case-insensitive file system (macOS, Windows) "./C.ts" is c.ts
        // itself, so Go reports TS1006 there too.
        let c_is_self = std::path::Path::new(&format!("{cwd}/C.ts")).exists();
        assert_eq!(codes("c.ts"), [if c_is_self { 1006 } else { 6053 }]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ts#64159 (fileloader.go:724): a triple-slash path reference resolves
    // like Go `ResolveFile`, which drops a trailing separator. So "other/"
    // finds other.ts, and "h/" in h.ts is a self reference (TS1006). N gave
    // TS6231 and TS6054 here.
    #[test]
    fn triple_slash_reference_drops_a_trailing_separator() {
        let (dir, cwd, config) = ts64519_project(
            "trailing_separator",
            r#"{"compilerOptions":{"noLib":true},"files":["main.ts","h.ts"]}"#,
            &[
                (
                    "main.ts",
                    concat!(
                        "/// <reference path=\"other/\" />\n",
                        "/// <reference path=\"./third//\" />\n",
                        "/// <reference path=\"dir/\" />\n",
                        "/// <reference path=\"dir/inner/\" />\n",
                        "/// <reference path=\"fourth.ts/\" />\n",
                        "export {};\n",
                    ),
                ),
                ("other.ts", "declare const otherValue: number;\n"),
                ("third.ts", "declare const thirdValue: number;\n"),
                ("dir.ts", "declare const dirValue: number;\n"),
                ("dir/inner.ts", "declare const innerValue: number;\n"),
                ("fourth.ts", "declare const fourthValue: number;\n"),
                (
                    "h.ts",
                    "/// <reference path=\"h/\" />\nexport const h = 1;\n",
                ),
            ],
        );
        let _scope = crate::core::enter_program(None);
        let program = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
        let codes = |name: &str| {
            let file = program.get_source_file(&format!("{cwd}/{name}")).unwrap();
            program
                .include_processor
                .get_diagnostics(&program)
                .borrow_mut()
                .get_diagnostics_for_file(file.root)
                .iter()
                .map(Diagnostic::code)
                .collect::<Vec<_>>()
        };
        assert_eq!(codes("main.ts"), [] as [i32; 0]);
        assert_eq!(codes("h.ts"), [1006]);
        // program.go:280 `GetSourceFileFromReference` resolves the same way.
        let main = program.get_source_file(&format!("{cwd}/main.ts")).unwrap();
        let referenced: Vec<_> = main
            .referenced_files
            .iter()
            .map(|r| {
                program
                    .get_source_file_from_reference(&main, r)
                    .map(|file| file.file_name().to_string())
            })
            .collect();
        let expected: Vec<_> = [
            "other.ts",
            "third.ts",
            "dir.ts",
            "dir/inner.ts",
            "fourth.ts",
        ]
        .iter()
        .map(|name| Some(format!("{cwd}/{name}")))
        .collect();
        assert_eq!(referenced, expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ts#64159: the program compares paths with the file system's case
    // sensitivity (Go `p.caseSensitivity`), not the N zero value, which
    // compared case-insensitively. On a case-sensitive file system "Proj"
    // and "proj" are different directories:
    // - program.go:1844: the files under proj/src are not under the default
    //   rootDir Proj (TS6059);
    // - program.go:1261: the TS5011 common source directory is "../proj/src"
    //   (N: "./src");
    // - program.go:1006: the baseUrl suggestion is "../proj/src/*" (N:
    //   "./src/*").
    #[test]
    fn program_paths_use_the_file_system_case_sensitivity() {
        if !osvfs_fs().use_case_sensitive_file_names() {
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("ts_goport_ts64159_case_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in [
            ("proj/src/a/x.ts", "export const x = 1;\n"),
            ("proj/src/b/y.ts", "export const y = 1;\n"),
            (
                "Proj/tsconfig.json",
                r#"{"compilerOptions":{"outDir":"../out","noLib":true},"include":["../proj/src"]}"#,
            ),
            (
                "Proj/baseurl.json",
                r#"{"compilerOptions":{"noEmit":true,"noLib":true,"baseUrl":"../proj/src"},"include":["../proj/src"]}"#,
            ),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let cwd = dir.to_string_lossy().replace('\\', "/");
        let sys = System {
            fs: bundled::wrap_fs(osvfs_fs()),
            current_directory: cwd.clone(),
        };
        let _scope = crate::core::enter_program(None);
        let program_diagnostics = |config_name: &str| {
            let (config, errors) = get_parsed_command_line_of_config_file(
                &format!("{cwd}/Proj/{config_name}"),
                None,
                None,
                &sys,
                None,
            );
            assert!(errors.is_empty());
            let config = Rc::new(config.unwrap());
            let program = new_program(ts64519_options(ts64519_host(&cwd), &config, None));
            let mut diagnostics = program.program_diagnostics.clone();
            diagnostics.extend(
                program
                    .include_processor
                    .get_diagnostics(&program)
                    .borrow_mut()
                    .get_global_diagnostics(),
            );
            diagnostics
        };

        let diagnostics = program_diagnostics("tsconfig.json");
        let not_under_root_dir: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == 6059)
            .map(|d| d.message_args.clone())
            .collect();
        assert_eq!(
            not_under_root_dir,
            [
                vec![format!("{cwd}/proj/src/a/x.ts"), format!("{cwd}/Proj")],
                vec![format!("{cwd}/proj/src/b/y.ts"), format!("{cwd}/Proj")],
            ]
        );
        let common_source_directory: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == 5011)
            .map(|d| d.message_args.clone())
            .collect();
        assert_eq!(
            common_source_directory,
            [vec!["tsconfig.json".to_string(), "../proj/src".to_string()]]
        );

        let diagnostics = program_diagnostics("baseurl.json");
        let base_url = diagnostics.iter().find(|d| d.code == 5102).unwrap();
        assert_eq!(
            base_url.message_chain[0].message_args,
            [r#""paths": {"*": ["../proj/src/*"]}"#]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
