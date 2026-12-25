//! Port of Effect-TS/tsgo `internal/rulerunner`: runs the enabled rules on
//! one source file and applies the configured severities and directives.

use crate::effect::diag;
use crate::effect::directives::{
    DirectiveSet, build_directive_set, collect_effect_directives, to_category,
};
use crate::effect::etscore::{
    EffectPluginOptions, Origin, OverrideOptions, ResolvedEffectPluginOptions, SWITCHES, Severity,
    Switch, Values, diagnostics_enabled, is_command_line_mode,
};
use crate::effect::pluginoptions::resolve_effect_plugin_options_for_source_file;
use crate::effect::rule::{Rule, RuleContext, RuleDiagnostic, UNUSED_DIRECTIVE_NAME};
use crate::effect::rules::{self, api_stability_leak::API_STABILITY_LEAK};
use crate::effect::typeparser::TypeParser;
use crate::gostd::Context;
use crate::prelude::*;

// Go: rulerunner.MinVisibleSeverity
/// The least visible severity that can surface: in tsc mode without
/// `includeSuggestionsInTsc`, warnings; elsewhere (editor, tests), messages.
#[must_use]
pub fn min_visible_severity(effect_config: Option<&EffectPluginOptions>) -> Severity {
    let include_suggestions =
        effect_config.is_none_or(|config| config.is_on(Switch::IncludeSuggestionsInTsc));
    if is_command_line_mode() && !include_suggestions {
        return Severity::Warning;
    }
    Severity::Message
}

// PORT: not in Effect-TS/tsgo, whose checkers run the rules in every mode,
// so its API answers carry Effect diagnostics. A standalone API process
// (`tsgo --api`) answers here as plain tsgo: no Effect rules and no Effect
// diagnostics (state note effectapi1-2026-10-07). An API session inside a
// language server shares the server's checkers, so it keeps the rules.
static API_RULES_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Marks this process as a standalone API process, where the Effect rules
/// and the plugin option check are off unless `TSGO_EFFECT_API=1` (read
/// once). `api::new_standalone_session` calls it.
pub fn set_api_process() {
    static EFFECT_API: goport_cell::once::LazyLock<bool> = goport_cell::once::LazyLock::new(|| {
        std::env::var_os("TSGO_EFFECT_API").is_some_and(|v| v == "1")
    });
    API_RULES_OFF.store(!*EFFECT_API, std::sync::atomic::Ordering::Relaxed);
}

