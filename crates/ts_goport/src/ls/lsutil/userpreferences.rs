use crate::ls::lsutil::prelude::*;

use crate::flags_macros::go_enum;
use crate::frontend::json::{
    JsonDecoder, JsonError, MarshalerTo, UnmarshalerFrom, json_unmarshal_decode,
};
use crate::modulespecifiers::{
    ImportModuleSpecifierEndingPreference, ImportModuleSpecifierPreference,
};
use std::borrow::Cow;

// Port of Go `ls/lsutil/userpreferences.go`.
//
// PORT: Go walks the preference structs with `reflect`. Here one list
// (`preference_fields!`) has every tagged field in Go field order, with the
// Go `raw` and `config` tag strings. A field is a `&mut dyn Preference`. The
// list order decides the `withConfig` order and the `MarshalJSONTo` input
// order, as the Go field order does. Go `any` is `LspAny` and Go
// `map[string]any` is `IndexMap<String, LspAny>`. Go `nil` is `LspAny::Null`.
//
// PORT: Go `[]string` fields tell a nil slice from an empty one. Only
// `MarshalJSONTo` (nil is skipped) sees the difference. A Rust `Vec` has no
// nil, so an empty `Vec` counts as nil there.

// Go: ls/lsutil/userpreferences.go:16 NewDefaultUserPreferences
pub fn new_default_user_preferences() -> UserPreferences {
    UserPreferences {
        format_code_settings: get_default_format_code_settings(),

        include_completions_for_module_exports: Tristate::True,
        include_completions_for_import_statements: Tristate::True,
        enable_auto_closing_tags: Tristate::True,
        enable_js_doc_completions: Tristate::True,
        generate_return_in_doc_template: Tristate::True,

        allow_rename_of_import_path: Tristate::True,
        provide_refactor_not_applicable_reason: Tristate::True,
        enable_formatting: Tristate::True,
        enable_validation: Tristate::True,
        display_parts_for_js_doc: Tristate::True,
        disable_line_text_in_references: Tristate::True,
        report_style_checks_as_warnings: Tristate::True,

        exclude_library_symbols_in_nav_to: Tristate::True,
        workspace_symbols_scope: WorkspaceSymbolsScope::ALL_OPEN_PROJECTS,
        ..Default::default()
    }
}

// Go: ls/lsutil/userpreferences.go:47 UserPreferences (at 673a5f17d713; ts#64554 generates it: ls/lsutil/userpreferences_generated.go:89 UserPreferences)
// UserPreferences represents TypeScript language service preferences.
//
// Fields are populated using two tags:
//   - `raw:"name"` or `raw:"name,invert"` - TypeScript/raw name for unstable section lookup
//   - `config:"path.to.setting"` or `config:"path.to.setting,invert"` - VS Code nested config path
//
// At least one tag must be present on each preference field.
// The `,invert` modifier inverts boolean values (e.g., VS Code's "suppress" -> our "include").
// PORT: the tags are in `USER_PREFERENCES_FIELDS`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserPreferences {
    pub format_code_settings: FormatCodeSettings,

    pub quote_preference: QuotePreference,
    pub lazy_configured_projects_from_external_project: Tristate, // !!!

    // A positive integer indicating the maximum length of a hover text before it is truncated.
    //
    // Default: `500`
    pub maximum_hover_length: i32, // !!!

    // ------- Completions -------

    // If enabled, TypeScript will search through all external modules' exports and add them to the completions list.
    // This affects lone identifier completions but not completions on the right hand side of `obj.`.
    pub include_completions_for_module_exports: Tristate,
    // Enables auto-import-style completions on partially-typed import statements. E.g., allows
    // `import write|` to be completed to `import { writeFile } from "fs"`.
    pub include_completions_for_import_statements: Tristate,
    // Unless this option is `false`,  member completion lists triggered with `.` will include entries
    // on potentially-null and potentially-undefined values, with insertion text to replace
    // preceding `.` tokens with `?.`.
    pub include_automatic_optional_chain_completions: Tristate,
    // If enabled, completions for class members (e.g. methods and properties) will include
    // a whole declaration for the member.
    // E.g., `class A { f| }` could be completed to `class A { foo(): number {} }`, instead of
    // `class A { foo }`.
    pub include_completions_with_class_member_snippets: Tristate,
    // If enabled, object literal methods will have a method declaration completion entry in addition
    // to the regular completion entry containing just the method name.
    // E.g., `const objectLiteral: T = { f| }` could be completed to `const objectLiteral: T = { foo(): void {} }`,
    // in addition to `const objectLiteral: T = { foo }`.
    pub include_completions_with_object_literal_method_snippets: Tristate,
    pub jsx_attribute_completion_style: JsxAttributeCompletionStyle,
    pub enable_auto_closing_tags: Tristate,
    pub enable_js_doc_completions: Tristate,
    pub generate_return_in_doc_template: Tristate,

    // ------- AutoImports --------
    pub import_module_specifier_preference: ImportModuleSpecifierPreference, // !!!
    // Determines whether we import `foo/index.ts` as "foo", "foo/index", or "foo/index.js"
    pub import_module_specifier_ending: ImportModuleSpecifierEndingPreference, // !!!
    pub auto_import_specifier_exclude_regexes: Vec<String>,                    // !!!
    pub auto_import_file_exclude_patterns: Vec<String>,
    pub auto_import_entrypoint_directory_search: Tristate,
    pub prefer_type_only_auto_imports: Tristate,

    // ------- OrganizeImports -------

    // Indicates which deterministic preset should be used to sort imports.
    // "auto" detects the existing ordinal case sensitivity where possible.
    pub organize_imports_sort: OrganizeImportsSort, // !!!
    // Indicates whether imports should be organized in a case-insensitive manner.
    //
    // Default: TSUnknown ("auto" in strada), will perform detection
    pub organize_imports_ignore_case: Tristate, // !!!
    // Indicates whether imports should be organized via an "ordinal" (binary) comparison using the numeric value of their
    // code points, or via "unicode" natural sorting. This implementation is locale-agnostic and approximates the practical
    // import-sorting behavior rather than the full Unicode Collation Algorithm.
    //
    // Default: Ordinal
    pub organize_imports_collation: OrganizeImportsCollation, // !!!
    // Indicates the locale to use for "unicode" collation in legacy clients. This is accepted for compatibility, but
    // currently ignored because organize-import sorting is deterministic and locale-agnostic.
    //
    // This preference is ignored if organizeImportsCollation is not `unicode`.
    //
    // Default: `"en"`
    pub organize_imports_locale: String, // !!!
    // Indicates whether numeric collation should be used for digit sequences in strings. When `true`, will collate
    // strings such that `a1z < a2z < a100z`. When `false`, will collate strings such that `a1z < a100z < a2z`.
    //
    // This preference is ignored if organizeImportsCollation is not `unicode`.
    //
    // Default: `false`
    pub organize_imports_numeric_collation: Tristate, // !!!
    // Indicates whether accents and other diacritic marks are considered unequal for the purpose of sorting.
    //
    // This preference is ignored if organizeImportsCollation is not `unicode`.
    //
    // Default: `true`
    pub organize_imports_accent_collation: Tristate, // !!!
    // Indicates whether upper case or lower case should sort first.
    //
    // This permission is ignored if:
    //	- organizeImportsCollation is not `unicode`
    //	- organizeImportsIgnoreCase is `true`
    //	- organizeImportsIgnoreCase is `auto` and the auto-detected case sensitivity is case-insensitive.
    //
    // Default: `false`
    pub organize_imports_case_first: OrganizeImportsCaseFirst, // !!!
    // Indicates where named type-only imports should sort. "inline" sorts named imports without regard to if the import is type-only.
    //
    // Default: `auto`, which defaults to `last`
    pub organize_imports_type_order: OrganizeImportsTypeOrder, // !!!

    // ------- MoveToFile -------
    pub allow_text_changes_in_new_files: Tristate, // !!!

    // ------- Rename -------
    pub use_aliases_for_rename: Tristate,
    pub allow_rename_of_import_path: Tristate,

    // ------- CodeFixes/Refactors -------
    pub provide_refactor_not_applicable_reason: Tristate, // !!!

    // ------- InlayHints -------
    pub inlay_hints: InlayHintsPreferences,

    // ------- CodeLens -------
    pub code_lens: CodeLensUserPreferences,

    // ------- Definition -------
    pub prefer_go_to_source_definition: bool,

    // ------- Symbols -------
    pub exclude_library_symbols_in_nav_to: Tristate,
    pub workspace_symbols_scope: WorkspaceSymbolsScope,

    // ------- Misc -------
    pub enable_formatting: Tristate,
    pub enable_validation: Tristate,
    pub disable_suggestions: Tristate,             // !!!
    pub disable_line_text_in_references: Tristate, // !!!
    pub display_parts_for_js_doc: Tristate,        // !!!
    pub report_style_checks_as_warnings: Tristate,
    pub locale: String,

    // ------- ATA -------

    // DisableAutomaticTypeAcquisition is the deprecated setting from typescript.disableAutomaticTypeAcquisition.
    pub disable_automatic_type_acquisition: Tristate,
    // AutomaticTypeAcquisitionEnabled is the unified setting from tsserver.automaticTypeAcquisition.enabled under the js/ts section.
    // When set, it takes precedence over DisableAutomaticTypeAcquisition.
    pub automatic_type_acquisition_enabled: Tristate,
    // TODO: add tsserver.web.typeAcquisition.enabled under the js/ts section for the web variant when web support is implemented.

    // ------- Project Configuration -------

    // CustomConfigFileName specifies a custom config file name to use before defaulting to tsconfig.json/jsconfig.json.
    pub custom_config_file_name: String,
}

