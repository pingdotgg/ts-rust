//! Ports of the tests of internal/compiler/contentmapper_test.go for the
//! `include` globs (ts#65047, ts#65737) and for the module format of a mapped
//! file (ts#65432). The older tests of that file are in `program_tests`.
//!
//! Each `#[test]` runs in a child process of its own (see `childprog`), its
//! subtests in order.

use super::childprog::{in_child, source_file};
use super::program_tests::{
    FakeContentMapperHost, FakeTransform, fake_transform, new_content_mapper_program_with_options,
    new_content_mapper_program_with_output_extensions, transform_result,
};
use super::{Subtests, assert_equal};
use crate::support::vfstest::{MapFile, MapFs, symlink};
use crate::tsoptions::tsoptionstest::VfsParseConfigHost;
use goport_cell::sorted_map::SortedMap;
use std::sync::Arc;
use ts_goport::contentmapper::{self, Mapper, SourceFiles};
use ts_goport::emitter::program_emit::EmitOptions;
use ts_goport::frontend::compiler::{CompilerHost, NewProgram, ProgramOptions, new_compiler_host};
use ts_goport::frontend::outputpaths::{
    ForceEmitPaths, get_output_declaration_file_name_worker, get_output_paths_for,
};
use ts_goport::frontend::parser::SourceFileParseOptions;
use ts_goport::frontend::tsoptions::{
    ParsedCommandLine, get_parsed_command_line_of_config_file, new_parsed_command_line,
};
use ts_goport::frontend::tspath::{ComparePathsOptions, Path};
use ts_goport::frontend::vfs::Fs;
use ts_goport::gostd::{GoError, context, errors};
use ts_goport::prelude::*;
use ts_goport::program::ls_program;
use ts_goport::spanmap;

/// Go `vfstest.FromMap(map[string]string{..}, tspath.CaseSensitive)`.
fn map_fs(files: &[(&str, &str)]) -> MapFs {
    let files = files
        .iter()
        .map(|(name, content)| ((*name).to_string(), MapFile::from(*content)));
    MapFs::from_map(files, true)
}

/// `map_fs` with symlinks (link, target).
fn map_fs_with_links(files: &[(&str, &str)], links: &[(&str, &str)]) -> MapFs {
    let files = files
        .iter()
        .map(|(name, content)| ((*name).to_string(), MapFile::from(*content)));
    let links = links
        .iter()
        .map(|(link, target)| ((*link).to_string(), symlink(target)));
    MapFs::from_map(files.chain(links), true)
}

