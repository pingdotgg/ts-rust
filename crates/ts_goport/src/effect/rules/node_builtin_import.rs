//! Port of Effect-TS/tsgo `internal/rules/node_builtin_import.go`.

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

struct ModuleAlternative<'a> {
    alternative: &'static str,
    package: &'static str,
    module: &'a str,
}

/// The entry of `specifier` in Go `moduleAlternativesV3` or
/// `moduleAlternativesV4`.
// PORT: Go has a map per version. It has each specifier twice, with and
// without "node:", and the module of an entry is the specifier up to the "/".
fn lookup_module_alternative(
    version: EffectMajorVersion,
    specifier: &str,
) -> Option<ModuleAlternative<'_>> {
    let v3 = version == EffectMajorVersion::V3;
    let specifier = specifier.strip_prefix("node:").unwrap_or(specifier);
    let module = match specifier {
        "fs/promises" | "path/posix" | "path/win32" | "timers/promises" | "stream/promises"
        | "stream/web" => specifier.split_once('/')?.0,
        _ => specifier,
    };
    let (alternative, package) = match module {
        "fs" if v3 => ("FileSystem", "@effect/platform"),
        "fs" => ("FileSystem", "effect"),
        "path" if v3 => ("Path", "@effect/platform"),
        "path" => ("Path", "effect"),
        "child_process" if v3 => ("CommandExecutor", "@effect/platform"),
        "child_process" => ("ChildProcess", "effect/process"),
        "http" | "https" if v3 => ("HttpClient", "@effect/platform"),
        "http" | "https" => ("HttpClient", "effect/http"),
        "console" => ("Console", "effect"),
        "timers" => ("Effect", "effect"),
        "stream" => ("Stream", "effect"),
        "crypto" if !v3 => ("Crypto", "effect"),
        _ => return None,
    };
    Some(ModuleAlternative {
        alternative,
        package,
        module,
    })
}

pub static NODE_BUILTIN_IMPORT: Rule = Rule {
    name: "nodeBuiltinImport",
    default_severity: Severity::Off,
    codes: &[377057],
    run: run_node_builtin_import,
};

fn run_node_builtin_import(ctx: &mut RuleContext<'_, '_>) {
    for m in analyze_node_builtin_import(ctx.tp, ctx.source_file) {
        ctx.report(m.location, diag::This_module_reference_uses_the_2_module_the_corresponding_Effect_API_is_0_from_1_effect_nodeBuiltinImport, &[m.alternative, m.package, m.module]);
    }
}

#[derive(Clone, Debug)]
pub struct NodeBuiltinImportMatch {
    pub source_file: Node,
    pub location: TextRange,
    pub alternative: &'static str,
    pub package: &'static str,
    pub module: &'static str,
}

pub fn analyze_node_builtin_import(
    tp: &mut TypeParser<'_>,
    sf: Node,
) -> Vec<NodeBuiltinImportMatch> {
    let version = tp.supported_effect_version();
    let mut matches = Vec::new();

    for stmt in sf.statements().iter() {
        match stmt.kind() {
            SyntaxKind::ImportDeclaration => {
                if stmt.module_specifier().is_nil()
                    || stmt.module_specifier().kind() != SyntaxKind::StringLiteral
                {
                    continue;
                }
                let specifier = stmt.module_specifier().text();
                if let Some(alt) = lookup_module_alternative(version, specifier) {
                    matches.push(NodeBuiltinImportMatch {
                        source_file: sf,
                        location: get_error_range_for_node(sf, stmt.module_specifier()),
                        alternative: alt.alternative,
                        package: alt.package,
                        module: alt.module,
                    });
                }
            }

            SyntaxKind::VariableStatement => {
                if stmt.declaration_list().is_nil() {
                    continue;
                }
                let decl_list = stmt.declaration_list();
                if decl_list.declarations().is_nil() {
                    continue;
                }
                for decl_node in decl_list.declarations().nodes().iter() {
                    if decl_node.initializer().is_nil()
                        || decl_node.initializer().kind() != SyntaxKind::CallExpression
                    {
                        continue;
                    }
                    let call_expr = decl_node.initializer();
                    if call_expr.expression().is_nil()
                        || call_expr.expression().kind() != SyntaxKind::Identifier
                    {
                        continue;
                    }
                    if get_text_of_node(call_expr.expression()) != "require" {
                        continue;
                    }
                    if call_expr.arguments().len() != 1 {
                        continue;
                    }
                    let arg = call_expr.arguments().get(0);
                    if arg.kind() != SyntaxKind::StringLiteral {
                        continue;
                    }
                    let specifier = arg.text();
                    if let Some(alt) = lookup_module_alternative(version, specifier) {
                        matches.push(NodeBuiltinImportMatch {
                            source_file: sf,
                            location: get_error_range_for_node(sf, arg),
                            alternative: alt.alternative,
                            package: alt.package,
                            module: alt.module,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    matches
}
