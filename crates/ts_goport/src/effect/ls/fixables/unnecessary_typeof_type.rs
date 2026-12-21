// Go: internal/fixables/unnecessary_typeof_type.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_typeof_type::name_of_same_type;

pub static UNNECESSARY_TYPEOF_TYPE_FIX: Fixable = Fixable {
    error_codes: &[377090],
    fix_ids: &["unnecessaryTypeofType_fix"],
    fix: Fix::Nodes(&[SyntaxKind::TypeQuery], |ctx, query| {
        let name = name_of_same_type(ctx.tp, query);
        if name.is_some() && ctx.touches(query) {
            let description = format!("Replace with '{}'", get_text_of_node(name));
            ctx.action(&description, &mut |tracker| {
                let new = tracker.node_factory().deep_clone_node(name);
                tracker.replace(query, new);
            });
        }
    }),
};
