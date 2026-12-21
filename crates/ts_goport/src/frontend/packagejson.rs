//! Port of packagejson/jsonvalue.go, expected.go, exportsorimports.go,
//! validated.go, packagejson.go and cache.go.
//!
//! PORT: Go decodes package.json with JSON v2 reflection. Here each Go type
//! implements `UnmarshalerFrom` (see `json.rs`) with the same v2 semantics:
//! - `Parse` sets `AllowDuplicateNames(true)`, so for a duplicate member the
//!   field is decoded again into the same Go value (the last one wins, with
//!   the Go merge quirks kept: `Expected.Valid` is never reset, and a scalar
//!   `JSONValue` of a different JSON kind is a fatal error).
//! - Every v2 error is fatal. `Parse` then returns zero `Fields` and the
//!   error. The resolver stores such a file with `Parseable == false` and
//!   empty fields, so an invalid file acts like a file with no fields.
//! - Go `any` in `JSONValue.Value` is the `JsonAny` enum.
//! - Go `*collections.OrderedMap` is `Arc<IndexMap>`. Go slices and pointers
//!   share their data on copy, so `Arc` keeps that.

use crate::diagnostics::Message;
use crate::frontend::json_shape::{Custom, Json};
use crate::frontend::module::cache::{SharedMap, key_hash};
use crate::frontend::prelude::*;
use crate::switch::OfThreads;
use goport_cell::once::{LazyLock, OnceLock};
use goport_util::json_struct;

// ---------------------------------------------------------------------------
// jsonvalue.go
// ---------------------------------------------------------------------------

// Go: jsonvalue.go:10 JSONValueType
// PORT: a newtype with associated consts so it works in `match` patterns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JSONValueType(pub i8);

impl JSONValueType {
    pub const NOT_PRESENT: JSONValueType = JSONValueType(0);
    pub const NULL: JSONValueType = JSONValueType(1);
    pub const STRING: JSONValueType = JSONValueType(2);
    pub const NUMBER: JSONValueType = JSONValueType(3);
    pub const BOOLEAN: JSONValueType = JSONValueType(4);
    pub const ARRAY: JSONValueType = JSONValueType(5);
    pub const OBJECT: JSONValueType = JSONValueType(6);

    // Go: jsonvalue.go:22 String
    #[must_use]
    pub fn string(self) -> String {
        match self {
            JSONValueType::NULL => "null".to_string(),
            JSONValueType::STRING => "string".to_string(),
            JSONValueType::NUMBER => "number".to_string(),
            JSONValueType::BOOLEAN => "boolean".to_string(),
            JSONValueType::ARRAY => "array".to_string(),
            JSONValueType::OBJECT => "object".to_string(),
            JSONValueType(t) => format!("unknown({t})"),
        }
    }
}

// PORT: Go `fmt.Stringer`, so `args!` can format the type.
impl std::fmt::Display for JSONValueType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.string())
    }
}

/// Go `any` stored in `JSONValue.Value`.
/// PORT: `Array` and `Object` hold `[]JSONValue` and
/// `*OrderedMap[string, JSONValue]`. `ExportsArray` and `ExportsObject` hold
/// the `ExportsOrImports` forms that `unmarshalJSONValueV2[ExportsOrImports]`
/// stores.
#[derive(Clone, Debug, Default)]
pub enum JsonAny {
    #[default]
    Nil,
    String(String),
    Number(f64),
    Bool(bool),
    Array(Arc<Vec<JSONValue>>),
    Object(Arc<IndexMap<String, JSONValue>>),
    ExportsArray(Arc<Vec<ExportsOrImports>>),
    ExportsObject(Arc<IndexMap<String, ExportsOrImports>>),
}

// Go: jsonvalue.go:41 JSONValue
#[derive(Clone, Debug, Default)]
pub struct JSONValue {
    pub type_: JSONValueType,
    pub value: JsonAny,
}

impl JSONValue {
    // Go: jsonvalue.go:46 IsPresent
    #[must_use]
    pub fn is_present(&self) -> bool {
        self.type_ != JSONValueType::NOT_PRESENT
    }

    // Go: jsonvalue.go:50 IsFalsy
    #[must_use]
    pub fn is_falsy(&self) -> bool {
        match self.type_ {
            JSONValueType::NOT_PRESENT | JSONValueType::NULL => true,
            JSONValueType::STRING => matches!(&self.value, JsonAny::String(s) if s.is_empty()),
            // ts#65474: Go compares with `float64(0)`, so -0 is falsy too.
            JSONValueType::NUMBER => matches!(self.value, JsonAny::Number(number) if number == 0.0),
            JSONValueType::BOOLEAN => match &self.value {
                JsonAny::Bool(b) => !b,
                _ => panic!("interface conversion: interface {{}} is not bool"),
            },
            _ => false,
        }
    }

    // Go: jsonvalue.go:65 AsObject
    #[must_use]
    pub fn as_object(&self) -> &IndexMap<String, JSONValue> {
        if self.type_ != JSONValueType::OBJECT {
            panic!("expected object, got {}", self.type_.string());
        }
        match &self.value {
            JsonAny::Object(o) => o,
            _ => panic!("interface conversion: value is not *OrderedMap[string, JSONValue]"),
        }
    }

    // Go: jsonvalue.go:72 AsArray
    #[must_use]
    pub fn as_array(&self) -> &[JSONValue] {
        if self.type_ != JSONValueType::ARRAY {
            panic!("expected array, got {}", self.type_.string());
        }
        match &self.value {
            JsonAny::Array(a) => a,
            _ => panic!("interface conversion: value is not []JSONValue"),
        }
    }

    // Go: jsonvalue.go:79 AsString
    #[must_use]
    pub fn as_string(&self) -> &str {
        if self.type_ != JSONValueType::STRING {
            panic!("expected string, got {}", self.type_.string());
        }
        match &self.value {
            JsonAny::String(s) => s,
            _ => panic!("interface conversion: value is not string"),
        }
    }
}

