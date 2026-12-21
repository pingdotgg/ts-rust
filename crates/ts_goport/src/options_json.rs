//! The Go JSON v2 form of the option types of `core`: `CompilerOptions`,
//! `TypeAcquisition`, `PluginImport` and `ProjectReference` (the `json` tags
//! in core/compileroptions.go, core/typeacquisition.go and
//! core/projectreference.go).
//!
//! PORT: Go does this by reflection. The API and the content mappers use it.

use crate::execute::build::BuildOptions;
use crate::flags::*;
use crate::frontend::core_ext::{ProjectReference, TypeAcquisition};
use crate::frontend::json::{JsonDecoder, JsonError};
use crate::frontend::json_shape::{Custom, Json};
use crate::options::*;
use goport_util::json_struct;

// Go: core/tristate.go:42 UnmarshalJSON, :54 MarshalJSON
impl Custom<Json> for Tristate {
    const NAME: &'static str = "core.Tristate";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        enc.push_str(match self {
            Tristate::True => "true",
            Tristate::False => "false",
            Tristate::Unknown => "null",
        });
        Ok(())
    }

    // Go v2 calls the legacy method with the raw value, also for `null`
    // (arshal_methods.go:286). It never fails.
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        *self = match dec.read_value()? {
            b"true" => Tristate::True,
            b"false" => Tristate::False,
            _ => Tristate::Unknown,
        };
        Ok(())
    }

    fn is_zero(&self) -> bool {
        *self == Tristate::Unknown
    }
}
goport_cell::shape_custom!(Json, Tristate);

// Go int32 types with no JSON methods.
goport_cell::shape_newtype!(Json, JsxEmit, "core.JsxEmit");
goport_cell::shape_newtype!(Json, ModuleKind, "core.ModuleKind");
goport_cell::shape_newtype!(Json, ModuleResolutionKind, "core.ModuleResolutionKind");
goport_cell::shape_newtype!(Json, ModuleDetectionKind, "core.ModuleDetectionKind");
goport_cell::shape_newtype!(Json, NewLineKind, "core.NewLineKind");
goport_cell::shape_newtype!(Json, ScriptTarget, "core.ScriptTarget");
goport_cell::shape_newtype!(Json, ScriptKind, "core.ScriptKind");

goport_cell::shape_newtype!(Json, ElementFlags, "checker.ElementFlags");

// Go: core/options_generated.go:865 BuildOptions
json_struct!("core" BuildOptions {
    dry: "dry" omitzero,
    force: "force" omitzero,
    verbose: "verbose" omitzero,
    builders: "builders" omitzero goint,
    stop_build_on_errors: "stopBuildOnErrors" omitzero,
    clean: "clean" omitzero,
});

// Go: core/compileroptions.go:14 PluginImport (ts#64397)
json_struct!("core" PluginImport {
    name: "name" plain,
});

// PORT: the Rust `Vec` has no nil, so an empty list is omitted.
json_struct!("core" TypeAcquisition {
    enable: "enable" omitzero,
    include: "include" omitzero,
    exclude: "exclude" omitzero,
    disable_filename_based_type_acquisition: "disableFilenameBasedTypeAcquisition" omitzero,
});

// Go: core/projectreference.go:5 ProjectReference (tsgo#4627, ts#64326)
json_struct!("core" ProjectReference {
    path: "path" plain,
    original_path: "originalPath" omitempty,
    circular: "circular" omitempty,
});

