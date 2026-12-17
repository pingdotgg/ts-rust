//! Go: internal/testutil/harnessutil/harnessutil.go (the parts the compiler
//! runner uses that `support::harnessutil` does not have: `CompileFiles`,
//! the option setup, `CompilationResult`, the file based test
//! configurations, `SkipUnsupportedCompilerOptions`, `EnumerateFiles`) and
//! recorderfs.go.
//!
//! PORT: the program is process state in the port. Each compilation is a
//! program version (`program::new_program_version`) that a caller reads
//! inside `core::enter_program` (`CompilationResult::enter`). The OS
//! override is for the whole process, so every compilation of one test
//! shares one `MapFs` (`GLOBAL_FS`): a compilation imports its files into
//! it, and `CompilationResult::enter` imports the files of that
//! compilation again. A test process runs one test configuration (see
//! child.rs).
//!
//! PORT: Go `t.Fatalf` and `t.Skipf` are panics here (`fatal`, `skip`); the
//! child catches them per subtest.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

// PORT: Go `tspath.ToRootedPath` (rooted_path.go:29) and its typed forms
// are the API lane's copy until tspath has the ts#64159 rooted path types.
use ts_goport::api::to_rooted_path;
use ts_goport::baseline::type_symbol::TestFile;
use ts_goport::contentmapper::{self, Mapper, ProjectSpec};
use ts_goport::core::{ProgramScope, enter_program};
use ts_goport::emitter::program_emit::{EmitOptions, EmitResult, WriteFile, WriteFileData};
use ts_goport::execute::incremental::build_info::BuildInfo;
use ts_goport::execute::incremental::incremental::{BuildInfoReader, new_build_info_reader};
use ts_goport::execute::incremental::program::{
    Program as IncrementalProgram, new_program as new_incremental_program, read_build_info_program,
};
use ts_goport::execute::tsc::compile::Writer;
use ts_goport::frontend::bundled;
use ts_goport::frontend::compiler::{CompilerHost, ProgramOptions, new_compiler_host};
use ts_goport::frontend::outputpaths::get_output_extension;
use ts_goport::frontend::prelude::*;
use ts_goport::frontend::vfs::{OsOverride, install_os_override};
use ts_goport::gostd::context::background;
use ts_goport::program::{self as tsprogram, ls_program};

use super::check_order::{make_editor_requests, query_nodes};
use crate::support::baseline::{is_merged_layout, test_data_path};
use crate::support::contentmappertest;
use crate::support::harnessutil::TracerForBaselining;
use crate::support::vfstest::{self, MapFile, MapFs};
use crate::tsoptions::tsoptionstest::type_script_submodule_path;

// Go: harnessutil.go:42 testLibFolder
// Posix-style path to additional test libraries
const TEST_LIB_FOLDER: &str = "/.lib";

// Go: harnessutil.go:58 TestConfiguration
// This maps a compiler setting to its string value, after splitting by commas,
// handling inclusions and exclusions, and deduplicating.
// For example, if a test file contains:
//
//	// @target: esnext, es2015
//
// Then the map will map "target" to "esnext", and another map will map "target" to "es2015".
pub type TestConfiguration = BTreeMap<String, String>;

// Go: harnessutil.go:60 NamedTestConfiguration
#[derive(Clone, Debug)]
pub struct NamedTestConfiguration {
    pub name: String,
    pub config: TestConfiguration,
}

// Go: harnessutil.go:65 HarnessOptions
// PORT: Go `CaseSensitivity` (ts#64159) is the bool
// `use_case_sensitive_file_names`; Go `CurrentDirectory` is a rooted
// directory path.
#[derive(Clone, Debug, Default)]
pub struct HarnessOptions {
    pub use_case_sensitive_file_names: bool,
    pub baseline_file: String,
    pub include_built_file: String,
    pub file_name: String,
    pub lib_files: Vec<String>,
    pub no_implicit_references: bool,
    pub current_directory: String,
    pub symlink: String,
    pub link: String,
    pub no_types_and_symbols: bool,
    pub full_emit_paths: bool,
    pub report_diagnostics: bool,
    pub capture_suggestions: bool,
    pub typescript_version: String,
    pub check_order: String,
}

/// Go `t.Fatalf`: fails the running subtest.
pub fn fatal(message: String) -> ! {
    panic!("{message}");
}

/// The panic payload of Go `t.Skipf` (see `skip`).
pub struct SkipPayload(pub String);

/// Go `t.Skipf`: skips the running test.
pub fn skip(message: String) -> ! {
    std::panic::panic_any(SkipPayload(message));
}

/// The part of a Go `*tsoptions.ParsedCommandLine` that `CompileFilesEx`
/// reads: `ConfigFile`, `Errors`, `ParsedConfig.ContentMappers` (tsgo#4712)
/// and `BaseDirectory()` (ts#64159).
#[derive(Clone, Default)]
pub struct TsConfigPart {
    pub config_file: Option<Rc<TsConfigSourceFile>>,
    /// Go `BaseDirectory()`: the config file's directory. The Rust
    /// `ParsedCommandLine` keeps it in `compare_paths_options`.
    pub base_directory: String,
    pub errors: Vec<Diagnostic>,
    pub content_mappers: Vec<Rc<Mapper>>,
}

impl TsConfigPart {
    fn new(tsconfig: &ParsedCommandLine) -> TsConfigPart {
        TsConfigPart {
            config_file: tsconfig.config_file.clone(),
            base_directory: tsconfig.compare_paths_options.current_directory.clone(),
            errors: tsconfig.errors.clone(),
            content_mappers: tsconfig.parsed_config.content_mappers.clone(),
        }
    }
}

/// Go `defer f()`: runs `f` when the scope ends, also on a panic.
struct Defer<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for Defer<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

// Go: harnessutil.go:83 CompileFiles
pub fn compile_files(
    input_files: &[TestFile],
    other_files: &[TestFile],
    test_config: Option<&TestConfiguration>,
    tsconfig: Option<&ParsedCommandLine>,
    current_directory: &str,
    symlinks: &BTreeMap<String, String>,
) -> CompilationResult {
    let mut compiler_options = match tsconfig {
        Some(tsconfig) => (*tsconfig.parsed_config.compiler_options).clone(),
        None => CompilerOptions::default(),
    };
    // Set default options for tests
    if compiler_options.new_line == NewLineKind::NONE {
        compiler_options.new_line = NewLineKind::CRLF;
    }
    if compiler_options.skip_default_lib_check == Tristate::Unknown {
        compiler_options.skip_default_lib_check = Tristate::True;
    }
    compiler_options.no_error_truncation = Tristate::True;
    let mut harness_options = HarnessOptions {
        use_case_sensitive_file_names: true,
        current_directory: current_directory.to_string(),
        ..HarnessOptions::default()
    };

    // Parse harness and compiler options from the test configuration
    if let Some(test_config) = test_config {
        set_options_from_test_config(
            test_config,
            &mut compiler_options,
            &mut harness_options,
            current_directory,
            false, /*allowUnknownOptions*/
        );
    }

    let tsconfig_part = tsconfig.map(TsConfigPart::new);
    compile_files_ex(
        input_files,
        other_files,
        &harness_options,
        &compiler_options,
        current_directory,
        symlinks,
        tsconfig_part.as_ref(),
    )
}

/// The inputs of a `CompileFilesEx` call, for `CompilationResult::repeat`.
#[derive(Clone)]
struct CompileInputs {
    input_files: Vec<TestFile>,
    other_files: Vec<TestFile>,
    harness_options: HarnessOptions,
    compiler_options: CompilerOptions,
    current_directory: String,
    symlinks: BTreeMap<String, String>,
    tsconfig: Option<TsConfigPart>,
}

