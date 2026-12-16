use crate::frontend::prelude::*;
use crate::gostd::strings;
use goport_cell::once::LazyLock;

// This file ports the option declarations and tsoptions/namemap.go. Since
// ts#64457 Go generates the declarations (tsoptions/declarations_generated.go)
// and the option compare functions (tsoptions/options_generated.go) from
// tools/scripts/tsc/options.ts; declscompiler.go, declsbuild.go, declswatch.go
// and declstypeacquisition.go are gone. The port keeps the hand-written lists:
// at fed0bf24149f every generated declaration list, element, enum map and
// deprecated key set equals the old Go lists field by field, except the 7
// removed watch options (OptionsForWatch) and their 2 elements. The section
// headers below name the old Go files.
// PORT: the declarations are static data (`CommandLineOption`). The lists
// that Go makes of other lists are vectors of their addresses, so the same
// option has the same address in every list, as in Go.

/// Go `slices.Concat` for declaration lists.
fn concat_options(lists: &[&'static [CommandLineOption]]) -> Vec<&'static CommandLineOption> {
    let mut options = Vec::new();
    for list in lists {
        options.extend(list.iter());
    }
    options
}

// ---------------------------------------------------------------------------
// tsoptions/declscompiler.go
// ---------------------------------------------------------------------------

// Go: tsoptions/declarations_generated.go:13 OptionsDeclarations
pub static OPTIONS_DECLARATIONS: LazyLock<Vec<&'static CommandLineOption>> =
    LazyLock::new(|| concat_options(&[COMMON_OPTIONS_WITH_BUILD, OPTIONS_FOR_COMPILER]));

// Go: tsoptions/declarations_generated.go:17 commonOptionsWithBuild
static COMMON_OPTIONS_WITH_BUILD: &[CommandLineOption] = &[
    //******* commonOptionsWithBuild *******
    CommandLineOption {
        name: "help",
        short_name: "h",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        is_command_line_only: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Print_this_message),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "help",
        short_name: "?",
        kind: CommandLineOptionKind::BOOLEAN,
        is_command_line_only: true,
        category: Some(&diag::Command_line_Options),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "watch",
        short_name: "w",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        is_command_line_only: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Watch_input_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "preserveWatchOutput",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: false,
        category: Some(&diag::Output_Formatting),
        description: Some(&diag::Disable_wiping_the_console_in_watch_mode),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "listFiles",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Print_all_of_the_files_read_during_the_compilation),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "explainFiles",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Print_files_read_during_the_compilation_including_why_it_was_included),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "listEmittedFiles",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Print_the_names_of_emitted_files_after_a_compilation),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "pretty",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Output_Formatting),
        description: Some(&diag::Enable_color_and_formatting_in_TypeScript_s_output_to_make_compiler_errors_easier_to_read),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "traceResolution",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Log_paths_used_during_the_moduleResolution_process),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "diagnostics",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Output_compiler_performance_information_after_building),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "extendedDiagnostics",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Output_more_detailed_compiler_performance_information_after_building),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "generateCpuProfile",
        kind: CommandLineOptionKind::STRING,
        is_file_path: true,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Emit_a_v8_CPU_profile_of_the_compiler_run_for_debugging),
        default_value_description: OptionValue::String("profile.cpuprofile"),
        ..CommandLineOption::DEFAULT
    },

    CommandLineOption {
        name: "generateTrace",
        kind: CommandLineOptionKind::STRING,
        is_file_path: true,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Generates_an_event_trace_and_a_list_of_types),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "incremental",
        short_name: "i",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Projects),
        description: Some(&diag::Save_tsbuildinfo_files_to_allow_for_incremental_compilation_of_projects),
        transpile_option_value: Tristate::Unknown,
        default_value_description: OptionValue::Message(&diag::X_false_unless_composite_is_set),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "declaration",
        short_name: "d",
        kind: CommandLineOptionKind::BOOLEAN,
        // Not setting affectsEmit because we calculate this flag might not affect full emit
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        transpile_option_value: Tristate::Unknown,
        description: Some(&diag::Generate_d_ts_files_from_TypeScript_and_JavaScript_files_in_your_project),
        default_value_description: OptionValue::Message(&diag::X_false_unless_composite_is_set),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "declarationMap",
        kind: CommandLineOptionKind::BOOLEAN,
        // Not setting affectsEmit because we calculate this flag might not affect full emit
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        default_value_description: OptionValue::Bool(false),
        description: Some(&diag::Create_sourcemaps_for_d_ts_files),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "emitDeclarationOnly",
        kind: CommandLineOptionKind::BOOLEAN,
        // Not setting affectsEmit because we calculate this flag might not affect full emit
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Only_output_d_ts_files_and_not_JavaScript_files),
        transpile_option_value: Tristate::Unknown,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "sourceMap",
        kind: CommandLineOptionKind::BOOLEAN,
        // Not setting affectsEmit because we calculate this flag might not affect full emit
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        default_value_description: OptionValue::Bool(false),
        description: Some(&diag::Create_source_map_files_for_emitted_JavaScript_files),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "inlineSourceMap",
        kind: CommandLineOptionKind::BOOLEAN,
        // Not setting affectsEmit because we calculate this flag might not affect full emit
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Include_sourcemap_files_inside_the_emitted_JavaScript),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noCheck",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: false,
        category: Some(&diag::Compiler_Diagnostics),
        description: Some(&diag::Disable_full_type_checking_only_critical_parse_and_emit_errors_will_be_reported),
        transpile_option_value: Tristate::True,
        default_value_description: OptionValue::Bool(false),
        // Not setting affectsSemanticDiagnostics or affectsBuildInfo because we dont want all diagnostics to go away, its handled in builder
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "deduplicatePackages",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Deduplicate_packages_with_the_same_name_and_version),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noEmit",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Disable_emitting_files_from_a_compilation),
        transpile_option_value: Tristate::Unknown,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "assumeChangesOnlyAffectDirectDependencies",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Watch_and_Build_Modes),
        description: Some(&diag::Have_recompiles_in_projects_that_use_incremental_and_watch_mode_assume_that_changes_within_a_file_will_only_affect_files_directly_depending_on_it),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "locale",
        kind: CommandLineOptionKind::STRING,
        category: Some(&diag::Command_line_Options),
        is_command_line_only: true,
        description: Some(&diag::Set_the_language_of_the_messaging_from_TypeScript_This_does_not_affect_emit),
        default_value_description: OptionValue::Message(&diag::Platform_specific),
        extra_validation: ExtraValidation::LOCALE,
        ..CommandLineOption::DEFAULT
    },

    CommandLineOption {
        name: "quiet",
        short_name: "q",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Do_not_print_diagnostics),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "singleThreaded",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Run_in_single_threaded_mode),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "pprofDir",
        kind: CommandLineOptionKind::STRING,
        is_file_path: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Generate_pprof_CPU_Slashmemory_profiles_to_the_given_directory),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "checkers",
        kind: CommandLineOptionKind::NUMBER,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Set_the_number_of_checkers_per_project),
        default_value_description: OptionValue::Message(&diag::X_4_unless_singleThreaded_is_passed),
        min_value: 1,
        ..CommandLineOption::DEFAULT
    },
    // tsgo#4712
    CommandLineOption {
        name: "runExternalCode",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Command_line_Options),
        is_command_line_only: true,
        description: Some(&diag::Allow_loading_external_content_mapper_plugins_that_execute_code_during_compilation),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
];