// Go: jsonvalue.go:88 UnmarshalJSONFrom
impl Custom<Json> for JSONValue {
    const NAME: &'static str = "packagejson.JSONValue";

    fn write(&self, _enc: &mut String) -> Result<(), JsonError> {
        unreachable!("package.json is only read")
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        self.unmarshal_json_value_from(dec, false)
    }
}
goport_cell::shape_custom!(Json, JSONValue);

impl JSONValue {
    // Go: jsonvalue.go:92 (*JSONValue).unmarshalJSONValueFrom (ts#63902)
    // PORT: Go has a type parameter for the elements: `ExportsOrImports` when
    // `exports` is set, else `JSONValue`.
    fn unmarshal_json_value_from(
        &mut self,
        dec: &mut JsonDecoder<'_>,
        exports: bool,
    ) -> Result<(), JsonError> {
        fn read<T: UnmarshalerFrom + Default>(
            dec: &mut JsonDecoder<'_>,
            wrap: fn(Arc<T>) -> JsonAny,
        ) -> Result<JsonAny, JsonError> {
            let mut v = T::default();
            json_unmarshal_decode(dec, &mut v)?;
            Ok(wrap(Arc::new(v)))
        }
        let v = self;
        match dec.peek_kind() {
            b'n' => {
                // json.Null.Kind()
                dec.read_token()?;
                v.value = JsonAny::Nil;
                v.type_ = JSONValueType::NULL;
            }
            b'"' => {
                v.type_ = JSONValueType::STRING;
                unmarshal_any(dec, &mut v.value)?;
            }
            b'[' => {
                let value = match exports {
                    true => read(dec, JsonAny::ExportsArray),
                    false => read(dec, JsonAny::Array),
                };
                v.value = value?;
                v.type_ = JSONValueType::ARRAY;
            }
            b'{' => {
                let value = match exports {
                    true => read(dec, JsonAny::ExportsObject),
                    false => read(dec, JsonAny::Object),
                };
                v.value = value?;
                v.type_ = JSONValueType::OBJECT;
            }
            b't' | b'f' => {
                // json.True.Kind(), json.False.Kind()
                v.type_ = JSONValueType::BOOLEAN;
                unmarshal_any(dec, &mut v.value)?;
            }
            _ => {
                v.type_ = JSONValueType::NUMBER;
                unmarshal_any(dec, &mut v.value)?;
            }
        }
        Ok(())
    }
}