// Go: harnessutil.go:117 CompileFilesEx
pub fn compile_files_ex(
    input_files: &[TestFile],
    other_files: &[TestFile],
    harness_options: &HarnessOptions,
    compiler_options: &CompilerOptions,
    current_directory: &str,
    symlinks: &BTreeMap<String, String>,
    tsconfig: Option<&TsConfigPart>,
) -> CompilationResult {
    let mut program_file_names = Vec::new();
    for file in input_files {
        let file_name = to_rooted_path(&file.unit_name, current_directory);

        if !file_extension_is(&file_name, EXTENSION_JSON)
            && !file_extension_is(&file_name, EXTENSION_TS_BUILD_INFO)
        {
            program_file_names.push(file_name);
        }
    }

    // !!! Note: lib files are not going to be in `built/local`.
    // In addition, not all files that used to be in `built/local` are going to exist.
    // Files from built\local that are requested by test "@includeBuiltFiles" to be in the context.
    // Treat them as library files, so include them in build, but not in baselines.

    // Performance optimization; avoid copying in the /.lib folder if the test doesn't need it.
    let lib_folder_prefix = format!("{TEST_LIB_FOLDER}/");
    let mut include_lib_dir = input_files
        .iter()
        .any(|file| file.content.contains(&lib_folder_prefix));

    // Files from testdata\lib that are requested by "@libFiles"
    for lib_file in &harness_options.lib_files {
        if lib_file == "lib.d.ts" && compiler_options.no_lib != Tristate::True {
            // We used to override lib with a custom lib.d.ts for some reason. Skip this unless it becomes necessary.
            continue;
        }
        // Go `currentDirectory.ResolveFile(tspath.CombinePaths(testLibFolder, libFile))`.
        program_file_names.push(to_rooted_path(
            &combine_paths(TEST_LIB_FOLDER, &[lib_file]),
            current_directory,
        ));
        include_lib_dir = true;
    }

    // The merged layout has no submodule and no skip here.
    if include_lib_dir
        && !is_merged_layout()
        && !type_script_submodule_path().join("package.json").exists()
    {
        skip("TypeScript submodule does not exist".to_string());
    }

    // ts#64159 removes the N block that made the path options absolute
    // (`convertToOptionsWithAbsolutePaths`, harnessutil.go:162 at
    // 673a5f17d713): `getOptionValue` and the tsconfig parse root them.

    let content_mappers: Vec<Rc<Mapper>> = tsconfig
        .map(|tsconfig| tsconfig.content_mappers.clone())
        .unwrap_or_default();

    // Create fake FS for testing
    let mut testfs: BTreeMap<String, MapFile> = BTreeMap::new();
    for file in input_files {
        let file_name = get_normalized_absolute_path(&file.unit_name, current_directory);
        testfs.insert(file_name, MapFile::from(file.content.as_str()));
    }
    for file in other_files {
        let file_name = get_normalized_absolute_path(&file.unit_name, current_directory);
        testfs.insert(file_name, MapFile::from(file.content.as_str()));
    }
    for (src, target) in symlinks {
        let src_file_name = get_normalized_absolute_path(src, current_directory);
        let target_file_name = get_normalized_absolute_path(target, current_directory);
        testfs.insert(src_file_name, vfstest::symlink(&target_file_name));
    }

    if include_lib_dir {
        for (path, file) in test_lib_folder_map() {
            testfs.insert(path.clone(), file.clone());
        }
    }

    let fs = MapFs::from_map(testfs, harness_options.use_case_sensitive_file_names);
    install_global_fs(
        &fs,
        current_directory,
        harness_options.use_case_sensitive_file_names,
    );
    let recorder = OutputRecorder::default();

    // Content mappers, when trusted, are served in-process by the test mapper (see contentmappertest).
    // The host is shared by the pre- and post-emit programs and torn down when this compilation finishes.
    let content_mapper_host: Option<Rc<dyn contentmapper::Host>> =
        (compiler_options.run_external_code.is_true() && !content_mappers.is_empty()).then(|| {
            contentmapper::new_host(
                &background(),
                contentmappertest::new_spawner(),
                ts_goport::locale::DEFAULT,
            )
        });
    let _close_content_mapper_host = Defer(content_mapper_host.clone().map(|host| {
        move || {
            let _ = host.close();
        }
    }));

    // ts#64159 (harnessutil.go:208): the base directory is the config's,
    // else the current directory. The program resolves against it (R1), so
    // include specs match as in the config (`GetMatchedIncludeSpec`).
    let base_directory = match tsconfig {
        Some(tsconfig) if !tsconfig.base_directory.is_empty() => tsconfig.base_directory.clone(),
        _ => current_directory.to_string(),
    };
    let mut config = new_parsed_command_line(
        Arc::new(compiler_options.clone()),
        program_file_names,
        None,
        ComparePathsOptions {
            use_case_sensitive_file_names: harness_options.use_case_sensitive_file_names,
            current_directory: base_directory,
        },
    );
    config.parsed_config.content_mappers = content_mappers;
    config.config_file = tsconfig.and_then(|tsconfig| tsconfig.config_file.clone());
    config.errors = tsconfig
        .map(|tsconfig| tsconfig.errors.clone())
        .unwrap_or_default();
    let config = Rc::new(config);
    // PORT: Go `Host.Project` returns nil only after `Close`, which cannot
    // happen here.
    let content_mapper_project: Option<Rc<dyn contentmapper::Project>> =
        content_mapper_host.as_ref().and_then(|host| {
            host.project(ProjectSpec {
                config_file_name: config.config_name().to_string(),
                mappers: config.content_mappers().to_vec(),
                compiler_options: Some(config.compiler_options().clone()),
            })
        });
    let _close_content_mapper_project = Defer(content_mapper_project.clone().map(|project| {
        move || {
            let _ = project.close();
        }
    }));

    let tracer_bytes: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let tracer_writer: Writer = tracer_bytes.clone();
    let tracer = Rc::new(RefCell::new(TracerForBaselining::new(
        ComparePathsOptions {
            use_case_sensitive_file_names: harness_options.use_case_sensitive_file_names,
            current_directory: current_directory.to_string(),
        },
        tracer_writer,
        Some(tracer_bytes),
    )));
    let host = create_compiler_host(current_directory, tracer.clone(), content_mapper_project);
    let mut result = compile_files_with_host(host, config, harness_options, &recorder);
    result.symlinks = symlinks.clone();
    result.trace = tracer.borrow().string();
    result.repeat_inputs = Some(Box::new(CompileInputs {
        input_files: input_files.to_vec(),
        other_files: other_files.to_vec(),
        harness_options: harness_options.clone(),
        compiler_options: compiler_options.clone(),
        current_directory: current_directory.to_string(),
        symlinks: symlinks.clone(),
        tsconfig: tsconfig.cloned(),
    }));
    result
}

// Go: harnessutil.go:241 testLibFolderMap
// The lib dir is `testdata/tests/lib` at the merged layout, the submodule's
// `tests/lib` before.
fn test_lib_folder_map() -> &'static BTreeMap<String, MapFile> {
    static MAP: OnceLock<BTreeMap<String, MapFile>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut testfs = BTreeMap::new();
        let root = if is_merged_layout() {
            test_data_path()
        } else {
            type_script_submodule_path()
        }
        .join("tests")
        .join("lib");
        fn walk(dir: &std::path::Path, rel: &str, testfs: &mut BTreeMap<String, MapFile>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .unwrap_or_else(|err| panic!("Failed to read lib dir: {err}"))
                .map(|entry| entry.expect("lib dir entry"))
                .collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                if entry.file_type().expect("lib dir entry type").is_dir() {
                    walk(&entry.path(), &path, testfs);
                } else {
                    let content = std::fs::read(entry.path())
                        .unwrap_or_else(|err| panic!("Failed to read lib dir: {err}"));
                    testfs.insert(format!("{TEST_LIB_FOLDER}/{path}"), MapFile::from(content));
                }
            }
        }
        walk(&root, "", &mut testfs);
        testfs
    })
}

// Go: harnessutil.go:266 SetOptionsFromTestConfig
pub fn set_options_from_test_config(
    test_config: &TestConfiguration,
    compiler_options: &mut CompilerOptions,
    harness_options: &mut HarnessOptions,
    current_directory: &str,
    allow_unknown_options: bool,
) {
    for (name, value) in test_config {
        if name == "typescriptversion" {
            continue;
        }

        if let Some(command_line_option) = get_command_line_option(name) {
            let parsed_value = get_option_value(command_line_option, value, current_directory);
            // ts#64457 (harnessutil.go:271): Go `ParseCompilerOptions` returns
            // no errors, so there is no "Error parsing value" failure.
            parse_compiler_options(command_line_option.name, parsed_value, compiler_options);
            continue;
        }
        if let Some(harness_option) = get_harness_option(name) {
            let parsed_value = get_option_value(harness_option, value, current_directory);
            parse_harness_option(harness_option.name, parsed_value, harness_options);
            continue;
        }
        if !allow_unknown_options {
            fatal(format!("Unknown compiler option '{name}'."));
        }
    }
}

/// Leaks a declaration so it has the Go pointer lifetime.
fn leak_option(name: &'static str, kind: CommandLineOptionKind) -> &'static CommandLineOption {
    Box::leak(Box::new(CommandLineOption {
        name,
        kind,
        ..CommandLineOption::default()
    }))
}

// Go: harnessutil.go:290 compilerOptions
fn compiler_options_declarations() -> &'static [&'static CommandLineOption] {
    static DECLS: OnceLock<Vec<&'static CommandLineOption>> = OnceLock::new();
    DECLS.get_or_init(|| {
        let mut decls: Vec<&'static CommandLineOption> = OPTIONS_DECLARATIONS.clone();
        decls.push(leak_option(
            "allowNonTsExtensions",
            CommandLineOptionKind::BOOLEAN,
        ));
        decls.push(leak_option(
            "noErrorTruncation",
            CommandLineOptionKind::BOOLEAN,
        ));
        decls.push(leak_option(
            "suppressOutputPathCheck",
            CommandLineOptionKind::BOOLEAN,
        ));
        decls.push(leak_option("noCheck", CommandLineOptionKind::BOOLEAN));
        decls
    })
}

