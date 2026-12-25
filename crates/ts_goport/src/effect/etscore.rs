//! Port of Effect-TS/tsgo `etscore` at `@effect/tsgo@0.51.1`: the
//! `@effect/language-service` plugin options, severities and the command
//! line mode flag.
//!
//! PORT: the texts of the config are interned (`Atom`), so the options hold
//! `&'static str`.

use crate::frontend::tsoptions::command_line_option::CompilerOptionsValue as Value;
use crate::gostd::strings;
use goport_cell::atom::Atom;
use goport_cell::index_map::IndexMap;
use std::sync::atomic::{AtomicBool, Ordering};

// Go: etscore/consts.go
pub const EFFECT_PLUGIN_NAME: &str = "@effect/language-service";

// Go: etscore/version_generated.go EffectVersion
/// The `@effect/tsgo` release this port follows. Update it with the port.
/// Build info written with the rules on records it (`build_info_version`).
pub const EFFECT_VERSION: &str = "0.51.1";

// Go: etscore/severity.go
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Severity {
    #[default]
    Off,
    Warning,
    Error,
    Suggestion,
    Message,
    /// Used in directives only, not in tsconfig.
    SkipFile,
}

impl Severity {
    const ALL: [Severity; 6] = [
        Severity::Off,
        Severity::Warning,
        Severity::Error,
        Severity::Suggestion,
        Severity::Message,
        Severity::SkipFile,
    ];

    // Go: etscore/severity.go ParseSeverity
    #[must_use]
    pub fn parse(s: &str) -> Severity {
        let name = strings::to_lower(s.trim());
        if name == "warn" {
            return Severity::Warning;
        }
        let severity = Severity::ALL.into_iter().find(|s| s.as_str() == name);
        severity.unwrap_or(Severity::Error)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Off => "off",
            Severity::Warning => "warning",
            Severity::Error => "error",
            Severity::Suggestion => "suggestion",
            Severity::Message => "message",
            Severity::SkipFile => "skip-file",
        }
    }

    #[must_use]
    pub fn is_off(self) -> bool {
        self == Severity::Off || self == Severity::SkipFile
    }

    fn visibility_rank(self) -> i32 {
        match self {
            Severity::Error => 4,
            Severity::Warning => 3,
            Severity::Suggestion => 2,
            Severity::Message => 1,
            _ => 0,
        }
    }

    #[must_use]
    pub fn at_least_as_visible_as(self, min: Severity) -> bool {
        self.visibility_rank() >= min.visibility_rank()
    }
}

// Go: etscore/climode.go
static COMMAND_LINE_MODE: AtomicBool = AtomicBool::new(false);

/// Go `EnterCommandLineMode`: sets the mode and returns a guard that restores
/// the previous value when dropped.
#[must_use]
pub fn enter_command_line_mode() -> CommandLineModeGuard {
    CommandLineModeGuard {
        prev: COMMAND_LINE_MODE.swap(true, Ordering::SeqCst),
    }
}

pub struct CommandLineModeGuard {
    prev: bool,
}

impl Drop for CommandLineModeGuard {
    fn drop(&mut self) {
        COMMAND_LINE_MODE.store(self.prev, Ordering::SeqCst);
    }
}

#[must_use]
pub fn is_command_line_mode() -> bool {
    COMMAND_LINE_MODE.load(Ordering::SeqCst)
}

