//! Go `binder/referenceresolver.go`.
//!
//! PORT: Go `ReferenceResolver` is an interface with one implementation, a
//! struct of hooks and options. Here it is a trait: a method in place of each
//! hook, whose default is what Go does without the hook. The checker is one
//! resolver (JS emit with types), and the symbols of the binder are the other
//! one (`BinderSymbols`, see `transformers::reference_resolver`).

use crate::prelude::*;

// Go: binder/referenceresolver.go:10 ReferenceResolver
pub trait ReferenceResolver: NameResolver + Sized {
    // Go: binder/referenceresolver.go:44 getResolvedSymbol
    fn known_symbol(&mut self, _node: Node) -> SymbolId {
        SymbolId::NIL
    }

    // Go: binder/referenceresolver.go:53 getMergedSymbol
    fn merged_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        symbol
    }

    // Go: binder/referenceresolver.go:63 getParentOfSymbol
    fn parent_of_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        symbol.parent()
    }

    // Go: binder/referenceresolver.go:107 isTypeOnlyAliasDeclaration
    fn is_type_only_alias_declaration(&mut self, symbol: SymbolId) -> bool {
        let mut node = get_declaration_of_alias_symbol(symbol);
        while node.is_some() {
            match node.kind() {
                SyntaxKind::ImportEqualsDeclaration | SyntaxKind::ExportDeclaration => {
                    return node.is_type_only();
                }
                SyntaxKind::ImportClause
                | SyntaxKind::ImportSpecifier
                | SyntaxKind::ExportSpecifier => {
                    if node.is_type_only() {
                        return true;
                    }
                    node = node.parent();
                    continue;
                }
                SyntaxKind::NamedImports | SyntaxKind::NamedExports => {
                    node = node.parent();
                    continue;
                }
                _ => {}
            }
            break;
        }
        false
    }

    // Go: binder/referenceresolver.go:138 getExportSymbolOfValueSymbolIfExported
    fn export_symbol_of_value_symbol_if_exported(&mut self, symbol: SymbolId) -> SymbolId {
        if symbol.flags().intersects(SymbolFlags::EXPORT_VALUE) && symbol.export_symbol().is_some()
        {
            return symbol.export_symbol();
        }
        symbol
    }

    // Go: binder/referenceresolver.go:240 GetElementAccessExpressionName
    fn get_element_access_expression_name(&mut self, _expression: Node) -> String {
        String::new()
    }

    // Go: binder/referenceresolver.go:83 getReferencedValueSymbol
    fn get_referenced_value_symbol(
        &mut self,
        reference: Node,
        start_in_declaration_container: bool,
    ) -> SymbolId {
        let resolved_symbol = self.known_symbol(reference);
        if resolved_symbol.is_some() {
            return resolved_symbol;
        }

        let mut location = reference;
        if start_in_declaration_container
            && reference.parent().is_some()
            && is_declaration(reference.parent())
            && reference.parent().name() == reference
        {
            location = get_declaration_container(reference.parent());
        }

        resolve(
            self,
            location,
            reference.text_name(),
            SymbolFlags::EXPORT_VALUE | SymbolFlags::VALUE | SymbolFlags::ALIAS,
            None,  /*nameNotFoundMessage*/
            false, /*isUse*/
            false, /*excludeGlobals*/
            Lookup::Name,
        )
    }

    // Go: binder/referenceresolver.go:151 GetReferencedExportContainer
    fn get_referenced_export_container(&mut self, node: Node, prefix_locals: bool) -> Node /*SourceFile|ModuleDeclaration|EnumDeclaration*/
    {
        // When resolving the export for the name of a module or enum
        // declaration, we need to start resolution at the declaration's container.
        // Otherwise, we could incorrectly resolve the export as the
        // declaration if it contains an exported member with the same name.
        let start_in_declaration_container = node.parent().is_some()
            && (node.parent().kind() == SyntaxKind::ModuleDeclaration
                || node.parent().kind() == SyntaxKind::EnumDeclaration)
            && node == node.parent().name();
        let mut symbol = self.get_referenced_value_symbol(node, start_in_declaration_container);
        if symbol.is_some() {
            if symbol.flags().intersects(SymbolFlags::EXPORT_VALUE) {
                // If we reference an exported entity within the same module declaration, then whether
                // we prefix depends on the kind of entity. SymbolFlags.ExportHasLocal encompasses all the
                // kinds that we do NOT prefix.
                let export_symbol = symbol.export_symbol();
                let export_symbol = self.merged_symbol(export_symbol);
                let export_flags = export_symbol.flags();
                if !prefix_locals
                    && export_flags.intersects(SymbolFlags::EXPORT_HAS_LOCAL)
                    && !export_flags.intersects(SymbolFlags::VARIABLE)
                {
                    return Node::NIL;
                }
                symbol = export_symbol;
            }
            let parent_symbol = self.parent_of_symbol(symbol);
            if parent_symbol.is_some() {
                let parent_value_declaration = parent_symbol.value_declaration();
                if parent_symbol.flags().intersects(SymbolFlags::VALUE_MODULE)
                    && parent_value_declaration.is_some()
                    && parent_value_declaration.kind() == SyntaxKind::SourceFile
                {
                    let symbol_file = parent_value_declaration;
                    let reference_file = get_source_file_of_node(node);
                    // If `node` accesses an export and that export isn't in the same file, then symbol is a namespace export, so return nil.
                    let symbol_is_umd_export = symbol_file != reference_file;
                    if symbol_is_umd_export {
                        return Node::NIL;
                    }
                    return symbol_file;
                }
                let is_matching_container = |n: Node| -> bool {
                    (n.kind() == SyntaxKind::ModuleDeclaration
                        || n.kind() == SyntaxKind::EnumDeclaration)
                        && self.symbol_of_declaration(n) == parent_symbol
                };
                return find_ancestor(node.parent(), is_matching_container);
            }
        }

        Node::NIL
    }

    // Go: binder/referenceresolver.go:190 GetReferencedImportDeclaration
    fn get_referenced_import_declaration(&mut self, node: Node) -> Node {
        let symbol =
            self.get_referenced_value_symbol(node, false /*startInDeclarationContainer*/);
        if symbol.is_some() {
            // We should only get the declaration of an alias if there isn't a local value
            // declaration for the symbol
            if is_non_local_alias(symbol, SymbolFlags::VALUE /*excludes*/)
                && !self.is_type_only_alias_declaration(symbol)
            {
                return get_declaration_of_alias_symbol(symbol);
            }
        }

        Node::NIL
    }

    // Go: binder/referenceresolver.go:202 GetReferencedValueDeclaration
    fn get_referenced_value_declaration(&mut self, node: Node) -> Node {
        let symbol =
            self.get_referenced_value_symbol(node, false /*startInDeclarationContainer*/);
        if symbol.is_some() {
            let symbol = self.export_symbol_of_value_symbol_if_exported(symbol);
            return symbol.value_declaration();
        }
        Node::NIL
    }

    // Go: binder/referenceresolver.go:209 GetReferencedValueDeclarations
    fn get_referenced_value_declarations(&mut self, node: Node) -> Vec<Node> {
        let mut declarations = Vec::new();
        let symbol =
            self.get_referenced_value_symbol(node, false /*startInDeclarationContainer*/);
        if symbol.is_some() {
            let symbol = self.export_symbol_of_value_symbol_if_exported(symbol);
            for &declaration in &symbol.declarations() {
                match declaration.kind() {
                    SyntaxKind::VariableDeclaration
                    | SyntaxKind::Parameter
                    | SyntaxKind::BindingElement
                    | SyntaxKind::PropertyDeclaration
                    | SyntaxKind::PropertyAssignment
                    | SyntaxKind::ShorthandPropertyAssignment
                    | SyntaxKind::EnumMember
                    | SyntaxKind::ObjectLiteralExpression
                    | SyntaxKind::FunctionDeclaration
                    | SyntaxKind::FunctionExpression
                    | SyntaxKind::ArrowFunction
                    | SyntaxKind::ClassDeclaration
                    | SyntaxKind::ClassExpression
                    | SyntaxKind::EnumDeclaration
                    | SyntaxKind::MethodDeclaration
                    | SyntaxKind::GetAccessor
                    | SyntaxKind::SetAccessor
                    | SyntaxKind::ModuleDeclaration => declarations.push(declaration),
                    _ => {}
                }
            }
        }
        declarations
    }

    // Go: binder/referenceresolver.go:251 GetReferencedMemberValueDeclaration
    fn get_referenced_member_value_declaration(&mut self, node: Node) -> Node {
        // member references are `this.something` or `this[something]`, so should always simply have a resolved symbol
        let mut s = self.known_symbol(node);
        if s.is_nil() && node.symbol().is_some() {
            // might be a declaration instead of a ref, get the merged declaration symbol
            s = self.merged_symbol(node.symbol());
        }
        if s.is_nil() {
            return Node::NIL;
        }
        let s = self.export_symbol_of_value_symbol_if_exported(s);
        s.value_declaration()
    }
}

