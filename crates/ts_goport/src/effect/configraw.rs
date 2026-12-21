//! Port of Effect-TS/tsgo `internal/effectconfigraw`: merging the Effect
//! plugin options across `extends`. A child config replaces only the plugin
//! keys it sets. `diagnosticSeverity` merges by rule, and `overrides`
//! appends. Override globs are rewritten relative to the config that
//! declared them.

use crate::effect::etscore::{EFFECT_PLUGIN_NAME, EffectPluginOptions, Origin, Values, put};
use crate::frontend::tsoptions::command_line_option::CompilerOptionsValue as Value;
use crate::frontend::tspath::path::{
    ComparePathsOptions, combine_paths, convert_to_relative_path, get_directory_path,
    is_rooted_disk_path,
};
use crate::options::CompilerOptions;
use goport_cell::atom::Atom;
use std::sync::Arc;

// Go: effectconfigraw MergeEffectCompilerOptions
/// Patch 013 `MergeCompilerOptionsCallback`: runs after the standard merge
/// of `source_options` into `target_options`.
pub fn merge_effect_compiler_options(
    target_options: &mut CompilerOptions,
    source_options: &CompilerOptions,
    raw_source: Option<&Values>,
    source_config_path: &str,
    base_path: &str,
) {
    let Some(source) = source_options.effect.as_deref() else {
        return;
    };
    // Go cloneEffectOptions
    let copy =
        |options: &Values| EffectPluginOptions::read(options, Default::default(), Origin::Extends);
    let mut merged = copy(&source.values(&Value::NilList));
    rewrite_effect_options_overrides(&mut merged, source_config_path, base_path);
    let target = target_options.effect.as_deref();
    let raw = get_effect_plugin_raw(raw_source);
    if let (Some(target), Some(raw)) = (target, raw) {
        let target = target.values(&Value::NilList);
        let source = merged.values(&Value::NilList);
        merged = copy(&merge_effect_options(target, source, raw));
    }
    target_options.effect = Some(Arc::new(merged));
}

// Go: effectconfigraw mergeEffectOptions
/// The options of `target`, with the ones that the source config sets
/// (`raw`) in their place.
fn merge_effect_options(mut target: Values, mut source: Values, raw: &Values) -> Values {
    for name in raw.keys() {
        let (old, new) = (target.shift_remove(name), source.shift_remove(name));
        let merged = match (name.as_str(), old, new) {
            // Go does not merge `debug`.
            ("debug", old, _) | ("diagnosticSeverity" | "overrides", old, None) => old,
            ("diagnosticSeverity", Some(Value::Map(mut rules)), Some(Value::Map(new))) => {
                rules.extend(new);
                Some(Value::Map(rules))
            }
            ("overrides", Some(Value::List(mut overrides)), Some(Value::List(new))) => {
                overrides.extend(new);
                Some(Value::List(overrides))
            }
            (_, _, new) => new,
        };
        put(&mut target, name, merged);
    }
    target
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

fn get_effect_plugin_raw(raw: Option<&Values>) -> Option<&Values> {
    let Value::Map(compiler_options) = raw?.get("compilerOptions")? else {
        return None;
    };
    let Value::List(plugins) = compiler_options.get("plugins")? else {
        return None;
    };
    plugins.iter().find_map(|plugin| match plugin {
        Value::Map(plugin)
            if matches!(plugin.get("name"), Some(Value::String(name)) if name == EFFECT_PLUGIN_NAME) =>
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