/// Go `map[string]V`, in the order of the config. Two maps with the same
/// entries are equal in any order.
#[derive(Clone, Debug)]
pub struct Named<V>(Vec<(&'static str, V)>);

impl<V> Default for Named<V> {
    fn default() -> Self {
        Named(Vec::new())
    }
}

impl<V: Copy> Named<V> {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<V> {
        self.entries().find(|entry| entry.0 == name).map(|e| e.1)
    }

    pub fn insert(&mut self, name: &'static str, value: V) {
        match self.0.iter_mut().find(|entry| entry.0 == name) {
            Some(entry) => entry.1 = value,
            None => self.0.push((name, value)),
        }
    }

    pub fn entries(&self) -> impl Iterator<Item = (&'static str, V)> {
        self.0.iter().copied()
    }
}

impl<V: Copy + PartialEq> PartialEq for Named<V> {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.entries().all(|e| other.get(e.0) == Some(e.1))
    }
}

impl<V: Copy + Eq> Eq for Named<V> {}

// Go: etscore/options.go
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPattern {
    pub target: &'static str,
    pub pattern: &'static str,
    /// Go `[]string`; `None` is nil. Build info writes nil as `[]` (no
    /// `omitzero`) and reads it back as `Some([])`, so a nil list from
    /// `extends` (`cloneKeyPatterns`) makes Go check every file again.
    pub skip_leading_path: Option<Vec<&'static str>>,
}

impl KeyPattern {
    /// The pattern of `target` when the config sets nothing.
    #[must_use]
    pub fn of(target: &'static str) -> Self {
        KeyPattern {
            target,
            pattern: "default",
            skip_leading_path: Some(vec!["src/"]),
        }
    }
}

/// Go `*[]T` of an override option. `None` is a nil pointer, `Some(None)` a
/// pointer to a nil slice: a `[]` list cloned through `extends`
/// (`cloneStringSlicePtr`, `cloneKeyPatternsPtr`), or an override
/// `keyPatterns` with no pattern (`parseKeyPatterns` gives nil). Build info
/// writes both `Some` forms as `[]` (the TypeScript-Go json v2 writes a nil
/// slice as `[]`) and reads `[]` back as `Some(Some([]))`. So `Some(None)` is
/// not equal after a round trip, and Go checks every file again (patch 028
/// `reflect.DeepEqual`).
pub type SlicePtr<T> = Option<Option<Vec<T>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopLevelNamedReexportsMode {
    Ignore,
    Follow,
}

impl TopLevelNamedReexportsMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ignore => "ignore",
            Self::Follow => "follow",
        }
    }

    // Go: etscore/options_parser.go parseTopLevelNamedReexports
    fn parse(text: &str) -> Option<Self> {
        let text = strings::to_lower(text);
        let mut modes = [Self::Ignore, Self::Follow].into_iter();
        modes.find(|mode| mode.as_str() == text)
    }
}

/// The options that are on or off, in the order of the build info.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Refactors,
    Diagnostics,
    IncludeSuggestionsInTsc,
    Quickinfo,
    Completions,
    Debug,
    Goto,
    Renames,
    IgnoreSuggestionsInExitCode,
    IgnoreWarningsInExitCode,
    IgnoreErrorsInExitCode,
    SkipDisabledOptimization,
    NoExternal,
    Inlays,
}

/// The name of each `Switch` in the config, and whether it is on when the
/// config does not set it.
pub const SWITCHES: [(&str, bool); 14] = [
    ("refactors", true),
    ("diagnostics", true),
    ("includeSuggestionsInTsc", true),
    ("quickinfo", true),
    ("completions", true),
    ("debug", false),
    ("goto", true),
    ("renames", true),
    ("ignoreEffectSuggestionsInTscExitCode", true),
    ("ignoreEffectWarningsInTscExitCode", false),
    ("ignoreEffectErrorsInTscExitCode", false),
    ("skipDisabledOptimization", false),
    ("noExternal", false),
    ("inlays", false),
];

/// Go `EffectPluginOptions`. An option of the config that is empty or zero
/// is not set (Go `omitzero`), except the 3 strict allow lists, which build
/// info writes as `[]` when the config sets `[]`.
#[derive(Clone, Debug, Default)]
pub struct EffectPluginOptions {
    pub switches: [bool; SWITCHES.len()],
    pub mermaid_provider: &'static str,
    pub layer_graph_follow_depth: i64,
    pub barrel_import_packages: Vec<&'static str>,
    pub import_aliases: Named<&'static str>,
    /// The options that an override can change.
    pub base: OverrideOptions,
    pub overrides: Vec<Override>,
}

/// Go `reflect.DeepEqual` (patch 028).
impl PartialEq for EffectPluginOptions {
    fn eq(&self, other: &Self) -> bool {
        self.values(&Value::NilList) == other.values(&Value::NilList)
    }
}

impl Eq for EffectPluginOptions {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Override {
    pub include: Vec<&'static str>,
    pub exclude: Vec<&'static str>,
    pub options: OverrideOptions,
}

/// The options that are a list of names, in the order of the build info.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameList {
    AllowedUnstableApis,
    AllowedExperimentalApis,
    AllowedDuplicatedPackages,
    EffectFn,
}

