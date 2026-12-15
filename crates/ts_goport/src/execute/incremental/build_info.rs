//! Port of execute/incremental/buildInfo.go: the `.tsbuildinfo` JSON shapes
//! and their custom JSON (un)marshalers.
//!
//! PORT: Go uses JSON v2 reflection plus `MarshalJSON`/`UnmarshalJSON`
//! methods. Here the reflected structs are tables (`json_struct!`) and the
//! methods are `Custom` impls:
//! - A Go `[]T` field with `omitzero` is `Option<Vec<T>>`, because Go writes
//!   an empty non-nil slice as `[]` and omits only a nil slice.
//! - Go `[]*T` elements that are JSON `null` become nil pointers in Go. The
//!   Rust elements are values, so a `null` element is an unmarshal error
//!   (the reader then returns no buildinfo). Go writes such an element only
//!   in `emitDiagnosticsPerFile` (`BuildInfoDiagnosticsOfFilePtr`).
//! - Go `int` is `i32` (PORTING.md).

use super::hash::*;
use crate::contentmapper;
use crate::frontend::json::append_json_quote;
use crate::frontend::json_ext::{JsonValue, append_int};
use crate::frontend::json_shape::{self, Custom, Json};
use crate::frontend::prelude::*;
use crate::gostd::GoError;
use goport_cell::shape::{Mut, Ref};
use goport_util::json_struct;
// `vfs::FileInfo` is also in the frontend prelude.
use super::hash::FileInfo;

fn json_error(message: impl Into<String>) -> JsonError {
    JsonError {
        message: message.into(),
    }
}

fn invalid(what: &str, data: &[u8]) -> JsonError {
    json_error(format!("invalid {what}: {}", String::from_utf8_lossy(data)))
}

/// The text of one element of a Go `[]*T` slice.
fn read_elem<'a>(dec: &mut JsonDecoder<'a>) -> Result<&'a [u8], JsonError> {
    if dec.peek_kind() == b'n' {
        dec.read_token()?;
        return Err(null_elem());
    }
    dec.read_value()
}

fn null_elem() -> JsonError {
    json_error("PORT: null element for a Go pointer")
}

/// Go `json.Unmarshal(data, &v)` for the nested calls inside the Go
/// `UnmarshalJSON` methods.
fn unmarshal_bytes<T: UnmarshalerFrom + Default>(data: &[u8]) -> Result<T, JsonError> {
    let mut v = T::default();
    json_unmarshal(data, &mut v, &[])?;
    Ok(v)
}

/// Go `[2]int`.
fn read_pair(data: &[u8]) -> Result<(i32, i32), JsonError> {
    match unmarshal_bytes::<Vec<i64>>(data)?[..] {
        [a, b] => Ok((a as i32, b as i32)),
        _ => Err(json_error("wrong number of array elements")),
    }
}

fn write_pair(enc: &mut String, a: i32, b: i64) {
    enc.push('[');
    append_int(enc, i64::from(a));
    enc.push(',');
    append_int(enc, b);
    enc.push(']');
}

/// The `any` values of `BuildInfo.Options`: the values read back from JSON
/// (null, bool, float64, string, []any and map[string]any), and the typed
/// `core.CompilerOptions` field values that `snapshotToBuildInfo` stores.
// PORT: a Go `map[string]any` does not keep member order; the Rust map keeps
// the input order.
impl Custom<Json> for CompilerOptionsValue {
    const NAME: &'static str = "interface {}";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        json_shape::write(
            match self {
                CompilerOptionsValue::Nil => Ref::new(&None::<bool>),
                CompilerOptionsValue::Bool(v) => Ref::new(v),
                CompilerOptionsValue::Int(v) => Ref::new(v),
                CompilerOptionsValue::IntPtr(v) => Ref::new(v),
                CompilerOptionsValue::Number(v) => Ref::new(v),
                CompilerOptionsValue::String(v) => Ref::new(v),
                // Go v2 struct arshaler: `diagnostics.Message` has only
                // unexported fields and no `json` tags, so marshaling it fails
                // with `errNoExportedFields` (go-json-experiment fields.go:77).
                // PORT: v2 also names the JSON pointer and picks "cannot" or
                // "unable to" at random; this text has neither (see json.rs).
                CompilerOptionsValue::Message(_) => {
                    return Err(json_error(
                        "json: cannot marshal from Go diagnostics.Message: Go struct has no exported fields",
                    ));
                }
                CompilerOptionsValue::Tristate(v) => Ref::new(v),
                CompilerOptionsValue::ScriptTarget(v) => Ref::new(v),
                CompilerOptionsValue::ModuleKind(v) => Ref::new(v),
                CompilerOptionsValue::ModuleResolutionKind(v) => Ref::new(v),
                CompilerOptionsValue::ModuleDetectionKind(v) => Ref::new(v),
                CompilerOptionsValue::JsxEmit(v) => Ref::new(v),
                CompilerOptionsValue::NewLineKind(v) => Ref::new(v),
                CompilerOptionsValue::List(v) => Ref::new(v),
                // PORT: Go writes a `map[string]any` (`GoMap`) in map order,
                // which is random without `Deterministic` (go1.27.1
                // encoding/json/v2 arshal_any.go:142 marshalObjectAny); the
                // port writes the input order.
                CompilerOptionsValue::Map(v) | CompilerOptionsValue::GoMap(v) => Ref::new(v),
                CompilerOptionsValue::StringList(v) => Ref::new(v),
                // Go v2 writes a nil slice as `[]`.
                CompilerOptionsValue::NilList => Ref::new(const { &Vec::<bool>::new() }),
                CompilerOptionsValue::Paths(v) => Ref::new(v),
                CompilerOptionsValue::EmptyStruct => {
                    enc.push_str("{}");
                    return Ok(());
                }
            },
            enc,
        )
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        *self = match dec.peek_kind() {
            b'n' => CompilerOptionsValue::Nil,
            b't' | b'f' => CompilerOptionsValue::Bool(false),
            b'"' => CompilerOptionsValue::String(String::new()),
            b'0' => CompilerOptionsValue::Number(0.0),
            b'[' => CompilerOptionsValue::List(Vec::new()),
            _ => CompilerOptionsValue::Map(IndexMap::new()),
        };
        let v = match self {
            CompilerOptionsValue::Bool(v) => Mut::new(v),
            CompilerOptionsValue::String(v) => Mut::new(v),
            CompilerOptionsValue::Number(v) => Mut::new(v),
            CompilerOptionsValue::List(v) => Mut::new(v),
            CompilerOptionsValue::Map(v) => Mut::new(v),
            _ => return dec.skip_value(),
        };
        json_shape::read(v, dec)
    }
}
goport_cell::shape_custom!(Json, CompilerOptionsValue);

// ---------------------------------------------------------------------------
// buildInfo.go
// ---------------------------------------------------------------------------

// Go: incremental/buildInfo.go:19 BuildInfoFileId
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuildInfoFileId(pub i32);