// PORT: the JSON v2 interface arshaler for `json.UnmarshalDecode(dec, &v.Value)`
// with `v.Value` of type `any`. `unmarshalJSONValueV2` handles null, objects
// and arrays itself, so only scalars reach here. A nil value picks the Go
// type from the JSON kind. A non-nil value (from an earlier duplicate
// member) keeps its Go type, so a different JSON kind is an error.
fn unmarshal_any(dec: &mut JsonDecoder<'_>, value: &mut JsonAny) -> Result<(), JsonError> {
    if dec.peek_kind() == b'n' {
        dec.read_token()?;
        *value = JsonAny::Nil;
        return Ok(());
    }
    match value {
        JsonAny::Nil => match dec.peek_kind() {
            b't' | b'f' => {
                let mut b = false;
                let err = b.unmarshal_json_from(dec);
                *value = JsonAny::Bool(b);
                err
            }
            b'"' => {
                let mut s = String::new();
                let err = s.unmarshal_json_from(dec);
                *value = JsonAny::String(s);
                err
            }
            b'0' => {
                let mut n = 0.0;
                let err = n.unmarshal_json_from(dec);
                *value = JsonAny::Number(n);
                err
            }
            b'{' | b'[' => unreachable!("unmarshalJSONValueV2 decodes objects and arrays itself"),
            _ => {
                // An invalid kind: ReadValue reports the syntax error.
                dec.read_value()?;
                Err(JsonError::new("invalid JSON value"))
            }
        },
        JsonAny::String(s) => s.unmarshal_json_from(dec),
        JsonAny::Bool(b) => b.unmarshal_json_from(dec),
        JsonAny::Number(n) => n.unmarshal_json_from(dec),
        JsonAny::Array(_)
        | JsonAny::ExportsArray(_)
        | JsonAny::Object(_)
        | JsonAny::ExportsObject(_) => {
            // The slice arshaler and `OrderedMap.UnmarshalJSONFrom` both
            // reject a scalar after they consume it.
            dec.skip_value()?;
            Err(JsonError::new(
                "cannot unmarshal JSON scalar into existing array or object",
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// expected.go
// ---------------------------------------------------------------------------

/// The Go `reflect.Kind` of `T` in `Expected[T].ExpectedJSONType`.
/// PORT: a trait in place of reflection.
pub trait ExpectedJsonKind {
    const JSON_TYPE: &'static str;
}

impl ExpectedJsonKind for String {
    const JSON_TYPE: &'static str = "string";
}
impl ExpectedJsonKind for bool {
    const JSON_TYPE: &'static str = "boolean";
}
impl<T> ExpectedJsonKind for Vec<T> {
    const JSON_TYPE: &'static str = "array";
}
impl<V> ExpectedJsonKind for FxHashMap<String, V> {
    const JSON_TYPE: &'static str = "object";
}
impl ExpectedJsonKind for i32 {
    const JSON_TYPE: &'static str = "number";
}
impl ExpectedJsonKind for i64 {
    const JSON_TYPE: &'static str = "number";
}
impl ExpectedJsonKind for u32 {
    const JSON_TYPE: &'static str = "number";
}
impl ExpectedJsonKind for u64 {
    const JSON_TYPE: &'static str = "number";
}
// Go `reflect.Float64` falls to the "unknown" default.
impl ExpectedJsonKind for f64 {
    const JSON_TYPE: &'static str = "unknown";
}

// Go: expected.go:9 Expected
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expected<T> {
    // PORT: Go `string`; every value is a literal.
    actual_json_type: &'static str,
    pub null: bool,
    pub valid: bool,
    pub value: T,
}

impl<T: UnmarshalerFrom + ExpectedJsonKind + Default + Clone> Expected<T> {
    // Go: expected.go:16 UnmarshalJSON
    // PORT: never fails, like Go. `data` is one complete JSON value.
    pub fn unmarshal_json(&mut self, data: &[u8]) {
        if data == b"null" {
            *self = Expected {
                null: true,
                actual_json_type: "null",
                valid: false,
                value: T::default(),
            };
            return;
        }
        if json_unmarshal(data, &mut self.value, &[]).is_ok() {
            self.valid = true;
        }
        self.actual_json_type = match data[0] {
            b'"' => "string",
            b't' | b'f' => "boolean",
            b'[' => "array",
            b'{' => "object",
            _ => "number",
        };
    }

    // Go: expected.go:39 IsPresent
    #[must_use]
    pub fn is_present(&self) -> bool {
        !self.actual_json_type.is_empty()
    }

    // Go: expected.go:43 GetValue
    #[must_use]
    pub fn get_value(&self) -> (T, bool) {
        (self.value.clone(), self.valid)
    }

    // Go: expected.go:47 IsValid
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    // Go: expected.go:51 ExpectedJSONType
    #[must_use]
    pub fn expected_json_type(&self) -> &'static str {
        T::JSON_TYPE
    }

    // Go: expected.go:69 ActualJSONType
    #[must_use]
    pub fn actual_json_type(&self) -> &'static str {
        self.actual_json_type
    }
}

// PORT: JSON v2 calls a v1 `UnmarshalJSON` method with the raw bytes of the
// next value.
impl<T: UnmarshalerFrom + ExpectedJsonKind + Default + Clone> Custom<Json> for Expected<T> {
    const NAME: &'static str = "packagejson.Expected";

    fn write(&self, _enc: &mut String) -> Result<(), JsonError> {
        unreachable!("package.json is only read")
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = dec.read_value()?;
        self.unmarshal_json(data);
        Ok(())
    }
}
goport_cell::shape_custom!(Json, {T: UnmarshalerFrom + ExpectedJsonKind + Default + Clone} Expected<T>);

// Go: expected.go:73 ExpectedOf
#[must_use]
pub fn expected_of<T: ExpectedJsonKind>(value: T) -> Expected<T> {
    Expected {
        value,
        valid: true,
        actual_json_type: T::JSON_TYPE,
        null: false,
    }
}

// ---------------------------------------------------------------------------
// exportsorimports.go
// ---------------------------------------------------------------------------

// Go: exportsorimports.go:8 objectKind
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ObjectKind {
    #[default]
    Unknown,
    Subpaths,
    Conditions,
    Imports,
    Invalid,
}

// Go: exportsorimports.go:18 ExportsOrImports
// PORT: Go embeds `JSONValue`. It is the `json_value` field plus `Deref`.
#[derive(Clone, Debug, Default)]
pub struct ExportsOrImports {
    pub json_value: JSONValue,
    object_kind: ObjectKind,
}

impl std::ops::Deref for ExportsOrImports {
    type Target = JSONValue;
    fn deref(&self) -> &JSONValue {
        &self.json_value
    }
}

// Go: exportsorimports.go:25 UnmarshalJSONFrom
impl Custom<Json> for ExportsOrImports {
    const NAME: &'static str = "packagejson.ExportsOrImports";

    fn write(&self, _enc: &mut String) -> Result<(), JsonError> {
        unreachable!("package.json is only read")
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        self.json_value.unmarshal_json_value_from(dec, true)
    }
}
goport_cell::shape_custom!(Json, ExportsOrImports);

impl ExportsOrImports {
    // Go: exportsorimports.go:29 AsObject
    #[must_use]
    pub fn as_object(&self) -> &IndexMap<String, ExportsOrImports> {
        if self.json_value.type_ != JSONValueType::OBJECT {
            panic!("expected object");
        }
        match &self.json_value.value {
            JsonAny::ExportsObject(o) => o,
            _ => panic!("interface conversion: value is not *OrderedMap[string, ExportsOrImports]"),
        }
    }

    // Go: exportsorimports.go:36 AsArray
    #[must_use]
    pub fn as_array(&self) -> &[ExportsOrImports] {
        if self.json_value.type_ != JSONValueType::ARRAY {
            panic!("expected array");
        }
        match &self.json_value.value {
            JsonAny::ExportsArray(a) => a,
            _ => panic!("interface conversion: value is not []ExportsOrImports"),
        }
    }

    // PORT: Go `IsSubpaths`, `IsImports` and `IsConditions` have value
    // receivers, so `initObjectKind` runs on a copy and the result is never
    // cached. This helper does the same on a local copy.
    fn object_kind_of_copy(&self) -> ObjectKind {
        let mut e = self.clone();
        e.init_object_kind();
        e.object_kind
    }

    // Go: exportsorimports.go:43 IsSubpaths
    #[must_use]
    pub fn is_subpaths(&self) -> bool {
        self.object_kind_of_copy() == ObjectKind::Subpaths
    }

    // Go: exportsorimports.go:48 IsImports
    #[must_use]
    pub fn is_imports(&self) -> bool {
        self.object_kind_of_copy() == ObjectKind::Imports
    }

    // Go: exportsorimports.go:53 IsConditions
    #[must_use]
    pub fn is_conditions(&self) -> bool {
        self.object_kind_of_copy() == ObjectKind::Conditions
    }

    // Go: exportsorimports.go:58 initObjectKind
    fn init_object_kind(&mut self) {
        if self.object_kind == ObjectKind::Unknown && self.json_value.type_ == JSONValueType::OBJECT
        {
            let obj = self.as_object();
            if !obj.is_empty() {
                let (mut seen_dot, mut seen_hash, mut seen_other) = (false, false, false);
                for k in obj.keys() {
                    if let Some(&c) = k.as_bytes().first() {
                        seen_dot = seen_dot || c == b'.';
                        seen_hash = seen_hash || c == b'#';
                        seen_other = seen_other || (c != b'.' && c != b'#');
                        if seen_other && (seen_dot || seen_hash) {
                            self.object_kind = ObjectKind::Invalid;
                            return;
                        }
                    }
                }
                if seen_dot {
                    self.object_kind = ObjectKind::Subpaths;
                    return;
                }
                if seen_hash {
                    self.object_kind = ObjectKind::Imports;
                    return;
                }
            }
            self.object_kind = ObjectKind::Conditions;
        }
    }
}

// ---------------------------------------------------------------------------
// validated.go
// ---------------------------------------------------------------------------

// Go: validated.go:3 TypeValidatedField
pub trait TypeValidatedField {
    fn is_present(&self) -> bool;
    fn is_valid(&self) -> bool;
    fn expected_json_type(&self) -> &'static str;
    fn actual_json_type(&self) -> &'static str;
}

impl<T: UnmarshalerFrom + ExpectedJsonKind + Default + Clone> TypeValidatedField for Expected<T> {
    fn is_present(&self) -> bool {
        Expected::is_present(self)
    }
    fn is_valid(&self) -> bool {
        Expected::is_valid(self)
    }
    fn expected_json_type(&self) -> &'static str {
        Expected::expected_json_type(self)
    }
    fn actual_json_type(&self) -> &'static str {
        Expected::actual_json_type(self)
    }
}

// ---------------------------------------------------------------------------
// packagejson.go
// ---------------------------------------------------------------------------

// Go: packagejson.go:8 HeaderFields
#[derive(Clone, Debug, Default)]
pub struct HeaderFields {
    pub name: Expected<String>,
    pub version: Expected<String>,
    pub type_: Expected<String>,
}

// Go: packagejson.go:14 PathFields
#[derive(Clone, Debug, Default)]
pub struct PathFields {
    pub ts_config: Expected<String>,
    pub main: Expected<String>,
    pub types: Expected<String>,
    pub typings: Expected<String>,
    pub types_versions: JSONValue,
    pub imports: ExportsOrImports,
    pub exports: ExportsOrImports,
}

// Go: packagejson.go:24 DependencyFields
#[derive(Clone, Debug, Default)]
pub struct DependencyFields {
    pub dependencies: Expected<FxHashMap<String, String>>,
    pub dev_dependencies: Expected<FxHashMap<String, String>>,
    pub peer_dependencies: Expected<FxHashMap<String, String>>,
    pub optional_dependencies: Expected<FxHashMap<String, String>>,
}

impl DependencyFields {
    // Go: packagejson.go:34 HasDependency
    // HasDependency returns true if the package.json has a dependency with the given name
    // under any of the dependency fields (dependencies, devDependencies, peerDependencies,
    // optionalDependencies).
    #[must_use]
    pub fn has_dependency(&self, name: &str) -> bool {
        if self.dependencies.valid && self.dependencies.value.contains_key(name) {
            return true;
        }
        if self.dev_dependencies.valid && self.dev_dependencies.value.contains_key(name) {
            return true;
        }
        if self.peer_dependencies.valid && self.peer_dependencies.value.contains_key(name) {
            return true;
        }
        if self.optional_dependencies.valid && self.optional_dependencies.value.contains_key(name) {
            return true;
        }
        false
    }

    // Go: packagejson.go:58 RangeDependencies
    // PORT: Go map iteration order is random; `FxHashMap` order is arbitrary.
    pub fn range_dependencies(&self, mut f: impl FnMut(&str, &str, &str) -> bool) {
        let fields = [
            (&self.dependencies, "dependencies"),
            (&self.dev_dependencies, "devDependencies"),
            (&self.peer_dependencies, "peerDependencies"),
            (&self.optional_dependencies, "optionalDependencies"),
        ];
        for (field, field_name) in fields {
            if field.valid {
                for (name, version) in &field.value {
                    if !f(name, version, field_name) {
                        return;
                    }
                }
            }
        }
    }

    // Go: packagejson.go:89 GetRuntimeDependencyNames
    // PORT: Go ignores `ok`, so a map that failed validation part way still
    // counts. `collections.Set` is `FxHashSet`.
    #[must_use]
    pub fn get_runtime_dependency_names(&self) -> FxHashSet<String> {
        let deps = &self.dependencies.value;
        let peer_deps = &self.peer_dependencies.value;
        let opt_deps = &self.optional_dependencies.value;
        let count = deps.len() + peer_deps.len() + opt_deps.len();
        let mut names = FxHashSet::default();
        names.reserve(count);
        for name in deps.keys() {
            names.insert(name.clone());
        }
        for name in peer_deps.keys() {
            names.insert(name.clone());
        }
        for name in opt_deps.keys() {
            names.insert(name.clone());
        }
        names
    }
}

// Go: packagejson.go:110 Fields
// PORT: Go embeds the three field groups. They are nested fields here, and
// the promoted `DependencyFields` methods forward below.
#[derive(Clone, Debug, Default)]
pub struct Fields {
    pub header_fields: HeaderFields,
    pub path_fields: PathFields,
    pub dependency_fields: DependencyFields,
    // tsgo#4712. json:"-": only `parse` sets it, from
    // "typescript.contentMapper".
    pub content_mapper: Expected<ContentMapperFields>,
}

// Go: packagejson.go:117 ContentMapperFields (tsgo#4712, ts#64581)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContentMapperFields {
    pub extensions: Expected<Vec<String>>,
    pub exec: Expected<Vec<String>>,
    pub compiler_options: Expected<Vec<String>>,
    pub dynamic_config: Expected<bool>,
    pub output_extensions: Expected<FxHashMap<String, String>>,
}

