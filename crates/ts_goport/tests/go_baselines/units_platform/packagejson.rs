//! Go: `internal/packagejson/{expected,exportsorimports,jsonvalue,packagejson}_test.go`.
//!
//! PORT: Go unmarshals into local structs by reflection. Here each local
//! struct has a `json_struct!` table (names match exactly, unknown members
//! are skipped). Go `OrderedMap.GetOrZero` is `get(..).cloned().unwrap_or_default()`.

use std::sync::Arc;

use rustc_hash::FxHashMap;
use ts_goport::frontend::json::json_unmarshal;
use ts_goport::frontend::packagejson::{
    self, ContentMapperFields, Expected, ExportsOrImports, InfoCache, InfoCacheEntry, JSONValue,
    JSONValueType, JsonAny,
};

// Go: expected_test.go:14 packageJson
// PORT: Go `Expected[any]` for "exports" is `Expected<String>`: the Rust
// `Expected` needs a concrete JSON kind. The test reads only its null flags,
// which do not depend on `T`.
#[derive(Default)]
struct ExpectedPackageJson {
    name: Expected<String>,
    version: Expected<String>,
    exports: Expected<String>,
    main: Expected<String>,
}

goport_util::json_struct!(struct ExpectedPackageJson {
    name: "name" plain, version: "version" plain, exports: "exports" plain, main: "main" plain,
});

// Go: expected_test.go:11 TestExpected
#[test]
fn test_expected() {
    let json_string = r#"{
		"name": "test",
		"version": 2,
		"exports": null
	}"#;
    let mut p = ExpectedPackageJson::default();
    json_unmarshal(json_string.as_bytes(), &mut p, &[]).expect("unmarshal");

    assert!(p.name.valid);
    assert_eq!(p.name.value, "test");

    assert!(!p.version.valid);
    assert_eq!(p.version.value, "");

    assert!(p.exports.null);
    assert!(!p.exports.valid);

    assert!(!p.main.valid);
    assert!(!p.main.null);
    assert_eq!(p.main.value, "");
}

// Go: exportsorimports_test.go:19 Exports
#[derive(Default)]
struct Exports {
    imports: ExportsOrImports,
    exports: ExportsOrImports,
}

goport_util::json_struct!(struct Exports {
    imports: "imports" plain, exports: "exports" plain,
});

fn get_or_zero<V: Clone + Default>(
    map: &goport_cell::index_map::IndexMap<String, V>,
    key: &str,
) -> V {
    map.get(key).cloned().unwrap_or_default()
}

// Go: exportsorimports_test.go:11 TestExports (subtest UnmarshalJSONV2)
#[test]
fn test_exports() {
    let json_string = r##"{
		"imports": {
			"#foo": {
				"import": "./foo.ts"
			}
		},
		"exports": {
			".": {
				"import": "./test.ts",
				"default": "./test.ts"
			},
			"./test": [
				"./test1.ts",
				"./test2.ts",
				null
			],
			"./null": null
		}
	}"##;
    let mut e = Exports::default();
    json_unmarshal(json_string.as_bytes(), &mut e, &[]).expect("unmarshal");

    assert!(e.exports.is_subpaths());
    assert_eq!(e.exports.as_object().len(), 3);
    let dot = get_or_zero(e.exports.as_object(), ".");
    assert!(dot.is_conditions());
    assert!(get_or_zero(dot.as_object(), "import").json_value.type_ == JSONValueType::STRING);
    assert_eq!(
        get_or_zero(e.exports.as_object(), "./test").as_array()[2]
            .json_value
            .type_,
        JSONValueType::NULL
    );
    assert!(
        get_or_zero(e.exports.as_object(), "./null")
            .json_value
            .type_
            == JSONValueType::NULL
    );

    assert!(e.imports.is_imports());
    assert_eq!(e.imports.as_object().len(), 1);
    let foo = get_or_zero(e.imports.as_object(), "#foo");
    assert!(foo.is_conditions());
    assert!(get_or_zero(foo.as_object(), "import").json_value.type_ == JSONValueType::STRING);
}

