//! Go `internal/compiler/program.go` lines 1 to 444: program options, the
//! `Program` struct, construction, update and the simple accessors.
//! The `Program` type is `NewProgram` (the loader contract name), so it does
//! not clash with the program state in program.rs.

use crate::contentmapper::{Mapper, Project};
use crate::frontend::prelude::*;
use crate::gostd::GoError;
use crate::gostd::context::{Context, background};
use std::cell::OnceCell;
use std::sync::Arc;

/// Go `compiler.ProgramOptions`.
// Go: program.go:38 ProgramOptions (ts#64519: it embeds ProgramConfig,
// ProgramHosts and ProgramFactories)
// PORT: Go callers name each embedded part. The Rust literal keeps the flat
// field list, so callers do not change; `split` gives the three parts, and
// the program keeps only the config and the hosts.
// PORT: `CreateCheckerPool` is the `create_checker_pool` argument of
// `ls_program::new_program` (the checker pool stays in program.rs).
// `Tracing` is the process session (`crate::tracing::get`).
#[derive(Clone)]
pub struct ProgramOptions {
    pub host: Rc<dyn CompilerHost>,
    pub config: Rc<ParsedCommandLine>,
    pub use_source_of_project_reference: bool,
    pub single_threaded: Tristate,
    pub typings_location: String,
    pub project_name: String,
    // ts#64299. PORT: a nil Go func is `None`.
    pub create_module_resolver: Option<CreateModuleResolver>,
    // SkipModuleResolution avoids all module and type reference resolution while
    // still collecting import metadata needed for emit.
    pub skip_module_resolution: bool,
}

/// Go `ProgramFactories.CreateModuleResolver` (ts#64299).
pub type CreateModuleResolver = Rc<dyn Fn(ResolverOptions) -> Rc<dyn Resolver>>;

impl ProgramOptions {
    /// The Go embedded parts of the options (ts#64519).
    #[must_use]
    pub fn split(self) -> (ProgramConfig, ProgramHosts, ProgramFactories) {
        (
            ProgramConfig {
                config: self.config,
                use_source_of_project_reference: self.use_source_of_project_reference,
                single_threaded: self.single_threaded,
                typings_location: self.typings_location,
                project_name: self.project_name,
                skip_module_resolution: self.skip_module_resolution,
            },
            ProgramHosts { host: self.host },
            ProgramFactories {
                create_module_resolver: self.create_module_resolver,
            },
        )
    }
}

/// Go `compiler.ProgramConfig`: the options that a program keeps and that
/// an updated program shares (ts#64519).
// Go: program.go:44 ProgramConfig
#[derive(Clone)]
pub struct ProgramConfig {
    pub config: Rc<ParsedCommandLine>,
    pub use_source_of_project_reference: bool,
    pub single_threaded: Tristate,
    pub typings_location: String,
    pub project_name: String,
    // SkipModuleResolution avoids all module and type reference resolution while
    // still collecting import metadata needed for emit.
    pub skip_module_resolution: bool,
}

/// Go `compiler.ProgramHosts` (ts#64519).
// Go: program.go:55 ProgramHosts
// PORT: `Tracing` is the process session (`crate::tracing::get`).
#[derive(Clone)]
pub struct ProgramHosts {
    pub host: Rc<dyn CompilerHost>,
}

/// Go `compiler.ProgramFactories`: used while the program is built, not
/// kept by it (ts#64519).
// Go: program.go:60 ProgramFactories
// PORT: `CreateCheckerPool` is the `create_checker_pool` argument of
// `ls_program::new_program`.
#[derive(Clone, Default)]
pub struct ProgramFactories {
    pub create_module_resolver: Option<CreateModuleResolver>,
}

impl ProgramConfig {
    // Go: program.go:68 (*ProgramConfig).canUseProjectReferenceSource
    pub fn can_use_project_reference_source(&self) -> bool {
        self.use_source_of_project_reference
            && !self
                .config
                .compiler_options()
                .disable_source_of_project_reference_redirect
                .is_true()
    }
}

/// Go `lazyValue[T]`.
// PORT: Go `sync.Once` plus `initialized` is a `OnceCell` (single thread).
// Go stores a `*T` and shares it in `tryReuse`; Rust clones the value.
pub struct LazyValue<T> {
    value: OnceCell<T>,
}

impl<T> Default for LazyValue<T> {
    fn default() -> Self {
        Self {
            value: OnceCell::new(),
        }
    }
}

impl<T: Clone> LazyValue<T> {
    // Go: program.go:78 (*lazyValue[T]).getValue
    pub fn get_value(&self, compute: impl FnOnce() -> T) -> &T {
        self.value.get_or_init(compute)
    }

    /// The value when it is computed, else None (Go `initialized.Load()`,
    /// as `tryReuse` reads it).
    pub fn get(&self) -> Option<&T> {
        self.value.get()
    }

    // Go: program.go:88 (*lazyValue[T]).tryReuse
    pub fn try_reuse(&mut self, from: &LazyValue<T>) {
        if let Some(value) = from.value.get() {
            self.value = OnceCell::from(value.clone());
        }
    }
}