// Go: incremental/buildInfo.go:20 BuildInfoFileIdListId
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuildInfoFileIdListId(pub i32);

impl Custom<Json> for BuildInfoFileId {
    const NAME: &'static str = "incremental.BuildInfoFileId";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        append_int(enc, i64::from(self.0));
        Ok(())
    }

    // PORT: Go `int` is 64 bits; the port keeps the low 32.
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let mut id = 0i64;
        id.unmarshal_json_from(dec)?;
        self.0 = id as i32;
        Ok(())
    }

    fn is_zero(&self) -> bool {
        self.0 == 0
    }
}
goport_cell::shape_custom!(Json, BuildInfoFileId);

// Go: incremental/buildInfo.go:37 BuildInfoRoot
// buildInfoRoot is
// - for incremental program buildinfo
//   - start and end of FileId for consecutive fileIds to be included as root
//   - start - single fileId that is root
//
// - for non incremental program buildinfo
//   - string that is the root file name
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoRoot {
    pub start: BuildInfoFileId,
    pub end: BuildInfoFileId,
    pub non_incremental: String, // Root of a non incremental program
}

impl Custom<Json> for BuildInfoRoot {
    const NAME: &'static str = "incremental.BuildInfoRoot";

    // Go: incremental/buildInfo.go:43 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        match (self.start.0, self.end.0) {
            (0, _) => append_json_quote(enc, &self.non_incremental),
            (start, 0) => append_int(enc, i64::from(start)),
            (start, end) => write_pair(enc, start, i64::from(end)),
        }
        Ok(())
    }

    // Go: incremental/buildInfo.go:55 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        *self = BuildInfoRoot::default();
        if let Ok((start, end)) = read_pair(data) {
            self.start = BuildInfoFileId(start);
            self.end = BuildInfoFileId(end);
        } else if let Ok(start) = unmarshal_bytes(data) {
            self.start = start;
        } else {
            self.non_incremental =
                unmarshal_bytes(data).map_err(|_| invalid("BuildInfoRoot", data))?;
        }
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoRoot);

// Go: incremental/buildInfo.go:81 buildInfoFileInfoNoSignature
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoFileInfoNoSignature {
    pub version: String,
    pub no_signature: bool,
    pub affects_global_scope: bool,
    pub implied_node_format: ResolutionMode,
}

json_struct!("incremental" BuildInfoFileInfoNoSignature {
    version: "version" omitzero,
    no_signature: "noSignature" omitzero,
    affects_global_scope: "affectsGlobalScope" omitzero,
    implied_node_format: "impliedNodeFormat" omitzero goint,
});

// Go: incremental/buildInfo.go:91 buildInfoFileInfoWithSignature
//
//	 Signature is
//		 - undefined if FileInfo.version === FileInfo.signature
//		 - string actual signature
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoFileInfoWithSignature {
    pub version: String,
    pub signature: String,
    pub affects_global_scope: bool,
    pub implied_node_format: ResolutionMode,
}

json_struct!("incremental" BuildInfoFileInfoWithSignature {
    version: "version" omitzero,
    signature: "signature" omitzero,
    affects_global_scope: "affectsGlobalScope" omitzero,
    implied_node_format: "impliedNodeFormat" omitzero goint,
});

/// PORT: not in Go (perf). The members of both object forms of a
/// `BuildInfoFileInfo`, decoded in one pass. When this decode succeeds,
/// the Go decodes of `buildInfoFileInfoNoSignature` and
/// `buildInfoFileInfoWithSignature` succeed too: each reads a subset of
/// these members with the same decoders and skips the rest, and the value
/// is valid JSON with no duplicate names. So the result is the one of
/// Go's `UnmarshalJSON` for an object.
#[derive(Default)]
struct BuildInfoFileInfoMembers {
    version: String,
    signature: String,
    no_signature: bool,
    affects_global_scope: bool,
    implied_node_format: ResolutionMode,
}

impl BuildInfoFileInfoMembers {
    /// The `BuildInfoFileInfo` of the object `data`, or `None` when the
    /// one-pass decode fails.
    fn decode(data: &[u8]) -> Option<BuildInfoFileInfo> {
        let members = unmarshal_bytes::<BuildInfoFileInfoMembers>(data).ok()?;
        Some(if members.no_signature {
            BuildInfoFileInfo {
                no_signature: Some(BuildInfoFileInfoNoSignature {
                    version: members.version,
                    no_signature: true,
                    affects_global_scope: members.affects_global_scope,
                    implied_node_format: members.implied_node_format,
                }),
                ..Default::default()
            }
        } else {
            BuildInfoFileInfo {
                file_info: Some(BuildInfoFileInfoWithSignature {
                    version: members.version,
                    signature: members.signature,
                    affects_global_scope: members.affects_global_scope,
                    implied_node_format: members.implied_node_format,
                }),
                ..Default::default()
            }
        })
    }
}

json_struct!("incremental" BuildInfoFileInfoMembers {
    version: "version" omitzero,
    signature: "signature" omitzero,
    no_signature: "noSignature" omitzero,
    affects_global_scope: "affectsGlobalScope" omitzero,
    implied_node_format: "impliedNodeFormat" omitzero goint,
});

// Go: incremental/buildInfo.go:98 BuildInfoFileInfo
// PORT: Go unexported fields are plain `pub` fields. Go nil pointers are
// `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoFileInfo {
    pub signature: String,
    pub no_signature: Option<BuildInfoFileInfoNoSignature>,
    pub file_info: Option<BuildInfoFileInfoWithSignature>,
}

// Go: incremental/buildInfo.go:104 newBuildInfoFileInfo
#[must_use]
pub fn new_build_info_file_info(file_info: &FileInfo) -> BuildInfoFileInfo {
    if file_info.version == file_info.signature {
        if !file_info.affects_global_scope
            && file_info.implied_node_format == RESOLUTION_MODE_COMMON_JS
        {
            return BuildInfoFileInfo {
                signature: file_info.signature.clone(),
                ..Default::default()
            };
        }
    } else if file_info.signature.is_empty() {
        return BuildInfoFileInfo {
            no_signature: Some(BuildInfoFileInfoNoSignature {
                version: file_info.version.clone(),
                no_signature: true,
                affects_global_scope: file_info.affects_global_scope,
                implied_node_format: file_info.implied_node_format,
            }),
            ..Default::default()
        };
    }
    BuildInfoFileInfo {
        file_info: Some(BuildInfoFileInfoWithSignature {
            version: file_info.version.clone(),
            signature: if file_info.signature == file_info.version {
                String::new()
            } else {
                file_info.signature.clone()
            },
            affects_global_scope: file_info.affects_global_scope,
            implied_node_format: file_info.implied_node_format,
        }),
        ..Default::default()
    }
}

