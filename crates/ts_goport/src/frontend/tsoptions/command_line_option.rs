use crate::diagnostics::Message;
use crate::flags_macros::go_enum;
use crate::frontend::prelude::*;
use goport_cell::once::LazyLock;

// Go: tsoptions/commandlineoption.go:10 CommandLineOptionKind
// PORT: Go has a string type. Here each kind is a number, and `as_str` has
// its text: each declaration is 32 bytes smaller with numbers for the kind
// and the extra validation. Go `CommandLineOptionTypeX` constants are the
// associated constants `CommandLineOptionKind::X`.
go_enum!(CommandLineOptionKind, u8 {
    NONE = 0; // the zero value ""
    STRING = 1; // Go: tsoptions/commandlineoption.go:13 CommandLineOptionTypeString
    NUMBER = 2; // Go: tsoptions/commandlineoption.go:14 CommandLineOptionTypeNumber
    BOOLEAN = 3; // Go: tsoptions/commandlineoption.go:15 CommandLineOptionTypeBoolean
    OBJECT = 4; // Go: tsoptions/commandlineoption.go:16 CommandLineOptionTypeObject
    LIST = 5; // Go: tsoptions/commandlineoption.go:17 CommandLineOptionTypeList
    LIST_OR_ELEMENT = 6; // Go: tsoptions/commandlineoption.go:18 CommandLineOptionTypeListOrElement
    ENUM = 7; // Go: tsoptions/commandlineoption.go:19 CommandLineOptionTypeEnum (map)
});

impl CommandLineOptionKind {
    /// The Go string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::STRING => "string",
            Self::NUMBER => "number",
            Self::BOOLEAN => "boolean",
            Self::OBJECT => "object",
            Self::LIST => "list",
            Self::LIST_OR_ELEMENT => "listOrElement",
            Self::ENUM => "enum",
            _ => "",
        }
    }
}

/// Go `any` in option code (`CompilerOptionsValue`, enum map values,
/// `DefaultValueDescription`, and values read from tsconfig JSON).
// Go: tsoptions/commandlineoption.go:145 CompilerOptionsValue
// PORT: Go `any` becomes a closed enum with one variant per dynamic type
// that tsoptions stores in an `any`. `Nil` is Go untyped nil. `Int` is a Go
// `int`, `Number` a JSON `float64`. `List` is a non-nil `[]any`, `NilList`
// a nil `[]any`, and `Map` is `*collections.OrderedMap[string, any]`.
// `StringList`, `Paths` and `IntPtr` are the typed `[]string`,
// `*OrderedMap[string, []string]` and `*int` values of `core.CompilerOptions`
// fields (a typed nil pointer is not Go untyped nil, so these keep their own
// `None`). Go `int` is 64-bit, so `Int` and `IntPtr` hold an `i64`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum CompilerOptionsValue {
    #[default]
    Nil,
    Bool(bool),
    Int(i64),
    Number(f64),
    String(String),
    Message(&'static Message),
    Tristate(Tristate),
    ScriptTarget(ScriptTarget),
    ModuleKind(ModuleKind),
    ModuleResolutionKind(ModuleResolutionKind),
    ModuleDetectionKind(ModuleDetectionKind),
    JsxEmit(JsxEmit),
    NewLineKind(NewLineKind),
    List(Vec<CompilerOptionsValue>),
    /// Go `[]any(nil)` in an `any`, which is not Go nil. It is a slice to
    /// `reflect` and `.([]any)` with no elements, and it stays nil through
    /// `core.MapIndex`, `core.Filter`, `core.Map` and `ParseStringArray`, so
    /// the option is unset. JSON conversion makes it for an array whose
    /// elements are all null, `convertJsonOptionOfListType` for a value that
    /// is not an array, and `ParseListTypeOption` for a list that filters to
    /// nothing.
    NilList,
    Map(IndexMap<String, CompilerOptionsValue>),
    /// Go `map[string]any`: what a Go JSON decode into an `any` makes for an
    /// object (the values of the API's `RawCompilerOptions`, ts#64159). Go
    /// code that asserts `*collections.OrderedMap[string, any]` (`Map`) does
    /// not match it, so a raw API "plugins" entry gets no name (Go N'
    /// tsoptions/options_generated.go:154-161).
    /// PORT: the Rust map keeps the input order; a Go map has no order.
    GoMap(IndexMap<String, CompilerOptionsValue>),
    StringList(Vec<String>),
    Paths(Option<IndexMap<String, Option<Vec<String>>>>),
    IntPtr(Option<i64>),
    /// Go `struct{}{}`, returned by `convertToJson` for a missing root.
    EmptyStruct,
}