// Go: tsoptions/declarations_generated.go:247 optionsForCompiler
pub static OPTIONS_FOR_COMPILER: &[CommandLineOption] = &[
    //******* compilerOptions not common with --build *******

    // CommandLine only options
    CommandLineOption {
        name: "all",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Show_all_compiler_options),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "version",
        short_name: "v",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Print_the_compiler_s_version),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "init",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Initializes_a_TypeScript_project_and_creates_a_tsconfig_json_file),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "project",
        short_name: "p",
        kind: CommandLineOptionKind::STRING,
        is_file_path: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Compile_the_project_given_the_path_to_its_configuration_file_or_to_a_folder_with_a_tsconfig_json),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "showConfig",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Command_line_Options),
        is_command_line_only: true,
        description: Some(&diag::Print_the_final_configuration_instead_of_building),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "listFilesOnly",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Command_line_Options),
        is_command_line_only: true,
        description: Some(&diag::Print_names_of_files_that_are_part_of_the_compilation_and_then_stop_processing),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "ignoreConfig",
        kind: CommandLineOptionKind::BOOLEAN,
        show_in_simplified_help_view: true,
        category: Some(&diag::Command_line_Options),
        is_command_line_only: true,
        description: Some(&diag::Ignore_the_tsconfig_found_and_build_with_commandline_options_and_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },

    // Basic
    // targetOptionDeclaration,
    CommandLineOption {
        name: "target",
        short_name: "t",
        kind: CommandLineOptionKind::ENUM, // targetOptionMap
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Set_the_JavaScript_language_version_for_emitted_JavaScript_and_include_compatible_library_declarations),
        default_value_description: OptionValue::ScriptTarget(ScriptTarget::LATEST_STANDARD),
        ..CommandLineOption::DEFAULT
    },

    // moduleOptionDeclaration,
    CommandLineOption {
        name: "module",
        short_name: "m",
        kind: CommandLineOptionKind::ENUM, // moduleOptionMap
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_what_module_code_is_generated),
        default_value_description: OptionValue::Tristate(Tristate::Unknown),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "lib",
        kind: CommandLineOptionKind::LIST,
        // elements: &CommandLineOption{
            // 	name:                    "lib",
            // 	kind:                   CommandLineOptionTypeEnum, // libMap,
            // 	defaultValueDescription: core.TSUnknown,
        // },
        show_in_simplified_help_view: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Specify_a_set_of_bundled_library_declaration_files_that_describe_the_target_runtime_environment),
        transpile_option_value: Tristate::Unknown,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowJs",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::JavaScript_Support),
        description: Some(&diag::Allow_JavaScript_files_to_be_a_part_of_your_program_Use_the_checkJs_option_to_get_errors_from_these_files),
        default_value_description: OptionValue::Message(&diag::X_false_unless_checkJs_is_set),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "checkJs",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::JavaScript_Support),
        description: Some(&diag::Enable_error_reporting_in_type_checked_JavaScript_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "jsx",
        kind: CommandLineOptionKind::ENUM, // jsxOptionMap,
        affects_emit: true,
        affects_build_info: true,
        // The checker emits an error when it sees JSX but this option is not set in compilerOptions.
        // This is effectively a semantic error, so mark this option as affecting semantic diagnostics
        // so we know to refresh errors when this option is changed.
        affects_semantic_diagnostics: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Specify_what_JSX_code_is_generated),
        default_value_description: OptionValue::Tristate(Tristate::Unknown),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "outFile",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        affects_declaration_path: true,
        is_file_path: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Specify_a_file_that_bundles_all_outputs_into_one_JavaScript_file_If_declaration_is_true_also_designates_a_file_that_bundles_all_d_ts_output),
        transpile_option_value: Tristate::Unknown,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "outDir",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        affects_declaration_path: true,
        is_file_path: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Specify_an_output_folder_for_all_emitted_files),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "rootDir",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        affects_declaration_path: true,
        is_file_path: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_the_root_folder_within_your_source_files),
        default_value_description: OptionValue::Message(&diag::Computed_from_the_list_of_input_files),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "composite",
        kind: CommandLineOptionKind::BOOLEAN,
        // Not setting affectsEmit because we calculate this flag might not affect full emit
        affects_build_info: true,
        is_ts_config_only: true,
        category: Some(&diag::Projects),
        transpile_option_value: Tristate::Unknown,
        default_value_description: OptionValue::Bool(false),
        description: Some(&diag::Enable_constraints_that_allow_a_TypeScript_project_to_be_used_with_project_references),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "tsBuildInfoFile",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        is_file_path: true,
        category: Some(&diag::Projects),
        transpile_option_value: Tristate::Unknown,
        default_value_description: OptionValue::String(".tsbuildinfo"),
        description: Some(&diag::Specify_the_path_to_tsbuildinfo_incremental_compilation_file),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "removeComments",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Emit),
        default_value_description: OptionValue::Bool(false),
        description: Some(&diag::Disable_emitting_comments),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "importHelpers",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Allow_importing_helper_functions_from_tslib_once_per_project_instead_of_including_them_per_file),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "downlevelIteration",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Emit_more_compliant_but_verbose_and_less_performant_JavaScript_for_iteration),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "isolatedModules",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Ensure_that_each_file_can_be_safely_transpiled_without_relying_on_other_imports),
        transpile_option_value: Tristate::True,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "verbatimModuleSyntax",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Do_not_transform_or_elide_any_imports_or_exports_not_marked_as_type_only_ensuring_they_are_written_in_the_output_file_s_format_based_on_the_module_setting),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "isolatedDeclarations",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Require_sufficient_annotation_on_exports_so_other_tools_can_trivially_generate_declaration_files),
        default_value_description: OptionValue::Bool(false),
        affects_emit: true,
        affects_build_info: true,
        affects_semantic_diagnostics: true,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "erasableSyntaxOnly",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Do_not_allow_runtime_constructs_that_are_not_part_of_ECMAScript),
        default_value_description: OptionValue::Bool(false),
        affects_build_info: true,
        affects_semantic_diagnostics: true,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "libReplacement",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Enable_lib_replacement),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },

    // Strict Type Checks
    CommandLineOption {
        name: "strict",
        kind: CommandLineOptionKind::BOOLEAN,
        // Though this affects semantic diagnostics, affectsSemanticDiagnostics is not set here
        // The value of each strictFlag depends on own strictFlag value or this and never accessed directly.
        // But we need to store `strict` in builf info, even though it won't be examined directly, so that the
        // flags it controls (e.g. `strictNullChecks`) will be retrieved correctly
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enable_all_strict_type_checking_options),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noImplicitAny",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enable_error_reporting_for_expressions_and_declarations_with_an_implied_any_type),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "strictNullChecks",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::When_type_checking_take_into_account_null_and_undefined),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "strictFunctionTypes",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::When_assigning_functions_check_to_ensure_parameters_and_the_return_values_are_subtype_compatible),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "strictBindCallApply",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Check_that_the_arguments_for_bind_call_and_apply_methods_match_the_original_function),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "strictPropertyInitialization",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Check_for_class_properties_that_are_declared_but_not_set_in_the_constructor),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "strictBuiltinIteratorReturn",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Built_in_iterators_are_instantiated_with_a_TReturn_type_of_undefined_instead_of_any),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noImplicitThis",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enable_error_reporting_when_this_is_given_the_type_any),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "useUnknownInCatchVariables",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        strict_flag: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Default_catch_clause_variables_as_unknown_instead_of_any),
        default_value_description: OptionValue::Message(&diag::X_true_unless_strict_is_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "alwaysStrict",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Ensure_use_strict_is_always_emitted),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "stableTypeOrdering",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Ensure_types_are_ordered_stably_and_deterministically_across_compilations),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },

    // Additional Checks
    CommandLineOption {
        name: "noUnusedLocals",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enable_error_reporting_when_local_variables_aren_t_read),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noUnusedParameters",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Raise_an_error_when_a_function_parameter_isn_t_read),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "exactOptionalPropertyTypes",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Interpret_optional_property_types_as_written_rather_than_adding_undefined),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noImplicitReturns",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enable_error_reporting_for_codepaths_that_do_not_explicitly_return_in_a_function),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noFallthroughCasesInSwitch",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enable_error_reporting_for_fallthrough_cases_in_switch_statements),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noUncheckedIndexedAccess",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Add_undefined_to_a_type_when_accessed_using_an_index),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noImplicitOverride",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Ensure_overriding_members_in_derived_classes_are_marked_with_an_override_modifier),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noPropertyAccessFromIndexSignature",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        show_in_simplified_help_view: false,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Enforces_using_indexed_accessors_for_keys_declared_using_an_indexed_type),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },

    // Module Resolution
    CommandLineOption {
        name: "moduleResolution",
        kind: CommandLineOptionKind::ENUM,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        //    new Map(Object.entries({
        //         // N.B. The first entry specifies the value shown in `tsc --init`
        //         node10: ModuleResolutionKind.Node10,
        //         node: ModuleResolutionKind.Node10,
        //         classic: ModuleResolutionKind.Classic,
        //         node16: ModuleResolutionKind.Node16,
        //         nodenext: ModuleResolutionKind.NodeNext,
        //         bundler: ModuleResolutionKind.Bundler,
        //     })),
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_how_TypeScript_looks_up_a_file_from_a_given_module_specifier),
        default_value_description: OptionValue::Message(&diag::X_nodenext_if_module_is_nodenext_node16_if_module_is_node16_or_node18_otherwise_bundler),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "baseUrl",
        kind: CommandLineOptionKind::STRING,
        is_file_path: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_the_base_directory_to_resolve_non_relative_module_names),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        // this option can only be specified in tsconfig.json
        // use type = object to copy the value as-is
        name: "paths",
        kind: CommandLineOptionKind::OBJECT,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        allow_config_dir_template_substitution: true,
        is_ts_config_only: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_a_set_of_entries_that_re_map_imports_to_additional_lookup_locations),
        transpile_option_value: Tristate::Unknown,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        // this option can only be specified in tsconfig.json
        // use type = object to copy the value as-is
        name: "rootDirs",
        kind: CommandLineOptionKind::LIST,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        is_ts_config_only: true,
        allow_config_dir_template_substitution: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Allow_multiple_folders_to_be_treated_as_one_when_resolving_modules),
        transpile_option_value: Tristate::Unknown,
        default_value_description: OptionValue::Message(&diag::Computed_from_the_list_of_input_files),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "typeRoots",
        kind: CommandLineOptionKind::LIST,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        allow_config_dir_template_substitution: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_multiple_folders_that_act_like_Slashnode_modules_Slash_types),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "types",
        kind: CommandLineOptionKind::LIST,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Specify_type_package_names_to_be_included_without_being_referenced_in_a_source_file),
        transpile_option_value: Tristate::Unknown,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowSyntheticDefaultImports",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Allow_import_x_from_y_when_a_module_doesn_t_have_a_default_export),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "esModuleInterop",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        show_in_simplified_help_view: true,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Emit_additional_JavaScript_to_ease_support_for_importing_CommonJS_modules_This_enables_allowSyntheticDefaultImports_for_type_compatibility),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "preserveSymlinks",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Disable_resolving_symlinks_to_their_realpath_This_correlates_to_the_same_flag_in_node),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowUmdGlobalAccess",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Allow_accessing_UMD_globals_from_modules),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "moduleSuffixes",
        kind: CommandLineOptionKind::LIST,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        list_preserve_falsy_values: true,
        category: Some(&diag::Modules),
        description: Some(&diag::List_of_file_name_suffixes_to_search_when_resolving_a_module),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowImportingTsExtensions",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Allow_imports_to_include_TypeScript_file_extensions_Requires_moduleResolution_bundler_and_either_noEmit_or_emitDeclarationOnly_to_be_set),
        default_value_description: OptionValue::Bool(false),
        transpile_option_value: Tristate::Unknown,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "rewriteRelativeImportExtensions",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Rewrite_ts_tsx_mts_and_cts_file_extensions_in_relative_import_paths_to_their_JavaScript_equivalent_in_output_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "disableDynamicImportExtensionRewriting",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Disable_runtime_rewriting_of_file_extensions_in_non_literal_import_and_require_calls_when_rewriteRelativeImportExtensions_is_enabled),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "resolvePackageJsonExports",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Use_the_package_json_exports_field_when_resolving_package_imports),
        default_value_description: OptionValue::Message(&diag::X_true_when_moduleResolution_is_node16_nodenext_or_bundler_otherwise_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "resolvePackageJsonImports",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Use_the_package_json_imports_field_when_resolving_imports),
        default_value_description: OptionValue::Message(&diag::X_true_when_moduleResolution_is_node16_nodenext_or_bundler_otherwise_false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "customConditions",
        kind: CommandLineOptionKind::LIST,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Conditions_to_set_in_addition_to_the_resolver_specific_defaults_when_resolving_imports),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noUncheckedSideEffectImports",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Check_side_effect_imports),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },

    // Source Maps
    CommandLineOption {
        name: "sourceRoot",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Specify_the_root_path_for_debuggers_to_find_the_reference_source_code),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "mapRoot",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Specify_the_location_where_debugger_should_locate_map_files_instead_of_generated_locations),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "inlineSources",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Include_source_code_in_the_sourcemaps_inside_the_emitted_JavaScript),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },

    // Experimental
    CommandLineOption {
        name: "experimentalDecorators",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Enable_experimental_support_for_legacy_experimental_decorators),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "emitDecoratorMetadata",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Emit_design_type_metadata_for_decorated_declarations_in_source_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },

    // Advanced
    CommandLineOption {
        name: "jsxFactory",
        kind: CommandLineOptionKind::STRING,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Specify_the_JSX_factory_function_used_when_targeting_React_JSX_emit_e_g_React_createElement_or_h),
        default_value_description: OptionValue::String("`React.createElement`"),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "jsxFragmentFactory",
        kind: CommandLineOptionKind::STRING,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Specify_the_JSX_Fragment_reference_used_for_fragments_when_targeting_React_JSX_emit_e_g_React_Fragment_or_Fragment),
        default_value_description: OptionValue::String("React.Fragment"),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "jsxImportSource",
        kind: CommandLineOptionKind::STRING,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Specify_module_specifier_used_to_import_the_JSX_factory_functions_when_using_jsx_Colon_react_jsx_Asterisk),
        default_value_description: OptionValue::String("react"),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "resolveJsonModule",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Modules),
        description: Some(&diag::Enable_importing_json_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowArbitraryExtensions",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Modules),
        description: Some(&diag::Enable_importing_files_with_any_extension_provided_a_declaration_file_is_present),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },

    CommandLineOption {
        name: "reactNamespace",
        kind: CommandLineOptionKind::STRING,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Specify_the_object_invoked_for_createElement_This_only_applies_when_targeting_react_JSX_emit),
        default_value_description: OptionValue::String("`React`"),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "skipDefaultLibCheck",
        kind: CommandLineOptionKind::BOOLEAN,
        // We need to store these to determine whether `lib` files need to be rechecked
        affects_build_info: true,
        category: Some(&diag::Completeness),
        description: Some(&diag::Skip_type_checking_d_ts_files_that_are_included_with_TypeScript),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "emitBOM",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Emit_a_UTF_8_Byte_Order_Mark_BOM_in_the_beginning_of_output_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "newLine",
        kind: CommandLineOptionKind::ENUM, // newLineOptionMap,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Set_the_newline_character_for_emitting_files),
        default_value_description: OptionValue::String("lf"),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noErrorTruncation",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Output_Formatting),
        description: Some(&diag::Disable_truncating_types_in_error_messages),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noLib",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Disable_including_any_library_files_including_the_default_lib_d_ts),
        // We are not returning a sourceFile for lib file when asked by the program,
        // so pass --noLib to avoid reporting a file not found error.
        transpile_option_value: Tristate::True,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noResolve",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Modules),
        description: Some(&diag::Disallow_import_s_require_s_or_reference_s_from_expanding_the_number_of_files_TypeScript_should_add_to_a_project),
        // We are not doing a full typecheck, we are not resolving the whole context,
        // so pass --noResolve to avoid reporting missing file errors.
        transpile_option_value: Tristate::True,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "stripInternal",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Disable_emitting_declarations_that_have_internal_in_their_JSDoc_comments),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "disableSizeLimit",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Editor_Support),
        description: Some(&diag::Remove_the_20mb_cap_on_total_source_code_size_for_JavaScript_files_in_the_TypeScript_language_server),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "disableSourceOfProjectReferenceRedirect",
        kind: CommandLineOptionKind::BOOLEAN,
        is_ts_config_only: true,
        category: Some(&diag::Projects),
        description: Some(&diag::Disable_preferring_source_files_instead_of_declaration_files_when_referencing_composite_projects),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "disableSolutionSearching",
        kind: CommandLineOptionKind::BOOLEAN,
        is_ts_config_only: true,
        category: Some(&diag::Projects),
        description: Some(&diag::Opt_a_project_out_of_multi_project_reference_checking_when_editing),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "disableReferencedProjectLoad",
        kind: CommandLineOptionKind::BOOLEAN,
        is_ts_config_only: true,
        category: Some(&diag::Projects),
        description: Some(&diag::Reduce_the_number_of_projects_loaded_automatically_by_TypeScript),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noEmitHelpers",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Disable_generating_custom_helper_functions_like_extends_in_compiled_output),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "noEmitOnError",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        transpile_option_value: Tristate::Unknown,
        description: Some(&diag::Disable_emitting_files_if_any_type_checking_errors_are_reported),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "preserveConstEnums",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Emit),
        description: Some(&diag::Disable_erasing_const_enum_declarations_in_generated_code),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "declarationDir",
        kind: CommandLineOptionKind::STRING,
        affects_emit: true,
        affects_build_info: true,
        affects_declaration_path: true,
        is_file_path: true,
        category: Some(&diag::Emit),
        transpile_option_value: Tristate::Unknown,
        description: Some(&diag::Specify_the_output_directory_for_generated_declaration_files),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "skipLibCheck",
        kind: CommandLineOptionKind::BOOLEAN,
        // We need to store these to determine whether `lib` files need to be rechecked
        affects_build_info: true,
        category: Some(&diag::Completeness),
        description: Some(&diag::Skip_type_checking_all_d_ts_files),
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowUnusedLabels",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Disable_error_reporting_for_unused_labels),
        default_value_description: OptionValue::Tristate(Tristate::Unknown),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "allowUnreachableCode",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_build_info: true,
        category: Some(&diag::Type_Checking),
        description: Some(&diag::Disable_error_reporting_for_unreachable_code),
        default_value_description: OptionValue::Tristate(Tristate::Unknown),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "forceConsistentCasingInFileNames",
        kind: CommandLineOptionKind::BOOLEAN,
        category: Some(&diag::Interop_Constraints),
        description: Some(&diag::Ensure_that_casing_is_correct_in_imports),
        default_value_description: OptionValue::Bool(true),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "maxNodeModuleJsDepth",
        kind: CommandLineOptionKind::NUMBER,
        category: Some(&diag::JavaScript_Support),
        description: Some(&diag::Specify_the_maximum_folder_depth_used_for_checking_JavaScript_files_from_node_modules_Only_applicable_with_allowJs),
        default_value_description: OptionValue::Int(0),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "useDefineForClassFields",
        kind: CommandLineOptionKind::BOOLEAN,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        category: Some(&diag::Language_and_Environment),
        description: Some(&diag::Emit_ECMAScript_standard_compliant_class_fields),
        default_value_description: OptionValue::Message(&diag::X_true_for_ES2022_and_above_including_ESNext),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        // A list of plugins to load in the language service
        name: "plugins",
        kind: CommandLineOptionKind::LIST,
        is_ts_config_only: true,
        description: Some(&diag::Specify_a_list_of_language_service_plugins_to_include),
        category: Some(&diag::Editor_Support),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "moduleDetection",
        kind: CommandLineOptionKind::ENUM,
        affects_semantic_diagnostics: true,
        affects_emit: true,
        affects_build_info: true,
        description: Some(&diag::Control_what_method_is_used_to_detect_module_format_JS_files),
        category: Some(&diag::Language_and_Environment),
        default_value_description: OptionValue::Message(&diag::X_auto_Colon_Treat_files_with_imports_exports_import_meta_jsx_with_jsx_Colon_react_jsx_or_esm_format_with_module_Colon_node16_as_modules),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "ignoreDeprecations",
        kind: CommandLineOptionKind::STRING,
        default_value_description: OptionValue::Tristate(Tristate::Unknown),
        ..CommandLineOption::DEFAULT
    },
];