impl BuildInfoFileInfo {
    /// Go `GetFileInfo().Version()`, without a copy.
    #[must_use]
    pub fn version(&self) -> &str {
        if !self.signature.is_empty() {
            return &self.signature;
        }
        match (&self.no_signature, &self.file_info) {
            (Some(file_info), _) => &file_info.version,
            (None, file_info) => {
                &file_info
                    .as_ref()
                    .expect("BuildInfoFileInfo has a fileInfo")
                    .version
            }
        }
    }

    // Go: incremental/buildInfo.go:125 GetFileInfo
    // PORT: the Go nil receiver check is the caller's `Option`.
    #[must_use]
    pub fn get_file_info(&self) -> FileInfo {
        if !self.signature.is_empty() {
            return FileInfo {
                version: self.signature.clone(),
                signature: self.signature.clone(),
                implied_node_format: RESOLUTION_MODE_COMMON_JS,
                ..Default::default()
            };
        }
        if let Some(no_signature) = &self.no_signature {
            return FileInfo {
                version: no_signature.version.clone(),
                affects_global_scope: no_signature.affects_global_scope,
                implied_node_format: no_signature.implied_node_format,
                ..Default::default()
            };
        }
        let file_info = self
            .file_info
            .as_ref()
            .expect("BuildInfoFileInfo has a fileInfo");
        FileInfo {
            version: file_info.version.clone(),
            signature: if file_info.signature.is_empty() {
                file_info.version.clone()
            } else {
                file_info.signature.clone()
            },
            affects_global_scope: file_info.affects_global_scope,
            implied_node_format: file_info.implied_node_format,
        }
    }

    // Go: incremental/buildInfo.go:151 HasSignature
    #[must_use]
    pub fn has_signature(&self) -> bool {
        !self.signature.is_empty()
    }
}

impl Custom<Json> for BuildInfoFileInfo {
    const NAME: &'static str = "incremental.BuildInfoFileInfo";

    // Go: incremental/buildInfo.go:155 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        if !self.signature.is_empty() {
            append_json_quote(enc, &self.signature);
            return Ok(());
        }
        if let Some(no_signature) = &self.no_signature {
            return no_signature.marshal_json_to(enc);
        }
        self.file_info.marshal_json_to(enc)
    }

    // Go: incremental/buildInfo.go:165 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        // PORT: perf. An object decodes once into the members of both
        // forms; Go decodes it up to three times. A value that fails
        // here takes the Go path below.
        if data.first() == Some(&b'{')
            && let Some(file_info) = BuildInfoFileInfoMembers::decode(data)
        {
            *self = file_info;
            return Ok(());
        }
        *self = BuildInfoFileInfo::default();
        if let Ok(signature) = unmarshal_bytes(data) {
            self.signature = signature;
        } else if let Ok(no_signature) = unmarshal_bytes::<BuildInfoFileInfoNoSignature>(data)
            && no_signature.no_signature
        {
            self.no_signature = Some(no_signature);
        } else {
            let file_info =
                unmarshal_bytes(data).map_err(|_| invalid("BuildInfoFileInfo", data))?;
            self.file_info = Some(file_info);
        }
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoFileInfo);

// Go: incremental/buildInfo.go:184 BuildInfoReferenceMapEntry
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoReferenceMapEntry {
    pub file_id: BuildInfoFileId,
    pub file_id_list_id: BuildInfoFileIdListId,
}

impl Custom<Json> for BuildInfoReferenceMapEntry {
    const NAME: &'static str = "incremental.BuildInfoReferenceMapEntry";

    // Go: incremental/buildInfo.go:189 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        write_pair(enc, self.file_id.0, i64::from(self.file_id_list_id.0));
        Ok(())
    }

    // Go: incremental/buildInfo.go:193 UnmarshalJSON
    // PORT: Go reads a `*[2]int`; null leaves it nil and then panics on the
    // index. The port returns an error instead.
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        let (file_id, file_id_list_id) = read_pair(data)?;
        self.file_id = BuildInfoFileId(file_id);
        self.file_id_list_id = BuildInfoFileIdListId(file_id_list_id);
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoReferenceMapEntry);

// Go: incremental/buildInfo.go:205 BuildInfoDiagnostic
// PORT: Go `diagnostics.Category` (int32) is stored as `i32`, so the zero
// value (`CategoryWarning`) is omitted like in Go. Go `diagnostics.Key` is
// `String`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoDiagnostic {
    // BuildInfoFileId if it is for a File thats other than its stored for
    pub file: BuildInfoFileId,
    pub no_file: bool,
    pub pos: i32,
    pub end: i32,
    pub code: i32,
    pub category: i32,
    pub source: String,
    pub message_text: String,
    pub message_key: String,
    pub message_args: Option<Vec<String>>,
    pub message_chain: Option<Vec<BuildInfoDiagnostic>>,
    pub related_information: Option<Vec<BuildInfoDiagnostic>>,
    pub reports_unnecessary: bool,
    pub reports_deprecated: bool,
    pub skipped_on_no_emit: bool,
    pub repopulate_info: Option<BuildInfoRepopulateInfo>,
}

json_struct!("incremental" not_null BuildInfoDiagnostic {
    file: "file" omitzero,
    no_file: "noFile" omitzero,
    pos: "pos" omitzero goint,
    end: "end" omitzero goint,
    code: "code" omitzero goint,
    category: "category" omitzero goint,
    source: "source" omitzero,
    message_text: "messageText" omitzero,
    message_key: "messageKey" omitzero,
    message_args: "messageArgs" omitzero,
    message_chain: "messageChain" omitzero,
    related_information: "relatedInformation" omitzero,
    reports_unnecessary: "reportsUnnecessary" omitzero,
    reports_deprecated: "reportsDeprecated" omitzero,
    skipped_on_no_emit: "skippedOnNoEmit" omitzero,
    repopulate_info: "repopulateInfo" omitzero,
});

// Go: incremental/buildInfo.go:225 BuildInfoRepopulateInfo
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoRepopulateInfo {
    pub kind: RepopulateDiagnosticKind,
    pub module_reference: String,
    pub mode: ResolutionMode,
    pub package_name: String,
}

goport_cell::shape_newtype!(
    Json,
    RepopulateDiagnosticKind,
    "ast.RepopulateDiagnosticKind"
);
json_struct!("incremental" BuildInfoRepopulateInfo {
    kind: "kind" goint,
    module_reference: "moduleReference" omitzero,
    mode: "mode" omitzero goint,
    package_name: "packageName" omitzero,
});

// Go: incremental/buildInfo.go:232 BuildInfoDiagnosticsOfFile
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoDiagnosticsOfFile {
    pub file_id: BuildInfoFileId,
    pub diagnostics: Vec<BuildInfoDiagnostic>,
}

impl Custom<Json> for BuildInfoDiagnosticsOfFile {
    const NAME: &'static str = "incremental.BuildInfoDiagnosticsOfFile";

    // Go: incremental/buildInfo.go:237 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        enc.push('[');
        append_int(enc, i64::from(self.file_id.0));
        enc.push(',');
        self.diagnostics.marshal_json_to(enc)?;
        enc.push(']');
        Ok(())
    }

    // Go: incremental/buildInfo.go:244 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        *self = build_info_diagnostics_of_file_from_bytes(data)?;
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoDiagnosticsOfFile);

