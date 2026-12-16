//! Rust port of `internal/tsoptions/contentmappers_test.go` (tsgo#4712).
//!
//! PORT: Go runs the tests in parallel (`t.Parallel`); here they run in
//! order. The Go test is in package `tsoptions`; the Rust items it reads
//! (`resolve_content_mapper_manifest`, the `ParsedCommandLine` fields) are
//! `pub`. Go compares mapper pointers; here `Rc::ptr_eq`.

use std::cell::RefCell;

use goport_cell::sorted_map::SortedMap;

use ts_goport::contentmapper::{Definition, Mapper};
use ts_goport::frontend::prelude::*;
use ts_goport::frontend::tsoptions;

use super::tsoptionstest::{VfsParseConfigHost, file_map, new_vfs_parse_config_host};

/// Go `&contentmapper.Mapper{Definition: contentmapper.Definition{Package: package, Extensions: extensions}}`.
fn mapper(package: &str, extensions: &[&str]) -> Rc<Mapper> {
    Rc::new(Mapper {
        definition: Definition {
            package: package.to_string(),
            extensions: extensions.iter().map(|ext| (*ext).to_string()).collect(),
            ..Default::default()
        },
        ..Default::default()
    })
}

/// Go `&ParsedCommandLine{ParsedConfig: &ParsedOptions{ContentMappers: mappers}, comparePathsOptions: ...}`.
fn command_line_with_mappers(
    mappers: Vec<Rc<Mapper>>,
    compare_paths_options: ComparePathsOptions,
) -> ParsedCommandLine {
    ParsedCommandLine {
        parsed_config: ParsedOptions {
            content_mappers: mappers,
            ..Default::default()
        },
        compare_paths_options,
        ..Default::default()
    }
}

/// Go `commandLine.GetContentMapperForFileName(fileName) == want`.
fn is_mapper(command_line: &ParsedCommandLine, file_name: &str, want: &Rc<Mapper>) -> bool {
    command_line
        .get_content_mapper_for_file_name(file_name)
        .is_some_and(|got| Rc::ptr_eq(&got, want))
}

// Go: contentmappers_test.go:20 TestGetContentMapperForFileNameUsesLongestExtension
#[test]
fn get_content_mapper_for_file_name_uses_longest_extension() {
    let z_mapper = mapper("z", &[".z"]);
    let yz_mapper = mapper("yz", &[".y.z"]);
    let command_line = command_line_with_mappers(
        vec![z_mapper.clone(), yz_mapper.clone()],
        ComparePathsOptions::default(),
    );

    assert!(is_mapper(&command_line, "/src/Component.y.z", &yz_mapper));
    assert!(is_mapper(&command_line, "/src/Component.z", &z_mapper));
}

// Go: contentmappers_test.go:30 TestGetContentMapperForFileNameUsesHostCaseSensitivity
#[test]
fn get_content_mapper_for_file_name_uses_host_case_sensitivity() {
    let mapper = mapper("", &[".vue"]);
    let insensitive = command_line_with_mappers(
        vec![mapper.clone()],
        ComparePathsOptions {
            use_case_sensitive_file_names: false,
            ..Default::default()
        },
    );
    let sensitive = command_line_with_mappers(
        vec![mapper.clone()],
        ComparePathsOptions {
            use_case_sensitive_file_names: true,
            ..Default::default()
        },
    );

    assert!(is_mapper(&insensitive, "/src/Component.VUE", &mapper));
    assert!(
        sensitive
            .get_content_mapper_for_file_name("/src/Component.VUE")
            .is_none()
    );
}

// Go: contentmappers_test.go:46 TestGetOutputFileNamesExcludesMapperOwnedOutputs
#[test]
fn get_output_file_names_excludes_mapper_owned_outputs() {
    let mapper = mapper("", &[".vue"]);
    let mut command_line = new_parsed_command_line(
        Arc::new(CompilerOptions {
            out_dir: "/dist".to_string(),
            declaration: Tristate::True,
            declaration_map: Tristate::True,
            source_map: Tristate::True,
            ..Default::default()
        }),
        vec!["/src/Component.vue".to_string()],
        None,
        ComparePathsOptions {
            current_directory: "/".to_string(),
            use_case_sensitive_file_names: true,
        },
    );
    command_line.parsed_config.content_mappers = vec![mapper];

    assert_eq!(
        command_line.get_output_file_names().collect::<Vec<_>>(),
        vec!["/dist/Component.d.vue.ts".to_string()]
    );
}

/// Go `map[string]string{...}` of output extensions.
fn output_extensions(entries: &[(&str, &str)]) -> Option<SortedMap<String, String>> {
    Some(
        entries
            .iter()
            .map(|(source, target)| ((*source).to_string(), (*target).to_string()))
            .collect(),
    )
}

/// Go `&contentmapper.Mapper{Extensions: extensions, OutputExtensions: outputExtensions}`.
fn mapper_with_output_extensions(extensions: &[&str], outputs: &[(&str, &str)]) -> Rc<Mapper> {
    Rc::new(Mapper {
        definition: Definition {
            extensions: extensions.iter().map(|ext| (*ext).to_string()).collect(),
            output_extensions: output_extensions(outputs),
            ..Default::default()
        },
        ..Default::default()
    })
}