/// The name of each `NameList` in the config.
pub const NAME_LISTS: [&str; 4] = [
    "allowedUnstableApis",
    "allowedExperimentalApis",
    "allowedDuplicatedPackages",
    "effectFn",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverrideOptions {
    pub diagnostic_severity: Option<Named<Severity>>,
    pub pipeable_min_arg_count: Option<i64>,
    pub key_patterns: SlicePtr<KeyPattern>,
    pub extended_key_detection: Option<bool>,
    /// By `NameList`.
    pub names: [SlicePtr<&'static str>; NAME_LISTS.len()],
    pub namespace_import_packages: Option<Vec<&'static str>>,
    pub top_level_named_reexports: Option<TopLevelNamedReexportsMode>,
}

pub const EFFECT_FN_SPAN: &str = "span";
pub const EFFECT_FN_UNTRACED: &str = "untraced";
pub const EFFECT_FN_NO_SPAN: &str = "no-span";
pub const EFFECT_FN_INFERRED_SPAN: &str = "inferred-span";
pub const EFFECT_FN_SUGGESTED_SPAN: &str = "suggested-span";

// Go: etscore/options.go DiagnosticsEnabled
#[must_use]
pub fn diagnostics_enabled(config: Option<&EffectPluginOptions>) -> bool {
    config.is_some_and(|c| c.is_on(Switch::Diagnostics) && c.base.diagnostic_severity.is_some())
}

impl EffectPluginOptions {
    // Go: etscore/options.go GetRefactorsEnabled, GetQuickinfoEnabled, ...
    // (callers have no nil receiver)
    #[must_use]
    pub fn is_on(&self, switch: Switch) -> bool {
        self.switches[switch as usize]
    }

    // Go: etscore/options.go GetMermaidBaseURL
    /// The Mermaid base URL of `mermaidProvider`: "" or "mermaid.live" is
    /// https://mermaid.live/edit#, "mermaid.com" is
    /// https://www.mermaidchart.com/play#, any other value is `<value>/edit#`.
    #[must_use]
    pub fn get_mermaid_base_url(&self) -> String {
        match self.mermaid_provider {
            "" | "mermaid.live" => "https://mermaid.live/edit#".to_string(),
            "mermaid.com" => "https://www.mermaidchart.com/play#".to_string(),
            provider => format!("{provider}/edit#"),
        }
    }

    #[must_use]
    pub fn get_layer_graph_follow_depth(&self) -> i64 {
        self.layer_graph_follow_depth.max(0)
    }
}

/// Go `ResolvedEffectPluginOptions`: the options of one file. They are the
/// ones of the config and of each override for the file. The last one that
/// sets an option counts.
#[derive(Clone, Debug, Default)]
pub struct ResolvedEffectPluginOptions<'a>(pub Vec<&'a OverrideOptions>);

impl<'a> ResolvedEffectPluginOptions<'a> {
    fn last<T>(&self, get: impl Fn(&'a OverrideOptions) -> Option<T>) -> Option<T> {
        self.0.iter().rev().find_map(|options| get(options))
    }

    /// The severity that the config sets for the rule.
    #[must_use]
    pub fn severity_of(&self, rule: &str) -> Option<Severity> {
        self.last(|o| o.diagnostic_severity.as_ref()?.get(rule))
    }

    #[must_use]
    pub fn pipeable_min_arg_count(&self) -> i64 {
        let count = self.last(|o| o.pipeable_min_arg_count);
        count.filter(|count| *count > 0).unwrap_or(2)
    }

    #[must_use]
    pub fn extended_key_detection(&self) -> bool {
        self.last(|o| o.extended_key_detection).unwrap_or(false)
    }

    // Go: etscore/options.go GetKeyPatterns, DefaultKeyPatterns
    #[must_use]
    pub fn key_patterns(&self) -> Vec<KeyPattern> {
        let patterns = self.last(|o| o.key_patterns.as_ref()).cloned().flatten();
        let patterns = patterns.filter(|patterns| !patterns.is_empty());
        patterns.unwrap_or_else(|| ["service", "custom"].map(KeyPattern::of).to_vec())
    }

    #[must_use]
    pub fn names(&self, list: NameList) -> &'a [&'static str] {
        let names = self.last(|o| o.names[list as usize].as_ref());
        names.and_then(Option::as_deref).unwrap_or_default()
    }

    #[must_use]
    pub fn namespace_import_packages(&self) -> &'a [&'static str] {
        let packages = self.last(|o| o.namespace_import_packages.as_deref());
        packages.unwrap_or_default()
    }

    /// The names that the main module of a package passes on count too.
    #[must_use]
    pub fn follows_named_reexports(&self) -> bool {
        self.last(|o| o.top_level_named_reexports) == Some(TopLevelNamedReexportsMode::Follow)
    }

    // Go: etscore/options.go GetEffectFn, EffectFnIncludes
    #[must_use]
    pub fn effect_fn_includes(&self, variant: &str) -> bool {
        match self.names(NameList::EffectFn) {
            [] => variant == EFFECT_FN_SPAN,
            variants => variants.contains(&variant),
        }
    }
}

// Go: etscore/options_parser.go

pub(super) type Values = IndexMap<String, Value>;

/// What the options are read from. It tells which empty lists are nil in Go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    /// The config: only `keyPatterns` with no pattern (`parseKeyPatterns`).
    Config,
    /// The options of another config (`extends`): each list, as Go copies it
    /// with `append([]T(nil), ...)` (`cloneEffectOptions`). The port keeps nil
    /// apart where Go output or its build info compare tells them apart:
    /// - the 3 root allow lists: a root `[]` is not written then;
    /// - the override lists and each `skipLeadingPath`: build info writes nil as
    ///   `[]` and reads it back as an empty list, so Go checks every file again
    ///   (`SlicePtr`).
    ///
    /// For the other lists the port has no nil: it is not written, as the
    /// port's empty. Go writes a `[]` (or `{}`) that a config without `extends`
    /// sets, and the port does not (text only; `PORTING.md`, "Where the port
    /// differs").
    Extends,
    /// Build info: none. Go `json.Unmarshal` makes an empty list of `[]`.
    BuildInfo,
}

