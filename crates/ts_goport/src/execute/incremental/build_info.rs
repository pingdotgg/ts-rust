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
//! - Many values have more than one JSON form. A Go `UnmarshalJSON` tries
//!   to decode one form after the other. The forms start with different
//!   characters, so a `read` here takes the form of the first character, and
//!   reads the value once. It starts from the zero value of the type, as
//!   each element of a Go slice does.
//! - No one sees the text of an error (`parse_build_info` gives no build
//!   info then, as Go's `ReadBuildInfo`), so there is one: `invalid`.

use super::hash::*;
use crate::contentmapper;
use crate::frontend::json::append_json_quote;
use crate::frontend::json_ext::{JsonValue, append_int};
use crate::frontend::json_shape::{self, Custom, Json, OMIT_ZERO};
use crate::frontend::prelude::*;
use crate::gostd::GoError;
use goport_cell::shape::{Mut, Ref};
use goport_util::json_struct;
// `vfs::FileInfo` is also in the frontend prelude.
use super::hash::FileInfo;

/// The error of a value that has no valid form (see the module doc).
#[cold]
fn invalid() -> JsonError {
    JsonError::new("invalid build info")
}

/// Reads an array and gives its length: `read` reads each element, and gets
/// its index.
fn read_array(
    dec: &mut JsonDecoder<'_>,
    read: &mut dyn FnMut(&mut JsonDecoder<'_>, usize) -> Result<(), JsonError>,
) -> Result<usize, JsonError> {
    if dec.peek_kind() != b'[' {
        return Err(invalid());
    }
    dec.read_token()?;
    let mut len = 0;
    while dec.peek_kind() != b']' {
        read(dec, len)?;
        len += 1;
    }
    dec.read_token()?;
    Ok(len)
}

/// Go `[2]int`, for two ids.
fn read_pair(
    dec: &mut JsonDecoder<'_>,
    a: &mut BuildInfoFileId,
    b: &mut BuildInfoFileId,
) -> Result<(), JsonError> {
    let len = read_array(dec, &mut |dec, i| match i {
        0 => a.read(dec),
        1 => b.read(dec),
        _ => Err(invalid()),
    })?;
    if len == 2 { Ok(()) } else { Err(invalid()) }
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
                    return Err(JsonError::new(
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

    // PORT: Go `int` is 64 bits. An id that does not fit in 32 bits is no file
    // of the build info: Go panics on the index, here it is an error (the
    // reader then returns no buildinfo).
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        self.0.unmarshal_json_from(dec)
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
        match dec.peek_kind() {
            b'[' => read_pair(dec, &mut self.start, &mut self.end),
            b'0' => self.start.read(dec),
            b'"' => self.non_incremental.unmarshal_json_from(dec),
            // Go keeps a nil element of the list. Here it is a root without
            // a file.
            b'n' => dec.skip_value(),
            _ => Err(invalid()),
        }
    }
}
goport_cell::shape_custom!(Json, BuildInfoRoot);

// Go: incremental/buildInfo.go:98 BuildInfoFileInfo, with
// incremental/buildInfo.go:81 buildInfoFileInfoNoSignature and
// incremental/buildInfo.go:91 buildInfoFileInfoWithSignature
/// The JSON of a `FileInfo`:
/// - the signature alone, when it is the version and the other members have
///   their usual values (Go `signature`)
/// - an object with `"noSignature":true`, when there is no signature (Go
///   `noSignature`)
/// - an object (Go `fileInfo`), with the member `signature` only when it is
///   not the version
///
/// PORT: Go keeps the form that it read. `None` is the form `""`: Go reads
/// it as a `BuildInfoFileInfo` with only nil parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildInfoFileInfo(Option<FileInfo>);

/// The members of the two object forms of a `BuildInfoFileInfo`. Go decodes
/// the object once for each form, and each form skips the member that it
/// does not know. So the value of `signature` is read only when the form has
/// it.
#[derive(Default)]
struct BuildInfoFileInfoMembers {
    version: String,
    signature: JsonValue,
    no_signature: JsonValue,
    affects_global_scope: bool,
    implied_node_format: ResolutionMode,
}

json_struct!("incremental" BuildInfoFileInfoMembers {
    version: "version" omitzero,
    signature: "signature" omitzero,
    no_signature: "noSignature" omitzero,
    affects_global_scope: "affectsGlobalScope" omitzero,
    implied_node_format: "impliedNodeFormat" omitzero,
});

impl BuildInfoFileInfo {
    // Go: incremental/buildInfo.go:104 newBuildInfoFileInfo
    #[must_use]
    pub fn new(file_info: &FileInfo) -> Self {
        BuildInfoFileInfo(Some(file_info.clone()))
    }

    // Go: incremental/buildInfo.go:125 GetFileInfo
    // PORT: the Go nil receiver check is the caller's `Option`.
    #[must_use]
    pub fn get_file_info(&self) -> &FileInfo {
        match &self.0 {
            Some(file_info) => file_info,
            // Go loads `b.fileInfo.signature` of a nil `fileInfo`.
            None => crate::core::go_nil_dereference_at(0x18),
        }
    }

    // Go: incremental/buildInfo.go:151 HasSignature
    /// True for the form that is the signature alone.
    #[must_use]
    pub fn has_signature(&self) -> bool {
        self.0.as_ref().is_some_and(|info| {
            info.version == info.signature
                && !info.affects_global_scope
                && info.implied_node_format == RESOLUTION_MODE_COMMON_JS
        })
    }
}

impl Custom<Json> for BuildInfoFileInfo {
    const NAME: &'static str = "incremental.BuildInfoFileInfo";

    // Go: incremental/buildInfo.go:155 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let Some(info) = &self.0 else {
            enc.push_str("null");
            return Ok(());
        };
        if self.has_signature() {
            append_json_quote(enc, &info.signature);
            return Ok(());
        }
        let same = String::new();
        let signature = if info.signature == info.version {
            &same
        } else {
            &info.signature
        };
        json_shape::write_object(
            enc,
            &[
                ("version", OMIT_ZERO, Ref::new(&info.version)),
                ("signature", OMIT_ZERO, Ref::new(signature)),
                (
                    "noSignature",
                    OMIT_ZERO,
                    Ref::new(&info.signature.is_empty()),
                ),
                (
                    "affectsGlobalScope",
                    OMIT_ZERO,
                    Ref::new(&info.affects_global_scope),
                ),
                (
                    "impliedNodeFormat",
                    OMIT_ZERO,
                    Ref::new(&info.implied_node_format),
                ),
            ],
        )
    }

    // Go: incremental/buildInfo.go:165 UnmarshalJSON
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let mut info = FileInfo::default();
        match dec.peek_kind() {
            b'"' => {
                info.version.unmarshal_json_from(dec)?;
                if info.version.is_empty() {
                    return Ok(());
                }
                info.signature.clone_from(&info.version);
                info.implied_node_format = RESOLUTION_MODE_COMMON_JS;
            }
            b'{' => {
                let mut members = BuildInfoFileInfoMembers::default();
                members.unmarshal_json_from(dec)?;
                info.version = members.version;
                info.affects_global_scope = members.affects_global_scope;
                info.implied_node_format = members.implied_node_format;
                if members.no_signature.0 != b"true" {
                    if !members.signature.0.is_empty() {
                        json_unmarshal(&members.signature.0, &mut info.signature, &[])?;
                    }
                    if info.signature.is_empty() {
                        info.signature.clone_from(&info.version);
                    }
                }
            }
            _ => return Err(invalid()),
        }
        self.0 = Some(info);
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
        let mut list = BuildInfoFileId::default();
        read_pair(dec, &mut self.file_id, &mut list)?;
        self.file_id_list_id = BuildInfoFileIdListId(list.0);
        Ok(())
    }
}
goport_cell::shape_custom!(Json, BuildInfoReferenceMapEntry);