// Go: harnessutil.go:312 harnessCommandLineOptions
fn harness_command_line_options() -> &'static [&'static CommandLineOption] {
    static DECLS: OnceLock<Vec<&'static CommandLineOption>> = OnceLock::new();
    DECLS.get_or_init(|| {
        vec![
            leak_option("useCaseSensitiveFileNames", CommandLineOptionKind::BOOLEAN),
            leak_option("baselineFile", CommandLineOptionKind::STRING),
            leak_option("includeBuiltFile", CommandLineOptionKind::STRING),
            leak_option("fileName", CommandLineOptionKind::STRING),
            leak_option("libFiles", CommandLineOptionKind::LIST),
            leak_option("noImplicitReferences", CommandLineOptionKind::BOOLEAN),
            leak_option("currentDirectory", CommandLineOptionKind::STRING),
            leak_option("symlink", CommandLineOptionKind::STRING),
            leak_option("link", CommandLineOptionKind::STRING),
            leak_option("noTypesAndSymbols", CommandLineOptionKind::BOOLEAN),
            // Emitted js baseline will print full paths for every output file
            leak_option("fullEmitPaths", CommandLineOptionKind::BOOLEAN),
            // used to enable error collection in `transpile` baselines
            leak_option("reportDiagnostics", CommandLineOptionKind::BOOLEAN),
            // Adds suggestion diagnostics to error baselines
            leak_option("captureSuggestions", CommandLineOptionKind::BOOLEAN),
            // Changes the order in which the checker is queried; see CHECK_ORDERS
            leak_option("checkOrder", CommandLineOptionKind::STRING),
        ]
    })
}

// Go: harnessutil.go:378 checkOrders
// Checker results should not depend on the order in which files and
// locations are queried. These orders let tests demonstrate that. Each
// applies to both checking and emit, which queries the checker too.
const CHECK_ORDERS: &[&str] = &[
    // Check and emit all files in program order.
    "default",
    // Check and emit files one at a time in reverse program order.
    "reverse",
    // Check and emit each file with a fresh program that has checked
    // nothing else.
    "isolated",
    // Before checking or emitting, ask for the type, symbol, contextual
    // type and resolved signature of every expression and name in each
    // file, innermost and last first, as an editor might.
    "typesfirst",
    // Before checking or emitting, make the requests an editor makes of
    // each file: signature help at every argument, its inlay hints, then
    // hover over every name, innermost and last first.
    "editorfirst",
];

// Go: harnessutil.go:396 getHarnessOption
fn get_harness_option(name: &str) -> Option<&'static CommandLineOption> {
    harness_command_line_options()
        .iter()
        .copied()
        .find(|option| option.name.eq_ignore_ascii_case(name))
}

// Go: harnessutil.go:402 parseHarnessOption
fn parse_harness_option(
    key: &str,
    value: CompilerOptionsValue,
    harness_options: &mut HarnessOptions,
) {
    let as_bool = |value: &CompilerOptionsValue| match value {
        CompilerOptionsValue::Bool(b) => *b,
        _ => panic!("interface conversion: interface {{}} is not bool"),
    };
    let as_string = |value: &CompilerOptionsValue| match value {
        CompilerOptionsValue::String(s) => s.clone(),
        _ => panic!("interface conversion: interface {{}} is not string"),
    };
    match key {
        "useCaseSensitiveFileNames" => {
            harness_options.use_case_sensitive_file_names = as_bool(&value);
        }
        "baselineFile" => harness_options.baseline_file = as_string(&value),
        "includeBuiltFile" => harness_options.include_built_file = as_string(&value),
        "fileName" => harness_options.file_name = as_string(&value),
        "libFiles" => {
            let Some(list) = value.as_any_slice() else {
                panic!("interface conversion: interface {{}} is not []interface {{}}");
            };
            harness_options.lib_files = list.iter().map(as_string).collect();
        }
        "noImplicitReferences" => harness_options.no_implicit_references = as_bool(&value),
        // ts#64159 (harnessutil.go:395): rooted against the current one.
        "currentDirectory" => {
            harness_options.current_directory =
                to_rooted_path(&as_string(&value), &harness_options.current_directory);
        }
        "symlink" => harness_options.symlink = as_string(&value),
        "link" => harness_options.link = as_string(&value),
        "noTypesAndSymbols" => harness_options.no_types_and_symbols = as_bool(&value),
        "fullEmitPaths" => harness_options.full_emit_paths = as_bool(&value),
        "reportDiagnostics" => harness_options.report_diagnostics = as_bool(&value),
        "captureSuggestions" => harness_options.capture_suggestions = as_bool(&value),
        "typescriptVersion" => harness_options.typescript_version = as_string(&value),
        "checkOrder" => {
            let value = as_string(&value);
            let order = value.to_lowercase();
            if !CHECK_ORDERS.contains(&order.as_str()) {
                fatal(format!("Unknown check order '{value}'."));
            }
            harness_options.check_order = order;
        }
        _ => fatal(format!("Unknown harness option '{key}'.")),
    }
}

// Go: harnessutil.go:450 getOptionValue
fn get_option_value(
    option: &'static CommandLineOption,
    value: &str,
    cwd: &str,
) -> CompilerOptionsValue {
    match option.kind {
        CommandLineOptionKind::STRING => {
            if option.is_file_path {
                return CompilerOptionsValue::String(get_normalized_absolute_path(value, cwd));
            }
            CompilerOptionsValue::String(value.to_string())
        }
        CommandLineOptionKind::NUMBER => match go_atoi(value) {
            Some(num) => CompilerOptionsValue::Int(num),
            None => fatal(format!(
                "Value for option '{}' must be a number, got: {value}",
                option.name
            )),
        },
        CommandLineOptionKind::BOOLEAN => match value.to_lowercase().as_str() {
            "true" => CompilerOptionsValue::Bool(true),
            "false" => CompilerOptionsValue::Bool(false),
            _ => fatal(format!(
                "Value for option '{}' must be a boolean, got: {value}",
                option.name
            )),
        },
        CommandLineOptionKind::ENUM => {
            let enum_map = option.enum_map().expect("enum option has a map");
            match enum_map.get(&value.to_lowercase()) {
                Some(enum_val) => enum_val,
                None => fatal(format!(
                    "Value for option '{}' must be one of {}, got: {value}",
                    option.name,
                    enum_map.keys().collect::<Vec<_>>().join(",")
                )),
            }
        }
        CommandLineOptionKind::LIST | CommandLineOptionKind::LIST_OR_ELEMENT => {
            let (list_val, errors) = parse_list_type_option(option, value);
            if option
                .elements()
                .is_some_and(|elements| elements.is_file_path)
            {
                // Go `core.Map` keeps a nil list nil.
                let CompilerOptionsValue::List(list) = list_val else {
                    return list_val;
                };
                return CompilerOptionsValue::List(
                    list.into_iter()
                        .map(|item| {
                            let CompilerOptionsValue::String(item) = item else {
                                panic!("interface conversion: interface {{}} is not string");
                            };
                            CompilerOptionsValue::String(get_normalized_absolute_path(&item, cwd))
                        })
                        .collect(),
                );
            }
            if !errors.is_empty() {
                fatal(format!(
                    "Unknown value '{value}' for compiler option '{}'",
                    option.name
                ));
            }
            list_val
        }
        CommandLineOptionKind::OBJECT => fatal(format!(
            "Object type options like '{}' are not supported",
            option.name
        )),
        _ => CompilerOptionsValue::Nil,
    }
}

/// Go `strconv.Atoi`: an optional sign and decimal digits that fit a
/// 64-bit int.
fn go_atoi(value: &str) -> Option<i64> {
    let digits = value
        .strip_prefix('+')
        .or_else(|| value.strip_prefix('-'))
        .unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<i64>().ok()
}

// Go: harnessutil.go:495 cachedCompilerHost
// PORT: Go keeps a process-wide parse cache (`sourceFileCache`) so the
// programs of all tests share lib files. A test process here runs one
// configuration, so the host parses each file (Go `compiler.NewCompilerHost`).

// Go: harnessutil.go:631 createCompilerHost
// PORT: Go wraps the map file system in `bundled.WrapFS` and the output
// recorder. Here the host reads the shared map through bundled, and emit
// writes go through the recorder's `WriteFile` callback (see
// `OutputRecorder`).
fn create_compiler_host(
    current_directory: &str,
    tracer: Rc<RefCell<TracerForBaselining>>,
    content_mapper_project: Option<Rc<dyn contentmapper::Project>>,
) -> Rc<dyn CompilerHost> {
    let fs = bundled::wrap_fs(global_fs().fs());
    new_compiler_host(
        current_directory,
        fs,
        &bundled::lib_path(),
        None,
        Some(Rc::new(move |msg: &'static Message, args: Vec<String>| {
            tracer.borrow_mut().trace(msg, args);
        })),
        content_mapper_project,
    )
}