// Go (`@effect/tsgo@0.46.1` options_parser.go, the type switches at :20,
// :283, :413 and :429): each map read takes both
// `*collections.OrderedMap[string, any]` and `map[string]any`.
fn as_map(value: &Value) -> Option<&Values> {
    match value {
        Value::Map(m) | Value::GoMap(m) => Some(m),
        _ => None,
    }
}

fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn as_str(value: &Value) -> Option<&'static str> {
    match value {
        Value::String(s) => Some(interned(s)),
        _ => None,
    }
}

fn interned(text: &str) -> &'static str {
    Atom::new(text).as_str()
}

/// Go `val.(float64)` then `int(f)`.
fn as_int(value: &Value) -> Option<i64> {
    match value {
        #[allow(clippy::cast_possible_truncation)]
        Value::Number(f) => Some(*f as i64),
        Value::Int(i) => Some(*i),
        _ => None,
    }
}

/// Go `val.([]any)`. A Go `[]any(nil)` is a list with no elements.
fn as_list(value: &Value) -> Option<&[Value]> {
    match value {
        Value::List(l) => Some(l),
        Value::NilList => Some(&[]),
        _ => None,
    }
}

/// The texts of a list. With `skip` an item that is not a text is left out,
/// else there is no list.
fn texts(value: Option<&Value>, skip: bool) -> Option<Vec<&'static str>> {
    let mut texts = Vec::new();
    for item in as_list(value?)? {
        match as_str(item) {
            Some(text) => texts.push(text),
            None if skip => {}
            None => return None,
        }
    }
    Some(texts)
}

// Go: etscore/options.go normalizePackageName
fn normalize_package_name(name: &str) -> &'static str {
    interned(&strings::to_lower(name.trim()))
}

// Go: etscore/options_parser.go parseNormalizedStringArrayStrict
fn packages(value: Option<&Value>) -> Option<Vec<&'static str>> {
    let mut packages = texts(value, false)?;
    for package in &mut packages {
        *package = normalize_package_name(package);
    }
    packages.retain(|package| !package.is_empty());
    Some(packages)
}

// Go: etscore/options_parser.go parseNormalizedStringMapStrict
fn aliases(value: Option<&Value>) -> Option<Named<&'static str>> {
    let mut aliases = Named::default();
    for (package, alias) in as_map(value?)? {
        let alias = as_str(alias)?;
        let package = normalize_package_name(package);
        if !package.is_empty() {
            aliases.insert(package, alias);
        }
    }
    Some(aliases)
}

// Go: etscore/options_parser.go parseDiagnosticSeverityMap
fn severities(value: &Value) -> Named<Severity> {
    let mut severities = Named::default();
    for (rule, severity) in as_map(value).into_iter().flatten() {
        if let Some(severity) = as_str(severity) {
            severities.insert(interned(rule), Severity::parse(severity));
        }
    }
    severities
}

// Go: etscore/options_parser.go parseKeyPatterns
fn key_patterns(list: &[Value], origin: Origin) -> Option<Vec<KeyPattern>> {
    let mut patterns = Vec::new();
    for values in list.iter().filter_map(as_map) {
        let text = |name: &str| values.get(name).and_then(as_str);
        let mut pattern = KeyPattern::of(text("target").unwrap_or("service"));
        pattern.pattern = text("pattern").unwrap_or(pattern.pattern);
        if let Some(folders) = texts(values.get("skipLeadingPath"), true) {
            let is_nil = folders.is_empty() && origin == Origin::Extends;
            pattern.skip_leading_path = (!is_nil).then_some(folders);
        }
        patterns.push(pattern);
    }
    let is_nil = patterns.is_empty() && origin != Origin::BuildInfo;
    (!is_nil).then_some(patterns)
}

// Go: etscore/options_parser.go ParseFromPlugins
#[must_use]
pub fn parse_from_plugins(value: &Value) -> Option<EffectPluginOptions> {
    let mut plugins = as_list(value)?.iter().filter_map(as_map);
    let plugin = plugins.find(|p| p.get("name").and_then(as_str) == Some(EFFECT_PLUGIN_NAME))?;
    if plugin.get("diagnosticSeverity").is_some_and(Value::is_nil) {
        return None;
    }
    let defaults = SWITCHES.map(|(_, on)| on);
    let mut result = EffectPluginOptions::read(plugin, defaults, Origin::Config);
    result.base.diagnostic_severity.get_or_insert_default();
    Some(result)
}

