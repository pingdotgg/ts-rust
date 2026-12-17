//! Go `internal/module/resolver.go` lines 1 to 1152 (unit U18).
//!
//! The `resolved` result, the tracer, `resolutionState`, `Resolver` and the
//! `resolutionState` methods from `resolveTypeReferenceDirective` to
//! `loadModuleFromSpecificNodeModulesDirectory`. `resolver_p2.rs` has the rest.
//!
//! PORT: shapes shared with `resolver_p2.rs`:
//! - Go `*resolved` is `Option<Resolved>`. `nil` (`continueSearching()`) is
//!   `None`. `shouldContinueSearching()` is `is_none()`.
//! - Go `*tracer` is `Option<Rc<RefCell<Tracer>>>`. The resolver shares it
//!   with the state. `trace_write!` keeps the Go `if r.tracer != nil` form.
//! - Go `*packagejson.InfoCacheEntry` is `Option<Arc<InfoCacheEntry>>`. Go
//!   embedding is nesting (`contents.fields.path_fields.exports.json_value`).
//! - Go `*core.CompilerOptions` is `Arc<CompilerOptions>`. The state compares
//!   it by pointer with the resolver options.
//! - Go `*ResolvedModule` results are owned values. The resolver caches
//!   hold them as `Rc`.

use crate::contentmapper::FileMatcher;
use crate::frontend::prelude::*;
use crate::gostd::GoError;
use std::borrow::Cow;
use std::sync::Arc;

/// Go `if r.tracer != nil { r.tracer.write(diag, args...) }`.
macro_rules! trace_write {
    ($state:expr, $msg:expr $(, $arg:expr)* $(,)?) => {
        if let Some(tracer) = &$state.tracer {
            tracer.borrow_mut().write($msg, args![$($arg),*]);
        }
    };
}

/// Go `(*resolved).isResolved` on a possibly nil `*resolved`.
fn resolved_is_resolved(resolved: &Option<Resolved>) -> bool {
    resolved.as_ref().is_some_and(|r| !r.path.is_empty())
}

/// Go `(*packagejson.InfoCacheEntry).Exists` on a possibly nil entry.
fn entry_exists(info: &Option<Arc<InfoCacheEntry>>) -> bool {
    info.as_ref().is_some_and(|p| p.exists())
}

// Go: module/resolver.go:21 resolved
#[derive(Clone, Debug, Default)]
pub struct Resolved {
    pub path: String,
    pub extension: String,
    pub package_id: PackageId,
    pub original_path: String,
    pub resolved_using_ts_extension: bool,
    // tsgo#4712
    pub resolved_using_extra_extensions: bool,
}

// Go: module/resolver.go:30 resolved.shouldContinueSearching
// PORT: `Option::is_none` on `Option<Resolved>`.

// Go: module/resolver.go:34 resolved.isResolved
// PORT: the private `resolved_is_resolved` helper.

// Go: module/resolver.go:38 continueSearching
#[must_use]
pub fn continue_searching() -> Option<Resolved> {
    None
}

// Go: module/resolver.go:42 unresolved
#[must_use]
pub fn unresolved() -> Option<Resolved> {
    Some(Resolved::default())
}

// Go: module/resolver.go:138 pathForDynamicResolution (ts#64544)
// A relative module name under an encoded dynamic directory, with its
// segments encoded as the dynamic file names are.
pub(crate) fn path_for_dynamic_resolution<'a>(
    directory: &str,
    path: &'a str,
    directory_only: bool,
) -> Cow<'a, str> {
    if is_encoded_dynamic_file_name(directory) && !path_is_absolute(path) {
        if directory_only {
            return Cow::Owned(encode_dynamic_directory_specifier(path));
        }
        return Cow::Owned(encode_dynamic_module_specifier(path));
    }
    Cow::Borrowed(path)
}

// Go: module/resolver.go:54 resolvePathForModule (ts#64544 at 59f5b0233; ts#64159
// replaces it with resolutionCandidate)
// `path` resolved against `directory`; a directory path ends with "/".
// PERF: portonly1 item 9. Go N prime resolves a candidate with
// `RootedDirectoryPath.ResolveFile` or `ResolveDirectory`
// (module/resolver.go:112, tspath/rooted_path.go:737 and :794), which append
// a path that needs no normalization to the directory with one allocation
// (`append_relative_to_normal_directory`). Other paths join and normalize.
pub(crate) fn resolve_path_for_module(directory: &str, path: &str, directory_only: bool) -> String {
    let path = path_for_dynamic_resolution(directory, path, directory_only);
    if let Some(mut resolved) = append_relative_to_normal_directory(directory, &path) {
        if directory_only {
            // `path` has no trailing separator, so the result has none.
            resolved.push(DIRECTORY_SEPARATOR as char);
        }
        return resolved;
    }
    let resolved = normalize_path(&combine_paths(directory, &[&path]));
    if directory_only {
        return ensure_trailing_directory_separator(&resolved);
    }
    resolved
}

// Go: module/resolver.go:62 resolveDynamicLogicalPath (ts#64544 at 59f5b0233; removed by
// ts#64159)
pub(crate) fn resolve_dynamic_logical_path(
    directory: &str,
    path: &str,
    directory_only: bool,
) -> String {
    let path = if !path.is_empty() && directory_only {
        remove_trailing_directory_separator(path)
    } else {
        path
    };
    let encoded = if directory_only {
        encode_dynamic_relative_uri_directory_path(path)
    } else {
        encode_dynamic_relative_uri_path(path)
    };
    let resolved = normalize_path(&combine_paths(directory, &[&encoded]));
    if directory_only {
        return ensure_trailing_directory_separator(&resolved);
    }
    resolved
}

// Go: module/resolver.go:148 resolutionCandidateFromRelativePath and :100
// resolutionCandidateFromDiskLogicalPath (ts#64159)
// `path` relative to `directory`, appended as written (a rooted-looking
// segment such as "c:" stays a segment). An empty path is the directory. A
// directory candidate ends with "/".
pub(crate) fn candidate_from_relative_path(
    directory: &str,
    path: &str,
    directory_only: bool,
) -> String {
    let path = if !path.is_empty() && directory_only {
        remove_trailing_directory_separator(path)
    } else {
        path
    };
    if path.is_empty() {
        return ensure_trailing_directory_separator(directory);
    }
    // Go RootedDirectoryPath.ResolveRelativeFile: a parent-relative path is
    // resolved, any other is appended.
    let resolved = if path == ".." || path.starts_with("../") {
        get_normalized_absolute_path(path, directory)
    } else if has_trailing_directory_separator(directory) {
        format!("{directory}{path}")
    } else {
        format!("{directory}/{path}")
    };
    if directory_only {
        return ensure_trailing_directory_separator(&resolved);
    }
    resolved
}

// Go: module/resolver.go:84 resolutionCandidateFromDynamicLogicalPath (ts#64159)
// `resolve_dynamic_logical_path`, except that an empty path is the directory.
pub(crate) fn candidate_from_dynamic_logical_path(directory: &str, path: &str) -> String {
    if path.is_empty() {
        return ensure_trailing_directory_separator(directory);
    }
    resolve_dynamic_logical_path(directory, path, has_trailing_directory_separator(path))
}

// Go: module/resolver.go:77 dynamicDirectoryCandidate (ts#64544 at 59f5b0233; ts#64159
// replaces it with resolutionCandidate.directoryPath)
// A dynamic candidate whose last segment is encoded as a directory segment
// (a file segment keeps its extension outside the escape).
pub(crate) fn dynamic_directory_candidate(candidate: &str) -> Cow<'_, str> {
    if !is_encoded_dynamic_file_name(candidate) {
        return Cow::Borrowed(candidate);
    }
    let directory = get_directory_path(candidate);
    let base = get_base_file_name(candidate);
    let logical_base = decode_dynamic_uri_path_segment(&base);
    let encoded_base = encode_dynamic_uri_directory_path(&logical_base);
    if encoded_base == base {
        return Cow::Borrowed(candidate);
    }
    Cow::Owned(combine_paths(&directory, &[&encoded_base]))
}

// Go: module/resolver.go:49 resolutionCandidate (ts#64159)
// PORT: the port keeps a candidate as one string, and a trailing separator
// is Go's `directoryOnly`. `candidate_path` is Go's `path` field: the name
// without that separator (a root keeps it, resolutionCandidateFromNormalized
// :54).
pub(crate) fn candidate_path(candidate: &str) -> &str {
    if candidate.len() > get_root_length(candidate) {
        return remove_trailing_directory_separator(candidate);
    }
    candidate
}

// Go: module/resolver.go:173 resolutionCandidate.AsDirectoryPath (ts#64159)
// A directory-only candidate is already encoded as a directory; another
// candidate uses its dynamic directory spelling (`dynamic_directory_candidate`).
pub(crate) fn candidate_directory_path(candidate: &str) -> Cow<'_, str> {
    if has_trailing_directory_separator(candidate) {
        return Cow::Borrowed(candidate_path(candidate));
    }
    dynamic_directory_candidate(candidate)
}

// Go: module/resolver.go:231 resolutionKindSpecificLoader
// PORT: Go closures capture `r`. Here the loader gets the state as its first
// argument, so the caller can keep `&mut self`.
pub type ResolutionKindSpecificLoader<'s> =
    dyn FnMut(&mut ResolutionState<'s>, Extensions, &str) -> Option<Resolved>;

// Go: module/resolver.go:233 tracer
#[derive(Clone, Debug, Default)]
pub struct Tracer {
    pub traces: Vec<DiagAndArgs>,
}

// Go: module/resolver.go:237 DiagAndArgs
// PORT: Go `Args []any` is `Vec<String>`. Values are formatted with
// `ToString` when written (`args!`), like the Go `%v` formatting later.
#[derive(Clone, Debug)]
pub struct DiagAndArgs {
    pub message: &'static crate::diagnostics::Message,
    pub args: Vec<String>,
}

impl Tracer {
    // Go: module/resolver.go:242 tracer.write
    // PORT: the Go nil check is on the caller side (`trace_write!`).
    pub fn write(&mut self, diag: &'static crate::diagnostics::Message, args: Vec<String>) {
        self.traces.push(DiagAndArgs {
            message: diag,
            args,
        });
    }

    // Go: module/resolver.go:248 tracer.getTraces
    // PORT: a nil tracer gives an empty `Vec` (see `traces_of`).
    #[must_use]
    pub fn get_traces(&self) -> Vec<DiagAndArgs> {
        self.traces.clone()
    }
}

/// Go `traceBuilder.getTraces()` on a possibly nil `*tracer`.
fn traces_of(tracer: &Option<Rc<RefCell<Tracer>>>) -> Vec<DiagAndArgs> {
    match tracer {
        Some(tracer) => tracer.borrow().get_traces(),
        None => Vec::new(),
    }
}

// Go: module/resolver.go:255 resolutionState
pub struct ResolutionState<'a> {
    pub resolver: &'a DefaultResolver,
    pub tracer: Option<Rc<RefCell<Tracer>>>,

    // request fields
    pub name: String,
    pub containing_directory: String,
    pub is_config_lookup: bool,
    pub features: NodeResolutionFeatures,
    pub esm_mode: bool,
    pub conditions: Vec<String>,
    pub extensions: Extensions,
    pub compiler_options: Arc<CompilerOptions>,
    pub resolve_package_directory_only: bool,

    // state fields
    // candidateEndingIsFromConfig is set when the candidate file extension originated from
    // configuration (package.json fields, tsconfig.json paths entries, or wildcard substitutions)
    // rather than from the module specifier written in source code. When true, resolvedUsingTsExtension
    // is suppressed so the checker does not attempt to extract a TS extension from the original specifier.
    pub candidate_ending_is_from_config: bool,
    pub resolved_package_directory: bool,
    pub diagnostics: Vec<Diagnostic>,
    // unclaimedCandidate is the first existing file skipped because its content mapper
    // extension is outside every mapper's include.
    pub unclaimed_candidate: String,
}