// PORT: the JSON v2 struct arshaler for `ContentMapperFields` (tags
// `extensions`, `exec`, `compilerOptions`, `dynamicConfig`, `outputExtensions`).
json_struct!("packagejson" ContentMapperFields {
    extensions: "extensions" plain,
    exec: "exec" plain,
    compiler_options: "compilerOptions" plain,
    dynamic_config: "dynamicConfig" plain,
    output_extensions: "outputExtensions" plain,
});

// Go `reflect.Struct` falls to the "unknown" default.
impl ExpectedJsonKind for ContentMapperFields {
    const JSON_TYPE: &'static str = "unknown";
}

// Go: packagejson.go:125 typeScriptFields (tsgo#4712)
#[derive(Clone, Debug, Default)]
struct TypeScriptFields {
    content_mapper: Expected<ContentMapperFields>,
}

// PORT: the JSON v2 struct arshaler for `typeScriptFields` (tag
// `contentMapper`).
json_struct!("packagejson" "typeScriptFields" TypeScriptFields {
    content_mapper: "contentMapper" plain,
});

// Go `reflect.Struct` falls to the "unknown" default.
impl ExpectedJsonKind for TypeScriptFields {
    const JSON_TYPE: &'static str = "unknown";
}

impl Fields {
    // PORT: promoted from the embedded `DependencyFields`.
    #[must_use]
    pub fn has_dependency(&self, name: &str) -> bool {
        self.dependency_fields.has_dependency(name)
    }

