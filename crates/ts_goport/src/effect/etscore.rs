//! Port of Effect-TS/tsgo `etscore` at `@effect/tsgo@0.51.1`: the
//! `@effect/language-service` plugin options, severities and the command
//! line mode flag.
//!
//! PORT: the texts of the config are interned (`Atom`), so the options hold
//! `&'static str`.

use crate::frontend::tsoptions::command_line_option::CompilerOptionsValue as Value;
use crate::gostd::strings;
use goport_cell::atom::Atom;
use indexmap::IndexMap;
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TopLevelNamedReexportsMode {
    /// Go `""`, the zero value.
    #[default]
    Unset,
    Ignore,
    Follow,
}

impl TopLevelNamedReexportsMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unset => "",
            Self::Ignore => "ignore",
            Self::Follow => "follow",
        }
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EffectPluginOptions {
    pub switches: [bool; SWITCHES.len()],
    pub mermaid_provider: &'static str,
    pub layer_graph_follow_depth: i64,
    pub namespace_import_packages: Vec<&'static str>,
    pub barrel_import_packages: Vec<&'static str>,
    pub import_aliases: Named<&'static str>,
    pub top_level_named_reexports: TopLevelNamedReexportsMode,
    /// The options that an override can change.
    pub base: OverrideOptions,
    pub overrides: Vec<Override>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Override {
    pub include: Vec<&'static str>,
    pub exclude: Vec<&'static str>,
    pub options: OverrideOptions,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverrideOptions {
    pub diagnostic_severity: Option<Named<Severity>>,
    pub pipeable_min_arg_count: Option<i64>,
    pub key_patterns: SlicePtr<KeyPattern>,
    pub extended_key_detection: Option<bool>,
    pub allowed_unstable_apis: SlicePtr<&'static str>,
    pub allowed_experimental_apis: SlicePtr<&'static str>,
    pub allowed_duplicated_packages: SlicePtr<&'static str>,
    pub effect_fn: SlicePtr<&'static str>,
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
    pub fn allowed_unstable_apis(&self) -> &'a [&'static str] {
        names_of(self.last(|o| o.allowed_unstable_apis.as_ref()))
    }

    #[must_use]
    pub fn allowed_experimental_apis(&self) -> &'a [&'static str] {
        names_of(self.last(|o| o.allowed_experimental_apis.as_ref()))
    }

    #[must_use]
    pub fn allowed_duplicated_packages(&self) -> &'a [&'static str] {
        names_of(self.last(|o| o.allowed_duplicated_packages.as_ref()))
    }

    // Go: etscore/options.go GetEffectFn, EffectFnIncludes
    #[must_use]
    pub fn effect_fn_includes(&self, variant: &str) -> bool {
        match names_of(self.last(|o| o.effect_fn.as_ref())) {
            [] => variant == EFFECT_FN_SPAN,
            variants => variants.contains(&variant),
        }
    }
}

fn names_of<'a>(list: Option<&'a Option<Vec<&'static str>>>) -> &'a [&'static str] {
    list.and_then(Option::as_deref).unwrap_or_default()
}

// Go: etscore/options_parser.go

type Values = IndexMap<String, Value>;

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
fn packages(value: Option<&Value>) -> Vec<&'static str> {
    let mut packages = texts(value, false).unwrap_or_default();
    for package in &mut packages {
        *package = normalize_package_name(package);
    }
    packages.retain(|package| !package.is_empty());
    packages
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

// Go: etscore/options_parser.go parseKeyPatterns, which gives nil when no
// item is a pattern.
fn key_patterns(list: &[Value]) -> Option<Vec<KeyPattern>> {
    let patterns = list.iter().filter_map(as_map).map(|values| {
        let text = |name: &str| values.get(name).and_then(as_str);
        let mut pattern = KeyPattern::of(text("target").unwrap_or("service"));
        pattern.pattern = text("pattern").unwrap_or(pattern.pattern);
        if let Some(folders) = texts(values.get("skipLeadingPath"), true) {
            pattern.skip_leading_path = Some(folders);
        }
        pattern
    });
    Some(patterns.collect()).filter(|patterns: &Vec<_>| !patterns.is_empty())
}

