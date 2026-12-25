//! Port of Effect-TS/tsgo `internal/typeparser/module_identifier.go`.
//!
//! A `ModuleReference` of Go, a list of names, is their text here: `Effect`, or
//! `X.Effect` for the module of `import * as X from "effect"`.

use crate::prelude::*;
use goport_cell::atom::Atom;

/// The name that the file gives to the export `name` of `module`, with
/// `import { name as other } from "module"`. `name` when it has no such import.
pub fn named_import(sf: Node, module: &str, name: &'static str) -> &'static str {
    import_clauses(sf)
        .find_map(|clause| imported_name(clause, module, name, false))
        .unwrap_or(name)
}

fn import_clauses(sf: Node) -> impl Iterator<Item = Node> {
    let imports = sf.statements().into_iter();
    let imports = imports.filter(|import| import.kind() == SyntaxKind::ImportDeclaration);
    imports.map(|import| import.import_clause())
}

/// How the values of the file reach a module of a package: `X` of
/// `import * as X from "package/Module"` and of
/// `import { Module as X } from "package"`, else `X.Module` of
/// `import * as X from "package"`, else `Module`.
// Go: typeparser/module_identifier.go FindModuleReferenceForPackage
pub fn find_module_reference_for_package(
    sf: Node,
    package: &str,
    module: &'static str,
) -> &'static str {
    let mut barrel = None;
    for clause in import_clauses(sf) {
        if let Some(name) = imported_name(clause, package, module, true) {
            return name;
        }
        let Some(name) = namespace_name(clause) else {
            continue;
        };
        match module_path(clause, package).as_deref() {
            Some("") if barrel.is_none() => barrel = Some(format!("{name}.{module}")),
            Some(path) if path.strip_prefix('/') == Some(module) => {
                return Atom::new(&name).as_str();
            }
            _ => {}
        }
    }
    barrel.map_or(module, |barrel| Atom::new(&barrel).as_str())
}

/// How the file reaches a module of the package "effect".
// Go: typeparser/module_identifier.go FindModuleReference
pub fn find_module_reference(sf: Node, module: &'static str) -> &'static str {
    find_module_reference_for_package(sf, "effect", module)
}

// Go: typeparser/module_identifier.go FindEffectModuleReference
pub fn find_effect_module_reference(sf: Node) -> &'static str {
    find_module_reference(sf, "Effect")
}

/// `node` has the names of `reference`: a name, `a.b` in an expression or `a.b` in
/// a type.
// Go: typeparser/module_identifier.go MatchesNode
pub fn is_reference(node: Node, reference: &str) -> bool {
    let is_name = |node: Node, name| node.kind() == SyntaxKind::Identifier && node.text() == name;
    let Some((object, name)) = reference.rsplit_once('.') else {
        return is_name(node, reference);
    };
    match node.kind() {
        SyntaxKind::PropertyAccessExpression => {
            is_name(node.name(), name) && is_reference(node.expression(), object)
        }
        SyntaxKind::QualifiedName => {
            is_name(node.right(), name) && is_reference(node.left(), object)
        }
        _ => false,
    }
}

/// What the module specifier of an import has after `package`.
fn module_path(clause: Node, package: &str) -> Option<String> {
    let specifier = get_text_of_node(clause.parent().module_specifier());
    let path = specifier.trim_matches(['"', '\'']).strip_prefix(package);
    path.map(str::to_string)
}

/// `X` of `import * as X`, for a value.
fn namespace_name(clause: Node) -> Option<String> {
    let bindings = clause.named_bindings();
    let is_value = bindings.kind() == SyntaxKind::NamespaceImport
        && !is_part_of_type_only_import_or_export_declaration(bindings);
    is_value.then(|| get_text_of_node(bindings.name()))
}

/// `X` of `import { name as X } from "module"`.
fn imported_name(clause: Node, module: &str, name: &str, is_value: bool) -> Option<&'static str> {
    let bindings = clause.named_bindings();
    if bindings.kind() != SyntaxKind::NamedImports
        || module_path(clause, module).as_deref() != Some("")
    {
        return None;
    }
    let mut imports = bindings.elements().into_iter();
    let import = imports.find(|&import| {
        let exported = match import.property_name() {
            Node::NIL => import.name(),
            exported => exported,
        };
        get_text_of_node(exported) == name
            && !(is_value && is_part_of_type_only_import_or_export_declaration(import))
    })?;
    Some(Atom::new(&get_text_of_node(import.name())).as_str())
}
