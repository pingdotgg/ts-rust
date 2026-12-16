//! Go `internal/compiler/includeprocessor.go`: include reasons per file,
//! the processing diagnostics, and caches used to explain why a file is in
//! the program.

use crate::frontend::prelude::*;
use std::cell::OnceCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Go `fileIncludeData` and `includeProcessor`.
// Go: includeprocessor.go:15 fileIncludeData, includeprocessor.go:20
// includeProcessor (ts#64519: the processed files keep the reasons and the
// processing diagnostics, and each program has its own includeProcessor
// with the caches)
// PORT: one struct holds both. The processed files hold it, and its `Clone`
// (`ReuseProgram`) shares the reasons and the diagnostics and starts the
// caches empty, which is the Go split.
// PORT: Go `collections.SyncMap` caches are `RefCell` maps (single thread).
// Maps keyed by `*FileIncludeReason` use the `Rc` pointer as the key, like
// Go pointer keys. Go `sync.Once` values are `OnceCell`.
#[derive(Default)]
pub struct IncludeProcessor {
    /// Shared by the program versions that `UpdateProgram` makes, as in Go.
    pub file_include_reasons: Rc<FileIncludeReasons>,
    pub processing_diagnostics: Vec<Rc<ProcessingDiagnostic>>,
    // PORT: Go `checkSourceFilesBelongToPath` appends processing diagnostics
    // from `CommonSourceDirectory`, which takes `&self` here. They are kept
    // apart and read after `processing_diagnostics`, the Go append order.
    pub late_processing_diagnostics: RefCell<Vec<Rc<ProcessingDiagnostic>>>,

    // ts#64519
    pub(crate) reason_diagnostics: RefCell<FxHashMap<IncludeReasonDiagnosticKey, Diagnostic>>,
    pub(crate) reason_to_reference_location:
        RefCell<FxHashMap<*const FileIncludeReason, Rc<ReferenceFileLocation>>>,
    pub(crate) include_reason_to_related_info:
        RefCell<FxHashMap<*const FileIncludeReason, Option<Diagnostic>>>,
    pub(crate) redirect_and_file_format: RefCell<FxHashMap<Path, Vec<Diagnostic>>>,
    // PORT: Go returns a shared `*ast.DiagnosticsCollection` that callers
    // sort in place. Here callers borrow the `RefCell` mutably.
    pub(crate) computed_diagnostics: OnceCell<RefCell<DiagnosticsCollection>>,
    /// PORT: Go builds `computed_diagnostics` lazily, from
    /// `GetProgramDiagnostics` or `GetIncludeProcessorDiagnostics`. The port
    /// builds it there too, and also after the bind that comes before a
    /// checker read (`go_frontend::fill_include_diagnostics`), which can be
    /// before `ExplainFiles` runs. The `redirectAndFileFormat` lines that the
    /// collection makes (with absolute names) wait here until the port
    /// reaches a point where Go builds the collection
    /// (`mark_diagnostics_read`). Until then `ExplainFiles` makes its own
    /// lines with relative names, as in Go.
    pub(crate) collection_redirect_and_file_format: RefCell<FxHashMap<Path, Vec<Diagnostic>>>,
    /// True once the port reached a point where Go builds
    /// `computed_diagnostics`. The checker threads set it
    /// (`GoSharedState::get_include_processor_diagnostics`), so it is shared.
    pub(crate) diagnostics_read: Arc<AtomicBool>,
    /// True once the bind of this program ran (`program::bind_all`, through
    /// `GoSharedState::mark_program_bound`). Until then the file format
    /// lines read only the parse indicator (`redirect_and_implied_format`).
    /// The bind runs on any thread, so it is shared. A clone (Go
    /// `ReuseProgram`, a new program) starts with a new `false` flag.
    pub(crate) program_bound: Arc<AtomicBool>,
    // PORT: Go nil `*ast.ObjectLiteralExpression` is `Node::NIL`.
    pub(crate) compiler_options_syntax: OnceCell<Node>,
}