impl CompilerOptionsValue {
    /// Go `value == nil` on an `any`.
    #[must_use]
    pub fn is_nil(&self) -> bool {
        matches!(self, CompilerOptionsValue::Nil)
    }

    /// Go `value.([]any)`: the elements of a `List` or a `NilList`.
    #[must_use]
    pub fn as_any_slice(&self) -> Option<&[CompilerOptionsValue]> {
        match self {
            CompilerOptionsValue::List(list) => Some(list),
            CompilerOptionsValue::NilList => Some(&[]),
            _ => None,
        }
    }
}

// Go: tsoptions/commandlineoption.go:85 CommandLineOption
// PORT: Go `string` fields of the static declarations are `&'static str`.
// Go unexported fields are plain `pub` fields. The declarations are static
// data, so Go pointer identity is `std::ptr::eq`: a declaration is a static
// or an element of a static array.
// A message is the address of its `diag` static (`&diag::X`), and
// `description` and `category` read the static: Go compares
// `*diagnostics.Message` pointers (help and showConfig use `std::ptr::eq`),
// and a `&Message` that the compiler copies into a declaration is not the
// pointer that the static holds.
#[derive(Clone)]
pub struct CommandLineOption {
    pub name: &'static str,
    pub short_name: &'static str,
    pub kind: CommandLineOptionKind,

    // used in parsing
    pub is_file_path: bool,
    pub is_ts_config_only: bool,
    pub is_command_line_only: bool,

    // used in output
    pub description: Option<&'static &'static Message>,
    pub default_value_description: OptionValue,
    pub show_in_simplified_help_view: bool,

    // used in output in serializing and generate tsconfig
    pub category: Option<&'static &'static Message>,

    // What kind of extra validation `validateJsonOptionValue` should do
    pub extra_validation: ExtraValidation,

    // checks that option with number type has value >= minValue
    pub min_value: i32,

    // true or undefined
    // used for configDirTemplateSubstitutionOptions
    pub allow_config_dir_template_substitution: bool,

    // used for filter in compilerrunner
    pub affects_declaration_path: bool,
    pub affects_program_structure: bool,
    pub affects_semantic_diagnostics: bool,
    pub affects_build_info: bool,
    pub affects_bind_diagnostics: bool,
    pub affects_source_file: bool,
    pub affects_module_resolution: bool,
    pub affects_emit: bool,

    pub allow_js_flag: bool,
    pub strict_flag: bool,

    // used in transpileoptions worker
    // todo: revisit to see if this can be reduced to boolean
    pub transpile_option_value: Tristate,

    // used for CommandLineOptionTypeList
    pub list_preserve_falsy_values: bool,
    // used for compilerOptionsDeclaration
    pub element_options: Option<&'static LazyLock<CommandLineOptionNameMap>>,
}