/// Go `compiler.Program`.
// PORT: Go embeds `processedFiles`. Rust holds it in `processed_files` and
// derefs to it, so `self.files` works as in Go.
// PORT: dropped fields: `checkerPool` and `compilerCheckerPool` (the pool
// stays in program.rs), `declarationDiagnosticCache` (declaration emit),
// `knownSymlinks`, `packageNames`, `hasTSFile` and `packagesMap` (language
// service and auto-imports). None of them is read during construction.
// Go: program.go:101 Program (ts#64519: `opts ProgramConfig`, `hosts
// ProgramHosts`, `resolutionData`, `includeProcessor` and
// `moduleResolutionError`)
// PORT: Go `includeProcessor` is `processed_files.include_processor`; its
// `Clone` starts the caches empty (see `IncludeProcessor`).
pub struct NewProgram {
    pub opts: ProgramConfig,
    pub hosts: ProgramHosts,
    /// What the resolvers of this program share (`new_resolver`).
    pub resolution_data: Rc<ResolutionData>,
    /// Made by the first `package_scope_for_path`.
    scope_resolver: OnceCell<DefaultResolver>,
    // ts#64299, ts#64519
    pub module_resolution_error: Option<GoError>,
    // Go `caseSensitivity` (program.go:110, ts#64159) has no field here:
    // `case_sensitivity()` reads the host file system's. It replaces the N
    // zero-value `comparePathsOptions` (case-insensitive compares).
    pub processed_files: ProcessedFiles,
    // Go never sets this field in `NewProgram`; it keeps the zero value.
    pub uses_uri_style_node_core_modules: Tristate,
    // Go `commonSourceDirectory` plus `commonSourceDirectoryOnce`.
    pub common_source_directory: OnceCell<String>,
    pub program_diagnostics: Vec<Diagnostic>,
    pub has_emit_blocking_diagnostics: FxHashSet<Path>,
    // Go `sourceFilesToEmit` plus `sourceFilesToEmitOnce`.
    pub source_files_to_emit: OnceCell<Vec<Arc<SourceFile>>>,
    // Cached unresolved imports for ATA
    pub unresolved_imports: LazyValue<FxHashSet<String>>,
    pub known_symlinks: LazyValue<Arc<KnownSymlinks>>,
    // Used by auto-imports
    pub package_names: LazyValue<Rc<PackageNamesInfo>>,
    // Go `hasTSFileOnce` plus `hasTSFile`.
    pub has_ts_file: OnceCell<bool>,
    // Go `sourceFilesByNodeIDOnce` plus `sourceFilesByNodeID`: the roots of the files.
    pub source_files_by_node_id: OnceCell<FxHashMap<u64, Node>>,
    _drop_old_pins: DropOldPins,
}

impl std::ops::Deref for NewProgram {
    type Target = ProcessedFiles;
    fn deref(&self) -> &ProcessedFiles {
        &self.processed_files
    }
}

impl std::ops::DerefMut for NewProgram {
    fn deref_mut(&mut self) -> &mut ProcessedFiles {
        &mut self.processed_files
    }
}

impl NewProgram {
    // PORT: Go `p.projectReferenceFileMapper` is set by
    // `processAllProgramFiles`. `ProcessedFiles` holds it as `Option`, so this
    // reads it and panics on the Go nil.
    fn shared_mapper(&self) -> &Rc<RefCell<ProjectReferenceFileMapper>> {
        self.project_reference_file_mapper
            .as_ref()
            .expect("program project reference file mapper is not set")
    }

