// Go: internal/rules/prefer_namespace_import.go

use super::prelude::*;

/// PreferNamespaceImport detects `import { X } from "p"` for the packages of the
/// option `namespaceImportPackages`.
pub static PREFER_NAMESPACE_IMPORT: Rule = Rule {
    name: "preferNamespaceImport",
    default_severity: Severity::Off,
    codes: &[377146, 377147],
    only: None,
    check: Check::File(|ctx| {
        let packages = ctx.options.namespace_import_packages();
        if packages.is_empty() {
            return;
        }
        for import in ctx.source_file.statements() {
            let (clause, from) = (import.import_clause(), import.module_specifier());
            let names = clause.named_bindings();
            if import.kind() != SyntaxKind::ImportDeclaration
                || from.kind() != SyntaxKind::StringLiteral
                || names.kind() != SyntaxKind::NamedImports
                || !is_of_package(from.text(), packages)
            {
                continue;
            }
            let module = ctx.tp.get_symbol_at_location(from);
            let module = aliased_symbol(ctx.tp.checker, module);
            if module.is_nil() {
                continue;
            }
            for element in names.elements() {
                check_name(ctx, module, from.text(), element, clause.is_type_only());
            }
        }
    }),
};

fn check_name(
    ctx: &mut RuleContext<'_, '_>,
    module: SymbolId,
    from: &str,
    element: Node,
    is_type_only: bool,
) {
    let (local, property) = (element.name(), element.property_name());
    let name = if property.is_some() { property } else { local };
    if name.kind() != SyntaxKind::Identifier {
        return;
    }
    let checker = ctx.checker();
    let export = checker.try_get_member_in_module_exports(name.text(), module);
    if export.is_nil() {
        return;
    }
    let file = file_of_module(module);
    let target = namespace_of(checker, export, file, from, local.text());
    if target.is_reexport && !ctx.options.follows_named_reexports() {
        return;
    }
    if target.from.is_empty() {
        ctx.report_node(element, diag::X_0_is_imported_by_name_from_1_but_namespaceImportPackages_expects_a_namespace_import_of_the_module_that_declares_0_effect_preferNamespaceImport, &[name.text(), from]);
        return;
    }
    let keyword = if is_type_only || element.is_type_only() {
        "import type"
    } else {
        "import"
    };
    let new = format!("{keyword} * as {} from \"{}\"", target.name, target.from);
    ctx.report_node(element, diag::X_0_is_imported_by_name_from_1_but_namespaceImportPackages_expects_a_namespace_import_Use_2_instead_effect_preferNamespaceImport, &[name.text(), from, &new]);
}

/// The import `import * as name from "from"` in the place of the import of one name.
struct Namespace {
    name: String,
    /// Empty when the module that declares the name has no public name.
    from: String,
    /// The module only passes the name on.
    is_reexport: bool,
}

/// `from` is the module with the file `file`, and `export` is one of its exports.
// Go: namespaceImportTarget
fn namespace_of(
    checker: &mut Checker,
    export: SymbolId,
    file: Node,
    from: &str,
    local: &str,
) -> Namespace {
    let namespace = |name: &str, from: &str, is_reexport| Namespace {
        name: name.to_string(),
        from: from.to_string(),
        is_reexport,
    };
    let is_here =
        |declaration: Node| declaration.is_some() && get_source_file_of_node(declaration) == file;
    let declarations = export.declarations();
    if !export.flags().intersects(SymbolFlags::ALIAS) {
        if declarations.iter().any(|&declaration| is_here(declaration)) {
            return namespace(infer_namespace_name(from), from, false);
        }
        return namespace("", "", true);
    }
    let declaration = declarations.at(0);
    if !is_here(declaration) {
        return namespace("", "", true);
    }
    match declaration.kind() {
        // `export * as X from "./X"`
        SyntaxKind::NamespaceExport => {
            return namespace(local, &public_name(declaration.parent(), from), false);
        }
        // `export { x } from "./X"`
        SyntaxKind::ExportSpecifier
            if declaration.parent().parent().module_specifier().is_some() =>
        {
            let from = public_name(declaration.parent().parent(), from);
            return namespace(infer_namespace_name(&from), &from, true);
        }
        _ => {}
    }
    // `export { x }` and `export default x` can be for a declaration in the module.
    let aliased = checker.get_immediate_aliased_symbol_exported(export);
    if aliased.is_some() && !aliased.flags().intersects(SymbolFlags::ALIAS) {
        return namespace_of(checker, aliased, file, from, local);
    }
    namespace("", "", true)
}

/// The public name of the module that `export` in the main file of the module
/// `from` takes names of.
// Go: reexportTarget
fn public_name(export: Node, from: &str) -> String {
    let file = get_source_file_of_node(export);
    let target = export.module_specifier();
    if target.kind() != SyntaxKind::StringLiteral || !is_barrel_file(source_file_file_name(file)) {
        return String::new();
    }
    reexport_specifier(from, target.text())
}

// Go: symbolSourceFile
fn file_of_module(module: SymbolId) -> Node {
    let mut declarations = module.declarations().into_iter();
    let file = declarations.find(|declaration| declaration.kind() == SyntaxKind::SourceFile);
    file.unwrap_or_else(|| get_source_file_of_node(module.value_declaration()))
}