// Go: incremental/buildInfo.go:205 BuildInfoDiagnostic and
// incremental/snapshot.go:133 buildInfoDiagnosticWithFileName
// PORT: Go `diagnostics.Category` (int32) is stored as `i32`, so the zero
// value (`CategoryWarning`) is omitted like in Go. Go `diagnostics.Key` is
// `String`.
// PORT: the two Go structs are the same but for `file`: a build info has the
// file id, a snapshot has the path. One struct has both, so a list goes from
// one to the other by a change of only that field
// (`ToBuildInfo::to_build_info_diagnostics_from_file_name_diagnostics`,
// `ToSnapshot::to_diagnostics_or_build_info_diagnostics_with_file_name`).
// PORT: the Go slices are `Option`s, because the build info leaves out a nil
// slice but writes an empty one (`omitzero`). A read empty list stays empty
// in the snapshot (`core.Map`, buildinfotosnapshot.go:85 to :87), so it is
// written again as `[]` (snapshottobuildinfo.go:140 to :142).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildInfoDiagnostic {
    // BuildInfoFileId if it is for a File thats other than its stored for
    pub file: BuildInfoFileId,
    // filename if it is for a File thats other than its stored for
    /// The path of `file`, in a snapshot.
    pub file_path: Path,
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
    code: "code" omitzero,
    category: "category" omitzero,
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
} skip { file_path });