/// Test hook: undoes `set_api_process`, so this process runs the rules as
/// tsc does.
#[doc(hidden)]
pub fn clear_api_process() {
    API_RULES_OFF.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// The Effect plugin options of `options` when this process runs the rules:
/// none in a standalone API process without `TSGO_EFFECT_API=1`
/// (`set_api_process`). The checker, the plugin option check and build info
/// (its version suffix and `effect` options, written and checked) all read
/// this. A standalone API build then writes and expects plain build info,
/// so a later tsc build checks the project again and reports the Effect
/// diagnostics.
#[must_use]
pub fn enabled_options(options: &CompilerOptions) -> Option<&EffectPluginOptions> {
    options
        .effect
        .as_deref()
        .filter(|_| !API_RULES_OFF.load(std::sync::atomic::Ordering::Relaxed))
}

static IS_LINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Marks this process as one that answers a lint request (`run_for_lint`).
pub fn set_lint_process() {
    IS_LINT.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[must_use]
pub fn is_lint_process() -> bool {
    IS_LINT.load(std::sync::atomic::Ordering::Relaxed)
}

/// True when the check of a file ends with the rules that the config turns on. The
/// plugin of T3 Code has `"diagnostics": false`: then a check does nothing more than
/// without a plugin.
#[must_use]
pub fn has_rules_after_check(options: &CompilerOptions) -> bool {
    diagnostics_enabled(enabled_options(options))
}

/// True when a rule can ask for the relation errors of a file
/// (`Checker::get_relation_errors`). A lint request has rules also for a program
/// without a plugin.
#[must_use]
pub fn reads_relation_errors(options: &CompilerOptions) -> bool {
    has_rules_after_check(options) || is_lint_process()
}

/// True when the config turns on `apiStabilityLeak`. What it says depends on
/// what the checker knows from other files, so on the split of the files, also
/// in Go. Then fast mode has the split of Go (`fast_mode::check_as_go`).
#[must_use]
pub fn depends_on_split(options: &CompilerOptions) -> bool {
    let Some(config) = enabled_options(options).filter(|config| diagnostics_enabled(Some(config)))
    else {
        return false;
    };
    let is_on = |options: &OverrideOptions| {
        let severities = options.diagnostic_severity.as_ref();
        severities
            .and_then(|severities| severities.get(API_STABILITY_LEAK.name))
            .is_some_and(|severity| !severity.is_off())
    };
    config.is_on(Switch::SkipDisabledOptimization)
        || is_on(&config.base)
        || config.overrides.iter().any(|o| is_on(&o.options))
}

// Go: rulerunner.Run
/// The Effect diagnostics of `sf`.
// PORT: a lint request names the rules that it wants (`run_for_lint`). All other
// callers want what the config turns on.
pub fn run(
    ctx: &Context,
    c: &mut Checker,
    sf: Node,
    config: &EffectPluginOptions,
    min_severity: Severity,
) -> Vec<Diagnostic> {
    if !has_rules(sf) || !diagnostics_enabled(Some(config)) {
        return Vec::new();
    }
    let options = options_for_file(config, c.program, sf);
    let mut directives = build_directive_set(collect_effect_directives(&source_file_text(sf)));
    if directives.is_skip_file("*") {
        return Vec::new();
    }

    let run_all = config.is_on(Switch::SkipDisabledOptimization);
    let severity = |rule: &Rule| {
        let severity = options.severity_of(rule.name);
        severity.unwrap_or(rule.default_severity)
    };
    let is_wanted = |rule: &&Rule| {
        // A rule below the minimum visible severity can only surface if a
        // directive raises it, and it must still run when any directive
        // references it so the directive is marked used.
        let severity = severity(rule);
        run_all
            || !(severity.is_off() && !directives.has_enabling_directive(rule.name)
                || !severity.at_least_as_visible_as(min_severity)
                    && !directives.has_any_directive_for_rule(rule.name))
    };
    let rules = rules::ALL.iter().copied().filter(is_wanted);
    let mut found = collect_diagnostics(ctx, c, sf, &options, &directives, rules);
    transform_diagnostics(&mut found, sf, &mut directives, severity, min_severity);
    let mut result = found.into_iter().map(|found| found.diagnostic).collect();
    add_unused_directives(sf, &directives, &options, &mut result);
    result
}

// PORT: not in Go here. It is `RunRule` of `internal/etsoxlintrunner`, for all
// rules of a file at once.
/// What `rules` find in `sf`, in the order of `rules`, for a lint request. Each
/// rule is an error: the request has its severity. So of the config only the
/// other options count, and of the directives in the file `off` and `skip-file`.
/// Without a plugin in the config the options are the ones of an entry with only
/// a name.
pub fn run_for_lint(
    ctx: &Context,
    c: &mut Checker,
    sf: Node,
    rules: &[&'static Rule],
) -> Vec<RuleDiagnostic> {
    if rules.is_empty() || !has_rules(sf) {
        return Vec::new();
    }
    crate::effect::forget_file(c);
    let mut directives = build_directive_set(collect_effect_directives(&source_file_text(sf)));
    if directives.is_skip_file("*") {
        return Vec::new();
    }
    let default;
    let config = match c.compiler_options.effect.as_deref() {
        Some(config) => config,
        None => {
            default = default_options();
            &default
        }
    };
    let options = options_for_file(config, c.program, sf);
    let rules = rules.iter().copied();
    let mut found = collect_diagnostics(ctx, c, sf, &options, &directives, rules);
    let error = |_: &Rule| Severity::Error;
    transform_diagnostics(&mut found, sf, &mut directives, error, Severity::Message);
    found
}

/// The options of a plugin entry with only a name.
fn default_options() -> EffectPluginOptions {
    let switches = SWITCHES.map(|(_, on)| on);
    EffectPluginOptions::read(&Values::default(), switches, Origin::Config)
}

/// False for a file that no rule looks at.
fn has_rules(sf: Node) -> bool {
    !with_source_file_info(sf, |info| info.is_declaration_file)
        && !is_source_file_from_external_library(sf)
}

fn options_for_file<'a>(
    config: &'a EffectPluginOptions,
    program: &GoProgram,
    sf: Node,
) -> ResolvedEffectPluginOptions<'a> {
    resolve_effect_plugin_options_for_source_file(
        config,
        source_file_file_name(sf),
        program.options.config_file_path.as_str(),
        use_case_sensitive_file_names(),
    )
}

/// What `rules` report, without the ones that a directive turns off for the file.
fn collect_diagnostics(
    ctx: &Context,
    c: &mut Checker,
    sf: Node,
    options: &ResolvedEffectPluginOptions<'_>,
    directives: &DirectiveSet,
    rules: impl Iterator<Item = &'static Rule>,
) -> Vec<RuleDiagnostic> {
    let program = c.program;
    let mut tp = TypeParser::new(program, c);
    let mut results = Vec::new();
    for rule in rules {
        if directives.is_skip_file(rule.name) {
            continue;
        }
        let mut ctx = RuleContext {
            context: ctx,
            program,
            tp: &mut tp,
            source_file: sf,
            options,
            rule,
            found: &mut results,
        };
        ctx.run();
    }
    results
}

/// Gives each finding its severity, which a directive can change, and drops the
/// ones that are not visible.
fn transform_diagnostics(
    found: &mut Vec<RuleDiagnostic>,
    sf: Node,
    directives: &mut DirectiveSet,
    severity: impl Fn(&Rule) -> Severity,
    min_severity: Severity,
) {
    let line_map = get_ecma_line_starts(sf);
    found.retain_mut(|RuleDiagnostic { rule, diagnostic }| {
        let line = compute_line_of_position(&line_map, diagnostic.pos);
        let severity = severity(rule);
        let severity = directives.get_effective_severity_and_mark_used(rule.name, line, severity);
        if severity.is_off() || !severity.at_least_as_visible_as(min_severity) {
            return false;
        }
        // Go makes a copy with the new category (createTransformedDiagnostic).
        diagnostic.category = to_category(severity);
        true
    });
}

fn add_unused_directives(
    sf: Node,
    directives: &DirectiveSet,
    options: &ResolvedEffectPluginOptions<'_>,
    result: &mut Vec<Diagnostic>,
) {
    let severity = options.severity_of(UNUSED_DIRECTIVE_NAME);
    let severity = severity.unwrap_or(Severity::Warning);
    if severity.is_off() {
        return;
    }
    let message = diag::X_effect_diagnostics_directive_has_no_effect;
    for d in directives.get_unused_next_line_directives() {
        result.push(new_diagnostic_from_serialized(
            sf,
            TextRange::new(d.pos, d.end),
            i32::try_from(message.code()).unwrap_or(i32::MAX),
            to_category(severity),
            message.key(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
            false,
            false,
        ));
    }
}
