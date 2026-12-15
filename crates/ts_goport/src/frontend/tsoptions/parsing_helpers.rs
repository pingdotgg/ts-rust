use crate::contentmapper::Mapper;
use crate::frontend::json_ext::JsonValue;
use crate::frontend::prelude::*;
use crate::frontend::tsoptions::option_fields::{OPTION_FIELD_NAMES, OptionField, option_fields};

// Port of tsoptions/parsinghelpers.go.
//
// PORT: Go `any` values are `CompilerOptionsValue` (U13). Go
// `*collections.OrderedMap[string, any]` is `CompilerOptionsValue::Map` or
// `IndexMap<String, CompilerOptionsValue>`. `IndexMap::insert` keeps the
// position of an existing key, like Go `OrderedMap.Set`.

// Go: tsoptions/parsinghelpers.go:15 ParseTristate
pub fn parse_tristate(value: &CompilerOptionsValue) -> Tristate {
    if value.is_nil() {
        return Tristate::Unknown;
    }
    if let CompilerOptionsValue::Tristate(v) = value {
        return *v;
    }
    if *value == CompilerOptionsValue::Bool(true) {
        Tristate::True
    } else {
        Tristate::False
    }
}

// Go: tsoptions/parsinghelpers.go:29 ParseStringArray
// PORT: Go returns a nil slice (`None`) when the value is not `[]any` and
// for a nil `[]any` (`NilList`). A `List` gives a non-nil slice.
pub fn parse_string_array(value: &CompilerOptionsValue) -> Option<Vec<String>> {
    if let CompilerOptionsValue::List(arr) = value {
        let mut result = Vec::with_capacity(arr.len());
        for v in arr {
            if let CompilerOptionsValue::String(str) = v {
                result.push(str.clone());
            }
        }
        return Some(result);
    }
    None
}

// Go: tsoptions/parsinghelpers.go:45 parseStringMap
// PORT: the Go map values are `[]string`; a nil slice (a non-array value)
// is `None`, so `verifyCompilerOptions` can tell nil from empty.
pub(super) fn parse_string_map(
    value: &CompilerOptionsValue,
) -> Option<IndexMap<String, Option<Vec<String>>>> {
    if let CompilerOptionsValue::Map(m) = value {
        let mut result = IndexMap::with_capacity(m.len());
        for (k, v) in m {
            result.insert(k.clone(), parse_string_array(v));
        }
        return Some(result);
    }
    None
}

// Go: tsoptions/parsinghelpers.go:56 ParseString
pub fn parse_string(value: &CompilerOptionsValue) -> String {
    if let CompilerOptionsValue::String(str) = value {
        return str.clone();
    }
    String::new()
}

// Go: tsoptions/parsinghelpers.go:96 parseNumber
// PORT: Go `*int` (64-bit) is `Option<i64>`. Go `int(float64)` truncates
// toward zero, as `as i64` does in range. Out of range and NaN, Go leaves the
// result to the platform: amd64 gives the min int64, and Rust `as` would
// saturate, so the amd64 value is kept here.
pub fn parse_number(value: &CompilerOptionsValue) -> Option<i64> {
    if let CompilerOptionsValue::Int(num) = value {
        return Some(*num);
    }
    if let CompilerOptionsValue::Number(num) = value {
        // 2^63 is exact in f64; -2^63 itself converts to i64::MIN.
        const LIMIT: f64 = 9_223_372_036_854_775_808.0;
        return Some(if num.is_nan() || *num >= LIMIT || *num < -LIMIT {
            i64::MIN
        } else {
            *num as i64
        });
    }
    None
}

// Go: tsoptions/parsinghelpers.go:107 projectReferenceParseResult
#[derive(Clone, Debug, Default)]
pub struct ProjectReferenceParseResult {
    pub reference: ProjectReference,
    pub has_path: bool,
    pub path_valid: bool,
    pub has_circular: bool,
    pub circular_valid: bool,
}

// Go: tsoptions/parsinghelpers.go:116 parseProjectReference
// PORT: Go returns a nilable pointer; that is `Option`.
pub fn parse_project_reference(json: &CompilerOptionsValue) -> Option<ProjectReferenceParseResult> {
    if let CompilerOptionsValue::Map(v) = json {
        let mut result = ProjectReferenceParseResult::default();
        if let Some(value) = v.get("path") {
            result.has_path = true;
            if let CompilerOptionsValue::String(path) = value {
                result.reference.path = path.clone();
                result.path_valid = true;
            }
        }
        if let Some(value) = v.get("circular") {
            result.has_circular = true;
            if let CompilerOptionsValue::Bool(circular) = value {
                result.reference.circular = *circular;
                result.circular_valid = true;
            }
        }
        return Some(result);
    }
    None
}