/// A Go `compiler.ProgramLike`: the program, or the incremental program
/// when `incremental` is set (Go `createProgram`).
// PORT: a program that a language service asks too (the check order
// `editorfirst`) is `Served`: its checkers are the ones of `ls_program`, on
// this thread. The checkers of a compile are on threads of their own, where
// no language service can ask them.
enum ProgramLike {
    Program(&'static GoProgram),
    Incremental(Box<IncrementalProgram>),
    Served(Rc<NewProgram>),
}

/// The methods of Go `compiler.ProgramLike` that `compileFilesWithHost`
/// calls. The program is current. A nil `file` is all files.
impl ProgramLike {
    fn program(&self) -> &'static GoProgram {
        match self {
            ProgramLike::Program(program) => program,
            ProgramLike::Incremental(program) => program.get_program(),
            ProgramLike::Served(program) => ls_program::program_version(program),
        }
    }

    fn get_config_file_parsing_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Incremental(program) => program.get_config_file_parsing_diagnostics(),
            _ => tsprogram::get_config_file_parsing_diagnostics(),
        }
    }

    fn get_program_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Program(_) => tsprogram::get_program_diagnostics(),
            ProgramLike::Incremental(program) => program.get_program_diagnostics(),
            ProgramLike::Served(program) => ls_program::get_program_diagnostics(program),
        }
    }

    fn get_syntactic_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Program(_) => tsprogram::get_syntactic_diagnostics(Node::NIL),
            ProgramLike::Incremental(program) => program.get_syntactic_diagnostics(Node::NIL),
            ProgramLike::Served(program) => {
                ls_program::get_syntactic_diagnostics(program, &background(), Node::NIL)
            }
        }
    }

    fn get_semantic_diagnostics(&self, file: Node) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Program(_) => tsprogram::get_semantic_diagnostics(file),
            ProgramLike::Incremental(program) => program.get_semantic_diagnostics(file),
            ProgramLike::Served(program) => {
                ls_program::get_semantic_diagnostics(program, &background(), file)
            }
        }
    }

    fn get_global_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Program(_) => tsprogram::get_global_diagnostics(),
            ProgramLike::Incremental(program) => program.get_global_diagnostics(),
            ProgramLike::Served(program) => {
                ls_program::get_global_diagnostics(program, &background())
            }
        }
    }

    fn get_declaration_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Program(_) => tsprogram::get_declaration_diagnostics(Node::NIL),
            ProgramLike::Incremental(program) => program.get_declaration_diagnostics(Node::NIL),
            ProgramLike::Served(program) => {
                ls_program::get_declaration_diagnostics(program, &background(), Node::NIL)
            }
        }
    }

    fn get_suggestion_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            ProgramLike::Program(_) => tsprogram::get_suggestion_diagnostics(Node::NIL),
            ProgramLike::Incremental(program) => program.get_suggestion_diagnostics(Node::NIL),
            ProgramLike::Served(program) => {
                ls_program::get_suggestion_diagnostics(program, &background(), Node::NIL)
            }
        }
    }

    fn emit(&self, options: EmitOptions) -> EmitResult {
        match self {
            ProgramLike::Program(_) => ts_goport::emitter::program_emit::emit(options),
            ProgramLike::Incremental(program) => program.emit(options),
            ProgramLike::Served(program) => ls_program::emit(program, &background(), options),
        }
    }
}

// Go: harnessutil.go:643 compileFilesWithHost
fn compile_files_with_host(
    host: Rc<dyn CompilerHost>,
    config: Rc<ParsedCommandLine>,
    harness_options: &HarnessOptions,
    recorder: &OutputRecorder,
) -> CompilationResult {
    // !!!
    // if (compilerOptions.project || !rootFiles || rootFiles.length === 0) { ... readProject ... }

    let use_case_sensitive_file_names = host.fs().use_case_sensitive_file_names();

    let mut pre_compiler_options = (**config.compiler_options()).clone();
    pre_compiler_options.trace_resolution = Tristate::False;
    // ts#64159 (harnessutil.go:627): the pre-emit command line keeps the
    // project references, base directory and case sensitivity of `config`.
    let mut pre_config = new_parsed_command_line(
        Arc::new(pre_compiler_options),
        config.file_names().to_vec(),
        config.parsed_config.project_references.clone(),
        config.compare_paths_options.clone(),
    );
    pre_config.parsed_config.content_mappers = config.content_mappers().to_vec();
    pre_config.config_file = config.config_file.clone();
    pre_config.errors = config.errors.clone();
    let pre_config = Rc::new(pre_config);
    let served = harness_options.check_order == "editorfirst";
    let pre_program = create_program(host.clone(), pre_config.clone(), served);
    let pre_errors = {
        let _scope = enter_program(Some(pre_program.program()));
        tsprogram::sort_and_deduplicate_diagnostics(get_program_like_diagnostics(
            &pre_program,
            &host,
            &pre_config,
            harness_options,
            true, /*suggestionsFirst*/
        ))
    };

    let post_program = create_program(host.clone(), config.clone(), served);
    let _scope = enter_program(Some(post_program.program()));
    let emit_result = emit_in_order(
        &host,
        &config,
        &post_program,
        &harness_options.check_order,
        recorder,
    );
    let post_errors = tsprogram::sort_and_deduplicate_diagnostics(get_program_like_diagnostics(
        &post_program,
        &host,
        &config,
        harness_options,
        false, /*suggestionsFirst*/
    ));

    let errors = if post_errors.len() != pre_errors.len() {
        let (longer_errors, shorter_errors) = if pre_errors.len() > post_errors.len() {
            (&pre_errors, &post_errors)
        } else {
            (&post_errors, &pre_errors)
        };
        let mut diag = new_ad_hoc_compiler_diagnostic(format!(
            "Pre-emit ({}) and post-emit ({}) diagnostic counts do not match! This can indicate that a semantic _error_ was added by the emit resolver - such an error may not be reflected on the command line or in the editor, but may be captured in a baseline here!",
            pre_errors.len(),
            post_errors.len()
        ));
        diag.add_related_info(Some(new_ad_hoc_compiler_diagnostic(
            "The excess diagnostics are:".to_string(),
        )));
        for d in longer_errors {
            let matched = shorter_errors
                .iter()
                .any(|d2| ts_goport::ast::compare_diagnostics(d, d2) == 0);
            if !matched {
                diag.add_related_info(Some(d.clone()));
            }
        }
        let mut errors = shorter_errors.clone();
        errors.push(diag);
        errors
    } else {
        post_errors
    };

    // ts#64159 (harnessutil.go:695): the result's current directory is the
    // harness option, not the host's.
    let mut result = new_compilation_result(
        harness_options.current_directory.clone(),
        use_case_sensitive_file_names,
        post_program.program(),
        config,
        emit_result,
        errors,
        harness_options,
        recorder.outputs(),
    );
    if let ProgramLike::Served(program) = post_program {
        result.served = Some(program);
    }
    result
}

/// The diagnostics that Go `compileFilesWithHost` collects from one program,
/// in its order. The program is current. `suggestions_first` is the
/// `preProgram` order (ts#64479, harnessutil.go:643): the suggestions are
/// read before declaration emit can add any, so a suggestion that the emit
/// resolver adds shows as a pre/post count mismatch. `postProgram` reads the
/// declaration diagnostics first (:659).
// PORT: Go writes these lines out twice, for `preProgram` and `postProgram`.
// Go reads `program.Options()`; `config` holds the same options.
fn get_program_like_diagnostics(
    program: &ProgramLike,
    host: &Rc<dyn CompilerHost>,
    config: &Rc<ParsedCommandLine>,
    harness_options: &HarnessOptions,
    suggestions_first: bool,
) -> Vec<Diagnostic> {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    diagnostics.extend(program.get_config_file_parsing_diagnostics());
    diagnostics.extend(program.get_program_diagnostics());
    diagnostics.extend(program.get_syntactic_diagnostics());
    diagnostics.extend(get_checker_diagnostics(
        host,
        config,
        program,
        &harness_options.check_order,
    ));
    // The read order matters: declaration emit can add diagnostics.
    for suggestions in [suggestions_first, !suggestions_first] {
        if suggestions {
            if harness_options.capture_suggestions {
                diagnostics.extend(program.get_suggestion_diagnostics());
            }
        } else if config.compiler_options().get_emit_declarations() {
            diagnostics.extend(program.get_declaration_diagnostics());
        }
    }
    diagnostics
}