// Go: tsoptions/declscompiler.go:1211 optionsType
// PORT: ts#64457 removes this Go function (fed0bf24149f compares each field
// in options_generated.go). The port keeps it; the results are the same.
// PORT: Go reads `core.CompilerOptions` fields by reflection. This returns
// the exported fields in Go declaration order, as (JSON name, value), without
// the unexported `noCopy`. Only the tests use it: see `option_fields`.
#[must_use]
pub fn compiler_options_field_values(
    o: &CompilerOptions,
) -> Vec<(&'static str, CompilerOptionsValue)> {
    option_fields(o).map(|f| (f.name(), f.value())).collect()
}

// Go: tsoptions/declscompiler.go:1213 optionsHaveChanges
// PORT: ts#64457 removes this Go function (fed0bf24149f compares each field
// in options_generated.go). The port keeps it; the results are the same.
#[must_use]
pub fn options_have_changes(
    old_options: Option<&CompilerOptions>,
    new_options: Option<&CompilerOptions>,
    decl_filter: &dyn Fn(&CommandLineOption) -> bool,
) -> bool {
    // PORT: Go compares the two pointers first. Rust compares addresses.
    match (old_options, new_options) {
        (None, None) => return false,
        (Some(a), Some(b)) if std::ptr::eq(a, b) => return false,
        _ => {}
    }
    let (Some(old_options), Some(new_options)) = (old_options, new_options) else {
        return true;
    };
    let mut fields = option_fields(old_options).zip(option_fields(new_options));
    fields.any(|(old_field, new_field)| {
        let option = COMMAND_LINE_COMPILER_OPTIONS_MAP.get(new_field.name());
        let Some(option) = option.filter(|option| decl_filter(option)) else {
            return false;
        };
        let (old_value, new_value) = (old_field.value(), new_field.value());
        if option.strict_flag {
            let (
                CompilerOptionsValue::Tristate(old_value),
                CompilerOptionsValue::Tristate(new_value),
            ) = (&old_value, &new_value)
            else {
                panic!("strict option is not a Tristate");
            };
            return old_options.get_strict_option_value(*old_value)
                != new_options.get_strict_option_value(*new_value);
        }
        if option.name == "paths" {
            // Go compares the order of the keys too, and the directory of
            // relative substitutions.
            return old_options.paths.as_ref().map(IndexMap::as_slice)
                != new_options.paths.as_ref().map(IndexMap::as_slice)
                || old_options.get_paths_base_path("") != new_options.get_paths_base_path("");
        }
        new_value != old_value
    })
}