/// A value that the static declarations hold: a `DefaultValueDescription` or
/// a value of an enum map. `value` makes the Go `any`.
// PORT: `CompilerOptionsValue` has owned texts, so it cannot be static data.
#[derive(Clone, Copy, Debug)]
pub enum OptionValue {
    Nil,
    Bool(bool),
    Int(i64),
    String(&'static str),
    /// The address of a `diag` static, as in CommandLineOption.
    Message(&'static &'static Message),
    Tristate(Tristate),
    ScriptTarget(ScriptTarget),
    ModuleKind(ModuleKind),
    ModuleResolutionKind(ModuleResolutionKind),
    ModuleDetectionKind(ModuleDetectionKind),
    JsxEmit(JsxEmit),
    NewLineKind(NewLineKind),
}

impl OptionValue {
    #[must_use]
    pub fn value(self) -> CompilerOptionsValue {
        match self {
            OptionValue::Nil => CompilerOptionsValue::Nil,
            OptionValue::Bool(b) => CompilerOptionsValue::Bool(b),
            OptionValue::Int(i) => CompilerOptionsValue::Int(i),
            OptionValue::String(s) => CompilerOptionsValue::String(s.to_string()),
            OptionValue::Message(m) => CompilerOptionsValue::Message(*m),
            OptionValue::Tristate(t) => CompilerOptionsValue::Tristate(t),
            OptionValue::ScriptTarget(k) => CompilerOptionsValue::ScriptTarget(k),
            OptionValue::ModuleKind(k) => CompilerOptionsValue::ModuleKind(k),
            OptionValue::ModuleResolutionKind(k) => CompilerOptionsValue::ModuleResolutionKind(k),
            OptionValue::ModuleDetectionKind(k) => CompilerOptionsValue::ModuleDetectionKind(k),
            OptionValue::JsxEmit(k) => CompilerOptionsValue::JsxEmit(k),
            OptionValue::NewLineKind(k) => CompilerOptionsValue::NewLineKind(k),
        }
    }
}

/// The names of an enum option and their values, in Go order (Go
/// `*collections.OrderedMap[string, any]`).
#[derive(Clone, Copy, Debug)]
pub struct CommandLineOptionEnumMap(pub &'static [(&'static str, OptionValue)]);

impl CommandLineOptionEnumMap {
    /// The value of a name.
    #[must_use]
    pub fn get(self, name: &str) -> Option<CompilerOptionsValue> {
        let entry = self.0.iter().find(|(key, _)| *key == name);
        entry.map(|(_, value)| value.value())
    }

    pub fn keys(self) -> impl ExactSizeIterator<Item = &'static str> {
        self.0.iter().map(|(key, _)| *key)
    }

    /// The names of a value: Go `v == value` on two `any` values.
    pub fn names_of(self, value: &CompilerOptionsValue) -> impl Iterator<Item = &'static str> {
        let entries = self.0.iter().filter(move |(_, v)| v.value() == *value);
        entries.map(|(key, _)| *key)
    }
}

// Go: tsoptions/commandlineoption.go:115 extraValidation
// PORT: Go has a string type; here each value is a number. ts#64457 removed
// extraValidationNone and extraValidationSpec (only the removed watch options
// used "spec"); `NONE` stays as the Rust name of the zero value.
go_enum!(ExtraValidation, u8 {
    NONE = 0;
    LOCALE = 1; // Go: tsoptions/commandlineoption.go:117 extraValidationLocale
});

/// The entry of `name` in a static table that has the Go map keys in its
/// first column.
fn entry<T>(table: &'static [(&'static str, T)], name: &str) -> Option<&'static T> {
    let entry = table.iter().find(|(key, _)| *key == name);
    entry.map(|(_, value)| value)
}

impl Default for CommandLineOption {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl CommandLineOption {
    /// The zero value of every field.
    pub const DEFAULT: CommandLineOption = CommandLineOption {
        name: "",
        short_name: "",
        kind: CommandLineOptionKind::NONE,
        is_file_path: false,
        is_ts_config_only: false,
        is_command_line_only: false,
        description: None,
        default_value_description: OptionValue::Nil,
        show_in_simplified_help_view: false,
        category: None,
        extra_validation: ExtraValidation::NONE,
        min_value: 0,
        allow_config_dir_template_substitution: false,
        affects_declaration_path: false,
        affects_program_structure: false,
        affects_semantic_diagnostics: false,
        affects_build_info: false,
        affects_bind_diagnostics: false,
        affects_source_file: false,
        affects_module_resolution: false,
        affects_emit: false,
        allow_js_flag: false,
        strict_flag: false,
        transpile_option_value: Tristate::Unknown,
        list_preserve_falsy_values: false,
        element_options: None,
    };

    /// Go `Description`.
    #[must_use]
    pub fn description(&self) -> Option<&'static Message> {
        self.description.copied()
    }

    /// Go `Category == message`.
    #[must_use]
    pub fn has_category(&self, message: &'static Message) -> bool {
        self.category
            .is_some_and(|category| std::ptr::eq(*category, message))
    }