/// Go `*BuildInfoDiagnosticsOfFile`, an element of
/// `BuildInfo.EmitDiagnosticsPerFile`. `None` is Go nil.
// PORT: `setEmitDiagnostics` keeps each `toBuildInfoDiagnosticsOfFile`
// result, and that is nil for a file whose cached lists are both empty. Go
// marshals the nil element as `null`. Field reads go through `Deref`, which
// panics on nil like a Go nil pointer dereference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoDiagnosticsOfFilePtr(pub Option<BuildInfoDiagnosticsOfFile>);

impl std::ops::Deref for BuildInfoDiagnosticsOfFilePtr {
    type Target = BuildInfoDiagnosticsOfFile;

    fn deref(&self) -> &BuildInfoDiagnosticsOfFile {
        self.0
            .as_ref()
            .expect("invalid memory address or nil pointer dereference")
    }
}

impl Custom<Json> for BuildInfoDiagnosticsOfFilePtr {
    const NAME: &'static str = "incremental.BuildInfoDiagnosticsOfFilePtr";

    // Go v2 pointer marshaler: nil is `null`, else the pointee's `MarshalJSON`.
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        self.0.marshal_json_to(enc)
    }

    // PORT: a `null` element is an error (see the module doc), so the result
    // is never nil.
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        self.0.insert(Default::default()).unmarshal_json_from(dec)
    }
}
goport_cell::shape_custom!(Json, BuildInfoDiagnosticsOfFilePtr);

fn build_info_diagnostics_of_file_from_bytes(
    data: &[u8],
) -> Result<BuildInfoDiagnosticsOfFile, JsonError> {
    let what = "BuildInfoDiagnosticsOfFile";
    let items: Vec<JsonValue> = unmarshal_bytes(data).map_err(|_| invalid(what, data))?;
    let [file_id, diagnostics] = &items[..] else {
        return Err(json_error(format!(
            "invalid {what}: expected 2 elements, got {}",
            items.len()
        )));
    };
    Ok(BuildInfoDiagnosticsOfFile {
        file_id: unmarshal_bytes(&file_id.0)
            .map_err(|e| json_error(format!("invalid fileId in {what}: {e}")))?,
        diagnostics: unmarshal_bytes(&diagnostics.0)
            .map_err(|e| json_error(format!("invalid diagnostics in {what}: {e}")))?,
    })
}

// Go: incremental/buildInfo.go:268 BuildInfoSemanticDiagnostic
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoSemanticDiagnostic {
    pub file_id: BuildInfoFileId, // File is not in changedSet and still doesnt have cached diagnostics
    pub diagnostics: Option<BuildInfoDiagnosticsOfFile>, // Diagnostics for file
}

impl Custom<Json> for BuildInfoSemanticDiagnostic {
    const NAME: &'static str = "incremental.BuildInfoSemanticDiagnostic";

    // Go: incremental/buildInfo.go:273 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        if self.file_id.0 != 0 {
            return self.file_id.marshal_json_to(enc);
        }
        self.diagnostics.marshal_json_to(enc)
    }

    // Go: incremental/buildInfo.go:280 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        *self = BuildInfoSemanticDiagnostic::default();
        if let Ok(file_id) = unmarshal_bytes(data) {
            self.file_id = file_id;
        } else {
            let diagnostics = build_info_diagnostics_of_file_from_bytes(data)
                .map_err(|_| invalid("BuildInfoSemanticDiagnostic", data))?;
            self.diagnostics = Some(diagnostics);
        }
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoSemanticDiagnostic);

// Go: incremental/buildInfo.go:301 BuildInfoFilePendingEmit
// fileId if pending emit is same as what compilerOptions suggest
// [fileId] if pending emit is only dts file emit
// [fileId, emitKind] if any other type emit is pending
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoFilePendingEmit {
    pub file_id: BuildInfoFileId,
    pub emit_kind: FileEmitKind,
}

impl Custom<Json> for BuildInfoFilePendingEmit {
    const NAME: &'static str = "incremental.BuildInfoFilePendingEmit";

    // Go: incremental/buildInfo.go:306 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        if self.emit_kind.is_empty() {
            return self.file_id.marshal_json_to(enc);
        }
        if self.emit_kind == FileEmitKind::DTS {
            return vec![self.file_id].marshal_json_to(enc);
        }
        write_pair(enc, self.file_id.0, i64::from(self.emit_kind.0));
        Ok(())
    }

    // Go: incremental/buildInfo.go:318 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        *self = BuildInfoFilePendingEmit::default();
        if let Ok(file_id) = unmarshal_bytes(data) {
            self.file_id = file_id;
            return Ok(());
        }
        let what = "BuildInfoFilePendingEmit";
        let (file_id, emit_kind) = match unmarshal_bytes::<Vec<i64>>(data).as_deref() {
            Err(_) | Ok([]) => return Err(invalid(what, data)),
            Ok(&[file_id]) => (file_id, FileEmitKind::DTS),
            Ok(&[file_id, emit_kind]) => (file_id, FileEmitKind(emit_kind as u32)),
            Ok(ints) => {
                return Err(json_error(format!(
                    "invalid {what}: expected 1 or 2 integers, got {}",
                    ints.len()
                )));
            }
        };
        self.file_id = BuildInfoFileId(file_id as i32);
        self.emit_kind = emit_kind;
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoFilePendingEmit);

// Go: incremental/buildInfo.go:350 BuildInfoEmitSignature
// [fileId, signature] if different from file's signature
// fileId if file wasnt emitted
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoEmitSignature {
    pub file_id: BuildInfoFileId,
    pub signature: String, // Signature if it is different from file's Signature
    pub differs_only_in_dts_map: bool, // true if signature is different only in dtsMap value
    pub differs_in_options: bool, // true if signature is different in options used to emit file
}

impl BuildInfoEmitSignature {
    // Go: incremental/buildInfo.go:357 noEmitSignature
    #[must_use]
    pub fn no_emit_signature(&self) -> bool {
        self.signature.is_empty() && !self.differs_only_in_dts_map && !self.differs_in_options
    }

    // Go: incremental/buildInfo.go:361 toEmitSignature
    // PORT: Go `collections.SyncMap[tspath.Path, *emitSignature]` is a plain
    // map. Go dereferences a missing entry (nil pointer panic); so does the
    // `expect`.
    #[must_use]
    pub fn to_emit_signature(
        &self,
        path: &Path,
        emit_signatures: &FxHashMap<Path, EmitSignature>,
    ) -> EmitSignature {
        let mut signature = String::new();
        let mut signature_with_different_options: Option<Vec<String>> = None;
        if self.differs_only_in_dts_map {
            let mut list = Vec::with_capacity(1);
            let info = emit_signatures
                .get(path)
                .expect("emit signature for differsOnlyInDtsMap");
            list.push(info.signature.clone());
            signature_with_different_options = Some(list);
        } else if self.differs_in_options {
            let mut list = Vec::with_capacity(1);
            list.push(self.signature.clone());
            signature_with_different_options = Some(list);
        } else {
            signature = self.signature.clone();
        }
        EmitSignature {
            signature,
            signature_with_different_options,
        }
    }
}

