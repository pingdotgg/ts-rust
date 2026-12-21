//! Port of Effect-TS/tsgo `internal/typeparser/api_stability_inheritance.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`).

use crate::effect::typeparser::checker_integration as known;
use crate::effect::typeparser::*;
use crate::prelude::*;

impl ApiStabilitySession {
    // Go: typeparser/api_stability_inheritance.go optionalTaggedBase
    /// Are all public members of a class or interface, and of its base types,
    /// optional members with a tag of their own? Then a type that has them only
    /// from its base types does not expose them. Only a yes is kept.
    pub(super) fn optional_tagged_base(
        &mut self,
        tp: &mut TypeParser<'_>,
        symbol: SymbolId,
    ) -> bool {
        let key = LinkKey::new(Topic::OptionalTagged, symbol, 0);
        if self.table.contains_key(&key) {
            return true;
        }
        let mut pending = vec![symbol];
        let mut seen = Vec::new();
        while let Some(current) = pending.pop() {
            let flags = current.flags();
            if !flags.intersects(SymbolFlags::INTERFACE | SymbolFlags::CLASS)
                || current.declarations().is_empty()
                || !self.consume_work()
            {
                return false;
            }
            if seen.contains(&current) {
                continue;
            }
            seen.push(current);
            let mut bases = List::NIL;
            if flags.intersects(SymbolFlags::CLASS) && symbol_declares_heritage(current) {
                let declared = known::declared_type_of_symbol(tp.checker, current);
                let Some(resolved) = known::base_types(tp.checker, declared) else {
                    return false;
                };
                bases = resolved;
            }
            for declaration in current.declarations() {
                if !is_heritage_declaration(declaration)
                    || !declaration
                        .members()
                        .iter()
                        .all(|member| is_optional_and_tagged(tp.checker, member))
                {
                    return false;
                }
            }
            for declaration in current.declarations() {
                if declaration.kind() == SyntaxKind::InterfaceDeclaration {
                    for node in get_extends_heritage_clause_elements(declaration) {
                        let name = entity_name(node);
                        let mut base = self.symbol_at_type_name_node(tp, name);
                        let mut aliases = Vec::new();
                        while base.flags().intersects(SymbolFlags::ALIAS)
                            && !aliases.contains(&base)
                        {
                            aliases.push(base);
                            base = api_stability_immediate_aliased_symbol(tp.checker, base);
                        }
                        pending.push(base);
                    }
                }
            }
            pending.extend(bases.into_iter().map(TypeId::symbol));
        }
        self.table.insert(key, 1);
        true
    }
}

fn is_optional_and_tagged(c: &mut Checker, member: Node) -> bool {
    symbol_has_only_internal_declarations(c.get_symbol_of_declaration(member))
        || matches!(
            member.kind(),
            SyntaxKind::PropertySignature
                | SyntaxKind::MethodSignature
                | SyntaxKind::PropertyDeclaration
                | SyntaxKind::MethodDeclaration
        ) && has_question_token(member)
            && stability_of_declaration_tag(member).is_some()
}