// Go: contentmappers_test.go:62 TestContentMapperExtensionRewritesPreserveLongestExtension (ts#64581)
#[test]
fn content_mapper_extension_rewrites_preserve_longest_extension() {
    let mapper = mapper_with_output_extensions(
        &[".z", ".y.z", ".identity.y.z", ".unmapped.y.z"],
        &[
            (".z", ".js"),
            (".y.z", ".mjs"),
            (".identity.y.z", ".identity.y.z"),
        ],
    );
    let mut command_line = new_parsed_command_line(
        Arc::new(CompilerOptions {
            declaration: Tristate::True,
            out_dir: "/dist".to_string(),
            ..Default::default()
        }),
        vec![
            "/src/Widget.y.z".to_string(),
            "/src/Widget.identity.y.z".to_string(),
            "/src/Widget.unmapped.y.z".to_string(),
        ],
        None,
        ComparePathsOptions {
            current_directory: "/".to_string(),
            use_case_sensitive_file_names: true,
        },
    );
    command_line.parsed_config.content_mappers = vec![mapper];
    let rewrites = command_line.content_mapper_extension_rewrites();
    // Go `slices.IsSortedFunc` with `len(b.Source) - len(a.Source)`.
    assert!(
        rewrites
            .windows(2)
            .all(|pair| pair[0].source.len() >= pair[1].source.len())
    );
    for file in ["./Widget.identity.y.z", "./Widget.unmapped.y.z"] {
        assert_eq!(
            rewrite_module_specifier_extension(file, rewrites, true),
            None,
            "{file}"
        );
    }
    assert_eq!(
        command_line.get_output_file_names().collect::<Vec<_>>(),
        vec![
            "/dist/Widget.d.mts".to_string(),
            "/dist/Widget.d.identity.y.z.ts".to_string(),
            "/dist/Widget.d.unmapped.y.z.ts".to_string(),
        ]
    );
}

// Go: contentmappers_test.go:94 TestContentMapperExtensionRewritesAreCached (ts#64581)
// PORT: Go also counts allocations (`testing.AllocsPerRun`) and runs the
// copy's reads in parallel subtests. The port has no allocation counter, and
// its command line is single-threaded (`OnceCell`); the same slice pointer
// on each read is the cache test.
#[test]
fn content_mapper_extension_rewrites_are_cached() {
    let mapper =
        mapper_with_output_extensions(&[".astro", ".y.z"], &[(".astro", ".js"), (".y.z", ".mjs")]);
    let mut command_line = new_parsed_command_line(
        Arc::new(CompilerOptions::default()),
        Vec::new(),
        None,
        ComparePathsOptions {
            current_directory: "/".to_string(),
            use_case_sensitive_file_names: true,
        },
    );
    command_line.parsed_config.content_mappers = vec![mapper];
    let rewrites = command_line.content_mapper_extension_rewrites().to_vec();
    let first = command_line.content_mapper_extension_rewrites().as_ptr();
    assert!(!rewrites.is_empty());
    for _ in 0..10 {
        assert_eq!(
            command_line.content_mapper_extension_rewrites().as_ptr(),
            first
        );
    }
    let with_file_names = command_line.with_file_names(vec!["/src/Card.astro".to_string()]);
    for _ in 0..10 {
        assert_eq!(
            command_line.content_mapper_extension_rewrites().as_ptr(),
            first
        );
        assert_eq!(
            with_file_names.content_mapper_extension_rewrites(),
            rewrites.as_slice()
        );
    }
}

// Go: contentmappers_test.go:121 TestResolveContentMapperManifestRejectsMalformedOutputExtensions (ts#64581)
#[test]
fn resolve_content_mapper_manifest_rejects_malformed_output_extensions() {
    for value in [
        r#""invalid""#,
        "null",
        "[]",
        r#"{".vue": 1}"#,
        r#"{".vue": null}"#,
        r#"{".vue/foo": ".js"}"#,
        r#"{".vue\\foo": ".js"}"#,
        r#"{".vue": ".js/foo"}"#,
        r#"{".vue": ".js\\foo"}"#,
    ] {
        let package_json = format!(
            "{{\n\t\t\t\t\t\"name\": \"mapper\",\n\t\t\t\t\t\"typescript\": {{ \"contentMapper\": {{ \"exec\": [\"run\"], \"outputExtensions\": {value} }} }}\n\t\t\t\t}}"
        );
        let host = parse_config_host(&[(
            "/home/project/node_modules/mapper/package.json",
            &package_json,
        )]);
        let (_, _, diagnostic) = tsoptions::resolve_content_mapper_manifest(
            &host,
            "/home/project/tsconfig.json",
            "mapper",
        );
        assert!(
            diagnostic.is_some(),
            "{value}: expected malformed outputExtensions to be rejected"
        );
    }
}

/// Go `tsoptions.NewDefaultParseConfigHost(vfstest.FromMap(files, tspath.CaseSensitive))`.
fn parse_config_host(files: &[(&str, &str)]) -> VfsParseConfigHost {
    new_vfs_parse_config_host(&file_map(files), "/home/project", true)
}

