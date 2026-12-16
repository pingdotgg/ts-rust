//! Port of Go `transformers/modifiervisitor.go`.

use crate::prelude::*;

// Go: transformers/modifiervisitor.go:21 ExtractModifiers
pub fn extract_modifiers(
    emit_context: &EmitContext,
    modifiers: ModifierList,
    allowed: ModifierFlags,
) -> ModifierList {
    if modifiers.is_nil() {
        return ModifierList::NIL;
    }
    // Go: transformers/modifiervisitor.go:13 modifierVisitor.visit
    let mut visitor = VisitWith {
        factory: emit_context.factory().as_node_factory(),
        visit: &|_, node| {
            let flags = modifier_to_flag(node.kind());
            if flags != ModifierFlags::NONE && !flags.intersects(allowed) {
                return Node::NIL;
            }
            node
        },
    };
    visitor.visit_modifiers(modifiers)
}