impl BuildInfoDiagnostic {
    /// Calls `f` with each diagnostic of `list`, then with those of its
    /// message chain and its related information.
    pub fn for_each_mut(list: &mut [Self], f: &mut dyn FnMut(&mut Self)) {
        for diagnostic in list {
            f(diagnostic);
            for nested in [
                &mut diagnostic.message_chain,
                &mut diagnostic.related_information,
            ] {
                Self::for_each_mut(nested.as_deref_mut().unwrap_or_default(), f);
            }
        }
    }
}

// Go: incremental/buildInfo.go:225 BuildInfoRepopulateInfo
// PORT: the Go struct has the fields of `ast.RepopulateDiagnosticInfo`, so
// that type is used here (Go `toBuildInfoRepopulateInfo` and
// `fromBuildInfoRepopulateInfo` copy the fields).
pub type BuildInfoRepopulateInfo = RepopulateDiagnosticInfo;

goport_cell::shape_newtype!(
    Json,
    RepopulateDiagnosticKind,
    "ast.RepopulateDiagnosticKind"
);
json_struct!("incremental" BuildInfoRepopulateInfo {
    kind: "kind" plain,
    module_reference: "moduleReference" omitzero,
    mode: "mode" omitzero,
    package_name: "packageName" omitzero,
});

// Go: incremental/buildInfo.go:232 BuildInfoDiagnosticsOfFile
#[derive(Clone, Debug, Default, PartialEq)]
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
        let len = read_array(dec, &mut |dec, i| match i {
            0 => self.file_id.read(dec),
            1 => self.diagnostics.unmarshal_json_from(dec),
            _ => Err(invalid()),
        })?;
        if len == 2 { Ok(()) } else { Err(invalid()) }
    }
}
goport_cell::shape_custom!(Json, BuildInfoDiagnosticsOfFile);

/// Go `*BuildInfoDiagnosticsOfFile`, an element of
/// `BuildInfo.EmitDiagnosticsPerFile`. `None` is Go nil.
// PORT: `setEmitDiagnostics` keeps each `toBuildInfoDiagnosticsOfFile`
// result, and that is nil for a file whose cached lists are both empty. Go
// marshals the nil element as `null`. Field reads go through `Deref`, which
// panics on nil like a Go nil pointer dereference.
#[derive(Clone, Debug, Default, PartialEq)]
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

