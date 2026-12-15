//! Port of Effect-TS/tsgo `internal/fixables/layer_merge_all_with_dependencies.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::layer_merge_all_with_dependencies::merged_providers;

pub static LAYER_MERGE_ALL_WITH_DEPENDENCIES_FIX: Fixable = Fixable {
    error_codes: &[377035],
    fix_ids: &["layerMergeAllWithDependencies_fix"],
    fix: Fix::Popped(&[SyntaxKind::CallExpression], |ctx, node| {
        let (sf, args) = (ctx.source_file, node.arguments());
        let providers = merged_providers(ctx.tp, node);
        let provider = providers.iter().find(|(i, _)| ctx.touches(args.get(*i)));
        let Some(&(i, _)) = provider else {
            return;
        };
        let at_end = ctx.byte_pos_to_lsp_position(node.end());
        ctx.action("Move layer to Layer.provideMerge", &mut |tracker| {
            let range = if i == 0 {
                TextRange::new(args[0].pos(), args[1].pos())
            } else {
                TextRange::new(args[i - 1].end(), args[i].end())
            };
            tracker.delete_range(sf, range);
            let f = tracker.node_factory();
            let layer = module_of(node.expression());
            let layer = if layer.is_nil() {
                f.new_identifier(find_module_identifier(sf, "Layer"))
            } else {
                f.deep_clone_node(layer)
            };
            let provider = f.deep_clone_node(args.get(i));
            let merge = call(f, access(f, layer, "provideMerge"), &[provider]);
            set_parent_in_children(merge);
            let options = NodeOptions {
                prefix: ".pipe(".to_string(),
                ..NodeOptions::default()
            };
            tracker.insert_node_at(sf, node.end(), merge, options);
            tracker.insert_text(sf, at_end, ")");
        });
    }),
};