// Go: tsoptions/options_generated.go:372 CompilerOptionsAffectSemanticDiagnostics
#[must_use]
pub fn compiler_options_affect_semantic_diagnostics(
    old_options: Option<&CompilerOptions>,
    new_options: Option<&CompilerOptions>,
) -> bool {
    // Effect-TS/tsgo patch 028: Effect plugin options affect Effect diagnostics.
    // Without the rules (a standalone API process) they affect nothing, and
    // its build info records none (`rulerunner::enabled_options`).
    use crate::effect::rulerunner::enabled_options;
    if old_options.and_then(enabled_options) != new_options.and_then(enabled_options) {
        return true;
    }
    options_have_changes(old_options, new_options, &|option| {
        option.affects_semantic_diagnostics
    })
}

// Go: tsoptions/options_generated.go:558 CompilerOptionsAffectDeclarationPath
#[must_use]
pub fn compiler_options_affect_declaration_path(
    old_options: Option<&CompilerOptions>,
    new_options: Option<&CompilerOptions>,
) -> bool {
    options_have_changes(old_options, new_options, &|option| {
        option.affects_declaration_path
    })
}

// Go: tsoptions/options_generated.go:580 CompilerOptionsAffectEmit
#[must_use]
pub fn compiler_options_affect_emit(
    old_options: Option<&CompilerOptions>,
    new_options: Option<&CompilerOptions>,
) -> bool {
    options_have_changes(old_options, new_options, &|option| option.affects_emit)
}