impl Custom<Json> for BuildInfoEmitSignature {
    const NAME: &'static str = "incremental.BuildInfoEmitSignature";

    // Go: incremental/buildInfo.go:380 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        if self.no_emit_signature() {
            return self.file_id.marshal_json_to(enc);
        }
        enc.push('[');
        append_int(enc, i64::from(self.file_id.0));
        enc.push(',');
        if self.differs_only_in_dts_map {
            enc.push_str("[]");
        } else if self.differs_in_options {
            enc.push('[');
            append_json_quote(enc, &self.signature);
            enc.push(']');
        } else {
            append_json_quote(enc, &self.signature);
        }
        enc.push(']');
        Ok(())
    }

    // Go: incremental/buildInfo.go:398 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        *self = BuildInfoEmitSignature::default();
        if let Ok(file_id) = unmarshal_bytes(data) {
            self.file_id = file_id;
            return Ok(());
        }
        let what = "BuildInfoEmitSignature";
        let mut items: Vec<CompilerOptionsValue> =
            unmarshal_bytes(data).map_err(|_| invalid(what, data))?;
        let [id, signature] = &mut items[..] else {
            return Err(json_error(format!(
                "invalid {what}: expected 2 elements, got {}",
                items.len()
            )));
        };
        // Go `BuildInfoFileId(id)` converts float64 to int by truncation.
        let CompilerOptionsValue::Number(id) = id else {
            return Err(json_error(format!(
                "invalid fileId in {what}: expected float64"
            )));
        };
        self.file_id = BuildInfoFileId(*id as i32);
        let signature = match signature {
            CompilerOptionsValue::List(list) => match &mut list[..] {
                [] => {
                    self.differs_only_in_dts_map = true;
                    return Ok(());
                }
                [signature] => {
                    self.differs_in_options = true;
                    signature
                }
                _ => {
                    return Err(json_error(format!(
                        "invalid signature in {what}: expected string or []string with 0 or 1 element, got {} elements",
                        list.len()
                    )));
                }
            },
            signature => signature,
        };
        let CompilerOptionsValue::String(signature) = signature else {
            return Err(json_error(format!(
                "invalid signature in {what}: expected string or []string"
            )));
        };
        self.signature = std::mem::take(signature);
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoEmitSignature);

// Go: incremental/buildInfo.go:452 BuildInfoResolvedRoot
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoResolvedRoot {
    pub resolved: BuildInfoFileId,
    pub root: BuildInfoFileId,
}

impl Custom<Json> for BuildInfoResolvedRoot {
    const NAME: &'static str = "incremental.BuildInfoResolvedRoot";

    // Go: incremental/buildInfo.go:457 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        write_pair(enc, self.resolved.0, i64::from(self.root.0));
        Ok(())
    }

    // Go: incremental/buildInfo.go:461 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = read_elem(dec)?;
        let (resolved, root) =
            read_pair(data).map_err(|_| invalid("BuildInfoResolvedRoot", data))?;
        self.resolved = BuildInfoFileId(resolved);
        self.root = BuildInfoFileId(root);
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoResolvedRoot);

// Go: incremental/buildInfo.go:473 BuildInfo
// PORT: Go `*collections.OrderedMap[string, any]` is
// `Option<IndexMap<String, CompilerOptionsValue>>`. Go `any` values read
// from JSON are `Nil`, `Bool`, `Number`, `String`, `List` or `Map`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildInfo {
    pub version: String,

    // Common between incremental and tsc -b buildinfo for non incremental programs
    pub errors: bool,
    pub check_pending: bool,
    pub root: Option<Vec<BuildInfoRoot>>,
    pub package_jsons: Option<Vec<String>>,
    pub missing_package_jsons: Option<Vec<String>>,
    pub content_mapper_identities: Option<Vec<String>>,

    // IncrementalProgram info
    pub file_names: Option<Vec<String>>,
    pub file_infos: Option<Vec<BuildInfoFileInfo>>,
    pub file_ids_list: Option<Vec<Vec<BuildInfoFileId>>>,
    pub options: Option<IndexMap<String, CompilerOptionsValue>>,
    /// Effect-TS/tsgo patch 028: the Effect plugin options of the program
    /// (`EffectPluginOptions::to_value`), so a change to them invalidates
    /// the cached semantic diagnostics.
    pub effect: Option<CompilerOptionsValue>,
    pub referenced_map: Option<Vec<BuildInfoReferenceMapEntry>>,
    pub semantic_diagnostics_per_file: Option<Vec<BuildInfoSemanticDiagnostic>>,
    pub emit_diagnostics_per_file: Option<Vec<BuildInfoDiagnosticsOfFilePtr>>,
    pub change_file_set: Option<Vec<BuildInfoFileId>>,
    pub affected_files_pending_emit: Option<Vec<BuildInfoFilePendingEmit>>,
    pub latest_changed_dts_file: String, // Because this is only output file in the program, we dont need fileId to deduplicate name
    pub emit_signatures: Option<Vec<BuildInfoEmitSignature>>,
    pub resolved_root: Option<Vec<BuildInfoResolvedRoot>>,

    // NonIncrementalProgram info
    pub semantic_errors: bool,
}

json_struct!("incremental" BuildInfo {
    version: "version" omitzero,
    errors: "errors" omitzero,
    check_pending: "checkPending" omitzero,
    root: "root" omitzero,
    package_jsons: "packageJsons" omitzero,
    missing_package_jsons: "missingPackageJsons" omitzero,
    content_mapper_identities: "contentMapperIdentities" omitzero,
    file_names: "fileNames" omitzero,
    file_infos: "fileInfos" omitzero,
    file_ids_list: "fileIdsList" omitzero,
    options: "options" omitzero,
    effect: "effect" omitzero,
    referenced_map: "referencedMap" omitzero,
    semantic_diagnostics_per_file: "semanticDiagnosticsPerFile" omitzero,
    emit_diagnostics_per_file: "emitDiagnosticsPerFile" omitzero,
    change_file_set: "changeFileSet" omitzero,
    affected_files_pending_emit: "affectedFilesPendingEmit" omitzero,
    latest_changed_dts_file: "latestChangedDtsFile" omitzero,
    emit_signatures: "emitSignatures" omitzero,
    resolved_root: "resolvedRoot" omitzero,
    semantic_errors: "semanticErrors" omitzero,
});

