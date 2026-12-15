//! The fields of `core.CompilerOptions` as a list.
//!
//! PORT: Go reads the fields by reflection, or generates code for each field
//! (tsoptions/options_generated.go, ts#64457). Here a field is a
//! `&mut dyn OptionField`.
// SIZE: 3 functions with code for each of the 132 fields were 33 KB.

use crate::frontend::prelude::*;
use crate::frontend::tsoptions::CompilerOptionsValue as V;
use crate::frontend::tsoptions::{
    float_or_int32_to_flag, parse_number, parse_string, parse_string_array, parse_string_map,
    parse_tristate,
};
use std::any::Any;

/// The type of a `CompilerOptions` field. Its default is the Go zero value.
trait OptionType: Clone + Default + PartialEq + 'static {
    /// The field in a Go `any`.
    fn to_value(&self) -> V;
    /// Go generated `parseCompilerOptions`: the field for a JSON value.
    fn from_value(value: &V) -> Self;
}

/// A field of `CompilerOptions`.
pub trait OptionField: Any {
    fn value(&self) -> V;
    fn parse_value(&mut self, value: &V);
    /// Go `reflect.Value.SetZero`.
    fn set_zero(&mut self);
    /// Copies the same field of other options, unless that one is zero.
    fn merge(&mut self, source: &dyn OptionField);
}

impl<T: OptionType> OptionField for T {
    fn value(&self) -> V {
        self.to_value()
    }

    fn parse_value(&mut self, value: &V) {
        *self = T::from_value(value);
    }

    fn set_zero(&mut self) {
        *self = T::default();
    }

    fn merge(&mut self, source: &dyn OptionField) {
        let source: &dyn Any = source;
        let source: &T = source.downcast_ref().expect("the same field");
        if *source != T::default() {
            self.clone_from(source);
        }
    }
}

impl OptionType for Tristate {
    fn to_value(&self) -> V {
        V::Tristate(*self)
    }

    fn from_value(value: &V) -> Self {
        parse_tristate(value)
    }
}

impl OptionType for String {
    fn to_value(&self) -> V {
        V::String(self.clone())
    }

    fn from_value(value: &V) -> Self {
        parse_string(value)
    }
}

// PORT: Go `[]string` fields are `Option<Vec<String>>` in Rust, and `None` is
// an empty list here, so nil and empty compare equal. Go nil and empty slices
// differ under `reflect.DeepEqual`.
impl OptionType for Option<Vec<String>> {
    fn to_value(&self) -> V {
        V::StringList(self.clone().unwrap_or_default())
    }

    fn from_value(value: &V) -> Self {
        parse_string_array(value)
    }
}

impl OptionType for Option<i64> {
    fn to_value(&self) -> V {
        V::IntPtr(*self)
    }

    fn from_value(value: &V) -> Self {
        parse_number(value)
    }
}

impl OptionType for Option<IndexMap<String, Option<Vec<String>>>> {
    fn to_value(&self) -> V {
        V::Paths(self.clone())
    }

    fn from_value(value: &V) -> Self {
        parse_string_map(value)
    }
}

// ts#64397: Go `[]PluginImport`. Each element is its JSON form, a map with
// "name" (Go `reflect.DeepEqual` compares the names). A `None` is an empty
// list, like the `[]string` fields.
impl OptionType for Option<Vec<PluginImport>> {
    fn to_value(&self) -> V {
        let plugins = self.iter().flatten().map(|plugin| {
            let name = V::String(plugin.name.clone());
            V::Map(IndexMap::from_iter([("name".to_string(), name)]))
        });
        V::List(plugins.collect())
    }

    // PORT: Go `core.Map` keeps a nil `[]any` (`NilList`) nil.
    fn from_value(value: &V) -> Self {
        let V::List(plugins) = value else {
            return None;
        };
        let import = |plugin: &V| match plugin {
            V::Map(plugin) => PluginImport {
                name: plugin.get("name").map(parse_string).unwrap_or_default(),
            },
            _ => PluginImport::default(),
        };
        Some(plugins.iter().map(import).collect())
    }
}

macro_rules! enum_options {
    ($($name:ident)*) => {
        $(impl OptionType for $name {
            fn to_value(&self) -> V {
                V::$name(*self)
            }

            fn from_value(value: &V) -> Self {
                if let V::$name(v) = value {
                    return *v;
                }
                $name(float_or_int32_to_flag(value))
            }
        })*
    };
}

enum_options! { ScriptTarget ModuleKind ModuleResolutionKind ModuleDetectionKind JsxEmit NewLineKind }

/// The names of a field in Go: the field and its JSON tag.
pub struct OptionFieldNames {
    pub go: &'static str,
    pub json: &'static str,
}

