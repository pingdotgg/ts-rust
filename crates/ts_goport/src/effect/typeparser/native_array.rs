//! Port of the parts of Effect-TS/tsgo `internal/typeparser/native_array.go` that
//! the rules ask for.

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    /// `node` is the method `name` of an array of the language, such as `x.push` or
    /// `x["push"]`. Its roots count, so a mapped type can give it another name.
    // Go: typeparser/native_array.go IsNativeArrayMethodReference
    pub fn is_native_array_method(&mut self, node: Node, name: &'static str) -> bool {
        let symbol = match node.kind() {
            SyntaxKind::PropertyAccessExpression => self.get_symbol_at_location(node),
            SyntaxKind::ElementAccessExpression => {
                let key = node.argument_expression();
                if !is_string_literal_like(key) {
                    return false;
                }
                let mut symbol = self.get_symbol_at_location(key);
                if symbol.is_nil() {
                    let object = self.get_type_at_location(node.expression());
                    let object = self.checker.get_non_nullable_type(object);
                    symbol = self
                        .checker
                        .get_property_of_type_exported(object, key.text());
                }
                symbol
            }
            _ => SymbolId::NIL,
        };
        if symbol.is_nil() {
            return false;
        }
        let known = self.array_members_named(name);
        let roots = self.checker.get_root_symbols(symbol);
        roots.into_iter().all(|root| {
            root.name() == name
                && known
                    .iter()
                    .any(|&member| same_symbol_reference(self.checker, root, member))
        })
    }

    /// The members `name` of `Array` and `ReadonlyArray` that only the default
    /// library declares.
    // Go: typeparser/native_array.go getNativeArrayRegistry
    fn array_members_named(&mut self, name: &'static str) -> Vec<SymbolId> {
        let mut found = Vec::new();
        for array in ["Array", "ReadonlyArray"] {
            let symbol =
                self.checker
                    .resolve_name_exported(array, Node::NIL, SymbolFlags::TYPE, false);
            if symbol.is_nil() {
                continue;
            }
            let t = self.checker.get_declared_type_of_symbol_exported(symbol);
            if t.symbol().is_nil() {
                continue;
            }
            let member = self.checker.get_members_of_symbol(t.symbol()).get(name);
            let declarations = member.declarations();
            let is_of_library = declarations.iter().all(|&declaration| {
                let file = get_source_file_of_node(declaration);
                file.is_some() && is_source_file_default_library(&source_file_info(file).path())
            });
            if member.flags().intersects(SymbolFlags::VALUE)
                && !declarations.is_empty()
                && is_of_library
            {
                found.extend(self.checker.get_root_symbols(member));
            }
        }
        found
    }
}
