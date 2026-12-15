//! Port of Effect-TS/tsgo `internal/effectconfigraw`: merging the Effect
//! plugin options across `extends`. A child config replaces only the plugin
//! keys it sets. `diagnosticSeverity` merges by rule, and `overrides`
//! appends. Override globs are rewritten relative to the config that
//! declared them.

use crate::effect::etscore::{
    EFFECT_PLUGIN_NAME, EffectPluginOptions, OverrideOptions, SWITCHES, SlicePtr, Switch,
};
use crate::frontend::tsoptions::command_line_option::CompilerOptionsValue;
use crate::frontend::tspath::path::{
    ComparePathsOptions, combine_paths, convert_to_relative_path, get_directory_path,
    is_rooted_disk_path,
};
use crate::options::CompilerOptions;
use goport_cell::atom::Atom;
use indexmap::IndexMap;
use std::sync::Arc;

// Go: effectconfigraw MergeEffectCompilerOptions
/// Patch 013 `MergeCompilerOptionsCallback`: runs after the standard merge
/// of `source_options` into `target_options`.
pub fn merge_effect_compiler_options(
    target_options: &mut CompilerOptions,
    source_options: &CompilerOptions,
    raw_source: Option<&IndexMap<String, CompilerOptionsValue>>,
    source_config_path: &str,
    base_path: &str,
) {
    let Some(source) = source_options.effect.as_deref() else {
        return;
    };
    let mut source = clone_effect_options(source);
    rewrite_effect_options_overrides(&mut source, source_config_path, base_path);
    let target = target_options.effect.as_deref();
    let raw = get_effect_plugin_raw(raw_source);
    let merged = match (target, raw) {
        (Some(target), Some(raw)) => merge_effect_options(target, source, raw),
        _ => source,
    };
    target_options.effect = Some(Arc::new(merged));
}

/// The options of `target`, with the ones that the source config sets
/// (`raw`) in their place.
fn merge_effect_options(
    target: &EffectPluginOptions,
    mut source: EffectPluginOptions,
    raw: &IndexMap<String, CompilerOptionsValue>,
) -> EffectPluginOptions {
    let mut merged = clone_effect_options(target);
    for (i, (name, _)) in SWITCHES.iter().enumerate() {
        // Go does not merge `debug`.
        if i != Switch::Debug as usize && raw.contains_key(*name) {
            merged.switches[i] = source.switches[i];
        }
    }
    macro_rules! take {
        ($($name:literal => $($field:ident).+,)*) => {
            $(if raw.contains_key($name) {
                std::mem::swap(&mut merged.$($field).+, &mut source.$($field).+);
            })*
        };
    }
    take! {
        "mermaidProvider" => mermaid_provider,
        "layerGraphFollowDepth" => layer_graph_follow_depth,
        "namespaceImportPackages" => namespace_import_packages,
        "barrelImportPackages" => barrel_import_packages,
        "importAliases" => import_aliases,
        "topLevelNamedReexports" => top_level_named_reexports,
        "keyPatterns" => base.key_patterns,
        "extendedKeyDetection" => base.extended_key_detection,
        "pipeableMinArgCount" => base.pipeable_min_arg_count,
        "allowedUnstableApis" => base.allowed_unstable_apis,
        "allowedExperimentalApis" => base.allowed_experimental_apis,
        "allowedDuplicatedPackages" => base.allowed_duplicated_packages,
        "effectFn" => base.effect_fn,
    }
    if raw.contains_key("diagnosticSeverity")
        && let Some(severities) = &source.base.diagnostic_severity
    {
        let merged = merged.base.diagnostic_severity.get_or_insert_default();
        for (rule, severity) in severities.entries() {
            merged.insert(rule, severity);
        }
    }
    if raw.contains_key("overrides") {
        merged.overrides.append(&mut source.overrides);
    }
    merged
}

// Go: effectconfigraw cloneEffectOptions
/// A copy of the options. Go copies each list with `append([]T(nil), ...)`,
/// which turns `[]` into nil. The port keeps nil apart where Go output or its
/// build info compare tells them apart:
/// - the 3 root allow lists: through `extends`, a root `[]` is not written;
/// - the override lists (`cloneOverrides`, `cloneStringSlicePtr`,
///   `cloneKeyPatternsPtr`) and each `skipLeadingPath` (`cloneKeyPatterns`):
///   build info writes nil as `[]` and reads it back as an empty list, so Go
///   checks every file again (`etscore::SlicePtr`).
///
/// Root `effectFn`, `namespaceImportPackages`, `barrelImportPackages`,
/// `importAliases`, `overrides` and the override `include` and `exclude`
/// keep the plain clone: their nil is not written, as the port's empty. Go
/// writes a `[]` (or `{}`) that a config without `extends` sets, and the port
/// does not (text only; `PORTING.md`, "Where the port differs").
fn clone_effect_options(source: &EffectPluginOptions) -> EffectPluginOptions {
    let mut cloned = source.clone();
    empty_to_nil(&mut cloned.base, None);
    for o in &mut cloned.overrides {
        empty_to_nil(&mut o.options, Some(None));
    }
    cloned
}