// Go: tsoptions/parsinghelpers.go:138 parseContentMapper (tsgo#4712, ts#64581)
// PORT: Go returns a nilable `*contentmapper.Mapper`; that is an owned
// `Option<Mapper>`, which the caller changes and then puts in an `Rc`.
pub fn parse_content_mapper(value: &CompilerOptionsValue) -> (Option<Mapper>, Vec<Diagnostic>) {
    let CompilerOptionsValue::Map(v) = value else {
        return (None, Vec::new());
    };
    let mut errors: Vec<Diagnostic> = Vec::new();
    let mut mapper = Mapper::default();
    if let Some(pkg) = v.get("package") {
        match pkg {
            CompilerOptionsValue::String(str) if !str.is_empty() => {
                mapper.definition.package = str.clone();
            }
            _ => errors.push(new_compiler_diagnostic(
                diag::Compiler_option_0_requires_a_value_of_type_1,
                args!["contentMapper.package", "string"],
            )),
        }
    } else {
        errors.push(new_compiler_diagnostic(
            diag::Compiler_option_0_requires_a_value_of_type_1,
            args!["contentMapper.package", "string"],
        ));
    }
    if let Some(extensions) = v.get("extensions") {
        if let Some(strs) = parse_string_array_strict(extensions) {
            mapper.definition.extensions = strs;
        } else {
            errors.push(new_compiler_diagnostic(
                diag::Compiler_option_0_requires_a_value_of_type_1,
                args!["contentMapper.extensions", "string[]"],
            ));
        }
    } else {
        errors.push(new_compiler_diagnostic(
            diag::Compiler_option_0_requires_a_value_of_type_1,
            args!["contentMapper.extensions", "string[]"],
        ));
    }
    // A null `outputExtensions` leaves the map nil, and the caller then does
    // not apply the manifest default (ts#64581).
    if let Some(output_extensions) = v
        .get("outputExtensions")
        .filter(|value| !matches!(value, CompilerOptionsValue::Nil))
    {
        if let Some(values) = parse_string_string_map_strict(output_extensions) {
            mapper.definition.output_extensions = Some(values);
        } else {
            errors.push(new_compiler_diagnostic(
                diag::Compiler_option_0_requires_a_value_of_type_1,
                args!["contentMapper.outputExtensions", "object or null"],
            ));
        }
    }
    if let Some(options) = v.get("options") {
        if !matches!(options, CompilerOptionsValue::Map(_)) {
            errors.push(new_compiler_diagnostic(
                diag::Compiler_option_0_requires_a_value_of_type_1,
                args!["contentMapper.options", "object"],
            ));
        } else {
            // Go: `mapper.Options, _ = json.Marshal(options)` (compact JSON v2).
            let mut json = String::new();
            super::tsconfig_p2::stringify_json(options, &mut json);
            // PORT: a `json.Value` holds Go bytes; the text is in the port
            // form.
            mapper.definition.options =
                JsonValue(crate::scanner_util::go_string_bytes(&json).into_owned());
        }
    }
    if !errors.is_empty() {
        return (None, errors);
    }
    (Some(mapper), errors)
}

// Go: tsoptions/parsinghelpers.go:183 parseStringStringMapStrict (ts#64581)
// PORT: Go `(map[string]string, bool)` is an `Option`; the Go map is a
// `SortedMap` (see `contentmapper::Definition`).
pub fn parse_string_string_map_strict(
    value: &CompilerOptionsValue,
) -> Option<goport_cell::sorted_map::SortedMap<String, String>> {
    let CompilerOptionsValue::Map(object) = value else {
        return None;
    };
    let mut result = goport_cell::sorted_map::SortedMap::new();
    for (key, value) in object {
        let CompilerOptionsValue::String(str) = value else {
            return None;
        };
        result.insert(key.clone(), str.clone());
    }
    Some(result)
}