    pub(crate) fn mapper(&self) -> std::cell::Ref<'_, ProjectReferenceFileMapper> {
        self.shared_mapper().borrow()
    }

    // Go: program.go:198 (*Program).newResolver
    /// A resolver on the host that the program has now. After an update that
    /// is not the host of the load. Only the package.json cache is shared.
    pub(super) fn new_resolver(&self) -> DefaultResolver {
        let host = Rc::new(CompilerResolutionHost::new(self.host().clone()));
        self.resolution_data
            .new_resolver(resolution_host(self.shared_mapper(), host))
    }

    /// `new_resolver().get_package_scope_for_path(directory)`.
    // PERF: Go makes a resolver for each question. This question reads the
    // package.json cache and the host, and none of the caches that a resolver
    // has for itself. So one resolver answers all.
    fn package_scope_for_path(&self, directory: &str) -> Option<Arc<InfoCacheEntry>> {
        self.scope_resolver
            .get_or_init(|| self.new_resolver())
            .get_package_scope_for_path(directory)
    }

    // Go: program.go:152 (*Program).FileExists
    pub fn file_exists(&self, path: &str) -> bool {
        self.host().fs().file_exists(path)
    }

    // Go: program.go:165 (*Program).ContentMapperProject (tsgo#4712)
    pub fn content_mapper_project(&self) -> Option<Rc<dyn Project>> {
        self.hosts.host.content_mapper_project()
    }

    // Go: program.go:157 (*Program).BaseDirectory (ts#64159, rule R1)
    /// The directory that the program's paths resolve against: the config
    /// file's directory, or the current directory without a config file
    /// (`ParsedCommandLine.BaseDirectory()`, which is
    /// `ParsedCommandLine::get_current_directory` here).
    // PORT: a hand-built `ParsedCommandLine` with no current directory (the
    // compiler test harness until its ts#64159 part, harnessutil.go:208)
    // gives the host's current directory, as N did.
    pub fn base_directory(&self) -> String {
        let base_directory = self.opts.config.get_current_directory();
        if base_directory.is_empty() {
            return self.host().get_current_directory();
        }
        base_directory.to_string()
    }

    // Go: program.go:161 (*Program).GetCurrentDirectory (ts#64159)
    // PORT: the path keys of the program's files are made against the
    // host's current directory (`FileLoader::to_path`); Go N' keys rooted
    // names with no directory. Sites that make such keys use
    // `host().get_current_directory()`.
    pub fn get_current_directory(&self) -> String {
        self.base_directory()
    }

    // Go: program.go:170 (*Program).GetGlobalTypingsCacheLocation
    pub fn get_global_typings_cache_location(&self) -> String {
        self.opts.typings_location.clone()
    }

    // Go: program.go:175 (*Program).GetNearestAncestorDirectoryWithPackageJson
    pub fn get_nearest_ancestor_directory_with_package_json(&self, dirname: &str) -> String {
        let scoped = self.package_scope_for_path(dirname);
        if let Some(scoped) = scoped
            && scoped.exists()
        {
            return scoped.package_directory.clone();
        }
        String::new()
    }

    // Go: program.go:184 (*Program).GetPackageJsonInfo
    pub fn get_package_json_info(&self, pkg_json_path: &str) -> Option<Arc<InfoCacheEntry>> {
        let directory = get_directory_path(pkg_json_path);
        let scoped = self.package_scope_for_path(&directory);
        if let Some(scoped) = scoped
            && scoped.exists()
            && scoped.package_directory == directory
        {
            return Some(scoped);
        }
        None
    }

    // Go: program.go:194 (*Program).PackageJsonCacheEntries (tsgo#4301)
    // PackageJsonCacheEntries iterates on all package json cache entries.
    // PORT: the loader's resolver also has the lookups of the parse workers.
    // Only a default resolver uses workers.
    pub fn package_json_cache_entries(
        &self,
        f: impl FnMut(&Path, PackageJsonCacheEntry<'_>) -> bool,
    ) {
        let resolver = self.resolver.as_ref();
        match resolver.and_then(|resolver| resolver.as_default_resolver()) {
            Some(resolver) => resolver.package_json_cache_entries(&self.resolution_data, f),
            None => self.resolution_data.package_json_cache_entries(f),
        }
    }

    // Go: program.go:205 (*Program).GetRedirectTargets
    // GetRedirectTargets returns the list of file paths that redirect to the given path.
    // These are files from the same package (same name@version) installed in different locations.
    pub fn get_redirect_targets(&self, path: &Path) -> Vec<String> {
        self.redirect_targets_map
            .as_ref()
            .and_then(|targets| targets.get(path))
            .cloned()
            .unwrap_or_default()
    }

    // Go: program.go:213 (*Program).GetSourceOfProjectReferenceIfOutputIncluded
    // gets the original file that was included in program
    // this returns original source file name when including output of project reference
    // otherwise same name
    pub fn get_source_of_project_reference_if_output_included(
        &self,
        file: &dyn HasFileName,
    ) -> String {
        if let Some(source) = self
            .output_file_to_project_reference_source
            .as_ref()
            .and_then(|sources| sources.get(file.path()))
        {
            return source.clone();
        }
        file.file_name().to_string()
    }

    // Go: program.go:221 (*Program).GetProjectReferenceFromSource
    pub fn get_project_reference_from_source(
        &self,
        path: &Path,
    ) -> Option<Rc<SourceOutputAndProjectReference>> {
        self.mapper().get_project_reference_from_source(path)
    }

    // Go: program.go:226 (*Program).IsSourceFromProjectReference
    pub fn is_source_from_project_reference(&self, path: &Path) -> bool {
        self.mapper().is_source_from_project_reference(path)
    }

    // Go: program.go:230 (*Program).GetProjectReferenceFromOutputDts
    pub fn get_project_reference_from_output_dts(
        &self,
        path: &Path,
    ) -> Option<Rc<SourceOutputAndProjectReference>> {
        self.mapper().get_project_reference_from_output_dts(path)
    }

    // Go: program.go:234 (*Program).GetResolvedProjectReferenceFor
    pub fn get_resolved_project_reference_for(
        &self,
        path: &Path,
    ) -> (Option<Rc<ParsedCommandLine>>, bool) {
        self.mapper().get_resolved_reference_for(path)
    }

    // Go: program.go:238 (*Program).GetRedirectForResolution
    pub fn get_redirect_for_resolution(
        &self,
        file: &dyn HasFileName,
    ) -> Option<Rc<ParsedCommandLine>> {
        let (redirect, _) = self.mapper().get_redirect_for_resolution(file);
        redirect
    }

    // Go: program.go:243 (*Program).GetParseFileRedirect
    pub fn get_parse_file_redirect(&self, file_name: &str) -> String {
        self.mapper()
            .get_parse_file_redirect(&new_has_file_name(file_name, &self.to_path(file_name)))
    }

    // Go: program.go:252 (*Program).GetResolvedProjectReferences
    pub fn get_resolved_project_references(&self) -> Vec<Option<Rc<ParsedCommandLine>>> {
        self.mapper().get_resolved_project_references()
    }

    // Go: program.go:256 (*Program).RangeResolvedProjectReference
    pub fn range_resolved_project_reference(
        &self,
        f: impl FnMut(
            &Path,
            Option<&Rc<ParsedCommandLine>>,
            Option<&Rc<ParsedCommandLine>>,
            usize,
        ) -> bool,
    ) -> bool {
        self.mapper().range_resolved_project_reference(f)
    }

    // Go: program.go:260 (*Program).RangeResolvedProjectReferenceInChildConfig
    pub fn range_resolved_project_reference_in_child_config(
        &self,
        child_config: &Rc<ParsedCommandLine>,
        f: impl FnMut(
            &Path,
            Option<&Rc<ParsedCommandLine>>,
            Option<&Rc<ParsedCommandLine>>,
            usize,
        ) -> bool,
    ) -> bool {
        self.mapper()
            .range_resolved_project_reference_in_child_config(child_config, f)
    }

    // Go: program.go:267 (*Program).CaseSensitivity (ts#64159)
    // PORT: the Rust tspath helpers take `ComparePathsOptions` for Go
    // `CaseSensitivity`. The current directory is empty, as in the N zero
    // value: the Go callers pass rooted paths.
    pub fn case_sensitivity(&self) -> ComparePathsOptions {
        ComparePathsOptions {
            use_case_sensitive_file_names: self.use_case_sensitive_file_names(),
            current_directory: String::new(),
        }
    }

    // Go: program.go:271 (*Program).UseCaseSensitiveFileNames
    pub fn use_case_sensitive_file_names(&self) -> bool {
        self.host().fs().use_case_sensitive_file_names()
    }

    // Go: program.go:275 (*Program).UsesUriStyleNodeCoreModules
    pub fn uses_uri_style_node_core_modules(&self) -> Tristate {
        self.uses_uri_style_node_core_modules
    }

    // Go: program.go:282 (*Program).GetSourceFileFromReference
    pub fn get_source_file_from_reference(
        &self,
        origin: &SourceFile,
        r: &FileReference,
    ) -> Option<Arc<SourceFile>> {
        find_source_file_from_reference(
            origin.file_name(),
            r,
            self.options(),
            &self.command_line().content_mapper_extensions(),
            self.use_case_sensitive_file_names(),
            |file_name| self.get_source_file_with_redirect(file_name, &self.to_path(file_name)),
        )
    }
}