// Go: incremental/buildInfo.go:268 BuildInfoSemanticDiagnostic
#[derive(Clone, Debug, Default, PartialEq)]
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
        match dec.peek_kind() {
            b'0' => self.file_id.read(dec),
            _ => self.diagnostics.insert(Default::default()).read(dec),
        }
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
        if dec.peek_kind() == b'0' {
            return self.file_id.read(dec);
        }
        self.emit_kind = FileEmitKind::DTS;
        let len = read_array(dec, &mut |dec, i| match i {
            0 => self.file_id.read(dec),
            1 => {
                let mut emit_kind = BuildInfoFileId::default();
                emit_kind.read(dec)?;
                self.emit_kind = FileEmitKind(emit_kind.0.cast_unsigned());
                Ok(())
            }
            _ => Err(invalid()),
        })?;
        if len == 0 { Err(invalid()) } else { Ok(()) }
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
    // map. Go loads `info.signature` of a missing entry, a nil pointer.
    #[must_use]
    pub fn to_emit_signature(
        &self,
        path: &Path,
        emit_signatures: &FxHashMap<Path, EmitSignature>,
    ) -> EmitSignature {
        let signature = if self.differs_only_in_dts_map {
            emit_signatures
                .get(path)
                .unwrap_or_else(|| crate::core::go_nil_dereference_at(0x8))
                .same_options_signature()
        } else {
            &self.signature
        };
        EmitSignature {
            signature: signature.to_owned(),
            with_different_options: self.differs_only_in_dts_map || self.differs_in_options,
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
        if dec.peek_kind() == b'0' {
            return self.file_id.read(dec);
        }
        let len = read_array(dec, &mut |dec, i| match (i, dec.peek_kind()) {
            // Go `BuildInfoFileId(id)` converts float64 to int by truncation.
            (0, b'0') => {
                let mut id = 0f64;
                id.unmarshal_json_from(dec)?;
                if id.abs() > f64::from(i32::MAX) {
                    return Err(invalid());
                }
                self.file_id = BuildInfoFileId(id as i32);
                Ok(())
            }
            (1, b'"') => self.signature.unmarshal_json_from(dec),
            (1, b'[') => {
                let len = read_array(dec, &mut |dec, i| match (i, dec.peek_kind()) {
                    (0, b'"') => self.signature.unmarshal_json_from(dec),
                    _ => Err(invalid()),
                })?;
                self.differs_only_in_dts_map = len == 0;
                self.differs_in_options = len == 1;
                Ok(())
            }
            _ => Err(invalid()),
        })?;
        if len == 2 { Ok(()) } else { Err(invalid()) }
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
        read_pair(dec, &mut self.resolved, &mut self.root)
    }
}
goport_cell::shape_custom!(Json, BuildInfoResolvedRoot);

/// The items of a list of the build info or the snapshot. An absent list (Go
/// nil) has none.
pub(super) fn items<T>(list: &Option<Vec<T>>) -> &[T] {
    list.as_deref().unwrap_or_default()
}

/// The member of `BuildInfo::options` that is no declared compiler option: the
/// directory of the config that has `paths` (ts#64712).
pub(super) const PATHS_BASE_PATH: &str = "pathsBasePath";

// Go: incremental/buildInfo.go:481 BuildInfo
// PORT: Go `*BuildInfoCompilerOptions` (ts#64712) is
// `Option<IndexMap<String, CompilerOptionsValue>>`. Go `any` values read
// from JSON are `Nil`, `Bool`, `Number`, `String`, `List` or `Map`. Go has the
// type to keep the order of the members of `paths`, which a `Map` keeps too.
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