// ---------------------------------------------------------------------------
// tsoptions/namemap.go
// ---------------------------------------------------------------------------

// Go: tsoptions/namemap.go:10 CompilerNameMap
pub static COMPILER_NAME_MAP: LazyLock<NameMap> =
    LazyLock::new(|| get_name_map_from_list(&OPTIONS_DECLARATIONS));
// Go: tsoptions/namemap.go:11 BuildNameMap
pub static BUILD_NAME_MAP: LazyLock<NameMap> =
    LazyLock::new(|| get_name_map_from_list(&BUILD_OPTS));

// Go: tsoptions/namemap.go:14 GetNameMapFromList
#[must_use]
pub fn get_name_map_from_list(opt_decls: &'static [&'static CommandLineOption]) -> NameMap {
    NameMap(opt_decls)
}

// Go: tsoptions/namemap.go:29 NameMap
// PORT: Go keeps a map of the lower case names and a map of the short names.
// The command line looks up few names, so this searches the list. Go
// `OrderedMap.Set` replaces the value of a name that is there already, so
// the search takes the last option with a name.
#[derive(Clone, Copy, Default)]
pub struct NameMap(&'static [&'static CommandLineOption]);

impl NameMap {
    // Go: tsoptions/namemap.go:34 Get
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&'static CommandLineOption> {
        let name = strings::to_lower(name);
        let mut options = self.0.iter().rev();
        let option = options.find(|option| option.name.eq_ignore_ascii_case(&name));
        option.copied()
    }

    // Go: tsoptions/namemap.go:38 GetFromShort
    #[must_use]
    pub fn get_from_short(&self, short_name: &str) -> Option<&'static CommandLineOption> {
        // returns option only if shortName is a valid short option
        if short_name.is_empty() {
            return None;
        }
        let mut options = self.0.iter().rev();
        let option = options.find(|option| option.short_name == short_name)?;
        self.get(option.name)
    }

    // Go: tsoptions/namemap.go:47 GetOptionDeclarationFromName
    #[must_use]
    pub fn get_option_declaration_from_name(
        &self,
        option_name: &str,
        allow_short: bool,
    ) -> Option<&'static CommandLineOption> {
        let option_name = strings::to_lower(option_name);
        // Try to translate short option names to their full equivalents.
        if allow_short && let Some(option) = self.get_from_short(&option_name) {
            return Some(option);
        }
        self.get(&option_name)
    }
}