// Go: program.go:282 (*Program).GetSourceFileFromReference
// PORT: a function of the inputs, for this program and for its shared state
// on the checker threads (`program/go_frontend.rs`). `get_source_file` is Go
// `getSourceFileWithRedirect`.
/** This should have similar behavior to 'processSourceFile' without diagnostics or mutation. */
pub(crate) fn find_source_file_from_reference<T>(
    origin_file_name: &str,
    r: &FileReference,
    options: &CompilerOptions,
    content_mapper_extensions: &[String],
    use_case_sensitive_file_names: bool,
    get_source_file: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    // TODO: The module loader in corsa is fairly different than strada, it should probably be able to expose this functionality at some point,
    // rather than redoing the logic approximately here, since most of the related logic now lives in module.Resolver
    // Still, without the failed lookup reporting that only the loader does, this isn't terribly complicated

    // ts#64159 (program.go:280): Go `ResolveFile` drops a trailing
    // separator (N: `ResolvePath` kept it).
    let file_name = resolve_path_without_trailing_directory_separator(
        &get_directory_path(origin_file_name),
        &[&r.file_name],
    );
    let supported_extensions_base = get_supported_extensions(options, content_mapper_extensions);
    let supported_extensions = get_supported_extensions_with_json_if_resolve_json_module(
        Some(options),
        supported_extensions_base,
    );
    let allow_non_ts_extensions = options.allow_non_ts_extensions.is_true();
    if has_extension(&file_name) {
        if !allow_non_ts_extensions {
            let canonical_file_name =
                get_canonical_file_name(&file_name, use_case_sensitive_file_names);
            let supported = supported_extensions.iter().any(|group| {
                let group: Vec<&str> = group.iter().map(|ext| &**ext).collect();
                file_extension_is_one_of(&canonical_file_name, &group)
            });
            if !supported {
                return None; // unsupported extensions are forced to fail
            }
        }

        return get_source_file(&file_name);
    }
    if allow_non_ts_extensions {
        let extensionless = get_source_file(&file_name);
        if extensionless.is_some() {
            return extensionless;
        }
    }

    // Only try adding extensions from the first supported group (which should be .ts/.tsx/.d.ts)
    supported_extensions[0]
        .iter()
        .find_map(|ext| get_source_file(&format!("{file_name}{ext}")))
}

/// Go `NewProgram` with a context that nothing cancels.
pub fn new_program(opts: ProgramOptions) -> NewProgram {
    let program = new_program_with_context(&background(), opts);
    program.expect("nothing cancels the load")
}

// Go: program.go:322 NewProgram (ts#64085)
/// Stops loading new source files when `ctx` is cancelled. An in-progress file
/// read, parse, or module resolution must finish first.
// PORT: only the loads of `tsc`, `tsc -w` and `tsc -b` have a context that can
// be cancelled. Go gives the others `context.WithoutCancel` or
// `context.Background()`, so they call `new_program`.
pub fn new_program_with_context(
    ctx: &Context,
    opts: ProgramOptions,
) -> Result<NewProgram, GoError> {
    let (config, hosts, factories) = opts.split();
    new_program_of_parts(ctx, config, hosts, factories)
}

/// Go `NewProgram(ProgramOptions{ProgramConfig: .., ProgramHosts: ..,
/// ProgramFactories: ..})` (ts#64519).
fn new_program_of_parts(
    ctx: &Context,
    config: ProgramConfig,
    hosts: ProgramHosts,
    factories: ProgramFactories,
) -> Result<NewProgram, GoError> {
    if let Some(err) = ctx.err() {
        return Err(err);
    }
    let config_file_path = &config.config.compiler_options().config_file_path;
    let _trace = crate::tracing::push(
        crate::tracing::Phase::Program,
        "createProgram",
        &[("configFilePath", config_file_path)],
        true,
    );
    // PORT: Go builds `p` with a zero `processedFiles` and then calls
    // `p.SingleThreaded()`. `ProcessedFiles` has no zero value, so the files
    // are processed first. `SingleThreaded` reads only `opts`.
    let single_threaded = single_threaded(&config);
    let (processed_files, resolution_data, module_resolution_error) = process_all_program_files(
        ctx,
        config.clone(),
        hosts.clone(),
        factories,
        single_threaded,
    )?;
    let mut p = NewProgram {
        opts: config,
        hosts,
        resolution_data,
        scope_resolver: OnceCell::new(),
        module_resolution_error,
        processed_files,
        uses_uri_style_node_core_modules: Tristate::default(),
        common_source_directory: OnceCell::new(),
        program_diagnostics: Vec::new(),
        has_emit_blocking_diagnostics: FxHashSet::default(),
        source_files_to_emit: OnceCell::new(),
        unresolved_imports: LazyValue::default(),
        known_symlinks: LazyValue::default(),
        package_names: LazyValue::default(),
        has_ts_file: OnceCell::new(),
        source_files_by_node_id: OnceCell::new(),
        _drop_old_pins: DropOldPins::default(),
    };
    p.init_checker_pool();
    p.verify_compiler_options();
    match ctx.err() {
        Some(err) => Err(err),
        None => Ok(p),
    }
}