impl UserPreferences {
    // Go: ls/lsutil/userpreferences.go:196 (UserPreferences).IsATADisabled
    // IsATADisabled returns whether Automatic Type Acquisition is disabled based on user preferences.
    // It checks the unified setting (tsserver.automaticTypeAcquisition.enabled) first,
    // then falls back to the deprecated setting (disableAutomaticTypeAcquisition).
    pub fn is_ata_disabled(&self) -> bool {
        if !self.automatic_type_acquisition_enabled.is_unknown() {
            return !self.automatic_type_acquisition_enabled.is_true();
        }
        self.disable_automatic_type_acquisition.is_true()
    }
}

// Go: ls/lsutil/userpreferences.go:209 InlayHintsPreferences (at 673a5f17d713; ts#64554 generates it: ls/lsutil/userpreferences_generated.go:77 InlayHintsPreferences)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlayHintsPreferences {
    pub include_inlay_parameter_name_hints: IncludeInlayParameterNameHints,
    pub include_inlay_parameter_name_hints_when_argument_matches_name: Tristate,
    pub include_inlay_function_parameter_type_hints: Tristate,
    pub include_inlay_variable_type_hints: Tristate,
    pub include_inlay_variable_type_hints_when_type_matches_name: Tristate,
    pub include_inlay_property_declaration_type_hints: Tristate,
    pub include_inlay_function_like_return_type_hints: Tristate,
    pub include_inlay_enum_member_value_hints: Tristate,
}

// Go: ls/lsutil/userpreferences.go:220 CodeLensUserPreferences (at 673a5f17d713; ts#64554 generates it: ls/lsutil/userpreferences_generated.go:14 CodeLensUserPreferences)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodeLensUserPreferences {
    pub references_code_lens_enabled: Tristate,
    pub implementations_code_lens_enabled: Tristate,
    pub references_code_lens_show_on_all_functions: Tristate,
    pub implementations_code_lens_show_on_interface_methods: Tristate,
    pub implementations_code_lens_show_on_all_class_methods: Tristate,
}

// --- Enum Types ---

// Go: ls/lsutil/userpreferences.go:40 QuotePreference
// PORT: a Go string type. The value is always one of the Go constants, so a
// `&'static str` holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct QuotePreference(pub &'static str);

impl QuotePreference {
    pub const UNKNOWN: QuotePreference = QuotePreference("");
    pub const AUTO: QuotePreference = QuotePreference("auto");
    pub const DOUBLE: QuotePreference = QuotePreference("double");
    pub const SINGLE: QuotePreference = QuotePreference("single");
}

// Go: ls/lsutil/userpreferences.go:49 WorkspaceSymbolsScope
// PORT: a Go string type. Since ts#64554 it has a parser
// (`parsePreferenceWorkspaceSymbolsScope`), so the value is one of the
// constants or "" (an unknown value). It stays a `Cow`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct WorkspaceSymbolsScope(pub Cow<'static, str>);

impl WorkspaceSymbolsScope {
    pub const ALL_OPEN_PROJECTS: WorkspaceSymbolsScope =
        WorkspaceSymbolsScope(Cow::Borrowed("allOpenProjects"));
    pub const CURRENT_PROJECT: WorkspaceSymbolsScope =
        WorkspaceSymbolsScope(Cow::Borrowed("currentProject"));
}

