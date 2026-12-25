//! Go `internal/compiler/host.go`: the compiler host that reads and parses
//! source files and resolves project references.

use crate::contentmapper::{self, Mapper, Project, SourceFiles};
use crate::frontend::prelude::*;
use crate::gostd::GoError;

/// Go `compiler.CompilerHost`.
// PORT: Go `FS()` returns the `vfs.FS` interface. This returns a shared
// `Rc<dyn Fs>`, so callers can keep it.
// PORT: Go `*ast.SourceFile` is `Arc<SourceFile>`. Go `nil` is `None`.
pub trait CompilerHost {
    fn fs(&self) -> Rc<dyn Fs>;
    fn default_library_path(&self) -> String;
    fn get_current_directory(&self) -> String;
    fn trace(&self, msg: &'static Message, args: Vec<String>);
    fn get_source_file(&self, opts: &SourceFileParseOptions) -> Option<Arc<SourceFile>>;
    // GetContentMappedSourceFile produces the source file for a content-mapped (foreign) file by running
    // the given mapper's transform on the file's content. The caller resolves the mapper (and owns the
    // failure accounting), so implementations must use it as-is. It returns nil if the file cannot be read,
    // or an error if the transform fails or the mapper produces invalid position mappings. Implementations
    // may cache successful results.
    // Go: host.go:25 CompilerHost.GetContentMappedSourceFiles (tsgo#4712)
    // PORT: Go returns `(contentmapper.SourceFiles, error)`; a file that
    // cannot be read is `Ok` with no canonical file.
    fn get_content_mapped_source_files(
        &self,
        parse_options: &SourceFileParseOptions,
        mapper: &Rc<Mapper>,
    ) -> Result<SourceFiles, GoError>;
    // ContentMapperProject returns the project-scoped content mapper used by this host, or nil when the
    // command line has no content mappers. The project owns transform identity and lifecycle state.
    // Go: host.go:28 CompilerHost.ContentMapperProject (tsgo#4712)
    fn content_mapper_project(&self) -> Option<Rc<dyn Project>>;
    fn get_resolved_project_reference(
        &self,
        file_name: &str,
        path: &Path,
    ) -> Option<Rc<ParsedCommandLine>>;

    /// True when `fs()` shows the plain OS file system (Go `sys.FS()`,
    /// maybe behind `cachedvfs`), so a parse worker thread reads the same
    /// files, directories and bytes as this host. Then the loader can use
    /// what the workers read and resolved.
    // PORT: not in Go. Go reads and resolves on the host in every parse
    // task; here the parse workers use the OS file system of their thread.
    fn is_plain_os_fs(&self) -> bool {
        false
    }

    /// The cache where `fs()` keeps its `FileExists`, `DirectoryExists`,
    /// `Realpath` and `GetAccessibleEntries` lookups, when it keeps them
    /// where the parse workers can use them too (`BuildStatCache`). Only
    /// the `tsc -b` host does: its cache lasts for all programs of a build.
    // PORT: not in Go. Go parse tasks share the host's cachedvfs.
    fn stat_cache(&self) -> Option<crate::switch::OfThreads<BuildStatCache>> {
        None
    }

    /// The host's part in resolve ahead (resolve_ahead.rs): the module
    /// resolution keys of its previous program load, the workers' view of
    /// `fs()`, and the check of a worker answer on `fs()`. Only the
    /// language server's project host has it, on the OS file system with
    /// open files over it.
    // PORT: not in Go (perf). Go resolves in every parse task on the host's
    // file system.
    fn resolve_ahead(&self) -> Option<super::resolve_ahead::ResolveAheadHost> {
        None
    }

    /// True when a program load with this host starts parse workers that
    /// parse the queued files ahead of the loader (`FilesParser::parse`).
    /// A host that gives most files from its own cache returns false: the
    /// loader does not use a worker parse of a cached file. With false, the
    /// loader parses each file itself, so the output is the same.
    // PORT: not in Go. Go parses only when the host asks (`GetSourceFile`).
    fn prefetch_parses(&self) -> bool {
        true
    }

    /// True when Go's host gives a bound file: the parse cache of the
    /// language server binds (project/parsecache.go:80). The host of the port
    /// does not, as a program binds its files together (`program::bind_all`).
    /// So `NewProgram::reuse_program` binds the file that it compares: only
    /// the bind tells that a file is a CommonJS module.
    // PORT: not in Go.
    fn binds_files(&self) -> bool {
        false
    }

    /// True when the parse workers of a program load with this host send
    /// the transform requests of the content-mapped files ahead of the
    /// loader, once the loader's first transform opened the mapper project
    /// (`FileLoader::concurrent_content_mapper_transform`). Then
    /// `get_content_mapped_source_files` takes what they made
    /// (`content_mapped_source_files`). The language server's project host
    /// returns false: its parse cache makes each transform, of the editor
    /// text.
    // PORT: not in Go, where the parse goroutines send the transforms.
    fn prefetch_content_mapped(&self) -> bool {
        false
    }

    /// The files that `get_source_file` gives now from the host's own
    /// cache, with no read and no parse, by name. The parse workers of a
    /// program load do not parse these files; they resolve and queue their
    /// references (`FilesParser::parse`). When the map has every root file,
    /// the load starts no worker. The `tsc -b` host shares the parsed
    /// `.d.ts` and `.json` files between the programs of a build; the
    /// language server's project host has the session's parse cache.
    // PORT: not in Go (see `prefetch_parses`). A name, not the full parse
    // options: the workers only guess the options. A cached parse with
    // other options is a cache miss, and the loader then parses the file
    // itself, with the same result.
    fn cached_source_files(&self) -> FxHashMap<String, CachedFile> {
        FxHashMap::default()
    }

    /// What the loads of this process share (`tsgo --lint`). The host then gives
    /// the files of it, and `fs()` answers from it.
    // PORT: not in Go.
    fn shared_loads(&self) -> Option<&Arc<super::shared_loads::SharedLoads>> {
        None
    }

    /// Drops the data that the host keeps for its programs (for example a
    /// snapshot file system). `ls_program` calls it when the last live
    /// program that uses this host is released. The host must not read
    /// files after this.
    // PORT: not in Go. Go's GC frees the host with its last program. The
    // port keeps each program shell (multiprog M2), and the shell keeps its
    // host, so the host lets go of its data instead.
    fn release(&self) {}
}

/// A file that a host gives from its own cache
/// (`CompilerHost::cached_source_files`). It does not keep the file alive.
// PORT: not in Go (see `CompilerHost::prefetch_parses`).
#[derive(Clone, Debug)]
pub struct CachedFile {
    pub file: std::sync::Weak<SourceFile>,
    /// The host gives the file only for these module indicator options.
    /// `None`: for any options.
    pub options: Option<ExternalModuleIndicatorOptions>,
}

impl CachedFile {
    /// A parse that a `tsc` host keeps for later programs: the host gives
    /// it only for the module indicator options that it read, if it read
    /// them (`SourceFileInfo::is_parse_with`).
    #[must_use]
    pub fn kept_parse(file: &Arc<SourceFile>) -> Self {
        let options = file.parse_options.external_module_indicator_options;
        Self {
            file: Arc::downgrade(file),
            options: file.reads_module_indicator_options.then_some(options),
        }
    }