impl NewProgram {
    // Go: program.go:354 (*Program).UpdateProgram
    // Return an updated program for which it is known that only the file with the given path has changed.
    // In addition to a new program, return a boolean indicating whether the data of the old program was reused.
    // The returned source file is the changed file as acquired through newHost; it is None
    // only if the host cannot locate the file (e.g. it was deleted).
    // PORT: the `createCheckerPool` parameter is `ls_program::update_program`'s.
    // PORT: a nil `createModuleResolver` is `None` (ts#64299). Since ts#64519
    // a new program gets the factory that the caller passes, not the old
    // program's: the program does not keep its factories.
    // PORT: only the language server updates a program, with a context that
    // nothing cancels (Go project.go `context.WithoutCancel`), so this has none.
    pub fn update_program(
        &self,
        changed_file_path: &Path,
        new_host: Rc<dyn CompilerHost>,
        create_module_resolver: Option<CreateModuleResolver>,
    ) -> (NewProgram, Option<Arc<SourceFile>>, bool) {
        match self.reuse_program(
            changed_file_path,
            new_host.clone(),
            create_module_resolver.clone(),
        ) {
            (Some(result), new_file, true) => (result, new_file, true),
            (_, new_file, _) => {
                let (config, hosts) = (self.opts.clone(), ProgramHosts { host: new_host });
                let factories = ProgramFactories {
                    create_module_resolver,
                };
                let program = new_program_of_parts(&background(), config, hosts, factories);
                (program.expect("nothing cancels the load"), new_file, false)
            }
        }
    }

    // ReuseProgram attempts to produce a new program by replacing only
    // changedFilePath in place, reusing the rest of p. It returns
    // (newProgram, newFile, true) on success, or (nil, newFile, false) when the
    // file cannot be replaced in place. Unlike UpdateProgram, it never constructs a
    // full fallback program, so callers that build their own fallback (e.g. with a
    // different host) do not pay for a discarded program build.
    // Go: program.go:383 (*Program).ReuseProgram (ts#65104)
    // PORT: Go nil `*Program` is `None`. The `createCheckerPool` parameter is
    // `ls_program::update_program`'s. Since ts#64519 Go does not call
    // `createModuleResolver` here: a clone reuses the resolutions.
    // PORT: tsgo#4712 Go copies `contentMapperOptionDiagnostics` into the new
    // program. `NewProgram` has no field for them: the program version keeps
    // them (`program/go_frontend.rs` `content_mapper_option_diagnostics_of`).
    pub fn reuse_program(
        &self,
        changed_file_path: &Path,
        new_host: Rc<dyn CompilerHost>,
        _create_module_resolver: Option<CreateModuleResolver>,
    ) -> (Option<NewProgram>, Option<Arc<SourceFile>>, bool) {
        // PORT: Go dereferences a nil old file and panics; so does this.
        let old_file = self
            .files_by_path
            .get(changed_file_path)
            .cloned()
            .expect("changed file is not in the program");
        // tsgo#4712
        let new_file;
        let mut old_supplemental_files: Vec<Arc<SourceFile>> = Vec::new();
        let mut new_supplemental_files: Vec<Arc<SourceFile>> = Vec::new();
        if !old_file.content_mapper().is_empty() {
            // Content-mapped files are produced by running an external transform, which a plain reparse can't
            // reproduce. Re-run the transform through the host; any failure (or a missing file) falls back to
            // a full rebuild so the file loader's failure policy runs.
            // PORT: Go passes a nil mapper to the host when the new config
            // has none for the file, and the transform then fails; here that
            // is the same fallback.
            let Some(mapper) = self
                .opts
                .config
                .get_content_mapper_for_file_name(old_file.file_name())
            else {
                return (None, None, false);
            };
            match new_host.get_content_mapped_source_files(old_file.parse_options(), &mapper) {
                Ok(files) => {
                    new_file = files.canonical;
                    old_supplemental_files = old_file.supplemental_source_files().to_vec();
                    new_supplemental_files = files.supplemental;
                }
                Err(_) => return (None, None, false),
            }
        } else {
            new_file = new_host.get_source_file(&self.parse_options_of(&old_file));
        }
        if new_host.binds_files() {
            for file in new_file.iter().chain(&new_supplemental_files) {
                crate::program::bind_file_outside_program(file.root);
            }
        }

        // If this file is part of a package redirect group (same package installed in multiple
        // node_modules locations), we need to rebuild the program because the redirect targets
        // might need recalculation.
        let in_redirect_files = self
            .redirect_files_by_path
            .as_ref()
            .is_some_and(|redirects| redirects.contains_key(changed_file_path));
        let is_redirect_target = self
            .redirect_targets_map
            .as_ref()
            .is_some_and(|targets| targets.contains_key(changed_file_path));
        if in_redirect_files || is_redirect_target {
            return (None, new_file, false);
        }

        // #4792: `canReplaceFileInProgram` is a program method.
        // ts#64519: a program whose module resolver failed is built again.
        if self.module_resolution_error.is_some()
            || !self.can_replace_file_in_program(&old_file, new_file.as_deref())
        {
            return (None, new_file, false);
        }
        let new_file = new_file.expect("checked by can_replace_file_in_program");
        if !self.has_same_synthetic_imports(&old_file, &new_file) {
            return (None, Some(new_file), false);
        }
        if old_supplemental_files.len() != new_supplemental_files.len() {
            return (None, Some(new_file), false);
        }
        for (old_supplemental, new_supplemental) in
            old_supplemental_files.iter().zip(&new_supplemental_files)
        {
            if old_supplemental.path() != new_supplemental.path()
                || !self.can_replace_file_in_program(old_supplemental, Some(&**new_supplemental))
                || !self.has_same_synthetic_imports(old_supplemental, new_supplemental)
            {
                return (None, Some(new_file), false);
            }
        }
        // TODO: reverify compiler options when config has changed?
        // PORT: Go copies the `processedFiles` struct and shares its maps.
        // Rust clones it.
        let mut result = NewProgram {
            opts: self.opts.clone(),
            hosts: ProgramHosts { host: new_host },
            resolution_data: Rc::new(self.resolution_data.as_ref().clone()),
            scope_resolver: OnceCell::new(),
            module_resolution_error: None,
            processed_files: self.processed_files.clone(),
            uses_uri_style_node_core_modules: self.uses_uri_style_node_core_modules,
            common_source_directory: OnceCell::new(),
            program_diagnostics: self.program_diagnostics.clone(),
            has_emit_blocking_diagnostics: self.has_emit_blocking_diagnostics.clone(),
            source_files_to_emit: OnceCell::new(),
            unresolved_imports: LazyValue::default(),
            known_symlinks: LazyValue::default(),
            package_names: LazyValue::default(),
            has_ts_file: OnceCell::new(),
            source_files_by_node_id: OnceCell::new(),
            _drop_old_pins: DropOldPins::default(),
        };
        result
            .unresolved_imports
            .try_reuse(&self.unresolved_imports);
        result.known_symlinks.try_reuse(&self.known_symlinks);
        result.package_names.try_reuse(&self.package_names);
        // PORT: Go `core.FindIndex` returns -1 and the index panics; so does this.
        let index = result
            .files
            .iter()
            .position(|file| file.path() == new_file.path())
            .expect("changed file is not in the file list");
        let files = Arc::make_mut(&mut result.processed_files.files);
        let files_by_path = Arc::make_mut(&mut result.processed_files.files_by_path);
        files[index] = new_file.clone();
        files_by_path.insert(new_file.path().clone(), new_file.clone());
        // tsgo#4712
        for (old_supplemental, new_supplemental) in
            old_supplemental_files.iter().zip(&new_supplemental_files)
        {
            // PORT: Go `core.FindIndex` returns -1 and the index panics; so does this.
            let supplemental_index = files
                .iter()
                .position(|file| Arc::ptr_eq(file, old_supplemental))
                .expect("supplemental file is not in the file list");
            files[supplemental_index] = new_supplemental.clone();
            files_by_path.insert(new_supplemental.path().clone(), new_supplemental.clone());
        }
        for file in std::iter::once(&new_file).chain(&new_supplemental_files) {
            result.replace_synthetic_imports(file);
        }
        // Go: includeprocessor.go:28 updateFileIncludeProcessor (at
        // 673a5f17d713; removed by ts#64519: each program has its own
        // includeProcessor). The `IncludeProcessor` clone above starts its
        // caches empty.
        result.init_checker_pool();
        (Some(result), Some(new_file), true)
    }

