//! Port of Effect-TS/tsgo `internal/pluginoptions`: the per-file plugin
//! options after the `overrides` whose globs match the file.

use crate::effect::etscore::{EffectPluginOptions, ResolvedEffectPluginOptions};
use crate::frontend::tspath::path::get_directory_path;
use crate::frontend::vfs::vfsmatch::{Usage, new_spec_matcher};

// Go: pluginoptions ResolveEffectPluginOptionsForSourceFile and
// ResolveDiagnosticSeverityForFile
#[must_use]
pub fn resolve_effect_plugin_options_for_source_file<'a>(
    config: &'a EffectPluginOptions,
    file_name: &str,
    config_file_path: &str,
    use_case_sensitive_file_names: bool,
) -> ResolvedEffectPluginOptions<'a> {
    let mut options = vec![&config.base];
    if config.overrides.is_empty() {
        return ResolvedEffectPluginOptions(options);
    }
    let base_path = get_directory_path(config_file_path);
    let matches = |globs: &[&str], usage: Usage| {
        let globs: Vec<String> = globs.iter().map(|glob| (*glob).to_string()).collect();
        let matcher = new_spec_matcher(&globs, &base_path, usage, use_case_sensitive_file_names);
        matcher.is_some_and(|matcher| matcher.match_string(file_name))
    };
    for o in &config.overrides {
        let included = o.include.is_empty() || matches(&o.include, Usage::Files);
        if included && !matches(&o.exclude, Usage::Exclude) {
            options.push(&o.options);
        }
    }
    ResolvedEffectPluginOptions(options)
}
