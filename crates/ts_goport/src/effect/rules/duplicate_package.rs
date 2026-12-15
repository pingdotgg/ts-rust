// Go: internal/rules/duplicate_package.go

use super::prelude::*;
use crate::effect::layergraph::json_string;

pub static DUPLICATE_PACKAGE: Rule = Rule {
    name: "duplicatePackage",
    default_severity: Severity::Warning,
    codes: &[377051],
    only: None,
    check: Check::File(|ctx| {
        let packages = ctx.tp.discover_packages();
        let mut packages = packages.to_vec();
        packages.retain(|package| package.name == "effect" || package.depends_on_effect);
        let mut names: Vec<&str> = packages.iter().map(|package| package.name).collect();
        names.sort_unstable();
        names.dedup();
        let first = ctx.source_file.statements().at(0);
        let place = if first.is_some() {
            first
        } else {
            ctx.source_file
        };
        let allowed = ctx.options.names(NameList::AllowedDuplicatedPackages);
        for name in names {
            let versions = packages.iter().filter(|package| package.name == name);
            let versions = versions.map(|package| {
                let version = package.version.unwrap_or_default();
                let version = if version.is_empty() {
                    "(unknown)"
                } else {
                    version
                };
                ctx.tp.concat(&[version, " @ ", package.directory])
            });
            let versions: Vec<&str> = versions.collect();
            if versions.len() < 2 || allowed.contains(&name) {
                continue;
            }
            // The option that allows this one too.
            let mut option = String::new();
            for name in allowed.iter().chain([&name]) {
                option += if option.is_empty() { "[" } else { "," };
                option += &json_string(name);
            }
            option += "]";
            ctx.report_node(place, diag::Multiple_versions_of_package_0_were_detected_Colon_1_Package_duplication_can_change_runtime_identity_and_type_equality_across_Effect_modules_If_this_is_intentional_set_the_LSP_config_allowedDuplicatedPackages_to_2_effect_duplicatePackage, &[name, &versions.join(", "), &option]);
        }
    }),
};