    // Go: program.go:472 (*Program).initCheckerPool
    // PORT: the checker pool stays in program.rs (`ls_program`), so only the
    // check is kept.
    pub fn init_checker_pool(&mut self) {
        if !self.finished_processing {
            panic!("Program must finish processing files before initializing checker pool");
        }
    }

    /// Go `file.ParseOptions()` of a file of this program: the options that
    /// `FileLoader::parse_source_file` gave the host. A watch build can keep
    /// a parse with older module indicator options that it did not read
    /// (`SourceFileInfo::is_parse_with`).
    #[must_use]
    pub fn parse_options_of(&self, file: &SourceFile) -> SourceFileParseOptions {
        let mut options = file.parse_options().clone();
        if file.content_mapper().is_empty() {
            options.external_module_indicator_options = get_external_module_indicator_options(
                file.file_name(),
                &self.mapper().get_compiler_options_for_file(file),
                &self.get_source_file_meta_data(file.path()),
            );
        }
        options
    }

    // Go: program.go:491 (*Program).canReplaceFileInProgram (ts#65104)
    // #4792: a method, so each import also compares its resolution mode.
    pub fn can_replace_file_in_program(
        &self,
        file1: &SourceFile,
        file2: Option<&SourceFile>,
    ) -> bool {
        let Some(file2) = file2 else {
            return false;
        };
        self.parse_options_of(file1) == *file2.parse_options()
            && file1.virtual_file_name() == file2.virtual_file_name()
            // tsgo#4712
            && file1.script_kind == file2.script_kind
            && is_external_or_common_js_module(file1.root)
                == is_external_or_common_js_module(file2.root)
            && file1.uses_uri_style_node_core_modules == file2.uses_uri_style_node_core_modules
            && slices_equal_func(&file1.imports, &file2.imports, |n1, n2| {
                equal_module_specifiers(*n1, *n2)
                    && self.get_mode_for_usage_location(file1, *n1)
                        == self.get_mode_for_usage_location(file2, *n2)
                    // ts#63915
                    && is_source_phase_import(n1.parent()) == is_source_phase_import(n2.parent())
            })
            && slices_equal_func(
                &file1.module_augmentations,
                &file2.module_augmentations,
                |n1, n2| equal_module_augmentation_names(*n1, *n2),
            )
            && file1.ambient_module_names == file2.ambient_module_names
            && slices_equal_func(
                &file1.referenced_files,
                &file2.referenced_files,
                equal_file_references,
            )
            && slices_equal_func(
                &file1.type_reference_directives,
                &file2.type_reference_directives,
                equal_file_references,
            )
            && slices_equal_func(
                &file1.lib_reference_directives,
                &file2.lib_reference_directives,
                equal_file_references,
            )
            && equal_check_js_directives(
                file1.check_js_directive.as_ref(),
                file2.check_js_directive.as_ref(),
            )
    }
}

