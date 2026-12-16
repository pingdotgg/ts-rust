//! Rust port of `internal/tsoptions/decls_test.go`,
//! `internal/tsoptions/parsinghelpers_test.go`,
//! `internal/tsoptions/wildcarddirectories_test.go` and the comparisons of
//! `internal/tsoptions/compileroptions_test.go`.
//!
//! PORT: the Go tests read the fields and `json` tags of
//! `core.CompilerOptions` by reflection. The port reads the field list from
//! `compiler_options_field_values` (the production stand-in for that
//! reflection: exported fields in Go order, with their JSON names) and the
//! tags from `COMPILER_OPTIONS_JSON_FIELDS` (copied from the pinned Go struct).

use std::collections::{BTreeMap, HashMap};

use ts_goport::frontend::prelude::*;

use super::tsoptionstest::{COMPILER_OPTIONS_JSON_FIELDS, Subtests};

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

// Go: decls_test.go:72 checkCompilerOptionJsonTagName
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

// Go: parsinghelpers_test.go:11 TestParseCompilerOptionNoMissingFields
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
