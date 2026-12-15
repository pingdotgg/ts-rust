//! Port of Effect-TS/tsgo `internal/fixables/all_of_map_to_for_each.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::all_of_map_to_for_each::all_of_map_to_for_each;

pub static ALL_OF_MAP_TO_FOR_EACH_FIX: Fixable = Fixable {
    error_codes: &[377113],
    fix_ids: &["allOfMapToForEach_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        let callee = node.expression();
        let Some(map) = all_of_map_to_for_each(ctx.tp, node) else {
            return;
        };
        let has_type_arguments =
            !node.type_arguments().is_empty() || !map.type_arguments().is_empty();
        if has_type_arguments || !ctx.touches(callee) {
            return;
        }
        ctx.action("Replace with Effect.forEach", &mut |tracker| {
            let new_callee = tracker.effect_method(module_of(callee), "forEach");
            let f = tracker.node_factory();
            let mut arguments = vec![map.expression().expression(), map.arguments().get(0)];
            arguments.extend(node.arguments().iter().skip(1));
            let arguments: Vec<_> = arguments.iter().map(|&n| f.deep_clone_node(n)).collect();
            tracker.replace_by_new(node, call(f, new_callee, &arguments));
        });
    }),
};