/// Go `slices.EqualFunc`.
fn slices_equal_func<T>(s1: &[T], s2: &[T], eq: impl Fn(&T, &T) -> bool) -> bool {
    s1.len() == s2.len() && s1.iter().zip(s2).all(|(v1, v2)| eq(v1, v2))
}

impl NewProgram {
    // Go: program.go:514 (*Program).hasSameSyntheticImports (ts#65104)
    /// Reports whether `new_file` needs the same synthetic tslib and JSX runtime imports that
    /// `old_file` was loaded with. Their resolutions do not depend on the text of the file, so
    /// a program can be reused across the edit when they match.
    fn has_same_synthetic_imports(&self, old_file: &SourceFile, new_file: &SourceFile) -> bool {
        self.get_import_helpers_import_specifier(old_file.path())
            .is_some()
            == self.needs_import_helpers_import_specifier(new_file)
            && self.get_jsx_runtime_import_specifier(old_file.path()).0
                == self.jsx_runtime_import_specifier(new_file)
    }

    // Go: program.go:527 (*Program).replaceSyntheticImports (ts#65104)
    /// Makes the synthetic imports of `file` again, which replaced another version of the file:
    /// the parent of the existing ones is the old version.
    fn replace_synthetic_imports(&mut self, file: &SourceFile) {
        let path = file.path();
        let files = &mut self.processed_files;
        let factory = NodeFactory::with_memory(NodeMemory::default());
        let mut replaced = false;
        if let Some(helpers) = &mut files.import_helpers_import_specifiers
            && helpers.contains_key(path)
        {
            let specifier = new_synthetic_import(&factory, EXTERNAL_HELPERS_MODULE_NAME_TEXT, file);
            Arc::make_mut(helpers).insert(path.clone(), specifier);
            replaced = true;
        }
        if let Some(jsx_imports) = &mut files.jsx_runtime_import_specifiers
            && jsx_imports.contains_key(path)
            && let Some(jsx_import) = Arc::make_mut(jsx_imports).get_mut(path)
        {
            jsx_import.specifier =
                new_synthetic_import(&factory, &jsx_import.module_reference, file);
            replaced = true;
        }
        if replaced {
            files.synthetic_imports.replace(path, &factory);
        }
    }

    // Go: program.go:553 (*Program).needsImportHelpersImportSpecifier
    pub fn needs_import_helpers_import_specifier(&self, file: &SourceFile) -> bool {
        let (redirect, _) = self.mapper().get_redirect_for_resolution(file);
        let options_for_file = get_compiler_options_with_redirect(
            self.opts.config.compiler_options(),
            redirect
                .as_deref()
                .map(|r| r as &dyn ModuleResolvedProjectReference),
        );
        if !options_for_file.import_helpers.is_true() {
            return false;
        }
        let is_java_script_file = file.is_js();
        let is_external_module_file = file.external_module_indicator.is_some();
        if !is_java_script_file
            && (file.is_declaration_file
                || (!options_for_file.get_isolated_modules() && !is_external_module_file))
        {
            return false;
        }
        true
    }

    // Go: program.go:567 (*Program).jsxRuntimeImportSpecifier (tsgo#4712)
    pub fn jsx_runtime_import_specifier(&self, file: &SourceFile) -> String {
        if !file.is_js() && file.script_kind != ScriptKind::TSX {
            return String::new();
        }
        let (redirect, _) = self.mapper().get_redirect_for_resolution(file);
        let options_for_file = get_compiler_options_with_redirect(
            self.opts.config.compiler_options(),
            redirect
                .as_deref()
                .map(|r| r as &dyn ModuleResolvedProjectReference),
        );
        get_jsx_runtime_import(
            &get_jsx_implicit_import_base(&options_for_file, file),
            &options_for_file,
        )
    }
}

// Go: program.go:576 equalModuleSpecifiers
pub fn equal_module_specifiers(n1: Node, n2: Node) -> bool {
    n1.kind() == n2.kind() && (!is_string_literal(n1) || n1.text() == n2.text())
}

// Go: program.go:580 equalModuleAugmentationNames
pub fn equal_module_augmentation_names(n1: Node, n2: Node) -> bool {
    n1.kind() == n2.kind() && n1.text() == n2.text()
}

// Go: program.go:584 equalFileReferences
pub fn equal_file_references(f1: &FileReference, f2: &FileReference) -> bool {
    f1.file_name == f2.file_name
        && f1.resolution_mode == f2.resolution_mode
        && f1.preserve == f2.preserve
}

// Go: program.go:588 equalCheckJSDirectives
pub fn equal_check_js_directives(
    d1: Option<&CheckJsDirective>,
    d2: Option<&CheckJsDirective>,
) -> bool {
    match (d1, d2) {
        (None, None) => true,
        (Some(d1), Some(d2)) => d1.enabled == d2.enabled,
        _ => false,
    }
}

impl NewProgram {
    // Go: program.go:592 (*Program).SourceFiles
    pub fn source_files(&self) -> &[Arc<SourceFile>] {
        &self.files
    }

    // Go: program.go:593 (*Program).DuplicateSourceFiles
    pub fn duplicate_source_files(&self) -> &[DuplicateSourceFile] {
        &self.duplicate_source_files
    }

    // Go: program.go:594 (*Program).Options
    pub fn options(&self) -> &CompilerOptions {
        self.opts.config.compiler_options()
    }

    // Go: program.go:598 (*Program).GetContentMapper (tsgo#4712)
    // GetContentMapper returns the content mapper that produced the given source file, or nil if the
    // file was not produced by a content mapper.
    pub fn get_content_mapper(&self, file: &SourceFile) -> Option<Rc<Mapper>> {
        if file.content_mapper().is_empty() {
            return None;
        }
        let mapper = self
            .opts
            .config
            .get_content_mapper_for_file_name(file.file_name())?;
        if mapper.identity() == file.content_mapper() {
            return Some(mapper);
        }
        None
    }

