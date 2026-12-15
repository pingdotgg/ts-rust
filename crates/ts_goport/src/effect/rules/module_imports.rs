// Go: internal/rules/node_builtin_import.go, obsolete_match_import.go,
// obsolete_schema_import.go

use super::prelude::*;

pub static NODE_BUILTIN_IMPORT: Rule = Rule {
    name: "nodeBuiltinImport",
    default_severity: Severity::Off,
    codes: &[377057],
    only: None,
    check: Check::File(|ctx| {
        let is_v3 = ctx.tp.supported_effect_version() == EffectMajorVersion::V3;
        for name in module_names(ctx.source_file) {
            let is_export = name.parent().kind() == SyntaxKind::ExportDeclaration;
            let text = name.text();
            let module = text.strip_prefix("node:").unwrap_or(text);
            let module = match module {
                "fs/promises" | "path/posix" | "path/win32" | "timers/promises"
                | "stream/promises" | "stream/web" => module.split('/').next().unwrap_or(module),
                _ => module,
            };
            if let Some([api, package]) = effect_api(module, is_v3)
                && !is_export
            {
                ctx.report_node(name, diag::This_module_reference_uses_the_2_module_the_corresponding_Effect_API_is_0_from_1_effect_nodeBuiltinImport, &[api, package, module]);
            }
        }
    }),
};

/// What Effect has for a module of Node: the API and its package.
fn effect_api(module: &str, is_v3: bool) -> Option<[&'static str; 2]> {
    let [v3, v4] = match module {
        "fs" => [["FileSystem", "@effect/platform"], ["FileSystem", "effect"]],
        "path" => [["Path", "@effect/platform"], ["Path", "effect"]],
        "child_process" => [
            ["CommandExecutor", "@effect/platform"],
            ["ChildProcess", "effect/process"],
        ],
        "http" | "https" => [
            ["HttpClient", "@effect/platform"],
            ["HttpClient", "effect/http"],
        ],
        "console" => [["Console", "effect"]; 2],
        "timers" => [["Effect", "effect"]; 2],
        "stream" => [["Stream", "effect"]; 2],
        "crypto" if !is_v3 => [["Crypto", "effect"]; 2],
        _ => return None,
    };
    Some(if is_v3 { v3 } else { v4 })
}

pub static OBSOLETE_MATCH_IMPORT: Rule = Rule {
    name: "obsoleteMatchImport",
    default_severity: Severity::Warning,
    codes: &[377129],
    only: Some(EffectMajorVersion::V4),
    check: Check::File(|ctx| {
        report_package(ctx, "@effect/match", diag::This_module_reference_imports_0_which_is_obsolete_in_Effect_v4_In_Effect_v4_pattern_matching_is_provided_directly_by_Match_from_effect_or_effect_SlashMatch_effect_obsoleteMatchImport)
    }),
};

pub static OBSOLETE_SCHEMA_IMPORT: Rule = Rule {
    name: "obsoleteSchemaImport",
    default_severity: Severity::Warning,
    codes: &[377128],
    only: Some(EffectMajorVersion::V4),
    check: Check::File(|ctx| {
        report_package(ctx, "@effect/schema", diag::This_module_reference_imports_0_which_is_obsolete_in_Effect_v4_In_Effect_v4_Schema_is_provided_directly_by_Schema_from_effect_or_effect_SlashSchema_effect_obsoleteSchemaImport)
    }),
};

fn report_package(ctx: &mut RuleContext<'_, '_>, package: &str, message: &'static Message) {
    for name in module_names(ctx.source_file) {
        let module = name.text();
        let path = module.strip_prefix(package);
        if path.is_some_and(|path| path.is_empty() || path.starts_with('/')) {
            ctx.report_node(name, message, &[module]);
        }
    }
}

/// The names of the modules that the statements of a file import, export or
/// `require`.
fn module_names(sf: Node) -> Vec<Node> {
    let mut names = Vec::new();
    for statement in sf.statements() {
        match statement.kind() {
            SyntaxKind::ImportDeclaration | SyntaxKind::ExportDeclaration => {
                names.push(statement.module_specifier());
            }
            SyntaxKind::VariableStatement => {
                for variable in statement.declaration_list().declarations().nodes() {
                    let call = variable.initializer();
                    let callee = call.expression();
                    if call.kind() == SyntaxKind::CallExpression
                        && callee.kind() == SyntaxKind::Identifier
                        && call.arguments().len() == 1
                        && get_text_of_node(callee) == "require"
                    {
                        names.push(call.arguments().at(0));
                    }
                }
            }
            _ => {}
        }
    }
    names.retain(|name| name.kind() == SyntaxKind::StringLiteral);
    names
}