// Go: tsoptions/parsinghelpers.go:201 parseStringArrayStrict (tsgo#4712)
// parseStringArrayStrict returns the string slice and true only if value is an array whose
// elements are all strings. A missing element or wrong element type yields false.
// PORT: Go `([]string, bool)` is `Option<Vec<String>>`.
pub fn parse_string_array_strict(value: &CompilerOptionsValue) -> Option<Vec<String>> {
    let Some(arr) = value.as_any_slice() else {
        return None;
    };
    let mut result = Vec::with_capacity(arr.len());
    for v in arr {
        let CompilerOptionsValue::String(str) = v else {
            return None;
        };
        result.push(str.clone());
    }
    Some(result)
}

// Go: tsoptions/parsinghelpers.go:217 parseJsonToStringKey
// PORT: Go returns a map pointer that is never nil. It is `Option` so it
// can go straight to the nilable `json` argument of
// `parseJsonConfigFileContentWorker`; it is always `Some`.
pub fn parse_json_to_string_key(
    json: &CompilerOptionsValue,
) -> Option<IndexMap<String, CompilerOptionsValue>> {
    let mut result = IndexMap::with_capacity(6);
    if let CompilerOptionsValue::Map(m) = json {
        if let Some(v) = m.get("include") {
            result.insert("include".to_string(), v.clone());
        }
        if let Some(v) = m.get("exclude") {
            result.insert("exclude".to_string(), v.clone());
        }
        if let Some(v) = m.get("files") {
            result.insert("files".to_string(), v.clone());
        }
        if let Some(v) = m.get("references") {
            result.insert("references".to_string(), v.clone());
        }
        // tsgo#4712
        if let Some(v) = m.get("contentMappers") {
            result.insert("contentMappers".to_string(), v.clone());
        }
        if let Some(v) = m.get("extends") {
            if let CompilerOptionsValue::String(str) = v {
                result.insert(
                    "extends".to_string(),
                    CompilerOptionsValue::List(vec![CompilerOptionsValue::String(str.clone())]),
                );
            }
            result.insert("extends".to_string(), v.clone());
        }
        if let Some(v) = m.get("compilerOptions") {
            result.insert("compilerOptions".to_string(), v.clone());
        }
        if let Some(v) = m.get("excludes") {
            result.insert("excludes".to_string(), v.clone());
        }
        if let Some(v) = m.get("typeAcquisition") {
            result.insert("typeAcquisition".to_string(), v.clone());
        }
    }
    Some(result)
}

// Go: tsoptions/parsinghelpers.go:254 optionParser
// PORT: Go `*diagnostics.Message` results are never nil for the ported
// parsers, so they are `&'static Message`.
pub trait OptionParser {
    fn parse_option(&mut self, key: &str, value: CompilerOptionsValue) -> Vec<Diagnostic>;
    fn unknown_option_diagnostic(&self) -> &'static Message;
    fn unknown_did_you_mean_diagnostic(&self) -> &'static Message;
}

// Go: tsoptions/parsinghelpers.go:260 compilerOptionsParser
// PORT: the embedded Go `*core.CompilerOptions` is a mutable borrow.
pub struct CompilerOptionsParser<'a> {
    pub compiler_options: &'a mut CompilerOptions,
    /// `None` (Go nil): a `${configDir}` goes to the options as it is.
    pub unresolved_paths: Option<&'a mut UnresolvedCompilerOptionPaths>,
}

impl OptionParser for CompilerOptionsParser<'_> {
    // Go: tsoptions/parsinghelpers.go:265 (*compilerOptionsParser).ParseOption
    fn parse_option(&mut self, key: &str, value: CompilerOptionsValue) -> Vec<Diagnostic> {
        if let Some(unresolved_paths) = &mut self.unresolved_paths
            && compiler_option_contains_config_dir_template(key, &value)
        {
            unresolved_paths.insert(key.to_string(), value);
            return Vec::new();
        }
        parse_compiler_options(key, value, self.compiler_options)
    }

    // Go: tsoptions/parsinghelpers.go:298 (*compilerOptionsParser).UnknownOptionDiagnostic
    fn unknown_option_diagnostic(&self) -> &'static Message {
        extra_key_diagnostics("compilerOptions").expect("known key")
    }

    // Go: tsoptions/parsinghelpers.go:302 (*compilerOptionsParser).UnknownDidYouMeanDiagnostic
    fn unknown_did_you_mean_diagnostic(&self) -> &'static Message {
        extra_key_did_you_mean_diagnostics("compilerOptions").expect("known key")
    }
}

// Go: tsoptions/parsinghelpers.go:273 unresolvedCompilerOptionPaths
/// The path options with a `${configDir}`, by option name, until the config
/// that is parsed is known. An option that a config extends is replaced here
/// or in the `CompilerOptions`, never in both.
pub type UnresolvedCompilerOptionPaths = IndexMap<String, CompilerOptionsValue>;