/// Go `tsoptions.GetParsedCommandLineOfConfigFile("/project/tsconfig.json", options, ...)`. There must be no error
/// from the read of the config.
fn parse_project(host: &dyn ParseConfigHost, options: CompilerOptions) -> ParsedCommandLine {
    let (parsed, errors) = tsoptions::get_parsed_command_line_of_config_file(
        "/project/tsconfig.json",
        Some(&CompilerOptions {
            run_external_code: Tristate::True,
            ..options
        }),
        None,
        host,
        None,
    );
    assert!(errors.is_empty(), "{errors:?}");
    parsed.expect("a command line")
}

/// Go `diagnostic.Localize(locale.Default)`.
fn localize(diagnostic: &Diagnostic) -> String {
    diagnostic.localize(&ts_goport::locale::Locale::default())
}

/// The package.json of a content mapper: `fields` come after `"exec": ["run"]`.
fn mapper_package(name: &str, fields: &str) -> String {
    format!(
        r#"{{"name": "{name}", "typescript": {{"contentMapper": {{"exec": ["run"]{fields}}}}}}}"#
    )
}

// Go: contentmappers_test.go:43 TestContentMapperIncludeInheritance (ts#65047)
#[test]
fn content_mapper_include_inheritance() {
    // Inherited src is rebased; ${configDir} still refers to the extending config.
    let host = parse_config_host(&[
        (
            "/shared/base.json",
            r#"{"contentMappers": [{"package": "mapper", "include": ["src", "${configDir}/local"]}]}"#,
        ),
        (
            "/project/tsconfig.json",
            r#"{
                "extends": "../shared/base.json",
                "compilerOptions": {"noLib": true},
                "include": ["../shared/src", "local", "other"]
            }"#,
        ),
        (
            "/shared/node_modules/mapper/package.json",
            &mapper_package("mapper", r#", "extensions": [".toml"]"#),
        ),
        ("/shared/src/a.toml", ""),
        ("/project/local/b.toml", ""),
        ("/project/other/c.toml", ""),
    ]);
    let config = parse_project(&host, CompilerOptions::default());
    assert!(config.errors.is_empty(), "{:?}", config.errors);
    assert_eq!(
        config.file_names(),
        ["/shared/src/a.toml", "/project/local/b.toml"]
    );
}