    // Go: tsoptions/commandlineoption.go:119 DeprecatedKeys
    // PORT: a Go nil set is an empty list.
    #[must_use]
    pub fn deprecated_keys(&self) -> &'static [&'static str] {
        if self.kind != CommandLineOptionKind::ENUM {
            return &[];
        }
        entry(COMMAND_LINE_OPTION_DEPRECATED, self.name)
            .copied()
            .unwrap_or_default()
    }

    // Go: tsoptions/commandlineoption.go:126 EnumMap
    #[must_use]
    pub fn enum_map(&self) -> Option<CommandLineOptionEnumMap> {
        if self.kind != CommandLineOptionKind::ENUM {
            return None;
        }
        entry(COMMAND_LINE_OPTION_ENUM_MAP, self.name).copied()
    }

    // Go: tsoptions/commandlineoption.go:133 Elements
    #[must_use]
    pub fn elements(&self) -> Option<&'static CommandLineOption> {
        if self.kind != CommandLineOptionKind::LIST
            && self.kind != CommandLineOptionKind::LIST_OR_ELEMENT
        {
            return None;
        }
        entry(COMMAND_LINE_OPTION_ELEMENTS, self.name)
    }

    // Go: tsoptions/commandlineoption.go:140 DisallowNullOrUndefined
    #[must_use]
    pub fn disallow_null_or_undefined(&self) -> bool {
        self.name == "extends"
    }
}

// CommandLineOption.Elements()
// Go: tsoptions/declarations_generated.go:984 commandLineOptionElements
// PORT: the Go maps of these declarations are static tables. An option finds
// its entry by its name.
static COMMAND_LINE_OPTION_ELEMENTS: &[(&str, CommandLineOption)] = &[
    (
        "lib",
        CommandLineOption {
            name: "lib",
            kind: CommandLineOptionKind::ENUM, // libMap,
            default_value_description: OptionValue::Tristate(Tristate::Unknown),
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "rootDirs",
        CommandLineOption {
            name: "rootDirs",
            kind: CommandLineOptionKind::STRING,
            is_file_path: true,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "typeRoots",
        CommandLineOption {
            name: "typeRoots",
            kind: CommandLineOptionKind::STRING,
            is_file_path: true,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "types",
        CommandLineOption {
            name: "types",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "moduleSuffixes",
        CommandLineOption {
            name: "moduleSuffixes",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "customConditions",
        CommandLineOption {
            name: "condition",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "plugins",
        CommandLineOption {
            name: "plugin",
            kind: CommandLineOptionKind::OBJECT,
            ..CommandLineOption::DEFAULT
        },
    ),
    // For tsconfig root options
    (
        "references",
        CommandLineOption {
            name: "references",
            kind: CommandLineOptionKind::OBJECT,
            ..CommandLineOption::DEFAULT
        },
    ),
    // tsgo#4712
    (
        "contentMappers",
        CommandLineOption {
            name: "contentMappers",
            kind: CommandLineOptionKind::OBJECT,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "files",
        CommandLineOption {
            name: "files",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "include",
        CommandLineOption {
            name: "include",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "exclude",
        CommandLineOption {
            name: "exclude",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    (
        "extends",
        CommandLineOption {
            name: "extends",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
    // Test infra options
    (
        "libFiles",
        CommandLineOption {
            name: "libFiles",
            kind: CommandLineOptionKind::STRING,
            ..CommandLineOption::DEFAULT
        },
    ),
];

// CommandLineOption.EnumMap()
// Go: tsoptions/declarations_generated.go:1354 commandLineOptionEnumMap
static COMMAND_LINE_OPTION_ENUM_MAP: &[(&str, CommandLineOptionEnumMap)] = &[
    ("lib", LIB_MAP),
    ("moduleResolution", MODULE_RESOLUTION_OPTION_MAP),
    ("module", MODULE_OPTION_MAP),
    ("target", TARGET_OPTION_MAP),
    ("moduleDetection", MODULE_DETECTION_OPTION_MAP),
    ("jsx", JSX_OPTION_MAP),
    ("newLine", NEW_LINE_OPTION_MAP),
];

// CommandLineOption.DeprecatedKeys()
// Go: tsoptions/declarations_generated.go:1364 commandLineOptionDeprecated
static COMMAND_LINE_OPTION_DEPRECATED: &[(&str, &[&str])] = &[
    ("module", &["none", "amd", "system", "umd"]),
    ("moduleResolution", &["node", "classic", "node10"]),
    ("target", &["es5"]),
];