/// Go `fileIncludeReasons`: the include reasons of each file, by path.
// Go: includeprocessor.go:16 fileIncludeData: fileIncludeReasons
// PORT: the order of an iteration of this map is not Go's, which is random.
// No output depends on the order, because the program only looks reasons
// up by path, as Go does:
// - filesparser.go:598 addIncludeReason: the walk adds a reason;
// - includeprocessor.go:66 addProcessingDiagnosticsForFileCasing: the
//   casing check;
// - processingDiagnostic.go:102 createDiagnosticExplainingFile: the
//   include details of a diagnostic;
// - program.go:2167 ExplainFiles: `--explainFiles`.
// So this type gives no iteration. Only tests take the whole map, through
// `map_for_tests` (Go `GetIncludeReasons`, "Testing only"). The test
// `whole_include_reasons_map_readers` fails when a new reader in `src`
// takes it.
// PERF: the walk only makes a list. A diagnostic or `--explainFiles` makes
// the map.
#[derive(Clone, Default)]
pub struct FileIncludeReasons {
    /// The path of a file and a reason, in the order of the walk.
    list: Vec<(Path, FileIncludeReason)>,
    by_path: OnceCell<FxHashMap<Path, Vec<Rc<FileIncludeReason>>>>,
}

impl FileIncludeReasons {
    /// No reasons, with room for `count`.
    pub fn with_capacity(count: usize) -> Self {
        FileIncludeReasons {
            list: Vec::with_capacity(count),
            by_path: OnceCell::new(),
        }
    }

    /// Adds a reason of the file at `path`.
    pub fn add(&mut self, path: &Path, reason: FileIncludeReason) {
        // A casing diagnostic reads the map before the walk ends.
        if let Some(by_path) = self.by_path.get_mut() {
            let reasons = by_path.entry(path.clone()).or_default();
            reasons.push(Rc::new(reason.clone()));
        }
        self.list.push((path.clone(), reason));
    }

    /// The reasons of the file at `path`.
    pub fn get(&self, path: &Path) -> Option<&Vec<Rc<FileIncludeReason>>> {
        self.map().get(path)
    }

    /// The whole map. For tests only: program code must not depend on its
    /// order (see the type).
    pub fn map_for_tests(&self) -> &FxHashMap<Path, Vec<Rc<FileIncludeReason>>> {
        self.map()
    }

    fn map(&self) -> &FxHashMap<Path, Vec<Rc<FileIncludeReason>>> {
        self.by_path.get_or_init(|| {
            let mut map: FxHashMap<Path, Vec<_>> = FxHashMap::default();
            for (path, reason) in &self.list {
                map.entry(path.clone())
                    .or_default()
                    .push(Rc::new(reason.clone()));
            }
            map
        })
    }
}

/// Go `includeReasonDiagnosticKey` (ts#64519).
// Go: includeprocessor.go:31 includeReasonDiagnosticKey
// PORT: the Go `*FileIncludeReason` key is the reason's address.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct IncludeReasonDiagnosticKey {
    pub reason: *const FileIncludeReason,
    pub relative_file_name: bool,
    // ts#64159 (includeprocessor.go:34)
    pub relative_to: String,
}

// PORT: Go `ReuseProgram` copies `processedFiles` (the reasons and the
// processing diagnostics) and gives the new program an empty
// `includeProcessor` (ts#64519). A clone shares the reasons and the
// diagnostics, and its caches start empty.
impl Clone for IncludeProcessor {
    fn clone(&self) -> Self {
        IncludeProcessor {
            file_include_reasons: self.file_include_reasons.clone(),
            processing_diagnostics: self.processing_diagnostics.clone(),
            late_processing_diagnostics: self.late_processing_diagnostics.clone(),
            ..IncludeProcessor::default()
        }
    }
}

impl IncludeProcessor {
    // Go: includeprocessor.go:37 (*includeProcessor).getDiagnostics
    pub fn get_diagnostics(&self, p: &NewProgram) -> &RefCell<DiagnosticsCollection> {
        self.computed_diagnostics.get_or_init(|| {
            let mut computed_diagnostics = DiagnosticsCollection::default();
            for d in self
                .processing_diagnostics
                .iter()
                .chain(self.late_processing_diagnostics.borrow().iter())
            {
                computed_diagnostics.add(d.to_diagnostic(p));
            }
            // PORT: Go map order is random here; the collection sorts later.
            for resolved_module in p.noted_resolutions.iter() {
                for diag in &resolved_module.resolution_diagnostics {
                    computed_diagnostics.add(diag.clone());
                }
            }
            for type_resolutions in p.type_resolutions_in_file.values() {
                for resolved_type_ref in type_resolutions.values() {
                    for diag in &resolved_type_ref.resolution_diagnostics {
                        computed_diagnostics.add(diag.clone());
                    }
                }
            }
            RefCell::new(computed_diagnostics)
        })
    }