// Go: ls/lsutil/userpreferences.go:56 JsxAttributeCompletionStyle
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct JsxAttributeCompletionStyle(pub &'static str);

impl JsxAttributeCompletionStyle {
    pub const UNKNOWN: JsxAttributeCompletionStyle = JsxAttributeCompletionStyle("");
    pub const AUTO: JsxAttributeCompletionStyle = JsxAttributeCompletionStyle("auto");
    pub const BRACES: JsxAttributeCompletionStyle = JsxAttributeCompletionStyle("braces");
    pub const NONE: JsxAttributeCompletionStyle = JsxAttributeCompletionStyle("none");
}

// Go: ls/lsutil/userpreferences.go:65 IncludeInlayParameterNameHints
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IncludeInlayParameterNameHints(pub &'static str);

impl IncludeInlayParameterNameHints {
    pub const NONE: IncludeInlayParameterNameHints = IncludeInlayParameterNameHints("");
    pub const ALL: IncludeInlayParameterNameHints = IncludeInlayParameterNameHints("all");
    pub const LITERALS: IncludeInlayParameterNameHints = IncludeInlayParameterNameHints("literals");
}

// Go: ls/lsutil/userpreferences.go:73 OrganizeImportsSort
go_enum!(OrganizeImportsSort, i32 {
    AUTO = 0;
    ORDINAL = 1;
    ORDINAL_IGNORE_CASE = 2;
    NATURAL = 3;
    NATURAL_IGNORE_CASE = 4;
});

// Go: ls/lsutil/userpreferences.go:83 OrganizeImportsCollation
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct OrganizeImportsCollation(pub bool);

impl OrganizeImportsCollation {
    pub const ORDINAL: OrganizeImportsCollation = OrganizeImportsCollation(false);
    pub const UNICODE: OrganizeImportsCollation = OrganizeImportsCollation(true);
}

// Go: ls/lsutil/userpreferences.go:90 OrganizeImportsCaseFirst
go_enum!(OrganizeImportsCaseFirst, i32 {
    FALSE = 0;
    LOWER = 1;
    UPPER = 2;
});

// Go: ls/lsutil/userpreferences.go:98 OrganizeImportsTypeOrder
go_enum!(OrganizeImportsTypeOrder, i32 {
    AUTO = 0;
    LAST = 1;
    INLINE = 2;
    FIRST = 3;
});

// --- Reflection-based parsing infrastructure ---

/// The Go parser and serializer of the type of a preference field.
// Go: ls/lsutil/userpreferences.go:300 typeParsers, :426 typeSerializers, :753 setFieldFromValue and :826 serializeField
// (at 673a5f17d713; removed by ts#64554, which generates the per-field code in ls/lsutil/userpreferences_generated.go)
// PORT: Go looks the field type up in two maps, and handles the plain types
// (int, string, bool, []string) by `reflect.Kind`.
trait Preference {
    /// Sets the field from the config value `val`. A field of a plain type
    /// keeps its value when `val` has another type.
    fn parse(&mut self, val: &LspAny);

    /// The config value of the field. An unset field gives `LspAny::Null`: it
    /// is omitted, so a partial config does not clobber defaults when it goes
    /// through `with_config` again.
    fn serialize(&self) -> LspAny;
}

/// A string value in lower case, else "". The generated Go parsers do not
/// look at the case of a name (ts#64554).
fn lower(val: &LspAny) -> String {
    match val {
        LspAny::String(s) => strings_to_lower(s),
        _ => String::new(),
    }
}

/// The config value of a string. "" means "unset".
fn text(s: &str) -> LspAny {
    if s.is_empty() {
        return LspAny::Null;
    }
    LspAny::String(s.to_string())
}

/// The config value of an int. Zero means "unset". A Go `int` is written as a
/// JSON number; `LspAny::Number` is an `f64`, which holds every `i32` exactly.
fn number(i: i32) -> LspAny {
    if i == 0 {
        return LspAny::Null;
    }
    LspAny::Number(f64::from(i))
}

impl Preference for Tristate {
    fn parse(&mut self, val: &LspAny) {
        *self = match val {
            LspAny::Bool(true) => Tristate::True,
            LspAny::Bool(false) => Tristate::False,
            _ => Tristate::Unknown,
        };
    }

    fn serialize(&self) -> LspAny {
        match *self {
            Tristate::True => LspAny::Bool(true),
            Tristate::False => LspAny::Bool(false),
            _ => LspAny::Null,
        }
    }
}

// PORT: Go also accepts a Go `int`; an `LspAny` number is always the Go
// `float64` case. Go `int64(float64)` keeps 64 bits; the Rust field is `i32`
// (PORTING `int` -> `i32`), so a value outside the `i32` range differs from Go.
impl Preference for i32 {
    fn parse(&mut self, val: &LspAny) {
        if let LspAny::Number(v) = val {
            *self = *v as i64 as i32;
        }
    }

    fn serialize(&self) -> LspAny {
        number(*self)
    }
}

impl Preference for String {
    fn parse(&mut self, val: &LspAny) {
        if let LspAny::String(s) = val {
            self.clone_from(s);
        }
    }

    fn serialize(&self) -> LspAny {
        text(self)
    }
}

impl Preference for bool {
    fn parse(&mut self, val: &LspAny) {
        if let LspAny::Bool(b) = val {
            *self = *b;
        }
    }

    fn serialize(&self) -> LspAny {
        LspAny::Bool(*self)
    }
}

// PORT: an empty `Vec` stands for a nil slice (see the file note).
impl Preference for Vec<String> {
    fn parse(&mut self, val: &LspAny) {
        if let LspAny::Array(arr) = val {
            *self = arr
                .iter()
                .filter_map(|item| match item {
                    LspAny::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
        }
    }

    fn serialize(&self) -> LspAny {
        if self.is_empty() {
            return LspAny::Null;
        }
        LspAny::Array(self.iter().map(|s| LspAny::String(s.clone())).collect())
    }
}

impl Preference for IndentStyle {
    fn parse(&mut self, val: &LspAny) {
        *self = parse_indent_style(val);
    }

    fn serialize(&self) -> LspAny {
        number(self.0)
    }
}

impl Preference for SemicolonPreference {
    fn parse(&mut self, val: &LspAny) {
        *self = parse_semicolon_preference(val);
    }

    fn serialize(&self) -> LspAny {
        text(self.0)
    }
}

impl Preference for QuotePreference {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "auto" => Self::AUTO,
            "double" => Self::DOUBLE,
            "single" => Self::SINGLE,
            _ => Self::UNKNOWN,
        };
    }

    fn serialize(&self) -> LspAny {
        text(self.0)
    }
}

// Go: ls/lsutil/userpreferences_generated.go:371 parsePreferenceWorkspaceSymbolsScope
// (ts#64554): any other value is "".
impl Preference for WorkspaceSymbolsScope {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "allopenprojects" => Self::ALL_OPEN_PROJECTS,
            "currentproject" => Self::CURRENT_PROJECT,
            _ => Self::default(),
        };
    }

    fn serialize(&self) -> LspAny {
        text(&self.0)
    }
}

