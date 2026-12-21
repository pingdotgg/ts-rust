//! Port of Effect-TS/tsgo `internal/rulerunner`: runs the enabled rules on
//! one source file and applies the configured severities and directives.

use crate::effect::diag;
use crate::effect::directives::{
    DirectiveSet, build_directive_set, collect_effect_directives, to_category,
};
use crate::effect::etscore::{
    EffectPluginOptions, OverrideOptions, ResolvedEffectPluginOptions, Severity, Switch,
    diagnostics_enabled, is_command_line_mode,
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
// PORT: no caller asks for some of the rules, so all of them run.
pub fn run(
    ctx: &Context,
    program: &'static GoProgram,
    c: &mut Checker,
    sf: Node,
    config: &EffectPluginOptions,
    min_severity: Severity,
) -> Vec<Diagnostic> {
    if with_source_file_info(sf, |info| info.is_declaration_file)
        || is_source_file_from_external_library(sf)
        || !diagnostics_enabled(Some(config))
    {
        return Vec::new();
    }
    let options = resolve_effect_plugin_options_for_source_file(
        config,
        source_file_file_name(sf),
        program.options.config_file_path.as_str(),
        use_case_sensitive_file_names(),
    );
    let mut directives = build_directive_set(collect_effect_directives(&source_file_text(sf)));
    if directives.is_skip_file("*") {
        return Vec::new();
    }

    let mut tp = TypeParser::new(program, c);
    let run_all = config.is_on(Switch::SkipDisabledOptimization);
    let found = collect_diagnostics(
        ctx,
        program,
        &mut tp,
        sf,
        &options,
        &directives,
        run_all,
        min_severity,
    );
    let mut result = transform_diagnostics(found, sf, &mut directives, &options, min_severity);
    add_unused_directives(sf, &directives, &options, &mut result);
    result
}

#[allow(clippy::too_many_arguments)]
fn collect_diagnostics(
    ctx: &Context,
    program: &'static GoProgram,
    tp: &mut TypeParser<'_>,
    sf: Node,
    options: &ResolvedEffectPluginOptions<'_>,
    directives: &DirectiveSet,
    run_all: bool,
    min_severity: Severity,
) -> Vec<RuleDiagnostic> {
    let mut results = Vec::new();
    for &r in rules::ALL {
        let severity = options.severity_of(r.name).unwrap_or(r.default_severity);
        if !run_all && severity.is_off() && !directives.has_enabling_directive(r.name) {
            continue;
        }
        // A rule below the minimum visible severity can only surface if a
        // directive raises it, and it must still run when any directive
        // references it so the directive is marked used.
        if !run_all
            && !severity.at_least_as_visible_as(min_severity)
            && !directives.has_any_directive_for_rule(r.name)
        {
            continue;
        }
        if directives.is_skip_file(r.name) {
            continue;
        }
        let mut ctx = RuleContext {
            context: ctx,
            program,
            tp: &mut *tp,
            source_file: sf,
            options,
            rule: r,
            found: &mut results,
        };
        ctx.run();
    }
    results
}

fn transform_diagnostics(
    found: Vec<RuleDiagnostic>,
    sf: Node,
    directives: &mut DirectiveSet,
    options: &ResolvedEffectPluginOptions<'_>,
    min_severity: Severity,
) -> Vec<Diagnostic> {
    let line_map = get_ecma_line_starts(sf);
    let mut results = Vec::new();
    for RuleDiagnostic {
        rule,
        mut diagnostic,
    } in found
    {
        let line = compute_line_of_position(&line_map, diagnostic.pos);
        let severity = options
            .severity_of(rule.name)
            .unwrap_or(rule.default_severity);
        let severity = directives.get_effective_severity_and_mark_used(rule.name, line, severity);
        if severity.is_off() || !severity.at_least_as_visible_as(min_severity) {
            continue;
        }
        // Go makes a copy with the new category (createTransformedDiagnostic).
        diagnostic.category = to_category(severity);
        results.push(diagnostic);
    }
    results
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