    /// Marks the point where Go builds `computed_diagnostics`: Go
    /// `GetProgramDiagnostics` and `GetIncludeProcessorDiagnostics` when the
    /// file is checked. See `collection_redirect_and_file_format`.
    pub fn mark_diagnostics_read(&self) {
        self.diagnostics_read.store(true, Ordering::Relaxed);
    }

    // Go: includeprocessor.go:61 (*fileIncludeData).addProcessingDiagnostic
    pub fn add_processing_diagnostic(
        &mut self,
        d: impl IntoIterator<Item = Rc<ProcessingDiagnostic>>,
    ) {
        self.processing_diagnostics.extend(d);
    }

    // Go: includeprocessor.go:65 (*fileIncludeData).addProcessingDiagnosticsForFileCasing
    pub fn add_processing_diagnostics_for_file_casing(
        &mut self,
        file: &Path,
        existing_casing: &str,
        current_casing: &str,
        reason: Rc<FileIncludeReason>,
    ) {
        if !reason.is_referenced_file()
            && self
                .file_include_reasons
                .get(file)
                .is_some_and(|reasons| reasons.iter().any(|r| r.is_referenced_file()))
        {
            self.add_processing_diagnostic([Rc::new(ProcessingDiagnostic {
                kind: ProcessingDiagnosticKind::EXPLAINING_FILE_INCLUDE,
                data: ProcessingDiagnosticData::IncludeExplaining(IncludeExplainingDiagnostic {
                    file: file.clone(),
                    diagnostic_reason: Some(reason),
                    message:
                        diag::Already_included_file_name_0_differs_from_file_name_1_only_in_casing,
                    args: args![existing_casing, current_casing],
                }),
            })]);
        } else {
            self.add_processing_diagnostic([Rc::new(ProcessingDiagnostic {
                kind: ProcessingDiagnosticKind::EXPLAINING_FILE_INCLUDE,
                data: ProcessingDiagnosticData::IncludeExplaining(IncludeExplainingDiagnostic {
                    file: file.clone(),
                    diagnostic_reason: Some(reason),
                    message:
                        diag::File_name_0_differs_from_already_included_file_name_1_only_in_casing,
                    args: args![current_casing, existing_casing],
                }),
            })]);
        }
    }

    // Go: includeprocessor.go:91 (*includeProcessor).getReferenceLocation
    pub fn get_reference_location(
        &self,
        r: &FileIncludeReason,
        program: &NewProgram,
    ) -> Rc<ReferenceFileLocation> {
        let key: *const FileIncludeReason = r;
        if let Some(existing) = self.reason_to_reference_location.borrow().get(&key) {
            return existing.clone();
        }

        // PORT: the borrow is released while the location is computed.
        let loc = Rc::new(r.get_referenced_location(program));
        self.reason_to_reference_location
            .borrow_mut()
            .entry(key)
            .or_insert(loc)
            .clone()
    }

    // Go: includeprocessor.go:100 (*includeProcessor).getCompilerOptionsObjectLiteralSyntax
    pub fn get_compiler_options_object_literal_syntax(&self, program: &NewProgram) -> Node {
        *self.compiler_options_syntax.get_or_init(|| {
            if let Some(config_file) = &program.opts.config.config_file {
                if let Some(compiler_options_property) =
                    find_tsconfig_prop(config_file.source_file, "compilerOptions")
                    && compiler_options_property.initializer().is_some()
                    && is_object_literal_expression(compiler_options_property.initializer())
                {
                    return compiler_options_property.initializer();
                }
                Node::NIL
            } else {
                Node::NIL
            }
        })
    }

    // Go: includeprocessor.go:116 (*includeProcessor).getRelatedInfo
    pub fn get_related_info(
        &self,
        r: &FileIncludeReason,
        program: &NewProgram,
    ) -> Option<Diagnostic> {
        let key: *const FileIncludeReason = r;
        if let Some(existing) = self.include_reason_to_related_info.borrow().get(&key) {
            return existing.clone();
        }

        // PORT: the borrow is released while the info is computed.
        let related_info = r.to_related_info(program);
        self.include_reason_to_related_info
            .borrow_mut()
            .entry(key)
            .or_insert(related_info)
            .clone()
    }