// Go: incremental/buildInfo.go:516 ContentMapperIdentities (tsgo#4712)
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
    // Go: incremental/buildInfo.go:510 IsValidVersion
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

    // Go: incremental/buildInfo.go:525 ContentMapperIdentitiesMatch (tsgo#4712)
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

    // Go: incremental/buildInfo.go:529 IsIncremental
    // PORT: the Go nil receiver check is the caller's `Option`.
    #[must_use]
    pub fn is_incremental(&self) -> bool {
        self.file_names
            .as_ref()
            .is_some_and(|names| !names.is_empty())
    }

    // Go: incremental/buildInfo.go:544 fileName
    // PORT: an id out of range gives "", as in Go.
    #[must_use]
    pub fn file_name(&self, file_id: BuildInfoFileId) -> &str {
        let file_names = self.file_names.as_deref().unwrap_or_default();
        if file_id.0 < 1 || file_id.0 as usize > file_names.len() {
            return "";
        }
        &file_names[(file_id.0 - 1) as usize]
    }

    // Go: incremental/buildInfo.go:551 fileInfo
    // PORT: an id out of range gives `None` (Go nil).
    #[must_use]
    pub fn file_info(&self, file_id: BuildInfoFileId) -> Option<&BuildInfoFileInfo> {
        let file_infos = self.file_infos.as_deref().unwrap_or_default();
        if file_id.0 < 1 || file_id.0 as usize > file_infos.len() {
            return None;
        }
        Some(&file_infos[(file_id.0 - 1) as usize])
    }

    // Go: incremental/buildInfo.go:558 GetCompilerOptions (ts#64712)
    #[must_use]
    pub fn get_compiler_options(&self, build_info_directory: &str) -> CompilerOptions {
        let mut options = CompilerOptions::default();
        for (option, value) in self.options.iter().flatten() {
            if option == PATHS_BASE_PATH {
                let path = parse_string(value);
                if !path.is_empty() && !build_info_directory.is_empty() {
                    options.paths_base_path =
                        get_normalized_absolute_path(&path, build_info_directory);
                }
                continue;
            }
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
            // Go: tsoptions/rawcompileroptions.go:39 UnmarshalRawCompilerOptions
            // Only the object of "paths" is an ordered map.
            let value = match value.clone() {
                CompilerOptionsValue::Map(map) if option != "paths" => {
                    CompilerOptionsValue::GoMap(map)
                }
                value => value,
            };
            parse_compiler_options(option, value, &mut options);
        }
        // Effect-TS/tsgo patch 028.
        options.effect = self
            .effect
            .as_ref()
            .and_then(crate::effect::etscore::EffectPluginOptions::from_value)
            .map(std::sync::Arc::new);
        options
    }

    // Go: incremental/buildInfo.go:595 IsEmitPending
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

    // Go: incremental/buildInfo.go:607 GetPackageJsons
    pub fn get_package_jsons(&self, build_info_directory: &str) -> impl Iterator<Item = String> {
        get_normalized_paths(self.package_jsons.as_deref(), build_info_directory)
    }

    // Go: incremental/buildInfo.go:611 GetMissingPackageJsons
    pub fn get_missing_package_jsons(
        &self,
        build_info_directory: &str,
    ) -> impl Iterator<Item = String> {
        get_normalized_paths(self.missing_package_jsons.as_deref(), build_info_directory)
    }

    // Go: incremental/buildInfo.go:625 GetBuildInfoRootInfoReader
    #[must_use]
    pub fn get_build_info_root_info_reader(
        &self,
        build_info_directory: &str,
        compare_path_options: &ComparePathsOptions,
    ) -> BuildInfoRootInfoReader {
        let to_path_fn = |file_name: &str| -> Path {
            to_path(
                file_name,
                build_info_directory,
                compare_path_options.use_case_sensitive_file_names,
            )
        };
        let mut reader = BuildInfoRootInfoReader::default();
        let file_count = self.file_names.as_ref().map_or(0, Vec::len);
        reader.resolved_root_file_infos.reserve(file_count);
        reader.roots.reserve(file_count);

        // Create map from resolvedRoot to Root
        let mut resolved_to_root: FxHashMap<Path, (Path, &str)> = FxHashMap::default();
        for resolved in self.resolved_root.iter().flatten() {
            let resolved_root = self.file_name(resolved.resolved);
            let root = self.file_name(resolved.root);
            if !resolved_root.is_empty() && !root.is_empty() {
                resolved_to_root.insert(to_path_fn(resolved_root), (to_path_fn(root), root));
            }
        }

        let mut add_root = |resolved_root: &str, file_id: BuildInfoFileId| {
            if resolved_root.is_empty() {
                return;
            }
            let resolved_root_path = to_path_fn(resolved_root);
            let (root_path, root) = resolved_to_root
                .get(&resolved_root_path)
                .cloned()
                .unwrap_or_else(|| (resolved_root_path.clone(), resolved_root));
            reader.roots.insert(
                root_path,
                BuildInfoRootOfReader {
                    // ts#64159: the reader keeps the spelling of each root
                    // (buildInfo.go:689 rootFileNames, :632 toFileName).
                    file_name: get_normalized_absolute_path(root, build_info_directory),
                    resolved: resolved_root_path.clone(),
                },
            );
            if self.file_info(file_id).is_some() {
                reader
                    .resolved_root_file_infos
                    .insert(resolved_root_path, file_id);
            }
        };
        for root in self.root.iter().flatten() {
            if !root.non_incremental.is_empty() {
                add_root(&root.non_incremental, BuildInfoFileId::default());
            } else {
                let end = if root.end.0 == 0 {
                    root.start
                } else {
                    root.end
                };
                for i in root.start.0..=end.0 {
                    let i = BuildInfoFileId(i);
                    add_root(self.file_name(i), i);
                }
            }
        }
        reader
    }
}