    /// True when the host probably gives the file for a parse with the
    /// module indicator options `options()`. A wrong guess only costs time:
    /// the loader checks each parse.
    pub(crate) fn fits(&self, options: impl FnOnce() -> ExternalModuleIndicatorOptions) -> bool {
        self.options.is_none_or(|read| read == options())
    }
}

/// The body of Go `GetContentMappedSourceFiles` of the compiler host
/// (host.go:100) and of the `tsc -b` project host (build/compilerHost.go:41),
/// with the transform that a parse worker sent for the file
/// (`take_prefetched_mapped`) in place of the host's own request.
// PORT: the worker part is not in Go (see
// `CompilerHost::prefetch_content_mapped`).
pub(crate) fn content_mapped_source_files(
    fs: &dyn Fs,
    project: &dyn Project,
    parse_options: &SourceFileParseOptions,
    mapper: &Rc<Mapper>,
) -> Result<SourceFiles, GoError> {
    let (content, ok) = fs.read_file(&parse_options.file_name);
    if !ok {
        return Ok(SourceFiles::default());
    }
    let prefetched = take_prefetched_mapped(parse_options, &content);
    let files = contentmapper::transform_and_parse_prefetched(
        parse_options,
        &content,
        mapper,
        project,
        prefetched,
    )?;
    contentmapper::check_supplemental_file_name_collisions(&files, &|name: &str| {
        fs.file_exists(name)
    })?;
    Ok(files)
}

/// Go trace callback `func(msg *diagnostics.Message, args ...any)`.
pub type TraceFn = Rc<dyn Fn(&'static Message, Vec<String>)>;

/// Go `compilerHost`.
// PORT: Go unexported type. Other packages only see it through the
// `CompilerHost` interface, so the Rust name is `CompilerHostImpl`.
pub struct CompilerHostImpl {
    current_directory: String,
    fs: Rc<dyn Fs>,
    default_library_path: String,
    // PORT: Go nil interface is `None`.
    extended_config_cache: Option<Rc<dyn ExtendedConfigCache>>,
    trace: TraceFn,
    // tsgo#4712. PORT: Go nil interface is `None`.
    content_mapper_project: Option<Rc<dyn Project>>,
    /// `fs` is `bundled::is_wrapped_os_fs` (maybe behind the cache).
    plain_os_fs: bool,
    /// See `CompilerHost::shared_loads`.
    shared_loads: Option<Arc<super::shared_loads::SharedLoads>>,
}

/// A host on the plain OS file system whose loads share what `loads` has.
// PORT: not in Go.
pub fn new_shared_compiler_host(
    current_directory: &str,
    default_library_path: &str,
    extended_config_cache: Option<Rc<dyn ExtendedConfigCache>>,
    loads: &Arc<super::shared_loads::SharedLoads>,
) -> Rc<dyn CompilerHost> {
    Rc::new(CompilerHostImpl {
        current_directory: current_directory.to_string(),
        fs: loads.fs(),
        default_library_path: default_library_path.to_string(),
        extended_config_cache,
        trace: Rc::new(|_msg: &'static Message, _args: Vec<String>| {}),
        content_mapper_project: None,
        plain_os_fs: true,
        shared_loads: Some(Arc::clone(loads)),
    })
}

// Go: host.go:42 NewCachedFSCompilerHost
// PORT: Go has no `current_directory` parameter since ts#64159, which took
// GetCurrentDirectory out of Go's CompilerHost (program.go:155
// GetCurrentDirectory returns BaseDirectory, the config's). The port's
// `CompilerHost` keeps `get_current_directory`, and the file loader, project
// references, program lookup and go_frontend read it (about 30 calls), so the
// host keeps the directory. Taking it out means moving each call to the
// program's base directory, as Go did.
pub fn new_cached_fs_compiler_host(
    current_directory: &str,
    fs: Rc<dyn Fs>,
    default_library_path: &str,
    extended_config_cache: Option<Rc<dyn ExtendedConfigCache>>,
    trace: Option<TraceFn>,
    content_mapper_project: Option<Rc<dyn Project>>,
) -> Rc<dyn CompilerHost> {
    let plain_os_fs = is_wrapped_os_fs(&fs);
    // PERF: on the plain OS file system, the cache's calls go through the
    // stat cache of the parse workers (`LoaderStatFs`).
    let fs: Rc<dyn Fs> = if plain_os_fs {
        Rc::new(super::files_parser::LoaderStatFs::new(fs))
    } else {
        fs
    };
    new_compiler_host_with(
        current_directory,
        cachedvfs_from(fs),
        default_library_path,
        extended_config_cache,
        trace,
        content_mapper_project,
        plain_os_fs,
    )
}

/// Go `NewCompilerHost` on `fs`, a file system that caches the lookups of
/// `base` (Go `cachedvfs.From(base)`, as the `tsc -b` host makes it). The
/// host shows the plain OS file system (`CompilerHost::is_plain_os_fs`)
/// when `base` is the wrapped OS file system.
// PORT: not in Go. `new_compiler_host` cannot see through the cache.
pub fn new_compiler_host_over(
    current_directory: &str,
    fs: Rc<dyn Fs>,
    base: &Rc<dyn Fs>,
    default_library_path: &str,
) -> Rc<dyn CompilerHost> {
    new_compiler_host_with(
        current_directory,
        fs,
        default_library_path,
        None,
        None,
        None,
        is_wrapped_os_fs(base),
    )
}

// Go: host.go:52 NewCompilerHost
pub fn new_compiler_host(
    current_directory: &str,
    fs: Rc<dyn Fs>,
    default_library_path: &str,
    extended_config_cache: Option<Rc<dyn ExtendedConfigCache>>,
    trace: Option<TraceFn>,
    content_mapper_project: Option<Rc<dyn Project>>,
) -> Rc<dyn CompilerHost> {
    let plain_os_fs = is_wrapped_os_fs(&fs);
    new_compiler_host_with(
        current_directory,
        fs,
        default_library_path,
        extended_config_cache,
        trace,
        content_mapper_project,
        plain_os_fs,
    )
}

/// Go `NewCompilerHost` body. `plain_os_fs`: `fs` shows the plain OS file
/// system (`CompilerHost::is_plain_os_fs`).
fn new_compiler_host_with(
    current_directory: &str,
    fs: Rc<dyn Fs>,
    default_library_path: &str,
    extended_config_cache: Option<Rc<dyn ExtendedConfigCache>>,
    trace: Option<TraceFn>,
    content_mapper_project: Option<Rc<dyn Project>>,
    plain_os_fs: bool,
) -> Rc<dyn CompilerHost> {
    // PORT: Go nil func is `None`.
    let trace = trace.unwrap_or_else(|| Rc::new(|_msg: &'static Message, _args: Vec<String>| {}));
    Rc::new(CompilerHostImpl {
        current_directory: current_directory.to_string(),
        fs,
        default_library_path: default_library_path.to_string(),
        extended_config_cache,
        trace,
        content_mapper_project,
        plain_os_fs,
        shared_loads: None,
    })
}

impl CompilerHost for CompilerHostImpl {
    // Go: host.go:71 (*compilerHost).FS
    fn fs(&self) -> Rc<dyn Fs> {
        self.fs.clone()
    }

    // Go: host.go:75 (*compilerHost).DefaultLibraryPath
    fn default_library_path(&self) -> String {
        self.default_library_path.clone()
    }

    // Go: host.go:84 (*compilerHost).GetCurrentDirectory (at 673a5f17d713; removed by ts#64159; use the program base directory, compiler/program.go:151)
    fn get_current_directory(&self) -> String {
        self.current_directory.clone()
    }

    // Go: host.go:79 (*compilerHost).Trace
    fn trace(&self, msg: &'static Message, args: Vec<String>) {
        (self.trace)(msg, args);
    }

    // Go: host.go:83 (*compilerHost).GetSourceFile
    // PORT: a parse worker may have parsed the file already (`FilesParser`
    // prefetch, `take_prefetched`). A new parse of a path that this thread
    // published before is freeable (`ast::freeable_path`): the last holder
    // frees its nodes and its text, as Go's GC does. Any other parse lives
    // until the process ends.
    fn get_source_file(&self, opts: &SourceFileParseOptions) -> Option<Arc<SourceFile>> {
        let script_kind = ensure_script_kind_from_file_name(&opts.file_name);
        if let Some(loads) = &self.shared_loads {
            let file = loads.source_file(opts, script_kind, &*self.fs)?;
            super::shared_loads::SharedLoads::bind_without_workers(&file);
            return Some(file);
        }
        let freeable = crate::ast::freeable_path(&opts.path);
        let text: FileText = if self.plain_os_fs {
            // PERF: on the plain OS file system a worker read the same
            // bytes, so the file is read once, as in Go. A bundled lib is
            // its embedded text (what `WrappedFs::read_file` copies).
            match take_prefetched(opts, script_kind, None) {
                Prefetched::Parse(file) => return Some(file),
                Prefetched::Text(text) => text,
                Prefetched::Nothing => match bundled_text(&opts.file_name) {
                    Some(text) => text.into(),
                    None => {
                        let (text, ok) = self.fs.read_file(&opts.file_name);
                        if !ok {
                            return None;
                        }
                        FileText::new(text, freeable)
                    }
                },
            }
        } else {
            let (text, ok) = CompilerHost::fs(self).read_file(&opts.file_name);
            if !ok {
                return None;
            }
            // Another file system can show other bytes than the worker's
            // OS file system, so a worker result is used only for the same
            // text.
            match take_prefetched(opts, script_kind, Some(text.as_str())) {
                Prefetched::Parse(file) => return Some(file),
                Prefetched::Text(worker_text) => worker_text,
                Prefetched::Nothing => unpacked_lib_text(&opts.file_name, &text)
                    .unwrap_or_else(|| FileText::new(text, freeable)),
            }
        };
        let _freeable = freeable.then(crate::ast::enter_freeable_parse);
        let file = parse_source_file(opts, text.clone(), script_kind);
        // With parse workers, the bind threads do it: the workers wait for
        // what this thread finds next.
        if super::files_parser::has_parse_workers() || crate::program::bind_after_parse(&file) {
            return Some(file);
        }
        Some(parse_source_file(opts, text, script_kind))
    }

    // Go: host.go:91 (*compilerHost).GetContentMappedSourceFiles (tsgo#4712)
    fn get_content_mapped_source_files(
        &self,
        parse_options: &SourceFileParseOptions,
        mapper: &Rc<Mapper>,
    ) -> Result<SourceFiles, GoError> {
        let Some(project) = &self.content_mapper_project else {
            return Err(contentmapper::ERR_PROJECT_UNAVAILABLE.clone());
        };
        content_mapped_source_files(&*CompilerHost::fs(self), &**project, parse_options, mapper)
    }

    // PORT: not in Go (see `CompilerHost::prefetch_content_mapped`).
    fn prefetch_content_mapped(&self) -> bool {
        true
    }

    // Go: host.go:106 (*compilerHost).ContentMapperProject (tsgo#4712)
    fn content_mapper_project(&self) -> Option<Rc<dyn Project>> {
        self.content_mapper_project.clone()
    }

    // Go: host.go:110 (*compilerHost).GetResolvedProjectReference
    fn get_resolved_project_reference(
        &self,
        file_name: &str,
        path: &Path,
    ) -> Option<Rc<ParsedCommandLine>> {
        let (command_line, _) = get_parsed_command_line_of_config_file_path(
            file_name,
            path.clone(),
            None,
            None, /*optionsRaw*/
            self,
            self.extended_config_cache.as_deref(),
        );
        command_line.map(Into::into)
    }

    fn is_plain_os_fs(&self) -> bool {
        self.plain_os_fs
    }

    fn shared_loads(&self) -> Option<&Arc<super::shared_loads::SharedLoads>> {
        self.shared_loads.as_ref()
    }
}

/// wasm: the unpacked text of bundled lib `file_name` when the file system
/// showed the same `text`. It lives as long as the process, so a parse of
/// it leaks no copy. `None` on native, and for other files.
// PORT: not in Go.
fn unpacked_lib_text(file_name: &str, text: &str) -> Option<FileText> {
    if !cfg!(target_family = "wasm") {
        return None;
    }
    bundled_text(file_name)
        .filter(|&lib| lib == text)
        .map(FileText::from)
}

// PORT: Go passes the `*compilerHost` as a `tsoptions.ParseConfigHost`
// (it has `FS()` and `GetCurrentDirectory()`). Rust needs the explicit impl.
impl ParseConfigHost for CompilerHostImpl {
    fn fs(&self) -> Rc<dyn Fs> {
        self.fs.clone()
    }

    fn get_current_directory(&self) -> String {
        self.current_directory.clone()
    }
}