impl<'a> ResolutionState<'a> {
    // PORT: Go `&resolutionState{compilerOptions: ..., resolver: r}` and the
    // zero fields of the other composite literals.
    fn zero(
        resolver: &'a DefaultResolver,
        compiler_options: Arc<CompilerOptions>,
    ) -> ResolutionState<'a> {
        ResolutionState {
            resolver,
            tracer: None,
            name: String::new(),
            containing_directory: String::new(),
            is_config_lookup: false,
            features: NodeResolutionFeatures::NONE,
            esm_mode: false,
            conditions: Vec::new(),
            extensions: Extensions::default(),
            compiler_options,
            resolve_package_directory_only: false,
            candidate_ending_is_from_config: false,
            resolved_package_directory: false,
            diagnostics: Vec::new(),
            unclaimed_candidate: String::new(),
        }
    }
}

// Go: module/resolver.go:284 newResolutionState
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn new_resolution_state<'a>(
    name: &str,
    containing_directory: &str,
    is_type_reference_directive: bool,
    resolution_mode: ResolutionMode,
    compiler_options: &Arc<CompilerOptions>,
    redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    resolver: &'a DefaultResolver,
    trace_builder: Option<Rc<RefCell<Tracer>>>,
) -> ResolutionState<'a> {
    let mut state = ResolutionState::zero(
        resolver,
        get_compiler_options_with_redirect(compiler_options, redirected_reference),
    );
    state.name = name.to_string();
    state.containing_directory = containing_directory.to_string();
    state.tracer = trace_builder;

    if is_type_reference_directive {
        state.extensions = Extensions::DECLARATION;
    } else if compiler_options.no_dts_resolution == Tristate::True {
        state.extensions = Extensions::IMPLEMENTATION_FILES;
    } else {
        state.extensions =
            Extensions::TYPE_SCRIPT | Extensions::JAVA_SCRIPT | Extensions::DECLARATION;
    }

    if !is_type_reference_directive && compiler_options.get_resolve_json_module() {
        state.extensions |= Extensions::JSON;
    }

    let module_resolution = compiler_options.get_module_resolution_kind();
    if module_resolution == ModuleResolutionKind::NODE16 {
        state.features = NodeResolutionFeatures::NODE16_DEFAULT;
        state.esm_mode = resolution_mode == ModuleKind::ES_NEXT;
        state.conditions = get_conditions(compiler_options, resolution_mode);
    } else if module_resolution == ModuleResolutionKind::NODE_NEXT {
        state.features = NodeResolutionFeatures::NODE_NEXT_DEFAULT;
        state.esm_mode = resolution_mode == ModuleKind::ES_NEXT;
        state.conditions = get_conditions(compiler_options, resolution_mode);
    } else if module_resolution == ModuleResolutionKind::BUNDLER {
        state.features = get_node_resolution_features(compiler_options);
        state.conditions = get_conditions(compiler_options, resolution_mode);
    }
    state
}

// Go: module/resolver.go:336 GetCompilerOptionsWithRedirect
#[must_use]
pub fn get_compiler_options_with_redirect(
    compiler_options: &Arc<CompilerOptions>,
    redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
) -> Arc<CompilerOptions> {
    let Some(redirected_reference) = redirected_reference else {
        return compiler_options.clone();
    };
    if let Some(options_from_redirect) = redirected_reference.compiler_options() {
        return options_from_redirect;
    }
    compiler_options.clone()
}

// Go: module/resolver.go:346 DefaultResolver (ts#64519)
// PORT: Go embeds `*ResolutionData`; here it is the `resolution_data` field,
// and `Deref` gives its fields (`resolver.compiler_options`) as Go field
// promotion does. The Go resolution caches are the `caches` field.
pub struct DefaultResolver {
    pub resolution_data: Rc<ResolutionData>,
    pub host: Rc<dyn ResolutionHost>,
    // reportDiagnostic: DiagnosticReporter
    pub caches: Caches,
}

impl std::ops::Deref for DefaultResolver {
    type Target = ResolutionData;

    fn deref(&self) -> &ResolutionData {
        &self.resolution_data
    }
}

// Go: module/resolver.go:361 ResolverOptions
// PORT: the Go nil `Host` and `CompilerOptions` are `None`. Go copies the
// struct by value; this is `Clone`.
#[derive(Clone, Default)]
pub struct ResolverOptions {
    pub host: Option<Rc<dyn ResolutionHost>>,
    pub compiler_options: Option<Arc<CompilerOptions>>,
    pub typings_location: String,
    pub project_name: String,
    pub extra_extensions: Vec<String>,
    /// ts#65047
    pub content_mapper_file_matcher: Option<Arc<FileMatcher>>,
    pub package_json_cache: Option<Rc<InfoCache>>,
}

// Go: module/resolver.go:375 NewResolver (ts#64519)
// PORT: Go keeps a nil `Host` or `CompilerOptions` and panics at the first
// use; `DefaultResolver` has no nil for them, so this panics now.
#[must_use]
pub fn new_resolver(opts: ResolverOptions) -> DefaultResolver {
    let data = Rc::new(new_resolution_data(&opts));
    let host = opts.host.expect("module.NewResolver: nil Host");
    data.new_resolver(host)
}

impl ResolutionData {
    // Go: module/resolver.go:383 (*ResolutionData).NewResolver (ts#64519)
    /// A resolver on `host` that shares this data (the options and the
    /// package.json cache), with empty resolution caches.
    // PORT: the ts#64159 checks of Go N' (a rooted base directory, the same
    // case sensitivity as the package.json cache) are not here: the port has
    // no typed paths.
    #[must_use]
    pub fn new_resolver(self: &Rc<Self>, host: Rc<dyn ResolutionHost>) -> DefaultResolver {
        DefaultResolver {
            resolution_data: self.clone(),
            host,
            caches: Caches::default(),
        }
    }
}

impl DefaultResolver {
    // Go: module/resolver.go:379 (*DefaultResolver).GetResolutionData (ts#64519)
    #[must_use]
    pub fn get_resolution_data(&self) -> Rc<ResolutionData> {
        self.resolution_data.clone()
    }

    // Go: module/resolver.go:413 newTraceBuilder
    #[must_use]
    pub fn new_trace_builder(&self) -> Option<Rc<RefCell<Tracer>>> {
        if self.compiler_options.trace_resolution == Tristate::True {
            return Some(Rc::new(RefCell::new(Tracer::default())));
        }
        None
    }

    // Go: module/resolver.go:420 GetPackageScopeForPath
    pub fn get_package_scope_for_path(&self, directory: &str) -> Option<Arc<InfoCacheEntry>> {
        ResolutionState::zero(self, self.compiler_options.clone())
            .get_package_scope_for_path(directory)
    }

    /// A resolve-ahead worker's resolver (compiler/resolve_ahead.rs): finds
    /// the package scope of `directory` (`get_package_scope_for_path`) and
    /// publishes it with the package.json lookups and the file system calls
    /// that found it, for the loader (`Caches::package_scope_ahead`). A
    /// scope that the loader cannot check is not published.
    // PORT: not in Go (perf). Go `loadSourceFileMetaData` finds the scope
    // in each parse task.
    pub fn publish_package_scope(&self, directory: &str) {
        let Some(shared) = self.caches.shared.as_ref().filter(|shared| shared.publish) else {
            return;
        };
        self.caches.start_package_json_log();
        let scope = PackageScope::of(self.get_package_scope_for_path(directory).as_deref());
        let package_jsons = self.caches.take_package_json_log();
        let lookups = self.caches.take_worker_lookup_log();
        if let AheadLogEnd::Logged(calls) = self.caches.take_ahead_log() {
            shared.cache.set_scope(
                directory.to_string(),
                SharedResolution {
                    value: scope,
                    package_jsons,
                    lookups,
                    ahead: Some(calls),
                },
            );
        }
    }

    // Go: module/cache.go:101 (*ResolutionData).PackageJsonCacheEntries (tsgo#4301, ts#64519)
    // PORT: the entries of `data`, the resolution data of a program whose
    // load used this resolver, and the package.json lookups of the parse
    // worker answers that this resolver took (`Caches::worker_package_jsons`),
    // so that they are what the one Go cache of all parse tasks holds: after
    // the cache's own entries, each lookup whose package.json the cache and
    // the lookups before it do not have, as the worker saw it. Go's lookup
    // reads each package.json that exists; the worker read it, and its
    // `exists` flag is `InfoCacheEntry::exists` of what it read, so the
    // entry is not read again (`PackageJsonCacheEntry`). The order of the
    // entries is not defined, as in Go.
    pub fn package_json_cache_entries(
        &self,
        data: &ResolutionData,
        mut f: impl FnMut(&Path, PackageJsonCacheEntry<'_>) -> bool,
    ) {
        let mut go_on = true;
        data.package_json_cache_entries(|key, entry| {
            go_on = f(key, entry);
            go_on
        });
        if !go_on {
            return;
        }
        let cache = &data.package_json_info_cache;
        let worker_package_jsons = self.caches.worker_package_jsons.borrow();
        let mut seen: FxHashSet<Path> = FxHashSet::default();
        for lookup in worker_package_jsons
            .iter()
            .flat_map(|lookups| lookups.iter())
        {
            let key = cache.key(&combine_paths(&lookup.package_directory, &["package.json"]));
            if cache.contains_key(&key) || !seen.insert(key.clone()) {
                continue;
            }
            let entry = PackageJsonCacheEntry {
                package_directory: &lookup.package_directory,
                directory_exists: lookup.directory_exists,
                exists: lookup.exists,
            };
            if !f(&key, entry) {
                return;
            }
        }
    }

    /// Takes the file system lookups of the parse worker answers that this
    /// resolver took (`Caches::worker_lookups`).
    // PORT: not in Go (see `BuildStatCache`).
    pub fn take_worker_lookups(&self) -> Vec<Arc<[StatLookup]>> {
        std::mem::take(&mut *self.caches.worker_lookups.borrow_mut())
    }
}

impl Tracer {
    // Go: module/resolver.go:428 tracer.traceResolutionUsingProjectReference
    pub fn trace_resolution_using_project_reference(
        &mut self,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    ) {
        if let Some(redirected_reference) = redirected_reference {
            if redirected_reference.compiler_options().is_some() {
                self.write(
                    diag::Using_compiler_options_of_project_reference_redirect_0,
                    args![redirected_reference.config_name()],
                );
            }
        }
    }
}

impl DefaultResolver {
    // Go: module/resolver.go:434 ResolveTypeReferenceDirective
    pub fn resolve_type_reference_directive(
        &self,
        type_reference_directive_name: &str,
        containing_file: &str,
        resolution_mode: ResolutionMode,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    ) -> (Rc<ResolvedTypeReferenceDirective>, Vec<DiagAndArgs>) {
        let containing_directory = get_directory_path(containing_file);
        let trace_builder = self.new_trace_builder();

        let from_inferred_types_containing_file =
            get_base_file_name(containing_file) == INFERRED_TYPES_CONTAINING_FILE;

        let cache_key = TypeRefDirectiveResolutionCacheKey {
            containing_directory: containing_directory.clone(),
            type_reference_name: type_reference_directive_name.to_string(),
            resolution_mode,
            redirect_config_name: get_redirect_config_name(redirected_reference),
            from_inferred_types_containing_file,
        };

        if trace_builder.is_none() {
            if let Some(cached) = self
                .caches
                .type_ref_directive_resolution_cache
                .get(&cache_key)
            {
                return (cached, Vec::new());
            }
            // PERF: a parse worker may have resolved this key already (Go
            // shares one cache between all parse tasks). The answer is the
            // same, so it goes into this resolver's cache as its own.
            if let Some(shared) = &self.caches.shared
                && let Some(found) = shared.cache.get_type_ref_directive(&cache_key)
            {
                self.caches.note_worker_package_jsons(&found.package_jsons);
                self.caches.note_worker_lookups(&found.lookups);
                let found = Rc::new((*found.value).clone());
                self.caches
                    .type_ref_directive_resolution_cache
                    .set(cache_key, found.clone());
                return (found, Vec::new());
            }
        }

        self.caches.start_package_json_log();
        let compiler_options =
            get_compiler_options_with_redirect(&self.compiler_options, redirected_reference);

        let (type_roots, from_config) =
            compiler_options.get_effective_type_roots(self.host.get_current_directory());
        if let Some(trace_builder) = &trace_builder {
            let mut trace_builder = trace_builder.borrow_mut();
            trace_builder.write(
                diag::Resolving_type_reference_directive_0_containing_file_1_root_directory_2,
                args![
                    type_reference_directive_name,
                    containing_file,
                    type_roots.join(",")
                ],
            );
            trace_builder.trace_resolution_using_project_reference(redirected_reference);
        }

        let mut state = new_resolution_state(
            type_reference_directive_name,
            &containing_directory,
            true, /*isTypeReferenceDirective*/
            resolution_mode,
            &compiler_options,
            redirected_reference,
            self,
            trace_builder.clone(),
        );
        let result = Rc::new(state.resolve_type_reference_directive(
            &type_roots,
            from_config,
            from_inferred_types_containing_file,
        ));

        if let Some(trace_builder) = &trace_builder {
            trace_builder
                .borrow_mut()
                .trace_type_reference_directive_result(type_reference_directive_name, &result);
        }

        if let Some(shared) = self.caches.shared.as_ref().filter(|shared| shared.publish) {
            shared.cache.set_type_ref_directive(
                cache_key.clone(),
                SharedResolution {
                    value: Arc::new((*result).clone()),
                    package_jsons: self.caches.take_package_json_log(),
                    lookups: self.caches.take_worker_lookup_log(),
                    // Resolve-ahead workers resolve only module names.
                    ahead: None,
                },
            );
        }
        self.caches
            .type_ref_directive_resolution_cache
            .set(cache_key, result.clone());

        (result, traces_of(&trace_builder))
    }