// ---------------------------------------------------------------------------
// tsoptions/declsbuild.go
// ---------------------------------------------------------------------------

// Go: tsoptions/declarations_generated.go:1052 TscBuildOption
pub static TSC_BUILD_OPTION: CommandLineOption = CommandLineOption {
    name: "build",
    kind: CommandLineOptionKind::BOOLEAN,
    short_name: "b",
    show_in_simplified_help_view: true,
    category: Some(&diag::Command_line_Options),
    description: Some(&diag::Build_one_or_more_projects_and_their_dependencies_if_out_of_date),
    default_value_description: OptionValue::Bool(false),
    ..CommandLineOption::DEFAULT
};

// Go: tsoptions/declarations_generated.go:1062 OptionsForBuild
// PORT: the Go list starts with `TscBuildOption`. It is not here: help prints
// the others only, and `BUILD_OPTS` has it.
pub static OPTIONS_FOR_BUILD: &[CommandLineOption] = &[
    CommandLineOption {
        name: "verbose",
        short_name: "v",
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Enable_verbose_logging),
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "dry",
        short_name: "d",
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Show_what_would_be_built_or_deleted_if_specified_with_clean),
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "force",
        short_name: "f",
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Build_all_projects_including_those_that_appear_to_be_up_to_date),
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "clean",
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Delete_the_outputs_of_all_projects),
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "builders",
        kind: CommandLineOptionKind::NUMBER,
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Set_the_number_of_projects_to_build_concurrently),
        default_value_description: OptionValue::Message(&diag::X_4_unless_singleThreaded_is_passed),
        min_value: 1,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "stopBuildOnErrors",
        category: Some(&diag::Command_line_Options),
        description: Some(&diag::Skip_building_downstream_projects_on_error_in_upstream_project),
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
];