impl EffectPluginOptions {
    /// The options that `values` sets. The others are zero, and the switches
    /// stay as they are in `switches`.
    pub(super) fn read(
        values: &Values,
        mut switches: [bool; SWITCHES.len()],
        origin: Origin,
    ) -> Self {
        for (on, (name, _)) in switches.iter_mut().zip(SWITCHES) {
            *on = values.get(name).and_then(as_bool).unwrap_or(*on);
        }
        let text = |name: &str| values.get(name).and_then(as_str).unwrap_or_default();
        let depth = values.get("layerGraphFollowDepth").and_then(as_int);
        EffectPluginOptions {
            switches,
            mermaid_provider: text("mermaidProvider"),
            layer_graph_follow_depth: depth.unwrap_or_default(),
            barrel_import_packages: packages(values.get("barrelImportPackages"))
                .unwrap_or_default(),
            import_aliases: aliases(values.get("importAliases")).unwrap_or_default(),
            base: OverrideOptions::read(values, true, origin),
            overrides: overrides(values.get("overrides"), origin),
        }
    }
}

// Go: etscore/options_parser.go parseOverrides
fn overrides(value: Option<&Value>, origin: Origin) -> Vec<Override> {
    let list = value.and_then(as_list).unwrap_or_default();
    let mut overrides = Vec::new();
    for values in list.iter().filter_map(as_map) {
        let globs = |name: &str| texts(values.get(name), true).unwrap_or_default();
        let mut result = Override {
            include: globs("include"),
            exclude: globs("exclude"),
            ..Override::default()
        };
        if let Some(options) = values.get("options").and_then(as_map) {
            result.options = OverrideOptions::read(options, false, origin);
        }
        overrides.push(result);
    }
    overrides
}

impl OverrideOptions {
    // Go: etscore/options_parser.go parseOverrideOptions
    /// The options that `values` sets. The root of the config has them too:
    /// there an empty or zero one is not set, and the last 2 lists skip an
    /// item that is not a text.
    fn read(values: &Values, is_root: bool, origin: Origin) -> Self {
        let get = |name: &str| values.get(name);
        let names = |i: usize| {
            let names = texts(get(NAME_LISTS[i]), is_root && i >= 2)?;
            let has_nil = origin == Origin::Extends || is_root && i == NameList::EffectFn as usize;
            let is_nil = names.is_empty() && has_nil;
            (!(is_root && is_nil)).then(|| (!is_nil).then_some(names))
        };
        let patterns = get("keyPatterns").and_then(as_list);
        let patterns = patterns.map(|list| key_patterns(list, origin));
        OverrideOptions {
            diagnostic_severity: get("diagnosticSeverity").map(severities),
            pipeable_min_arg_count: get("pipeableMinArgCount")
                .and_then(as_int)
                .filter(|count| !is_root || *count != 0),
            key_patterns: patterns
                .filter(|list| !is_root || list.iter().flatten().next().is_some()),
            extended_key_detection: get("extendedKeyDetection")
                .and_then(as_bool)
                .filter(|on| !is_root || *on),
            names: std::array::from_fn(names),
            namespace_import_packages: packages(get("namespaceImportPackages"))
                .filter(|packages| !is_root || !packages.is_empty()),
            top_level_named_reexports: get("topLevelNamedReexports")
                .and_then(as_str)
                .and_then(TopLevelNamedReexportsMode::parse),
        }
    }

    /// Adds the options that are set to `out`, with `nil` for a nil list.
    fn write(&self, out: &mut Values, is_root: bool, nil: &Value) {
        let mut severities = self.diagnostic_severity.as_ref().map(severities_value);
        let mut count = self.pipeable_min_arg_count.map(Value::Int);
        // The root has these two after other ones.
        if !is_root {
            put(out, "diagnosticSeverity", severities.take());
            put(out, "pipeableMinArgCount", count.take());
        }
        let patterns = self.key_patterns.as_ref();
        let patterns = patterns.map(|list| key_patterns_value(list.as_deref(), nil));
        put(out, "keyPatterns", patterns);
        let extended = self.extended_key_detection.map(Value::Bool);
        put(out, "extendedKeyDetection", extended);
        put(out, "pipeableMinArgCount", count);
        for (name, names) in NAME_LISTS.iter().zip(&self.names) {
            let names = names.as_ref();
            put(
                out,
                name,
                names.map(|names| list_value(names.as_deref(), nil)),
            );
        }
        put(out, "diagnosticSeverity", severities);
        // The root has these two before other ones.
        if !is_root {
            self.write_namespace_packages(out);
            self.write_named_reexports(out);
        }
    }