    // Go: module/resolver.go:479 ResolveModuleName
    // PORT: the `module.Resolver` form is `Resolver::resolve_module_name`,
    // whose result can be nil. This one is never nil and never fails (Go
    // returns a nil error).
    pub fn resolve_module_name(
        &self,
        module_name: &str,
        containing_file: &str,
        resolution_mode: ResolutionMode,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    ) -> (Arc<ResolvedModule>, Vec<DiagAndArgs>, Option<GoError>) {
        let (result, trace) = self.resolve_module_name_worker(
            module_name,
            containing_file,
            get_directory_path_from_normalized(&normalize_slashes_cow(containing_file)),
            resolution_mode,
            redirected_reference,
        );
        (result, trace, None)
    }

    // Go: module/resolver.go:484 ResolveModuleNameFromDirectory (ts#64299)
    // PORT: see `resolve_module_name`.
    pub fn resolve_module_name_from_directory(
        &self,
        module_name: &str,
        containing_directory: &str,
        resolution_mode: ResolutionMode,
    ) -> (Arc<ResolvedModule>, Vec<DiagAndArgs>, Option<GoError>) {
        let (result, trace) = self.resolve_module_name_worker(
            module_name,
            containing_directory,
            containing_directory,
            resolution_mode,
            None,
        );
        (result, trace, None)
    }

    /// `resolve_module_name` of a parse worker: the answer that all workers
    /// share, with its lookup logs. `None`: the workers share none.
    // PORT: not in Go. A worker's resolver publishes each answer.
    // PERF: one lookup, or one lookup and one insert. The worker's own cache
    // stays empty.
    pub(crate) fn resolve_module_name_shared(
        &self,
        module_name: &str,
        containing_file: &str,
        resolution_mode: ResolutionMode,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    ) -> Option<SharedResolution<Arc<ResolvedModule>>> {
        let shared = &self.caches.shared.as_ref()?.cache;
        let containing_file_path = normalize_slashes_cow(containing_file);
        let directory = get_directory_path_from_normalized(&containing_file_path);
        let directory = self.key_directory(module_name, directory);
        let redirect = get_redirect_config_name(redirected_reference);
        let key = (&*directory, module_name, resolution_mode, redirect.as_str());
        shared.get_module(&key).or_else(|| {
            let answer =
                self.resolve_new_module_name(key, containing_file, redirected_reference, &None);
            answer.1
        })
    }

    /// The directory of the cache key of `module_name` from
    /// `containing_directory`: the lookup root for a name that is not
    /// relative, else the directory itself.
    fn key_directory<'d>(&self, module_name: &str, containing_directory: &'d str) -> Cow<'d, str> {
        if self
            .caches
            .shared
            .as_ref()
            .is_some_and(|shared| shared.by_root)
            && !is_external_module_name_relative(module_name)
        {
            return Cow::Owned(self.lookup_root(containing_directory).to_string());
        }
        Cow::Borrowed(containing_directory)
    }

    /// The first directory from `directory` up that can change where a name
    /// that is not relative resolves to: it has a package.json (package
    /// scope) or a `node_modules`, or it is in a `node_modules`.
    // PERF: not in Go, which resolves the name again from each directory. The
    // CPU cycles of a load of Sentry fall by 12%, of TypeORM by 7%.
    fn lookup_root(&self, directory: &str) -> Rc<str> {
        if let Some(root) = self.caches.lookup_roots.borrow().get(directory) {
            return root.clone();
        }
        let parent = get_directory_path(directory);
        let fs = self.host.fs();
        let root = if parent == directory
            || get_base_file_name(&parent) == "node_modules"
            || fs.directory_exists(&combine_paths(directory, &["node_modules"]))
            || fs.file_exists(&combine_paths(directory, &["package.json"]))
        {
            Rc::from(directory)
        } else {
            self.lookup_root(&parent)
        };
        self.caches
            .lookup_roots
            .borrow_mut()
            .insert(directory.to_string(), root.clone());
        root
    }

    /// Makes `directory` its own lookup root. For names in a file without
    /// metadata (a lib file): the lookup of the metadata finds the
    /// package.json files from the directory of a file up to its lookup root,
    /// and the build info lists them.
    pub fn resolve_from_own_directory(&self, directory: &str) {
        self.caches
            .lookup_roots
            .borrow_mut()
            .insert(directory.to_string(), Rc::from(directory));
    }

    // Go: module/resolver.go:489 resolveModuleName
    // PORT: named `resolve_module_name_worker`; the Go names
    // `ResolveModuleName` and `resolveModuleName` share a snake name.
    // SIZE (inlineout1): out of line. PGO put a copy in a hot caller; it runs once per module name.
    #[inline(never)]
    fn resolve_module_name_worker(
        &self,
        module_name: &str,
        containing_file: &str,
        containing_directory: &str,
        resolution_mode: ResolutionMode,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    ) -> (Arc<ResolvedModule>, Vec<DiagAndArgs>) {
        let trace_builder = self.new_trace_builder();
        let key_directory = self.key_directory(module_name, containing_directory);
        let containing_directory = &*key_directory;

        let redirect_config_name = get_redirect_config_name(redirected_reference);
        // PORT: the cache lookups use the key's parts; the key itself is
        // made only for a new entry (`ModuleKey`).
        let key_parts = (
            containing_directory,
            module_name,
            resolution_mode,
            redirect_config_name.as_str(),
        );

        if trace_builder.is_none() {
            if let Some(cached) = self.caches.module_resolution_cache.get(&key_parts) {
                return (cached, Vec::new());
            }
            // PERF: a parse worker may have resolved this key already (see
            // `resolve_type_reference_directive`). A resolve-ahead worker
            // resolves each key that no other worker takes
            // (`AheadQueue::take_next`), so it does not look.
            if let Some(shared) = &self.caches.shared
                && !(shared.publish && on_ahead_thread())
                && let Some(found) = shared.cache.get_module(&key_parts)
            {
                self.caches.note_worker_package_jsons(&found.package_jsons);
                self.caches.note_worker_lookups(&found.lookups);
                self.caches.module_resolution_cache.set(
                    ModuleResolutionCacheKey::from_parts(key_parts),
                    found.value.clone(),
                );
                return (found.value, Vec::new());
            }
            // PERF: a resolve-ahead worker may have resolved this key
            // (compiler/resolve_ahead.rs). The loader takes the answer only
            // after it checked it on its own file system.
            let package_jsons = &self.package_json_info_cache;
            if let Some(found) = self.caches.take_resolved_ahead(key_parts, package_jsons) {
                self.caches.module_resolution_cache.set(
                    ModuleResolutionCacheKey::from_parts(key_parts),
                    found.clone(),
                );
                return (found, Vec::new());
            }
        }
        let (result, _) = self.resolve_new_module_name(
            key_parts,
            containing_file,
            redirected_reference,
            &trace_builder,
        );
        self.caches.module_resolution_cache.set(
            ModuleResolutionCacheKey::from_parts(key_parts),
            result.clone(),
        );
        (result, traces_of(&trace_builder))
    }

    /// The part of Go `resolveModuleName` after the cache lookup. A resolver
    /// that publishes its answers gives the published one too.
    #[inline(never)]
    fn resolve_new_module_name(
        &self,
        key: ModuleKeyParts<'_>,
        containing_file: &str,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
        trace_builder: &Option<Rc<RefCell<Tracer>>>,
    ) -> (
        Arc<ResolvedModule>,
        Option<SharedResolution<Arc<ResolvedModule>>>,
    ) {
        let (containing_directory, module_name, resolution_mode, _) = key;
        self.caches.start_package_json_log();
        let compiler_options =
            get_compiler_options_with_redirect(&self.compiler_options, redirected_reference);
        if let Some(trace_builder) = trace_builder {
            let mut trace_builder = trace_builder.borrow_mut();
            trace_builder.write(
                diag::Resolving_module_0_from_1,
                args![module_name, containing_file],
            );
            trace_builder.trace_resolution_using_project_reference(redirected_reference);
        }

        let module_resolution = compiler_options.get_module_resolution_kind();
        if compiler_options.module_resolution != module_resolution {
            if let Some(trace_builder) = trace_builder {
                trace_builder.borrow_mut().write(
                    diag::Module_resolution_kind_is_not_specified_using_0,
                    args![module_resolution.string()],
                );
            }
        } else if let Some(trace_builder) = trace_builder {
            trace_builder.borrow_mut().write(
                diag::Explicitly_specified_module_resolution_kind_Colon_0,
                args![module_resolution.string()],
            );
        }

        let result: ResolvedModule = if module_resolution == ModuleResolutionKind::NODE16
            || module_resolution == ModuleResolutionKind::NODE_NEXT
            || module_resolution == ModuleResolutionKind::BUNDLER
        {
            let mut state = new_resolution_state(
                module_name,
                containing_directory,
                false, /*isTypeReferenceDirective*/
                resolution_mode,
                &compiler_options,
                redirected_reference,
                self,
                trace_builder.clone(),
            );
            let mut result = state.resolve_node_like();
            if !result.is_resolved() {
                result.unclaimed_content_mapper_file = state.unclaimed_candidate;
            }
            result
        } else {
            panic!("Unexpected moduleResolution: {}", module_resolution.0);
        };

        if let Some(trace_builder) = trace_builder {
            let mut trace_builder = trace_builder.borrow_mut();
            if result.is_resolved() {
                if !result.package_id.name.is_empty() {
                    trace_builder.write(
                        diag::Module_name_0_was_successfully_resolved_to_1_with_Package_ID_2,
                        args![
                            module_name,
                            &result.resolved_file_name,
                            result.package_id.string()
                        ],
                    );
                } else {
                    trace_builder.write(
                        diag::Module_name_0_was_successfully_resolved_to_1,
                        args![module_name, &result.resolved_file_name],
                    );
                }
            } else {
                trace_builder.write(diag::Module_name_0_was_not_resolved, args![module_name]);
            }
        }

        let final_result = Arc::new(self.try_resolve_from_typings_location(
            module_name,
            containing_directory,
            result,
            trace_builder,
        ));
        let Some(shared) = self.caches.shared.as_ref().filter(|shared| shared.publish) else {
            return (final_result, None);
        };
        let package_jsons = self.caches.take_package_json_log();
        let lookups = self.caches.take_worker_lookup_log();
        // A resolve-ahead answer that the loader cannot check is not
        // published (`AheadLogEnd::Unshareable`).
        let ahead = match self.caches.take_ahead_log() {
            AheadLogEnd::NotLogged => None,
            AheadLogEnd::Unshareable => return (final_result, None),
            AheadLogEnd::Logged(calls) => Some(calls),
        };
        let answer = SharedResolution {
            value: Arc::clone(&final_result),
            package_jsons,
            lookups,
            ahead,
        };
        let key = ModuleResolutionCacheKey::from_parts(key);
        (final_result, Some(shared.cache.set_module(key, answer)))
    }

    // Go: module/resolver.go:552 ResolvePackageDirectory (ts#65105)
    // PORT: a Go nil `*ResolvedModule` is `None`.
    pub fn resolve_package_directory(
        &self,
        module_name: &str,
        containing_file: &str,
        resolution_mode: ResolutionMode,
        redirected_reference: Option<&dyn ModuleResolvedProjectReference>,
    ) -> Option<ResolvedModule> {
        let compiler_options =
            get_compiler_options_with_redirect(&self.compiler_options, redirected_reference);
        let containing_directory = get_directory_path(containing_file);
        let mut state = new_resolution_state(
            module_name,
            &containing_directory,
            false, /*isTypeReferenceDirective*/
            resolution_mode,
            &compiler_options,
            redirected_reference,
            self,
            None,
        );
        if is_external_module_name_relative(module_name) {
            let package_directory = resolve_path_without_trailing_directory_separator(
                &containing_directory,
                &[module_name],
            );
            if !self.host.fs().directory_exists(&package_directory) {
                return None;
            }
            let (original_path, path) =
                state.get_original_and_resolved_file_name(&package_directory);
            return Some(
                state.create_resolved_module_handling_symlink(Some(Resolved {
                    path,
                    original_path,
                    ..Default::default()
                })),
            );
        }
        state.resolve_package_directory_only = true;
        let result =
            state.load_module_from_nearest_node_modules_directory(false /*typesScopeOnly*/);
        if resolved_is_resolved(&result) {
            return Some(state.create_resolved_module_handling_symlink(result));
        }
        None
    }

    // Go: module/resolver.go:571 tryResolveFromTypingsLocation (ts#65340)
    // PORT: takes the original result by value and returns it or a new one.
    pub fn try_resolve_from_typings_location(
        &self,
        module_name: &str,
        containing_directory: &str,
        original_result: ResolvedModule,
        trace_builder: &Option<Rc<RefCell<Tracer>>>,
    ) -> ResolvedModule {
        if self.typings_location.is_empty()
            || is_external_module_name_relative(module_name)
            // Like the primary node_modules lookup, skip names containing a colon, which look like
            // absolute URIs or scheme-prefixed specifiers (e.g. "https://esm.sh/pkg?dev", "node:fs",
            // "jsr:@std/path"). These never map to a package directory in the typings cache; "node:"
            // builtins are typed via ambient module declarations in @types/node instead.
            || module_name.contains(':')
            || (!original_result.resolved_file_name.is_empty()
                && extension_is_one_of(
                    &original_result.extension,
                    SUPPORTED_TS_EXTENSIONS_WITH_JSON_FLAT,
                ))
        {
            return original_result;
        }

        let mut state = new_resolution_state(
            module_name,
            containing_directory,
            false,            /*isTypeReferenceDirective*/
            ModuleKind::NONE, // resolutionMode,
            &self.compiler_options,
            None, // redirectedReference,
            self,
            trace_builder.clone(),
        );
        if let Some(trace_builder) = trace_builder {
            trace_builder.borrow_mut().write(
                diag::Auto_discovery_for_typings_is_enabled_in_project_0_Running_extra_resolution_pass_for_module_1_using_cache_location_2,
                args![&self.project_name, module_name, &self.typings_location],
            );
        }
        let global_resolved = state.load_module_from_immediate_node_modules_directory(
            Extensions::DECLARATION,
            &self.typings_location,
            false,
        );
        if global_resolved.is_none() {
            return original_result;
        }
        let mut result = state.create_resolved_module(global_resolved, true);
        let mut resolution_diagnostics = original_result.resolution_diagnostics;
        resolution_diagnostics.append(&mut result.resolution_diagnostics);
        result.resolution_diagnostics = resolution_diagnostics;
        result
    }

    // Go: module/resolver.go:605 resolveConfig
    pub fn resolve_config(&self, module_name: &str, containing_file: &str) -> ResolvedModule {
        let containing_directory = get_directory_path(containing_file);
        let mut state = new_resolution_state(
            module_name,
            &containing_directory,
            false, /*isTypeReferenceDirective*/
            ModuleKind::COMMON_JS,
            &self.compiler_options,
            None,
            self,
            None,
        );
        state.is_config_lookup = true;
        state.extensions = Extensions::JSON;
        state.resolve_node_like()
    }
}