// TODO: JsxAttributeCompletionStyle, ImportModuleSpecifierPreference and
// ImportModuleSpecifierEndingPreference are the only parsers whose fallback is
// a non-zero value; every other parser returns its zero value as the fallback.
// They should be made consistent: change the parser fallback to return the
// zero value. The consumer must then treat the zero value as the effective
// default. The two module-specifier enums are safe to convert (all read sites
// already treat the "" zero identically to the promoted default). The consumer
// in completions.go distinguishes JsxAttributeCompletionStyleUnknown from
// ...Auto, so converting this one requires updating that consumer to treat the
// zero value as "auto".
impl Preference for JsxAttributeCompletionStyle {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "braces" => Self::BRACES,
            "none" => Self::NONE,
            _ => Self::AUTO,
        };
    }

    fn serialize(&self) -> LspAny {
        text(self.0)
    }
}

// Go: ls/lsutil/userpreferences_generated.go:179 parsePreferenceIncludeInlayParameterNameHints
impl Preference for IncludeInlayParameterNameHints {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "all" => Self::ALL,
            "literals" => Self::LITERALS,
            _ => Self::NONE,
        };
    }

    fn serialize(&self) -> LspAny {
        text(self.0)
    }
}

impl Preference for OrganizeImportsSort {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "ordinal" => Self::ORDINAL,
            "ordinalignorecase" => Self::ORDINAL_IGNORE_CASE,
            "natural" => Self::NATURAL,
            "naturalignorecase" => Self::NATURAL_IGNORE_CASE,
            _ => Self::AUTO,
        };
    }

    fn serialize(&self) -> LspAny {
        text(match *self {
            Self::ORDINAL => "ordinal",
            Self::ORDINAL_IGNORE_CASE => "ordinalIgnoreCase",
            Self::NATURAL => "natural",
            Self::NATURAL_IGNORE_CASE => "naturalIgnoreCase",
            _ => "auto",
        })
    }
}

impl Preference for OrganizeImportsCollation {
    fn parse(&mut self, val: &LspAny) {
        *self = Self(lower(val) == "unicode");
    }

    fn serialize(&self) -> LspAny {
        text(match *self {
            Self::UNICODE => "unicode",
            _ => "ordinal",
        })
    }
}

// Go: ls/lsutil/userpreferences_generated.go:227 parsePreferenceOrganizeImportsCaseFirst
impl Preference for OrganizeImportsCaseFirst {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "lower" => Self::LOWER,
            "upper" => Self::UPPER,
            _ => Self::FALSE,
        };
    }

    fn serialize(&self) -> LspAny {
        text(match *self {
            Self::LOWER => "lower",
            Self::UPPER => "upper",
            _ => "default",
        })
    }
}

// Go: ls/lsutil/userpreferences_generated.go:312 parsePreferenceOrganizeImportsTypeOrder
impl Preference for OrganizeImportsTypeOrder {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "last" => Self::LAST,
            "inline" => Self::INLINE,
            "first" => Self::FIRST,
            _ => Self::AUTO,
        };
    }

    fn serialize(&self) -> LspAny {
        text(match *self {
            Self::LAST => "last",
            Self::INLINE => "inline",
            Self::FIRST => "first",
            _ => "auto",
        })
    }
}

impl Preference for ImportModuleSpecifierPreference {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "project-relative" => Self::ProjectRelative,
            "relative" => Self::Relative,
            "non-relative" => Self::NonRelative,
            _ => Self::Shortest,
        };
    }

    // PORT: a Go string type; these are its values.
    fn serialize(&self) -> LspAny {
        text(match self {
            Self::None => "",
            Self::Shortest => "shortest",
            Self::ProjectRelative => "project-relative",
            Self::Relative => "relative",
            Self::NonRelative => "non-relative",
        })
    }
}

impl Preference for ImportModuleSpecifierEndingPreference {
    fn parse(&mut self, val: &LspAny) {
        *self = match lower(val).as_str() {
            "minimal" => Self::Minimal,
            "index" => Self::Index,
            "js" => Self::Js,
            _ => Self::Auto,
        };
    }

    // PORT: a Go string type; these are its values.
    fn serialize(&self) -> LspAny {
        text(match self {
            Self::None => "",
            Self::Auto => "auto",
            Self::Minimal => "minimal",
            Self::Index => "index",
            Self::Js => "js",
        })
    }
}

// Go: ls/lsutil/userpreferences.go:525 configPathParsers (at 673a5f17d713; removed by ts#64554, which generates the per-field code in ls/lsutil/userpreferences_generated.go)
// configPathParsers provides field-specific config value parsers that override the default
// type-based parser when the VS Code config value format differs from the Go field type.
// PORT: the Go map has this one path.
const CASE_SENSITIVITY_PATH: &str = "preferences.organizeImports.caseSensitivity";

/// VS Code sends caseSensitivity as a string ("auto"/"caseSensitive"/"caseInsensitive"),
/// but OrganizeImportsIgnoreCase is a core.Tristate. Gives the value for that field.
fn parse_case_sensitivity(val: LspAny) -> LspAny {
    match lower(&val).as_str() {
        "caseinsensitive" => LspAny::Bool(true),
        "casesensitive" => LspAny::Bool(false),
        _ => val,
    }
}

/// The Go tags of a preference field. A name is "name" or "name,invert", which
/// inverts a boolean value.
struct PreferenceTags {
    /// The name in the "unstable" section (e.g., "quotePreference").
    raw: &'static str,
    /// The dotted config path (e.g., "preferences.quoteStyle").
    config: &'static str,
    /// The config path to use when `config` is not set.
    fallback_config: &'static str,
}

/// Defines `PREFERENCE_TAGS` and `preference_fields`: the tags and the fields
/// in the same order.
macro_rules! preference_fields {
    ($($raw:literal, $config:literal $(or $fallback:literal)?, $($path:ident).+;)*) => {
        static PREFERENCE_TAGS: &[PreferenceTags] = &[$(PreferenceTags {
            raw: $raw,
            config: $config,
            fallback_config: concat!($($fallback)?),
        }),*];

        fn preference_fields(p: &mut UserPreferences) -> [&mut dyn Preference; PREFERENCE_TAGS.len()] {
            [$(&mut p.$($path).+),*]
        }
    };
}