    // Go: includeprocessor.go:125 (*includeProcessor).explainRedirectAndImpliedFormat
    // PORT: Go nil and empty results are both an empty `Vec`. Callers only
    // append the result. This is the `ExplainFiles` caller; the diagnostics
    // collection calls `explain_redirect_and_implied_format_for_collection`.
    pub fn explain_redirect_and_implied_format(
        &self,
        program: &NewProgram,
        file_path: &Path,
        to_file_name: impl Fn(&str) -> String,
    ) -> Vec<Diagnostic> {
        if let Some(existing) = self.redirect_and_file_format.borrow().get(file_path) {
            return existing.clone();
        }
        // Go built the collection before this call, so its lines are in
        // the cache.
        if self.diagnostics_read.load(Ordering::Relaxed)
            && let Some(lines) = self
                .collection_redirect_and_file_format
                .borrow()
                .get(file_path)
        {
            return self
                .redirect_and_file_format
                .borrow_mut()
                .entry(file_path.clone())
                .or_insert_with(|| lines.clone())
                .clone();
        }
        let Some(result) = self.redirect_and_implied_format(program, file_path, to_file_name)
        else {
            return Vec::new();
        };
        self.redirect_and_file_format
            .borrow_mut()
            .entry(file_path.clone())
            .or_insert(result)
            .clone()
    }

    // Go: processingDiagnostic.go:107 the `explainRedirectAndImpliedFormat`
    // call of the diagnostics collection, with absolute names.
    // PORT: the lines go to `collection_redirect_and_file_format`, not to
    // the Go cache (see that field).
    pub fn explain_redirect_and_implied_format_for_collection(
        &self,
        program: &NewProgram,
        file_path: &Path,
    ) -> Vec<Diagnostic> {
        if let Some(existing) = self.redirect_and_file_format.borrow().get(file_path) {
            return existing.clone();
        }
        if let Some(existing) = self
            .collection_redirect_and_file_format
            .borrow()
            .get(file_path)
        {
            return existing.clone();
        }
        let Some(result) =
            self.redirect_and_implied_format(program, file_path, |file_name| file_name.to_string())
        else {
            return Vec::new();
        };
        self.collection_redirect_and_file_format
            .borrow_mut()
            .entry(file_path.clone())
            .or_insert(result)
            .clone()
    }