    // PORT: promoted from the embedded `DependencyFields`.
    pub fn range_dependencies(&self, f: impl FnMut(&str, &str, &str) -> bool) {
        self.dependency_fields.range_dependencies(f);
    }

    // PORT: promoted from the embedded `DependencyFields`.
    #[must_use]
    pub fn get_runtime_dependency_names(&self) -> FxHashSet<String> {
        self.dependency_fields.get_runtime_dependency_names()
    }
}

// Go v2 default struct arshalers. `Fields` embeds its first three fields.
json_struct!("packagejson" Fields {
    header_fields: "" inline,
    path_fields: "" inline,
    dependency_fields: "" inline,
} skip { content_mapper });

json_struct!("packagejson" HeaderFields {
    name: "name" plain,
    version: "version" plain,
    type_: "type" plain,
});

json_struct!("packagejson" PathFields {
    ts_config: "tsconfig" plain,
    main: "main" plain,
    types: "types" plain,
    typings: "typings" plain,
    types_versions: "typesVersions" plain,
    imports: "imports" plain,
    exports: "exports" plain,
});

json_struct!("packagejson" DependencyFields {
    dependencies: "dependencies" plain,
    dev_dependencies: "devDependencies" plain,
    peer_dependencies: "peerDependencies" plain,
    optional_dependencies: "optionalDependencies" plain,
});

// Go: packagejson.go:129 Parse
// PORT: Go returns `(Fields{}, err)` on error. The `Result` carries the same
// information; callers use `unwrap_or_default()` for the zero `Fields`.
// tsgo#4712: Go decodes into an anonymous struct that embeds the three field
// groups and adds `TypeScript Expected[typeScriptFields] json:"typescript"`.
pub fn parse(data: &[u8]) -> Result<Fields, JsonError> {
    let mut parsed = ParsedFields::default();
    json_unmarshal(data, &mut parsed, &[json_allow_duplicate_names(true)])?;
    // Go `typeScript, _ := parsed.TypeScript.GetValue()`: the value is used
    // even when it is not valid.
    let (type_script, _) = parsed.type_script.get_value();
    let mut f = parsed.fields;
    f.content_mapper = type_script.content_mapper;
    Ok(f)
}

/// The anonymous Go struct that `Parse` decodes into (tsgo#4712).
#[derive(Default)]
struct ParsedFields {
    fields: Fields,
    type_script: Expected<TypeScriptFields>,
}

json_struct!(struct ParsedFields {
    fields: "" inline,
    type_script: "typescript" plain,
});

// ---------------------------------------------------------------------------
// cache.go
// ---------------------------------------------------------------------------

// Go: cache.go:14 typeScriptVersion
static TYPE_SCRIPT_VERSION: LazyLock<Version> =
    LazyLock::new(|| must_parse_version(crate::core::version()));

// Go: cache.go:16 PackageJson
// PORT: Go `sync.Once` plus the `versionPaths` and `versionTraces` fields is
// one `OnceLock`. Go embeds `Fields`; `Deref` promotes it.
#[derive(Clone, Debug, Default)]
pub struct PackageJson {
    pub fields: Fields,
    pub parseable: bool,
    pub version_paths: OnceLock<(VersionPaths, Vec<DiagnosticAndArgs>)>,
}

impl std::ops::Deref for PackageJson {
    type Target = Fields;
    fn deref(&self) -> &Fields {
        &self.fields
    }
}

// Go: cache.go:24 diagnosticAndArgs
// PORT: Go `[]any` args are already strings here (`args!`).
#[derive(Clone, Debug)]
pub struct DiagnosticAndArgs {
    message: &'static Message,
    args: Vec<String>,
}