// Go: etscore/options_parser.go ParseFromPlugins
#[must_use]
pub fn parse_from_plugins(value: &Value) -> Option<EffectPluginOptions> {
    let mut plugins = as_list(value)?.iter().filter_map(as_map);
    let plugin = plugins.find(|p| p.get("name").and_then(as_str) == Some(EFFECT_PLUGIN_NAME))?;
    if plugin.get("diagnosticSeverity").is_some_and(Value::is_nil) {
        return None;
    }
    let mut result = EffectPluginOptions::read(plugin, SWITCHES.map(|(_, on)| on));
    result.base.diagnostic_severity.get_or_insert_default();
    Some(result)
}

impl EffectPluginOptions {
    /// The options that `values` sets. The others are zero, and the switches
    /// stay as they are in `switches`.
    fn read(values: &Values, mut switches: [bool; SWITCHES.len()]) -> Self {
        for (on, (name, _)) in switches.iter_mut().zip(SWITCHES) {
            *on = values.get(name).and_then(as_bool).unwrap_or(*on);
        }
        let text = |name: &str| values.get(name).and_then(as_str).unwrap_or_default();
        let depth = values.get("layerGraphFollowDepth").and_then(as_int);
        let mode = strings::to_lower(text("topLevelNamedReexports"));
        let mut modes = [
            TopLevelNamedReexportsMode::Ignore,
            TopLevelNamedReexportsMode::Follow,
        ]
        .into_iter();
        EffectPluginOptions {
            switches,
            mermaid_provider: text("mermaidProvider"),
            layer_graph_follow_depth: depth.unwrap_or_default(),
            namespace_import_packages: packages(values.get("namespaceImportPackages")),
            barrel_import_packages: packages(values.get("barrelImportPackages")),
            import_aliases: aliases(values.get("importAliases")).unwrap_or_default(),
            top_level_named_reexports: modes.find(|m| m.as_str() == mode).unwrap_or_default(),
            base: OverrideOptions::read(values, true),
            overrides: overrides(values.get("overrides")),
        }
    }
}

// Go: etscore/options_parser.go parseOverrides
fn overrides(value: Option<&Value>) -> Vec<Override> {
    let overrides = value.and_then(as_list).unwrap_or_default().iter();
    let overrides = overrides.filter_map(as_map).map(|values| {
        let options = values.get("options").and_then(as_map);
        Override {
            include: texts(values.get("include"), true).unwrap_or_default(),
            exclude: texts(values.get("exclude"), true).unwrap_or_default(),
            options: options
                .map(|o| OverrideOptions::read(o, false))
                .unwrap_or_default(),
        }
    });
    overrides.collect()
}

impl OverrideOptions {
    // Go: etscore/options_parser.go parseOverrideOptions
    /// The options that `values` sets. The root of the config has them too:
    /// there an empty or zero one is not set, and 2 lists skip an item that
    /// is not a text.
    fn read(values: &Values, is_root: bool) -> Self {
        let get = |name: &str| values.get(name);
        let mut options = OverrideOptions {
            diagnostic_severity: get("diagnosticSeverity").map(severities),
            pipeable_min_arg_count: get("pipeableMinArgCount").and_then(as_int),
            key_patterns: get("keyPatterns").and_then(as_list).map(key_patterns),
            extended_key_detection: get("extendedKeyDetection").and_then(as_bool),
            allowed_unstable_apis: texts(get("allowedUnstableApis"), false).map(Some),
            allowed_experimental_apis: texts(get("allowedExperimentalApis"), false).map(Some),
            allowed_duplicated_packages: texts(get("allowedDuplicatedPackages"), is_root).map(Some),
            effect_fn: texts(get("effectFn"), is_root).map(Some),
        };
        if is_root {
            if options.pipeable_min_arg_count == Some(0) {
                options.pipeable_min_arg_count = None;
            }
            if options.extended_key_detection == Some(false) {
                options.extended_key_detection = None;
            }
            if options.key_patterns == Some(None) {
                options.key_patterns = None;
            }
            if names_of(options.effect_fn.as_ref()).is_empty() {
                options.effect_fn = None;
            }
        }
        options
    }