// PORT: the fields of `UserPreferences` in Go field order. Go
// `collectFieldInfos` recurses into the untagged struct fields
// (`FormatCodeSettings`, its embedded `EditorSettings`, `InlayHints`,
// `CodeLens`) at their place in the order; they are listed inline here.
preference_fields! {
    // FormatCodeSettings.EditorSettings
    "baseIndentSize", "format.baseIndentSize", format_code_settings.editor_settings.base_indent_size;
    "indentSize", "format.indentSize", format_code_settings.editor_settings.indent_size;
    "tabSize", "format.tabSize", format_code_settings.editor_settings.tab_size;
    "newLineCharacter", "format.newLineCharacter", format_code_settings.editor_settings.new_line_character;
    "convertTabsToSpaces", "format.convertTabsToSpaces", format_code_settings.editor_settings.convert_tabs_to_spaces;
    "indentStyle", "format.indentStyle", format_code_settings.editor_settings.indent_style;
    "trimTrailingWhitespace", "format.trimTrailingWhitespace", format_code_settings.editor_settings.trim_trailing_whitespace;
    // FormatCodeSettings
    "insertSpaceAfterCommaDelimiter", "format.insertSpaceAfterCommaDelimiter", format_code_settings.insert_space_after_comma_delimiter;
    "insertSpaceAfterSemicolonInForStatements", "format.insertSpaceAfterSemicolonInForStatements", format_code_settings.insert_space_after_semicolon_in_for_statements;
    "insertSpaceBeforeAndAfterBinaryOperators", "format.insertSpaceBeforeAndAfterBinaryOperators", format_code_settings.insert_space_before_and_after_binary_operators;
    "insertSpaceAfterConstructor", "format.insertSpaceAfterConstructor", format_code_settings.insert_space_after_constructor;
    "insertSpaceAfterKeywordsInControlFlowStatements", "format.insertSpaceAfterKeywordsInControlFlowStatements", format_code_settings.insert_space_after_keywords_in_control_flow_statements;
    "insertSpaceAfterFunctionKeywordForAnonymousFunctions", "format.insertSpaceAfterFunctionKeywordForAnonymousFunctions", format_code_settings.insert_space_after_function_keyword_for_anonymous_functions;
    "insertSpaceAfterOpeningAndBeforeClosingNonemptyParenthesis", "format.insertSpaceAfterOpeningAndBeforeClosingNonemptyParenthesis", format_code_settings.insert_space_after_opening_and_before_closing_nonempty_parenthesis;
    "insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets", "format.insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets", format_code_settings.insert_space_after_opening_and_before_closing_nonempty_brackets;
    "insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces", "format.insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces", format_code_settings.insert_space_after_opening_and_before_closing_nonempty_braces;
    "insertSpaceAfterOpeningAndBeforeClosingEmptyBraces", "format.insertSpaceAfterOpeningAndBeforeClosingEmptyBraces", format_code_settings.insert_space_after_opening_and_before_closing_empty_braces;
    "insertSpaceAfterOpeningAndBeforeClosingTemplateStringBraces", "format.insertSpaceAfterOpeningAndBeforeClosingTemplateStringBraces", format_code_settings.insert_space_after_opening_and_before_closing_template_string_braces;
    "insertSpaceAfterOpeningAndBeforeClosingJsxExpressionBraces", "format.insertSpaceAfterOpeningAndBeforeClosingJsxExpressionBraces", format_code_settings.insert_space_after_opening_and_before_closing_jsx_expression_braces;
    "insertSpaceAfterTypeAssertion", "format.insertSpaceAfterTypeAssertion", format_code_settings.insert_space_after_type_assertion;
    "insertSpaceBeforeFunctionParenthesis", "format.insertSpaceBeforeFunctionParenthesis", format_code_settings.insert_space_before_function_parenthesis;
    "placeOpenBraceOnNewLineForFunctions", "format.placeOpenBraceOnNewLineForFunctions", format_code_settings.place_open_brace_on_new_line_for_functions;
    "placeOpenBraceOnNewLineForControlBlocks", "format.placeOpenBraceOnNewLineForControlBlocks", format_code_settings.place_open_brace_on_new_line_for_control_blocks;
    "insertSpaceBeforeTypeAnnotation", "format.insertSpaceBeforeTypeAnnotation", format_code_settings.insert_space_before_type_annotation;
    "indentMultiLineObjectLiteralBeginningOnBlankLine", "format.indentMultiLineObjectLiteralBeginningOnBlankLine", format_code_settings.indent_multi_line_object_literal_beginning_on_blank_line;
    "semicolons", "format.semicolons", format_code_settings.semicolons;
    "indentSwitchCase", "format.indentSwitchCase", format_code_settings.indent_switch_case;
    // UserPreferences
    "quotePreference", "preferences.quoteStyle", quote_preference;
    "lazyConfiguredProjectsFromExternalProject", "", lazy_configured_projects_from_external_project;
    "maximumHoverLength", "", maximum_hover_length;
    "includeCompletionsForModuleExports", "suggest.autoImports", include_completions_for_module_exports;
    "includeCompletionsForImportStatements", "suggest.includeCompletionsForImportStatements", include_completions_for_import_statements;
    "includeAutomaticOptionalChainCompletions", "suggest.includeAutomaticOptionalChainCompletions", include_automatic_optional_chain_completions;
    "includeCompletionsWithClassMemberSnippets", "suggest.classMemberSnippets.enabled", include_completions_with_class_member_snippets;
    "includeCompletionsWithObjectLiteralMethodSnippets", "suggest.objectLiteralMethodSnippets.enabled", include_completions_with_object_literal_method_snippets;
    "jsxAttributeCompletionStyle", "preferences.jsxAttributeCompletionStyle", jsx_attribute_completion_style;
    "autoClosingTags", "autoClosingTags.enabled" or "autoClosingTags", enable_auto_closing_tags;
    "completeJSDocs", "suggest.jsdoc.enabled" or "suggest.completeJSDocs", enable_js_doc_completions;
    "generateReturnInDocTemplate", "suggest.jsdoc.generateReturns", generate_return_in_doc_template;
    "importModuleSpecifierPreference", "preferences.importModuleSpecifier", import_module_specifier_preference;
    "importModuleSpecifierEnding", "preferences.importModuleSpecifierEnding", import_module_specifier_ending;
    "autoImportSpecifierExcludeRegexes", "preferences.autoImportSpecifierExcludeRegexes", auto_import_specifier_exclude_regexes;
    "autoImportFileExcludePatterns", "preferences.autoImportFileExcludePatterns", auto_import_file_exclude_patterns;
    "autoImportEntrypointDirectorySearch", "preferences.autoImportEntrypointDirectorySearch", auto_import_entrypoint_directory_search;
    "preferTypeOnlyAutoImports", "preferences.preferTypeOnlyAutoImports", prefer_type_only_auto_imports;
    "organizeImportsSort", "preferences.organizeImports.sort", organize_imports_sort;
    "organizeImportsIgnoreCase", "preferences.organizeImports.caseSensitivity", organize_imports_ignore_case;
    "organizeImportsCollation", "preferences.organizeImports.unicodeCollation", organize_imports_collation;
    "organizeImportsLocale", "preferences.organizeImports.locale", organize_imports_locale;
    "organizeImportsNumericCollation", "preferences.organizeImports.numericCollation", organize_imports_numeric_collation;
    "organizeImportsAccentCollation", "preferences.organizeImports.accentCollation", organize_imports_accent_collation;
    "organizeImportsCaseFirst", "preferences.organizeImports.caseFirst", organize_imports_case_first;
    "organizeImportsTypeOrder", "preferences.organizeImports.typeOrder", organize_imports_type_order;
    "allowTextChangesInNewFiles", "", allow_text_changes_in_new_files;
    "providePrefixAndSuffixTextForRename", "preferences.useAliasesForRenames", use_aliases_for_rename;
    "allowRenameOfImportPath", "", allow_rename_of_import_path;
    "provideRefactorNotApplicableReason", "", provide_refactor_not_applicable_reason;
    // InlayHints
    "includeInlayParameterNameHints", "inlayHints.parameterNames.enabled", inlay_hints.include_inlay_parameter_name_hints;
    "includeInlayParameterNameHintsWhenArgumentMatchesName", "inlayHints.parameterNames.suppressWhenArgumentMatchesName,invert", inlay_hints.include_inlay_parameter_name_hints_when_argument_matches_name;
    "includeInlayFunctionParameterTypeHints", "inlayHints.parameterTypes.enabled", inlay_hints.include_inlay_function_parameter_type_hints;
    "includeInlayVariableTypeHints", "inlayHints.variableTypes.enabled", inlay_hints.include_inlay_variable_type_hints;
    "includeInlayVariableTypeHintsWhenTypeMatchesName", "inlayHints.variableTypes.suppressWhenTypeMatchesName,invert", inlay_hints.include_inlay_variable_type_hints_when_type_matches_name;
    "includeInlayPropertyDeclarationTypeHints", "inlayHints.propertyDeclarationTypes.enabled", inlay_hints.include_inlay_property_declaration_type_hints;
    "includeInlayFunctionLikeReturnTypeHints", "inlayHints.functionLikeReturnTypes.enabled", inlay_hints.include_inlay_function_like_return_type_hints;
    "includeInlayEnumMemberValueHints", "inlayHints.enumMemberValues.enabled", inlay_hints.include_inlay_enum_member_value_hints;
    // CodeLens
    "referencesCodeLensEnabled", "referencesCodeLens.enabled", code_lens.references_code_lens_enabled;
    "implementationsCodeLensEnabled", "implementationsCodeLens.enabled", code_lens.implementations_code_lens_enabled;
    "referencesCodeLensShowOnAllFunctions", "referencesCodeLens.showOnAllFunctions", code_lens.references_code_lens_show_on_all_functions;
    "implementationsCodeLensShowOnInterfaceMethods", "implementationsCodeLens.showOnInterfaceMethods", code_lens.implementations_code_lens_show_on_interface_methods;
    "implementationsCodeLensShowOnAllClassMethods", "implementationsCodeLens.showOnAllClassMethods", code_lens.implementations_code_lens_show_on_all_class_methods;
    // UserPreferences
    "preferGoToSourceDefinition", "", prefer_go_to_source_definition;
    "excludeLibrarySymbolsInNavTo", "workspaceSymbols.excludeLibrarySymbols", exclude_library_symbols_in_nav_to;
    // ts#64554: the raw name `workspaceSymbolsScope` is new.
    "workspaceSymbolsScope", "workspaceSymbols.scope", workspace_symbols_scope;
    "formatEnabled", "format.enabled" or "format.enable", enable_formatting;
    "validateEnabled", "validate.enabled" or "validate.enable", enable_validation;
    "disableSuggestions", "", disable_suggestions;
    "disableLineTextInReferences", "", disable_line_text_in_references;
    "displayPartsForJSDoc", "", display_parts_for_js_doc;
    "reportStyleChecksAsWarnings", "reportStyleChecksAsWarnings", report_style_checks_as_warnings;
    // ts#64554: the raw name `locale` is new.
    "locale", "locale", locale;
    "disableAutomaticTypeAcquisition", "disableAutomaticTypeAcquisition", disable_automatic_type_acquisition;
    "automaticTypeAcquisitionEnabled", "tsserver.automaticTypeAcquisition.enabled", automatic_type_acquisition_enabled;
    "customConfigFileName", "customConfigFileName", custom_config_file_name;
}