impl PackageJson {
    // Go: cache.go:29 GetVersionPaths
    // PORT: Go `trace func(m, args ...any)` is an optional boxed closure.
    pub fn get_version_paths(
        &self,
        trace: Option<Box<dyn Fn(&'static Message, Vec<String>)>>,
    ) -> VersionPaths {
        let (version_paths, version_traces) = self
            .version_paths
            .get_or_init(|| self.compute_version_paths());
        if let Some(trace) = trace {
            for msg in version_traces {
                trace(msg.message, msg.args.clone());
            }
        }
        version_paths.clone()
    }

    // PORT: the body of the Go `p.once.Do` closure in GetVersionPaths.
    fn compute_version_paths(&self) -> (VersionPaths, Vec<DiagnosticAndArgs>) {
        let mut version_traces = Vec::new();
        let types_versions = &self.fields.path_fields.types_versions;
        if types_versions.type_ == JSONValueType::NOT_PRESENT {
            version_traces.push(DiagnosticAndArgs {
                message: diag::X_package_json_does_not_have_a_0_field,
                args: args!["typesVersions"],
            });
            return (VersionPaths::default(), version_traces);
        }
        if types_versions.type_ != JSONValueType::OBJECT {
            version_traces.push(DiagnosticAndArgs {
                message: diag::Expected_type_of_0_field_in_package_json_to_be_1_got_2,
                args: args!["typesVersions", "object", types_versions.type_.string()],
            });
            return (VersionPaths::default(), version_traces);
        }

        version_traces.push(DiagnosticAndArgs {
            message:
                diag::X_package_json_has_a_typesVersions_field_with_version_specific_path_mappings,
            args: args!["typesVersions"],
        });

        for (key, value) in types_versions.as_object() {
            let (key_range, ok) = try_parse_version_range(key);
            if !ok {
                version_traces.push(DiagnosticAndArgs {
                    message: diag::X_package_json_has_a_typesVersions_entry_0_that_is_not_a_valid_semver_range,
                    args: args![key],
                });
                continue;
            }
            if key_range.test(&TYPE_SCRIPT_VERSION) {
                if value.type_ != JSONValueType::OBJECT {
                    version_traces.push(DiagnosticAndArgs {
                        message: diag::Expected_type_of_0_field_in_package_json_to_be_1_got_2,
                        args: args![
                            format!("typesVersions['{key}']"),
                            "object",
                            value.type_.string()
                        ],
                    });
                    return (VersionPaths::default(), version_traces);
                }
                let JsonAny::Object(paths_json) = &value.value else {
                    unreachable!("an object JSONValue holds an object")
                };
                let version_paths = VersionPaths {
                    version: key.clone(),
                    paths_json: Some(paths_json.clone()),
                    paths: OnceLock::new(),
                };
                return (version_paths, version_traces);
            }
        }

        version_traces.push(DiagnosticAndArgs {
            message:
                diag::X_package_json_does_not_have_a_typesVersions_entry_that_matches_version_0,
            args: args![crate::core::version_major_minor()],
        });
        (VersionPaths::default(), version_traces)
    }
}

// Go: cache.go:89 VersionPaths
// PORT: Go caches `paths` through a pointer field. Copies made before the
// first `GetPaths` call do not share the cache; `OnceLock` clones the same.
#[derive(Clone, Debug, Default)]
pub struct VersionPaths {
    pub version: String,
    paths_json: Option<Arc<IndexMap<String, JSONValue>>>,
    paths: OnceLock<IndexMap<String, Option<Vec<String>>>>,
}

impl VersionPaths {
    // Go: cache.go:95 Exists
    #[must_use]
    pub fn exists(&self) -> bool {
        !self.version.is_empty() && self.paths_json.is_some()
    }

    // Go: cache.go:99 GetPaths
    #[must_use]
    pub fn get_paths(&self) -> Option<&IndexMap<String, Option<Vec<String>>>> {
        if !self.exists() {
            return None;
        }
        let paths_json = self.paths_json.as_ref()?;
        Some(self.paths.get_or_init(|| {
            let mut paths = IndexMap::with_capacity(paths_json.len());
            for (key, value) in paths_json.iter() {
                if value.type_ != JSONValueType::ARRAY {
                    continue;
                }
                let arr = value.as_array();
                let mut slice = vec![String::new(); arr.len()];
                for (i, path) in arr.iter().enumerate() {
                    if path.type_ != JSONValueType::STRING {
                        continue;
                    }
                    slice[i] = path.as_string().to_string();
                }
                paths.insert(key.clone(), Some(slice));
            }
            paths
        }))
    }
}

// Go: cache.go:183 InfoCacheEntry
// PORT: Go `*InfoCacheEntry` is `Arc<InfoCacheEntry>`; a nil entry is `None`
// at the call site, so the nil-receiver checks are gone.
#[derive(Clone, Debug, Default)]
pub struct InfoCacheEntry {
    pub package_directory: String,
    pub directory_exists: bool,
    pub contents: Option<Arc<PackageJson>>,
}

impl InfoCacheEntry {
    // Go: cache.go:189 Exists
    #[must_use]
    pub fn exists(&self) -> bool {
        self.contents.is_some()
    }

    // Go: cache.go:193 GetContents
    #[must_use]
    pub fn get_contents(&self) -> Option<&Arc<PackageJson>> {
        self.contents.as_ref()
    }

    // Go: cache.go:140 GetDirectory (at 673a5f17d713; removed by ts#64159)
    #[must_use]
    pub fn get_directory(&self) -> &str {
        &self.package_directory
    }