impl Tracer {
    // Go: module/resolver.go:613 tracer.traceTypeReferenceDirectiveResult
    pub fn trace_type_reference_directive_result(
        &mut self,
        type_reference_directive_name: &str,
        result: &ResolvedTypeReferenceDirective,
    ) {
        if !result.is_resolved() {
            self.write(
                diag::Type_reference_directive_0_was_not_resolved,
                args![type_reference_directive_name],
            );
        } else if !result.package_id.name.is_empty() {
            self.write(
                diag::Type_reference_directive_0_was_successfully_resolved_to_1_with_Package_ID_2_primary_Colon_3,
                args![
                    type_reference_directive_name,
                    &result.resolved_file_name,
                    result.package_id.string(),
                    result.primary
                ],
            );
        } else {
            self.write(
                diag::Type_reference_directive_0_was_successfully_resolved_to_1_primary_Colon_2,
                args![
                    type_reference_directive_name,
                    &result.resolved_file_name,
                    result.primary
                ],
            );
        }
    }
}

impl ResolutionState<'_> {
    // Go: module/resolver.go:634 resolveTypeReferenceDirective
    pub fn resolve_type_reference_directive(
        &mut self,
        type_roots: &[String],
        from_config: bool,
        from_inferred_types_containing_file: bool,
    ) -> ResolvedTypeReferenceDirective {
        // Primary lookup
        if !type_roots.is_empty() {
            trace_write!(
                self,
                diag::Resolving_with_primary_search_path_0,
                type_roots.join(", ")
            );
            for type_root in type_roots {
                let candidate = self.get_candidate_from_type_root(type_root);
                let directory_exists = self.resolver.host.fs().directory_exists(type_root);
                if !directory_exists {
                    trace_write!(
                        self,
                        diag::Directory_0_does_not_exist_skipping_all_lookups_in_it,
                        type_root
                    );
                    continue;
                }
                // ts#64159: a name with a trailing separator is only a
                // directory.
                if from_config && !has_trailing_directory_separator(&candidate) {
                    // Custom typeRoots resolve as file or directory just like we do modules
                    let resolved_from_file =
                        self.load_module_from_file(Extensions::DECLARATION, &candidate);
                    if let Some(mut resolved_from_file) = resolved_from_file {
                        let package_directory =
                            node_module_package_root_for_file(&resolved_from_file.path);
                        if !package_directory.is_empty() {
                            let package_info = self.get_package_json_info(&package_directory);
                            resolved_from_file.package_id =
                                self.get_package_id(&resolved_from_file.path, &package_info);
                        }
                        return self.create_resolved_type_reference_directive(
                            Some(resolved_from_file),
                            true, /*primary*/
                        );
                    }
                }
                let resolved_from_directory = self.load_node_module_from_directory(
                    Extensions::DECLARATION,
                    &candidate,
                    true, /*considerPackageJson*/
                );
                if resolved_from_directory.is_some() {
                    return self.create_resolved_type_reference_directive(
                        resolved_from_directory,
                        true, /*primary*/
                    );
                }
            }
        } else {
            trace_write!(
                self,
                diag::Root_directory_cannot_be_determined_skipping_primary_search_paths
            );
        }

        // Secondary lookup
        let mut resolved: Option<Resolved> = None;
        if !from_config || !from_inferred_types_containing_file {
            trace_write!(
                self,
                diag::Looking_up_in_node_modules_folder_initial_location_0,
                &self.containing_directory
            );
            if !is_external_module_name_relative(&self.name) {
                resolved = self
                    .load_module_from_nearest_node_modules_directory(false /*typesScopeOnly*/);
            } else {
                let candidate =
                    normalize_path_for_cjs_resolution(&self.containing_directory, &self.name);
                resolved = self.node_load_module_by_relative_name(
                    Extensions::DECLARATION,
                    &candidate,
                    true, /*considerPackageJson*/
                );
            }
        } else {
            trace_write!(
                self,
                diag::Resolving_type_reference_directive_for_program_that_specifies_custom_typeRoots_skipping_lookup_in_node_modules_folder
            );
        }
        self.create_resolved_type_reference_directive(resolved, false /*primary*/)
    }

    // Go: module/resolver.go:687 getCandidateFromTypeRoot
    pub fn get_candidate_from_type_root(&mut self, type_root: &str) -> String {
        let mut name_for_lookup = self.name.clone();
        if type_root.ends_with("/node_modules/@types")
            || type_root.ends_with("/node_modules/@types/")
        {
            let name = self.name.clone();
            name_for_lookup = self.mangle_scoped_package_name(&name);
        }
        // ts#64159: the candidate is normalized and keeps the directory
        // intent of a trailing separator (Go resolutionCandidateFromDirectoryPath).
        resolve_path_for_module(
            type_root,
            &name_for_lookup,
            has_trailing_directory_separator(&name_for_lookup),
        )
    }

    // Go: module/resolver.go:695 resolutionState.mangleScopedPackageName
    pub fn mangle_scoped_package_name(&mut self, name: &str) -> String {
        let mangled = mangle_scoped_package_name(name);
        if self.tracer.is_some() && mangled != name {
            trace_write!(self, diag::Scoped_package_detected_looking_in_0, &mangled);
        }
        mangled
    }

    // Go: module/resolver.go:706 resolveFromTypeRoot
    // resolveFromTypeRoot tries to resolve a module name from the configured typeRoots.
    // This is used as a fallback after node_modules resolution fails, for declaration file lookups.
    // Returns nil if typeRoots is not configured or if no matching module is found in any typeRoot directory.
    pub fn resolve_from_type_root(&mut self) -> Option<Resolved> {
        let Some(type_roots) = self.compiler_options.type_roots.clone() else {
            return None;
        };
        for type_root in &type_roots {
            let candidate = self.get_candidate_from_type_root(type_root);
            let directory_exists = self.resolver.host.fs().directory_exists(type_root);
            if !directory_exists {
                trace_write!(
                    self,
                    diag::Directory_0_does_not_exist_skipping_all_lookups_in_it,
                    type_root
                );
                continue;
            }
            // ts#64159: a name with a trailing separator is only a directory.
            if !has_trailing_directory_separator(&candidate) {
                let resolved_from_file =
                    self.load_module_from_file(Extensions::DECLARATION, &candidate);
                if let Some(mut resolved_from_file) = resolved_from_file {
                    let package_directory =
                        node_module_package_root_for_file(&resolved_from_file.path);
                    if !package_directory.is_empty() {
                        let package_info = self.get_package_json_info(&package_directory);
                        resolved_from_file.package_id =
                            self.get_package_id(&resolved_from_file.path, &package_info);
                    }
                    return Some(resolved_from_file);
                }
            }
            let resolved = self.load_node_module_from_directory(
                Extensions::DECLARATION,
                &candidate,
                true, /*considerPackageJson*/
            );
            if resolved.is_some() {
                return resolved;
            }
        }
        None
    }

    // Go: module/resolver.go:735 getPackageScopeForPath
    pub fn get_package_scope_for_path(&mut self, directory: &str) -> Option<Arc<InfoCacheEntry>> {
        let resolver = self.resolver;
        for_each_ancestor_directory_stopping_at_global_cache(
            &resolver.typings_location,
            directory,
            |directory: &str| -> (Option<Arc<InfoCacheEntry>>, bool) {
                let result = self.get_package_json_info(directory);
                if result.is_some() {
                    return (result, true);
                }
                (None, false)
            },
        )
    }

    // Go: module/resolver.go:747 resolveNodeLike
    pub fn resolve_node_like(&mut self) -> ResolvedModule {
        if self.tracer.is_some() {
            let conditions = self
                .conditions
                .iter()
                .map(|c| format!("'{c}'"))
                .collect::<Vec<_>>()
                .join(", ");
            if self.esm_mode {
                trace_write!(
                    self,
                    diag::Resolving_in_0_mode_with_conditions_1,
                    "ESM",
                    conditions
                );
            } else {
                trace_write!(
                    self,
                    diag::Resolving_in_0_mode_with_conditions_1,
                    "CJS",
                    conditions
                );
            }
        }
        let mut result = self.resolve_node_like_worker();
        if self.resolved_package_directory
            && !self.is_config_lookup
            && self.features.intersects(NodeResolutionFeatures::EXPORTS)
            && self
                .extensions
                .intersects(Extensions::TYPE_SCRIPT | Extensions::DECLARATION)
            && !is_external_module_name_relative(&self.name)
            && result.is_resolved()
            && result.is_external_library_import
            && !extension_is_ok(
                Extensions::TYPE_SCRIPT | Extensions::DECLARATION,
                &result.extension,
            )
            && self.conditions.iter().any(|c| c == "import")
        {
            trace_write!(
                self,
                diag::Resolution_of_non_relative_name_failed_trying_with_modern_Node_resolution_features_disabled_to_see_if_npm_library_needs_configuration_update
            );
            self.features = self.features.without(NodeResolutionFeatures::EXPORTS);
            self.extensions = self.extensions & (Extensions::TYPE_SCRIPT | Extensions::DECLARATION);
            let diagnostics_count = self.diagnostics.len();
            let diagnostic_result = self.resolve_node_like_worker();
            if diagnostic_result.is_resolved() && diagnostic_result.is_external_library_import {
                result.alternate_result = diagnostic_result.resolved_file_name;
            }
            self.diagnostics.truncate(diagnostics_count);
        }
        result
    }

    // Go: module/resolver.go:780 resolveNodeLikeWorker
    pub fn resolve_node_like_worker(&mut self) -> ResolvedModule {
        let resolved = self.try_load_module_using_optional_resolution_settings();
        if resolved.is_some() {
            return self.create_resolved_module_handling_symlink(resolved);
        }

        if !is_external_module_name_relative(&self.name) {
            if self.features.intersects(NodeResolutionFeatures::IMPORTS)
                && self.name.starts_with('#')
            {
                let resolved = self.load_module_from_imports();
                if resolved.is_some() {
                    return self.create_resolved_module_handling_symlink(resolved);
                }
            }
            if self.features.intersects(NodeResolutionFeatures::SELF_NAME) {
                let resolved = self.load_module_from_self_name_reference();
                if resolved.is_some() {
                    return self.create_resolved_module_handling_symlink(resolved);
                }
            }
            if self.name.contains(':') {
                trace_write!(
                    self,
                    diag::Skipping_module_0_that_looks_like_an_absolute_URI_target_file_types_Colon_1,
                    &self.name,
                    self.extensions.string()
                );
                return self.create_resolved_module(None, false);
            }
            trace_write!(
                self,
                diag::Loading_module_0_from_node_modules_folder_target_file_types_Colon_1,
                &self.name,
                self.extensions.string()
            );
            let resolved =
                self.load_module_from_nearest_node_modules_directory(false /*typesScopeOnly*/);
            if resolved.is_some() {
                return self.create_resolved_module_handling_symlink(resolved);
            }
            if self.extensions.intersects(Extensions::DECLARATION) {
                let resolved = self.resolve_from_type_root();
                if resolved.is_some() {
                    return self.create_resolved_module_handling_symlink(resolved);
                }
            }
        } else {
            let candidate =
                normalize_path_for_cjs_resolution(&self.containing_directory, &self.name);
            let extensions = self.extensions;
            let resolved = self.node_load_module_by_relative_name(extensions, &candidate, true);
            let is_external_library_import = resolved
                .as_ref()
                .is_some_and(|r| r.path.contains("/node_modules/"));
            return self.create_resolved_module(resolved, is_external_library_import);
        }
        self.create_resolved_module(None, false)
    }

    // Go: module/resolver.go:824 loadModuleFromSelfNameReference
    pub fn load_module_from_self_name_reference(&mut self) -> Option<Resolved> {
        let directory_path = get_normalized_absolute_path(
            &self.containing_directory,
            self.resolver.host.get_current_directory(),
        );
        let scope = self.get_package_scope_for_path(&directory_path);
        if !entry_exists(&scope)
            || scope
                .as_ref()
                .unwrap()
                .contents
                .as_ref()
                .unwrap()
                .fields
                .path_fields
                .exports
                .json_value
                .is_falsy()
        {
            // !!! falsy check seems wrong?
            return continue_searching();
        }
        let contents = scope.as_ref().unwrap().contents.clone().unwrap();
        let (name, ok) = contents.fields.header_fields.name.get_value();
        if !ok {
            return continue_searching();
        }
        // PERF (modpath1): Go's parts are substrings (tspath/path.go:128
        // GetPathComponents); the port copied each one.
        let module_name = normalize_slashes_cow(&self.name);
        let package_name = normalize_slashes_cow(&name);
        let parts = get_path_component_refs(&module_name);
        let name_parts = get_path_component_refs(&package_name);
        if parts.len() < name_parts.len() || name_parts[..] != parts[..name_parts.len()] {
            return continue_searching();
        }
        let trailing_parts = &parts[name_parts.len()..];
        let subpath = if !trailing_parts.is_empty() {
            combine_paths(".", trailing_parts)
        } else {
            ".".to_string()
        };
        // Maybe TODO: splitting extensions into two priorities should be unnecessary, except
        // https://github.com/microsoft/TypeScript/issues/50762 makes the behavior different.
        // As long as that bug exists, we need to do two passes here in self-name loading
        // in order to be consistent with (non-self) library-name loading in
        // `loadModuleFromNearestNodeModulesDirectoryWorker`, which uses two passes in order
        // to prioritize `@types` packages higher up the directory tree over untyped
        // implementation packages. See the selfNameModuleAugmentation.ts test for why this
        // matters.
        //
        // However, there's an exception. If the user has `allowJs` and `declaration`, we need
        // to ensure that self-name imports of their own package can resolve back to their
        // input JS files via `tryLoadInputFileForPath` at a higher priority than their output
        // declaration files, so we need to do a single pass with all extensions for that case.
        if self.compiler_options.get_allow_js()
            && !self.containing_directory.contains("/node_modules/")
        {
            let extensions = self.extensions;
            return self.load_module_from_exports(&scope, extensions, &subpath);
        }
        let priority_extensions =
            self.extensions & (Extensions::TYPE_SCRIPT | Extensions::DECLARATION);
        let secondary_extensions = self
            .extensions
            .without(Extensions::TYPE_SCRIPT | Extensions::DECLARATION);
        let resolved = self.load_module_from_exports(&scope, priority_extensions, &subpath);
        if resolved.is_some() {
            return resolved;
        }
        self.load_module_from_exports(&scope, secondary_extensions, &subpath)
    }

    // Go: module/resolver.go:870 loadModuleFromImports
    pub fn load_module_from_imports(&mut self) -> Option<Resolved> {
        if self.name == "#"
            || (self.name.starts_with("#/")
                && !self
                    .features
                    .intersects(NodeResolutionFeatures::IMPORTS_PATTERN_ROOT))
        {
            trace_write!(
                self,
                diag::Invalid_import_specifier_0_has_no_possible_resolutions,
                &self.name
            );
            return continue_searching();
        }
        let directory_path = get_normalized_absolute_path(
            &self.containing_directory,
            self.resolver.host.get_current_directory(),
        );
        let scope = self.get_package_scope_for_path(&directory_path);
        if !entry_exists(&scope) {
            trace_write!(
                self,
                diag::Directory_0_has_no_containing_package_json_scope_Imports_will_not_resolve,
                directory_path
            );
            return continue_searching();
        }
        let scope = scope.unwrap();
        let contents = scope.contents.clone().unwrap();
        let imports = &contents.fields.path_fields.imports;
        if imports.json_value.type_ != JSONValueType::OBJECT {
            // !!! Old compiler only checks for undefined, but then assumes `imports` is an object if present.
            // Maybe should have a new diagnostic for imports of an invalid type. Also, array should be handled?
            trace_write!(
                self,
                diag::X_package_json_scope_0_has_no_imports_defined,
                &scope.package_directory
            );
            return continue_searching();
        }

        let extensions = self.extensions;
        let name = self.name.clone();
        let result = self.load_module_from_exports_or_imports(
            extensions,
            &name,
            imports.as_object(),
            &scope,
            true, /*isImports*/
        );
        if result.is_some() {
            return result;
        }

        trace_write!(
            self,
            diag::Import_specifier_0_does_not_exist_in_package_json_scope_at_path_1,
            &self.name,
            &scope.package_directory
        );
        continue_searching()
    }

    // Go: module/resolver.go:904 loadModuleFromExports
    pub fn load_module_from_exports(
        &mut self,
        package_info: &Option<Arc<InfoCacheEntry>>,
        ext: Extensions,
        subpath: &str,
    ) -> Option<Resolved> {
        // !!! This is ported exactly, but the falsy check seems wrong
        if !entry_exists(package_info)
            || package_info
                .as_ref()
                .unwrap()
                .contents
                .as_ref()
                .unwrap()
                .fields
                .path_fields
                .exports
                .json_value
                .is_falsy()
        {
            return continue_searching();
        }
        let package_info = package_info.clone().unwrap();
        let contents = package_info.contents.clone().unwrap();
        let exports = &contents.fields.path_fields.exports;

        if subpath == "." {
            let mut main_export = ExportsOrImports::default();
            match exports.json_value.type_ {
                JSONValueType::STRING | JSONValueType::ARRAY => {
                    main_export = exports.clone();
                }
                JSONValueType::OBJECT => {
                    if exports.is_conditions() {
                        main_export = exports.clone();
                    } else if let Some(dot) = exports.as_object().get(".") {
                        main_export = dot.clone();
                    }
                }
                _ => {}
            }
            if main_export.json_value.type_ != JSONValueType::NOT_PRESENT {
                return self.load_module_from_target_export_or_import(
                    ext,
                    subpath,
                    &package_info,
                    false, /*isImports*/
                    &main_export,
                    "",
                    false, /*isPattern*/
                    ".",
                );
            }
        } else if exports.json_value.type_ == JSONValueType::OBJECT && exports.is_subpaths() {
            let result = self.load_module_from_exports_or_imports(
                ext,
                subpath,
                exports.as_object(),
                &package_info,
                false, /*isImports*/
            );
            if result.is_some() {
                return result;
            }
        }

        trace_write!(
            self,
            diag::Export_specifier_0_does_not_exist_in_package_json_scope_at_path_1,
            subpath,
            &package_info.package_directory
        );
        continue_searching()
    }

    // Go: module/resolver.go:937 loadModuleFromExportsOrImports
    pub fn load_module_from_exports_or_imports(
        &mut self,
        extensions: Extensions,
        module_name: &str,
        lookup_table: &IndexMap<String, ExportsOrImports>,
        scope: &Arc<InfoCacheEntry>,
        is_imports: bool,
    ) -> Option<Resolved> {
        if !module_name.ends_with('/') && !module_name.contains('*') {
            if let Some(target) = lookup_table.get(module_name) {
                return self.load_module_from_target_export_or_import(
                    extensions,
                    module_name,
                    scope,
                    is_imports,
                    target,
                    "",
                    false, /*isPattern*/
                    module_name,
                );
            }
        }

        let mut expanding_keys: Vec<&String> = Vec::with_capacity(lookup_table.len());
        for key in lookup_table.keys() {
            if key.matches('*').count() == 1 || key.ends_with('/') {
                expanding_keys.push(key);
            }
        }
        // Go: module/resolver.go:725 slices.SortFunc(expandingKeys, ComparePatternKeys)
        crate::gostd::slices::sort_func(&mut expanding_keys, |a, b| compare_pattern_keys(a, b));

        // PORT: Go matches and slices bytes. The names are port forms, so
        // this works on their Go bytes (see `scanner_util::GO_STRING_MARKER`).
        let module_name_len = go_len(module_name);
        for potential_target in expanding_keys {
            if self
                .features
                .intersects(NodeResolutionFeatures::EXPORTS_PATTERN_TRAILERS)
                && matches_pattern_with_trailer(potential_target, module_name)
            {
                let target = &lookup_table[potential_target];
                let star = potential_target.find('*').unwrap();
                let star_pos = go_len(&potential_target[..star]);
                let subpath = go_slice(
                    module_name,
                    star_pos,
                    module_name_len - (go_len(potential_target) - 1 - star_pos),
                );
                return self.load_module_from_target_export_or_import(
                    extensions,
                    module_name,
                    scope,
                    is_imports,
                    target,
                    &subpath,
                    true,
                    potential_target,
                );
            } else if potential_target.ends_with('*')
                && go_has_prefix(module_name, &potential_target[..potential_target.len() - 1])
            {
                let target = &lookup_table[potential_target];
                let subpath = go_slice(module_name, go_len(potential_target) - 1, module_name_len);
                return self.load_module_from_target_export_or_import(
                    extensions,
                    module_name,
                    scope,
                    is_imports,
                    target,
                    &subpath,
                    true,
                    potential_target,
                );
            } else if go_has_prefix(module_name, potential_target) {
                let target = &lookup_table[potential_target];
                let subpath = go_slice(module_name, go_len(potential_target), module_name_len);
                return self.load_module_from_target_export_or_import(
                    extensions,
                    module_name,
                    scope,
                    is_imports,
                    target,
                    &subpath,
                    false,
                    potential_target,
                );
            }
        }

        continue_searching()
    }

    // Go: module/resolver.go:978 loadModuleFromTargetExportOrImport
    #[allow(clippy::too_many_arguments)]
    pub fn load_module_from_target_export_or_import(
        &mut self,
        extensions: Extensions,
        module_name: &str,
        scope: &Arc<InfoCacheEntry>,
        is_imports: bool,
        target: &ExportsOrImports,
        subpath: &str,
        is_pattern: bool,
        key: &str,
    ) -> Option<Resolved> {
        match target.json_value.type_ {
            JSONValueType::STRING => {
                let target_string: String = target.json_value.as_string().to_string();
                if !is_pattern && !subpath.is_empty() && !target_string.ends_with('/') {
                    trace_write!(
                        self,
                        diag::X_package_json_scope_0_has_invalid_type_for_target_of_specifier_1,
                        &scope.package_directory,
                        module_name
                    );
                    return continue_searching();
                }
                if !target_string.starts_with("./") {
                    if is_imports
                        && !target_string.starts_with("../")
                        && !target_string.starts_with('/')
                        && !is_rooted_disk_path(&target_string)
                    {
                        let combined_lookup = if is_pattern {
                            target_string.replace('*', subpath)
                        } else {
                            format!("{target_string}{subpath}")
                        };
                        let scope_containing_directory =
                            ensure_trailing_directory_separator(&scope.package_directory);
                        trace_write!(
                            self,
                            diag::Using_0_subpath_1_with_target_2,
                            "imports",
                            key,
                            &combined_lookup
                        );
                        trace_write!(
                            self,
                            diag::Resolving_module_0_from_1,
                            &combined_lookup,
                            &scope_containing_directory
                        );
                        // PORT: Go restores `name` and `containingDirectory` with `defer`.
                        let name = std::mem::replace(&mut self.name, combined_lookup);
                        let containing_directory = std::mem::replace(
                            &mut self.containing_directory,
                            scope_containing_directory,
                        );
                        let result = self.resolve_node_like();
                        self.name = name;
                        self.containing_directory = containing_directory;
                        if result.is_resolved() {
                            return Some(Resolved {
                                path: result.resolved_file_name,
                                extension: result.extension,
                                package_id: result.package_id,
                                original_path: result.original_path,
                                resolved_using_ts_extension: result.resolved_using_ts_extension,
                                ..Default::default()
                            });
                        }
                        return continue_searching();
                    }
                    trace_write!(
                        self,
                        diag::X_package_json_scope_0_has_invalid_type_for_target_of_specifier_1,
                        &scope.package_directory,
                        module_name
                    );
                    return continue_searching();
                }
                // PERF (modpath1): Go's parts are substrings of the target
                // (tspath/path.go:128 GetPathComponents); the port copied
                // each one twice.
                let target_normal = normalize_slashes_cow(&target_string);
                let target_parts = get_path_component_refs(&target_normal);
                let parts = if path_is_relative(&target_string) {
                    &target_parts[1..]
                } else {
                    &target_parts[..]
                };
                let Some(parts_after_first) = parts.get(1..) else {
                    go_panic("runtime error: slice bounds out of range [1:0]".to_string());
                };
                if parts_after_first
                    .iter()
                    .any(|p| matches!(*p, ".." | "." | "node_modules"))
                {
                    trace_write!(
                        self,
                        diag::X_package_json_scope_0_has_invalid_type_for_target_of_specifier_1,
                        &scope.package_directory,
                        module_name
                    );
                    return continue_searching();
                }
                // TODO: Assert that `resolvedTarget` is actually within the package directory? That's what the spec says.... but I'm not sure we need
                // to be in the business of validating everyone's import and export map correctness.
                let subpath_normal = normalize_slashes_cow(subpath);
                if get_path_component_refs(&subpath_normal)
                    .iter()
                    .any(|p| matches!(*p, ".." | "." | "node_modules"))
                {
                    trace_write!(
                        self,
                        diag::X_package_json_scope_0_has_invalid_type_for_target_of_specifier_1,
                        &scope.package_directory,
                        module_name
                    );
                    return continue_searching();
                }

                if self.tracer.is_some() {
                    let message_target = if is_pattern {
                        target_string.replace('*', subpath)
                    } else {
                        format!("{target_string}{subpath}")
                    };
                    trace_write!(
                        self,
                        diag::Using_0_subpath_1_with_target_2,
                        if is_imports { "imports" } else { "exports" },
                        key,
                        message_target
                    );
                }
                // ts#64544: the target is resolved against the package
                // directory, and a target that ends with "/" stays a
                // directory path.
                let target_path = if is_pattern {
                    target_string.replace('*', subpath)
                } else {
                    format!("{target_string}{subpath}")
                };
                let final_path = resolve_path_for_module(
                    &scope.package_directory,
                    &target_path,
                    has_trailing_directory_separator(&target_path),
                );
                let scope_info = Some(scope.clone());
                let input_link = self.try_load_input_file_for_path(
                    &final_path,
                    subpath,
                    &combine_paths(&scope.package_directory, &["package.json"]),
                    is_imports,
                );
                if let Some(mut input_link) = input_link {
                    input_link.package_id = self.get_package_id(&input_link.path, &scope_info);
                    return Some(input_link);
                }
                let result = self.load_file_name_from_package_json_field(
                    extensions,
                    &final_path,
                    &target_string,
                );
                if let Some(mut result) = result {
                    result.package_id = self.get_package_id(&result.path, &scope_info);
                    return Some(result);
                }
                return continue_searching();
            }
            JSONValueType::OBJECT => {
                trace_write!(self, diag::Entering_conditional_exports);
                for (condition, sub_target) in target.as_object() {
                    if self.condition_matches(condition) {
                        trace_write!(
                            self,
                            diag::Matched_0_condition_1,
                            if is_imports { "imports" } else { "exports" },
                            condition
                        );
                        let result = self.load_module_from_target_export_or_import(
                            extensions,
                            module_name,
                            scope,
                            is_imports,
                            sub_target,
                            subpath,
                            is_pattern,
                            key,
                        );
                        if result.is_some() {
                            if resolved_is_resolved(&result) {
                                trace_write!(self, diag::Resolved_under_condition_0, condition);
                            }
                            trace_write!(self, diag::Exiting_conditional_exports);
                            return result;
                        } else {
                            trace_write!(
                                self,
                                diag::Failed_to_resolve_under_condition_0,
                                condition
                            );
                        }
                    } else {
                        trace_write!(self, diag::Saw_non_matching_condition_0, condition);
                    }
                }
                trace_write!(self, diag::Exiting_conditional_exports);
                return continue_searching();
            }
            JSONValueType::ARRAY => {
                if target.as_array().is_empty() {
                    trace_write!(
                        self,
                        diag::X_package_json_scope_0_has_invalid_type_for_target_of_specifier_1,
                        &scope.package_directory,
                        module_name
                    );
                    return continue_searching();
                }
                for elem in target.as_array() {
                    let result = self.load_module_from_target_export_or_import(
                        extensions,
                        module_name,
                        scope,
                        is_imports,
                        elem,
                        subpath,
                        is_pattern,
                        key,
                    );
                    if result.is_some() {
                        return result;
                    }
                }
            }
            JSONValueType::NULL => {
                trace_write!(
                    self,
                    diag::X_package_json_scope_0_explicitly_maps_specifier_1_to_null,
                    &scope.package_directory,
                    module_name
                );
                return unresolved();
            }
            _ => {}
        }

        trace_write!(
            self,
            diag::X_package_json_scope_0_has_invalid_type_for_target_of_specifier_1,
            &scope.package_directory,
            module_name
        );
        continue_searching()
    }

    // Go: module/resolver.go:1122 tryLoadInputFileForPath
    pub fn try_load_input_file_for_path(
        &mut self,
        final_path: &str,
        entry: &str,
        package_path: &str,
        is_imports: bool,
    ) -> Option<Resolved> {
        // ts#64159: a directory-only target is never a file.
        if has_trailing_directory_separator(final_path) {
            return continue_searching();
        }
        let options = self.compiler_options.clone();
        let use_case_sensitive_file_names = self.resolver.host.fs().use_case_sensitive_file_names();
        // Replace any references to outputs for files in the program with the input files to support package self-names used with outDir
        // Go tests rooted paths (`CaseSensitivity.ContainsFilePath`, :1105):
        // the package path and the config file path are rooted and normalized.
        if !self.is_config_lookup
            && (!options.declaration_dir.is_empty() || !options.out_dir.is_empty())
            && !final_path.contains("/node_modules/")
            && (options.config_file_path.is_empty()
                || contains_rooted_path(
                    &get_directory_path(package_path),
                    &options.config_file_path,
                    use_case_sensitive_file_names,
                ))
        {
            // Note: this differs from Strada's tryLoadInputFileForPath in that it
            // does not attempt to perform "guesses", instead requring a clear root indicator.

            let root_dir: String = if !options.root_dir.is_empty() {
                // A `rootDir` compiler option strongly indicates the root location
                options.root_dir.clone()
            } else if !options.config_file_path.is_empty() {
                // When no explicit rootDir is set, treat the config file's directory as the project root, which establishes the common source directory, so no other locations need to be checked.
                get_directory_path(&options.config_file_path)
            } else {
                let diagnostic = new_diagnostic(
                    Node::NIL,
                    TextRange::default(),
                    if is_imports {
                        diag::The_project_root_is_ambiguous_but_is_required_to_resolve_import_map_entry_0_in_file_1_Supply_the_rootDir_compiler_option_to_disambiguate
                    } else {
                        diag::The_project_root_is_ambiguous_but_is_required_to_resolve_export_map_entry_0_in_file_1_Supply_the_rootDir_compiler_option_to_disambiguate
                    },
                    // replace empty string with `.` - the reverse of the operation done when entries are built - so main entrypoint errors don't look weird
                    args![if entry.is_empty() { "." } else { entry }, package_path],
                );
                self.diagnostics.push(diagnostic);
                return unresolved();
            };

            let candidate_directories = self.get_output_directories_for_base_directory(&root_dir);
            for candidate_dir in &candidate_directories {
                // Go takes the rest of the path below the output directory
                // (`CaseSensitivity.RelativeFilePathFromDirectory`, :1138):
                // both are rooted and normalized.
                if let Some(path_fragment) = relative_path_within_directory(
                    candidate_dir,
                    final_path,
                    use_case_sensitive_file_names,
                ) {
                    // The matched export is looking up something in either the out declaration or js dir, now map the written path back into the source dir and source extension
                    let possible_input_base = resolve_relative_file(&root_dir, &path_fragment);
                    let js_and_dts_extensions = [
                        EXTENSION_MJS,
                        EXTENSION_CJS,
                        EXTENSION_JS,
                        EXTENSION_JSON,
                        EXTENSION_DMTS,
                        EXTENSION_DCTS,
                        EXTENSION_DTS,
                    ];
                    for ext in js_and_dts_extensions {
                        if file_extension_is(&possible_input_base, ext) {
                            let input_exts = get_possible_original_input_extension_for_extension(
                                &possible_input_base,
                            );
                            for possible_ext in &input_exts {
                                if !extension_is_ok(self.extensions, possible_ext) {
                                    continue;
                                }
                                let possible_input_with_input_extension =
                                    change_extension(&possible_input_base, possible_ext);
                                if self
                                    .resolver
                                    .host
                                    .fs()
                                    .file_exists(&possible_input_with_input_extension)
                                {
                                    let extensions = self.extensions;
                                    let resolved = self.load_file_name_from_package_json_field(
                                        extensions,
                                        &possible_input_with_input_extension,
                                        "",
                                    );
                                    if resolved.is_some() {
                                        return resolved;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        continue_searching()
    }

    // Go: module/resolver.go:955 getOutputDirectoriesForBaseDirectory (at 673a5f17d713;
    // ts#64159 makes it getOutputDirectories, module/resolver.go:1193)
    #[must_use]
    pub fn get_output_directories_for_base_directory(
        &self,
        common_source_dir_guess: &str,
    ) -> Vec<String> {
        // Config file output paths are processed to be relative to the host's current directory, while
        // otherwise the paths are resolved relative to the common source dir the compiler puts together
        let current_directory = self.resolver.host.get_current_directory();
        let current_dir = if !self.compiler_options.config_file_path.is_empty() {
            current_directory
        } else {
            common_source_dir_guess
        };
        let mut candidate_directories: Vec<String> = Vec::new();
        if !self.compiler_options.declaration_dir.is_empty() {
            candidate_directories.push(get_normalized_absolute_path(
                &combine_paths(current_dir, &[&self.compiler_options.declaration_dir]),
                current_directory,
            ));
        }
        if !self.compiler_options.out_dir.is_empty()
            && self.compiler_options.out_dir != self.compiler_options.declaration_dir
        {
            candidate_directories.push(get_normalized_absolute_path(
                &combine_paths(current_dir, &[&self.compiler_options.out_dir]),
                current_directory,
            ));
        }
        candidate_directories
    }

    // Go: module/resolver.go:1204 loadModuleFromNearestNodeModulesDirectory
    pub fn load_module_from_nearest_node_modules_directory(
        &mut self,
        types_scope_only: bool,
    ) -> Option<Resolved> {
        let mut mode = RESOLUTION_MODE_COMMON_JS;
        if self.esm_mode || self.condition_matches("import") {
            mode = RESOLUTION_MODE_ESM;
        }
        // Do (up to) two passes through node_modules:
        //   1. For each ancestor node_modules directory, try to find:
        //      i.  TS/DTS files in the implementation package
        //      ii. DTS files in the @types package
        //   2. For each ancestor node_modules directory, try to find:
        //      i.  JS files in the implementation package
        let priority_extensions =
            self.extensions & (Extensions::TYPE_SCRIPT | Extensions::DECLARATION);
        let secondary_extensions = self
            .extensions
            .without(Extensions::TYPE_SCRIPT | Extensions::DECLARATION);
        // (1)
        if priority_extensions != Extensions::default() {
            trace_write!(
                self,
                diag::Searching_all_ancestor_node_modules_directories_for_preferred_extensions_Colon_0,
                priority_extensions.string()
            );
            let result = self.load_module_from_nearest_node_modules_directory_worker(
                priority_extensions,
                mode,
                types_scope_only,
            );
            if result.is_some() {
                return result;
            }
        }
        // (2)
        if secondary_extensions != Extensions::default() && !types_scope_only {
            trace_write!(
                self,
                diag::Searching_all_ancestor_node_modules_directories_for_fallback_extensions_Colon_0,
                secondary_extensions.string()
            );
            return self.load_module_from_nearest_node_modules_directory_worker(
                secondary_extensions,
                mode,
                types_scope_only,
            );
        }
        continue_searching()
    }

    // Go: module/resolver.go:1236 loadModuleFromNearestNodeModulesDirectoryWorker
    // PORT: Go does not read `mode`.
    pub fn load_module_from_nearest_node_modules_directory_worker(
        &mut self,
        ext: Extensions,
        _mode: ResolutionMode,
        types_scope_only: bool,
    ) -> Option<Resolved> {
        let containing_directory = self.containing_directory.clone();
        let (result, _) = for_each_ancestor_directory(
            &containing_directory,
            |directory: &str| -> (Option<Resolved>, bool) {
                // !!! stop at global cache
                // PERF (modpath1): Go reads `directory.AsPath().BaseName()`,
                // a slice (tspath/path.go:887); the port copied it.
                if get_base_file_name_from_normalized(&normalize_slashes_cow(directory))
                    != "node_modules"
                {
                    let result = self.load_module_from_immediate_node_modules_directory(
                        ext,
                        directory,
                        types_scope_only,
                    );
                    let stop = result.is_some();
                    return (result, stop);
                }
                (continue_searching(), false)
            },
        );
        result
    }

    // Go: module/resolver.go:1250 loadModuleFromImmediateNodeModulesDirectory
    pub fn load_module_from_immediate_node_modules_directory(
        &mut self,
        extensions: Extensions,
        directory: &str,
        types_scope_only: bool,
    ) -> Option<Resolved> {
        let node_modules_folder = combine_paths(directory, &["node_modules"]);
        if !self
            .resolver
            .host
            .fs()
            .directory_exists(&node_modules_folder)
        {
            trace_write!(
                self,
                diag::Directory_0_does_not_exist_skipping_all_lookups_in_it,
                node_modules_folder
            );
            return continue_searching();
        }

        if !types_scope_only {
            let name = self.name.clone();
            let package_result = self.load_module_from_specific_node_modules_directory(
                extensions,
                &name,
                &node_modules_folder,
            );
            if package_result.is_some() {
                return package_result;
            }
        }

        if extensions.intersects(Extensions::DECLARATION) {
            let node_modules_at_types = combine_paths(&node_modules_folder, &["@types"]);
            if !self
                .resolver
                .host
                .fs()
                .directory_exists(&node_modules_at_types)
            {
                trace_write!(
                    self,
                    diag::Directory_0_does_not_exist_skipping_all_lookups_in_it,
                    node_modules_at_types
                );
                return continue_searching();
            }
            let name = self.name.clone();
            let mangled = self.mangle_scoped_package_name(&name);
            return self.load_module_from_specific_node_modules_directory(
                Extensions::DECLARATION,
                &mangled,
                &node_modules_at_types,
            );
        }

        continue_searching()
    }

    // Go: module/resolver.go:1279 loadModuleFromSpecificNodeModulesDirectory
    pub fn load_module_from_specific_node_modules_directory(
        &mut self,
        ext: Extensions,
        module_name: &str,
        node_modules_directory: &str,
    ) -> Option<Resolved> {
        // Strip any trailing directory separator so that imports like `pkg/` and `pkg`
        // produce identical `candidate` and `packageDirectory` strings. Otherwise the
        // `package.json` info cache (which is keyed by normalized path but stores the
        // caller's `PackageDirectory` verbatim) can hand back, under concurrent
        // inserts, an entry whose `PackageDirectory` doesn't match `candidate`,
        // causing `loadNodeModuleFromDirectoryWorker`'s `ComparePaths(candidate, ...)`
        // check to fail and skip loading the package's `main`/`types` entry.
        // https://github.com/microsoft/typescript-go/issues/3526
        // ts#64544: the candidate and the package directory resolve as
        // module paths, so the segments of a dynamic directory stay encoded.
        // ts#64159: Go `resolutionCandidateFromDirectoryPath(nodeModulesDirectory,
        // moduleName)` (resolver.go:1259) keeps the directory intent of "pkg/"
        // in the candidate (N: the separator was removed); the candidate
        // directory has none.
        let candidate = resolve_path_for_module(
            node_modules_directory,
            module_name,
            has_trailing_directory_separator(module_name),
        );
        let candidate_directory = candidate_directory_path(&candidate);
        let (package_name, rest) = parse_package_name(module_name);
        let mut package_directory =
            resolve_path_for_module(node_modules_directory, &package_name, true);
        package_directory.truncate(remove_trailing_directory_separator(&package_directory).len());
        if package_name.is_empty() {
            package_directory = candidate_directory.to_string();
        }

        if self.resolve_package_directory_only {
            if self.resolver.host.fs().directory_exists(&package_directory) {
                return Some(Resolved {
                    path: package_directory,
                    ..Default::default()
                });
            }
            return continue_searching();
        }

        let mut root_package_info: Option<Arc<InfoCacheEntry>> = None;
        // First look for a nested package.json, as in `node_modules/foo/bar/package.json`
        let mut package_info = self.get_package_json_info(&candidate_directory);
        // But only if we're not respecting export maps (if we are, we might redirect around this location)
        if !rest.is_empty() && entry_exists(&package_info) {
            if self.features.intersects(NodeResolutionFeatures::EXPORTS) {
                root_package_info = self.get_package_json_info(&package_directory);
            }
            if !entry_exists(&root_package_info)
                || root_package_info
                    .as_ref()
                    .unwrap()
                    .contents
                    .as_ref()
                    .unwrap()
                    .fields
                    .path_fields
                    .exports
                    .json_value
                    .type_
                    == JSONValueType::NOT_PRESENT
            {
                let from_file = self.load_module_from_file(ext, &candidate);
                if from_file.is_some() {
                    return from_file;
                }

                let from_directory = self.load_node_module_from_directory_worker(
                    ext,
                    &candidate_directory,
                    &package_info,
                );
                if let Some(mut from_directory) = from_directory {
                    from_directory.package_id =
                        self.get_package_id(&from_directory.path, &package_info);
                    return Some(from_directory);
                }
            }
        }

        // PORT: Go defines `loader` here and it reads `packageInfo` by
        // reference. `packageInfo` is only reassigned below, before any call
        // of `loader`, so the Rust closure is defined after the reassignment.
        if !rest.is_empty() {
            package_info = root_package_info;
            if package_info.is_none() {
                // Previous `packageInfo` may have been from a nested package.json; ensure we have the one from the package root now.
                package_info = self.get_package_json_info(&package_directory);
            }
        }

        let mut loader =
            |state: &mut Self, extensions: Extensions, candidate: &str| -> Option<Resolved> {
                let loader_candidate_directory = candidate_directory_path(candidate);
                if !rest.is_empty() || !state.esm_mode {
                    let from_file = state.load_module_from_file(extensions, candidate);
                    if let Some(mut from_file) = from_file {
                        from_file.package_id = state.get_package_id(&from_file.path, &package_info);
                        return Some(from_file);
                    }
                }
                let from_directory = state.load_node_module_from_directory_worker(
                    extensions,
                    &loader_candidate_directory,
                    &package_info,
                );
                if let Some(mut from_directory) = from_directory {
                    from_directory.package_id =
                        state.get_package_id(&from_directory.path, &package_info);
                    return Some(from_directory);
                }
                if rest.is_empty()
                    && entry_exists(&package_info)
                    && {
                        let exports_type = package_info
                            .as_ref()
                            .unwrap()
                            .contents
                            .as_ref()
                            .unwrap()
                            .fields
                            .path_fields
                            .exports
                            .json_value
                            .type_;
                        exports_type == JSONValueType::NOT_PRESENT
                            || exports_type == JSONValueType::NULL
                    }
                    && state.esm_mode
                {
                    // EsmMode disables index lookup in `loadNodeModuleFromDirectoryWorker` generally, however non-relative package resolutions still assume
                    // a default `index.js` entrypoint if no `main` or `exports` are present
                    let index_result = state.load_module_from_file(
                        extensions,
                        &combine_paths(&loader_candidate_directory, &["index.js"]),
                    );
                    if let Some(mut index_result) = index_result {
                        index_result.package_id =
                            state.get_package_id(&index_result.path, &package_info);
                        return Some(index_result);
                    }
                }
                continue_searching()
            };

        if package_info.is_some() {
            self.resolved_package_directory = true;
            if self.features.intersects(NodeResolutionFeatures::EXPORTS)
                && entry_exists(&package_info)
                && !package_info
                    .as_ref()
                    .unwrap()
                    .contents
                    .as_ref()
                    .unwrap()
                    .fields
                    .path_fields
                    .exports
                    .json_value
                    .is_falsy()
            {
                // package exports are higher priority than file/directory/typesVersions lookups and (and, if there's exports present*, blocks them)
                // *Well, weirdly enough a top-level `"exports": null` does NOT block fallback resolution.
                // https://github.com/microsoft/TypeScript/pull/49327
                return self.load_module_from_exports(
                    &package_info,
                    ext,
                    &combine_paths(".", &[&rest]),
                );
            }
            if !rest.is_empty() && entry_exists(&package_info) {
                let contents = package_info.as_ref().unwrap().contents.clone().unwrap();
                let version_paths = contents.get_version_paths(self.get_trace_func());
                if version_paths.exists() {
                    trace_write!(
                        self,
                        diag::X_package_json_has_a_typesVersions_entry_0_that_matches_compiler_version_1_looking_for_a_pattern_to_match_module_name_2,
                        &version_paths.version,
                        version(),
                        &rest
                    );
                    let paths = version_paths.get_paths();
                    let path_patterns = try_parse_patterns(paths);
                    let from_paths = self.try_load_module_using_paths(
                        ext,
                        &rest,
                        &package_directory,
                        paths,
                        &path_patterns,
                        &mut loader,
                    );
                    if from_paths.is_some() {
                        return from_paths;
                    }
                }
            }
        }
        loader(self, ext, &candidate)
    }
}

// Go: module/resolver_internal_test.go (ts#64159)
// PORT: Go uses `vfstest.FromMap`; these tests write the files to a
// temporary directory and use the OS file system, as `cache.rs` tests do.
#[cfg(test)]
mod internal_tests {
    use super::*;
    use crate::frontend::vfs::osvfs_fs;

    struct TestHost {
        fs: Rc<dyn Fs>,
        current_directory: String,
    }

    impl ResolutionHost for TestHost {
        fn fs(&self) -> &dyn Fs {
            &*self.fs
        }

        fn get_current_directory(&self) -> &str {
            &self.current_directory
        }
    }

    /// A temporary directory `name` with `files` in it; its path with "/".
    fn write_files(name: &str, files: &[(&str, &str)]) -> String {
        let root = std::env::temp_dir().join(format!("ts_goport_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root.to_string_lossy().replace('\\', "/")
    }

    fn test_resolver(dir: &str, options: CompilerOptions) -> DefaultResolver {
        let host: Rc<dyn ResolutionHost> = Rc::new(TestHost {
            fs: osvfs_fs(),
            current_directory: dir.to_string(),
        });
        new_resolver(ResolverOptions {
            host: Some(host),
            compiler_options: Some(Arc::new(options)),
            ..Default::default()
        })
    }

    // Go: module/resolver_internal_test.go:85 TestPackageJSONPathWithTrailingSeparatorDoesNotResolveAsFile
    #[test]
    fn package_json_path_with_trailing_separator_does_not_resolve_as_file() {
        let dir = write_files(
            "pjson_trailing_separator",
            &[("project/index.d.ts", "export {};")],
        );
        let resolver = test_resolver(&dir, CompilerOptions::default());
        let mut state = ResolutionState::zero(&resolver, resolver.compiler_options.clone());
        // Go resolveResolutionCandidate("/project", "index.d.ts/").
        let candidate = resolve_path_for_module(&format!("{dir}/project"), "index.d.ts/", true);
        let result = state.load_file_name_from_package_json_field(
            Extensions::DECLARATION,
            &candidate,
            "./index.d.ts/",
        );
        assert!(
            result.is_none(),
            "directory-only candidate resolved as {:?}",
            result.map(|r| r.path)
        );
    }

    // Go: module/resolver_internal_test.go:102 TestExtensionReplacementPreservesEmptyAndDotStems
    #[test]
    fn extension_replacement_preserves_empty_and_dot_stems() {
        let mut errors = Vec::new();
        for (index, (import_name, expected)) in [
            (".js", "project/.native.ts"),
            ("..js", "project/..native.ts"),
            ("...js", "project/...native.ts"),
            (".js", "project/.native.d.ts"),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = write_files(
                &format!("extension_replacement_stems_{index}"),
                &[(expected, "export {};")],
            );
            let resolver = test_resolver(
                &dir,
                CompilerOptions {
                    module_suffixes: Some(vec![".native".to_string(), String::new()]),
                    ..Default::default()
                },
            );
            let mut state = ResolutionState::zero(&resolver, resolver.compiler_options.clone());
            // Go resolveResolutionCandidate("/project", importName).
            let candidate = resolve_path_for_module(&format!("{dir}/project"), import_name, false);
            let result = state.load_module_from_file_no_implicit_extensions(
                Extensions::TYPE_SCRIPT | Extensions::DECLARATION,
                &candidate,
            );
            let expected = format!("{dir}/{expected}");
            if result.as_ref().map(|r| r.path.as_str()) != Some(expected.as_str()) {
                errors.push(format!(
                    "{import_name:?}: got {:?}, expected {expected:?}",
                    result.map(|r| r.path)
                ));
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    // followups74 (R226 reviewer item 2): Go tryLoadInputFileForPath maps
    // an output path back to its input only when the package directory
    // holds the config file, by Go's rooted test
    // (`CaseSensitivity.ContainsFilePath`, resolver.go:1105). On a
    // case-insensitive file system Go folds case with ToLower, which keeps
    // 'ſ' (EqualFold would match it to 's'): the package "ſ" does not hold
    // "s/tsconfig.json", the package "S" does. Go answers from a probe at
    // 3e9236361fa9 (target/continuation-r97-goport/after226/followups74/goprobe).
    #[test]
    fn input_file_for_output_needs_the_config_in_the_package_like_go() {
        let dir = write_files("input_for_output_case", &[("s/index.ts", "export {};")]);
        let fs = crate::frontend::vfs::wrapvfs_wrap(
            osvfs_fs(),
            crate::frontend::vfs::Replacements {
                use_case_sensitive_file_names: Some(Box::new(|| false)),
                ..Default::default()
            },
        );
        let host: Rc<dyn ResolutionHost> = Rc::new(TestHost {
            fs,
            current_directory: dir.clone(),
        });
        let resolver = new_resolver(ResolverOptions {
            host: Some(host),
            compiler_options: Some(Arc::new(CompilerOptions {
                out_dir: format!("{dir}/s/dist"),
                config_file_path: format!("{dir}/s/tsconfig.json"),
                ..Default::default()
            })),
            ..Default::default()
        });
        let mut state = ResolutionState::zero(&resolver, resolver.compiler_options.clone());
        state.extensions = Extensions::TYPE_SCRIPT | Extensions::DECLARATION;
        for (package, want) in [("\u{17f}", None), ("S", Some(format!("{dir}/s/index.ts")))] {
            let got = state
                .try_load_input_file_for_path(
                    &format!("{dir}/s/dist/index.js"),
                    "",
                    &format!("{dir}/{package}/package.json"),
                    false,
                )
                .map(|resolved| resolved.path);
            assert_eq!(got, want, "package {package}");
        }
    }

    // followups76 (R228 reviewer item 9): Go tryLoadInputFileForPath maps an
    // output path back to its input only when an output directory holds it
    // (`CaseSensitivity.RelativeFilePathFromDirectory`, resolver.go:1138). On
    // a case-insensitive file system Go folds case with ToLower, which keeps
    // 'ς' (EqualFold would match it to 'σ'): the outDir "p/ς" does not hold
    // "p/σ/index.js"; "p/D" holds "p/d/index.js", which maps to "p/index.ts".
    // Go answers from a probe at 3e9236361fa9 (`TestF76ModuleProbe`).
    #[test]
    fn input_file_for_output_needs_the_output_directory_like_go() {
        let dir = write_files("input_for_output_dir_case", &[("p/index.ts", "export {};")]);
        for (out, final_dir, want) in [
            ("\u{3c2}", "\u{3c3}", None),
            ("D", "d", Some(format!("{dir}/p/index.ts"))),
        ] {
            let fs = crate::frontend::vfs::wrapvfs_wrap(
                osvfs_fs(),
                crate::frontend::vfs::Replacements {
                    use_case_sensitive_file_names: Some(Box::new(|| false)),
                    ..Default::default()
                },
            );
            let host: Rc<dyn ResolutionHost> = Rc::new(TestHost {
                fs,
                current_directory: dir.clone(),
            });
            let resolver = new_resolver(ResolverOptions {
                host: Some(host),
                compiler_options: Some(Arc::new(CompilerOptions {
                    out_dir: format!("{dir}/p/{out}"),
                    config_file_path: format!("{dir}/p/tsconfig.json"),
                    ..Default::default()
                })),
                ..Default::default()
            });
            let mut state = ResolutionState::zero(&resolver, resolver.compiler_options.clone());
            state.extensions = Extensions::TYPE_SCRIPT | Extensions::DECLARATION;
            let got = state
                .try_load_input_file_for_path(
                    &format!("{dir}/p/{final_dir}/index.js"),
                    "",
                    &format!("{dir}/p/package.json"),
                    false,
                )
                .map(|resolved| resolved.path);
            assert_eq!(got, want, "outDir {out}");
        }
    }

    // Go: module/resolver_internal_test.go:132 TestOutputDirectoriesRemoveTrailingSeparators
    // PORT: the port keeps N's `getOutputDirectoriesForBaseDirectory`; with
    // rooted options the guess directory is not read.
    #[test]
    fn output_directories_remove_trailing_separators() {
        let resolver = test_resolver(
            "/",
            CompilerOptions {
                declaration_dir: "/project/types/".to_string(),
                out_dir: "/project/dist/".to_string(),
                ..Default::default()
            },
        );
        let state = ResolutionState::zero(&resolver, resolver.compiler_options.clone());
        assert_eq!(
            state.get_output_directories_for_base_directory(""),
            ["/project/types", "/project/dist"]
        );
    }
}
