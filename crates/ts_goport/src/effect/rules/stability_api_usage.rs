//! Port of Effect-TS/tsgo `internal/rules/stability_api_usage.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): `experimentalApiUsage` and
//! `unstableApiUsage`, with the `allowedUnstableApis` and
//! `allowedExperimentalApis` allow lists.

use super::deterministic_keys::get_package_json_directory;
use super::prelude::*;
use crate::frontend::tspath::path::{get_base_file_name, normalize_path};
use goport_cell::atom::Atom;
use goport_cell::list::Word;

pub static EXPERIMENTAL_API_USAGE: Rule = Rule {
    name: "experimentalApiUsage",
    default_severity: Severity::Warning,
    codes: &[377135],
    only: None,
    check: Check::Nodes(&[SyntaxKind::Identifier], |ctx, node| {
        check_usage(
            ctx,
            node,
            ApiStabilityLevel::Experimental,
            &ctx.options.allowed_experimental_apis,
            diag::X_0_is_an_experimental_API_effect_experimentalApiUsage,
        );
    }),
};

pub static UNSTABLE_API_USAGE: Rule = Rule {
    name: "unstableApiUsage",
    default_severity: Severity::Warning,
    codes: &[377136],
    only: None,
    check: Check::Nodes(&[SyntaxKind::Identifier], |ctx, node| {
        check_usage(
            ctx,
            node,
            ApiStabilityLevel::Unstable,
            &ctx.options.allowed_unstable_apis,
            diag::X_0_is_an_unstable_API_Breaking_changes_may_happen_between_versions_effect_unstableApiUsage,
        );
    }),
};

// Go: rules/stability_api_usage.go runStabilityApiUsage
/// Reports a use of an API with the tag `level`. The tag of the overload that
/// a call uses comes before the tag of the symbol.
fn check_usage(
    ctx: &mut RuleContext<'_, '_>,
    node: Node,
    level: ApiStabilityLevel,
    allowed: &[String],
    message: &'static Message,
) {
    if is_declaration_name_or_import_property_name(node) {
        return;
    }
    let mut callee = node;
    let parent = node.parent();
    if parent.kind() == SyntaxKind::PropertyAccessExpression && parent.name() == node {
        callee = parent;
    }
    let call = callee.parent();
    let mut found = ApiStabilityDependency::default();
    let mut overload = Node::NIL;
    if matches!(
        call.kind(),
        SyntaxKind::CallExpression | SyntaxKind::NewExpression
    ) && call.expression() == callee
    {
        let signature = ctx.tp.checker.get_resolved_signature_exported(call);
        overload = signature.declaration();
        if overload.is_some() {
            found = ctx.tp.declared_api_stability_of_signature(signature);
        }
    }
    let symbols = [
        ctx.tp.checker.get_symbol_at_location_exported(node),
        ctx.tp.reference_symbol_at_node(node),
    ];
    if !symbols
        .iter()
        .any(|symbol| symbol.declarations().contains(&overload))
    {
        for symbol in symbols {
            if found.level == ApiStabilityLevel::Stable {
                found = ctx.tp.declared_api_stability_of_symbol(symbol);
            }
        }
    }
    if found.level == level {
        let (is_allowed, name) = find_api(ctx.tp, found.declaration, allowed);
        if !is_allowed {
            let name = if name.is_empty() { node.text() } else { name };
            ctx.report_node(node, message, &[name]);
        }
    }
}

// Go: rules/stability_api_usage.go stabilityApiAllowlist.decide
/// Is the API with this declaration in the list `allowed`? Gives also its
/// name, as `effect/unstable/http/HttpClient#get`. An entry of the list is
/// such a name, or a module with all modules in it.
fn find_api(
    tp: &mut TypeParser<'_>,
    declaration: Node,
    allowed: &[String],
) -> (bool, &'static str) {
    let source_file = get_source_file_of_node(declaration);
    let module_name = api_module_name(tp, source_file);
    if module_name.is_empty() {
        return (false, "");
    }
    let c = &mut *tp.checker;
    let module = c.get_symbol_of_declaration(source_file);
    let mut name = module_name;
    // The export that has the declaration in it. Else the declaration itself,
    // which can have another name as an export.
    let mut symbol = exported_symbol_of(c, declaration);
    let mut node = declaration;
    while node.is_some() {
        let owner = exported_symbol_of(c, node);
        if owner.is_some() && module.is_some() {
            let owner_name = owner.name();
            if c.try_get_member_in_module_exports_and_properties(&owner_name, module) == owner {
                symbol = owner;
                name = Atom::new(&[module_name, "#", &owner_name].concat()).as_str();
                break;
            }
        }
        node = node.parent();
    }
    let is_allowed = allowed.iter().any(|entry| {
        let Some((entry_module, member)) = entry.split_once('#') else {
            let rest = module_name.strip_prefix(entry.as_str());
            return !entry.is_empty()
                && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        };
        if entry_module != module_name || member.is_empty() || module.is_nil() || symbol.is_nil() {
            return false;
        }
        let exported = c.try_get_member_in_module_exports_and_properties(member, module);
        exported.is_some() && (exported == symbol || is_same_api(c, exported, symbol))
    });
    (is_allowed, name)
}

