// Go: internal/fixables/new_schema_class.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::new_schema_class::has_make;

pub static NEW_SCHEMA_CLASS_FIX: Fixable = Fixable {
    error_codes: &[377094],
    fix_ids: &["newSchemaClass_fix"],
    fix: Fix::Nodes(&[SyntaxKind::NewExpression], |ctx, new| {
        let class = new.expression();
        if has_make(ctx.tp, class) && ctx.touches(class) {
            ctx.action("Replace with .make", &mut |tracker| {
                let f = tracker.node_factory();
                let make = access(f, f.deep_clone_node(class), "make");
                let arguments = copies(f, new.arguments());
                tracker.replace_by_new(new, call(f, make, &arguments));
            });
        }
    }),
};
