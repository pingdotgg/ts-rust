//! Rust port of `internal/tsoptions/decls_test.go`,
//! `internal/tsoptions/parsinghelpers_test.go`,
//! `internal/tsoptions/wildcarddirectories_test.go`,
//! `internal/tsoptions/extensionsiblings_test.go` and the comparisons of
//! `internal/tsoptions/compileroptions_test.go`.
//!
//! PORT: the Go tests read the fields and `json` tags of
//! `core.CompilerOptions` by reflection. The port reads the field list from
//! `compiler_options_field_values` (the production stand-in for that
//! reflection: exported fields in Go order, with their JSON names) and the
//! tags from `COMPILER_OPTIONS_JSON_FIELDS` (copied from the pinned Go struct).

use std::collections::{BTreeMap, HashMap, HashSet};

use ts_goport::contentmapper::{FileMatcher, Mapper};
use ts_goport::frontend::prelude::*;
use ts_goport::frontend::{tsoptions, vfs};

use super::tsoptionstest::{COMPILER_OPTIONS_JSON_FIELDS, Subtests, new_vfs_parse_config_host};

/// Go `field.Tag.Get("json")` for the `core.CompilerOptions` field with this
/// JSON name. Go returns "" for a field without the tag.
fn compiler_options_json_tag(field_name: &str) -> String {
    COMPILER_OPTIONS_JSON_FIELDS
        .iter()
        .find(|(_, tag)| *tag == field_name)
        .map(|(_, tag)| format!("{tag},omitzero"))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// decls_test.go
// ---------------------------------------------------------------------------

// Go: decls_test.go:12 TestCompilerOptionsDeclaration
// PORT: Go `t.Errorf` failures are collected and reported together at the
// end. Go ranges over a map for the leftover declarations; they are sorted
// here.
#[test]
fn compiler_options_declaration() {
    let mut errors: Vec<String> = Vec::new();

    let mut decls: BTreeMap<String, &'static CommandLineOption> = BTreeMap::new();

    for decl in OPTIONS_DECLARATIONS.iter() {
        decls.insert(decl.name.to_lowercase(), *decl);
    }

    let internal_options = [
        "allowNonTsExtensions",
        "build",
        "configFilePath",
        "noDtsResolution",
        "noEmitForJsFiles",
        "pathsBasePath",
        "suppressOutputPathCheck",
        "build",
    ];

    let mut internal_options_map: HashMap<String, &str> = HashMap::new();
    for opt in internal_options {
        internal_options_map.insert(opt.to_lowercase(), opt);
    }

    for (field_name, _) in compiler_options_field_values(&CompilerOptions::default()) {
        let lower_name = field_name.to_lowercase();

        let Some(decl) = decls.get(&lower_name).copied() else {
            if let Some(name) = internal_options_map.get(&lower_name) {
                check_compiler_option_json_tag_name(&mut errors, field_name, name);
                continue;
            }
            errors.push(format!(
                "CompilerOptions.{field_name} has no options declaration"
            ));
            continue;
        };
        decls.remove(&lower_name);

        check_compiler_option_json_tag_name(&mut errors, field_name, decl.name);
    }

    let skipped_options = ["plugins"];

    for opt in skipped_options {
        decls.remove(&opt.to_lowercase());
    }

    for decl in decls.values() {
        errors.push(format!(
            "Option declaration {} is not present in CompilerOptions",
            decl.name
        ));
    }

    assert!(
        errors.is_empty(),
        "TestCompilerOptionsDeclaration: {} error(s):\n{}",
        errors.len(),
        errors.join("\n")
    );
}

// Go: decls_test.go:115 checkCompilerOptionJsonTagName
fn check_compiler_option_json_tag_name(errors: &mut Vec<String>, field_name: &str, name: &str) {
    let want = format!("{name},omitzero");
    let got = compiler_options_json_tag(field_name);
    if got != want {
        errors.push(format!(
            "Field {field_name} has json tag {got}, but the option declaration has name {name}"
        ));
    }
}

// ---------------------------------------------------------------------------
// compileroptions_test.go
// ---------------------------------------------------------------------------

/// Checks that a change from `a` to `b` invalidates the output and the
/// diagnostics, or that it does not.
fn check_invalidates(a: &CompilerOptions, b: &CompilerOptions, want: bool) {
    let (a, b) = (Some(a), Some(b));
    assert_eq!(compiler_options_affect_emit(a, b), want, "{a:?} {b:?}");
    let semantic = compiler_options_affect_semantic_diagnostics(a, b);
    assert_eq!(semantic, want, "{a:?} {b:?}");
}

/// The options with only `paths`: each key of `keys` has `values`.
fn with_paths(keys: &[&str], values: Option<&[&str]>) -> CompilerOptions {
    let values = values.map(|values| values.iter().map(ToString::to_string).collect::<Vec<_>>());
    let paths = keys.iter().map(|key| (key.to_string(), values.clone()));
    CompilerOptions {
        paths: Some(paths.collect()),
        ..Default::default()
    }
}

// Go: compileroptions_test.go:264 TestCompilerOptionInvalidationComparisons
#[test]
fn compiler_option_invalidation_comparisons() {
    let lists: [Option<&[&str]>; 5] = [
        None,
        Some(&[]),
        Some(&[""]),
        Some(&["/first", "/second"]),
        Some(&["/second", "/first"]),
    ];
    let set: [fn(&mut CompilerOptions, Option<Vec<String>>); 4] = [
        |options, list| options.custom_conditions = list,
        |options, list| options.root_dirs = list,
        |options, list| options.type_roots = list,
        |options, list| options.types = list,
    ];
    for set in set {
        let options = lists.map(|list| {
            let mut options = CompilerOptions::default();
            let list = list.map(|list| list.iter().map(ToString::to_string).collect());
            set(&mut options, list);
            options
        });
        for (i, a) in options.iter().enumerate() {
            for (j, b) in options.iter().enumerate() {
                check_invalidates(a, &b.clone(), i != j);
            }
        }
    }
    let mut paths = vec![CompilerOptions::default(), with_paths(&[], None)];
    for values in [
        None,
        Some(&[][..]),
        Some(&["first", "second"]),
        Some(&["second", "first"]),
    ] {
        paths.push(with_paths(&["a", "b"], values));
        paths.push(with_paths(&["b", "a"], values));
    }
    for (i, a) in paths.iter().enumerate() {
        for (j, b) in paths.iter().enumerate() {
            check_invalidates(a, &b.clone(), i != j);
        }
    }
}

// Go: compileroptions_test.go:312 TestCompilerOptionInvalidationPathsBasePath
#[test]
fn compiler_option_invalidation_paths_base_path() {
    for (paths, want) in [
        (CompilerOptions::default(), false),
        (with_paths(&[], None), false),
        (with_paths(&["short"], Some(&["./thing.ts"])), true),
    ] {
        let at = |base: &str| CompilerOptions {
            paths_base_path: base.to_string(),
            ..paths.clone()
        };
        check_invalidates(&at("/first"), &at("/second"), want);
        check_invalidates(&at("/first"), &at("/first"), false);
    }
}

// Go: compileroptions_test.go:333 TestDisableDynamicImportExtensionRewritingInvalidation
#[test]
fn disable_dynamic_import_extension_rewriting_invalidation() {
    let at = |value| CompilerOptions {
        disable_dynamic_import_extension_rewriting: value,
        ..Default::default()
    };
    let (before, after) = (at(Tristate::False), at(Tristate::True));
    let affects = |a, b| compiler_options_affect_semantic_diagnostics(Some(a), Some(b));
    assert!(affects(&before, &after));
    assert!(!affects(&after, &after.clone()));
}

// Go: compileroptions_test.go:345 TestCompilerOptionInvalidationStrictDefaults
#[test]
fn compiler_option_invalidation_strict_defaults() {
    let default = CompilerOptions::default();
    let strict = |strict| CompilerOptions {
        strict,
        ..Default::default()
    };
    check_invalidates(&default, &strict(Tristate::True), false);
    check_invalidates(&default, &strict(Tristate::False), true);
    let a = CompilerOptions {
        no_implicit_any: Tristate::False,
        no_implicit_this: Tristate::False,
        strict_bind_call_apply: Tristate::False,
        strict_builtin_iterator_return: Tristate::False,
        strict_function_types: Tristate::False,
        strict_null_checks: Tristate::True,
        strict_property_initialization: Tristate::False,
        use_unknown_in_catch_variables: Tristate::False,
        ..strict(Tristate::False)
    };
    let b = CompilerOptions {
        strict: Tristate::True,
        ..a.clone()
    };
    check_invalidates(&a, &b, false);
}

// ---------------------------------------------------------------------------
// parsinghelpers_test.go
// ---------------------------------------------------------------------------

// Go: parsinghelpers_test.go:149 TestParseCompilerOptionNoMissingFields
// PORT: Go calls the unexported `parseCompilerOptions(key, zero value, &co)`
// and reads its `foundKey` result. The Rust worker that returns `found`
// (`parse_compiler_options_worker`, src/frontend/tsoptions/parsing_helpers.rs:226)
// is private, and the public `parse_compiler_options` returns no such flag
// (and returns early for a nil value). So the port passes a non-zero value
// of the field's type to `parse_compiler_options` and counts the key as
// found when the options change. That checks the same thing: the switch
// has a case for every field key.
#[test]
fn parse_compiler_option_no_missing_fields() {
    let mut missing_keys: Vec<String> = Vec::new();
    for (field_name, zero_value) in compiler_options_field_values(&CompilerOptions::default()) {
        let mut key_name = field_name.to_string();
        // use the JSON key from the tag, if present
        // e.g. `json:"dog[,anythingelse]"` --> dog
        let json_tag = compiler_options_json_tag(field_name);
        if !json_tag.is_empty() {
            key_name = json_tag.split(',').next().unwrap_or_default().to_string();
        }
        let val = non_zero_value_like(&zero_value);
        let mut co = CompilerOptions::default();
        parse_compiler_options(&key_name, val, &mut co);
        let found = co != CompilerOptions::default();
        if !found {
            missing_keys.push(key_name);
        }
    }
    assert!(
        missing_keys.is_empty(),
        "The following keys are missing entries in the ParseCompilerOptions switch statement:\n[{}]",
        missing_keys.join(" ")
    );
}

// Go: parsinghelpers_test.go:36 TestParseConfigCircularityPreservesRaw (ts#65474)
#[test]
fn parse_config_circularity_preserves_raw() {
    const FILE_NAME: &str = "/project/tsconfig.json";
    let host = new_vfs_parse_config_host(&BTreeMap::new(), "/project", true);
    let path = Path::from(FILE_NAME.to_string());
    for text in ["{}", r#"{"customSetting":true,"files":["index.ts"]}"#] {
        let (raw, errors) =
            tsoptions::parse_config_file_text_to_json(FILE_NAME, path.clone(), text);
        assert!(errors.is_empty(), "{text}: {errors:?}");
        let CompilerOptionsValue::Map(json) = &raw else {
            panic!("{text}: not an object: {raw:?}");
        };
        let mut source =
            tsoptions::new_tsconfig_source_file_from_file_path(FILE_NAME, path.clone(), text);
        for (input, source_file) in [(Some(json.clone()), None), (None, Some(&mut source))] {
            let (got, errors) = tsoptions::parse_config(
                input,
                source_file,
                &host,
                "/project",
                FILE_NAME,
                &tsoptions::ResolutionStack::from_slice(std::slice::from_ref(&path)),
                None,
            );
            let errors: Vec<(i32, &[String])> = errors
                .iter()
                .map(|error| (error.code, error.message_args()))
                .collect();
            assert_eq!(
                errors,
                [(
                    diag::Circularity_detected_while_resolving_configuration_Colon_0.code() as i32,
                    &["/project/tsconfig.json -> /project/tsconfig.json".to_string()][..]
                )],
                "{text}"
            );
            assert_eq!(got.raw, raw, "{text}");
        }
    }
}

/// A non-zero value of the same Go type as `zero`, in the form that the
/// tsoptions parsers read (JSON values: bool, float64, string, []any,
/// map[string]any).
fn non_zero_value_like(zero: &CompilerOptionsValue) -> CompilerOptionsValue {
    use CompilerOptionsValue as V;
    match zero {
        V::Tristate(_) => V::Bool(true),
        V::String(_) => V::String("x".to_string()),
        V::NilList => V::List(vec![V::String("x".to_string())]),
        V::IntPtr(_) => V::Int(1),
        V::Paths(_) => {
            let mut paths: IndexMap<String, CompilerOptionsValue> = IndexMap::default();
            paths.insert("x".to_string(), V::List(vec![V::String("y".to_string())]));
            V::Map(paths)
        }
        // ts#64397: `Plugins []PluginImport`, read from `[{"name": "x"}]`.
        V::List(_) => V::List(vec![V::Map(IndexMap::from_iter([(
            "name".to_string(),
            V::String("x".to_string()),
        )]))]),
        V::ScriptTarget(_)
        | V::ModuleKind(_)
        | V::ModuleResolutionKind(_)
        | V::ModuleDetectionKind(_)
        | V::JsxEmit(_)
        | V::NewLineKind(_) => V::Number(1.0),
        other => panic!("unexpected CompilerOptions field value {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// extensionsiblings_test.go
// ---------------------------------------------------------------------------
// TestExtensionSiblingKey is not here: it tests `newExtensionSiblings`, a faster
// form of `ChangeExtension` in Go. The port has its own form in
// `get_file_names_from_config_specs`, and the test below compares it.

// Go: extensionsiblings_test.go:53 TestGetFileNamesExtensionPriority (ts#64877)
/// Compares the wildcard expansion with a reference that makes the name of every
/// sibling with `change_extension`.
#[test]
fn get_file_names_extension_priority() {
    type Case = (
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
        bool,
        bool,
        &'static [&'static str],
    );
    // The files, `include`, `files`, `allowJs`, case sensitive, and the result.
    let cases: [Case; 10] = [
        (
            &["a.ts", "a.d.ts"],
            &["**/*"],
            &[],
            false,
            true,
            &["/p/a.ts"],
        ),
        (
            &["a.ts", "a.tsx"],
            &["**/*"],
            &[],
            false,
            true,
            &["/p/a.ts"],
        ),
        (&["a.ts", "a.js"], &["**/*"], &[], true, true, &["/p/a.ts"]),
        (
            &["a.js", "a.ts"],
            &["**/*.js", "**/*.ts"],
            &[],
            true,
            true,
            &["/p/a.ts"],
        ),
        (
            &["a.d.ts", "a.js"],
            &["**/*"],
            &[],
            true,
            true,
            &["/p/a.d.ts", "/p/a.js"],
        ),
        (
            &["a.mts", "a.d.mts", "a.cts", "a.d.cts"],
            &["**/*"],
            &[],
            false,
            true,
            &["/p/a.cts", "/p/a.d.cts", "/p/a.mts"],
        ),
        (
            &["A.ts", "a.d.ts"],
            &["**/*"],
            &[],
            false,
            false,
            &["/p/A.ts"],
        ),
        (
            &["A.ts", "a.d.ts"],
            &["**/*"],
            &[],
            false,
            true,
            &["/p/A.ts", "/p/a.d.ts"],
        ),
        (
            &["a.d.ts", "a.ts"],
            &["**/*"],
            &["a.d.ts"],
            false,
            true,
            &["/p/a.d.ts", "/p/a.ts"],
        ),
        (
            &["a.ts", "a.d.ts"],
            &["**/*"],
            &["a.ts"],
            false,
            true,
            &["/p/a.ts"],
        ),
    ];
    for (files, include, literals, allow_js, case_sensitive, expected) in cases {
        let files: Vec<String> = files.iter().map(|file| (*file).to_string()).collect();
        let (mut got, mut want) =
            run_get_file_names(&files, include, literals, allow_js, case_sensitive, &[]);
        got.sort();
        want.sort();
        assert_eq!(got, expected, "{files:?}");
        assert_eq!(want, expected, "{files:?}");
    }

    let stems = ["a", "A", "sub/a", "b.d", "\u{130}"];
    let extensions = [
        ".ts",
        ".tsx",
        ".d.ts",
        ".js",
        ".jsx",
        ".mts",
        ".d.mts",
        ".cts",
        ".d.cts",
        ".mjs",
        ".cjs",
        ".vue",
        ".d.vue.ts",
        ".TS",
        ".D.TS",
    ];
    let includes: [&[&str]; 5] = [
        &["**/*"],
        &["**/*.js", "**/*.ts"],
        &["**/*.d.ts", "**/*.ts", "**/*.tsx"],
        &["**/*.vue", "**/*"],
        &["**/*.mjs", "**/*.mts", "**/*.d.mts"],
    ];
    // PORT: Go uses `rand.NewPCG(1, 2)`; here it is an xorshift generator.
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut below = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % limit
    };
    for i in 0..3000 {
        let mut files: Vec<String> = Vec::new();
        for stem in stems {
            for extension in extensions {
                if below(4) == 0 {
                    files.push(format!("{stem}{extension}"));
                }
            }
        }
        let literal = (!files.is_empty() && below(3) == 0).then(|| below(files.len()));
        let literals: Vec<&str> = literal.map(|at| files[at].as_str()).into_iter().collect();
        let extra: &[&str] = if i % 2 == 0 { &[".vue"] } else { &[] };
        let include = includes[i % includes.len()];
        let (got, want) =
            run_get_file_names(&files, include, &literals, i % 3 != 0, i % 4 >= 2, extra);
        assert_eq!(got, want, "{i}: {files:?} {include:?} {literals:?}");
    }
}

/// Go `runGetFileNames`: the result of the expansion, and the result of the reference.
fn run_get_file_names(
    files: &[String],
    include: &[&str],
    literals: &[&str],
    allow_js: bool,
    case_sensitive: bool,
    extra: &[&str],
) -> (Vec<String>, Vec<String>) {
    let mut contents: BTreeMap<String, String> = BTreeMap::new();
    let mut seen: HashSet<Path> = HashSet::new();
    for file in files {
        let name = format!("/p/{file}");
        if seen.insert(to_path(&name, "/", case_sensitive)) {
            contents.insert(name, String::new());
        }
    }
    let host = new_vfs_parse_config_host(&contents, "/p", case_sensitive);
    let mut specs = tsoptions::ConfigFileSpecs::default();
    specs.validated_files_spec = literals.iter().map(|name| (*name).to_string()).collect();
    specs.validated_include_specs = include.iter().map(|spec| (*spec).to_string()).collect();
    let options = CompilerOptions {
        allow_js: if allow_js {
            Tristate::True
        } else {
            Tristate::False
        },
        ..Default::default()
    };
    let mut mapper = Mapper::default();
    mapper.definition.extensions = extra.iter().map(|ext| (*ext).to_string()).collect();
    let matcher = FileMatcher::new(std::iter::once(&mapper), "/p", case_sensitive);
    let (got, _) = host.get_file_names_from_config_specs(
        "/p/tsconfig.json",
        &specs,
        "/p",
        Some(&options),
        &matcher,
    );
    let want = reference_get_file_names(&specs, &options, &*host.fs(), &matcher.extensions());
    (got, want)
}

/// Go `referenceGetFileNames`: the expansion without the JSON files, and with
/// the whole name of each sibling.
fn reference_get_file_names(
    specs: &tsoptions::ConfigFileSpecs,
    options: &CompilerOptions,
    fs: &dyn Fs,
    extra: &[String],
) -> Vec<String> {
    let key = |name: &str| to_path(name, "/p", fs.use_case_sensitive_file_names());
    let supported = tsoptions::get_supported_extensions(options, extra);
    let literal_files: IndexMap<Path, String> = specs
        .validated_files_spec
        .iter()
        .map(|file| format!("/p/{file}"))
        .map(|name| (key(&name), name))
        .collect();
    let mut wildcard_files: IndexMap<Path, String> = IndexMap::default();
    for file in vfs::vfsmatch::read_directory(
        fs,
        "/p",
        "/p",
        &supported.concat(),
        &[],
        &specs.validated_include_specs,
        vfs::vfsmatch::UNLIMITED_DEPTH,
    ) {
        let group: Vec<&String> = supported
            .iter()
            .filter(|group| group.iter().any(|ext| file_extension_is(&file, ext)))
            .flatten()
            .collect();
        let has_higher_priority = group
            .iter()
            .take_while(|ext| {
                !file_extension_is(&file, ext)
                    || (**ext == ".ts" && file_extension_is(&file, ".d.ts"))
            })
            .any(|ext| {
                let sibling = key(&change_extension(&file, ext));
                (literal_files.contains_key(&sibling) || wildcard_files.contains_key(&sibling))
                    && !(*ext == ".d.ts"
                        && (file_extension_is(&file, ".js") || file_extension_is(&file, ".jsx")))
            });
        if has_higher_priority {
            continue;
        }
        for ext in group
            .iter()
            .rev()
            .take_while(|ext| !file_extension_is(&file, ext))
        {
            wildcard_files.shift_remove(&key(&change_extension(&file, ext)));
        }
        let path = key(&file);
        if !literal_files.contains_key(&path) {
            wildcard_files.entry(path).or_insert(file);
        }
    }
    literal_files
        .into_values()
        .chain(wildcard_files.into_values())
        .collect()
}

// ---------------------------------------------------------------------------
// wildcarddirectories_test.go
// ---------------------------------------------------------------------------

// Go: wildcarddirectories_test.go:10 TestGetWildcardDirectories_DotPrefixedIncludeWithDotDirExclude
#[test]
fn get_wildcard_directories_dot_prefixed_include_with_dot_dir_exclude() {
    // https://github.com/microsoft/typescript-go/issues/3733
    // "./"-prefixed include specs must be fully normalized before being tested
    // against exclude patterns; otherwise the leftover literal "." path segment
    // matches dot-directory excludes like "**/.*/", silently dropping every
    // wildcard directory (and with them, root file watching for the config).
    let include: Vec<String> = ["./app/**/*.ts", "./app/**/*.tsx"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let exclude: Vec<String> = ["**/node_modules", "**/.*/", "./build"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let result = get_wildcard_directories(
        &include,
        &exclude,
        &ComparePathsOptions {
            current_directory: "/home/projects/monorepo/apps/web".to_string(),
            use_case_sensitive_file_names: true,
        },
    );
    let expected: HashMap<String, bool> =
        HashMap::from([("/home/projects/monorepo/apps/web/app".to_string(), true)]);
    assert_eq!(result.into_iter().collect::<HashMap<_, _>>(), expected);
}

// Go: wildcarddirectories_test.go:27 TestGetWildcardDirectories_DriveRoot (ts#64159)
#[test]
fn get_wildcard_directories_drive_root() {
    let result = get_wildcard_directories(
        &["*.ts".to_string()],
        &[],
        &ComparePathsOptions {
            current_directory: "c:/".to_string(),
            use_case_sensitive_file_names: false,
        },
    );
    let expected: HashMap<String, bool> = HashMap::from([("c:/".to_string(), false)]);
    assert_eq!(result.into_iter().collect::<HashMap<_, _>>(), expected);
}

// followups76r2: Go getWildcardDirectories removes a directory below a
// recursive one with a path key test (`PathKey.ContainsPath`,
// wildcarddirectories.go:78). Go's case-insensitive key folds case with
// ToLower, which keeps 'ſ' and 'ς' (EqualFold would match them to 's' and
// 'σ'), so "/p/ſ" does not hold "/p/s/x". The answers come from a probe of
// Go getWildcardDirectories at 3e9236361fa9 (`TestF76R2WildcardProbe`).
#[test]
fn get_wildcard_directories_removes_subpaths_by_path_key() {
    let cases: &[(&[&str], &[(&str, bool)])] = &[
        (
            &["\u{17f}/**/*", "s/x/*"],
            &[("/p/\u{17f}", true), ("/p/s/x", false)],
        ),
        (&["S/**/*", "s/x/*"], &[("/p/S", true)]),
        (
            &["\u{3c2}/**/*", "\u{3c3}/x/*"],
            &[("/p/\u{3c2}", true), ("/p/\u{3c3}/x", false)],
        ),
        (
            &["s/x/*", "\u{17f}/**/*"],
            &[("/p/\u{17f}", true), ("/p/s/x", false)],
        ),
    ];
    for &(include, expected) in cases {
        let include: Vec<String> = include.iter().map(|s| (*s).to_string()).collect();
        let result = get_wildcard_directories(
            &include,
            &[],
            &ComparePathsOptions {
                current_directory: "/p".to_string(),
                use_case_sensitive_file_names: false,
            },
        );
        let expected: HashMap<String, bool> = expected
            .iter()
            .map(|&(path, recursive)| (path.to_string(), recursive))
            .collect();
        assert_eq!(
            result.into_iter().collect::<HashMap<_, _>>(),
            expected,
            "{include:?}"
        );
    }
}

// Go: wildcarddirectories_test.go:39 TestGetWildcardDirectories_NonASCIICharacters
#[test]
fn get_wildcard_directories_non_ascii_characters() {
    struct Test {
        name: &'static str,
        include: &'static [&'static str],
        exclude: &'static [&'static str],
        current_directory: &'static str,
        use_case_sensitive_file_names: bool,
    }

    let tests = [
        Test {
            name: "Norwegian character æ in path",
            include: &["src/**/*.test.ts", "src/**/*.stories.ts", "src/**/*.mdx"],
            exclude: &["node_modules"],
            current_directory: "C:/Users/TobiasLægreid/dev/app/frontend/packages/react",
            use_case_sensitive_file_names: false,
        },
        Test {
            name: "Japanese characters in path",
            include: &["src/**/*.ts"],
            exclude: &["テスト"],
            current_directory: "/Users/ユーザー/プロジェクト",
            use_case_sensitive_file_names: true,
        },
        Test {
            name: "Chinese characters in path",
            include: &["源代码/**/*.js"],
            exclude: &["节点模块"],
            current_directory: "/home/用户/项目",
            use_case_sensitive_file_names: true,
        },
        Test {
            name: "Various Unicode characters",
            include: &["src/**/*.ts"],
            exclude: &["node_modules"],
            current_directory: "/Users/Müller/café/naïve/résumé",
            use_case_sensitive_file_names: false,
        },
    ];

    let mut t = Subtests::new("TestGetWildcardDirectories_NonASCIICharacters");
    for tt in &tests {
        t.run(tt.name, || {
            let compare_paths_options = ComparePathsOptions {
                current_directory: tt.current_directory.to_string(),
                use_case_sensitive_file_names: tt.use_case_sensitive_file_names,
            };

            let include: Vec<String> = tt.include.iter().map(|s| (*s).to_string()).collect();
            let exclude: Vec<String> = tt.exclude.iter().map(|s| (*s).to_string()).collect();
            let result = get_wildcard_directories(&include, &exclude, &compare_paths_options);

            // PORT: Go fails on a nil map. The Rust function returns a map
            // value (never nil), so the check is that the call returns.
            let _ = result;
            Ok(())
        });
    }
    t.finish();
}