fn is_same_api(c: &mut Checker, exported: SymbolId, symbol: SymbolId) -> bool {
    let left = resolve_stability_alias(c, exported);
    let right = resolve_stability_alias(c, symbol);
    c.get_symbol_if_same_reference(left, right).is_some()
}

fn exported_symbol_of(c: &mut Checker, declaration: Node) -> SymbolId {
    let symbol = c.get_symbol_of_declaration(declaration);
    let exported = symbol.export_symbol();
    if exported.is_some() { exported } else { symbol }
}

/// The name of a source file as a module of its package, or "". The checker
/// keeps it.
pub fn api_module_name(tp: &mut TypeParser<'_>, source_file: Node) -> &'static str {
    let key = StabilityKey::new(Topic::ModuleName, source_file, 0);
    if let Some(&name) = tp.links().api_stability.table.get(&key) {
        return Atom::from_bits(name).as_str();
    }
    let mut name = "";
    if let Some(package) = tp.package_json_for_source_file(source_file) {
        let (package_name, has_name) = package.fields.name.get_value();
        if has_name && !package_name.is_empty() {
            let directory = get_package_json_directory(source_file);
            let file_name = source_file_file_name(source_file);
            name = stability_api_module_name(&package_name, &directory, file_name);
        }
    }
    let table = &mut tp.links().api_stability.table;
    table.insert(key, Atom::new(name).to_bits());
    name
}

// Go: rules/stability_api_usage.go stabilityApiModuleName
/// `effect/http/HttpClient` for the file `dist/dts/http/HttpClient.d.ts` of the
/// package `effect`. "" for a file that is not in `directory`.
fn stability_api_module_name(
    package_name: &str,
    directory: &str,
    file_name: &str,
) -> &'static str {
    let directory = normalize_path(directory);
    let file_name = normalize_path(file_name);
    let relative = file_name
        .strip_prefix(directory.strip_suffix('/').unwrap_or(&directory))
        .and_then(|rest| rest.strip_prefix('/'));
    let Some(mut relative) = relative.filter(|_| !directory.is_empty()) else {
        return "";
    };
    for prefix in ["dist/dts/", "dist/esm/", "dist/cjs/", "src/", "dist/"] {
        if let Some(rest) = relative.strip_prefix(prefix) {
            relative = rest;
            break;
        }
    }
    for extension in [
        ".d.ts", ".d.mts", ".d.cts", ".ts", ".mts", ".cts", ".tsx", ".js", ".mjs", ".cjs", ".jsx",
    ] {
        if let Some(rest) = relative.strip_suffix(extension) {
            relative = rest;
            break;
        }
    }
    if get_base_file_name(relative) == "index" {
        relative = relative.strip_suffix("index").unwrap_or(relative);
        relative = relative.strip_suffix('/').unwrap_or(relative);
    }
    let separator = if relative.is_empty() { "" } else { "/" };
    Atom::new(&[package_name, separator, relative].concat()).as_str()
}

// Go: rules/stability_api_usage.go resolveStabilityAlias
/// What an alias stands for at the end. Nil for an alias without a declaration
/// (a synthetic default), as the checker cannot resolve it.
pub fn resolve_stability_alias(c: &mut Checker, mut symbol: SymbolId) -> SymbolId {
    let mut seen = Vec::new();
    while symbol.flags().intersects(SymbolFlags::ALIAS) {
        if seen.contains(&symbol) {
            return SymbolId::NIL;
        }
        seen.push(symbol);
        let next = api_stability_immediate_aliased_symbol(c, symbol);
        if next == symbol {
            break;
        }
        symbol = next;
    }
    symbol
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: rules/stability_api_usage_test.go TestStabilityApiModuleName.
    #[test]
    fn stability_api_module_name_matches_go() {
        for (file, want) in [
            ("/pkg/src/http/HttpClient.ts", "effect/http/HttpClient"),
            ("/pkg/dist/http/HttpClient.d.ts", "effect/http/HttpClient"),
            (
                "/pkg/dist/dts/http/HttpClient.d.mts",
                "effect/http/HttpClient",
            ),
            (
                "/pkg/dist/cjs/http/HttpClient.d.cts",
                "effect/http/HttpClient",
            ),
            ("/pkg/dist/http/index.d.ts", "effect/http"),
            ("/pkg/index.ts", "effect"),
            ("/pkg/types/client.d.ts", "effect/types/client"),
            ("/pkg-other/client.ts", ""),
        ] {
            assert_eq!(
                stability_api_module_name("effect", "/pkg", file),
                want,
                "{file}"
            );
        }
    }
}