/// The files of the current program that are checked: Go
/// `!program.Program().SkipTypeChecking(file, false)`.
fn checked_files() -> Vec<Node> {
    let mut files = tsprogram::source_files();
    files.retain(|file| !tsprogram::skip_type_checking(*file, false));
    files
}

// Go: harnessutil.go:740 getCheckerDiagnostics
/// The semantic and global diagnostics of `program`, the current program,
/// querying the checker in the given order.
fn get_checker_diagnostics(
    host: &Rc<dyn CompilerHost>,
    config: &Rc<ParsedCommandLine>,
    program: &ProgramLike,
    order: &str,
) -> Vec<Diagnostic> {
    let mut result = Vec::new();
    match order {
        "reverse" => {
            for file in checked_files().into_iter().rev() {
                result.extend(program.get_semantic_diagnostics(file));
            }
            result.extend(program.get_global_diagnostics());
        }
        "isolated" => {
            for file in checked_files() {
                let file_name = source_file_file_name(file).to_string();
                let isolated = create_program(host.clone(), config.clone(), false);
                let _scope = enter_program(Some(isolated.program()));
                let file = tsprogram::get_source_file(&file_name);
                result.extend(isolated.get_semantic_diagnostics(file));
                result.extend(isolated.get_global_diagnostics());
            }
        }
        _ => {
            query_first(program, order);
            result.extend(program.get_semantic_diagnostics(Node::NIL));
            result.extend(program.get_global_diagnostics());
        }
    }
    tsprogram::sort_and_deduplicate_diagnostics(result)
}

/// The queries of the orders `typesfirst` and `editorfirst`: of every checked
/// file of `program`, the current program, the last file first.
fn query_first(program: &ProgramLike, order: &str) {
    match (order, program) {
        ("" | "default", _) => {}
        ("typesfirst", _) => {
            for file in checked_files().into_iter().rev() {
                tsprogram::with_type_checker_for_file(file, move |c| query_nodes(c, file));
            }
        }
        ("editorfirst", ProgramLike::Served(program)) => {
            make_editor_requests(program, &checked_files());
        }
        _ => panic!("unknown check order {order}"),
    }
}

// Go: harnessutil.go:785 emitInOrder
/// Emits `program`, the current program, querying the checker in the given
/// order: each file emitted separately, in reverse or in a program of its
/// own, or after querying every node of every file in reverse.
fn emit_in_order(
    host: &Rc<dyn CompilerHost>,
    config: &Rc<ParsedCommandLine>,
    program: &ProgramLike,
    order: &str,
    recorder: &OutputRecorder,
) -> EmitResult {
    let emit = |program: &ProgramLike, target_source_files: Option<Vec<Node>>| {
        program.emit(EmitOptions {
            target_source_files,
            write_file: Some(recorder.write_file()),
            ..EmitOptions::default()
        })
    };
    let options = config.compiler_options();
    if !options.out_file.is_empty() || options.no_emit_on_error.is_true() {
        // Emitting files separately would change what a bundle or an emit
        // blocked by errors contains.
        return emit(program, None);
    }
    let results: Vec<EmitResult> = match order {
        "reverse" => tsprogram::source_files()
            .into_iter()
            .rev()
            .map(|file| emit(program, Some(vec![file])))
            .collect(),
        "isolated" => tsprogram::source_files()
            .into_iter()
            .map(|file| {
                let file_name = source_file_file_name(file).to_string();
                let isolated = create_program(host.clone(), config.clone(), false);
                let _scope = enter_program(Some(isolated.program()));
                let file = tsprogram::get_source_file(&file_name);
                emit(&isolated, Some(vec![file]))
            })
            .collect(),
        _ => {
            query_first(program, order);
            return emit(program, None);
        }
    };
    let mut result = EmitResult::default();
    for r in results {
        result.emit_skipped |= r.emit_skipped;
        result.diagnostics.extend(r.diagnostics);
        result.emitted_files.extend(r.emitted_files);
        result.source_maps.extend(r.source_maps);
    }
    result.diagnostics = tsprogram::sort_and_deduplicate_diagnostics(result.diagnostics);
    result
}

// Go: diagnostics/diagnostics.go:164 NewAdHocMessage, used as
// `ast.NewCompilerDiagnostic(diagnostics.NewAdHocMessage(message))`.
// PORT: `ts_goport::diagnostics::Message` has a `u32` code, so the Go code -1 is set
// on the diagnostic (`Diagnostic.code`, which the baselines print). A
// diagnostic holds a `&'static Message`, so the message is leaked. Decision
// (bump A queue #78): this test helper stays out of the shared
// `ts_goport::diagnostics` module.
// PORT: the key is "", not the Go "-1", as the port's ad hoc messages
// (`ast::new_diagnostic_from_text`): a message with code 0 and a key is the
// Go nil message of a serialized diagnostic (`ast::is_nil_message`), and
// `Localize` would look "-1" up in the catalog and panic. With "" the
// baseline prints the text, as Go does.
fn new_ad_hoc_compiler_diagnostic(message: String) -> Diagnostic {
    let text: &'static str = Box::leak(message.into_boxed_str());
    let message: &'static Message = Box::leak(Box::new(Message::new(
        0,
        ts_goport::diagnostics::Category::Error,
        "",
        text,
        false,
        false,
        false,
    )));
    let mut diag = ts_goport::ast::new_compiler_diagnostic(message, Vec::new());
    diag.code = -1;
    diag
}

// Go: harnessutil.go:878 CompilationResult
// PORT: `Program` is the program version, read inside `enter`. `Host` is
// kept as its case sensitivity. `Repeat` is
// `repeat`. `inputsAndOutputs` is not kept: the compiler runner does not
// read it.
pub struct CompilationResult {
    pub diagnostics: Vec<Diagnostic>,
    pub result: EmitResult,
    pub program: &'static GoProgram,
    pub options: CompilerOptions,
    pub harness_options: HarnessOptions,
    pub js: IndexMap<String, TestFile>,
    pub dts: IndexMap<String, TestFile>,
    pub maps: IndexMap<String, TestFile>,
    pub symlinks: BTreeMap<String, String>,
    outputs: Vec<TestFile>,
    inputs: Vec<TestFile>,
    pub trace: String,
    /// Go `currentDirectory` (`CurrentDirectory()`): the harness option
    /// `CurrentDirectory` (ts#64159; N read the host's).
    pub current_directory: String,
    /// Go `Host.FS().CaseSensitivity()`.
    pub use_case_sensitive_file_names: bool,
    /// Go `Program.Program().CommandLine()`.
    pub command_line: Rc<ParsedCommandLine>,
    /// The files of the compilation's file system after emit.
    fs_state: crate::support::vfstest::MapFsState,
    repeat_inputs: Option<Box<CompileInputs>>,
    /// The program, when its checkers are the ones of `ls_program`
    /// (`ProgramLike::Served`).
    pub served: Option<Rc<NewProgram>>,
}

// Go: harnessutil.go:904 newCompilationResult
#[allow(clippy::too_many_arguments)]
fn new_compilation_result(
    current_directory: String,
    use_case_sensitive_file_names: bool,
    program: &'static GoProgram,
    command_line: Rc<ParsedCommandLine>,
    result: EmitResult,
    diagnostics: Vec<Diagnostic>,
    harness_options: &HarnessOptions,
    recorded_outputs: Vec<TestFile>,
) -> CompilationResult {
    let options = program.options.clone();

    let mut c = CompilationResult {
        diagnostics,
        result,
        program,
        options,
        harness_options: harness_options.clone(),
        js: IndexMap::new(),
        dts: IndexMap::new(),
        maps: IndexMap::new(),
        symlinks: BTreeMap::new(),
        outputs: Vec::new(),
        inputs: Vec::new(),
        trace: String::new(),
        current_directory,
        use_case_sensitive_file_names,
        command_line,
        fs_state: global_fs().export_state(),
        repeat_inputs: None,
        served: None,
    };

    // Corsa, unlike Strada, can use multiple threads for emit. As a result, the order of outputs is non-deterministic.
    // To make the order deterministic, we sort the outputs by the order of the inputs.
    let mut js: IndexMap<String, TestFile> = IndexMap::new();
    let mut dts: IndexMap<String, TestFile> = IndexMap::new();
    let mut maps: IndexMap<String, TestFile> = IndexMap::new();
    for document in recorded_outputs {
        if has_js_file_extension(&document.unit_name)
            || has_json_file_extension(&document.unit_name)
        {
            js.insert(document.unit_name.clone(), document);
        } else if is_declaration_file_name(&document.unit_name) {
            dts.insert(document.unit_name.clone(), document);
        } else if file_extension_is(&document.unit_name, ".map") {
            maps.insert(document.unit_name.clone(), document);
        }
    }

    // using the order from the inputs, populate the outputs
    for source_file in tsprogram::source_files() {
        let file_name = source_file_file_name(source_file).to_string();
        let input = TestFile {
            unit_name: file_name.clone(),
            content: source_file_text(source_file).to_string(),
        };
        c.inputs.push(input);
        if !is_declaration_file_name(&file_name) {
            let extname = get_output_extension(&file_name, c.options.jsx);
            let js_output = js.get(&c.get_output_path(&file_name, extname)).cloned();
            let dts_output = dts
                .get(&c.get_output_path(
                    &file_name,
                    &get_declaration_emit_extension_for_path(&file_name),
                ))
                .cloned();
            let map_output = maps
                .get(&c.get_output_path(&file_name, &format!("{extname}.map")))
                .cloned();
            if let Some(output) = js_output {
                c.js.insert(output.unit_name.clone(), output.clone());
                js.shift_remove(&output.unit_name);
                c.outputs.push(output);
            }
            if let Some(output) = dts_output {
                c.dts.insert(output.unit_name.clone(), output.clone());
                dts.shift_remove(&output.unit_name);
                c.outputs.push(output);
            }
            if let Some(output) = map_output {
                c.maps.insert(output.unit_name.clone(), output.clone());
                maps.shift_remove(&output.unit_name);
                c.outputs.push(output);
            }
        }
    }

    // add any unhandled outputs, ordered by unit name
    for (target, rest) in [(&mut c.js, js), (&mut c.dts, dts), (&mut c.maps, maps)] {
        let mut rest: Vec<TestFile> = rest.into_values().collect();
        rest.sort_by(|a, b| compare_go_bytes(&a.unit_name, &b.unit_name));
        for document in rest {
            target.insert(document.unit_name.clone(), document);
        }
    }

    c
}