// Go: tsoptions/parsinghelpers.go:275 compilerOptionContainsConfigDirTemplate
fn compiler_option_contains_config_dir_template(key: &str, value: &CompilerOptionsValue) -> bool {
    let Some(option) = COMMAND_LINE_COMPILER_OPTIONS_MAP.get(key) else {
        return false;
    };
    if option.kind == CommandLineOptionKind::LIST {
        return option
            .elements()
            .is_some_and(|element| element.is_file_path)
            && parse_string_array(value)
                .unwrap_or_default()
                .iter()
                .any(|path| starts_with_config_dir_template(path));
    }
    option.is_file_path
        && matches!(value, CompilerOptionsValue::String(path) if starts_with_config_dir_template(path))
}

// Go: tsoptions/parsinghelpers.go:306 typeAcquisitionParser
// PORT: the embedded Go `*core.TypeAcquisition` is a mutable borrow.
pub struct TypeAcquisitionParser<'a> {
    pub type_acquisition: &'a mut TypeAcquisition,
}

impl OptionParser for TypeAcquisitionParser<'_> {
    // Go: tsoptions/parsinghelpers.go:310 (*typeAcquisitionParser).ParseOption
    fn parse_option(&mut self, key: &str, value: CompilerOptionsValue) -> Vec<Diagnostic> {
        parse_type_acquisition(key, value, self.type_acquisition)
    }

    // Go: tsoptions/parsinghelpers.go:314 (*typeAcquisitionParser).UnknownOptionDiagnostic
    fn unknown_option_diagnostic(&self) -> &'static Message {
        extra_key_diagnostics("typeAcquisition").expect("known key")
    }

    // Go: tsoptions/parsinghelpers.go:318 (*typeAcquisitionParser).UnknownDidYouMeanDiagnostic
    fn unknown_did_you_mean_diagnostic(&self) -> &'static Message {
        extra_key_did_you_mean_diagnostics("typeAcquisition").expect("known key")
    }
}

// Go: tsoptions/parsinghelpers.go:322 buildOptionsParser
// PORT: ported next to `core.BuildOptions` in execute/build/command_line.rs.

// Go: tsoptions/parsinghelpers.go:338 ParseCompilerOptions
// PORT: Go `allOptions` can be nil; every Rust caller has options, so the
// nil check is dropped.
pub fn parse_compiler_options(
    key: &str,
    value: CompilerOptionsValue,
    all_options: &mut CompilerOptions,
) -> Vec<Diagnostic> {
    if value.is_nil() {
        return Vec::new();
    }
    parse_compiler_options_worker(key, &value, all_options);
    Vec::new()
}

// Go: tsoptions/options_generated.go:11 parseCompilerOptions (ts#64457 generates it)
// PORT: renamed, because the snake_case form of the Go name is the same as
// `ParseCompilerOptions`. Go `[]string` results go to `Option<Vec<String>>`
// fields, so an explicit empty list stays different from nil.
fn parse_compiler_options_worker(
    key: &str,
    value: &CompilerOptionsValue,
    all_options: &mut CompilerOptions,
) -> bool {
    let mut key = key;
    let option = COMMAND_LINE_COMPILER_OPTIONS_MAP.get(key);
    if let Some(option) = option {
        key = option.name;
    }
    match (key, value) {
        // The fields that do not have the parser of their type.
        ("lib", CompilerOptionsValue::StringList(lib)) => all_options.lib = Some(lib.clone()),
        // ts#64159 (options_generated.go:105, 208): tspath.ToSourceMapLocation,
        // slashes normalized, not rooted.
        ("mapRoot", _) => all_options.map_root = normalize_slashes(&parse_string(value)),
        ("sourceRoot", _) => all_options.source_root = normalize_slashes(&parse_string(value)),
        ("moduleDetectionKind", _) => all_options.module_detection.parse_value(value),
        ("plugins", _) => {
            // Effect-TS/tsgo patch 013: parse @effect/language-service plugin configuration.
            all_options.effect =
                crate::effect::etscore::parse_from_plugins(value).map(std::sync::Arc::new);
            // Native TypeScript does not load plugins; retain them only so tools can report the incompatibility.
            if let CompilerOptionsValue::NilList | CompilerOptionsValue::List(_) = value {
                all_options.plugins.parse_value(value);
            }
        }
        _ => {
            let Some(i) = OPTION_FIELD_NAMES
                .iter()
                .position(|names| names.json == key)
            else {
                // different than any key above
                return false;
            };
            option_fields(all_options)[i].parse_value(value);
        }
    }
    true
}

