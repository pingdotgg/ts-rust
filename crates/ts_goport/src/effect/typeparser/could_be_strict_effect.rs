// Go: internal/typeparser/could_be_strict_effect.go

use crate::effect::typeparser::{EFFECT_NAME, TypeParser};
use crate::prelude::*;

impl TypeParser<'_> {
    /// A cheap test before the type of a node is made: false when the declared
    /// type of what it refers to or calls is something else than an Effect.
    // Go: typeparser/could_be_strict_effect.go NodeCouldBeStrictEffect
    pub fn node_could_be_strict_effect(&mut self, node: Node) -> bool {
        let declared = match node.kind() {
            SyntaxKind::CallExpression => {
                let checker = &mut *self.checker;
                let returned = go_recover(|| {
                    let signature = checker.get_resolved_signature_exported(node);
                    if signature.is_nil() {
                        return TypeId::NIL;
                    }
                    checker.get_return_type_of_signature_exported(signature)
                });
                return could_be_effect(returned.unwrap_or(TypeId::NIL), 0);
            }
            SyntaxKind::Identifier | SyntaxKind::PropertyAccessExpression => {
                let symbol = self.reference_symbol_at_node(node);
                if symbol.is_nil() {
                    return true;
                }
                let checker = &mut *self.checker;
                go_recover(|| checker.get_type_of_symbol_exported(symbol))
            }
            _ => return true,
        };
        could_be_effect(declared.unwrap_or(TypeId::NIL), 0)
    }
}

// Go: typeparser/could_be_strict_effect.go couldBeNamed
fn could_be_effect(t: TypeId, depth: i32) -> bool {
    if t.is_nil() {
        return true;
    }
    let flags = t.flags();
    if flags.intersects(TypeFlags::ANY_OR_UNKNOWN) {
        return true;
    }
    if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
        let mut members = t.types().into_iter();
        return depth > 4 || members.any(|member| could_be_effect(member, depth + 1));
    }
    if flags.intersects(TypeFlags::INSTANTIABLE) {
        return true;
    }
    if flags.intersects(TypeFlags::PRIMITIVE | TypeFlags::NEVER) {
        return false;
    }
    if !flags.intersects(TypeFlags::OBJECT) {
        return true;
    }
    let symbol = t.symbol();
    symbol.is_nil() || symbol.name() == EFFECT_NAME
}