impl CompilationResult {
    // Go: harnessutil.go:1004 getOutputPath
    // ts#64159: `file_path` is rooted (N resolved it against the host's
    // current directory). The path relative to the common source directory
    // goes under `OutDir`, or under the declaration directory when there is
    // no `OutDir` (N used the current directory then). Across roots there is
    // no relative path (R4), and the file keeps its own directory.
    fn get_output_path(&self, file_path: &str, ext: &str) -> String {
        let mut output_path = file_path.to_string();
        let out_dir = if ext == ".d.ts"
            || ext == ".d.mts"
            || ext == ".d.cts"
            || (ext.ends_with(".ts") && ext.contains(".d."))
        {
            if self.options.declaration_dir.is_empty() {
                &self.options.out_dir
            } else {
                &self.options.declaration_dir
            }
        } else {
            &self.options.out_dir
        };
        if !out_dir.is_empty() {
            let common = self.common_source_directory();
            if !common.is_empty()
                && let Some(relative_path) = relative_path_from_directory(
                    &common,
                    file_path,
                    self.use_case_sensitive_file_names,
                )
            {
                let output_directory = if self.options.out_dir.is_empty() {
                    out_dir
                } else {
                    &self.options.out_dir
                };
                // Go `outputDirectory.ResolveRelativeFile(relativePath)`.
                output_path = if relative_path.is_empty() {
                    output_directory.clone()
                } else {
                    to_rooted_path(&relative_path, output_directory)
                };
            }
        }
        if ext == get_declaration_emit_extension_for_path(&output_path) {
            let declaration_path = self.change_to_declaration_extension(file_path);
            return combine_paths(
                &get_directory_path(&output_path),
                &[&get_base_file_name(&declaration_path)],
            );
        }
        change_extension(&output_path, ext)
    }

    /// Go `outputpaths.ChangeToDeclarationExtension(path, c.Program.Program())`
    /// (tsgo#4712).
    pub fn change_to_declaration_extension(&self, path: &str) -> String {
        let _scope = self.enter_program_only();
        let program =
            tsprogram::go_frontend_program().expect("a harness program has a Go frontend");
        ts_goport::frontend::outputpaths::change_to_declaration_extension(path, &*program)
    }

    /// Go `c.Program.GetSourceFile(fileName).ContentMapper()`, or `None`
    /// when the program has no such file (tsgo#4712).
    pub fn source_file_content_mapper(&self, file_name: &str) -> Option<String> {
        let _scope = self.enter_program_only();
        let file = tsprogram::get_source_file(file_name);
        file.is_some()
            .then(|| ts_goport::ast::source_file_content_mapper(file).to_string())
    }

    /// Go `core.Some(c.Program.GetSourceFiles(), func(file) bool { return
    /// file.ContentMapper() != "" })` (tsgo#4712).
    pub fn has_content_mapped_source_files(&self) -> bool {
        let _scope = self.enter_program_only();
        tsprogram::source_files()
            .into_iter()
            .any(|file| !ts_goport::ast::source_file_content_mapper(file).is_empty())
    }

    /// The files of Go `c.Program.GetSourceFiles()` that a content mapper
    /// made, with that mapper: Go `c.Program.Program().GetContentMapper(file)`
    /// is not nil (tsgo#4712). In program order.
    pub fn content_mapped_source_files(&self) -> Vec<(Node, Rc<Mapper>)> {
        let _scope = self.enter_program_only();
        tsprogram::source_files()
            .into_iter()
            .filter_map(|file| self.get_content_mapper(file).map(|mapper| (file, mapper)))
            .collect()
    }

    // Go: compiler/program.go:598 (*Program).GetContentMapper (tsgo#4712)
    // PORT: in Go only the compiler runner and the content mapper baseline
    // call it, so the port keeps it with them. `p.opts.Config` is the
    // command line that the program was made with.
    fn get_content_mapper(&self, file: Node) -> Option<Rc<Mapper>> {
        let content_mapper = ts_goport::ast::source_file_content_mapper(file);
        if content_mapper.is_empty() {
            return None;
        }
        let mapper = self
            .command_line
            .get_content_mapper_for_file_name(source_file_file_name(file))?;
        (mapper.identity() == content_mapper).then_some(mapper)
    }

    /// Makes the program current on this thread and its file system the
    /// shared one, until the scope drops.
    pub fn enter(&self) -> ProgramScope {
        global_fs().import_state(self.fs_state.clone());
        enter_program(Some(self.program))
    }

    /// Makes the program current without touching the file system.
    fn enter_program_only(&self) -> ProgramScope {
        enter_program(Some(self.program))
    }

    /// Go `Program.CommonSourceDirectory()`.
    pub fn common_source_directory(&self) -> String {
        let _scope = self.enter_program_only();
        tsprogram::common_source_directory().to_string()
    }

    /// Go `Program.GetSourceFile(fileName)` is not nil.
    pub fn has_source_file(&self, file_name: &str) -> bool {
        let _scope = self.enter_program_only();
        tsprogram::get_source_file(file_name).is_some()
    }

    /// Go `Program.GetSourceFile(fileName).FileName()`, or `None`.
    pub fn source_file_name(&self, file_name: &str) -> Option<String> {
        let _scope = self.enter_program_only();
        let file = tsprogram::get_source_file(file_name);
        file.is_some()
            .then(|| source_file_file_name(file).to_string())
    }

    /// Go `Program.GetSourceFile(fileName).Text()`, or `None`.
    pub fn source_file_text(&self, file_name: &str) -> Option<String> {
        let _scope = self.enter_program_only();
        let file = tsprogram::get_source_file(file_name);
        file.is_some().then(|| source_file_text(file).to_string())
    }

    /// Go `Program.GetSourceFile(fileName).OriginalText()`, or `None`
    /// (ts#63936).
    pub fn source_file_original_text(&self, file_name: &str) -> Option<String> {
        let _scope = self.enter_program_only();
        let file = tsprogram::get_source_file(file_name);
        file.is_some()
            .then(|| ts_goport::ast::source_file_original_text(file).to_string())
    }

    /// Go `result.Repeat(testConfig)`.
    pub fn repeat(&self, test_config: &TestConfiguration) -> CompilationResult {
        let inputs = self
            .repeat_inputs
            .as_ref()
            .expect("a CompileFilesEx result can repeat");
        let mut new_harness_options = inputs.harness_options.clone();
        let mut new_compiler_options = inputs.compiler_options.clone();
        set_options_from_test_config(
            test_config,
            &mut new_compiler_options,
            &mut new_harness_options,
            &inputs.current_directory,
            false, /*allowUnknownOptions*/
        );
        compile_files_ex(
            &inputs.input_files,
            &inputs.other_files,
            &new_harness_options,
            &new_compiler_options,
            &inputs.current_directory,
            &inputs.symlinks,
            inputs.tsconfig.as_ref(),
        )
    }

    // Go: harnessutil.go:1038 GetNumberOfJSFiles
    pub fn get_number_of_js_files(&self, include_json: bool) -> usize {
        if include_json {
            return self.js.len();
        }
        self.js
            .values()
            .filter(|file| !file_extension_is(&file.unit_name, EXTENSION_JSON))
            .count()
    }