// Go: ls/lsutil/userpreferences.go:628 parseConfigPathTag (at 673a5f17d713; removed by ts#64554, which generates the per-field code in ls/lsutil/userpreferences_generated.go)
/// The name of a tag, and whether to invert boolean values for it.
fn parse_tag(tag: &'static str) -> (&'static str, bool) {
    match tag.strip_suffix(",invert") {
        Some(name) => (name, true),
        None => (tag, false),
    }
}

fn invert_bool(val: LspAny, invert: bool) -> LspAny {
    match val {
        LspAny::Bool(b) => LspAny::Bool(b != invert),
        val => val,
    }
}

// Go: ls/lsutil/userpreferences.go:147 getNestedValue
// PORT: Go starts from `any(config)`. `current` is `None` only for that root
// map, before the first part is read.
fn get_nested_value<'a>(config: &'a IndexMap<String, LspAny>, path: &str) -> Option<&'a LspAny> {
    let mut current: Option<&LspAny> = None;
    for part in path.split('.') {
        let m = match current {
            None => config,
            Some(LspAny::Object(m)) => m,
            Some(_) => return None,
        };
        current = Some(m.get(part)?);
    }
    current
}

// Go: ls/lsutil/userpreferences.go:162 setNestedValue
fn set_nested_value(config: &mut IndexMap<String, LspAny>, path: &str, value: LspAny) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut current = config;
    for part in &parts[..parts.len() - 1] {
        if !matches!(current.get(*part), Some(LspAny::Object(_))) {
            current.insert(part.to_string(), LspAny::Object(IndexMap::new()));
        }
        let Some(LspAny::Object(next)) = current.get_mut(*part) else {
            unreachable!("the map was just set")
        };
        current = next;
    }
    current.insert(parts[parts.len() - 1].to_string(), value);
}