// Go: tsoptions/declarations_generated.go:15 BuildOpts
pub static BUILD_OPTS: LazyLock<Vec<&'static CommandLineOption>> = LazyLock::new(|| {
    concat_options(&[
        COMMON_OPTIONS_WITH_BUILD,
        std::slice::from_ref(&TSC_BUILD_OPTION),
        OPTIONS_FOR_BUILD,
    ])
});

// ---------------------------------------------------------------------------
// tsoptions/declstypeacquisition.go
// ---------------------------------------------------------------------------

// Go: tsoptions/declarations_generated.go:1118 typeAcquisitionDeclaration
pub static TYPE_ACQUISITION_DECLARATION: CommandLineOption = CommandLineOption {
    name: "typeAcquisition",
    kind: CommandLineOptionKind::OBJECT,
    element_options: Some(&TYPE_ACQUISITION_OPTIONS_MAP),
    ..CommandLineOption::DEFAULT
};
static TYPE_ACQUISITION_OPTIONS_MAP: LazyLock<CommandLineOptionNameMap> =
    LazyLock::new(|| command_line_options_to_map(&concat_options(&[TYPE_ACQUISITION_DECLS])));

// Do not delete this without updating the website's tsconfig generation.
// Go: tsoptions/declarations_generated.go:963 typeAcquisitionDecls
static TYPE_ACQUISITION_DECLS: &[CommandLineOption] = &[
    CommandLineOption {
        name: "enable",
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "include",
        kind: CommandLineOptionKind::LIST,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "exclude",
        kind: CommandLineOptionKind::LIST,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "disableFilenameBasedTypeAcquisition",
        kind: CommandLineOptionKind::BOOLEAN,
        default_value_description: OptionValue::Bool(false),
        ..CommandLineOption::DEFAULT
    },
];

