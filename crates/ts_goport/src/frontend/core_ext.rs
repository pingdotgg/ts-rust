//! Go `core` and `ast` pieces that only the frontend needs.

use crate::frontend::prelude::*;

// Go: core/options_generated.go:858 TypeAcquisition (ts#64457 generates it)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypeAcquisition {
    pub enable: Tristate,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub disable_filename_based_type_acquisition: Tristate,
}

// Go: core/projectreference.go:5 ProjectReference
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectReference {
    // Path is a normalized path on disk.
    pub path: String,
    // OriginalPath is the path as it was originally written.
    pub original_path: String,
    // Circular indicates that this reference is intended to form a circularity.
    pub circular: bool,
}

// Go: core/projectreference.go:14 ResolveProjectReferencePath
pub fn resolve_project_reference_path(r: &ProjectReference) -> String {
    resolve_config_file_name_of_project_reference(&r.path)
}

// Go: core/projectreference.go:18 ResolveConfigFileNameOfProjectReference
pub fn resolve_config_file_name_of_project_reference(path: &str) -> String {
    if file_extension_is(path, EXTENSION_JSON) {
        return path.to_string();
    }
    combine_paths(path, &["tsconfig.json"])
}

/// Go interface `ast.HasFileName`.
pub trait HasFileName {
    fn file_name(&self) -> &str;
    fn path(&self) -> &Path;
    // Go: compiler/fileloader.go:1058 getModuleFormatFileName (ts#65432)
    /// The name whose extension gives the module format: for a file of a content mapper, the
    /// virtual name.
    fn module_format_file_name(&self) -> &str {
        self.file_name()
    }
}

impl HasFileName for HasFileNameImpl {
    fn file_name(&self) -> &str {
        &self.file_name
    }
    fn path(&self) -> &Path {
        &self.path
    }
}

impl HasFileName for SourceFile {
    fn file_name(&self) -> &str {
        &self.parse_options.file_name
    }
    fn path(&self) -> &Path {
        &self.parse_options.path
    }
    fn module_format_file_name(&self) -> &str {
        match self.virtual_file_name() {
            "" => self.file_name(),
            virtual_file_name => virtual_file_name,
        }
    }
}

// Go: core/core.go:543 GetScriptKindFromFileName
pub fn get_script_kind_from_file_name(file_name: &str) -> ScriptKind {
    if let Some(dot_pos) = file_name.rfind('.') {
        let ext = crate::gostd::strings::to_lower(&file_name[dot_pos..]);
        match ext.as_str() {
            EXTENSION_JS | EXTENSION_CJS | EXTENSION_MJS => return ScriptKind::JS,
            EXTENSION_JSX => return ScriptKind::JSX,
            EXTENSION_TS | EXTENSION_CTS | EXTENSION_MTS => return ScriptKind::TS,
            EXTENSION_TSX => return ScriptKind::TSX,
            EXTENSION_JSON => return ScriptKind::JSON,
            _ => {}
        }
    }
    ScriptKind::UNKNOWN
}

// Go: core/core.go:561 GetDefaultExtensionForScriptKind (tsgo#4712)
#[must_use]
pub fn get_default_extension_for_script_kind(script_kind: ScriptKind) -> &'static str {
    match script_kind {
        ScriptKind::JS => EXTENSION_JS,
        ScriptKind::JSX => EXTENSION_JSX,
        ScriptKind::TSX => EXTENSION_TSX,
        ScriptKind::JSON => EXTENSION_JSON,
        _ => EXTENSION_TS,
    }
}

// EnsureScriptKindFromFileName is like GetScriptKindFromFileName, but defaults to
// ScriptKindTS when the file name has no recognized extension (e.g. files included
// with allowNonTsExtensions), so the result is always safe to hand to the parser.
// Go: core/core.go:579 EnsureScriptKindFromFileName
pub fn ensure_script_kind_from_file_name(file_name: &str) -> ScriptKind {
    let kind = get_script_kind_from_file_name(file_name);
    if kind != ScriptKind::UNKNOWN {
        return kind;
    }
    ScriptKind::TS
}