/// Go `&contentmapper.Mapper{Package: name, Name: name, Extensions: []string{extension}, Include: include}`.
fn mapper(name: &str, extension: &str, include: Option<&[&str]>) -> Mapper {
    Mapper {
        definition: contentmapper::Definition {
            package: name.to_string(),
            extensions: vec![extension.to_string()],
            include: include.map(strings),
            ..Default::default()
        },
        manifest: contentmapper::Manifest {
            name: name.to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// `mapper` with `OutputExtensions: map[string]string{extension: output}`.
fn with_output(mut mapper: Mapper, output: &str) -> Mapper {
    let extension = mapper.definition.extensions[0].clone();
    mapper.definition.output_extensions =
        Some(SortedMap::from_iter([(extension, output.to_string())]));
    mapper
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// Go `fakeContentMapperHost` whose virtual file is TypeScript with `text`,
/// or with the content of the file when `text` is `None`.
fn typescript(text: Option<&'static str>) -> FakeTransform {
    fake_transform(move |_file_name, content| {
        Ok(transform_result(
            text.unwrap_or(content),
            ".ts",
            Arc::new(spanmap::new(&[])),
        ))
    })
}

/// Go `tsoptions.NewParsedCommandLine(options, rootFiles, nil, cwd,
/// tspath.CaseSensitive)` with `config.ParsedConfig.ContentMappers = mappers`.
fn config_with_mappers(
    options: CompilerOptions,
    root_files: &[&str],
    cwd: &str,
    mappers: Vec<Rc<Mapper>>,
) -> Rc<ParsedCommandLine> {
    let mut config = new_parsed_command_line(
        Arc::new(options),
        strings(root_files),
        None,
        ComparePathsOptions {
            use_case_sensitive_file_names: true,
            current_directory: cwd.to_string(),
        },
    );
    config.parsed_config.content_mappers = mappers;
    Rc::new(config)
}

/// Go `compiler.NewProgram(t.Context(), compiler.ProgramOptions{Config:
/// config, Host: compiler.NewCompilerHost(fs, "/", nil, nil,
/// fakeContentMapperHost{transform}), SingleThreaded: core.TSTrue})`.
fn load_program(
    fs: &MapFs,
    config: Rc<ParsedCommandLine>,
    transform: Option<FakeTransform>,
) -> Rc<NewProgram> {
    let cwd = config.compare_paths_options.current_directory.clone();
    let project = transform.map(|transform| -> Rc<dyn contentmapper::Project> {
        Rc::new(FakeContentMapperHost { transform })
    });
    load_program_with_host(
        new_compiler_host(&cwd, fs.fs(), "/", None, None, project),
        config,
    )
}

fn load_program_with_host(
    host: Rc<dyn CompilerHost>,
    config: Rc<ParsedCommandLine>,
) -> Rc<NewProgram> {
    ls_program::new_program(
        ProgramOptions {
            host,
            config,
            use_source_of_project_reference: false,
            single_threaded: Tristate::True,
            typings_location: String::new(),
            project_name: String::new(),
            create_module_resolver: None,
            skip_module_resolution: false,
        },
        None,
    )
}

/// Go `program.GetSemanticDiagnostics(t.Context(), program.GetSourceFile(fileName))`.
fn semantic_diagnostics(program: &NewProgram, file_name: &str) -> Vec<Diagnostic> {
    let file = source_file(program, file_name).root;
    ls_program::get_semantic_diagnostics(program, &context::background(), file)
}

fn codes(diagnostics: &[Diagnostic]) -> Vec<i32> {
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

/// Go `program.Emit(t.Context(), compiler.EmitOptions{})`.
// PORT: the emit of a language service program has no default writer.
fn emit(program: &NewProgram, fs: &MapFs) {
    let fs = fs.clone();
    let options = EmitOptions {
        write_file: Some(Arc::new(move |file_name, text, _data| {
            let written = fs.fs().write_file(file_name, text);
            written.map_err(|error| format!("{error:?}"))
        })),
        ..Default::default()
    };
    let result = ls_program::emit(program, &context::background(), options);
    assert_eq!(codes(&result.diagnostics), []);
}

/// The text of an output file.
fn output(fs: &MapFs, file_name: &str) -> std::result::Result<String, String> {
    match fs.fs().read_file(file_name) {
        (text, true) => Ok(text),
        _ => Err(format!("no output file {file_name}")),
    }
}

/// Go `program.GetResolvedModuleFromModuleSpecifier(file, file.Imports()[index]).ResolvedFileName`.
fn resolved_import(program: &NewProgram, file_name: &str, index: usize) -> (String, bool) {
    let file = source_file(program, file_name);
    let _program = ls_program::enter(program);
    let resolved = program
        .get_resolved_module_from_module_specifier(&*file, file.imports[index])
        .expect("the import is resolved");
    (
        resolved.resolved_file_name.clone(),
        resolved.resolved_using_extra_extensions,
    )
}

const MODULE_KINDS: [(ModuleKind, &str); 3] = [
    (ModuleKind::PRESERVE, "Preserve"),
    (ModuleKind::ES_NEXT, "ESNext"),
    (ModuleKind::COMMON_JS, "CommonJS"),
];

// Go: compiler/contentmapper_test.go:78 TestContentMapperSymlinkedPackage
#[test]
fn test_content_mapper_symlinked_package() {
    const LOGICAL: &str = "node_modules/@scope/lib";
    const REAL: &str = "packages/lib";
    struct Test {
        name: &'static str,
        include: Option<&'static [&'static str]>,
        want_filtered: bool,
        preserve_symlinks: bool,
        no_fallback: bool,
    }
    let test = |name, include, want_filtered, preserve_symlinks, no_fallback| Test {
        name,
        include,
        want_filtered,
        preserve_symlinks,
        no_fallback,
    };
    let tests: [Test; 9] = [
        test("logical include", Some(&[LOGICAL]), false, false, false),
        test("unchanged association", None, false, false, false),
        test("realpath mapper", Some(&[REAL]), true, false, false),
        test("sole realpath mapper", Some(&[REAL]), true, false, true),
        test(
            "logical then real include",
            Some(&[LOGICAL, REAL]),
            true,
            false,
            false,
        ),
        test(
            "real then logical include",
            Some(&[REAL, LOGICAL]),
            true,
            false,
            false,
        ),
        test(
            "preserved logical include",
            Some(&[LOGICAL]),
            true,
            true,
            false,
        ),
        test(
            "sole preserved logical include",
            Some(&[LOGICAL]),
            true,
            true,
            true,
        ),
        test("preserved real include", Some(&[REAL]), false, true, false),
    ];
    in_child(
        module_path!(),
        "test_content_mapper_symlinked_package",
        move || {
            let mut t = Subtests::new("TestContentMapperSymlinkedPackage");
            for test in &tests {
                t.run(test.name, || {
                // A root and both package and relative imports must share the same loaded path.
                let directory = if test.preserve_symlinks { LOGICAL } else { REAL };
                let data_path = format!("/project/{directory}/data.vue");
                let main = format!(
                    r#"import {{ value }} from "@scope/lib/data.vue"; import {{ value as direct }} from "./{directory}/data.vue"; export {{ value, direct }};"#
                );
                let fs = map_fs_with_links(
                    &[
                        ("/project/main.ts", &main),
                        (
                            "/project/packages/lib/package.json",
                            r#"{"name": "@scope/lib", "version": "1.0.0"}"#,
                        ),
                        ("/project/packages/lib/data.vue", "<template />"),
                    ],
                    &[("/project/node_modules/@scope/lib", "/project/packages/lib")],
                );
                let options = CompilerOptions {
                    no_lib: Tristate::True,
                    module: ModuleKind::PRESERVE,
                    module_resolution: ModuleResolutionKind::BUNDLER,
                    preserve_symlinks: bool_to_tristate(test.preserve_symlinks),
                    ..Default::default()
                };
                let fallback = Rc::new(mapper("fallback", ".vue", None));
                let mut mappers = Vec::new();
                if !test.no_fallback {
                    mappers.push(fallback.clone());
                }
                let mut expected_mapper = fallback;
                if test.include.is_some() {
                    let filtered = Rc::new(mapper("filtered", ".vue", test.include));
                    mappers.push(filtered.clone());
                    if test.want_filtered {
                        expected_mapper = filtered;
                    }
                }
                let root_files = ["/project/main.ts", data_path.as_str()];
                let config = config_with_mappers(options, &root_files, "/project", mappers);
                let program = load_program(
                    &fs,
                    config,
                    Some(typescript(Some("export const value = 1;"))),
                );
                assert_equal(program.source_files().len(), 2, "source files")?;
                assert_equal(program.duplicate_source_files().len(), 0, "duplicate files")?;
                let file = source_file(&program, &data_path);
                assert_equal(file.text(), "export const value = 1;", "text")?;
                let used = program.get_content_mapper(&file).expect("a content mapper");
                assert!(Rc::ptr_eq(&used, &expected_mapper), "{used:?}");
                assert_equal(
                    program.content_mapper_extension_for_file_name(file.file_name()),
                    ".vue".to_string(),
                    "extension",
                )?;
                let diagnostics = semantic_diagnostics(&program, "/project/main.ts");
                assert_equal(codes(&diagnostics), vec![], "diagnostics")
            });
            }
            t.finish();
        },
    );
}

// Go: compiler/contentmapper_test.go:150 TestContentMapperSymlinkedPackageDeclarationFallback
#[test]
fn test_content_mapper_symlinked_package_declaration_fallback() {
    let name = "test_content_mapper_symlinked_package_declaration_fallback";
    in_child(module_path!(), name, || {
        // The include matches only the symlink path, but the package import loads the realpath,
        // so resolution must fall back to the declaration file.
        let fs = map_fs_with_links(
            &[
                (
                    "/project/main.ts",
                    r#"import { value } from "@scope/lib/data.vue"; export const n: number = value;"#,
                ),
                (
                    "/project/packages/lib/package.json",
                    r#"{"name": "@scope/lib", "version": "1.0.0"}"#,
                ),
                ("/project/packages/lib/data.vue", "<template />"),
                (
                    "/project/packages/lib/data.d.vue.ts",
                    "export declare const value: number;",
                ),
            ],
            &[("/project/node_modules/@scope/lib", "/project/packages/lib")],
        );
        let options = CompilerOptions {
            no_lib: Tristate::True,
            module: ModuleKind::PRESERVE,
            module_resolution: ModuleResolutionKind::BUNDLER,
            allow_arbitrary_extensions: Tristate::True,
            ..Default::default()
        };
        let filtered = mapper("filtered", ".vue", Some(&["node_modules/@scope/lib"]));
        let config = config_with_mappers(
            options,
            &["/project/main.ts"],
            "/project",
            vec![Rc::new(filtered)],
        );
        let unexpected = fake_transform(|file_name, _content| {
            Err(errors::new(&format!("unexpected transform of {file_name}")))
        });
        let program = load_program(&fs, config, Some(unexpected));
        source_file(&program, "/project/packages/lib/data.d.vue.ts");
        let mapped = program.get_source_file("/project/packages/lib/data.vue");
        assert!(mapped.is_none());
        let program_diagnostics = ls_program::get_program_diagnostics(&program);
        assert_eq!(codes(&program_diagnostics), []);
        let diagnostics = semantic_diagnostics(&program, "/project/main.ts");
        assert_eq!(codes(&diagnostics), []);
    });
}

// Go: compiler/contentmapper_test.go:182 TestContentMapperRelativeSymlinkedDirectory
#[test]
fn test_content_mapper_relative_symlinked_directory() {
    let name = "test_content_mapper_relative_symlinked_directory";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperRelativeSymlinkedDirectory");
        // Root discovery and the relative import must both retain src/linked rather than its realpath.
        for (name, include) in [
            ("filtered", r#", "include": ["src"]"#),
            ("extension only", ""),
        ] {
            t.run(name, || {
                let config = format!(
                    r#"{{
                    "compilerOptions": {{"noLib": true, "module": "preserve", "moduleResolution": "bundler"}},
                    "include": ["src"],
                    "contentMappers": [{{"package": "mapper", "extensions": [".vue"]{include}}}]
                }}"#
                );
                let fs = map_fs_with_links(
                    &[
                        ("/project/tsconfig.json", &config),
                        (
                            "/project/node_modules/mapper/package.json",
                            r#"{"name": "mapper", "typescript": {"contentMapper": {"exec": ["run"]}}}"#,
                        ),
                        (
                            "/project/src/main.ts",
                            r#"import { value } from "./linked/data.vue"; export { value };"#,
                        ),
                        ("/project/shared/data.vue", "<template />"),
                    ],
                    &[("/project/src/linked", "/project/shared")],
                );
                let (config, errors) = get_parsed_command_line_of_config_file(
                    "/project/tsconfig.json",
                    Some(&CompilerOptions {
                        run_external_code: Tristate::True,
                        ..Default::default()
                    }),
                    None,
                    &VfsParseConfigHost {
                        vfs: fs.fs(),
                        current_directory: "/project".to_string(),
                    },
                    None,
                );
                assert_equal(codes(&errors), vec![], "errors")?;
                let config = Rc::new(config.expect("a parsed config"));
                assert_equal(codes(&config.errors), vec![], "config errors")?;
                let linked = "/project/src/linked/data.vue";
                let file_names = config.file_names();
                assert!(file_names.iter().any(|name| name == linked), "{file_names:?}");
                let program = load_program(
                    &fs,
                    config.clone(),
                    Some(typescript(Some("export const value = 1;"))),
                );
                assert_equal(program.source_files().len(), 2, "source files")?;
                assert_equal(program.duplicate_source_files().len(), 0, "duplicate files")?;
                let real = program.get_source_file("/project/shared/data.vue");
                assert!(real.is_none());
                let file = source_file(&program, linked);
                assert_equal(file.text(), "export const value = 1;", "text")?;
                let used = program.get_content_mapper(&file).expect("a content mapper");
                assert!(Rc::ptr_eq(&used, &config.content_mappers()[0]), "{used:?}");
                let diagnostics = semantic_diagnostics(&program, "/project/src/main.ts");
                assert_equal(codes(&diagnostics), vec![], "diagnostics")
            });
        }
        t.finish();
    });
}

// Go: compiler/contentmapper_test.go:229 TestContentMapperDynamicRewriteValidation
#[test]
fn test_content_mapper_dynamic_rewrite_validation() {
    const TOML: Option<&[&str]> = Some(&["**/*.toml"]);
    // (name, include, output, disabled, rewrite, want errors)
    type Test = (
        &'static str,
        Option<&'static [&'static str]>,
        &'static str,
        bool,
        bool,
        usize,
    );
    const TESTS: [Test; 7] = [
        ("filtered", TOML, ".js", false, true, 2),
        ("empty include", Some(&[]), ".js", false, true, 2),
        ("disabled", TOML, ".js", true, true, 0),
        ("identity", TOML, ".toml", false, true, 0),
        ("unmapped", TOML, "", false, true, 0),
        ("unfiltered", None, ".js", false, true, 0),
        ("rewriting off", TOML, ".js", false, false, 0),
    ];
    let name = "test_content_mapper_dynamic_rewrite_validation";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperDynamicRewriteValidation");
        for (name, include, output, disabled, rewrite, want_errors) in TESTS {
            t.run(name, || {
                let fs = map_fs(&[
                    (
                        "/project/main.ts",
                        "declare const path: string; export const load = import(path);",
                    ),
                    (
                        "/project/require.js",
                        "/** @param {string} path */ export function load(path) { return require(path); }",
                    ),
                    (
                        "/project/globals.d.ts",
                        "interface Promise<T> {} declare const Promise: any; declare function require(path: string): unknown;",
                    ),
                ]);
                let options = CompilerOptions {
                    no_lib: Tristate::True,
                    allow_js: Tristate::True,
                    check_js: Tristate::True,
                    module: ModuleKind::PRESERVE,
                    target: ScriptTarget::ES_NEXT,
                    out_dir: "/dist".to_string(),
                    rewrite_relative_import_extensions: bool_to_tristate(rewrite),
                    disable_dynamic_import_extension_rewriting: bool_to_tristate(disabled),
                    ..Default::default()
                };
                let mut mapper = mapper("mapper", ".toml", include);
                if !output.is_empty() {
                    mapper = with_output(mapper, output);
                }
                let root_files =
                    ["/project/main.ts", "/project/require.js", "/project/globals.d.ts"];
                let config =
                    config_with_mappers(options, &root_files, "/project", vec![Rc::new(mapper)]);
                let program = load_program(&fs, config, None);
                let mut diagnostics = semantic_diagnostics(&program, "/project/main.ts");
                diagnostics.extend(semantic_diagnostics(&program, "/project/require.js"));
                let expected = diag::Non_literal_import_paths_cannot_be_rewritten_when_a_content_mapper_uses_both_include_and_an_outputExtensions_mapping_Set_disableDynamicImportExtensionRewriting_to_disable_rewriting_of_non_literal_import_paths.code() as i32;
                assert_equal(codes(&diagnostics), vec![expected; want_errors], "diagnostics")
            });
        }
        t.finish();
    });
}

