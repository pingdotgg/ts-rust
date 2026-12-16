// Go: internal/typeparser/could_be_strict_effect.go

use crate::effect::typeparser::{EFFECT_NAME, TypeParser};
use crate::prelude::*;

impl TypeParser<'_> {
    /// A cheap test before the type of a node is made: false when the declared
    /// type of what it refers to or calls is something else than an Effect.
    // Go: typeparser/could_be_strict_effect.go NodeCouldBeStrictEffect
    pub fn node_could_be_strict_effect(&mut self, node: Node) -> bool {
        let declared = match node.kind() {
            SyntaxKind::CallExpression => self.ask_checker(|c| {
                let signature = c.get_resolved_signature_exported(node);
                if signature.is_nil() {
                    return TypeId::NIL;
                }
                c.get_return_type_of_signature_exported(signature)
            }),
            SyntaxKind::Identifier | SyntaxKind::PropertyAccessExpression => {
                let symbol = self.reference_symbol_at_node(node);
                if symbol.is_nil() {
                    return true;
                }
                self.ask_checker(|c| c.get_type_of_symbol_exported(symbol))
            }
            _ => return true,
        };
        could_be_effect(declared, 0)
    }

    /// The type that the checker gives, or nil when it has a panic.
    // The panic leaves the computations of a store open. So there it ends the
    // pass (`Pass::run`), and the program is checked again without a store.
    pub(super) fn ask_checker(&mut self, question: impl FnOnce(&mut Checker) -> TypeId) -> TypeId {
        let checker = &mut *self.checker;
        if checker.has_frames() {
            return question(checker);
        }
        go_recover(|| question(checker)).unwrap_or(TypeId::NIL)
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