    fn write_namespace_packages(&self, out: &mut Values) {
        let packages = self.namespace_import_packages.as_deref();
        let packages = packages.map(|packages| list_value(Some(packages), &Value::Nil));
        put(out, "namespaceImportPackages", packages);
    }

    fn write_named_reexports(&self, out: &mut Values) {
        let mode = self.top_level_named_reexports;
        let mode = mode.map(|mode| text_value(mode.as_str()));
        put(out, "topLevelNamedReexports", mode);
    }
}

// Go: the JSON form of `EffectPluginOptions` (its `json:",omitzero"` tags),
// which patch 028 writes to `.tsbuildinfo` as `effect`.
impl EffectPluginOptions {
    /// The options as a JSON value. A nil list is written as `[]` (json v2),
    /// as one that is empty.
    #[must_use]
    pub fn to_value(&self) -> Value {
        Value::Map(self.values(&Value::List(Vec::new())))
    }

    /// The options by name, with `nil` for a nil list. Zero fields are left out,
    /// as Go `omitzero` does.
    pub(super) fn values(&self, nil: &Value) -> Values {
        let mut out = Values::new();
        let mut switches = SWITCHES.iter().zip(self.switches);
        let mut put_switches = |out: &mut Values, count: usize| {
            for ((name, _), on) in switches.by_ref().take(count) {
                put(out, name, on.then_some(Value::Bool(true)));
            }
        };
        let depth = self.layer_graph_follow_depth;
        put_switches(&mut out, 12);
        put_text(&mut out, "mermaidProvider", self.mermaid_provider);
        put_switches(&mut out, 1);
        if depth != 0 {
            put(&mut out, "layerGraphFollowDepth", Some(Value::Int(depth)));
        }
        put_switches(&mut out, 1);
        self.base.write_namespace_packages(&mut out);
        put_list(
            &mut out,
            "barrelImportPackages",
            &self.barrel_import_packages,
        );
        let mut aliases = Values::new();
        for (package, alias) in self.import_aliases.entries() {
            put(&mut aliases, package, Some(text_value(alias)));
        }
        put_map(&mut out, "importAliases", aliases);
        self.base.write_named_reexports(&mut out);
        self.base.write(&mut out, true, nil);
        let mut overrides = Vec::new();
        for o in &self.overrides {
            let mut out = Values::new();
            put_list(&mut out, "include", &o.include);
            put_list(&mut out, "exclude", &o.exclude);
            let mut options = Values::new();
            o.options.write(&mut options, false, nil);
            put_map(&mut out, "options", options);
            overrides.push(Value::Map(out));
        }
        if !overrides.is_empty() {
            put(&mut out, "overrides", Some(Value::List(overrides)));
        }
        out
    }

    /// The options from their JSON value (`to_value`). Missing fields are
    /// zero, as Go `json.Unmarshal` leaves them.
    #[must_use]
    pub fn from_value(value: &Value) -> Option<EffectPluginOptions> {
        let values = as_map(value)?;
        Some(Self::read(values, Default::default(), Origin::BuildInfo))
    }
}

/// Adds the option when it has a value.
pub(super) fn put(out: &mut Values, name: &str, value: Option<Value>) {
    if let Some(value) = value {
        out.insert(name.to_string(), value);
    }
}

// An empty text, list or map is not set.

fn put_text(out: &mut Values, name: &str, text: &str) {
    if !text.is_empty() {
        put(out, name, Some(text_value(text)));
    }
}