// Go: tsoptions/parsinghelpers.go:348 floatOrInt32ToFlag
// PORT: the part for a value that is not of the enum type (`option_fields.rs`
// has the Go `value.(T)`); the caller converts the int. Go `value.(float64)`
// panics on another type; so does this port. A JSON value of another type
// comes from a bad `.tsbuildinfo` (`"module": "x"`), and the panic has Go's
// runtime text.
pub(super) fn float_or_int32_to_flag(value: &CompilerOptionsValue) -> i32 {
    let go_type = match value {
        CompilerOptionsValue::Number(f) => return *f as i32,
        CompilerOptionsValue::Nil => "nil",
        CompilerOptionsValue::Bool(_) => "bool",
        CompilerOptionsValue::String(_) => "string",
        CompilerOptionsValue::List(_) | CompilerOptionsValue::NilList => "[]interface {}",
        CompilerOptionsValue::Map(_) | CompilerOptionsValue::GoMap(_) => "map[string]interface {}",
        _ => panic!("interface conversion: option value is not float64"),
    };
    go_panic(format!(
        "interface conversion: interface {{}} is {go_type}, not float64"
    ))
}

// Go: tsoptions/options_generated.go:322 ParseTypeAcquisition (ts#64457 generates it)
// PORT: Go `allOptions` can be nil; every Rust caller has one, so the nil
// check is dropped. Go `[]string` fields are `Vec<String>`.
pub fn parse_type_acquisition(
    key: &str,
    value: CompilerOptionsValue,
    all_options: &mut TypeAcquisition,
) -> Vec<Diagnostic> {
    if value.is_nil() {
        return Vec::new();
    }
    let value = &value;
    match key {
        "enable" => all_options.enable = parse_tristate(value),
        "include" => all_options.include = parse_string_array(value).unwrap_or_default(),
        "exclude" => all_options.exclude = parse_string_array(value).unwrap_or_default(),
        "disableFilenameBasedTypeAcquisition" => {
            all_options.disable_filename_based_type_acquisition = parse_tristate(value);
        }
        _ => {}
    }
    Vec::new()
}

// Go: tsoptions/options_generated.go:342 ParseBuildOptions (ts#64457 generates it)
// PORT: ported in execute/build/command_line.rs.

/// Effect-TS/tsgo patch 013 `mergeCompilerOptions` with the source config
/// path and base path: the standard merge, then the Effect plugin options
/// merge (`effect::configraw`). The standard merge leaves `effect` alone.
pub fn merge_compiler_options_with_paths<'a>(
    target_options: &'a mut CompilerOptions,
    source_options: Option<&CompilerOptions>,
    raw_source: Option<&IndexMap<String, CompilerOptionsValue>>,
    source_config_path: &str,
    base_path: &str,
) -> &'a mut CompilerOptions {
    let Some(source) = source_options else {
        return target_options;
    };
    merge_compiler_options(target_options, Some(source), raw_source);
    crate::effect::configraw::merge_effect_compiler_options(
        target_options,
        source,
        raw_source,
        source_config_path,
        base_path,
    );
    target_options
}

// Go: tsoptions/parsinghelpers.go:359 mergeCompilerOptions
// mergeCompilerOptions merges the source compiler options into the target compiler options
// with optional awareness of explicitly set null values in the raw JSON.
// Fields in the source options will overwrite the corresponding fields in the target options,
// including when they are explicitly set to null in the raw configuration (if rawSource is provided).
// PORT: Go loops over the struct fields by reflection. The Rust port loops
// over `option_fields`, in Go field order. Go `IsZero` is
// `== Default::default()`. Go `[]string` fields are `Option<Vec<String>>`,
// so `None` (nil) is zero and `Some(vec![])` (empty non-nil) is not, as in
// Go. Go `rawSource any` is the map it must
// hold to have an effect, so it is `Option<&IndexMap>`. The Go merge
// copies the `Paths` pointer, so a later in-place change of `paths` also
// changes the source options; the Rust clone does not share it.
pub fn merge_compiler_options<'a>(
    target_options: &'a mut CompilerOptions,
    source_options: Option<&CompilerOptions>,
    raw_source: Option<&IndexMap<String, CompilerOptionsValue>>,
) -> &'a mut CompilerOptions {
    let Some(source_options) = source_options else {
        return target_options;
    };

    // Collect explicitly null field names from raw JSON
    let mut explicit_null_fields: FxHashSet<String> = FxHashSet::default();
    if let Some(raw_map) = raw_source {
        // Options are nested under "compilerOptions" in both tsconfig.json and wrapped command line options
        if let Some(CompilerOptionsValue::Map(compiler_options_map)) =
            raw_map.get("compilerOptions")
        {
            for (key, value) in compiler_options_map {
                if value.is_nil() {
                    explicit_null_fields.insert(key.clone());
                }
            }
        }
    }

    // Do the merge, handling explicit nulls during the normal merge
    let mut source_options = source_options.clone();
    let fields = option_fields(target_options)
        .into_iter()
        .zip(option_fields(&mut source_options));
    for (names, (target, source)) in OPTION_FIELD_NAMES.iter().zip(fields) {
        // Get the JSON field name for this struct field and check if it's explicitly null
        if explicit_null_fields.contains(names.json) {
            target.set_zero();
        } else {
            // Normal merge behavior: copy non-zero fields
            target.merge(source);
        }
    }

    target_options
}