// ---------------------------------------------------------------------------
// The options of tsconfig.json
// ---------------------------------------------------------------------------

// Go: tsoptions/declarations_generated.go:1112 compilerOptionsDeclaration (ts#64457 generates it)
pub static COMPILER_OPTIONS_DECLARATION: CommandLineOption = CommandLineOption {
    name: "compilerOptions",
    kind: CommandLineOptionKind::OBJECT,
    element_options: Some(&COMMAND_LINE_COMPILER_OPTIONS_MAP),
    ..CommandLineOption::DEFAULT
};

// Go: tsoptions/declarations_generated.go:1135 compileOnSaveCommandLineOption (ts#64457 generates it)
pub static COMPILE_ON_SAVE_COMMAND_LINE_OPTION: CommandLineOption = CommandLineOption {
    name: "compileOnSave",
    kind: CommandLineOptionKind::BOOLEAN,
    default_value_description: OptionValue::Bool(false),
    ..CommandLineOption::DEFAULT
};

// Go: tsoptions/declarations_generated.go:1124 extendsOptionDeclaration (ts#64457 generates it)
// The element options are for an object in the place of the list.
pub static EXTENDS_OPTION_DECLARATION: CommandLineOption = CommandLineOption {
    name: "extends",
    kind: CommandLineOptionKind::LIST_OR_ELEMENT,
    category: Some(&diag::File_Management),
    element_options: Some(&EXTENDS_ELEMENT_OPTIONS),
    ..CommandLineOption::DEFAULT
};
static EXTENDS_ELEMENT_OPTIONS: LazyLock<CommandLineOptionNameMap> =
    LazyLock::new(|| command_line_options_to_map(EXTENDS_OPTION_DECLARATION.elements().as_slice()));

// Go: tsoptions/declarations_generated.go:1141 tsconfigRootOptionsMap (ts#64457 generates it)
pub static TSCONFIG_ROOT_OPTIONS_MAP: CommandLineOption = CommandLineOption {
    name: "undefined", // should never be needed since this is root
    kind: CommandLineOptionKind::OBJECT,
    element_options: Some(&TSCONFIG_ROOT_ELEMENT_OPTIONS),
    ..CommandLineOption::DEFAULT
};
static TSCONFIG_ROOT_ELEMENT_OPTIONS: LazyLock<CommandLineOptionNameMap> = LazyLock::new(|| {
    let mut options = vec![
        &COMPILER_OPTIONS_DECLARATION,
        &TYPE_ACQUISITION_DECLARATION,
        &EXTENDS_OPTION_DECLARATION,
        &COMPILE_ON_SAVE_COMMAND_LINE_OPTION,
    ];
    options.extend(TSCONFIG_ROOT_LISTS);
    command_line_options_to_map(&options)
});
static TSCONFIG_ROOT_LISTS: &[CommandLineOption] = &[
    CommandLineOption {
        name: "references",
        kind: CommandLineOptionKind::LIST, // should be a list of projectReference
        // Category: diagnostics.Projects,
        ..CommandLineOption::DEFAULT
    },
    // tsgo#4712
    CommandLineOption {
        name: "contentMappers",
        kind: CommandLineOptionKind::LIST, // list of content mapper objects
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "files",
        kind: CommandLineOptionKind::LIST,
        // Category: diagnostics.File_Management,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "include",
        kind: CommandLineOptionKind::LIST,
        // Category: diagnostics.File_Management,
        // DefaultValueDescription: diagnostics.if_files_is_specified_otherwise_Asterisk_Asterisk_Slash_Asterisk,
        ..CommandLineOption::DEFAULT
    },
    CommandLineOption {
        name: "exclude",
        kind: CommandLineOptionKind::LIST,
        // Category: diagnostics.File_Management,
        // DefaultValueDescription: diagnostics.Node_modules_bower_components_jspm_packages_plus_the_value_of_outDir_if_one_is_specified,
        ..CommandLineOption::DEFAULT
    },
];