    // Go: cache.go:209 WithPackageDirectory
    // WithPackageDirectory returns an entry whose PackageDirectory matches the
    // caller's value. The package.json info cache is keyed by the canonical
    // path of the package.json file, but multiple callers may look up the same
    // package.json using directory paths that differ only by a trailing
    // separator (e.g. "node_modules/preact/compat" vs
    // "node_modules/preact/compat/"). Because the cache uses first-writer-wins
    // semantics, a later caller may receive an entry whose PackageDirectory
    // doesn't match its own candidate path. Downstream code compares the
    // candidate against PackageDirectory, so we must return a corrected
    // shallow copy when they diverge.
    // See https://github.com/microsoft/TypeScript/pull/50740.
    #[must_use]
    pub fn with_package_directory(
        self: &Arc<Self>,
        package_directory: &str,
    ) -> Arc<InfoCacheEntry> {
        if self.package_directory == package_directory {
            return self.clone();
        }
        Arc::new(InfoCacheEntry {
            package_directory: package_directory.to_string(),
            directory_exists: self.directory_exists,
            contents: self.contents.clone(),
        })
    }
}

// Go: cache.go:224 InfoCache
// PORT: Go `collections.SyncMap` is a `RefCell` map. The cache is shared as
// `Rc<InfoCache>`, so its methods take `&self`. The parse tasks of a Go load
// share one cache. Here each thread of a load has its own, and what one reads
// goes into `shared` too (`share`), so the load parses each package.json once.
#[derive(Default)]
pub struct InfoCache {
    /// The entries that this cache shares with its clones. A key is here or in
    /// `added`.
    base: RefCell<Rc<InfoMap>>,
    added: RefCell<InfoMap>,
    /// The entries of all threads of the load that runs now.
    shared: RefCell<Option<OfThreads<SharedInfoCache>>>,
    /// What only the parse workers of an earlier load read (`end_load`). `range`
    /// and `contains_key` do not see it, nor `shared`: `get` makes the entry of
    /// this cache.
    pending: RefCell<InfoMap>,
    current_directory: String,
    use_case_sensitive_file_names: bool,
}

type InfoMap = FxHashMap<Path, Arc<InfoCacheEntry>>;

// Go: cache.go:230 NewInfoCache
#[must_use]
pub fn new_info_cache(current_directory: &str, use_case_sensitive_file_names: bool) -> InfoCache {
    InfoCache {
        current_directory: current_directory.to_string(),
        use_case_sensitive_file_names,
        ..Default::default()
    }
}

/// The package.json entries of the threads of one load, by path (`InfoCache`).
#[derive(Default)]
pub struct SharedInfoCache(SharedMap<Path, Arc<InfoCacheEntry>>);

impl SharedInfoCache {
    fn get(&self, key: &Path) -> Option<Arc<InfoCacheEntry>> {
        self.0.shard(key_hash(key)).get(key).cloned()
    }

    /// `InfoCache::set`: the first stored entry wins and is returned.
    fn set(&self, key: &Path, info: Arc<InfoCacheEntry>) -> Arc<InfoCacheEntry> {
        self.0
            .shard(key_hash(key))
            .entry(key.clone())
            .or_insert(info)
            .clone()
    }
}

// Go: packagejson/cache.go:236 (*InfoCache).Clone (ts#64519)
/// A new cache table with the entries of this one. The entries are shared;
/// later entries of either cache are not in the other.
// PORT: the pending entries are copied too: Go's cache already holds them.
// PERF: each edit makes a clone. Go copies all entries. Here the two caches
// share the base, and only the entries that are not in it are copied. They go
// to the base when no other clone has it, or when they are many.
impl Clone for InfoCache {
    fn clone(&self) -> Self {
        let mut base = self.base.borrow_mut();
        let mut added = self.added.borrow_mut();
        if Rc::strong_count(&base) == 1 || added.len() > base.len() / 8 {
            Rc::make_mut(&mut base).extend(added.drain());
        }
        InfoCache {
            base: RefCell::new(Rc::clone(&base)),
            added: RefCell::new(added.clone()),
            shared: RefCell::default(),
            pending: RefCell::new(self.pending.borrow().clone()),
            current_directory: self.current_directory.clone(),
            use_case_sensitive_file_names: self.use_case_sensitive_file_names,
        }
    }
}

impl InfoCache {
    /// Starts the part of this thread in a load whose threads share `shared`.
    // PORT: not in Go.
    pub fn share(&self, shared: OfThreads<SharedInfoCache>) {
        *self.shared.borrow_mut() = Some(shared);
    }

    /// Ends the load, on the loading thread. A later lookup (Go
    /// `Program.GetPackageJsonInfo`) still finds what a worker read.
    // PORT: not in Go.
    pub fn end_load(&self) {
        let Some(shared) = self.shared.take() else {
            return;
        };
        let mut pending = self.pending.borrow_mut();
        for (key, entry) in shared.0.take() {
            if !self.contains_key(&key) {
                pending.entry(key).or_insert(entry);
            }
        }
    }

    /// Adds the lookup of a resolve-ahead worker for `key`, when this cache has
    /// none: the loader took an answer that has it, so in Go the lookup is in
    /// this cache.
    // PORT: not in Go.
    pub fn add_ahead(&self, key: &Path, entry: &Arc<InfoCacheEntry>) {
        if !self.contains_key(key) {
            self.added.borrow_mut().insert(key.clone(), entry.clone());
        }
    }

    /// The entry of `key` that this cache does not have itself.
    fn find_shared(&self, key: &Path) -> Option<Arc<InfoCacheEntry>> {
        let mut pending = self.pending.borrow_mut();
        let entry = if pending.is_empty() {
            None
        } else {
            pending.remove(key)
        };
        let entry = entry.or_else(|| self.shared.borrow().as_ref()?.get(key));
        #[cfg(test)]
        FOUND_SHARED.with(|count| count.set(count.get() + usize::from(entry.is_some())));
        entry
    }

    // Go: cache.go:259 Get
    // PERF (modpath1): the lookup uses the key text, which is
    // `package_json_path` itself for a rooted normal name on a
    // case-sensitive file system (`to_path_cow`, Go `PathKey`), so a hit
    // copies nothing.
    #[must_use]
    pub fn get(&self, package_json_path: &str) -> Option<Arc<InfoCacheEntry>> {
        let key = Path::find(&to_path_cow(
            package_json_path,
            &self.current_directory,
            self.use_case_sensitive_file_names,
        ))?;
        if let Some(entry) = self.find(&key) {
            return Some(entry);
        }
        let entry = self.find_shared(&key)?;
        Some(self.added.borrow_mut().entry(key).or_insert(entry).clone())
    }