// Go: contentmappers_test.go:70 TestContentMapperManifestExtensionValidation (ts#65047)
#[test]
fn content_mapper_manifest_extension_validation() {
    for extensions in [
        "null",
        r#""toml""#,
        "[1]",
        r#"["toml"]"#,
        r#"[".ts"]"#,
        r#"[".foo.ts"]"#,
        r#"[".a/b"]"#,
    ] {
        let host = parse_config_host(&[
            (
                "/project/tsconfig.json",
                r#"{"contentMappers": [{"package": "mapper"}]}"#,
            ),
            ("/project/index.ts", ""),
            (
                "/project/node_modules/mapper/package.json",
                &mapper_package("mapper", &format!(r#", "extensions": {extensions}"#)),
            ),
        ]);
        let config = parse_project(&host, CompilerOptions::default());
        assert_eq!(config.errors.len(), 1, "{extensions}: {:?}", config.errors);
        assert!(config.errors[0].file.is_some(), "{extensions}");
        assert!(
            config.content_mapper_extensions().is_empty(),
            "{extensions}"
        );
    }
}

// Go: contentmappers_test.go:94 TestContentMapperFilteredDuplicateExtensions (ts#65047)
#[test]
fn content_mapper_filtered_duplicate_extensions() {
    for definition in [
        r#"{"package": "mapper", "include": ["src"]}"#,
        r#"{"package": "mapper", "include": ["src"], "extensions": [".toml", ".toml"]}"#,
    ] {
        let host = parse_config_host(&[
            (
                "/project/tsconfig.json",
                &format!(r#"{{"contentMappers": [{definition}]}}"#),
            ),
            ("/project/index.ts", ""),
            (
                "/project/node_modules/mapper/package.json",
                &mapper_package("mapper", r#", "extensions": [".toml", ".toml"]"#),
            ),
        ]);
        let config = parse_project(&host, CompilerOptions::default());
        assert_eq!(config.errors.len(), 1, "{definition}: {:?}", config.errors);
        assert_eq!(config.content_mapper_extensions().len(), 1, "{definition}");
    }
}

// Go: contentmappers_test.go:120 TestContentMapperOutputExtensionConsistency (ts#65047)
#[test]
fn content_mapper_output_extension_consistency() {
    // The name, the registrations, and the extension of the conflict.
    let tests = [
        (
            "same extension agrees",
            r#"[
                {"package": "mapper", "include": ["src"], "outputExtensions": {".vue": ".js"}},
                {"package": "mapper", "outputExtensions": {".vue": ".js"}}
            ]"#,
            None,
        ),
        (
            "same extension conflicts",
            r#"[
                {"package": "mapper", "include": ["src"], "outputExtensions": {".vue": ".js"}},
                {"package": "mapper", "outputExtensions": {".vue": ".mjs"}}
            ]"#,
            Some(".vue"),
        ),
        (
            "implicit identity conflicts",
            r#"[
                {"package": "mapper"},
                {"package": "mapper", "include": ["src"], "outputExtensions": {".vue": ".js"}}
            ]"#,
            Some(".vue"),
        ),
        (
            "suffix overlap produces the same name",
            r#"[
                {"package": "mapper", "extensions": [".part.vue"], "include": ["src"], "outputExtensions": {".part.vue": ".part.js"}},
                {"package": "mapper", "outputExtensions": {".vue": ".js"}}
            ]"#,
            None,
        ),
        (
            "suffix overlap produces different names",
            r#"[
                {"package": "mapper", "extensions": [".part.vue"], "include": ["src"], "outputExtensions": {".part.vue": ".js"}},
                {"package": "mapper", "outputExtensions": {".vue": ".js"}}
            ]"#,
            Some(".part.vue"),
        ),
        (
            "unfiltered overlap preserves legacy behavior",
            r#"[
                {"package": "mapper", "extensions": [".part.vue"], "outputExtensions": {".part.vue": ".js"}},
                {"package": "mapper", "outputExtensions": {".vue": ".js"}}
            ]"#,
            None,
        ),
        (
            "filtered overlap within one registration",
            r#"[
                {"package": "mapper", "extensions": [".vue", ".part.vue"], "include": ["src"], "outputExtensions": {".vue": ".js", ".part.vue": ".mjs"}}
            ]"#,
            None,
        ),
    ];
    for (name, definitions, conflict) in tests {
        let host = parse_config_host(&[
            (
                "/project/tsconfig.json",
                &format!(r#"{{"contentMappers": {definitions}}}"#),
            ),
            ("/project/index.ts", ""),
            (
                "/project/node_modules/mapper/package.json",
                &mapper_package("mapper", r#", "extensions": [".vue"]"#),
            ),
        ]);
        let config = parse_project(
            &host,
            CompilerOptions {
                rewrite_relative_import_extensions: Tristate::True,
                ..Default::default()
            },
        );
        let errors: Vec<(&[String], usize)> = config
            .errors
            .iter()
            .map(|error| (error.message_args(), error.related_information.len()))
            .collect();
        match conflict {
            None => assert!(errors.is_empty(), "{name}: {errors:?}"),
            Some(extension) => {
                assert_eq!(
                    errors,
                    [(&["mapper".to_string(), extension.to_string()][..], 1)],
                    "{name}"
                );
                assert!(
                    localize(&config.errors[0]).contains("'outputExtensions'"),
                    "{name}"
                );
            }
        }
    }
}

// Go: contentmappers_test.go:211 TestContentMapperOutputConflictLocations (ts#65047, ts#65737)
#[test]
fn content_mapper_output_conflict_locations() {
    #[derive(Default)]
    struct Test {
        name: &'static str,
        first: &'static str,
        second: &'static str,
        manifest: &'static str,
        second_package: &'static str,
        second_manifest: &'static str,
        extended: bool,
        unresolved: bool,
        no_mapping: bool,
        inherited_output: bool,
    }
    const TO_JS: &str = r#""outputExtensions": {".vue": ".js"},"#;
    const TO_MJS: &str = r#""outputExtensions": {".vue": ".mjs"},"#;
    let tests = [
        Test {
            name: "same package with disjoint includes",
            first: TO_JS,
            second: TO_MJS,
            ..Default::default()
        },
        Test {
            name: "manifest default overridden in tsconfig",
            manifest: r#", "outputExtensions": {".vue": ".js"}"#,
            second: TO_MJS,
            inherited_output: true,
            ..Default::default()
        },
        Test {
            name: "tsconfig overridden by manifest default",
            manifest: r#", "outputExtensions": {".vue": ".mjs"}"#,
            first: TO_JS,
            ..Default::default()
        },
        Test {
            name: "implicit identity",
            second: TO_MJS,
            no_mapping: true,
            ..Default::default()
        },
        Test {
            name: "implicit identity on second registration",
            first: TO_JS,
            ..Default::default()
        },
        Test {
            name: "inherited registrations",
            first: TO_JS,
            second: TO_MJS,
            extended: true,
            ..Default::default()
        },
        Test {
            name: "different package manifests",
            manifest: r#", "outputExtensions": {".vue": ".js"}"#,
            second_package: "other-mapper",
            second_manifest: r#", "outputExtensions": {".vue": ".mjs"}"#,
            inherited_output: true,
            ..Default::default()
        },
        Test {
            name: "unresolved registration before conflict",
            first: TO_JS,
            second: TO_MJS,
            unresolved: true,
            ..Default::default()
        },
    ];
    for test in tests {
        let name = test.name;
        let second_package = if test.second_package.is_empty() {
            "mapper"
        } else {
            test.second_package
        };
        let first_registration = format!(
            r#"{{"package": "mapper", {} "include": ["src"]}}"#,
            test.first
        );
        let second_registration = format!(
            r#"{{"package": "{second_package}", {} "include": ["other"]}}"#,
            test.second
        );
        let unresolved = if test.unresolved {
            r#"{"package": "missing", "extensions": [".test"]},"#
        } else {
            ""
        };
        let config_text = format!(
            r#"{{"contentMappers": [{unresolved}{first_registration},{second_registration}]}}"#
        );
        let extensions = r#", "extensions": [".vue"]"#;
        let mapper_json = mapper_package("mapper", &format!("{extensions}{}", test.manifest));
        let mut files = file_map(&[
            ("/project/tsconfig.json", &config_text),
            ("/project/index.ts", ""),
            ("/project/node_modules/mapper/package.json", &mapper_json),
        ]);
        if !test.second_package.is_empty() {
            files.insert(
                format!("/project/node_modules/{second_package}/package.json"),
                mapper_package(
                    second_package,
                    &format!("{extensions}{}", test.second_manifest),
                ),
            );
        }
        let mut config_path = "/project/tsconfig.json";
        if test.extended {
            files.insert(
                config_path.to_string(),
                r#"{"extends": "../shared/base.json"}"#.to_string(),
            );
            config_path = "/shared/base.json";
            files.insert(config_path.to_string(), config_text);
            files.insert(
                "/shared/node_modules/mapper/package.json".to_string(),
                mapper_json,
            );
        }
        let config = parse_project(
            &new_vfs_parse_config_host(&files, "/home/project", true),
            CompilerOptions {
                rewrite_relative_import_extensions: Tristate::True,
                ..Default::default()
            },
        );
        assert_eq!(
            config.errors.len(),
            if test.unresolved { 2 } else { 1 },
            "{name}: {:?}",
            config.errors
        );
        let diagnostic = config.errors.last().expect("an error");
        assert_eq!(diagnostic.message_args(), ["mapper", ".vue"], "{name}");
        let mapping_description = if test.no_mapping {
            "no 'outputExtensions' mapping"
        } else {
            "a conflicting 'outputExtensions' mapping"
        };
        assert_eq!(
            localize(diagnostic),
            format!(
                "Content mapper 'mapper' is also registered for the extension '.vue', but has {mapping_description}. Each registration for this extension must produce the same output file name."
            ),
            "{name}"
        );
        let [related] = &diagnostic.related_information[..] else {
            panic!("{name}: {:?}", diagnostic.related_information);
        };
        assert!(related.message_args().is_empty(), "{name}");
        let mut related_text = "The conflicting mapper registration is declared here.".to_string();
        if test.inherited_output {
            related_text +=
                " Its 'outputExtensions' setting is inherited from the mapper's package.json.";
        }
        assert_eq!(localize(related), related_text, "{name}");
        for (diagnostic, text) in [
            (diagnostic, second_registration),
            (related, first_registration),
        ] {
            assert_eq!(
                source_file_file_name(diagnostic.file),
                config_path,
                "{name}"
            );
            assert_eq!(
                source_file_text(diagnostic.file)[diagnostic.pos as usize..diagnostic.end as usize],
                *text,
                "{name}"
            );
        }
    }
}

// Go: contentmappers_test.go:320 TestContentMapperIncludeAndManifestExtensions (ts#65047)
#[test]
fn content_mapper_include_and_manifest_extensions() {
    let host = parse_config_host(&[
        (
            "/project/tsconfig.json",
            r#"{
                "compilerOptions": { "noLib": true },
                "contentMappers": [
                    { "package": "mapper", "include": ["src", "**/blob.toml"] }
                ]
            }"#,
        ),
        (
            "/project/node_modules/mapper/package.json",
            &mapper_package("mapper", r#", "extensions": [".toml"]"#),
        ),
        ("/project/src/config.toml", ""),
        ("/project/src/.hidden/config.toml", ""),
        ("/project/blob.toml", ""),
        ("/project/other.toml", ""),
        ("/project/index.ts", ""),
        ("/project/node_modules/pkg/blob.toml", ""),
        ("/project/node_modules/pkg/other.toml", ""),
    ]);
    let command_line = parse_project(&host, CompilerOptions::default());
    assert!(
        command_line
            .get_config_file_parsing_diagnostics()
            .is_empty()
    );
    assert_eq!(command_line.content_mapper_extensions(), [".toml"]);
    assert_eq!(
        command_line.file_names(),
        [
            "/project/blob.toml",
            "/project/index.ts",
            "/project/src/config.toml"
        ]
    );
    for (file, mapped) in [
        ("/project/src/config.toml", true),
        ("/project/src/.hidden/config.toml", true),
        ("/project/blob.toml", true),
        ("/project/node_modules/pkg/blob.toml", true),
        ("/project/other.toml", false),
        ("/project/node_modules/pkg/other.toml", false),
        ("/project/src/file.ts", false),
    ] {
        assert_eq!(
            command_line
                .get_content_mapper_for_file_name(file)
                .is_some(),
            mapped,
            "{file}"
        );
    }
}

/// Go `&contentmapper.Mapper{Extensions: extensions, Include: include, OutputExtensions: outputExtensions}`.
fn mapper_with_include(
    extensions: &[&str],
    include: Option<&[&str]>,
    outputs: &[(&str, &str)],
) -> Rc<Mapper> {
    let mut mapper = mapper_with_output_extensions(extensions, outputs);
    Rc::get_mut(&mut mapper)
        .expect("a new mapper")
        .definition
        .include = include.map(|include| include.iter().map(|spec| (*spec).to_string()).collect());
    mapper
}

/// Go `NewParsedCommandLine(options, fileNames, nil, directory, tspath.CaseSensitive)` with these mappers.
fn new_command_line_with_mappers(
    options: CompilerOptions,
    file_names: &[&str],
    directory: &str,
    mappers: Vec<Rc<Mapper>>,
) -> ParsedCommandLine {
    let mut command_line = new_parsed_command_line(
        Arc::new(options),
        file_names.iter().map(|name| (*name).to_string()).collect(),
        None,
        ComparePathsOptions {
            current_directory: directory.to_string(),
            use_case_sensitive_file_names: true,
        },
    );
    command_line.parsed_config.content_mappers = mappers;
    command_line
}

// Go: contentmappers_test.go:368 TestContentMapperIncludePrecedence (ts#65047)
#[test]
fn content_mapper_include_precedence() {
    let fallback = mapper("", &[".toml"]);
    let first = mapper_with_include(&[".config.toml"], Some(&["src"]), &[]);
    let second = mapper_with_include(&[".toml"], Some(&["**/blob.config.toml"]), &[]);
    let command_line = new_command_line_with_mappers(
        CompilerOptions::default(),
        &[],
        "/project",
        vec![fallback.clone(), first.clone(), second.clone()],
    );
    for (file, want) in [
        ("/project/src/blob.config.toml", &first),
        ("/project/blob.config.toml", &second),
        ("/project/other.toml", &fallback),
    ] {
        assert!(is_mapper(&command_line, file, want), "{file}");
    }
}

// Go: contentmappers_test.go:381 TestContentMapperIncludeReloadAndEmptyFilter (ts#65047)
#[test]
fn content_mapper_include_reload_and_empty_filter() {
    for include in [r#"["src"]"#, "[]"] {
        let host = parse_config_host(&[
            (
                "/project/tsconfig.json",
                &format!(
                    r#"{{
                        "compilerOptions": {{"noLib": true}},
                        "contentMappers": [{{"package": "mapper", "extensions": [".toml"], "include": {include}}}]
                    }}"#
                ),
            ),
            ("/project/index.ts", ""),
            ("/project/src/a.toml", ""),
            ("/project/other.toml", ""),
            (
                "/project/node_modules/mapper/package.json",
                &mapper_package("mapper", r#", "extensions": [".vue"]"#),
            ),
        ]);
        let config = parse_project(&host, CompilerOptions::default());
        assert!(config.errors.is_empty(), "{include}: {:?}", config.errors);
        assert_eq!(config.content_mapper_extensions(), [".toml"], "{include}");
        assert_eq!(
            config
                .reload_file_names_of_parsed_command_line(&*host.fs())
                .file_names(),
            config.file_names(),
            "{include}"
        );
        let has = |file: &str| config.file_names().iter().any(|name| name == file);
        assert!(!has("/project/other.toml"), "{include}");
        assert_eq!(has("/project/src/a.toml"), include != "[]", "{include}");
    }
}