// Go: compiler/contentmapper_test.go:285 TestContentMapperRuntimeRewrites
#[test]
fn test_content_mapper_runtime_rewrites() {
    in_child(
        module_path!(),
        "test_content_mapper_runtime_rewrites",
        || {
            let mut t = Subtests::new("TestContentMapperRuntimeRewrites");
            for (module, module_name) in MODULE_KINDS {
                for fallback in [false, true] {
                    let suffix = if fallback { "fallback" } else { "filtered" };
                    t.run(&format!("{module_name}/{suffix}"), || {
                        let fs = map_fs(&[
                            (
                                "/project/main.ts",
                                r#"
                            export { value } from "./claimed.toml";
                            export { other } from "./unclaimed.toml";
                            export const load = (path: string) => import(path);
                            export const loadClaimed = () => import("./claimed.toml");
                        "#,
                            ),
                            ("/project/claimed.toml", "export const value = 1;"),
                            ("/project/unclaimed.toml", "export const other = 2;"),
                            (
                                "/project/unclaimed.d.toml.ts",
                                "export declare const other: 2;",
                            ),
                        ]);
                        let options = CompilerOptions {
                            no_lib: Tristate::True,
                            declaration: Tristate::True,
                            rewrite_relative_import_extensions: Tristate::True,
                            module,
                            module_resolution: ModuleResolutionKind::BUNDLER,
                            out_dir: "/dist".to_string(),
                            allow_arbitrary_extensions: Tristate::True,
                            ..Default::default()
                        };
                        let filtered = mapper("filtered", ".toml", Some(&["claimed.toml"]));
                        let mut mappers = vec![Rc::new(with_output(filtered, ".js"))];
                        if fallback {
                            let fallback = mapper("fallback", ".toml", None);
                            mappers.push(Rc::new(with_output(fallback, ".js")));
                        }
                        let config = config_with_mappers(
                            options,
                            &["/project/main.ts"],
                            "/project",
                            mappers,
                        );
                        let program = load_program(&fs, config, Some(typescript(None)));
                        emit(&program, &fs);
                        let js = output(&fs, "/dist/main.js")?;
                        assert!(js.contains(r#""./claimed.js""#), "{js}");
                        let unclaimed = if fallback {
                            r#""./unclaimed.js""#
                        } else {
                            r#""./unclaimed.toml""#
                        };
                        assert!(js.contains(unclaimed), "{js}");
                        assert!(js.contains("__rewriteRelativeImportExtension(path"), "{js}");
                        assert_equal(js.contains(r#"".toml""#), fallback, &js)?;
                        let dts = output(&fs, "/dist/main.d.ts")?;
                        assert!(dts.contains(r#""./claimed.js""#), "{dts}");
                        output(&fs, "/dist/claimed.d.ts")?;
                        Ok(())
                    });
                }
            }
            t.finish();
        },
    );
}

// Go: compiler/contentmapper_test.go:343 TestContentMapperOverlappingExtensionDeclarationRoundTrip
#[test]
fn test_content_mapper_overlapping_extension_declaration_round_trip() {
    let name = "test_content_mapper_overlapping_extension_declaration_round_trip";
    in_child(module_path!(), name, || {
        let fs = map_fs(&[
            (
                "/project/special/widget.part.toml",
                "export const special = 1;",
            ),
            ("/project/other/widget.part.toml", "export const other = 2;"),
        ]);
        let mappers = vec![
            Rc::new(mapper("compound", ".part.toml", Some(&["special"]))),
            Rc::new(mapper("fallback", ".toml", None)),
        ];
        let options = CompilerOptions {
            no_lib: Tristate::True,
            declaration: Tristate::True,
            emit_declaration_only: Tristate::True,
            module: ModuleKind::PRESERVE,
            module_resolution: ModuleResolutionKind::BUNDLER,
            root_dir: "/project".to_string(),
            out_dir: "/dist".to_string(),
            ..Default::default()
        };
        let root_files = [
            "/project/special/widget.part.toml",
            "/project/other/widget.part.toml",
        ];
        let config = config_with_mappers(options, &root_files, "/project", mappers.clone());
        let program = load_program(&fs, config, Some(typescript(None)));
        emit(&program, &fs);
        let outputs = [
            "/dist/special/widget.d.part.toml.ts",
            "/dist/other/widget.part.d.toml.ts",
        ];
        for file_name in outputs {
            output(&fs, file_name).unwrap();
        }

        let main = r#"
        import { special } from "./special/widget.part.toml";
        import { other } from "./other/widget.part.toml";
        export const values = { special, other };
    "#;
        assert!(fs.fs().write_file("/dist/main.ts", main).is_ok());
        let consumer_options = CompilerOptions {
            no_lib: Tristate::True,
            allow_arbitrary_extensions: Tristate::True,
            module: ModuleKind::PRESERVE,
            module_resolution: ModuleResolutionKind::BUNDLER,
            ..Default::default()
        };
        let consumer_config =
            config_with_mappers(consumer_options, &["/dist/main.ts"], "/dist", mappers);
        let consumer = load_program(&fs, consumer_config, Some(typescript(None)));
        for (index, path) in outputs.into_iter().enumerate() {
            assert_eq!(resolved_import(&consumer, "/dist/main.ts", index).0, path);
        }
        let diagnostics = semantic_diagnostics(&consumer, "/dist/main.ts");
        assert_eq!(codes(&diagnostics), []);
    });
}

// Go: compiler/contentmapper_test.go:391 TestContentMapperExcludedResolution
#[test]
fn test_content_mapper_excluded_resolution() {
    type Names = Option<&'static [&'static str]>;
    // (name, target, include, root dirs, suffixes, mapped)
    const TESTS: [(&str, &str, Names, Names, Names, bool); 4] = [
        (
            "excluded file allows declaration fallback",
            "/project/src/blob.d.vue.ts",
            Some(&["elsewhere"]),
            None,
            None,
            false,
        ),
        (
            "empty include",
            "/project/src/blob.d.vue.ts",
            Some(&[]),
            None,
            None,
            false,
        ),
        (
            "excluded suffix allows included file",
            "/project/src/blob.vue",
            Some(&["**/blob.vue"]),
            None,
            Some(&[".native", ""]),
            true,
        ),
        (
            "excluded root allows included root",
            "/project/generated/blob.vue",
            Some(&["generated"]),
            Some(&["/project/src", "/project/generated"]),
            None,
            true,
        ),
    ];
    in_child(
        module_path!(),
        "test_content_mapper_excluded_resolution",
        || {
            let mut t = Subtests::new("TestContentMapperExcludedResolution");
            for (name, target, include, root_dirs, suffixes, mapped) in TESTS {
                t.run(name, || {
                    let mut files = vec![
                        ("/project/src/main.ts", r#"import "./blob.vue";"#),
                        ("/project/src/blob.vue", "<template />"),
                        ("/project/src/blob.native.vue", "<template />"),
                        ("/project/generated/blob.vue", "<template />"),
                    ];
                    if root_dirs.is_none() {
                        files.push(("/project/src/blob.d.vue.ts", "export {};"));
                    }
                    let fs = map_fs(&files);
                    let options = CompilerOptions {
                        no_lib: Tristate::True,
                        module: ModuleKind::PRESERVE,
                        module_resolution: ModuleResolutionKind::BUNDLER,
                        root_dirs: root_dirs.map(strings),
                        module_suffixes: suffixes.map(strings),
                        out_dir: "/dist".to_string(),
                        allow_arbitrary_extensions: Tristate::True,
                        ..Default::default()
                    };
                    let config = config_with_mappers(
                        options,
                        &["/project/src/main.ts"],
                        "/project",
                        vec![Rc::new(mapper("mapper", ".vue", include))],
                    );
                    let transform = fake_transform(move |file_name, _content| {
                        assert!(mapped);
                        assert_eq!(file_name, target);
                        Ok(transform_result(
                            "export {};",
                            ".ts",
                            Arc::new(spanmap::new(&[])),
                        ))
                    });
                    let program = load_program(&fs, config, Some(transform));
                    let resolved = resolved_import(&program, "/project/src/main.ts", 0);
                    assert_equal(resolved, (target.to_string(), mapped), "resolved module")?;
                    let main = source_file(&program, "/project/src/main.ts").root;
                    let diagnostics = ls_program::get_include_processor_diagnostics(&program, main);
                    assert_equal(codes(&diagnostics), vec![], "include diagnostics")?;
                    source_file(&program, target);
                    let ctx = context::background();
                    let diagnostics =
                        ls_program::get_syntactic_diagnostics(&program, &ctx, Node::NIL);
                    assert_equal(codes(&diagnostics), vec![], "syntactic diagnostics")?;
                    emit(&program, &fs);
                    assert!(!fs.fs().file_exists("/dist/blob.js"));
                    Ok(())
                });
            }
            t.finish();
        },
    );
}

// Go: compiler/contentmapper_test.go:452 TestContentMapperLiteralRewriteValidation
#[test]
fn test_content_mapper_literal_rewrite_validation() {
    struct Test {
        name: &'static str,
        target: &'static str,
        output: &'static str,
        include: &'static [&'static str],
        root_dirs: bool,
        module_suffixes: bool,
        conflict: bool,
        rewrite: bool,
    }
    let tests =
        |name, target, output, include, dirs_suffixes: (bool, bool), result: (bool, bool)| Test {
            name,
            target,
            output,
            include,
            root_dirs: dirs_suffixes.0,
            module_suffixes: dirs_suffixes.1,
            conflict: result.0,
            rewrite: result.1,
        };
    let generated = "/project/generated/blob.toml";
    let native = "/project/src/blob.native.toml";
    let (dirs, suffixes) = ((true, false), (false, true));
    let (conflict, matching, identity) = ((true, false), (false, true), (false, false));
    let tests: [Test; 7] = [
        tests(
            "rootDirs/conflict",
            generated,
            ".js",
            &["generated"],
            dirs,
            conflict,
        ),
        tests(
            "both/conflict",
            "/project/generated/blob.native.toml",
            ".js",
            &["generated"],
            (true, true),
            conflict,
        ),
        tests(
            "rootDirs/matching",
            generated,
            ".js",
            &["src", "generated"],
            dirs,
            matching,
        ),
        tests(
            "rootDirs/identity",
            generated,
            ".toml",
            &["generated"],
            dirs,
            identity,
        ),
        tests(
            "moduleSuffixes/conflict",
            native,
            ".js",
            &["**/*.native.toml"],
            suffixes,
            conflict,
        ),
        tests(
            "moduleSuffixes/matching",
            native,
            ".js",
            &["**/*.toml"],
            suffixes,
            matching,
        ),
        tests(
            "moduleSuffixes/identity",
            native,
            ".toml",
            &["**/*.native.toml"],
            suffixes,
            identity,
        ),
    ];
    let name = "test_content_mapper_literal_rewrite_validation";
    in_child(module_path!(), name, move || {
        let mut t = Subtests::new("TestContentMapperLiteralRewriteValidation");
        for test in &tests {
            for (module, module_name) in MODULE_KINDS {
                for declaration in [false, true] {
                    let suffix = if declaration { "/declaration" } else { "" };
                    t.run(&format!("{}/{module_name}{suffix}", test.name), || {
                        literal_rewrite_validation(test, module, declaration)
                    });
                }
            }
        }
        t.finish();
    });

    fn literal_rewrite_validation(
        test: &Test,
        module: ModuleKind,
        declaration: bool,
    ) -> std::result::Result<(), String> {
        let fs = map_fs(&[
            (
                "/project/src/main.ts",
                r#"
                import { make } from "./blob.toml";
                import type { TypeOnly } from "./blob.toml";
                export { value } from "./blob.toml";
                export type { TypeOnly as ExportedType } from "./blob.toml";
                export const box = make();
                export type BoxType = import("./blob.toml").Box;
                export type DirectType = TypeOnly;
            "#,
            ),
            (
                test.target,
                "export const value = 1; export class Box {} export interface TypeOnly {} export function make() { return new Box(); }",
            ),
        ]);
        let root_dirs = ["/project/src", "/project/generated"];
        let options = CompilerOptions {
            no_lib: Tristate::True,
            declaration: bool_to_tristate(declaration),
            rewrite_relative_import_extensions: Tristate::True,
            module,
            module_resolution: ModuleResolutionKind::BUNDLER,
            out_dir: "/dist".to_string(),
            root_dir: "/project".to_string(),
            root_dirs: test.root_dirs.then(|| strings(&root_dirs)),
            module_suffixes: test.module_suffixes.then(|| strings(&[".native", ""])),
            ..Default::default()
        };
        let mapper = with_output(mapper("mapper", ".toml", Some(test.include)), test.output);
        let config = config_with_mappers(
            options,
            &["/project/src/main.ts"],
            "/project",
            vec![Rc::new(mapper)],
        );
        let program = load_program(&fs, config, Some(typescript(None)));
        let diagnostics = semantic_diagnostics(&program, "/project/src/main.ts");
        let message = match (test.root_dirs, test.module_suffixes) {
            (true, true) => {
                diag::This_relative_import_path_is_unsafe_to_rewrite_because_it_appears_not_to_match_the_content_mapper_s_include_but_does_after_resolution_with_rootDirs_and_moduleSuffixes
            }
            (true, false) => {
                diag::This_relative_import_path_is_unsafe_to_rewrite_because_it_appears_not_to_match_the_content_mapper_s_include_but_does_after_resolution_with_rootDirs
            }
            _ => {
                diag::This_relative_import_path_is_unsafe_to_rewrite_because_it_appears_not_to_match_the_content_mapper_s_include_but_does_after_resolution_with_moduleSuffixes
            }
        };
        let count = if test.conflict {
            4 + usize::from(declaration)
        } else {
            0
        };
        assert_equal(
            codes(&diagnostics),
            vec![message.code() as i32; count],
            "diagnostics",
        )?;
        for diagnostic in &diagnostics {
            assert_equal(diagnostic.message_args.len(), 0, "message arguments")?;
        }
        emit(&program, &fs);
        let specifier = if test.rewrite {
            r#""./blob.js""#
        } else {
            r#""./blob.toml""#
        };
        let mut outputs = vec!["/dist/src/main.js"];
        if declaration {
            outputs.push("/dist/src/main.d.ts");
        }
        for file_name in outputs {
            let text = output(&fs, file_name)?;
            assert!(text.contains(specifier), "{file_name}: {text}");
        }
        Ok(())
    }
}

// Go: compiler/contentmapper_test.go:571 TestContentMapperVirtualExtensionDeterminesModuleFormat
#[test]
fn test_content_mapper_virtual_extension_determines_module_format() {
    let name = "test_content_mapper_virtual_extension_determines_module_format";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperVirtualExtensionDeterminesModuleFormat");
        // (virtual extension, text, module, expected format, expected diagnostic)
        let tests = [
            (
                ".cts",
                r#"import type { Foo } from "./dep"; declare const styles: { foo: string }; export = styles;"#,
                ModuleKind::ES_NEXT,
                ModuleKind::COMMON_JS,
                diag::Export_assignment_cannot_be_used_when_targeting_ECMAScript_modules_Consider_using_export_default_or_another_module_format_instead,
            ),
            (
                ".mts",
                r#"import type { Foo } from "./dep"; export const value = 1;"#,
                ModuleKind::COMMON_JS,
                ModuleKind::ES_NEXT,
                diag::A_top_level_export_modifier_cannot_be_used_on_value_declarations_in_a_CommonJS_module_when_verbatimModuleSyntax_is_enabled,
            ),
        ];
        for (virtual_extension, text, module, expected_format, expected_diagnostic) in tests {
            t.run(&virtual_extension[1..], || {
                let physical_file_name = format!("/src/physical{virtual_extension}");
                let program = new_content_mapper_program_with_output_extensions(
                    fake_transform(move |_file_name, content| {
                        let mappings = Arc::new(spanmap::new(&[]));
                        Ok(transform_result(content, virtual_extension, mappings))
                    }),
                    &[
                        ("/src/Component.vue", text),
                        (&physical_file_name, text),
                        ("/src/dep.ts", "export type Foo = {};"),
                    ],
                    &["/src/Component.vue", &physical_file_name],
                    CompilerOptions {
                        skip_lib_check: Tristate::True,
                        module,
                        module_resolution: ModuleResolutionKind::NODE10,
                        resolve_package_json_exports: Tristate::True,
                        verbatim_module_syntax: Tristate::True,
                        ..Default::default()
                    },
                    &[(".vue", virtual_extension)],
                );

                let mapped_file = source_file(&program, "/src/Component.vue");
                assert_equal(
                    mapped_file.virtual_file_name(),
                    &*format!("/src/Component.vue{virtual_extension}"),
                    "virtual file name",
                )?;
                {
                    let _program = ls_program::enter(&program);
                    let file = &*mapped_file;
                    let imports = file.imports;
                    assert_equal(imports.len(), 1, "imports")?;
                    let formats = [
                        program.get_implied_node_format_for_emit(file),
                        program.get_emit_module_format_of_file(file),
                        program.get_default_resolution_mode_for_file(file),
                        program.get_mode_for_usage_location(file, imports[0]),
                        program.get_emit_syntax_for_usage_location(file, imports[0]),
                    ];
                    assert_equal(formats, [expected_format; 5], "module formats")?;
                }

                for file_name in ["/src/Component.vue", &physical_file_name] {
                    let codes = codes(&semantic_diagnostics(&program, file_name));
                    assert!(
                        !codes.contains(&(expected_diagnostic.code() as i32)),
                        "{file_name} has the format diagnostic: {codes:?}"
                    );
                }
                Ok(())
            });
        }
        t.finish();
    });
}

/// The code of the diagnostic for a virtual extension with another module
/// format than the declaration output.
fn module_format_mismatch() -> i32 {
    diag::The_content_mapper_0_returned_virtual_extension_1_whose_module_format_does_not_match_declaration_output_2.code() as i32
}

/// Go `fakeContentMapperHost` that returns `text` with `virtual_extension`.
fn constant(text: &'static str, virtual_extension: &'static str) -> FakeTransform {
    fake_transform(move |_file_name, _content| {
        let mappings = Arc::new(spanmap::new(&[]));
        Ok(transform_result(text, virtual_extension, mappings))
    })
}

/// Go `program.GetSyntacticDiagnostics(t.Context(), file)`, the codes.
fn syntactic_codes(program: &NewProgram, file: &SourceFile) -> Vec<i32> {
    let ctx = context::background();
    codes(&ls_program::get_syntactic_diagnostics(
        program, &ctx, file.root,
    ))
}

// Go: compiler/contentmapper_test.go:654 TestContentMapperDeclarationModuleFormat
#[test]
fn test_content_mapper_declaration_module_format() {
    // (output extension, declaration name, different package scope)
    const TESTS: [(&str, &str, bool); 10] = [
        (".cjs", "Component.d.cts", false),
        (".cts", "Component.d.cts", false),
        (".mjs", "Component.d.mts", false),
        (".mts", "Component.d.mts", false),
        (".custom.mjs", "Component.custom.d.mts", false),
        (".custom.cts", "Component.custom.d.cts", false),
        (".js", "Component.d.ts", false),
        ("", "Component.d.vue.ts", false),
        (".js", "Component.d.ts", true),
        ("", "Component.d.vue.ts", true),
    ];
    const VIRTUAL_EXTENSIONS: [&str; 8] =
        [".cts", ".cjs", ".mts", ".mjs", ".ts", ".tsx", ".js", ".jsx"];
    let name = "test_content_mapper_declaration_module_format";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperDeclarationModuleFormat");
        for (output_extension, declaration_name, different_package_scope) in TESTS {
            for (package_type, other_type) in [("module", "commonjs"), ("commonjs", "module")] {
                for virtual_extension in VIRTUAL_EXTENSIONS {
                    let output_package_type = if different_package_scope {
                        other_type
                    } else {
                        package_type
                    };
                    let name = format!(
                        "{output_extension}/{package_type}/{virtual_extension}/{output_package_type}"
                    );
                    t.run(&name, || {
                        const TEXT: &str = "export const value = 1;";
                        let output_extensions = [(".vue", output_extension)];
                        let program = new_content_mapper_program_with_output_extensions(
                            constant(TEXT, virtual_extension),
                            &[
                                (
                                    "/src/package.json",
                                    &format!(r#"{{"type":"{package_type}"}}"#),
                                ),
                                (
                                    "/dist/package.json",
                                    &format!(r#"{{"type":"{output_package_type}"}}"#),
                                ),
                                ("/src/Component.vue", "<template />"),
                            ],
                            &["/src/Component.vue"],
                            CompilerOptions {
                                skip_lib_check: Tristate::True,
                                module: ModuleKind::NODE_NEXT,
                                module_resolution: ModuleResolutionKind::NODE_NEXT,
                                declaration: Tristate::True,
                                out_dir: "/dist".to_string(),
                                rewrite_relative_import_extensions: Tristate::True,
                                ..Default::default()
                            },
                            &output_extensions[usize::from(output_extension.is_empty())..],
                        );
                        let file = source_file(&program, "/src/Component.vue");
                        let declaration_path = format!("/dist/{declaration_name}");
                        let expected_mode = get_implied_node_format_for_file(
                            &declaration_path,
                            output_package_type,
                        );
                        let virtual_mode = get_implied_node_format_for_file(
                            &format!("/src/Component.vue{virtual_extension}"),
                            package_type,
                        );
                        let file_diagnostics = syntactic_codes(&program, &file);
                        if virtual_mode != expected_mode {
                            let expected = vec![module_format_mismatch()];
                            assert_equal(file_diagnostics, expected, "diagnostics")?;
                            return assert_equal(file.text(), TEXT, "text");
                        }
                        assert_equal(file_diagnostics, vec![], "diagnostics")?;
                        assert_equal(
                            program
                                .get_source_file_meta_data(file.path())
                                .implied_node_format,
                            expected_mode,
                            "implied node format",
                        )?;
                        let force = ForceEmitPaths {
                            dts: true,
                            ..Default::default()
                        };
                        let _program = ls_program::enter(&program);
                        let paths =
                            get_output_paths_for(&file, program.options(), &*program, force);
                        assert_equal(
                            paths.declaration_file_path(),
                            &*declaration_path,
                            "declaration path",
                        )?;
                        let declaration = get_output_declaration_file_name_worker(
                            file.file_name(),
                            program.options(),
                            &*program,
                        );
                        assert_equal(declaration, declaration_path, "declaration file name")
                    });
                }
            }
        }
        t.finish();
    });
}

// Go: compiler/contentmapper_test.go:727 TestContentMapperDeclarationModuleFormatSkipsJSON
#[test]
fn test_content_mapper_declaration_module_format_skips_json() {
    let name = "test_content_mapper_declaration_module_format_skips_json";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperDeclarationModuleFormatSkipsJSON");
        for package_type in ["module", "commonjs"] {
            t.run(package_type, || {
                let program = new_content_mapper_program_with_options(
                    constant(r#"{"value":1}"#, ".json"),
                    &[
                        (
                            "/src/package.json",
                            &format!(r#"{{"type":"{package_type}"}}"#),
                        ),
                        ("/src/Component.vue", "<template />"),
                    ],
                    &["/src/Component.vue"],
                    CompilerOptions {
                        module: ModuleKind::NODE_NEXT,
                        module_resolution: ModuleResolutionKind::NODE_NEXT,
                        resolve_json_module: Tristate::True,
                        declaration: Tristate::True,
                        out_dir: "/dist".to_string(),
                        ..Default::default()
                    },
                );
                let file = source_file(&program, "/src/Component.vue");
                assert!(is_json_source_file(file.root));
                assert_equal(syntactic_codes(&program, &file), vec![], "diagnostics")?;
                let _program = ls_program::enter(&program);
                let force = ForceEmitPaths::default();
                let paths = get_output_paths_for(&file, program.options(), &*program, force);
                assert_equal(paths.declaration_file_path(), "", "declaration path")
            });
        }
        t.finish();
    });
}

// Go: compiler/contentmapper_test.go:756 TestContentMapperDeclarationModuleFormatWithoutNodeResolution
#[test]
fn test_content_mapper_declaration_module_format_without_node_resolution() {
    let name = "test_content_mapper_declaration_module_format_without_node_resolution";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperDeclarationModuleFormatWithoutNodeResolution");
        for (module_resolution, resolution_name) in [
            (ModuleResolutionKind::BUNDLER, "bundler"),
            (ModuleResolutionKind::NODE10, "node10"),
        ] {
            for virtual_extension in [".ts", ".mts", ".cts"] {
                t.run(&format!("{resolution_name}/{virtual_extension}"), || {
                    let program = new_content_mapper_program_with_options(
                        constant("export const value = 1;", virtual_extension),
                        &[
                            ("/src/package.json", r#"{"type":"module"}"#),
                            ("/dist/package.json", r#"{"type":"module"}"#),
                            ("/src/Component.vue", "<template />"),
                        ],
                        &["/src/Component.vue"],
                        CompilerOptions {
                            module: ModuleKind::ES_NEXT,
                            module_resolution,
                            out_dir: "/dist".to_string(),
                            ..Default::default()
                        },
                    );
                    let file = source_file(&program, "/src/Component.vue");
                    let expected = if virtual_extension == ".cts" {
                        vec![module_format_mismatch()]
                    } else {
                        assert_equal(file.text(), "export const value = 1;", "text")?;
                        vec![]
                    };
                    assert_equal(syntactic_codes(&program, &file), expected, "diagnostics")
                });
            }
        }
        t.finish();
    });
}

// Go: compiler/contentmapper_test.go:790 missingContentMappedCompilerHost
struct MissingContentMappedCompilerHost(Rc<dyn CompilerHost>);

impl CompilerHost for MissingContentMappedCompilerHost {
    fn fs(&self) -> Rc<dyn Fs> {
        self.0.fs()
    }
    fn default_library_path(&self) -> String {
        self.0.default_library_path()
    }
    fn get_current_directory(&self) -> String {
        self.0.get_current_directory()
    }
    fn trace(&self, msg: &'static ts_goport::diagnostics::Message, args: Vec<String>) {
        self.0.trace(msg, args);
    }
    fn get_source_file(&self, opts: &SourceFileParseOptions) -> Option<Arc<SourceFile>> {
        self.0.get_source_file(opts)
    }
    fn get_content_mapped_source_files(
        &self,
        _parse_options: &SourceFileParseOptions,
        _mapper: &Rc<Mapper>,
    ) -> std::result::Result<SourceFiles, GoError> {
        Ok(SourceFiles::default())
    }
    fn content_mapper_project(&self) -> Option<Rc<dyn contentmapper::Project>> {
        self.0.content_mapper_project()
    }
    fn get_resolved_project_reference(
        &self,
        file_name: &str,
        path: &Path,
    ) -> Option<Rc<ParsedCommandLine>> {
        self.0.get_resolved_project_reference(file_name, path)
    }
}

// Go: compiler/contentmapper_test.go:798 TestContentMapperMissingSourceFile
#[test]
fn test_content_mapper_missing_source_file() {
    in_child(
        module_path!(),
        "test_content_mapper_missing_source_file",
        || {
            let fs = map_fs(&[("/src/Component.vue", "export {};")]);
            let config = config_with_mappers(
                CompilerOptions {
                    no_lib: Tristate::True,
                    ..Default::default()
                },
                &["/src/Component.vue"],
                "/",
                vec![Rc::new(mapper("vue", ".vue", None))],
            );
            let host = new_compiler_host("/", fs.fs(), "/", None, None, None);
            let program =
                load_program_with_host(Rc::new(MissingContentMappedCompilerHost(host)), config);
            assert!(program.get_source_file("/src/Component.vue").is_none());
        },
    );
}

// Go: compiler/contentmapper_test.go:811 TestContentMapperDeclarationModuleFormatUsesEmitRoot
#[test]
fn test_content_mapper_declaration_module_format_uses_emit_root() {
    let name = "test_content_mapper_declaration_module_format_uses_emit_root";
    in_child(module_path!(), name, || {
        let mut t = Subtests::new("TestContentMapperDeclarationModuleFormatUsesEmitRoot");
        for virtual_extension in [".ts", ".mts"] {
            for output_package_type in ["module", "commonjs"] {
                t.run(
                    &format!("{virtual_extension}/{output_package_type}"),
                    || {
                        let program = new_content_mapper_program_with_options(
                            constant("export const value = 1;", virtual_extension),
                            &[
                                ("/src/main.ts", r#"import "../shared/Component.vue";"#),
                                ("/shared/Component.vue", "<template />"),
                                ("/shared/package.json", r#"{"type":"commonjs"}"#),
                                (
                                    "/dist/shared/package.json",
                                    &format!(r#"{{"type":"{output_package_type}"}}"#),
                                ),
                            ],
                            &["/src/main.ts"],
                            CompilerOptions {
                                skip_lib_check: Tristate::True,
                                module: ModuleKind::NODE_NEXT,
                                module_resolution: ModuleResolutionKind::NODE_NEXT,
                                declaration: Tristate::True,
                                out_dir: "/dist".to_string(),
                                ..Default::default()
                            },
                        );
                        let file = source_file(&program, "/shared/Component.vue");
                        {
                            let _program = ls_program::enter(&program);
                            let force = ForceEmitPaths {
                                dts: true,
                                ..Default::default()
                            };
                            let paths =
                                get_output_paths_for(&file, program.options(), &*program, force);
                            assert_equal(
                                paths.declaration_file_path(),
                                "/dist/shared/Component.d.vue.ts",
                                "declaration path",
                            )?;
                        }
                        let mismatch =
                            (virtual_extension == ".mts") != (output_package_type == "module");
                        let expected = vec![module_format_mismatch(); usize::from(mismatch)];
                        assert_equal(syntactic_codes(&program, &file), expected, "diagnostics")
                    },
                );
            }
        }
        t.finish();
    });
}