/// Defines `OPTION_FIELD_NAMES` and `option_fields`, in the same order.
macro_rules! option_fields {
    ($($go:literal $json:literal $field:ident;)*) => {
        pub static OPTION_FIELD_NAMES: &[OptionFieldNames] = &[$(OptionFieldNames {
            go: $go,
            json: $json,
        }),*];

        #[inline(never)] // SIZE: 3 KB for each copy
        pub fn option_fields(
            options: &mut CompilerOptions,
        ) -> [&mut dyn OptionField; OPTION_FIELD_NAMES.len()] {
            [$(&mut options.$field),*]
        }
    };
}

// The exported fields in Go declaration order, without the unexported
// `noCopy` and without the port's `effect`.
option_fields! {
    "AllowJs" "allowJs" allow_js;
    "AllowArbitraryExtensions" "allowArbitraryExtensions" allow_arbitrary_extensions;
    "AllowImportingTsExtensions" "allowImportingTsExtensions" allow_importing_ts_extensions;
    "AllowNonTsExtensions" "allowNonTsExtensions" allow_non_ts_extensions;
    "AllowUmdGlobalAccess" "allowUmdGlobalAccess" allow_umd_global_access;
    "AllowUnreachableCode" "allowUnreachableCode" allow_unreachable_code;
    "AllowUnusedLabels" "allowUnusedLabels" allow_unused_labels;
    "AssumeChangesOnlyAffectDirectDependencies" "assumeChangesOnlyAffectDirectDependencies" assume_changes_only_affect_direct_dependencies;
    "CheckJs" "checkJs" check_js;
    "CustomConditions" "customConditions" custom_conditions;
    "Composite" "composite" composite;
    "EmitDeclarationOnly" "emitDeclarationOnly" emit_declaration_only;
    "EmitBOM" "emitBOM" emit_bom;
    "EmitDecoratorMetadata" "emitDecoratorMetadata" emit_decorator_metadata;
    "Declaration" "declaration" declaration;
    "DeclarationDir" "declarationDir" declaration_dir;
    "DeclarationMap" "declarationMap" declaration_map;
    "DeduplicatePackages" "deduplicatePackages" deduplicate_packages;
    "DisableSizeLimit" "disableSizeLimit" disable_size_limit;
    "DisableSourceOfProjectReferenceRedirect" "disableSourceOfProjectReferenceRedirect" disable_source_of_project_reference_redirect;
    "DisableSolutionSearching" "disableSolutionSearching" disable_solution_searching;
    "DisableReferencedProjectLoad" "disableReferencedProjectLoad" disable_referenced_project_load;
    "ErasableSyntaxOnly" "erasableSyntaxOnly" erasable_syntax_only;
    "ExactOptionalPropertyTypes" "exactOptionalPropertyTypes" exact_optional_property_types;
    "ExperimentalDecorators" "experimentalDecorators" experimental_decorators;
    "ForceConsistentCasingInFileNames" "forceConsistentCasingInFileNames" force_consistent_casing_in_file_names;
    "IsolatedModules" "isolatedModules" isolated_modules;
    "IsolatedDeclarations" "isolatedDeclarations" isolated_declarations;
    "IgnoreConfig" "ignoreConfig" ignore_config;
    "IgnoreDeprecations" "ignoreDeprecations" ignore_deprecations;
    "ImportHelpers" "importHelpers" import_helpers;
    "InlineSourceMap" "inlineSourceMap" inline_source_map;
    "InlineSources" "inlineSources" inline_sources;
    "Init" "init" init;
    "Incremental" "incremental" incremental;
    "Jsx" "jsx" jsx;
    "JsxFactory" "jsxFactory" jsx_factory;
    "JsxFragmentFactory" "jsxFragmentFactory" jsx_fragment_factory;
    "JsxImportSource" "jsxImportSource" jsx_import_source;
    "Lib" "lib" lib;
    "LibReplacement" "libReplacement" lib_replacement;
    "Locale" "locale" locale;
    "MapRoot" "mapRoot" map_root;
    "Module" "module" module;
    "ModuleResolution" "moduleResolution" module_resolution;
    "ModuleSuffixes" "moduleSuffixes" module_suffixes;
    "ModuleDetection" "moduleDetection" module_detection;
    "NewLine" "newLine" new_line;
    "NoEmit" "noEmit" no_emit;
    "NoCheck" "noCheck" no_check;
    "NoErrorTruncation" "noErrorTruncation" no_error_truncation;
    "NoFallthroughCasesInSwitch" "noFallthroughCasesInSwitch" no_fallthrough_cases_in_switch;
    "NoImplicitAny" "noImplicitAny" no_implicit_any;
    "NoImplicitThis" "noImplicitThis" no_implicit_this;
    "NoImplicitReturns" "noImplicitReturns" no_implicit_returns;
    "NoEmitHelpers" "noEmitHelpers" no_emit_helpers;
    "NoLib" "noLib" no_lib;
    "NoPropertyAccessFromIndexSignature" "noPropertyAccessFromIndexSignature" no_property_access_from_index_signature;
    "NoUncheckedIndexedAccess" "noUncheckedIndexedAccess" no_unchecked_indexed_access;
    "NoEmitOnError" "noEmitOnError" no_emit_on_error;
    "NoUnusedLocals" "noUnusedLocals" no_unused_locals;
    "NoUnusedParameters" "noUnusedParameters" no_unused_parameters;
    "NoResolve" "noResolve" no_resolve;
    "NoImplicitOverride" "noImplicitOverride" no_implicit_override;
    "NoUncheckedSideEffectImports" "noUncheckedSideEffectImports" no_unchecked_side_effect_imports;
    "OutDir" "outDir" out_dir;
    "Paths" "paths" paths;
    "Plugins" "plugins" plugins;
    "PreserveConstEnums" "preserveConstEnums" preserve_const_enums;
    "PreserveSymlinks" "preserveSymlinks" preserve_symlinks;
    "Project" "project" project;
    "ResolveJsonModule" "resolveJsonModule" resolve_json_module;
    "ResolvePackageJsonExports" "resolvePackageJsonExports" resolve_package_json_exports;
    "ResolvePackageJsonImports" "resolvePackageJsonImports" resolve_package_json_imports;
    "RemoveComments" "removeComments" remove_comments;
    "RewriteRelativeImportExtensions" "rewriteRelativeImportExtensions" rewrite_relative_import_extensions;
    "ReactNamespace" "reactNamespace" react_namespace;
    "RootDir" "rootDir" root_dir;
    "RootDirs" "rootDirs" root_dirs;
    "SkipLibCheck" "skipLibCheck" skip_lib_check;
    "StableTypeOrdering" "stableTypeOrdering" stable_type_ordering;
    "Strict" "strict" strict;
    "StrictBindCallApply" "strictBindCallApply" strict_bind_call_apply;
    "StrictBuiltinIteratorReturn" "strictBuiltinIteratorReturn" strict_builtin_iterator_return;
    "StrictFunctionTypes" "strictFunctionTypes" strict_function_types;
    "StrictNullChecks" "strictNullChecks" strict_null_checks;
    "StrictPropertyInitialization" "strictPropertyInitialization" strict_property_initialization;
    "StripInternal" "stripInternal" strip_internal;
    "SkipDefaultLibCheck" "skipDefaultLibCheck" skip_default_lib_check;
    "SourceMap" "sourceMap" source_map;
    "SourceRoot" "sourceRoot" source_root;
    "SuppressOutputPathCheck" "suppressOutputPathCheck" suppress_output_path_check;
    "Target" "target" target;
    "TraceResolution" "traceResolution" trace_resolution;
    "TsBuildInfoFile" "tsBuildInfoFile" ts_build_info_file;
    "TypeRoots" "typeRoots" type_roots;
    "Types" "types" types;
    "UseDefineForClassFields" "useDefineForClassFields" use_define_for_class_fields;
    "UseUnknownInCatchVariables" "useUnknownInCatchVariables" use_unknown_in_catch_variables;
    "VerbatimModuleSyntax" "verbatimModuleSyntax" verbatim_module_syntax;
    "MaxNodeModuleJsDepth" "maxNodeModuleJsDepth" max_node_module_js_depth;
    "AllowSyntheticDefaultImports" "allowSyntheticDefaultImports" allow_synthetic_default_imports;
    "AlwaysStrict" "alwaysStrict" always_strict;
    "BaseUrl" "baseUrl" base_url;
    "DownlevelIteration" "downlevelIteration" downlevel_iteration;
    "ESModuleInterop" "esModuleInterop" es_module_interop;
    "OutFile" "outFile" out_file;
    "ConfigFilePath" "configFilePath" config_file_path;
    "NoDtsResolution" "noDtsResolution" no_dts_resolution;
    "PathsBasePath" "pathsBasePath" paths_base_path;
    "Diagnostics" "diagnostics" diagnostics;
    "ExtendedDiagnostics" "extendedDiagnostics" extended_diagnostics;
    "GenerateCpuProfile" "generateCpuProfile" generate_cpu_profile;
    "GenerateTrace" "generateTrace" generate_trace;
    "ListEmittedFiles" "listEmittedFiles" list_emitted_files;
    "ListFiles" "listFiles" list_files;
    "ExplainFiles" "explainFiles" explain_files;
    "ListFilesOnly" "listFilesOnly" list_files_only;
    "NoEmitForJsFiles" "noEmitForJsFiles" no_emit_for_js_files;
    "PreserveWatchOutput" "preserveWatchOutput" preserve_watch_output;
    "Pretty" "pretty" pretty;
    "Version" "version" version;
    "Watch" "watch" watch;
    "ShowConfig" "showConfig" show_config;
    "Build" "build" build;
    "Help" "help" help;
    "All" "all" all;
    "RunExternalCode" "runExternalCode" run_external_code;
    "PprofDir" "pprofDir" pprof_dir;
    "SingleThreaded" "singleThreaded" single_threaded;
    "Quiet" "quiet" quiet;
    "Checkers" "checkers" checkers;
}