// Go: contentmappers_test.go:422 TestContentMapperOutputPathsUseWinningMapper (ts#65047)
#[test]
fn content_mapper_output_paths_use_winning_mapper() {
    let config = new_command_line_with_mappers(
        CompilerOptions {
            declaration: Tristate::True,
            out_dir: "/dist".to_string(),
            ..Default::default()
        },
        &["/project/src/a.config.toml", "/project/other/b.config.toml"],
        "/project",
        vec![
            mapper_with_output_extensions(&[".toml"], &[(".toml", ".js")]),
            mapper_with_include(&[".config.toml"], Some(&["src"]), &[]),
        ],
    );
    assert_eq!(
        config.content_mapper_extension_for_file_name("/project/src/a.config.toml"),
        ".config.toml"
    );
    assert_eq!(
        config.content_mapper_extension_for_file_name("/project/other/b.config.toml"),
        ".toml"
    );
    assert_eq!(
        config.get_output_file_names().collect::<Vec<_>>(),
        ["/dist/src/a.d.config.toml.ts", "/dist/other/b.config.d.ts"]
    );
}

// Go: contentmappers_test.go:472 TestContentMapperExtensionRewriteRuntimeFlags (ts#65737)
#[test]
fn content_mapper_extension_rewrite_runtime_flags() {
    let to_js = [(".toml", ".js")];
    for (name, include, fallback, want_runtime) in [
        ("unfiltered", None, false, &[true][..]),
        ("filtered", Some(&["src"][..]), false, &[false]),
        ("empty include", Some(&[]), false, &[false]),
        ("unfiltered fallback", Some(&["src"]), true, &[false, true]),
    ] {
        let mut mappers = vec![mapper_with_include(&[".toml"], include, &to_js)];
        if fallback {
            mappers.push(mapper_with_output_extensions(&[".toml"], &to_js));
        }
        let command_line =
            new_command_line_with_mappers(CompilerOptions::default(), &[], "/", mappers);
        let want: Vec<ExtensionRewrite> = want_runtime
            .iter()
            .map(|runtime| ExtensionRewrite {
                source: ".toml".to_string(),
                target: ".js".to_string(),
                runtime: *runtime,
            })
            .collect();
        assert_eq!(
            command_line.content_mapper_extension_rewrites(),
            want,
            "{name}"
        );
    }
}