    /// The options that are set, by name, in the order of the build info.
    fn values(&self) -> [(&'static str, Option<Value>); 8] {
        // A nil slice is written as `[]` (json v2), as a non-nil one.
        let list =
            |list: &SlicePtr<&'static str>| list.as_ref().map(|l| list_value(names_of(Some(l))));
        [
            (
                "diagnosticSeverity",
                self.diagnostic_severity.as_ref().map(severities_value),
            ),
            (
                "pipeableMinArgCount",
                self.pipeable_min_arg_count.map(Value::Int),
            ),
            (
                "keyPatterns",
                self.key_patterns
                    .as_ref()
                    .map(|p| key_patterns_value(p.iter().flatten())),
            ),
            (
                "extendedKeyDetection",
                self.extended_key_detection.map(Value::Bool),
            ),
            ("allowedUnstableApis", list(&self.allowed_unstable_apis)),
            (
                "allowedExperimentalApis",
                list(&self.allowed_experimental_apis),
            ),
            (
                "allowedDuplicatedPackages",
                list(&self.allowed_duplicated_packages),
            ),
            ("effectFn", list(&self.effect_fn)),
        ]
    }
}

// Go: the JSON form of `EffectPluginOptions` (its `json:",omitzero"` tags),
// which patch 028 writes to `.tsbuildinfo` as `effect`.
impl EffectPluginOptions {
    /// The options as a JSON value. Zero fields are left out, as Go
    /// `omitzero` does.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut out = Values::new();
        let mut switches = SWITCHES.iter().zip(self.switches);
        let mut put_switches = |out: &mut Values, count: usize| {
            for ((name, _), on) in switches.by_ref().take(count) {
                put(out, name, on.then_some(Value::Bool(true)));
            }
        };
        let list = |names: &[&'static str]| (!names.is_empty()).then(|| list_value(names));
        let depth = self.layer_graph_follow_depth;
        put_switches(&mut out, 12);
        put(
            &mut out,
            "mermaidProvider",
            text_value(self.mermaid_provider),
        );
        put_switches(&mut out, 1);
        put(
            &mut out,
            "layerGraphFollowDepth",
            (depth != 0).then_some(Value::Int(depth)),
        );
        put_switches(&mut out, 1);
        put(
            &mut out,
            "namespaceImportPackages",
            list(&self.namespace_import_packages),
        );
        put(
            &mut out,
            "barrelImportPackages",
            list(&self.barrel_import_packages),
        );
        let mut aliases = Values::new();
        for (package, alias) in self.import_aliases.entries() {
            put(
                &mut aliases,
                package,
                Some(Value::String(alias.to_string())),
            );
        }
        put(
            &mut out,
            "importAliases",
            (!aliases.is_empty()).then_some(Value::Map(aliases)),
        );
        put(
            &mut out,
            "topLevelNamedReexports",
            text_value(self.top_level_named_reexports.as_str()),
        );
        let mut base = self.base.values();
        // The order of the root is not the one of an override.
        for i in [2, 3, 1, 4, 5, 6, 7, 0] {
            put(&mut out, base[i].0, base[i].1.take());
        }
        let overrides: Vec<Value> = self
            .overrides
            .iter()
            .map(|o| {
                let mut out = Values::new();
                put(&mut out, "include", list(&o.include));
                put(&mut out, "exclude", list(&o.exclude));
                let mut options = Values::new();
                for (name, value) in o.options.values() {
                    put(&mut options, name, value);
                }
                put(
                    &mut out,
                    "options",
                    (!options.is_empty()).then_some(Value::Map(options)),
                );
                Value::Map(out)
            })
            .collect();
        put(
            &mut out,
            "overrides",
            (!overrides.is_empty()).then_some(Value::List(overrides)),
        );
        Value::Map(out)
    }