// Go: incremental/buildInfo.go:508 ContentMapperIdentities (tsgo#4712)
// ContentMapperIdentities returns the project's sorted mapper transform identities. A nil project means
// the compiler host has no configured content mappers.
// PORT: Go nil (the slice and the project) is `None`.
pub fn content_mapper_identities(
    project: Option<&dyn contentmapper::Project>,
) -> Result<Option<Vec<String>>, GoError> {
    match project {
        None => Ok(None),
        Some(project) => project.identities().map(Some),
    }
}

// Go: core/version.go Version, with Effect-TS/tsgo patch 021
/// The version that build info records, and must record to be reused.
/// `effect` is whether the program runs the Effect rules
/// (`rulerunner::enabled_options`). Effect-TS/tsgo adds
/// "+effect-tsgo.<version>" to every version its binary reports. tsc-rs adds
/// it only when the rules run, so plain build info stays tsgo's. Plain tsgo
/// and tsc-rs without the rules then see Effect build info as from another
/// version and check again: they do not read Effect diagnostics that plain
/// tsgo cannot print ("Unknown diagnostic message"). In the same way, tsc-rs
/// with the rules checks again after a build without them, for example a
/// standalone API build.
#[must_use]
pub fn build_info_version(effect: bool) -> std::borrow::Cow<'static, str> {
    if effect {
        format!(
            "{}+effect-tsgo.{}",
            version(),
            crate::effect::etscore::EFFECT_VERSION
        )
        .into()
    } else {
        version().into()
    }
}

impl BuildInfo {
    // Go: incremental/buildInfo.go:502 IsValidVersion
    // PORT: `effect` is whether the reading program runs the Effect rules
    // (`build_info_version`). Build info with Effect options and the plain
    // version is from tsc-rs before effectfix2 (Theo PR #4), which did not
    // add the suffix. effect-tsgo sees another version there and builds
    // again. A program without the rules does the same, so it does not reuse
    // those Effect diagnostics (a standalone API process).
    #[must_use]
    pub fn is_valid_version(&self, effect: bool) -> bool {
        self.version == build_info_version(effect) && (effect || self.effect.is_none())
    }

    // Go: incremental/buildInfo.go:517 ContentMapperIdentitiesMatch (tsgo#4712)
    // ContentMapperIdentitiesMatch reports whether the content mapper identities recorded in this build info
    // match the given current identities (as produced by ContentMapperIdentities).
    // PORT: Go `slices.Equal` treats nil and empty alike, as `unwrap_or_default` does.
    #[must_use]
    pub fn content_mapper_identities_match(&self, current: Option<&[String]>) -> bool {
        self.content_mapper_identities
            .as_deref()
            .unwrap_or_default()
            == current.unwrap_or_default()
    }

    // Go: incremental/buildInfo.go:521 IsIncremental
    // PORT: the Go nil receiver check is the caller's `Option`.
    #[must_use]
    pub fn is_incremental(&self) -> bool {
        self.file_names
            .as_ref()
            .is_some_and(|names| !names.is_empty())
    }

    // Go: incremental/buildInfo.go:536 fileName
    // PORT: an id out of range gives "", as in Go.
    #[must_use]
    pub fn file_name(&self, file_id: BuildInfoFileId) -> &str {
        let file_names = self.file_names.as_deref().unwrap_or_default();
        if file_id.0 < 1 || file_id.0 as usize > file_names.len() {
            return "";
        }
        &file_names[(file_id.0 - 1) as usize]
    }

    // Go: incremental/buildInfo.go:543 fileInfo
    // PORT: an id out of range gives `None` (Go nil).
    #[must_use]
    pub fn file_info(&self, file_id: BuildInfoFileId) -> Option<&BuildInfoFileInfo> {
        let file_infos = self.file_infos.as_deref().unwrap_or_default();
        if file_id.0 < 1 || file_id.0 as usize > file_infos.len() {
            return None;
        }
        Some(&file_infos[(file_id.0 - 1) as usize])
    }

    // Go: incremental/buildInfo.go:550 GetCompilerOptions
    #[must_use]
    pub fn get_compiler_options(&self, build_info_directory: &str) -> CompilerOptions {
        let mut options = CompilerOptions::default();
        for (option, value) in self.options.iter().flatten() {
            if !build_info_directory.is_empty() {
                let (result, ok) = convert_option_to_absolute_path(
                    option,
                    value,
                    &COMMAND_LINE_COMPILER_OPTIONS_MAP,
                    build_info_directory,
                );
                if ok {
                    parse_compiler_options(option, result, &mut options);
                    continue;
                }
            }
            parse_compiler_options(option, value.clone(), &mut options);
        }
        // Effect-TS/tsgo patch 028.
        options.effect = self
            .effect
            .as_ref()
            .and_then(crate::effect::etscore::EffectPluginOptions::from_value)
            .map(std::sync::Arc::new);
        options
    }

    // Go: incremental/buildInfo.go:578 IsEmitPending
    #[must_use]
    pub fn is_emit_pending(
        &self,
        resolved: &ParsedCommandLine,
        build_info_directory: &str,
    ) -> bool {
        // Some of the emit files like source map or dts etc are not yet done
        if !resolved.compiler_options().no_emit.is_true()
            || resolved.compiler_options().get_emit_declarations()
        {
            let mut pending_emit = get_pending_emit_kind_with_options(
                resolved.compiler_options(),
                &self.get_compiler_options(build_info_directory),
            );
            if resolved.compiler_options().no_emit.is_true() {
                pending_emit &= FileEmitKind::DTS_ERRORS;
            }
            return !pending_emit.is_empty();
        }
        false
    }

    // Go: incremental/buildInfo.go:590 GetPackageJsons
    pub fn get_package_jsons(&self, build_info_directory: &str) -> impl Iterator<Item = String> {
        get_normalized_paths(self.package_jsons.as_deref(), build_info_directory)
    }

    // Go: incremental/buildInfo.go:594 GetMissingPackageJsons
    pub fn get_missing_package_jsons(
        &self,
        build_info_directory: &str,
    ) -> impl Iterator<Item = String> {
        get_normalized_paths(self.missing_package_jsons.as_deref(), build_info_directory)
    }