impl ReferenceResolver for BinderSymbols {}

// Go: checker/emitresolver.go:532 getReferenceResolver
impl ReferenceResolver for Checker {
    fn known_symbol(&mut self, node: Node) -> SymbolId {
        self.get_resolved_symbol_or_nil(node)
    }

    fn merged_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        self.get_merged_symbol(symbol)
    }

    fn parent_of_symbol(&mut self, symbol: SymbolId) -> SymbolId {
        self.get_parent_of_symbol(symbol)
    }

    fn is_type_only_alias_declaration(&mut self, symbol: SymbolId) -> bool {
        self.get_type_only_alias_declaration_ex(symbol, SymbolFlags::VALUE)
            .is_some()
    }

    fn export_symbol_of_value_symbol_if_exported(&mut self, symbol: SymbolId) -> SymbolId {
        self.get_export_symbol_of_value_symbol_if_exported(symbol)
    }

    fn get_element_access_expression_name(&mut self, expression: Node) -> String {
        match self.try_get_element_access_expression_name(expression) {
            (name, true) => name.into_owned(),
            _ => String::new(),
        }
    }
}

// Go: binder/referenceresolver.go:134 getDeclarationOfAliasSymbol
fn get_declaration_of_alias_symbol(symbol: SymbolId) -> Node {
    symbol
        .declarations()
        .iter()
        .rev()
        .copied()
        .find(|&d| is_alias_symbol_declaration(d))
        .unwrap_or(Node::NIL)
}