// Go: core/compileroptions.go:16 CompilerOptions
json_struct!("core" CompilerOptions {
    allow_js: "allowJs" omitzero,
    allow_arbitrary_extensions: "allowArbitraryExtensions" omitzero,
    allow_importing_ts_extensions: "allowImportingTsExtensions" omitzero,
    allow_non_ts_extensions: "allowNonTsExtensions" omitzero,
    allow_umd_global_access: "allowUmdGlobalAccess" omitzero,
    allow_unreachable_code: "allowUnreachableCode" omitzero,
    allow_unused_labels: "allowUnusedLabels" omitzero,
    assume_changes_only_affect_direct_dependencies: "assumeChangesOnlyAffectDirectDependencies" omitzero,
    check_js: "checkJs" omitzero,
    custom_conditions: "customConditions" omitzero,
    composite: "composite" omitzero,
    emit_declaration_only: "emitDeclarationOnly" omitzero,
    emit_bom: "emitBOM" omitzero,
    emit_decorator_metadata: "emitDecoratorMetadata" omitzero,
    declaration: "declaration" omitzero,
    declaration_dir: "declarationDir" omitzero,
    declaration_map: "declarationMap" omitzero,
    deduplicate_packages: "deduplicatePackages" omitzero,
    disable_size_limit: "disableSizeLimit" omitzero,
    disable_source_of_project_reference_redirect: "disableSourceOfProjectReferenceRedirect" omitzero,
    disable_solution_searching: "disableSolutionSearching" omitzero,
    disable_referenced_project_load: "disableReferencedProjectLoad" omitzero,
    erasable_syntax_only: "erasableSyntaxOnly" omitzero,
    exact_optional_property_types: "exactOptionalPropertyTypes" omitzero,
    experimental_decorators: "experimentalDecorators" omitzero,
    force_consistent_casing_in_file_names: "forceConsistentCasingInFileNames" omitzero,
    isolated_modules: "isolatedModules" omitzero,
    isolated_declarations: "isolatedDeclarations" omitzero,
    ignore_config: "ignoreConfig" omitzero,
    ignore_deprecations: "ignoreDeprecations" omitzero,
    import_helpers: "importHelpers" omitzero,
    inline_source_map: "inlineSourceMap" omitzero,
    inline_sources: "inlineSources" omitzero,
    init: "init" omitzero,
    incremental: "incremental" omitzero,
    jsx: "jsx" omitzero,
    jsx_factory: "jsxFactory" omitzero,
    jsx_fragment_factory: "jsxFragmentFactory" omitzero,
    jsx_import_source: "jsxImportSource" omitzero,
    lib: "lib" omitzero,
    lib_replacement: "libReplacement" omitzero,
    locale: "locale" omitzero,
    map_root: "mapRoot" omitzero,
    module: "module" omitzero,
    module_resolution: "moduleResolution" omitzero,
    module_suffixes: "moduleSuffixes" omitzero,
    module_detection: "moduleDetection" omitzero,
    new_line: "newLine" omitzero,
    no_emit: "noEmit" omitzero,
    no_check: "noCheck" omitzero,
    no_error_truncation: "noErrorTruncation" omitzero,
    no_fallthrough_cases_in_switch: "noFallthroughCasesInSwitch" omitzero,
    no_implicit_any: "noImplicitAny" omitzero,
    no_implicit_this: "noImplicitThis" omitzero,
    no_implicit_returns: "noImplicitReturns" omitzero,
    no_emit_helpers: "noEmitHelpers" omitzero,
    no_lib: "noLib" omitzero,
    no_property_access_from_index_signature: "noPropertyAccessFromIndexSignature" omitzero,
    no_unchecked_indexed_access: "noUncheckedIndexedAccess" omitzero,
    no_emit_on_error: "noEmitOnError" omitzero,
    no_unused_locals: "noUnusedLocals" omitzero,
    no_unused_parameters: "noUnusedParameters" omitzero,
    no_resolve: "noResolve" omitzero,
    no_implicit_override: "noImplicitOverride" omitzero,
    no_unchecked_side_effect_imports: "noUncheckedSideEffectImports" omitzero,
    out_dir: "outDir" omitzero,
    paths: "paths" omitzero,
    plugins: "plugins" omitzero,
    preserve_const_enums: "preserveConstEnums" omitzero,
    preserve_symlinks: "preserveSymlinks" omitzero,
    project: "project" omitzero,
    resolve_json_module: "resolveJsonModule" omitzero,
    resolve_package_json_exports: "resolvePackageJsonExports" omitzero,
    resolve_package_json_imports: "resolvePackageJsonImports" omitzero,
    remove_comments: "removeComments" omitzero,
    disable_dynamic_import_extension_rewriting: "disableDynamicImportExtensionRewriting" omitzero,
    rewrite_relative_import_extensions: "rewriteRelativeImportExtensions" omitzero,
    react_namespace: "reactNamespace" omitzero,
    root_dir: "rootDir" omitzero,
    root_dirs: "rootDirs" omitzero,
    skip_lib_check: "skipLibCheck" omitzero,
    stable_type_ordering: "stableTypeOrdering" omitzero,
    strict: "strict" omitzero,
    strict_bind_call_apply: "strictBindCallApply" omitzero,
    strict_builtin_iterator_return: "strictBuiltinIteratorReturn" omitzero,
    strict_function_types: "strictFunctionTypes" omitzero,
    strict_null_checks: "strictNullChecks" omitzero,
    strict_property_initialization: "strictPropertyInitialization" omitzero,
    strip_internal: "stripInternal" omitzero,
    skip_default_lib_check: "skipDefaultLibCheck" omitzero,
    source_map: "sourceMap" omitzero,
    source_root: "sourceRoot" omitzero,
    suppress_output_path_check: "suppressOutputPathCheck" omitzero,
    target: "target" omitzero,
    trace_resolution: "traceResolution" omitzero,
    ts_build_info_file: "tsBuildInfoFile" omitzero,
    type_roots: "typeRoots" omitzero,
    types: "types" omitzero,
    use_define_for_class_fields: "useDefineForClassFields" omitzero,
    use_unknown_in_catch_variables: "useUnknownInCatchVariables" omitzero,
    verbatim_module_syntax: "verbatimModuleSyntax" omitzero,
    max_node_module_js_depth: "maxNodeModuleJsDepth" omitzero goint,
    allow_synthetic_default_imports: "allowSyntheticDefaultImports" omitzero,
    always_strict: "alwaysStrict" omitzero,
    base_url: "baseUrl" omitzero,
    downlevel_iteration: "downlevelIteration" omitzero,
    es_module_interop: "esModuleInterop" omitzero,
    out_file: "outFile" omitzero,
    config_file_path: "configFilePath" omitzero,
    no_dts_resolution: "noDtsResolution" omitzero,
    paths_base_path: "pathsBasePath" omitzero,
    diagnostics: "diagnostics" omitzero,
    extended_diagnostics: "extendedDiagnostics" omitzero,
    generate_cpu_profile: "generateCpuProfile" omitzero,
    generate_trace: "generateTrace" omitzero,
    list_emitted_files: "listEmittedFiles" omitzero,
    list_files: "listFiles" omitzero,
    explain_files: "explainFiles" omitzero,
    list_files_only: "listFilesOnly" omitzero,
    no_emit_for_js_files: "noEmitForJsFiles" omitzero,
    preserve_watch_output: "preserveWatchOutput" omitzero,
    pretty: "pretty" omitzero,
    version: "version" omitzero,
    watch: "watch" omitzero,
    show_config: "showConfig" omitzero,
    build: "build" omitzero,
    help: "help" omitzero,
    all: "all" omitzero,
    run_external_code: "runExternalCode" omitzero,
    pprof_dir: "pprofDir" omitzero,
    single_threaded: "singleThreaded" omitzero,
    quiet: "quiet" omitzero,
    checkers: "checkers" omitzero goint,
} skip { effect });