    /// The entry of `key` that this cache has itself.
    fn find(&self, key: &Path) -> Option<Arc<InfoCacheEntry>> {
        let entry = self.base.borrow().get(key).cloned();
        entry.or_else(|| self.added.borrow().get(key).cloned())
    }

    /// PORT: not in Go. The key of `package_json_path` (the `toPath` of
    /// `get` and `set`).
    #[must_use]
    pub fn key(&self, package_json_path: &str) -> Path {
        to_path(
            package_json_path,
            &self.current_directory,
            self.use_case_sensitive_file_names,
        )
    }

    /// PORT: not in Go. True when the cache has an entry for `key`.
    #[must_use]
    pub fn contains_key(&self, key: &Path) -> bool {
        self.base.borrow().contains_key(key) || self.added.borrow().contains_key(key)
    }

    // Go: cache.go:268 Set
    // PORT: Go `LoadOrStore`: the first stored entry wins and is returned, also
    // when another thread of the load stored it.
    pub fn set(&self, package_json_path: &str, info: Arc<InfoCacheEntry>) -> Arc<InfoCacheEntry> {
        let key = self.key(package_json_path);
        let info = match (self.find_shared(&key), &*self.shared.borrow()) {
            (Some(first), _) => first,
            (None, Some(shared)) => shared.set(&key, info),
            (None, None) => info,
        };
        if let Some(first) = self.base.borrow().get(&key) {
            return first.clone();
        }
        self.added.borrow_mut().entry(key).or_insert(info).clone()
    }

    // Go: cache.go:277 Range
    // PORT: Go `SyncMap.Range` allows writes to the map from `f`. The entries
    // are copied first, so `f` can call `set` without a `RefCell` panic. The
    // order is not defined, as in Go. The cache holds no nil entry.
    pub fn range(&self, mut f: impl FnMut(&Path, &Arc<InfoCacheEntry>) -> bool) {
        let entries: Vec<(Path, Arc<InfoCacheEntry>)> = self
            .base
            .borrow()
            .iter()
            .chain(self.added.borrow().iter())
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for (key, value) in &entries {
            if !f(key, value) {
                return;
            }
        }
    }

    /// Drops every entry (`module::Caches::release`).
    // PORT: not in Go. Go's GC frees the cache with its last resolver.
    pub fn clear(&self) {
        let entries = (self.base.take(), self.added.take());
        let pending = self.pending.take();
        let shared = self.shared.take();
        drop((entries, pending, shared));
    }
}

#[cfg(test)]
thread_local! {
    /// The entries that the caches on this thread took from other threads.
    static FOUND_SHARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The entries that the caches on this thread took from other threads so far.
#[cfg(test)]
pub(crate) fn found_shared() -> usize {
    FOUND_SHARED.with(std::cell::Cell::get)
}

#[cfg(test)]
mod info_cache_tests {
    use super::*;

    /// The entry of the package.json `{ "name": name }` in `/p/<dir>`.
    fn read(dir: &str, name: &str) -> Arc<InfoCacheEntry> {
        let fields = parse(format!(r#"{{ "name": "{name}" }}"#).as_bytes()).unwrap();
        Arc::new(InfoCacheEntry {
            package_directory: format!("/p/{dir}"),
            directory_exists: true,
            contents: Some(Arc::new(PackageJson {
                fields,
                parseable: true,
                ..Default::default()
            })),
        })
    }

    /// The `name` field of the package.json of `entry`.
    fn name(entry: &InfoCacheEntry) -> Option<String> {
        let contents = entry.contents.as_ref()?;
        Some(contents.fields.header_fields.name.get_value().0)
    }

    // followups32: Go `InfoCache.Set` (packagejson/cache.go:190
    // `LoadOrStore`) keeps the first stored entry, and Go's parse tasks
    // store their reads in that one cache. A pending entry is a parse
    // worker's read of an earlier load (`end_load`), so a later `set` of its
    // key gets the worker's entry and drops its own, and the pending entry
    // goes. With no pending entry, `set` stores its entry, and a worker's later
    // read of the key is not kept. A `get` takes a pending entry first.
    #[test]
    fn set_keeps_a_pending_read_as_the_first_entry() {
        let cache = new_info_cache("/p", true);
        let load = |file_name: &str, entry: Arc<InfoCacheEntry>| {
            let shared = OfThreads::new(SharedInfoCache::default());
            cache.share(shared.clone());
            let worker = new_info_cache("/p", true);
            worker.share(shared);
            worker.set(file_name, entry);
            cache.end_load();
        };
        load("/p/a/package.json", read("a", "a-worker"));
        let stored = cache.set("/p/a/package.json", read("a", "a-set"));
        assert_eq!(name(&stored).as_deref(), Some("a-worker"));
        let got = cache.get("/p/a/package.json").expect("the entry of a");
        assert!(Arc::ptr_eq(&got, &stored), "set stores the pending read");
        assert!(
            cache.pending.borrow().is_empty(),
            "set takes the pending read"
        );

        let stored = cache.set("/p/b/package.json", read("b", "b-set"));
        assert_eq!(name(&stored).as_deref(), Some("b-set"));
        load("/p/b/package.json", read("b", "b-worker"));
        assert!(
            cache.pending.borrow().is_empty(),
            "the entry of b came first"
        );
        let got = cache.get("/p/b/package.json").expect("the entry of b");
        assert_eq!(name(&got).as_deref(), Some("b-set"));

        load("/p/c/package.json", read("c", "c-worker"));
        let got = cache.get("/p/c/package.json").expect("the entry of c");
        let stored = cache.set("/p/c/package.json", read("c", "c-set"));
        assert!(Arc::ptr_eq(&got, &stored), "get stored the pending read");
        assert_eq!(name(&stored).as_deref(), Some("c-worker"));

        let mut entries = 0;
        cache.range(|_, _| {
            entries += 1;
            true
        });
        assert_eq!(entries, 3);
    }
}