// Go: tsoptions/parsinghelpers.go:409 convertToOptionsWithAbsolutePaths
// PORT: Go changes the map through its pointer and returns it. The Rust
// port takes the map by value and returns it.
pub fn convert_to_options_with_absolute_paths(
    options_base: Option<IndexMap<String, CompilerOptionsValue>>,
    option_map: &CommandLineOptionNameMap,
    cwd: &str,
) -> Option<IndexMap<String, CompilerOptionsValue>> {
    // !!! convert to options with absolute paths was previously done with `CompilerOptions` object, but for ease of implementation, we do it pre-conversion.
    // !!! Revisit this choice if/when refactoring when conversion is done in tsconfig parsing
    let mut options_base = options_base?;
    for (o, v) in options_base.iter_mut() {
        let (result, ok) = convert_option_to_absolute_path(o, v, option_map, cwd);
        if ok {
            *v = result;
        }
    }
    Some(options_base)
}

// Go: tsoptions/parsinghelpers.go:424 ConvertOptionToAbsolutePath
pub fn convert_option_to_absolute_path(
    o: &str,
    v: &CompilerOptionsValue,
    option_map: &CommandLineOptionNameMap,
    cwd: &str,
) -> (CompilerOptionsValue, bool) {
    let Some(option) = option_map.get(o) else {
        return (CompilerOptionsValue::Nil, false);
    };
    if option.kind == CommandLineOptionKind::LIST {
        // PORT: Go `option.Elements()` is never nil for a list option.
        if option
            .elements()
            .expect("list option has elements")
            .is_file_path
        {
            if let CompilerOptionsValue::StringList(arr) = v {
                return (
                    CompilerOptionsValue::StringList(
                        arr.iter()
                            .map(|item| get_normalized_absolute_path(item, cwd))
                            .collect(),
                    ),
                    true,
                );
            }
            if let CompilerOptionsValue::List(arr) = v {
                return (
                    CompilerOptionsValue::List(
                        arr.iter()
                            .map(|item| {
                                if let CompilerOptionsValue::String(s) = item {
                                    return CompilerOptionsValue::String(
                                        get_normalized_absolute_path(s, cwd),
                                    );
                                }
                                item.clone()
                            })
                            .collect(),
                    ),
                    true,
                );
            }
            // Go `core.Map` keeps a nil `[]any` nil.
            if let CompilerOptionsValue::NilList = v {
                return (CompilerOptionsValue::NilList, true);
            }
        }
    } else if option.is_file_path {
        if let CompilerOptionsValue::String(value) = v {
            return (
                CompilerOptionsValue::String(get_normalized_absolute_path(value, cwd)),
                true,
            );
        }
    }
    (CompilerOptionsValue::Nil, false)
}