    // Go: harnessutil.go:1051 Inputs
    pub fn inputs(&self) -> &[TestFile] {
        &self.inputs
    }

    // Go: harnessutil.go:1055 Outputs
    pub fn outputs(&self) -> &[TestFile] {
        &self.outputs
    }
}

// Go: harnessutil.go:1131 testBuildInfoReader
struct TestBuildInfoReader {
    inner: Rc<dyn BuildInfoReader>,
}

impl BuildInfoReader for TestBuildInfoReader {
    // Go: harnessutil.go:1135 ReadBuildInfo
    fn read_build_info(&self, config: &ParsedCommandLine) -> Option<BuildInfo> {
        let mut r = self.inner.read_build_info(config)?;
        r.version = version().to_string();
        Some(r)
    }
}

// Go: harnessutil.go:1148 createProgram
/// `served`: a language service asks the checkers of the program too.
fn create_program(
    host: Rc<dyn CompilerHost>,
    config: Rc<ParsedCommandLine>,
    served: bool,
) -> ProgramLike {
    // Go: testutil.TestProgramIsSingleThreaded() is true unless
    // TS_TEST_PROGRAM_SINGLE_THREADED says otherwise or the race detector runs.
    let single_threaded = if test_program_is_single_threaded() {
        Tristate::True
    } else {
        Tristate::Unknown
    };

    let program_options = ProgramOptions {
        config: config.clone(),
        host: host.clone(),
        single_threaded,
        use_source_of_project_reference: false,
        typings_location: String::new(),
        project_name: String::new(),
        create_module_resolver: None,
        skip_module_resolution: false,
    };
    if served {
        assert!(
            !config.compiler_options().incremental.is_true(),
            "an incremental program has no language service"
        );
        return ProgramLike::Served(ls_program::new_program(program_options, None));
    }
    // PORT: the frontend parses with no current program; the result is a
    // program version (see the module comment).
    let np = {
        let _scope = enter_program(None);
        Rc::new(new_program(program_options))
    };
    let program = tsprogram::new_program_version(&np, None);
    if config.compiler_options().incremental.is_true() {
        let _scope = enter_program(Some(program));
        let reader = TestBuildInfoReader {
            inner: new_build_info_reader(host.clone()),
        };
        let old_program = read_build_info_program(&config, &reader, &*host);
        let incremental_program = new_incremental_program(old_program.as_ref(), None, false);
        return ProgramLike::Incremental(Box::new(incremental_program));
    }
    ProgramLike::Program(program)
}

// Go: testutil.go:40 testProgramIsSingleThreaded
pub fn test_program_is_single_threaded() -> bool {
    // Leave Program in SingleThreaded mode unless explicitly configured or in race mode.
    if let Ok(v) = std::env::var("TS_TEST_PROGRAM_SINGLE_THREADED")
        && !v.is_empty()
    {
        match v.as_str() {
            "1" | "t" | "T" | "TRUE" | "true" | "True" => return true,
            "0" | "f" | "F" | "FALSE" | "false" | "False" => return false,
            _ => {}
        }
    }
    true
}

// Go: harnessutil.go:1178 EnumerateFiles
pub fn enumerate_files(
    folder: &str,
    test_regex: fn(&str) -> bool,
    recursive: bool,
) -> std::io::Result<Vec<String>> {
    let files = list_files_worker(test_regex, recursive, folder)?;
    Ok(files.iter().map(|path| normalize_slashes(path)).collect())
}

// Go: harnessutil.go:1187 listFilesWorker
fn list_files_worker(
    spec: fn(&str) -> bool,
    recursive: bool,
    folder: &str,
) -> std::io::Result<Vec<String>> {
    let folder = get_normalized_absolute_path(
        folder,
        &crate::support::baseline::test_data_path().to_string_lossy(),
    );
    let mut entries: Vec<std::fs::DirEntry> =
        std::fs::read_dir(&folder)?.collect::<Result<_, _>>()?;
    // Go `os.ReadDir` sorts by file name.
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut paths = Vec::new();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = normalize_path(&format!("{folder}/{name}"));
        if !entry.file_type()?.is_dir() {
            if spec(&path) {
                paths.push(path);
            }
        } else if recursive {
            paths.extend(list_files_worker(spec, recursive, &path)?);
        }
    }
    Ok(paths)
}

// Go: harnessutil.go:1213 getFileBasedTestConfigurationDescription
fn get_file_based_test_configuration_description(config: &TestConfiguration) -> String {
    let mut output = String::new();
    // Go sorts the keys by bytes; `BTreeMap` keys are in that order.
    for (i, (key, value)) in config.iter().enumerate() {
        if i > 0 {
            output.push(',');
        }
        output.push_str(&format!("{key}={}", value.to_lowercase()));
    }
    output
}

// Go: harnessutil.go:1225 GetFileBasedTestConfigurations
// PORT: Go walks the settings map in random order; the configurations
// (and their names) do not depend on it. This walks in key order.
pub fn get_file_based_test_configurations(
    settings: &BTreeMap<String, String>,
    vary_by_options: &std::collections::HashSet<String>,
) -> Vec<NamedTestConfiguration> {
    // Each element slice has the option name as the first element, and the values as the rest
    let mut option_entries: Vec<Vec<String>> = Vec::new();
    let mut variation_count = 1usize;
    let mut non_varying_options: TestConfiguration = TestConfiguration::new();
    for (option, value) in settings {
        if vary_by_options.contains(option) {
            let entries = split_option_values(value, option);
            if entries.len() > 1 {
                variation_count *= entries.len();
                if variation_count > 25 {
                    fatal("Provided test options exceeded the maximum number of variations".into());
                }
                let mut entry = vec![option.clone()];
                entry.extend(entries);
                option_entries.push(entry);
            } else if entries.len() == 1 {
                non_varying_options.insert(option.clone(), entries[0].clone());
            }
        } else {
            // Variation is not supported for the option
            non_varying_options.insert(option.clone(), value.clone());
        }
    }

    let mut configurations = Vec::new();
    if !option_entries.is_empty() {
        // Merge varying and non-varying options
        let varying_configurations =
            compute_file_based_test_configuration_variations(variation_count, &option_entries);
        for mut varying_config in varying_configurations {
            let description = get_file_based_test_configuration_description(&varying_config);
            for (key, value) in &non_varying_options {
                varying_config.insert(key.clone(), value.clone());
            }
            configurations.push(NamedTestConfiguration {
                name: description,
                config: varying_config,
            });
        }
    } else if !non_varying_options.is_empty() {
        // Only non-varying options
        configurations.push(NamedTestConfiguration {
            name: String::new(),
            config: non_varying_options,
        });
    }
    configurations
}

// Go: harnessutil.go:1272 splitOptionValues
// Splits a string value into an array of strings, each corresponding to a unique value for the given option.
// Also handles the `*` value, which includes all possible values for the option, and exclusions using `-` or `!`.
// PORT: Go collects the map values in random order; only the set matters.
fn split_option_values(value: &str, option: &str) -> Vec<String> {
    if value.is_empty() {
        return Vec::new();
    }

    let mut star = false;
    let mut includes: Vec<&str> = Vec::new();
    let mut excludes: Vec<&str> = Vec::new();
    for s in value.split(',') {
        let s = s.trim();
        if s.is_empty() {
            continue;
        }
        if s == "*" {
            star = true;
        } else if let Some(rest) = s.strip_prefix('-').or_else(|| s.strip_prefix('!')) {
            excludes.push(rest);
        } else {
            includes.push(s);
        }
    }

    if includes.is_empty() && !star && excludes.is_empty() {
        return Vec::new();
    }

    // Dedupe the variations by their normalized values
    let mut variations: Vec<(CompilerOptionsValue, String)> = Vec::new();
    let mut add = |value: CompilerOptionsValue, include: &str| {
        if !variations.iter().any(|(v, _)| *v == value) {
            variations.push((value, include.to_string()));
        }
    };

    // add (and deduplicate) all included entries
    for include in &includes {
        let value = get_value_of_option_string(option, include);
        add(value, include);
    }

    let all_values = get_all_values_for_option(option);
    if star && !all_values.is_empty() {
        // add all entries
        for include in &all_values {
            let value = get_value_of_option_string(option, include);
            add(value, include);
        }
    }

    // remove all excluded entries
    for exclude in &excludes {
        let Some(value) = try_get_value_of_option_string(option, exclude) else {
            // The excluded value is not recognized (e.g., a removed option like "es3").
            // Just skip it since there's nothing to remove.
            continue;
        };
        variations.retain(|(v, _)| *v != value);
    }

    if variations.is_empty() {
        panic!("Variations in test option '@{option}' resulted in an empty set.");
    }
    variations.into_iter().map(|(_, include)| include).collect()
}