fn put_list(out: &mut Values, name: &str, texts: &[&'static str]) {
    if !texts.is_empty() {
        put(out, name, Some(list_value(Some(texts), &Value::Nil)));
    }
}

fn put_map(out: &mut Values, name: &str, map: Values) {
    if !map.is_empty() {
        put(out, name, Some(Value::Map(map)));
    }
}

fn text_value(text: &str) -> Value {
    Value::String(text.to_string())
}

fn list_value(texts: Option<&[&'static str]>, nil: &Value) -> Value {
    let Some(texts) = texts else {
        return nil.clone();
    };
    Value::List(texts.iter().map(|text| text_value(text)).collect())
}

fn severities_value(severities: &Named<Severity>) -> Value {
    let mut out = Values::new();
    for (rule, severity) in severities.entries() {
        put(&mut out, rule, Some(text_value(severity.as_str())));
    }
    Value::Map(out)
}

fn key_patterns_value(patterns: Option<&[KeyPattern]>, nil: &Value) -> Value {
    let Some(patterns) = patterns else {
        return nil.clone();
    };
    let mut list = Vec::new();
    for pattern in patterns {
        let mut out = Values::new();
        put(&mut out, "target", Some(text_value(pattern.target)));
        put(&mut out, "pattern", Some(text_value(pattern.pattern)));
        // No `omitzero`.
        let folders = list_value(pattern.skip_leading_path.as_deref(), nil);
        put(&mut out, "skipLeadingPath", Some(folders));
        list.push(Value::Map(out));
    }
    Value::List(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::tsoptions::command_line_option::CompilerOptionsValue;

    #[test]
    fn parse_severity_matches_go() {
        for (input, want) in [
            ("off", Severity::Off),
            ("WARN", Severity::Warning),
            ("warning", Severity::Warning),
            ("Error", Severity::Error),
            ("suggestion", Severity::Suggestion),
            ("message", Severity::Message),
            ("skip-file", Severity::SkipFile),
            ("unknown", Severity::Error),
            ("", Severity::Error),
        ] {
            assert_eq!(Severity::parse(input), want, "{input}");
        }
    }

    #[test]
    fn build_info_value_round_trips() {
        let plugin = CompilerOptionsValue::List(vec![CompilerOptionsValue::Map(
            [
                (
                    "name",
                    CompilerOptionsValue::String(EFFECT_PLUGIN_NAME.into()),
                ),
                (
                    "namespaceImportPackages",
                    CompilerOptionsValue::List(vec![CompilerOptionsValue::String("effect".into())]),
                ),
                (
                    "diagnosticSeverity",
                    CompilerOptionsValue::Map(
                        [(
                            "globalDate".to_string(),
                            CompilerOptionsValue::String("error".into()),
                        )]
                        .into_iter()
                        .collect(),
                    ),
                ),
                (
                    "overrides",
                    CompilerOptionsValue::List(vec![CompilerOptionsValue::Map(
                        [
                            (
                                "include".to_string(),
                                CompilerOptionsValue::List(vec![CompilerOptionsValue::String(
                                    "**/*.test.ts".into(),
                                )]),
                            ),
                            (
                                "options".to_string(),
                                CompilerOptionsValue::Map(
                                    [(
                                        "diagnosticSeverity".to_string(),
                                        CompilerOptionsValue::Map(
                                            [(
                                                "preferSchemaOverJson".to_string(),
                                                CompilerOptionsValue::String("off".into()),
                                            )]
                                            .into_iter()
                                            .collect(),
                                        ),
                                    )]
                                    .into_iter()
                                    .collect(),
                                ),
                            ),
                        ]
                        .into_iter()
                        .collect(),
                    )]),
                ),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        )]);
        let options = parse_from_plugins(&plugin).expect("plugin");
        assert!(options.is_on(Switch::IncludeSuggestionsInTsc));
        assert_eq!(
            EffectPluginOptions::from_value(&options.to_value()),
            Some(options)
        );
    }

    /// The allow lists of effect-tsgo 0.51.1: a strict parse at the root and in
    /// an override, `[]` kept apart from absent, and the build info order
    /// (`pipeableMinArgCount`, the 2 API lists, `allowedDuplicatedPackages`).
    #[test]
    fn allow_lists_parse_and_round_trip() {
        let strings = |items: &[&str]| {
            CompilerOptionsValue::List(
                items
                    .iter()
                    .map(|s| CompilerOptionsValue::String((*s).into()))
                    .collect(),
            )
        };
        let map = |pairs: Vec<(&str, CompilerOptionsValue)>| {
            CompilerOptionsValue::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        };
        let plugin = CompilerOptionsValue::List(vec![map(vec![
            (
                "name",
                CompilerOptionsValue::String(EFFECT_PLUGIN_NAME.into()),
            ),
            ("allowedUnstableApis", strings(&["effect/cli/Command#make"])),
            ("allowedExperimentalApis", strings(&[])),
            (
                "allowedDuplicatedPackages",
                CompilerOptionsValue::List(vec![
                    CompilerOptionsValue::String("x".into()),
                    CompilerOptionsValue::Int(1),
                ]),
            ),
            ("pipeableMinArgCount", CompilerOptionsValue::Int(3)),
            (
                "overrides",
                CompilerOptionsValue::List(vec![map(vec![
                    ("include", strings(&["src/a.ts"])),
                    (
                        "options",
                        map(vec![
                            ("allowedUnstableApis", strings(&[])),
                            (
                                "allowedExperimentalApis",
                                CompilerOptionsValue::List(vec![
                                    CompilerOptionsValue::String("q".into()),
                                    CompilerOptionsValue::Int(1),
                                ]),
                            ),
                        ]),
                    ),
                ])]),
            ),
        ])]);
        let options = parse_from_plugins(&plugin).expect("plugin");
        assert_eq!(
            options.base.names[NameList::AllowedUnstableApis as usize],
            Some(Some(vec!["effect/cli/Command#make"]))
        );
        assert_eq!(
            options.base.names[NameList::AllowedExperimentalApis as usize],
            Some(Some(Vec::new()))
        );
        // The root `allowedDuplicatedPackages` parse skips a non-string item.
        assert_eq!(
            options.base.names[NameList::AllowedDuplicatedPackages as usize],
            Some(Some(vec!["x"]))
        );
        let o = &options.overrides[0].options;
        assert_eq!(
            o.names[NameList::AllowedUnstableApis as usize],
            Some(Some(Vec::new()))
        );
        // A strict parse drops the whole list for a non-string item.
        assert_eq!(o.names[NameList::AllowedExperimentalApis as usize], None);

        let value = options.to_value();
        let CompilerOptionsValue::Map(m) = &value else {
            panic!("map")
        };
        let keys: Vec<&str> = m.keys().map(String::as_str).collect();
        let at = |k: &str| keys.iter().position(|key| *key == k).expect(k);
        assert!(at("pipeableMinArgCount") < at("allowedUnstableApis"));
        assert!(at("allowedUnstableApis") < at("allowedExperimentalApis"));
        assert!(at("allowedExperimentalApis") < at("allowedDuplicatedPackages"));
        assert!(at("allowedDuplicatedPackages") < at("diagnosticSeverity"));
        assert_eq!(EffectPluginOptions::from_value(&value), Some(options));
    }

    /// A pointer to a nil list (an override `[]` cloned
    /// through `extends`, or an override `keyPatterns` with no pattern) is
    /// written as `[]` and read back as a pointer to an empty list, so it is
    /// not equal after the build info round trip (Go `reflect.DeepEqual`, patch
    /// 028), and Go checks every file again. A nil `skipLeadingPath` is the same.
    #[test]
    fn nil_lists_differ_after_the_build_info_round_trip() {
        let round_trip = |options: &EffectPluginOptions| {
            EffectPluginOptions::from_value(&options.to_value()).expect("options")
        };
        let mut empty = EffectPluginOptions {
            base: OverrideOptions {
                key_patterns: Some(Some(vec![KeyPattern {
                    target: "service",
                    pattern: "default",
                    skip_leading_path: Some(Vec::new()),
                }])),
                ..Default::default()
            },
            overrides: vec![Override::default()],
            ..Default::default()
        };
        let o = &mut empty.overrides[0].options;
        o.key_patterns = Some(Some(Vec::new()));
        o.names.fill(Some(Some(Vec::new())));
        assert_eq!(round_trip(&empty), empty);

        let nil_cases: [fn(&mut EffectPluginOptions); 6] = [
            |c| {
                let patterns = c.base.key_patterns.as_mut().and_then(Option::as_mut);
                patterns.expect("patterns")[0].skip_leading_path = None;
            },
            |c| c.overrides[0].options.key_patterns = Some(None),
            |c| c.overrides[0].options.names[NameList::AllowedUnstableApis as usize] = Some(None),
            |c| {
                c.overrides[0].options.names[NameList::AllowedExperimentalApis as usize] =
                    Some(None)
            },
            |c| {
                c.overrides[0].options.names[NameList::AllowedDuplicatedPackages as usize] =
                    Some(None)
            },
            |c| c.overrides[0].options.names[NameList::EffectFn as usize] = Some(None),
        ];
        for (i, set_nil) in nil_cases.into_iter().enumerate() {
            let mut nil = empty.clone();
            set_nil(&mut nil);
            assert_eq!(nil.to_value(), empty.to_value(), "case {i}: the same text");
            assert_ne!(round_trip(&nil), nil, "case {i}");
            assert_eq!(round_trip(&nil), empty, "case {i}");
        }

        // The config parse: an override `keyPatterns: []` is a pointer to nil
        // (Go `parseKeyPatterns`), a strict list `[]` a pointer to an empty one.
        let plugin = CompilerOptionsValue::List(vec![CompilerOptionsValue::Map(
            [
                (
                    "name".to_string(),
                    CompilerOptionsValue::String(EFFECT_PLUGIN_NAME.into()),
                ),
                (
                    "overrides".to_string(),
                    CompilerOptionsValue::List(vec![CompilerOptionsValue::Map(
                        [(
                            "options".to_string(),
                            CompilerOptionsValue::Map(
                                [
                                    (
                                        "keyPatterns".to_string(),
                                        CompilerOptionsValue::List(Vec::new()),
                                    ),
                                    (
                                        "effectFn".to_string(),
                                        CompilerOptionsValue::List(Vec::new()),
                                    ),
                                ]
                                .into_iter()
                                .collect(),
                            ),
                        )]
                        .into_iter()
                        .collect(),
                    )]),
                ),
            ]
            .into_iter()
            .collect(),
        )]);
        let parsed = parse_from_plugins(&plugin).expect("plugin");
        assert_eq!(parsed.overrides[0].options.key_patterns, Some(None));
        assert_eq!(
            parsed.overrides[0].options.names[NameList::EffectFn as usize],
            Some(Some(Vec::new()))
        );
    }
}
