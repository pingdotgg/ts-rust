//! Port of Go `transformers/moduletransforms/utilities.go`.

use crate::contentmapper::rewrites_for_import;
use crate::frontend::outputpaths::get_output_extension;
use crate::frontend::tspath;
use crate::prelude::*;

// Go: transformers/moduletransforms/utilities.go:13 isDeclarationNameOfEnumOrNamespace
pub(crate) fn is_declaration_name_of_enum_or_namespace(
    emit_context: &EmitContext,
    node: Node,
) -> bool {
    let original = emit_context.most_original(node);
    if original.is_some() && original.parent().is_some() {
        match original.parent().kind() {
            SyntaxKind::EnumDeclaration | SyntaxKind::ModuleDeclaration => {
                return original == original.parent().name();
            }
            _ => {}
        }
    }
    false
}

// Go: transformers/moduletransforms/utilities.go:23 rewriteModuleSpecifier (ts#64581, ts#65047)
/// A relative module specifier with an output extension: the extension of a
/// content mapper rewrite, else the output extension of its TS extension.
// PORT: Go `caseSensitivity` is `use_case_sensitive_file_names`.
pub(crate) fn rewrite_module_specifier(
    emit_context: &EmitContext,
    node: Node,
    compiler_options: &CompilerOptions,
    rewrites: &[tspath::ExtensionRewrite],
    use_case_sensitive_file_names: bool,
    source_file: Node,
    get_mapper_extension: Option<fn(&str) -> String>,
) -> Node {
    if node.is_nil()
        || !is_string_literal_like(node)
        || !compiler_options
            .rewrite_relative_import_extensions
            .is_true()
    {
        return node;
    }
    let specifier = node.text();
    let rewrites = rewrites_for_import(
        rewrites,
        source_file_file_name(source_file),
        specifier,
        get_mapper_extension
            .as_ref()
            .map(|extension| extension as &dyn Fn(&str) -> String),
        use_case_sensitive_file_names,
    );
    if !tspath::should_rewrite_module_specifier_extension(
        specifier,
        rewrites,
        use_case_sensitive_file_names,
    ) {
        return node;
    }
    // Go `updatedSpecifier, rewritten := specifier.RewriteExtension(...)`;
    // without a rewrite the TS extension gets its output extension.
    let updated_text = tspath::rewrite_module_specifier_extension(
        specifier,
        rewrites,
        use_case_sensitive_file_names,
    )
    .unwrap_or_else(|| {
        tspath::change_extension(
            specifier,
            get_output_extension(specifier, compiler_options.jsx),
        )
    });
    if updated_text != node.text() {
        let f = emit_context.factory();
        let updated = if is_string_literal(node) {
            f.new_string_literal(updated_text, node.token_flags())
        } else {
            f.new_no_substitution_template_literal(updated_text, node.template_flags())
        };
        emit_context.set_original(updated, node);
        emit_context.assign_comment_and_source_map_ranges(updated, node);
        return updated;
    }
    node
}

// Go: transformers/moduletransforms/utilities.go:51 createEmptyImports
pub(crate) fn create_empty_imports(factory: &NodeFactory) -> Node {
    factory.new_export_declaration(
        ModifierList::NIL, /*modifiers*/
        false,             /*isTypeOnly*/
        factory.new_named_exports(factory.new_node_list(&[])),
        Node::NIL, /*moduleSpecifier*/
        Node::NIL, /*attributes*/
    )
}

// Go: transformers/moduletransforms/utilities.go:68 getExternalModuleNameLiteral
/// Get the name of a target module from an import/export declaration as should be written in the emitted output.
/// The emitted output name can be different from the input if:
///  1. The module has a /// <amd-module name="<new name>" />
///  2. --out or --outFile is used, making the name relative to the rootDir
///     3- The containing SourceFile has an entry in renamedDependencies for the import as requested by some module loaders (e.g. System).
///
/// Otherwise, a new StringLiteral node representing the module name will be returned.
// PORT: Go `host any` is always nil and unused, so it is dropped. Go `resolver`
// is a nilable interface, so it is an `Option`.
pub(crate) fn get_external_module_name_literal(
    factory: &NodeFactory,
    import_node: Node, /*ImportDeclaration | ExportDeclaration | ImportEqualsDeclaration | ImportCall*/
    source_file: Node,
    resolver: Option<&dyn EmitResolver>,
    compiler_options: &CompilerOptions,
) -> Node {
    let module_name = get_external_module_name(import_node);
    if module_name.is_some() && is_string_literal(module_name) {
        let mut name =
            try_get_module_name_from_declaration(import_node, factory, resolver, compiler_options);
        if name.is_nil() {
            name = try_rename_external_module(factory, module_name, source_file);
        }
        if name.is_nil() {
            // !!! propagate token flags (will produce new diffs)
            name = factory.new_string_literal(module_name.text(), TokenFlags::NONE);
        }
        return name;
    }
    Node::NIL
}

// Go: transformers/moduletransforms/utilities.go:89 tryGetModuleNameFromFile
/// Get the name of a module as should be written in the emitted output.
/// The emitted output name can be different from the input if:
///  1. The module has a /// <amd-module name="<new name>" />
///  2. --out or --outFile is used, making the name relative to the rootDir
///
/// Otherwise, a new StringLiteral node representing the module name will be returned.
pub(crate) fn try_get_module_name_from_file(
    _factory: &NodeFactory,
    file: Node,
    _options: &CompilerOptions,
) -> Node {
    if file.is_nil() {
        return Node::NIL;
    }
    // !!!
    // if file.moduleName {
    // 	return factory.createStringLiteral(file.moduleName)
    // }
    Node::NIL
}

// Go: transformers/moduletransforms/utilities.go:100 tryGetModuleNameFromDeclaration
pub(crate) fn try_get_module_name_from_declaration(
    declaration: Node, /*ImportEqualsDeclaration | ImportDeclaration | ExportDeclaration | ImportCall*/
    factory: &NodeFactory,
    resolver: Option<&dyn EmitResolver>,
    compiler_options: &CompilerOptions,
) -> Node {
    let Some(resolver) = resolver else {
        return Node::NIL;
    };
    try_get_module_name_from_file(
        factory,
        resolver.get_external_module_file_from_declaration(declaration),
        compiler_options,
    )
}

// Go: transformers/moduletransforms/utilities.go:115 tryRenameExternalModule
/// Some bundlers (SystemJS builder) sometimes want to rename dependencies.
/// Here we check if alternative name was provided for a given moduleName and return it if possible.
pub(crate) fn try_rename_external_module(
    _factory: &NodeFactory,
    _module_name: Node,
    _source_file: Node,
) -> Node {
    // !!!
    Node::NIL
}

// Go: transformers/moduletransforms/utilities.go:120 isFileLevelReservedGeneratedIdentifier
pub(crate) fn is_file_level_reserved_generated_identifier(
    emit_context: &EmitContext,
    name: Node,
) -> bool {
    match emit_context.get_auto_generate_info(name) {
        Some(info) => {
            info.flags.is_file_level()
                && info.flags.is_optimistic()
                && info.flags.is_reserved_in_nested_scopes()
        }
        None => false,
    }
}

// Go: transformers/moduletransforms/utilities.go:131 isSimpleInlineableExpression
/// A simple inlinable expression is an expression which can be copied into multiple locations
/// without risk of repeating any sideeffects and whose value could not possibly change between
/// any such locations
pub(crate) fn is_simple_inlineable_expression(expression: Node) -> bool {
    !is_identifier(expression)
        && crate::transformers::utilities::is_simple_copiable_expression(expression)
}