// Go: incremental/buildInfo.go:533 IsBuildInfoFileNameDefaultLibrary
#[must_use]
pub fn is_build_info_file_name_default_library(file_name: &str) -> bool {
    !path_is_relative(file_name) && !path_is_absolute(file_name)
}

// Go: incremental/buildInfo.go:537 ResolveBuildInfoFileName (ts#64159)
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
// it getBuildInfoFileNames, incremental/buildInfo.go:615)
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

// Go: incremental/buildInfo.go:686 BuildInfoRootInfoReader
#[derive(Clone, Debug, Default)]
pub struct BuildInfoRootInfoReader {
    /// The id of the file info of each resolved root path.
    resolved_root_file_infos: FxHashMap<Path, BuildInfoFileId>,
    /// Go `rootToResolved` and `rootFileNames` (ts#64159), by root path.
    roots: FxIndexMap<Path, BuildInfoRootOfReader>,
}

/// A root of a `BuildInfoRootInfoReader`.
#[derive(Clone, Debug)]
struct BuildInfoRootOfReader {
    /// The absolute file name, as the build info spells it.
    file_name: String,
    resolved: Path,
}

impl BuildInfoRootInfoReader {
    // Go: incremental/buildInfo.go:693 GetBuildInfoFileInfo
    // PORT: the file info is given by its id (`BuildInfo::file_info`), 0 for
    // Go nil. A missing root gives `(0, "")`.
    #[must_use]
    pub fn get_build_info_file_info(&self, input_file_path: &Path) -> (BuildInfoFileId, Path) {
        let info_of = |path: &Path| self.resolved_root_file_infos.get(path).copied();
        if let Some(info) = info_of(input_file_path) {
            return (info, input_file_path.clone());
        }
        match self.roots.get(input_file_path) {
            Some(root) => (
                info_of(&root.resolved).unwrap_or_default(),
                root.resolved.clone(),
            ),
            None => Default::default(),
        }
    }

    // Go: incremental/buildInfo.go:703 Roots
    pub fn roots(&self) -> impl Iterator<Item = &Path> {
        self.roots.keys()
    }

    // Go: incremental/buildInfo.go:707 HasRoot (ts#64898)
    #[must_use]
    pub fn has_root(&self, path: &Path) -> bool {
        self.roots.contains_key(path)
    }