    /// The options from their JSON value (`to_value`). Missing fields are
    /// zero, as Go `json.Unmarshal` leaves them.
    #[must_use]
    pub fn from_value(value: &Value) -> Option<EffectPluginOptions> {
        let mut result = EffectPluginOptions::read(as_map(value)?, Default::default());
        // Go `json.Unmarshal` reads an override `"keyPatterns": []` as a
        // pointer to an empty, non-nil slice (`parseKeyPatterns` of a config
        // gives nil).
        for o in &mut result.overrides {
            if let Some(patterns) = &mut o.options.key_patterns {
                patterns.get_or_insert_default();
            }
        }
        Some(result)
    }
}

/// Adds the option when it has a value.
fn put(out: &mut Values, name: &str, value: Option<Value>) {
    if let Some(value) = value {
        out.insert(name.to_string(), value);
    }
}

/// An empty text is not set.
fn text_value(text: &str) -> Option<Value> {
    (!text.is_empty()).then(|| Value::String(text.to_string()))
}

fn list_value(texts: &[&'static str]) -> Value {
    Value::List(
        texts
            .iter()
            .map(|text| Value::String((*text).to_string()))
            .collect(),
    )
}

fn severities_value(severities: &Named<Severity>) -> Value {
    let mut out = Values::new();
    for (rule, severity) in severities.entries() {
        put(&mut out, rule, text_value(severity.as_str()));
    }
    Value::Map(out)
}

fn key_patterns_value<'a>(patterns: impl Iterator<Item = &'a KeyPattern>) -> Value {
    let patterns = patterns.map(|pattern| {
        let mut out = Values::new();
        put(
            &mut out,
            "target",
            Some(Value::String(pattern.target.to_string())),
        );
        put(
            &mut out,
            "pattern",
            Some(Value::String(pattern.pattern.to_string())),
        );
        // No `omitzero`: a nil list is written as `[]` (json v2).
        let folders = pattern.skip_leading_path.as_deref().unwrap_or_default();
        put(&mut out, "skipLeadingPath", Some(list_value(folders)));
        Value::Map(out)
    });
    Value::List(patterns.collect())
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
            options.base.allowed_unstable_apis,
            Some(Some(vec!["effect/cli/Command#make"]))
        );
        assert_eq!(
            options.base.allowed_experimental_apis,
            Some(Some(Vec::new()))
        );
        // The root `allowedDuplicatedPackages` parse skips a non-string item.
        assert_eq!(
            options.base.allowed_duplicated_packages,
            Some(Some(vec!["x"]))
        );
        let o = &options.overrides[0].options;
        assert_eq!(o.allowed_unstable_apis, Some(Some(Vec::new())));
        // A strict parse drops the whole list for a non-string item.
        assert_eq!(o.allowed_experimental_apis, None);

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
        o.allowed_unstable_apis = Some(Some(Vec::new()));
        o.allowed_experimental_apis = Some(Some(Vec::new()));
        o.allowed_duplicated_packages = Some(Some(Vec::new()));
        o.effect_fn = Some(Some(Vec::new()));
        assert_eq!(round_trip(&empty), empty);

        let nil_cases: [fn(&mut EffectPluginOptions); 6] = [
            |c| {
                let patterns = c.base.key_patterns.as_mut().and_then(Option::as_mut);
                patterns.expect("patterns")[0].skip_leading_path = None;
            },
            |c| c.overrides[0].options.key_patterns = Some(None),
            |c| c.overrides[0].options.allowed_unstable_apis = Some(None),
            |c| c.overrides[0].options.allowed_experimental_apis = Some(None),
            |c| c.overrides[0].options.allowed_duplicated_packages = Some(None),
            |c| c.overrides[0].options.effect_fn = Some(None),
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
            parsed.overrides[0].options.effect_fn,
            Some(Some(Vec::new()))
        );
    }
}