// Go: ls/lsutil/userpreferences.go:669 setRawFieldsFromConfig (at 673a5f17d713; removed by ts#64554, which generates the per-field code in ls/lsutil/userpreferences_generated.go)
// PORT: Go takes the struct as a `reflect.Value`; here it is `p`.
fn set_raw_fields_from_config(p: &mut UserPreferences, settings: &IndexMap<String, LspAny>) {
    let mut fields = preference_fields(p);
    // PORT: Go ranges over a map in random order. Each raw name sets its own
    // field, so the order does not change the result.
    for (name, value) in settings {
        for (tags, field) in PREFERENCE_TAGS.iter().zip(&mut fields) {
            let (raw_name, invert) = parse_tag(tags.raw);
            if raw_name == name && !matches!(value, LspAny::Null) {
                field.parse(&invert_bool(value.clone(), invert));
            }
        }
    }
}

impl UserPreferences {
    // Go: ls/lsutil/userpreferences.go:685 (UserPreferences).withConfig (at 673a5f17d713; ts#64554 generates it: ls/lsutil/userpreferences_generated.go:637 UserPreferences.withConfig)
    // PORT: Go has a value receiver; this works on a copy of `self`.
    pub(crate) fn with_config(&self, config: &IndexMap<String, LspAny>) -> UserPreferences {
        let mut p = self.clone();

        // Raw UserPreferences can be provided directly, notably via LSP initializationOptions.
        set_raw_fields_from_config(&mut p, config);

        // Process "unstable" section first - allows any field to be set by raw name.
        // This mirrors VS Code's behavior: { ...config.get('unstable'), ...stableOptions }
        // where stable options are spread after and take precedence.
        if let Some(LspAny::Object(unstable)) = config.get("unstable") {
            set_raw_fields_from_config(&mut p, unstable);
        }

        // Process path-based config (VS Code style nested paths).
        // These run after unstable, so stable config values take precedence.
        for (tags, field) in PREFERENCE_TAGS.iter().zip(preference_fields(&mut p)) {
            for tag in [tags.config, tags.fallback_config] {
                let (path, invert) = parse_tag(tag);
                if path.is_empty() {
                    continue;
                }
                let Some(val) = get_nested_value(config, path) else {
                    continue;
                };
                let val = invert_bool(val.clone(), invert);
                if path == CASE_SENSITIVITY_PATH {
                    field.parse(&parse_case_sensitivity(val));
                } else if !matches!(val, LspAny::Null) {
                    field.parse(&val);
                }
                break;
            }
        }

        // Validate CustomConfigFileName for path traversal
        if !p.custom_config_file_name.is_empty() {
            // PORT: Go `strings.TrimSpace` trims Unicode White_Space, as
            // `str::trim` does.
            let name = p.custom_config_file_name.trim().to_string();
            if name.contains(['/', '\\']) || name == ".." || name == "." {
                p.custom_config_file_name = String::new();
            } else {
                p.custom_config_file_name = name;
            }
        }

        p
    }
}

// Go: ls/lsutil/userpreferences.go:793 (*UserPreferences).MarshalJSONTo (at 673a5f17d713; ts#64554 generates it: ls/lsutil/userpreferences_generated.go:1053 UserPreferences.MarshalJSONTo)
impl MarshalerTo for UserPreferences {
    fn marshal_json_to(&self, enc: &mut String) -> Result<(), JsonError> {
        let mut config: IndexMap<String, LspAny> = IndexMap::new();

        // PORT: a copy, because `preference_fields` gives mutable fields.
        let mut p = self.clone();
        for (tags, field) in PREFERENCE_TAGS.iter().zip(preference_fields(&mut p)) {
            let val = field.serialize();
            if matches!(val, LspAny::Null) {
                continue;
            }

            // Prefer config path if available, otherwise use unstable section
            if !tags.config.is_empty() {
                let (path, invert) = parse_tag(tags.config);
                set_nested_value(&mut config, path, invert_bool(val, invert));
            } else {
                let (raw_name, invert) = parse_tag(tags.raw);
                let path = format!("unstable.{raw_name}");
                set_nested_value(&mut config, &path, invert_bool(val, invert));
            }
        }

        // PORT: Go marshals with `json.Deterministic(true)`, which writes the
        // keys of every `map[string]any` in `slices.Sort` order (bytewise).
        sort_keys_deterministic(&mut config);
        config.marshal_json_to(enc)
    }
}

// PORT: the Go `json.Deterministic(true)` map key order, applied to every
// nested object. `String` `Ord` is the bytewise Go `slices.Sort` order.
fn sort_keys_deterministic(m: &mut IndexMap<String, LspAny>) {
    m.sort_keys();
    for v in m.values_mut() {
        sort_any_keys_deterministic(v);
    }
}

fn sort_any_keys_deterministic(v: &mut LspAny) {
    match v {
        LspAny::Object(m) => sort_keys_deterministic(m),
        LspAny::Array(items) => {
            for item in items {
                sort_any_keys_deterministic(item);
            }
        }
        _ => {}
    }
}

// Go: ls/lsutil/userpreferences.go:184 (*UserPreferences).UnmarshalJSONFrom
impl UnmarshalerFrom for UserPreferences {
    fn unmarshal_json_from(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let mut config: IndexMap<String, LspAny> = IndexMap::new();
        json_unmarshal_decode(dec, &mut config)?;
        // Start with defaults, then overlay parsed values
        *self = new_default_user_preferences().with_config(&config);
        Ok(())
    }
}

// --- Helper methods ---

impl UserPreferences {
    // Go: ls/lsutil/userpreferences.go:203 (UserPreferences).ModuleSpecifierPreferences
    pub fn module_specifier_preferences(&self) -> crate::modulespecifiers::UserPreferences {
        crate::modulespecifiers::UserPreferences {
            import_module_specifier_preference: self.import_module_specifier_preference,
            import_module_specifier_ending: self.import_module_specifier_ending,
            auto_import_specifier_exclude_regexes: self
                .auto_import_specifier_exclude_regexes
                .clone(),
        }
    }

    // Go: ls/lsutil/userpreferences.go:211 (UserPreferences).ParsedAutoImportFileExcludePatterns
    // PORT: Go returns a nil `*SpecMatcher` for no patterns; that is `None`.
    pub fn parsed_auto_import_file_exclude_patterns(
        &self,
        use_case_sensitive_file_names: bool,
    ) -> Option<crate::frontend::vfs::vfsmatch::SpecMatcher> {
        crate::frontend::vfs::vfsmatch::new_spec_matcher(
            &self.auto_import_file_exclude_patterns,
            "",
            crate::frontend::vfs::vfsmatch::Usage::Exclude,
            use_case_sensitive_file_names,
        )
    }

    // Go: ls/lsutil/userpreferences.go:215 (UserPreferences).IsModuleSpecifierExcluded
    pub fn is_module_specifier_excluded(&self, module_specifier: &str) -> bool {
        crate::modulespecifiers::is_excluded_by_regex(
            module_specifier,
            &self.auto_import_specifier_exclude_regexes,
        )
    }
}

