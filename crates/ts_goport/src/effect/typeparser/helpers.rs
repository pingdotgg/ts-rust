// Go: internal/typeparser/helpers.go

use crate::effect::typeparser::*;
use crate::prelude::*;

/// What an alias stands for, or the symbol itself. It can be an alias again: a
/// name that a file exports two times.
pub fn aliased_symbol(c: &mut Checker, symbol: SymbolId) -> SymbolId {
    if symbol.flags().intersects(SymbolFlags::ALIAS) {
        c.get_aliased_symbol(symbol)
    } else {
        symbol
    }
}

impl TypeParser<'_> {
    /// A copy of `text` in the heap of the checker, so plain data can hold it.
    #[must_use]
    pub fn text(&self, text: &str) -> &'static str {
        self.checker.heap.str(text).as_str()
    }

    /// The parts in one text.
    #[must_use]
    pub fn concat(&self, parts: &[&str]) -> &'static str {
        self.text(&parts.concat())
    }

    /// `get_text_of_node`.
    #[must_use]
    pub fn text_of(&self, node: Node) -> &'static str {
        self.text(&get_text_of_node(node))
    }

    /// Go `c.TypeToString(t)`.
    #[must_use]
    pub fn type_text(&mut self, t: TypeId) -> &'static str {
        let text = self.checker.type_to_string_exported(t);
        self.text(&text)
    }

    /// GetTypeOfPropertyByName returns the type of a property by name.
    /// Prefer this when only the property type is needed.
    pub fn get_type_of_property_by_name(&mut self, t: TypeId, name: &str) -> TypeId {
        if t.is_nil() {
            return TypeId::NIL;
        }
        self.checker.get_type_of_property_of_type_exported(t, name)
    }

    /// GetSymbolAtLocation guards meta properties and delete targets.
    /// Meta properties (import.meta, import.defer, new.target) never
    /// reference a symbol rules care about, and the checker debug-asserts (panics)
    /// when asked for `import.defer` used as an import-call callee. Always use
    /// this instead of the raw checker call.
    pub fn get_symbol_at_location(&mut self, node: Node) -> SymbolId {
        if node.is_nil() {
            return SymbolId::NIL;
        }
        if node.kind() == SyntaxKind::MetaProperty {
            return SymbolId::NIL;
        }
        // Symbol lookup can cache an index symbol that makes a later delete check
        // incorrectly require an optional property.
        let parent = node.parent();
        let target = if is_property_access_expression(parent) && parent.name() == node {
            parent
        } else {
            node
        };
        if is_access_expression(target)
            && walk_up_parenthesized_expressions(target.parent()).kind()
                == SyntaxKind::DeleteExpression
        {
            return SymbolId::NIL;
        }
        self.checker.get_symbol_at_location_exported(node)
    }

    /// The symbol at the end of the aliases. Names that are exported two times
    /// can be aliases in a circle, where Go does not end. The port stops after
    /// many steps, at one of these names.
    pub fn resolve_aliased_symbol(&mut self, mut sym: SymbolId) -> SymbolId {
        for _ in 0..100 {
            let target = aliased_symbol(self.checker, sym);
            if target == sym {
                break;
            }
            sym = target;
        }
        sym
    }

    /// ResolveToGlobalSymbol follows aliases and up to two simple variable indirections
    /// so rules can recognize references to the original global symbol.
    pub fn resolve_to_global_symbol(&mut self, sym: SymbolId) -> SymbolId {
        if sym.is_nil() {
            return SymbolId::NIL;
        }

        let mut sym = self.resolve_aliased_symbol(sym);
        let mut depth = 0;
        while depth < 2 && sym.is_some() {
            let value_declaration = sym.value_declaration();
            if value_declaration.is_nil()
                || value_declaration.kind() != SyntaxKind::VariableDeclaration
            {
                break;
            }
            if value_declaration.initializer().is_nil() {
                break;
            }

            let next = self.aliased_symbol_at(value_declaration.initializer());
            if next.is_nil() || next == sym {
                break;
            }

            sym = next;
            depth += 1;
        }

        sym
    }

    /// IsNodeReferenceToGlobalMember reports whether node resolves to a property of
    /// a global value. ReferenceSymbolAtNode follows import and const aliases, and a
    /// literal element access resolves through its key, so callers do not need to
    /// constrain the source expression to property-access syntax merely to
    /// recognize the global API.
    pub fn is_global_member(
        &mut self,
        node: Node,
        global_name: &'static str,
        member_name: &'static str,
    ) -> bool {
        let actual = self.member_at_node(node);
        actual.is_some() && {
            let member = self.global_member(global_name, member_name);
            same_symbol_reference(self.checker, member, actual)
        }
    }

    /// The symbol that `node` refers to, for a test if that is a member of a
    /// global. For `x["name"]` it is the one of the key.
    pub fn member_at_node(&mut self, node: Node) -> SymbolId {
        let mut actual = self.reference_symbol_at_node(node);
        if actual.is_nil() && node.kind() == SyntaxKind::ElementAccessExpression {
            let key = node.argument_expression();
            if is_string_or_numeric_literal_like(key) {
                actual = self.reference_symbol_at_node(key);
            }
        }
        actual
    }

    /// The property `member` of the global value `global`, or nil.
    // PERF: Go asks again for each node, for the type that the global has there. It
    // is another one only at a name of the global itself, which is no member of it.
    pub fn global_member(&mut self, global: &'static str, member: &'static str) -> SymbolId {
        let names = [global, member];
        let mut known = self.links().global_members.iter();
        if let Some(&(_, symbol)) = known.find(|(other, _)| *other == names) {
            return symbol;
        }
        let checker = &mut *self.checker;
        let global = checker.resolve_name_exported(global, Node::NIL, SymbolFlags::VALUE, false);
        let mut symbol = SymbolId::NIL;
        if global.is_some() {
            let t = checker.get_type_of_symbol_at_location(global, Node::NIL);
            symbol = checker.get_property_of_type_exported(t, member);
        }
        self.links().global_members.push((names, symbol));
        symbol
    }
}