// Go: contentmappers_test.go:534 contentMapperTestParseConfigHost (ts#64837)
struct ContentMapperTestParseConfigHost {
    host: VfsParseConfigHost,
    allowed: bool,
    package_directory: RefCell<String>,
}

impl ParseConfigHost for ContentMapperTestParseConfigHost {
    fn fs(&self) -> Rc<dyn Fs> {
        self.host.fs()
    }

    fn get_current_directory(&self) -> String {
        self.host.get_current_directory()
    }

    fn is_content_mapper_package_allowed(&self, package_directory: &str) -> bool {
        self.package_directory
            .replace(package_directory.to_string());
        self.allowed
    }
}

// Go: contentmappers_test.go:545 TestParseConfigHostContentMapperAuthorization (ts#64837)
#[test]
fn parse_config_host_content_mapper_authorization() {
    for allowed in [false, true] {
        let host = ContentMapperTestParseConfigHost {
            host: parse_config_host(&[
                (
                    "/project/tsconfig.json",
                    r#"{
                        "compilerOptions": { "noLib": true },
                        "contentMappers": [{ "package": "mapper", "extensions": [".vue"] }]
                    }"#,
                ),
                ("/project/index.ts", ""),
                (
                    "/project/node_modules/mapper/package.json",
                    &mapper_package("mapper", ""),
                ),
            ]),
            allowed,
            package_directory: RefCell::default(),
        };
        let command_line = parse_project(&host, CompilerOptions::default());
        assert_eq!(
            *host.package_directory.borrow(),
            "/project/node_modules/mapper"
        );
        let codes: Vec<i32> = command_line
            .get_config_file_parsing_diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        if allowed {
            assert_eq!(command_line.content_mappers().len(), 1);
            assert_eq!(command_line.content_mapper_extensions(), [".vue"]);
            assert!(codes.is_empty(), "{codes:?}");
        } else {
            assert!(command_line.content_mappers().is_empty());
            assert!(command_line.content_mapper_extensions().is_empty());
            assert_eq!(
                codes,
                [diag::The_content_mapper_package_0_is_outside_the_open_workspace_and_will_not_be_loaded.code() as i32]
            );
        }
    }
}