// Go: tsoptions/rawcompileroptions.go:67 RawCompilerOptions.Finalize (ts#64159, ts#64843)
/// Compiler options from raw JSON values (the API's `compilerOptions`), with
/// each file system path option rooted against `base_path` (a
/// `${configDir}` prefix is replaced by it). Only exact option names and the
/// internal `configFilePath`, `pathsBasePath`, `allowNonTsExtensions` and
/// `suppressOutputPathCheck` are read; other keys are dropped.
/// PORT: Go `RawCompilerOptions` keeps the JSON values in an ordered map;
/// here the caller converts them to `CompilerOptionsValue`. The option path
/// kinds that Go roots (File, Directory, FileOrDirectory) are the
/// `is_file_path` options (see `tests::option_path_kinds`). Go returns no
/// diagnostics.
pub fn finalize_raw_compiler_options(
    raw: &IndexMap<String, CompilerOptionsValue>,
    base_path: &str,
) -> CompilerOptions {
    let mut options = CompilerOptions::default();
    let root = |path: &str| {
        if starts_with_config_dir_template(path) {
            get_substituted_path_with_config_dir_template(path, base_path)
        } else {
            get_normalized_absolute_path(path, base_path)
        }
    };
    for (key, value) in raw {
        let option = COMMAND_LINE_COMPILER_OPTIONS_MAP.get(key);
        if option.is_some_and(|option| key != option.name) {
            continue;
        }
        let rooted = match option {
            Some(option) if option.kind == CommandLineOptionKind::LIST => option
                .elements()
                .is_some_and(|element| element.is_file_path),
            Some(option) => option.is_file_path,
            None if key == "configFilePath" => true,
            // ts#64843: a directory path (Go CommandLineOptionPathKindDirectory).
            None if key == "pathsBasePath" => true,
            None if key == "allowNonTsExtensions" || key == "suppressOutputPathCheck" => false,
            None => continue,
        };
        let value = if !rooted {
            value.clone()
        } else if option.is_some_and(|option| option.kind == CommandLineOptionKind::LIST) {
            // Go `core.Map(ParseStringArray(value), ...)`.
            match parse_string_array(value) {
                Some(paths) => CompilerOptionsValue::List(
                    paths
                        .iter()
                        .map(|path| CompilerOptionsValue::String(root(path)))
                        .collect(),
                ),
                None => CompilerOptionsValue::NilList,
            }
        } else {
            match value {
                CompilerOptionsValue::String(path) if !path.is_empty() => {
                    CompilerOptionsValue::String(root(path))
                }
                _ => value.clone(),
            }
        };
        parse_compiler_options(key, value, &mut options);
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    // Go: tsoptions/rawcompileroptions_test.go:14 TestRawCompilerOptionsFinalizePaths (ts#64159, ts#64843)
    // PORT: the JSON is given as `CompilerOptionsValue`s in the same order.
    #[test]
    fn finalize_raw_compiler_options_paths() {
        let string = |s: &str| CompilerOptionsValue::String(s.to_string());
        let mut paths = IndexMap::default();
        paths.insert(
            "*a".to_string(),
            CompilerOptionsValue::List(vec![string("first/*")]),
        );
        paths.insert(
            "*".to_string(),
            CompilerOptionsValue::List(vec![string("fallback/*")]),
        );
        let mut raw = IndexMap::default();
        for (key, value) in [
            ("outDir", string("dist")),
            (
                "rootDirs",
                CompilerOptionsValue::List(vec![string("src"), string("${configDir}/generated")]),
            ),
            ("tsBuildInfoFile", string("cache/build.tsbuildinfo")),
            ("sourceRoot", string("sources\\mapped")),
            ("paths", CompilerOptionsValue::Map(paths)),
            ("allowNonTsExtensions", CompilerOptionsValue::Bool(true)),
            ("suppressOutputPathCheck", CompilerOptionsValue::Bool(true)),
            ("configFilePath", string("")),
            ("pathsBasePath", string("config")),
            ("NoImplicitAny", CompilerOptionsValue::Bool(true)),
        ] {
            raw.insert(key.to_string(), value);
        }

        let options = finalize_raw_compiler_options(&raw, "/project");
        assert_eq!(options.out_dir, "/project/dist");
        assert_eq!(
            options.root_dirs,
            Some(vec![
                "/project/src".to_string(),
                "/project/generated".to_string()
            ])
        );
        assert_eq!(
            options.ts_build_info_file,
            "/project/cache/build.tsbuildinfo"
        );
        assert_eq!(options.source_root, "sources/mapped");
        let paths = options.paths.as_ref().expect("paths");
        assert_eq!(
            paths.keys().map(String::as_str).collect::<Vec<_>>(),
            ["*a", "*"]
        );
        assert_eq!(paths.get("*a"), Some(&Some(vec!["first/*".to_string()])));
        assert_eq!(options.allow_non_ts_extensions, Tristate::True);
        assert_eq!(options.suppress_output_path_check, Tristate::True);
        assert_eq!(options.config_file_path, "");
        assert_eq!(options.paths_base_path, "/project/config");
        assert_eq!(options.no_implicit_any, Tristate::Unknown);
    }

    // Go: tsoptions/decls_test.go:72 TestCommandLineOptionPathKinds (ts#64159)
    // PORT: the port keeps N's `is_file_path` flag. Go roots the File,
    // Directory and FileOrDirectory kinds, which are the `is_file_path`
    // options; "sourceRoot" and "mapRoot" (SourceMapLocation) are not rooted.
    #[test]
    fn option_path_kinds() {
        let mut expected: Vec<&str> = vec![
            "baseUrl",
            "declarationDir",
            "generateCpuProfile",
            "generateTrace",
            "outDir",
            "outFile",
            "pprofDir",
            "project",
            "rootDir",
            "tsBuildInfoFile",
        ];
        let mut errors = Vec::new();
        for option in OPTIONS_DECLARATIONS.iter() {
            match expected.iter().position(|name| *name == option.name) {
                Some(index) => {
                    if !option.is_file_path {
                        errors.push(format!("{} is not a file path", option.name));
                    }
                    expected.remove(index);
                }
                None => {
                    if option.is_file_path {
                        errors.push(format!("{} has unexpected path kind", option.name));
                    }
                }
            }
        }
        for name in expected {
            errors.push(format!("{name} was not found in option declarations"));
        }
        for name in ["rootDirs", "typeRoots"] {
            let option = COMPILER_NAME_MAP.get_option_declaration_from_name(name, false);
            if !option
                .and_then(|option| option.elements())
                .is_some_and(|element| element.is_file_path)
            {
                errors.push(format!("{name} element is not classified as a directory"));
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    // Go keeps an explicit `[]` as a non-nil slice, so it overrides the
    // extended config in `mergeCompilerOptions`.
    #[test]
    fn empty_string_array_overrides_extended_config() {
        let mut target = CompilerOptions {
            custom_conditions: Some(vec!["@tanstack/custom-condition".to_string()]),
            types: Some(vec!["node".to_string()]),
            ..Default::default()
        };
        let mut source = CompilerOptions::default();
        let empty = CompilerOptionsValue::List(Vec::new());
        parse_compiler_options_worker("customConditions", &empty, &mut source);
        parse_compiler_options_worker("types", &empty, &mut source);
        merge_compiler_options(&mut target, Some(&source), None);
        assert_eq!(target.custom_conditions, Some(Vec::new()));
        assert_eq!(target.types, Some(Vec::new()));
        assert_eq!(target.root_dirs, None);
    }

    // Go keeps a nil `[]any` nil. An array of nulls and a null list option
    // leave the option unset, so the extended config keeps its value.
    #[test]
    fn nil_list_leaves_list_options_unset() {
        use crate::frontend::tsoptions::{
            COMPILER_NAME_MAP, convert_json_option_of_list_type, parse_config_file_text_to_json,
        };
        let (json, errors) = parse_config_file_text_to_json(
            "/tsconfig.json",
            Path::from("/tsconfig.json"),
            r#"{"types": [null, null], "lib": []}"#,
        );
        assert!(errors.is_empty());
        let CompilerOptionsValue::Map(json) = json else {
            panic!("tsconfig JSON is an object");
        };
        assert_eq!(json["types"], CompilerOptionsValue::NilList);
        assert_eq!(json["lib"], CompilerOptionsValue::List(Vec::new()));

        let plugins = COMPILER_NAME_MAP.get("plugins").expect("plugins option");
        let (null_plugins, errors) = convert_json_option_of_list_type(
            plugins,
            CompilerOptionsValue::Nil,
            "/",
            Node::NIL,
            Node::NIL,
            Node::NIL,
        );
        assert!(errors.is_empty());
        assert_eq!(null_plugins, CompilerOptionsValue::NilList);

        let mut source = CompilerOptions::default();
        parse_compiler_options_worker("types", &json["types"], &mut source);
        parse_compiler_options_worker("lib", &json["lib"], &mut source);
        parse_compiler_options_worker("plugins", &null_plugins, &mut source);
        assert_eq!(source.types, None);
        assert_eq!(source.lib, Some(Vec::new()));
        assert_eq!(source.plugins, None);

        let mut target = CompilerOptions {
            types: Some(vec!["node".to_string()]),
            ..Default::default()
        };
        merge_compiler_options(&mut target, Some(&source), None);
        assert_eq!(target.types, Some(vec!["node".to_string()]));
    }
}