// Go: jsonvalue_test.go:19 packageJson
#[derive(Default)]
struct JsonValuePackageJson {
    private: JSONValue,
    false_: JSONValue,
    name: JSONValue,
    version: JSONValue,
    exports: JSONValue,
    imports: JSONValue,
    not_present: JSONValue,
}

goport_util::json_struct!(struct JsonValuePackageJson {
    private: "private" plain, false_: "false" plain, name: "name" plain, version: "version" plain,
    exports: "exports" plain, imports: "imports" plain, not_present: "notPresent" plain,
});

fn value_str(v: &JSONValue) -> Option<&str> {
    match &v.value {
        JsonAny::String(s) => Some(s),
        _ => None,
    }
}

// Go: jsonvalue_test.go:20 TestJSONValueIsFalsy (ts#65474)
#[test]
fn test_json_value_is_falsy() {
    for (text, falsy) in [
        ("0", true),
        ("-0", true),
        ("0.0", true),
        ("1", false),
        ("-0.5", false),
        ("null", true),
        ("false", true),
        (r#""""#, true),
        (r#""0""#, false),
        ("[]", false),
        ("{}", false),
    ] {
        let mut value = JSONValue::default();
        json_unmarshal(text.as_bytes(), &mut value, &[]).expect("unmarshal");
        assert_eq!(value.is_falsy(), falsy, "{text}");
    }
}

/// Go `infoCacheKeys`, sorted by name: if each entry has a package.json.
fn info_cache_entries(cache: &InfoCache) -> Vec<(String, bool)> {
    let mut entries = Vec::new();
    cache.range(|_, entry| {
        entries.push((entry.package_directory.clone(), entry.exists()));
        true
    });
    entries.sort();
    entries
}

/// Go `newInfoCacheEntry` and `cache.Set`: the entry that the cache has then.
fn set_info_cache_entry(cache: &InfoCache, name: &str, exists: bool) -> Arc<InfoCacheEntry> {
    let entry = InfoCacheEntry {
        package_directory: name.to_string(),
        directory_exists: exists,
        contents: exists.then(Arc::default),
    };
    cache.set(&format!("{name}/package.json"), Arc::new(entry))
}

// Go: cache_test.go:35 TestInfoCacheCloneIsolation, :65 TestInfoCacheFirstWriterWins,
// :79 TestInfoCacheRangeStopsEarly (ts#64877)
// TestInfoCacheConcurrentUse is not here: this cache has one thread. The
// threads of a load share a `SharedInfoCache`.
#[test]
fn test_info_cache_clones() {
    let entries = |names: &[(&str, bool)]| -> Vec<(String, bool)> {
        names
            .iter()
            .map(|(name, exists)| ((*name).to_string(), *exists))
            .collect()
    };
    let first = packagejson::new_info_cache("/", true);
    set_info_cache_entry(&first, "/a", true);
    set_info_cache_entry(&first, "/missing", false);
    let second = first.clone();
    set_info_cache_entry(&second, "/b", true);
    let third = second.clone();
    set_info_cache_entry(&first, "/c", true);

    let with_b = entries(&[("/a", true), ("/b", true), ("/missing", false)]);
    assert_eq!(
        info_cache_entries(&first),
        entries(&[("/a", true), ("/c", true), ("/missing", false)])
    );
    assert_eq!(info_cache_entries(&second), with_b);
    assert_eq!(info_cache_entries(&third), with_b);
    assert!(second.get("/c/package.json").is_none());
    assert!(first.get("/b/package.json").is_none());
    assert!(
        !third
            .get("/missing/package.json")
            .expect("an entry")
            .exists()
    );

    // The first entry stays, in the cache and in its clone.
    for cache in [&first, &first.clone()] {
        assert!(set_info_cache_entry(cache, "/a", false).exists());
        assert!(cache.get("/a/package.json").expect("an entry").exists());
    }

    for stop_after in 1..=3 {
        let mut visited = 0;
        third.range(|_, _| {
            visited += 1;
            visited < stop_after
        });
        assert_eq!(visited, stop_after);
    }
}

// Go: jsonvalue_test.go:11 TestJSONValue (subtest UnmarshalJSONV2)
#[test]
fn test_json_value() {
    let json_string = r#"{
		"private": true,
		"false": false,
		"name": "test",
		"version": 2,
		"exports": {
			".": {
				"import": "./test.ts",
				"default": "./test.ts"
			},
			"./test": [
				"./test1.ts",
				"./test2.ts",
				null
			],
			"./null": null
		},
		"imports": null
	}"#;
    let mut p = JsonValuePackageJson::default();
    json_unmarshal(json_string.as_bytes(), &mut p, &[]).expect("unmarshal");

    assert_eq!(p.private.type_, JSONValueType::BOOLEAN);
    assert!(matches!(p.private.value, JsonAny::Bool(true)));

    assert_eq!(p.name.type_, JSONValueType::STRING);
    assert_eq!(value_str(&p.name), Some("test"));

    assert_eq!(p.version.type_, JSONValueType::NUMBER);
    assert!(matches!(p.version.value, JsonAny::Number(n) if n == 2.0));

    assert_eq!(p.exports.type_, JSONValueType::OBJECT);
    assert_eq!(p.exports.as_object().len(), 3);
    let dot = get_or_zero(p.exports.as_object(), ".");
    assert_eq!(dot.type_, JSONValueType::OBJECT);
    assert_eq!(
        value_str(&get_or_zero(dot.as_object(), "import")),
        Some("./test.ts")
    );

    let test = get_or_zero(p.exports.as_object(), "./test");
    assert_eq!(test.type_, JSONValueType::ARRAY);
    assert_eq!(test.as_array().len(), 3);
    assert_eq!(value_str(&test.as_array()[0]), Some("./test1.ts"));
    assert_eq!(value_str(&test.as_array()[1]), Some("./test2.ts"));
    assert_eq!(test.as_array()[2].type_, JSONValueType::NULL);

    assert_eq!(
        get_or_zero(p.exports.as_object(), "./null").type_,
        JSONValueType::NULL
    );

    assert_eq!(p.imports.type_, JSONValueType::NULL);
    assert!(matches!(p.imports.value, JsonAny::Nil));

    assert_eq!(p.not_present.type_, JSONValueType::NOT_PRESENT);
    assert!(matches!(p.not_present.value, JsonAny::Nil));
    let _ = &p.false_;
}

/// The exported fields of a Go `Expected[T]` (Go `cmpopts.IgnoreUnexported`).
fn exported<T: Clone>(e: &Expected<T>) -> (bool, bool, T) {
    (e.null, e.valid, e.value.clone())
}

/// The exported fields of a Go `Expected[ContentMapperFields]`, with the
/// exported fields of each nested `Expected` (Go `cmpopts.IgnoreUnexported`).
type ContentMapperExported = (
    bool,
    bool,
    (bool, bool, Vec<String>),
    (bool, bool, Vec<String>),
    (bool, bool, bool),
    (bool, bool, FxHashMap<String, String>),
);

fn exported_content_mapper(e: &Expected<ContentMapperFields>) -> ContentMapperExported {
    (
        e.null,
        e.valid,
        exported(&e.value.exec),
        exported(&e.value.compiler_options),
        exported(&e.value.dynamic_config),
        exported(&e.value.output_extensions),
    )
}

/// Go `assert.DeepEqual(got, want, cmpopts.IgnoreUnexported(...))` for a
/// want value that sets only the name, the version and the content mapper.
fn assert_parse_result(
    got: &packagejson::Fields,
    name: &Expected<String>,
    version: &Expected<String>,
    content_mapper: &Expected<ContentMapperFields>,
) {
    assert_eq!(exported(&got.header_fields.name), exported(name));
    assert_eq!(exported(&got.header_fields.version), exported(version));
    // Every other exported field is the zero value.
    let zero: Expected<String> = Expected::default();
    assert_eq!(exported(&got.header_fields.type_), exported(&zero));
    let paths = &got.path_fields;
    for e in [&paths.ts_config, &paths.main, &paths.types, &paths.typings] {
        assert_eq!(exported(e), exported(&zero));
    }
    assert_eq!(paths.types_versions.type_, JSONValueType::NOT_PRESENT);
    assert_eq!(paths.imports.json_value.type_, JSONValueType::NOT_PRESENT);
    assert_eq!(paths.exports.json_value.type_, JSONValueType::NOT_PRESENT);
    let deps = &got.dependency_fields;
    for e in [
        &deps.dependencies,
        &deps.dev_dependencies,
        &deps.peer_dependencies,
        &deps.optional_dependencies,
    ] {
        assert!(!e.null && !e.valid && e.value.is_empty());
    }
    assert_eq!(
        exported_content_mapper(&got.content_mapper),
        exported_content_mapper(content_mapper)
    );
}

// Go: packagejson_test.go:118 TestParse (ts#64581)
#[test]
fn test_parse() {
    let zero: Expected<String> = Expected::default();
    let no_content_mapper: Expected<ContentMapperFields> = Expected::default();

    // duplicate names
    let content = r#"{
				"name": "test-package",
				"name": "test-package",
				"version": "1.0.0"
			}"#;
    let got = packagejson::parse(content.as_bytes()).expect("Parse");
    assert_parse_result(
        &got,
        &packagejson::expected_of("test-package".to_string()),
        &packagejson::expected_of("1.0.0".to_string()),
        &no_content_mapper,
    );

    // content mapper (tsgo#4712, ts#64581)
    let content = r#"{
				"name": "test-package",
				"typescript": {
					"contentMapper": { "exec": ["mapper"], "dynamicConfig": true, "outputExtensions": { ".astro": ".js" } }
				}
			}"#;
    let got = packagejson::parse(content.as_bytes()).expect("Parse");
    assert_parse_result(
        &got,
        &packagejson::expected_of("test-package".to_string()),
        &zero,
        &packagejson::expected_of(ContentMapperFields {
            exec: packagejson::expected_of(vec!["mapper".to_string()]),
            dynamic_config: packagejson::expected_of(true),
            output_extensions: packagejson::expected_of(
                [(".astro".to_string(), ".js".to_string())]
                    .into_iter()
                    .collect(),
            ),
            ..Default::default()
        }),
    );

    // invalid typescript field is ignored (tsgo#4712)
    let content = r#"{ "name": "test-package", "typescript": "invalid" }"#;
    let got = packagejson::parse(content.as_bytes()).expect("Parse");
    assert_parse_result(
        &got,
        &packagejson::expected_of("test-package".to_string()),
        &zero,
        &no_content_mapper,
    );
}

// Go: packagejson_test.go:58 TestForEachAncestorDirectoryStoppingAtGlobalCache (ts#64159)
// PORT: Go walks `packagejson.PackageDirectory` values (a name and its
// path key). The port walks directory names with
// `tspath::for_each_ancestor_directory_stopping_at_global_cache`; the key
// of a name is its `tspath::to_path`.
#[test]
fn test_for_each_ancestor_directory_stopping_at_global_cache() {
    use ts_goport::frontend::tspath;
    let mut names = Vec::new();
    let mut keys = Vec::new();
    tspath::for_each_ancestor_directory_stopping_at_global_cache(
        "/Repo",
        "/Repo/Project/src",
        |directory| {
            names.push(directory.to_string());
            keys.push(tspath::to_path(directory, "", false).to_string());
            ((), false)
        },
    );
    assert_eq!(names, ["/Repo/Project/src", "/Repo/Project", "/Repo"]);
    assert_eq!(keys, ["/repo/project/src", "/repo/project", "/repo"]);
}