    // Go: includeprocessor.go:133-182, the body of
    // explainRedirectAndImpliedFormat between the cache read and the cache
    // write. `None` is Go's early `return nil` (no file at the path), which
    // caches nothing.
    fn redirect_and_implied_format(
        &self,
        program: &NewProgram,
        file_path: &Path,
        to_file_name: impl Fn(&str) -> String,
    ) -> Option<Vec<Diagnostic>> {
        // PORT: Go `file ast.HasFileName` is the redirect file or the source
        // file. Both are kept, and `file_name`/`path` read the one that is set.
        let mut source_file: Option<Arc<SourceFile>> = None;
        let redirects_file: Option<&RedirectsFile> = program
            .redirect_files_by_path
            .as_ref()
            .and_then(|redirects| redirects.get(file_path));
        let file: &dyn HasFileName = if let Some(redirects_file) = redirects_file {
            redirects_file
        } else {
            source_file = program.get_source_file_by_path(file_path);
            match &source_file {
                None => return None,
                Some(source_file) => &**source_file,
            }
        };
        let mut result: Vec<Diagnostic> = Vec::new();
        let source = program.get_source_of_project_reference_if_output_included(file);
        if source != file.file_name() {
            result.push(new_compiler_diagnostic(
                diag::File_is_output_of_project_reference_source_0,
                args![to_file_name(&source)],
            ));
        }

        if let Some(redirects_file) = redirects_file {
            // PORT: Go dereferences a nil target file and panics; so does this.
            let target_file = program
                .get_source_file_by_path(&redirects_file.target)
                .expect("redirect target file is not in the program");
            result.push(new_compiler_diagnostic(
                diag::File_redirects_to_file_0,
                args![to_file_name(target_file.file_name())],
            ));
        }

        // Go `ast.IsExternalOrCommonJSModule` reads the CommonJS indicator
        // that the binder sets, so a file with only CommonJS syntax gets its
        // line only when it is bound before this first (cached) call.
        // PORT: Go gives a program a file that an earlier program bound only
        // where the program binds all files before this read (plain
        // `--watch`, `--incremental`, the LSP and the API). `tsc -b --watch`
        // keeps a parse, with its bind, across programs
        // (`BuildHost::watch_source_file`), where Go parses a `.ts` or `.js`
        // file again for each program. So the bound indicator is read only
        // after this program's bind (`program_bound`); before it, only the
        // parse indicator, as Go reads a new, unbound file. The bind sets the
        // indicator from the parse only, so a kept bind gives the same value
        // as this program's bind would.
        if let Some(source_file) = &source_file
            && (source_file.external_module_indicator.is_some()
                || (self.program_bound.load(Ordering::Acquire)
                    && source_file.common_js_module_indicator().is_some()))
        {
            let meta_data = program.get_source_file_meta_data(file.path());
            // ts#64159 (includeprocessor.go:168): the package.json name is
            // `PackageJsonDirectory.ResolveFile("package.json")`, so one in
            // the root is "/package.json" (N: "//package.json").
            match program.get_implied_node_format_for_emit(file) {
                ModuleKind::ES_NEXT => {
                    if meta_data.package_json_type == "module" {
                        result.push(new_compiler_diagnostic(
                            diag::File_is_ECMAScript_module_because_0_has_field_type_with_value_module,
                            args![to_file_name(&combine_paths(&meta_data.package_json_directory, &["package.json"]))],
                        ));
                    }
                }
                ModuleKind::COMMON_JS => {
                    if !meta_data.package_json_type.is_empty() {
                        result.push(new_compiler_diagnostic(
                            diag::File_is_CommonJS_module_because_0_has_field_type_whose_value_is_not_module,
                            args![to_file_name(&combine_paths(&meta_data.package_json_directory, &["package.json"]))],
                        ));
                    } else if !meta_data.package_json_directory.is_empty() {
                        if meta_data.package_json_type.is_empty() {
                            result.push(new_compiler_diagnostic(
                                diag::File_is_CommonJS_module_because_0_does_not_have_field_type,
                                args![to_file_name(&combine_paths(
                                    &meta_data.package_json_directory,
                                    &["package.json"]
                                ))],
                            ));
                        }
                    } else {
                        result.push(new_compiler_diagnostic(
                            diag::File_is_CommonJS_module_because_package_json_was_not_found,
                            args![],
                        ));
                    }
                }
                _ => {}
            }
        }

        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Lists the readers in `src` that take the whole include reasons map
    /// (`FileIncludeReasons::map_for_tests`, `Program::get_include_reasons`),
    /// so it fails when program code adds one: the map's order is not Go's
    /// (see `FileIncludeReasons`). A new test reader goes in the list.
    #[test]
    fn whole_include_reasons_map_readers() {
        fn visit(src: &Path, dir: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(src, &path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let name = path.strip_prefix(src).unwrap().to_string_lossy();
                    let name = name.replace('\\', "/");
                    for method in ["map_for_tests", "get_include_reasons"] {
                        let call = format!(".{method}()");
                        found.extend(text.matches(&call).map(|_| format!("{name} {method}")));
                    }
                }
            }
        }
        // This file builds in the goport_core crate
        // (crates/ts_goport/parts/goport_core), whose files stay in
        // crates/ts_goport/src.
        let src = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../src"));
        let mut found = Vec::new();
        visit(src, src, &mut found);
        crate::gostd::slices::stable_sort_by(&mut found, Ord::cmp);
        assert_eq!(
            found,
            [
                // Its unit tests include_reason_diagnostics_are_program_local
                // and an_edit_keeps_a_program_with_synthetic_imports.
                "frontend/compiler/file_loader.rs get_include_reasons",
                "frontend/compiler/file_loader.rs get_include_reasons",
                "frontend/compiler/file_loader.rs get_include_reasons",
                // Program::get_include_reasons (Go "Testing only").
                "frontend/compiler/program_lookup.rs map_for_tests",
            ]
        );
    }
}
