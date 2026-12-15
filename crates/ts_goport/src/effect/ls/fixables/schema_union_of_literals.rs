// Go: internal/fixables/schema_union_of_literals.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::schema_union_of_literals::is_union_of_literals;

pub static SCHEMA_UNION_OF_LITERALS_FIX: Fixable = Fixable {
    error_codes: &[377038],
    fix_ids: &["schemaUnionOfLiterals_fix"],
    fix: Fix::Popped(&[SyntaxKind::CallExpression], |ctx, union| {
        if !is_union_of_literals(ctx.tp, union) || !ctx.touches(union) {
            return;
        }
        ctx.action(
            "Replace with a single Schema.Literal call",
            &mut |tracker| {
                let f = tracker.node_factory();
                let members = union.arguments();
                let values = members.into_iter().flat_map(|member| member.arguments());
                let literal = f.deep_clone_node(members.at(0).expression());
                tracker.replace_by_new(union, call(f, literal, &copies(f, values)));
            },
        );
    }),
};