    // Go: incremental/buildInfo.go:608 GetBuildInfoRootInfoReader
    #[must_use]
    pub fn get_build_info_root_info_reader(
        &self,
        build_info_directory: &str,
        compare_path_options: &ComparePathsOptions,
    ) -> BuildInfoRootInfoReader {
        let file_count = self.file_names.as_ref().map_or(0, Vec::len);
        let mut resolved_root_file_infos: FxHashMap<Path, BuildInfoFileInfo> =
            FxHashMap::with_capacity_and_hasher(file_count, Default::default());
        // Roots of the File
        let mut root_to_resolved: FxIndexMap<Path, Path> =
            FxIndexMap::with_capacity_and_hasher(file_count, Default::default());
        let mut resolved_to_root: FxHashMap<Path, Path> = FxHashMap::with_capacity_and_hasher(
            self.resolved_root.as_ref().map_or(0, Vec::len),
            Default::default(),
        );
        let to_path_fn = |file_name: &str| -> Path {
            to_path(
                file_name,
                build_info_directory,
                compare_path_options.use_case_sensitive_file_names,
            )
        };
        // ts#64159: the reader keeps the spelling of each root
        // (buildInfo.go:612 rootFileNames, :615 toFileName).
        let mut root_file_names: FxHashMap<Path, String> =
            FxHashMap::with_capacity_and_hasher(file_count, Default::default());
        let to_file_name = |file_name: &str| -> String {
            get_normalized_absolute_path(file_name, build_info_directory)
        };

        // Create map from resolvedRoot to Root
        for resolved in self.resolved_root.iter().flatten() {
            let resolved_root = self.file_name(resolved.resolved);
            let root = self.file_name(resolved.root);
            if !resolved_root.is_empty() && !root.is_empty() {
                let root_path = to_path_fn(root);
                resolved_to_root.insert(to_path_fn(resolved_root), root_path.clone());
                root_file_names.insert(root_path, to_file_name(root));
            }
        }

        let mut add_root = |resolved_root: &str, file_info: Option<&BuildInfoFileInfo>| {
            if resolved_root.is_empty() {
                return;
            }
            let resolved_root_path = to_path_fn(resolved_root);
            if let Some(root_path) = resolved_to_root.get(&resolved_root_path) {
                root_to_resolved.insert(root_path.clone(), resolved_root_path.clone());
            } else {
                root_to_resolved.insert(resolved_root_path.clone(), resolved_root_path.clone());
                root_file_names.insert(resolved_root_path.clone(), to_file_name(resolved_root));
            }
            if let Some(file_info) = file_info {
                resolved_root_file_infos.insert(resolved_root_path, file_info.clone());
            }
        };

        for root in self.root.iter().flatten() {
            if !root.non_incremental.is_empty() {
                add_root(&root.non_incremental, None);
            } else if root.end.0 == 0 {
                add_root(self.file_name(root.start), self.file_info(root.start));
            } else {
                for i in root.start.0..=root.end.0 {
                    let i = BuildInfoFileId(i);
                    add_root(self.file_name(i), self.file_info(i));
                }
            }
        }

        BuildInfoRootInfoReader {
            resolved_root_file_infos,
            root_file_names,
            root_to_resolved,
        }
    }
}

// Go: incremental/buildInfo.go:525 IsBuildInfoFileNameDefaultLibrary
#[must_use]
pub fn is_build_info_file_name_default_library(file_name: &str) -> bool {
    !path_is_relative(file_name) && !path_is_absolute(file_name)
}

// Go: incremental/buildInfo.go:529 ResolveBuildInfoFileName (ts#64159)
// A default library name (also the empty name) resolves in the default
// library directory, any other name against the build info directory.
// PORT: Go `RootedDirectoryPath.ResolveFile("")` gives the directory itself;
// `combine_paths` skips the empty part, so it gives the same name.
#[must_use]
pub fn resolve_build_info_file_name(
    file_name: &str,
    build_info_directory: &str,
    default_library_path: &str,
) -> String {
    if is_build_info_file_name_default_library(file_name) {
        return combine_paths(default_library_path, &[file_name]);
    }
    get_normalized_absolute_path(file_name, build_info_directory)
}

// Go: incremental/buildInfo.go:572 getNormalizedPaths (at 673a5f17d713; ts#64159 renames
// it getBuildInfoFileNames, incremental/buildInfo.go:598)
// PORT: both lifetimes stay separate (edition 2024 captures both) so the
// public getters can return this opaque type.
fn get_normalized_paths(
    paths: Option<&[String]>,
    build_info_directory: &str,
) -> impl Iterator<Item = String> {
    paths
        .unwrap_or_default()
        .iter()
        .map(move |path| get_normalized_absolute_path(path, build_info_directory))
}

// Go: incremental/buildInfo.go:669 BuildInfoRootInfoReader
#[derive(Clone, Debug, Default)]
pub struct BuildInfoRootInfoReader {
    pub resolved_root_file_infos: FxHashMap<Path, BuildInfoFileInfo>,
    /// ts#64159 (Go `rootFileNames`): the file name of each root path.
    pub root_file_names: FxHashMap<Path, String>,
    pub root_to_resolved: FxIndexMap<Path, Path>,
}

impl BuildInfoRootInfoReader {
    // Go: incremental/buildInfo.go:676 GetBuildInfoFileInfo
    // PORT: Go nil info is `None`; a missing root gives `(None, "")`.
    #[must_use]
    pub fn get_build_info_file_info(
        &self,
        input_file_path: &Path,
    ) -> (Option<&BuildInfoFileInfo>, Path) {
        if let Some(info) = self.resolved_root_file_infos.get(input_file_path) {
            return (Some(info), input_file_path.clone());
        }
        if let Some(resolved) = self.root_to_resolved.get(input_file_path) {
            return (
                self.resolved_root_file_infos.get(resolved),
                resolved.clone(),
            );
        }
        (None, Path::default())
    }

    // Go: incremental/buildInfo.go:686 Roots
    pub fn roots(&self) -> impl Iterator<Item = &Path> {
        self.root_to_resolved.keys()
    }