/// Makes each empty list nil: `nil` for a list of names.
fn empty_to_nil(options: &mut OverrideOptions, nil: SlicePtr<&'static str>) {
    for list in [
        &mut options.allowed_unstable_apis,
        &mut options.allowed_experimental_apis,
        &mut options.allowed_duplicated_packages,
        &mut options.effect_fn,
    ] {
        if matches!(list, Some(Some(names)) if names.is_empty()) {
            list.clone_from(&nil);
        }
    }
    let Some(patterns) = &mut options.key_patterns else {
        return;
    };
    for pattern in patterns.iter_mut().flatten() {
        let folders = &mut pattern.skip_leading_path;
        *folders = folders.take().filter(|folders| !folders.is_empty());
    }
    *patterns = patterns.take().filter(|patterns| !patterns.is_empty());
}

fn rewrite_effect_options_overrides(
    effect: &mut EffectPluginOptions,
    source_config_path: &str,
    base_path: &str,
) {
    if effect.overrides.is_empty() || source_config_path.is_empty() {
        return;
    }
    let options = ComparePathsOptions {
        use_case_sensitive_file_names: true,
        current_directory: base_path.to_string(),
    };
    let relative_difference =
        convert_to_relative_path(&get_directory_path(source_config_path), &options);
    if relative_difference.is_empty() {
        return;
    }
    for o in &mut effect.overrides {
        rewrite_specs(&mut o.include, &relative_difference);
        rewrite_specs(&mut o.exclude, &relative_difference);
    }
}

fn rewrite_specs(specs: &mut [&'static str], relative_difference: &str) {
    for spec in specs {
        if !starts_with_config_dir_template(spec) && !is_rooted_disk_path(spec) {
            *spec = Atom::new(&combine_paths(relative_difference, &[spec])).as_str();
        }
    }
}

fn get_effect_plugin_raw(
    raw: Option<&IndexMap<String, CompilerOptionsValue>>,
) -> Option<&IndexMap<String, CompilerOptionsValue>> {
    let CompilerOptionsValue::Map(compiler_options) = raw?.get("compilerOptions")? else {
        return None;
    };
    let CompilerOptionsValue::List(plugins) = compiler_options.get("plugins")? else {
        return None;
    };
    plugins.iter().find_map(|plugin| match plugin {
        CompilerOptionsValue::Map(plugin)
            if matches!(plugin.get("name"), Some(CompilerOptionsValue::String(name)) if name == EFFECT_PLUGIN_NAME) =>
        {
            Some(plugin)
        }
        _ => None,
    })
}

// Go: effectconfigraw/hooks.go:321 configDirTemplate, lowered (Go lowers it
// on each call).
const CONFIG_DIR_TEMPLATE_LOWER: &str = "${configdir}";

// Go: effectconfigraw/hooks.go:323 startsWithConfigDirTemplate
// `${confİgDir}` (U+0130) starts with the template.
fn starts_with_config_dir_template(value: &str) -> bool {
    crate::gostd::strings::to_lower(value).starts_with(CONFIG_DIR_TEMPLATE_LOWER)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Go hooks.go:167 keeps an override spec that starts with the template
    // (hooks.go:323, `strings.ToLower`: U+0130 lowers to 'i') or is rooted,
    // and puts the others below the relative dir of the declaring config.
    // Rust `to_lowercase` lowers U+0130 to two chars, so `${confİgDir}`
    // would not start with the template.
    #[test]
    fn override_specs_keep_the_config_dir_template() {
        let mut specs = [
            "${confİgDir}/src/**",
            "${CONFIGDIR}/test/**",
            "/abs/**",
            "src/**",
        ];
        rewrite_specs(&mut specs, "../base");
        assert_eq!(
            specs,
            [
                "${confİgDir}/src/**",
                "${CONFIGDIR}/test/**",
                "/abs/**",
                "../base/src/**"
            ]
        );
    }
}