    // Go: program.go:880 (*Program).getContentMapperModuleFormatDiagnostic (ts#65432)
    /// The error of a content-mapped file whose virtual extension has another module format
    /// than its declaration output. The declaration path depends on all files of the program,
    /// so the load does not report this.
    pub fn get_content_mapper_module_format_diagnostic(
        &self,
        file: &SourceFile,
    ) -> Option<Diagnostic> {
        if file.is_content_mapper_failure_stub()
            || file.is_content_mapper_supplemental()
            || is_json_source_file(file.root)
        {
            return None;
        }
        let mapper = self.get_content_mapper(file)?;
        let redirect = self.get_redirect_for_resolution(file);
        let (options, host): (&CompilerOptions, &dyn OutputPathsHost) = match &redirect {
            Some(config) => (config.compiler_options(), &**config),
            None => (self.options(), self),
        };
        let declaration_path =
            get_output_declaration_file_name_worker(file.file_name(), options, host);
        let virtual_file_name = file.virtual_file_name();
        let format = |file_name: &str| {
            let mut package_json_type = String::new();
            if !self.opts.skip_module_resolution
                && let Some(scope) = self.package_scope_for_path(&get_directory_path(file_name))
                && let Some(contents) = scope.get_contents()
            {
                (package_json_type, _) = contents.header_fields.type_.get_value();
            }
            get_implied_node_format_for_file(file_name, &package_json_type)
        };
        if format(virtual_file_name) == format(&declaration_path) {
            return None;
        }
        Some(new_diagnostic(
            file.root,
            TextRange::new(0, 0),
            diag::The_content_mapper_0_returned_virtual_extension_1_whose_module_format_does_not_match_declaration_output_2,
            args![
                mapper.diagnostic_name(),
                try_get_extension_from_path(virtual_file_name),
                get_base_file_name(&declaration_path)
            ],
        ))
    }

    // Go: program.go:609 (*Program).ContentMapperExtensionForFileName (tsgo#4712, ts#65047)
    pub fn content_mapper_extension_for_file_name(&self, file_name: &str) -> String {
        self.opts
            .config
            .content_mapper_extension_for_file_name(file_name)
    }

    // Go: program.go:613 (*Program).ContentMapperExtensionRewrites (ts#64581)
    pub fn content_mapper_extension_rewrites(&self) -> &[ExtensionRewrite] {
        self.opts.config.content_mapper_extension_rewrites()
    }

    // Go: program.go:616 (*Program).CommandLine
    pub fn command_line(&self) -> &Rc<ParsedCommandLine> {
        &self.opts.config
    }

    // Go: program.go:617 (*Program).Host
    pub fn host(&self) -> &Rc<dyn CompilerHost> {
        &self.hosts.host
    }

    /// Empties the caches of the resolver of this program's load
    /// (`module::Caches::release`). `ls_program` calls it when no live
    /// program shares this load's processed files: Go `UpdateProgram`
    /// shares them, resolver included, with each clone.
    // PORT: not in Go. Go's GC frees the resolver with its last program; the
    // port keeps the program shell (multiprog M2).
    pub fn release_resolver_caches(&self) {
        if let Some(resolver) = &self.resolver {
            resolver.release_caches();
        }
    }

    // Go: program.go:618 (*Program).Tracing
    // PORT: the session is the process global `crate::tracing::get`.

    // Go: program.go:619 (*Program).GetConfigFileParsingDiagnostics
    pub fn get_config_file_parsing_diagnostics(&self) -> Vec<Diagnostic> {
        self.opts
            .config
            .get_config_file_parsing_diagnostics()
            .to_vec()
    }

    // Go: program.go:625 (*Program).GetUnresolvedImports
    // GetUnresolvedImports returns the unresolved imports for this program.
    // The result is cached and computed only once.
    pub fn get_unresolved_imports(&self) -> &FxHashSet<String> {
        self.unresolved_imports
            .get_value(|| self.extract_unresolved_imports())
    }

    // Go: program.go:629 (*Program).extractUnresolvedImports
    fn extract_unresolved_imports(&self) -> FxHashSet<String> {
        let mut unresolved_set = FxHashSet::default();

        for source_file in self.files.iter() {
            let unresolved_imports = self.extract_unresolved_imports_from_source_file(source_file);
            for imp in unresolved_imports {
                unresolved_set.insert(imp);
            }
        }

        unresolved_set
    }

    // Go: program.go:642 (*Program).extractUnresolvedImportsFromSourceFile
    fn extract_unresolved_imports_from_source_file(&self, file: &SourceFile) -> Vec<String> {
        let mut unresolved_imports = Vec::new();

        if let Some(resolved_modules) = self.resolved_modules.get(file.path()) {
            for (cache_key, resolution) in resolved_modules {
                let resolved = resolution.is_resolved();
                if (!resolved
                    || !extension_is_one_of(
                        &resolution.extension,
                        SUPPORTED_TS_EXTENSIONS_WITH_JSON_FLAT,
                    ))
                    && !is_external_module_name_relative(&cache_key.name)
                {
                    unresolved_imports.push(cache_key.name.clone());
                }
            }
        }

        unresolved_imports
    }

    // Go: program.go:657 (*Program).SingleThreaded
    pub fn single_threaded(&self) -> bool {
        single_threaded(&self.opts)
    }

    // Go: program.go:661 (*Program).BindSourceFiles
    // PORT: binding stays in program.rs (`bind_all`); not ported here.
}

// PORT: the body of Go `(*Program).SingleThreaded`. It reads only `opts`, so
// `new_program` can call it before the program exists.
fn single_threaded(opts: &ProgramConfig) -> bool {
    opts.single_threaded
        .default_if_unknown(opts.config.compiler_options().single_threaded)
        .is_true()
}