    // Go: incremental/buildInfo.go:690 RootFileName (ts#64159)
    /// The file name of the root `path`, as the build info spells it.
    #[must_use]
    pub fn root_file_name(&self, path: &Path) -> &str {
        self.root_file_names
            .get(path)
            .expect("root file name not found")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every buildinfo shape in one file: the three root forms, the three
    // file info forms, options with a map and a list, nested diagnostics,
    // the three pending emit forms and the four emit signature forms.
    const SAMPLE: &str = r#"{"version":"FakeTSVersion","errors":true,"checkPending":true,"root":[[2,3],4,"../x.ts"],"fileNames":["lib.d.ts","./a.ts","./b.ts","./c.ts","./d.ts"],"fileInfos":["abc",{"version":"v","signature":"s","affectsGlobalScope":true,"impliedNodeFormat":1},{"version":"v2","noSignature":true,"impliedNodeFormat":99},{"version":"v3"},"e"],"fileIdsList":[[2],[]],"options":{"composite":true,"module":199,"outDir":"./dist","paths":{"a":["b"]},"lib":["lib.es2022.d.ts"]},"referencedMap":[[3,1]],"semanticDiagnosticsPerFile":[1,[2,[{"pos":1,"end":2,"code":2322,"category":1,"messageKey":"k","messageArgs":["a\"\n"],"messageChain":[{"code":1,"messageKey":"m","repopulateInfo":{"kind":1,"moduleReference":"x","mode":99}}],"relatedInformation":[{"file":3,"pos":3,"end":4,"code":2728,"category":3,"messageKey":"r"}]}]]],"emitDiagnosticsPerFile":[[2,[{"end":1,"code":9010,"category":1,"messageKey":"i","skippedOnNoEmit":true}]]],"changeFileSet":[3],"affectedFilesPendingEmit":[2,[3],[4,17]],"latestChangedDtsFile":"./dist/a.d.ts","emitSignatures":[2,[3,"sig"],[4,[]],[5,["s2"]]],"resolvedRoot":[[2,5]],"semanticErrors":true}"#;

    #[test]
    fn round_trips_every_shape() {
        let mut info = BuildInfo::default();
        json_unmarshal(SAMPLE.as_bytes(), &mut info, &[]).unwrap();
        assert_eq!(json_marshal(&info, &[]).unwrap(), SAMPLE);

        let root = info.root.as_ref().unwrap();
        assert_eq!(
            (root[0].start, root[0].end),
            (BuildInfoFileId(2), BuildInfoFileId(3))
        );
        assert_eq!(root[2].non_incremental, "../x.ts");
        assert!(info.file_info(BuildInfoFileId(1)).unwrap().has_signature());
        assert!(
            info.file_info(BuildInfoFileId(3))
                .unwrap()
                .no_signature
                .is_some()
        );
        assert_eq!(
            info.file_info(BuildInfoFileId(4))
                .unwrap()
                .get_file_info()
                .signature,
            "v3"
        );
        let pending = info.affected_files_pending_emit.as_ref().unwrap();
        assert_eq!(pending[1].emit_kind, FileEmitKind::DTS);
        let signatures = info.emit_signatures.as_ref().unwrap();
        assert!(signatures[2].differs_only_in_dts_map);
        assert!(signatures[3].differs_in_options);
    }

    // The one-pass object decode (`BuildInfoFileInfoMembers`) gives what Go's
    // three decodes give, also where it fails and the Go path runs.
    #[test]
    fn file_info_object_decode_matches_go_order() {
        fn go_order(data: &[u8]) -> Option<BuildInfoFileInfo> {
            if let Ok(signature) = unmarshal_bytes::<String>(data) {
                return Some(BuildInfoFileInfo {
                    signature,
                    ..Default::default()
                });
            }
            if let Ok(no_signature) = unmarshal_bytes::<BuildInfoFileInfoNoSignature>(data)
                && no_signature.no_signature
            {
                return Some(BuildInfoFileInfo {
                    no_signature: Some(no_signature),
                    ..Default::default()
                });
            }
            let file_info = unmarshal_bytes::<BuildInfoFileInfoWithSignature>(data).ok()?;
            Some(BuildInfoFileInfo {
                file_info: Some(file_info),
                ..Default::default()
            })
        }
        for data in [
            r#"{"version":"v","signature":"s","affectsGlobalScope":true,"impliedNodeFormat":1}"#,
            r#"{"version":"v","noSignature":true,"impliedNodeFormat":99}"#,
            r#"{"version":"v","noSignature":false}"#,
            r#"{"version":"v","noSignature":true,"signature":"s"}"#,
            r#"{"version":"v","signature":1,"noSignature":true}"#,
            r#"{"version":"v","noSignature":"x","signature":"s"}"#,
            r#"{"version":null,"extra":[1,{"a":2}],"impliedNodeFormat":null}"#,
            r#"{"version":"v","version":"w"}"#,
            r#"{"version":1}"#,
            r#"{}"#,
        ] {
            let mut decoded = BuildInfoFileInfo::default();
            let got = json_unmarshal(data.as_bytes(), &mut decoded, &[])
                .ok()
                .map(|()| decoded);
            assert_eq!(got, go_order(data.as_bytes()), "{data}");
        }
    }

    // Go: incremental/buildinfo_path_test.go:20 TestBuildInfoPathJSONRoundTrip (ts#64159)
    // PORT: Go `BuildInfoPath` is a `String` here.
    #[test]
    fn test_build_info_path_json_round_trip() {
        let build_info = BuildInfo {
            root: Some(vec![BuildInfoRoot {
                non_incremental: "./src/root.ts".to_string(),
                ..Default::default()
            }]),
            package_jsons: Some(vec!["./package.json".to_string()]),
            missing_package_jsons: Some(vec!["../package.json".to_string()]),
            file_names: Some(vec![
                "./src/root.ts".to_string(),
                "lib.es5.d.ts".to_string(),
            ]),
            latest_changed_dts_file: "./dist/root.d.ts".to_string(),
            ..Default::default()
        };

        let data = json_marshal(&build_info, &[]).unwrap();
        assert_eq!(
            data,
            r#"{"root":["./src/root.ts"],"packageJsons":["./package.json"],"missingPackageJsons":["../package.json"],"fileNames":["./src/root.ts","lib.es5.d.ts"],"latestChangedDtsFile":"./dist/root.d.ts"}"#
        );

        let mut round_tripped = BuildInfo::default();
        json_unmarshal(data.as_bytes(), &mut round_tripped, &[]).unwrap();
        assert_eq!(round_tripped.root, build_info.root);
        assert_eq!(round_tripped.package_jsons, build_info.package_jsons);
        assert_eq!(
            round_tripped.missing_package_jsons,
            build_info.missing_package_jsons
        );
        assert_eq!(round_tripped.file_names, build_info.file_names);
        assert_eq!(
            round_tripped.latest_changed_dts_file,
            build_info.latest_changed_dts_file
        );
    }

    // PORT: no Go test. incremental/buildInfo.go:529 ResolveBuildInfoFileName
    // (ts#64159): the empty name and a default library name resolve in the
    // default library directory, and the bundled `Stat` of that directory has
    // the zero mtime (bundled/embed.go:85-89). build/buildtask.go:892
    // getLatestChangedDtsMTime needs both.
    #[test]
    fn resolve_build_info_file_name_of_default_library_names() {
        let lib = crate::frontend::bundled::lib_path();
        let resolve = |name: &str| resolve_build_info_file_name(name, "/p/out", &lib);
        assert_eq!(resolve(""), lib);
        assert_eq!(resolve("lib.es5.d.ts"), format!("{lib}/lib.es5.d.ts"));
        assert_eq!(resolve("./dist/a.d.ts"), "/p/out/dist/a.d.ts");
        assert_eq!(resolve("../a.d.ts"), "/p/a.d.ts");
        assert_eq!(resolve("/q/a.d.ts"), "/q/a.d.ts");

        // A `noembed` build reads the libs from disk.
        if crate::frontend::bundled::EMBEDDED {
            let fs = crate::frontend::bundled::wrap_fs(crate::frontend::vfs::osvfs_fs());
            let stat = fs.stat(&lib).expect("the default library directory");
            assert!(stat.is_dir());
            assert_eq!(stat.mod_time(), None);
        }
    }

    #[test]
    fn rejects_invalid_shapes() {
        let mut info = BuildInfo::default();
        assert!(json_unmarshal(br#"{"root":[[1,2,3]]}"#, &mut info, &[]).is_err());
        assert!(json_unmarshal(br#"{"root":[1.5]}"#, &mut info, &[]).is_err());
        assert!(json_unmarshal(br#"{"emitSignatures":[[1,[1]]]}"#, &mut info, &[]).is_err());
    }
}