    // Go: incremental/buildInfo.go:711 RootFileName (ts#64159)
    /// The file name of the root `path`, as the build info spells it.
    #[must_use]
    pub fn root_file_name(&self, path: &Path) -> &str {
        &self
            .roots
            .get(path)
            .expect("root file name not found")
            .file_name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::tsoptions::{
        compiler_options_affect_emit, compiler_options_affect_semantic_diagnostics,
    };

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
        let no_signature = info.file_info(BuildInfoFileId(3)).unwrap();
        assert!(!no_signature.has_signature());
        assert_eq!(no_signature.get_file_info().version, "v2");
        assert_eq!(no_signature.get_file_info().signature, "");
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

    // The one-pass decode (`BuildInfoFileInfoMembers`) gives what Go's three
    // decodes and `GetFileInfo` give, also where a decode fails.
    #[test]
    fn file_info_object_decode_matches_go_order() {
        // Go: incremental/buildInfo.go:81 buildInfoFileInfoNoSignature
        #[derive(Default)]
        struct NoSignature {
            version: String,
            no_signature: bool,
            affects_global_scope: bool,
            implied_node_format: ResolutionMode,
        }
        json_struct!("incremental" NoSignature {
            version: "version" omitzero,
            no_signature: "noSignature" omitzero,
            affects_global_scope: "affectsGlobalScope" omitzero,
            implied_node_format: "impliedNodeFormat" omitzero,
        });
        // Go: incremental/buildInfo.go:91 buildInfoFileInfoWithSignature
        #[derive(Default)]
        struct WithSignature {
            version: String,
            signature: String,
            affects_global_scope: bool,
            implied_node_format: ResolutionMode,
        }
        json_struct!("incremental" WithSignature {
            version: "version" omitzero,
            signature: "signature" omitzero,
            affects_global_scope: "affectsGlobalScope" omitzero,
            implied_node_format: "impliedNodeFormat" omitzero,
        });
        fn unmarshal<T: UnmarshalerFrom + Default>(data: &str) -> Option<T> {
            let mut v = T::default();
            json_unmarshal(data.as_bytes(), &mut v, &[]).ok()?;
            Some(v)
        }
        fn go_order(data: &str) -> Option<BuildInfoFileInfo> {
            if let Some(signature) = unmarshal::<String>(data) {
                return Some(BuildInfoFileInfo((!signature.is_empty()).then(|| {
                    FileInfo {
                        version: signature.clone(),
                        signature,
                        implied_node_format: RESOLUTION_MODE_COMMON_JS,
                        ..Default::default()
                    }
                })));
            }
            if let Some(info) = unmarshal::<NoSignature>(data)
                && info.no_signature
            {
                return Some(BuildInfoFileInfo(Some(FileInfo {
                    version: info.version,
                    signature: String::new(),
                    affects_global_scope: info.affects_global_scope,
                    implied_node_format: info.implied_node_format,
                })));
            }
            let info = unmarshal::<WithSignature>(data)?;
            Some(BuildInfoFileInfo(Some(FileInfo {
                signature: if info.signature.is_empty() {
                    info.version.clone()
                } else {
                    info.signature
                },
                version: info.version,
                affects_global_scope: info.affects_global_scope,
                implied_node_format: info.implied_node_format,
            })))
        }
        for data in [
            r#"{"version":"v","signature":"s","affectsGlobalScope":true,"impliedNodeFormat":1}"#,
            r#"{"version":"v","noSignature":true,"impliedNodeFormat":99}"#,
            r#"{"version":"v","noSignature":false}"#,
            r#"{"version":"v","noSignature":true,"signature":"s"}"#,
            r#"{"version":"v","signature":1,"noSignature":true}"#,
            r#"{"version":"v","signature":1}"#,
            r#"{"version":"v","signature":null,"noSignature":null}"#,
            r#"{"version":"v","noSignature":"x","signature":"s"}"#,
            r#"{"version":null,"extra":[1,{"a":2}],"impliedNodeFormat":null}"#,
            r#"{"version":"v","version":"w"}"#,
            r#"{"version":1}"#,
            r#"{}"#,
            "\"v\"",
            "\"\"",
            "1",
            "[]",
            "true",
        ] {
            assert_eq!(
                unmarshal::<BuildInfoFileInfo>(data),
                go_order(data),
                "{data}"
            );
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

    // Go: incremental/buildinfo_path_test.go:48 TestBuildInfoCompilerOptionsJSONRoundTrip (ts#64712)
    #[test]
    fn test_build_info_compiler_options_json_round_trip() {
        let input = r#"{"options":{"paths":{"second":["b","a"],"first":[]},"rootDirs":["./src","../generated"],"typeRoots":["./types"],"types":[],"customConditions":["custom"],"pathsBasePath":"../configs/first"}}"#;
        let mut info = BuildInfo::default();
        json_unmarshal(input.as_bytes(), &mut info, &[]).unwrap();
        let options = info.get_compiler_options("/project/dist");
        let paths: Vec<_> = options.paths.iter().flatten().collect();
        let strings = |names: &[&str]| Some(names.iter().map(|name| name.to_string()).collect());
        assert_eq!(
            paths,
            [
                (&"second".to_string(), &strings(&["b", "a"])),
                (&"first".to_string(), &strings(&[])),
            ]
        );
        assert_eq!(options.types, strings(&[]));
        assert_eq!(
            options.root_dirs,
            strings(&["/project/dist/src", "/project/generated"])
        );
        assert_eq!(options.type_roots, strings(&["/project/dist/types"]));
        assert_eq!(options.paths_base_path, "/project/configs/first");
        assert_eq!(info.get_compiler_options("").paths_base_path, "");
        let data = json_marshal(&info, &[]).unwrap();
        assert_eq!(data, input);
        let mut restored = BuildInfo::default();
        json_unmarshal(data.as_bytes(), &mut restored, &[]).unwrap();
        let restored_options = restored.get_compiler_options("/project/dist");
        assert!(options.deep_equal(&restored_options));
        let (options, restored_options) = (Some(&options), Some(&restored_options));
        assert!(!compiler_options_affect_emit(options, restored_options));
        assert!(!compiler_options_affect_semantic_diagnostics(
            options,
            restored_options
        ));
    }

    // PORT: no Go test. incremental/buildInfo.go:537 ResolveBuildInfoFileName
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
        // Go keeps a nil root (seen with typescript@7.1.0-beta).
        assert!(json_unmarshal(br#"{"root":[null,1]}"#, &mut info, &[]).is_ok());
        assert!(json_unmarshal(br#"{"root":[[1,2,3]]}"#, &mut info, &[]).is_err());
        assert!(json_unmarshal(br#"{"root":[1.5]}"#, &mut info, &[]).is_err());
        assert!(json_unmarshal(br#"{"emitSignatures":[[1,[1]]]}"#, &mut info, &[]).is_err());
        for list in [
            r#""root":[true]"#,
            r#""root":[[1]]"#,
            r#""referencedMap":[[1,2,3]]"#,
            r#""referencedMap":[1]"#,
            r#""semanticDiagnosticsPerFile":[[1]]"#,
            r#""semanticDiagnosticsPerFile":[[1,[],2]]"#,
            r#""semanticDiagnosticsPerFile":["a"]"#,
            r#""emitDiagnosticsPerFile":[null]"#,
            r#""affectedFilesPendingEmit":[[]]"#,
            r#""affectedFilesPendingEmit":[[1,2,3]]"#,
            r#""affectedFilesPendingEmit":["1"]"#,
            r#""emitSignatures":[[1]]"#,
            r#""emitSignatures":[[null,"s"]]"#,
            r#""emitSignatures":[[1,["s","t"]]]"#,
            r#""emitSignatures":[[1,"s",2]]"#,
            r#""emitSignatures":[[1,null]]"#,
            r#""resolvedRoot":[[1]]"#,
            // Numbers that do not fit in 32 bits.
            r#""root":[4294967297]"#,
            r#""root":[[1,2147483648]]"#,
            r#""fileIdsList":[[4294967297]]"#,
            r#""changeFileSet":[2147483648]"#,
            r#""referencedMap":[[1,4294967297]]"#,
            r#""affectedFilesPendingEmit":[[4294967297,1]]"#,
            r#""emitSignatures":[[4294967297,"s"]]"#,
            r#""semanticDiagnosticsPerFile":[-4294967295]"#,
            r#""semanticDiagnosticsPerFile":[[1,[{"code":4294967297}]]]"#,
            r#""fileInfos":[{"version":"v","impliedNodeFormat":4294967297}]"#,
        ] {
            let data = format!("{{{list}}}");
            let mut info = BuildInfo::default();
            assert!(
                json_unmarshal(data.as_bytes(), &mut info, &[]).is_err(),
                "{data}"
            );
        }
    }
}