// Go: ls/lsutil/userpreferences.go:219 ParseUserPreferences
pub fn parse_user_preferences(items: &IndexMap<String, LspAny>) -> UserPreferences {
    let mut prefs = new_default_user_preferences();
    // Apply editor settings first (tabSize, indentSize, etc.) as raw-name defaults,
    // then overlay language-specific settings with increasing precedence:
    // editor < javascript < typescript < js/ts
    if let Some(editor_item) = items.get("editor")
        && !matches!(editor_item, LspAny::Null)
        && let LspAny::Object(editor_settings) = editor_item
    {
        let mut normalized_settings = editor_settings.clone();
        if let Some(tab_size) = normalized_settings.get("tabSize").cloned() {
            if !normalized_settings.contains_key("indentSize") {
                normalized_settings.insert("indentSize".to_string(), tab_size);
            }
        }
        if let Some(insert_spaces) = normalized_settings.get("insertSpaces").cloned() {
            if !normalized_settings.contains_key("convertTabsToSpaces") {
                normalized_settings.insert("convertTabsToSpaces".to_string(), insert_spaces);
            }
        }
        let mut config: IndexMap<String, LspAny> = IndexMap::new();
        config.insert("unstable".to_string(), LspAny::Object(normalized_settings));
        prefs = prefs.with_config(&config);
    }
    // Apply javascript, then typescript, then js/ts (highest precedence).
    for section in ["javascript", "typescript", "js/ts"] {
        if let Some(item) = items.get(section)
            && !matches!(item, LspAny::Null)
            && let LspAny::Object(settings) = item
        {
            prefs = prefs.with_config(settings);
        }
    }
    prefs
}

// PORT: Go `strings.ToLower` maps each rune with the simple (one rune)
// `unicode.ToLower`. The first char of Rust `char::to_lowercase` is that
// mapping (U+0130 is the only multi-char case, and it starts with 'i'). Rust
// `str::to_lowercase` also applies the final-sigma rule, which Go does not.
fn strings_to_lower(s: &str) -> String {
    s.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ls::lsutil::IndentStyle;

    fn config(entries: Vec<(&str, LspAny)>) -> IndexMap<String, LspAny> {
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect()
    }

    fn object(entries: Vec<(&str, LspAny)>) -> LspAny {
        LspAny::Object(config(entries))
    }

    fn string(s: &str) -> LspAny {
        LspAny::String(s.to_string())
    }

    // Go: ls/lsutil/userpreferences_test.go:13 TestUserPreferencesParsingEdgeCases (ts#64554)
    // PORT: "empty array is not nil" has no Rust subject (a Vec has no nil);
    // the case is kept and checks the empty Vec.
    #[test]
    fn test_user_preferences_parsing_edge_cases() {
        type Expected = fn(&mut UserPreferences);
        let tests: Vec<(&str, IndexMap<String, LspAny>, Expected)> = vec![
            (
                "null raw values leave preferences unchanged",
                config(vec![
                    ("quotePreference", LspAny::Null),
                    ("maximumHoverLength", LspAny::Null),
                    ("includeCompletionsForModuleExports", LspAny::Null),
                ]),
                |_| {},
            ),
            (
                "invalid boolean becomes unknown",
                config(vec![(
                    "includeCompletionsForModuleExports",
                    string("invalid"),
                )]),
                |p| p.include_completions_for_module_exports = Tristate::Unknown,
            ),
            (
                "case-insensitive enums",
                config(vec![
                    ("quotePreference", string("SINGLE")),
                    ("jsxAttributeCompletionStyle", string("BRACES")),
                    ("organizeImportsCaseFirst", string("LOWER")),
                    ("includeInlayParameterNameHints", string("ALL")),
                    ("organizeImportsTypeOrder", string("FIRST")),
                    ("workspaceSymbolsScope", string("CURRENTPROJECT")),
                ]),
                |p| {
                    p.quote_preference = QuotePreference::SINGLE;
                    p.jsx_attribute_completion_style = JsxAttributeCompletionStyle::BRACES;
                    p.organize_imports_case_first = OrganizeImportsCaseFirst::LOWER;
                    p.inlay_hints.include_inlay_parameter_name_hints =
                        IncludeInlayParameterNameHints::ALL;
                    p.organize_imports_type_order = OrganizeImportsTypeOrder::FIRST;
                    p.workspace_symbols_scope = WorkspaceSymbolsScope::CURRENT_PROJECT;
                },
            ),
            (
                "present null primary path prevents fallback",
                config(vec![(
                    "suggest",
                    object(vec![
                        ("jsdoc", object(vec![("enabled", LspAny::Null)])),
                        ("completeJSDocs", LspAny::Bool(false)),
                    ]),
                )]),
                |_| {},
            ),
            (
                "null case sensitivity becomes unknown",
                config(vec![(
                    "preferences",
                    object(vec![(
                        "organizeImports",
                        object(vec![("caseSensitivity", LspAny::Null)]),
                    )]),
                )]),
                |p| p.organize_imports_ignore_case = Tristate::Unknown,
            ),
            (
                "numeric conversion and array filtering",
                config(vec![
                    ("maximumHoverLength", LspAny::Number(9.8)),
                    ("indentStyle", LspAny::Number(1.7)),
                    (
                        "autoImportFileExcludePatterns",
                        LspAny::Array(vec![
                            string("first"),
                            LspAny::Bool(false),
                            LspAny::Number(3.0),
                            string("second"),
                        ]),
                    ),
                ]),
                |p| {
                    p.maximum_hover_length = 9;
                    p.format_code_settings.editor_settings.indent_style = IndentStyle::BLOCK;
                    p.auto_import_file_exclude_patterns =
                        vec!["first".to_string(), "second".to_string()];
                },
            ),
            (
                "empty array is not nil",
                config(vec![(
                    "autoImportFileExcludePatterns",
                    LspAny::Array(vec![]),
                )]),
                |p| p.auto_import_file_exclude_patterns = Vec::new(),
            ),
            (
                "invalid module specifier preference uses its default",
                config(vec![(
                    "importModuleSpecifierPreference",
                    LspAny::Bool(true),
                )]),
                |p| {
                    p.import_module_specifier_preference =
                        ImportModuleSpecifierPreference::Shortest;
                },
            ),
        ];
        for (name, config, expected) in tests {
            let mut base = new_default_user_preferences();
            base.quote_preference = QuotePreference::DOUBLE;
            base.maximum_hover_length = 17;
            base.organize_imports_ignore_case = Tristate::True;
            let mut want = base.clone();
            expected(&mut want);
            assert_eq!(base.with_config(&config), want, "{name}");
        }
    }
}