// Go: harnessutil.go:1337 getValueOfOptionString
fn get_value_of_option_string(option: &str, value: &str) -> CompilerOptionsValue {
    match try_get_value_of_option_string(option, value) {
        Some(result) => result,
        None => fatal(format!("Unknown value '{value}' for option '{option}'")),
    }
}

// Go: harnessutil.go:1345 tryGetValueOfOptionString
fn try_get_value_of_option_string(option: &str, value: &str) -> Option<CompilerOptionsValue> {
    let option_decl = get_command_line_option(option).or_else(|| get_harness_option(option))?;
    match option_decl.kind {
        CommandLineOptionKind::ENUM => option_decl
            .enum_map()
            .and_then(|enum_map| enum_map.get(&value.to_lowercase())),
        CommandLineOptionKind::BOOLEAN => match value.to_lowercase().as_str() {
            "true" => Some(CompilerOptionsValue::Bool(true)),
            "false" => Some(CompilerOptionsValue::Bool(false)),
            _ => None,
        },
        _ => Some(CompilerOptionsValue::String(value.to_string())),
    }
}

// Go: harnessutil.go:1372 getCommandLineOption
fn get_command_line_option(option: &str) -> Option<&'static CommandLineOption> {
    compiler_options_declarations()
        .iter()
        .copied()
        .find(|option_decl| option_decl.name.eq_ignore_ascii_case(option))
}

// Go: harnessutil.go:1378 getAllValuesForOption
fn get_all_values_for_option(option: &str) -> Vec<String> {
    let Some(option_decl) = get_command_line_option(option) else {
        return Vec::new();
    };
    match option_decl.kind {
        CommandLineOptionKind::ENUM => option_decl
            .enum_map()
            .map(|enum_map| enum_map.keys().map(str::to_string).collect())
            .unwrap_or_default(),
        CommandLineOptionKind::BOOLEAN => vec!["true".to_string(), "false".to_string()],
        _ => Vec::new(),
    }
}

// Go: harnessutil.go:1392 computeFileBasedTestConfigurationVariations
fn compute_file_based_test_configuration_variations(
    variation_count: usize,
    option_entries: &[Vec<String>],
) -> Vec<TestConfiguration> {
    let mut configurations = Vec::with_capacity(variation_count);
    compute_file_based_test_configuration_variations_worker(
        &mut configurations,
        option_entries,
        0,
        &mut TestConfiguration::new(),
    );
    configurations
}

// Go: harnessutil.go:1398 computeFileBasedTestConfigurationVariationsWorker
fn compute_file_based_test_configuration_variations_worker(
    configurations: &mut Vec<TestConfiguration>,
    option_entries: &[Vec<String>],
    index: usize,
    variation_state: &mut TestConfiguration,
) {
    if index >= option_entries.len() {
        configurations.push(variation_state.clone());
        return;
    }

    let option_key = &option_entries[index][0];
    let entries = &option_entries[index][1..];
    for entry in entries {
        // set or overwrite the variation, then compute the next variation
        variation_state.insert(option_key.clone(), entry.clone());
        compute_file_based_test_configuration_variations_worker(
            configurations,
            option_entries,
            index + 1,
            variation_state,
        );
    }
}

// Go: harnessutil.go:1418 GetConfigNameFromFileName
pub fn get_config_name_from_file_name(filename: &str) -> String {
    let basename_lower = get_base_file_name(filename).to_lowercase();
    if basename_lower == "tsconfig.json" || basename_lower == "jsconfig.json" {
        return basename_lower;
    }
    String::new()
}

/// A configuration that Go `SkipUnsupportedCompilerOptions` does not
/// accept, with the Go message.
pub enum UnsupportedCompilerOptions {
    /// Go `t.Fatalf` of `failOnUnsupportedCompilerOptions` (ts#64122).
    Fail(String),
    /// Go `t.Skipf`.
    Skip(String),
}

// Go: harnessutil.go:1426 SkipUnsupportedCompilerOptions
// PORT: returns the Go `t.Fatalf` or `t.Skipf` message instead of failing
// or skipping.
pub fn skip_unsupported_compiler_options(
    options: &CompilerOptions,
) -> Option<UnsupportedCompilerOptions> {
    if let Some(message) = fail_on_unsupported_compiler_options(options) {
        return Some(UnsupportedCompilerOptions::Fail(message));
    }
    let skip = |message: String| Some(UnsupportedCompilerOptions::Skip(message));
    if matches!(options.module, ModuleKind::UMD | ModuleKind::SYSTEM) {
        return skip(format!("unsupported module kind {}", options.module));
    }
    if matches!(
        options.module_resolution,
        ModuleResolutionKind::NODE10 | ModuleResolutionKind::CLASSIC
    ) {
        return skip(format!(
            "unsupported module resolution kind {}",
            options.module_resolution.0
        ));
    }
    if options.es_module_interop.is_false() {
        return skip("esModuleInterop=false is unsupported".to_string());
    }
    if options.allow_synthetic_default_imports.is_false() {
        return skip("allowSyntheticDefaultImports=false is unsupported".to_string());
    }
    if !options.base_url.is_empty() {
        return skip(format!("unsupported baseUrl {}", options.base_url));
    }
    if options.target == ScriptTarget::ES5 {
        return skip(format!("unsupported target {}", options.target.string()));
    }
    if options.always_strict.is_false() {
        return skip("alwaysStrict=false is unsupported".to_string());
    }
    None
}

// Go: harnessutil.go:1455 failOnUnsupportedCompilerOptions (ts#64122)
fn fail_on_unsupported_compiler_options(options: &CompilerOptions) -> Option<String> {
    if options.module == ModuleKind::AMD {
        return Some(format!("unsupported module kind {}", options.module));
    }
    if !options.out_file.is_empty() {
        return Some(format!("unsupported outFile {}", options.out_file));
    }
    None
}

// ---------------------------------------------------------------------------
// The shared file system and the output recorder
// ---------------------------------------------------------------------------

static GLOBAL_FS: OnceLock<MapFs> = OnceLock::new();

/// The map file system that the OS override shows. The first compilation
/// makes it and installs the override.
pub fn global_fs() -> &'static MapFs {
    GLOBAL_FS
        .get()
        .expect("the compiler runner file system is installed by the first compilation")
}

/// Makes `fs` the files of the shared file system. The first call installs
/// the OS override with `current_directory`. Every compilation of a test
/// process has the same current directory and case sensitivity.
fn install_global_fs(fs: &MapFs, current_directory: &str, use_case_sensitive_file_names: bool) {
    static INSTALLED: OnceLock<(String, bool)> = OnceLock::new();
    let first = INSTALLED.get_or_init(|| {
        let global = MapFs::from_map(
            BTreeMap::<String, MapFile>::new(),
            use_case_sensitive_file_names,
        );
        assert!(GLOBAL_FS.set(global).is_ok(), "GLOBAL_FS set twice");
        install_os_override(OsOverride {
            fs: Arc::new(|| -> Rc<dyn Fs> { global_fs().fs() }),
            current_directory: current_directory.to_string(),
        });
        (current_directory.to_string(), use_case_sensitive_file_names)
    });
    assert!(
        first.0 == current_directory && first.1 == use_case_sensitive_file_names,
        "compiler runner: one test process has one current directory and case sensitivity"
    );
    global_fs().import_state(fs.export_state());
}

// Go: recorderfs.go:11 OutputRecorderFS
// PORT: emit writes through the `WriteFile` callback (see
// `create_compiler_host`). The callback runs on the checker threads, so it
// writes through `osvfs_fs()`, which the override makes a view of
// `GLOBAL_FS`.
#[derive(Clone, Default)]
pub struct OutputRecorder {
    inner: Arc<Mutex<RecordedOutputs>>,
}

#[derive(Default)]
struct RecordedOutputs {
    outputs_map: BTreeMap<String, usize>,
    outputs: Vec<TestFile>,
}

impl OutputRecorder {
    // Go: recorderfs.go:27 WriteFile
    fn write_file(&self) -> WriteFile {
        let inner = self.inner.clone();
        Arc::new(
            move |path: &str, data: &str, _data: &mut WriteFileData| -> Result<(), String> {
                let fs = osvfs_fs();
                fs.write_file(path, data)
                    .map_err(|err| crate::support::iovfs::fs_error_text(&err))?;
                let path = fs.realpath(path);
                let mut recorded = inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let file = TestFile {
                    unit_name: path.clone(),
                    content: data.to_string(),
                };
                if let Some(&index) = recorded.outputs_map.get(&path) {
                    recorded.outputs[index] = file;
                } else {
                    let index = recorded.outputs.len();
                    recorded.outputs_map.insert(path, index);
                    recorded.outputs.push(file);
                }
                Ok(())
            },
        )
    }

    // Go: recorderfs.go:41 Outputs (at 673a5f17d713; ts#64159 makes it recordedOutputs, recorderfs.go:48)
    fn outputs(&self) -> Vec<TestFile> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .outputs
            .clone()
    }
}
