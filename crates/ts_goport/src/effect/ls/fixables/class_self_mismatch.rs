//! Port of Effect-TS/tsgo `internal/fixables/class_self_mismatch.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::class_self_mismatch::wrong_self_type;

pub static CLASS_SELF_MISMATCH_FIX: Fixable = Fixable {
    error_codes: &[377046],
    fix_ids: &["classSelfMismatch_fix"],
    fix: Fix::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let m = wrong_self_type(ctx.tp, class).filter(|(node, _)| ctx.touches(*node));
        let Some((node, actual)) = m else {
            return;
        };
        let name = get_text_of_node(class.name());
        let old = if node.kind() == SyntaxKind::TypeReference {
            node.type_name()
        } else {
            node
        };
        ctx.action(
            &format!("Replace '{actual}' with '{name}'"),
            &mut |tracker| {
                let new = tracker.node_factory().new_identifier(&*name);
                tracker.replace(old, new);
            },
        );
    }),
};