// Go: contentmappers_test.go:687 TestResolveContentMapperManifestPaths (ts#65105)
#[test]
fn resolve_content_mapper_manifest_paths() {
    for (package_name, package_directory) in [
        (".", "/home/project"),
        ("..", "/home"),
        ("./mapper", "/home/project/mapper"),
        ("../mapper", "/home/mapper"),
        (r".\mapper", "/home/project/mapper"),
        (r"..\mapper", "/home/mapper"),
        ("/home/mapper", "/home/mapper"),
        (r"C:\mapper", "C:/mapper"),
    ] {
        let package_json = format!("{package_directory}/package.json");
        let mut files = file_map(&[
            (
                "/home/node_modules/unrelated/package.json",
                &mapper_package("unrelated", ""),
            ),
            ("/home/package.json", r#"{"name": "unrelated"}"#),
        ]);
        let mut containing_file = "/home/project/tsconfig.json";
        if package_directory == "C:/mapper" {
            files.clear();
            containing_file = "C:/project/tsconfig.json";
        }
        files.insert(package_json, mapper_package("mapper", ""));
        for allowed in [false, true] {
            let host = ContentMapperTestParseConfigHost {
                host: new_vfs_parse_config_host(&files, "/home/project", true),
                allowed,
                package_directory: RefCell::default(),
            };
            let (manifest, directory, diagnostic) =
                tsoptions::resolve_content_mapper_manifest(&host, containing_file, package_name);
            assert_eq!(
                *host.package_directory.borrow(),
                package_directory,
                "{package_name}"
            );
            if allowed {
                assert!(diagnostic.is_none(), "{package_name}: {diagnostic:?}");
                assert_eq!(directory, package_directory, "{package_name}");
                assert_eq!(manifest.name, "mapper", "{package_name}");
                assert_eq!(manifest.exec, ["run"], "{package_name}");
            } else {
                assert_eq!(
                    diagnostic.map(|diagnostic| diagnostic.code),
                    Some(diag::The_content_mapper_package_0_is_outside_the_open_workspace_and_will_not_be_loaded.code() as i32),
                    "{package_name}"
                );
            }
        }
    }
}

// Go: contentmappers_test.go:742 TestResolveContentMapperManifestMissingPaths (ts#65105)
#[test]
fn resolve_content_mapper_manifest_missing_paths() {
    let host = parse_config_host(&[
        ("/home/package.json", r#"{"name": "unrelated"}"#),
        (
            "/home/node_modules/unrelated/package.json",
            r#"{"name": "unrelated"}"#,
        ),
        ("/home/no-manifest/index.js", ""),
        ("/home/file", ""),
    ]);
    for package_name in [
        "./does-not-exist",
        "../does-not-exist",
        "/does-not-exist",
        r"C:\does-not-exist",
        "../no-manifest",
        "../file",
    ] {
        let (_, _, diagnostic) = tsoptions::resolve_content_mapper_manifest(
            &host,
            "/home/project/tsconfig.json",
            package_name,
        );
        assert_eq!(
            diagnostic.map(|diagnostic| diagnostic.code),
            Some(diag::The_content_mapper_package_0_could_not_be_resolved.code() as i32),
            "{package_name}"
        );
    }
}

// Go: contentmappers_test.go:138 TestResolveContentMapperManifest (ts#64581)
#[test]
fn resolve_content_mapper_manifest() {
    let host = parse_config_host(&[
        (
            "/home/project/node_modules/vue-ts-mapper/package.json",
            "{\n\t\t\t\"name\": \"vue-ts-mapper\",\n\t\t\t\"version\": \"1.2.3\",\n\t\t\t\"typescript\": { \"contentMapper\": { \"exec\": [\"node\", \"./dist/mapper.js\"], \"compilerOptions\": [\"target\", \"jsx\"], \"outputExtensions\": { \".vue\": \".js\" } } }\n\t\t}",
        ),
        (
            "/home/node_modules/@scope/noversion/package.json",
            "{\n\t\t\t\"name\": \"@scope/noversion\",\n\t\t\t\"typescript\": { \"contentMapper\": { \"exec\": [\"run\"] } }\n\t\t}",
        ),
        (
            "/home/project/node_modules/no-name/package.json",
            "{\n\t\t\t\"version\": \"1.0.0\"\n\t\t}",
        ),
        (
            "/home/project/node_modules/no-manifest/package.json",
            "{\n\t\t\t\"name\": \"no-manifest\"\n\t\t}",
        ),
        (
            "/home/project/node_modules/no-exec/package.json",
            "{\n\t\t\t\"name\": \"no-exec\",\n\t\t\t\"typescript\": { \"contentMapper\": {} }\n\t\t}",
        ),
        (
            "/home/project/node_modules/bad-exec/package.json",
            "{\n\t\t\t\"name\": \"bad-exec\",\n\t\t\t\"typescript\": { \"contentMapper\": { \"exec\": \"node ./mapper.js\" } }\n\t\t}",
        ),
        (
            "/home/project/node_modules/bad-output-extension/package.json",
            "{\n\t\t\t\"name\": \"bad-output-extension\",\n\t\t\t\"typescript\": { \"contentMapper\": { \"exec\": [\"run\"], \"outputExtensions\": { \".vue\": \"js\" } } }\n\t\t}",
        ),
    ]);
    let code = |message: &'static Message| message.code() as i32;

    // Name, version, and the verbatim exec argv are preserved.
    let (manifest, package_directory, diagnostic) = tsoptions::resolve_content_mapper_manifest(
        &host,
        "/home/project/tsconfig.json",
        "vue-ts-mapper",
    );
    assert!(diagnostic.is_none());
    assert_eq!(manifest.name, "vue-ts-mapper");
    assert_eq!(manifest.version, "1.2.3");
    assert_eq!(
        package_directory,
        "/home/project/node_modules/vue-ts-mapper"
    );
    assert_eq!(
        manifest.exec,
        vec!["node".to_string(), "./dist/mapper.js".to_string()]
    );
    assert_eq!(
        manifest.compiler_options,
        vec!["target".to_string(), "jsx".to_string()]
    );
    assert_eq!(
        manifest.default_output_extensions,
        output_extensions(&[(".vue", ".js")])
    );

    // Resolution walks up node_modules; a package with no version resolves to a name and empty version.
    let (manifest, _, diagnostic) = tsoptions::resolve_content_mapper_manifest(
        &host,
        "/home/project/src/tsconfig.json",
        "@scope/noversion",
    );
    assert!(diagnostic.is_none());
    assert_eq!(manifest.name, "@scope/noversion");
    assert_eq!(manifest.version, "");

    // A package that is not installed reports a resolution diagnostic.
    let (_, _, diagnostic) = tsoptions::resolve_content_mapper_manifest(
        &host,
        "/home/project/tsconfig.json",
        "missing-mapper",
    );
    let diagnostic = diagnostic.expect("expected a diagnostic for missing-mapper");
    assert_eq!(
        diagnostic.code,
        code(diag::The_content_mapper_package_0_could_not_be_resolved)
    );

    // A package whose package.json has no name reports a diagnostic.
    let (_, package_directory, diagnostic) =
        tsoptions::resolve_content_mapper_manifest(&host, "/home/project/tsconfig.json", "no-name");
    let diagnostic = diagnostic.expect("expected a diagnostic for no-name");
    assert_eq!(package_directory, "/home/project/node_modules/no-name");
    assert_eq!(
        diagnostic.code,
        code(diag::The_package_json_of_the_content_mapper_package_0_does_not_specify_a_name)
    );

    // A package that does not declare a "typescript.contentMapper" object reports a diagnostic.
    let (_, _, diagnostic) = tsoptions::resolve_content_mapper_manifest(
        &host,
        "/home/project/tsconfig.json",
        "no-manifest",
    );
    let diagnostic = diagnostic.expect("expected a diagnostic for no-manifest");
    assert_eq!(
        diagnostic.code,
        code(
            diag::The_package_json_of_the_content_mapper_package_0_does_not_declare_a_typescript_contentMapper_object
        )
    );

    // A "typescript.contentMapper" with no "exec", or an "exec" of the wrong type, reports a diagnostic.
    for pkg in ["no-exec", "bad-exec"] {
        let (_, _, diagnostic) =
            tsoptions::resolve_content_mapper_manifest(&host, "/home/project/tsconfig.json", pkg);
        let diagnostic = diagnostic.unwrap_or_else(|| panic!("expected a diagnostic for {pkg}"));
        assert_eq!(
            diagnostic.code,
            code(
                diag::The_typescript_contentMapper_exec_of_the_content_mapper_package_0_must_be_a_non_empty_array_of_strings
            )
        );
    }

    let (_, _, diagnostic) = tsoptions::resolve_content_mapper_manifest(
        &host,
        "/home/project/tsconfig.json",
        "bad-output-extension",
    );
    assert_eq!(
        diagnostic.map(|diagnostic| diagnostic.code),
        Some(code(
            diag::The_typescript_contentMapper_outputExtensions_of_the_content_mapper_package_0_contains_an_invalid_mapping_from_1_to_2_Extensions_must_be_non_empty_and_begin_with_a
        ))
    );
}
