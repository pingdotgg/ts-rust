//! Port of Effect-TS/tsgo `internal/typeparser/module_identifier.go`.

use crate::prelude::*;
use goport_cell::atom::Atom;

/// The name that the file gives to the export `name` of `module`, with
/// `import { name as other } from "module"`. `name` when it has no such import.
pub fn named_import(sf: Node, module: &str, name: &'static str) -> &'static str {
    import_name(sf, module, name, false)
}

/// The name of the module `module_name` of a package in the file: `X` of
/// `import * as X from "package/Module"` and of
/// `import { Module as X } from "package"`, else `module_name`.
// Go: typeparser/module_identifier.go FindModuleIdentifierForPackage
pub fn find_module_identifier_for_package(
    sf: Node,
    package_name: &str,
    module_name: &'static str,
) -> &'static str {
    import_name(sf, package_name, module_name, true)
}

/// The name of a module of the package "effect" in the file.
// Go: typeparser/module_identifier.go FindModuleIdentifier
pub fn find_module_identifier(sf: Node, name: &'static str) -> &'static str {
    import_name(sf, "effect", name, true)
}

// Go: typeparser/module_identifier.go FindEffectModuleIdentifier
pub fn find_effect_module_identifier(sf: Node) -> &'static str {
    find_module_identifier(sf, "Effect")
}

fn import_name(sf: Node, package: &str, name: &'static str, or_namespace: bool) -> &'static str {
    for statement in sf.statements() {
        if statement.kind() != SyntaxKind::ImportDeclaration {
            continue;
        }
        let bindings = statement.import_clause().named_bindings();
        let kind = bindings.kind();
        let is_namespace = or_namespace && kind == SyntaxKind::NamespaceImport;
        if !is_namespace && kind != SyntaxKind::NamedImports {
            continue;
        }
        let specifier = get_text_of_node(statement.module_specifier());
        let from = specifier.trim_matches(['"', '\'']).strip_prefix(package);
        if is_namespace {
            let module = from.and_then(|path| path.strip_prefix('/'));
            if module == Some(name) && bindings.name().is_some() {
                return Atom::new(&get_text_of_node(bindings.name())).as_str();
            }
        } else if from == Some("") {
            for import in bindings.elements() {
                let exported = match import.property_name() {
                    Node::NIL => import.name(),
                    exported => exported,
                };
                if get_text_of_node(exported) == name {
                    return Atom::new(&get_text_of_node(import.name())).as_str();
                }
            }
        }
    }
    name
}
