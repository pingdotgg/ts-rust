//! Port of Effect-TS/tsgo `internal/fixables/multiple_effect_provide.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::multiple_effect_provide::analyze_multiple_effect_provide;
use crate::ls::change::NodeOptions;

// Go: fixables/multiple_effect_provide.go:15 MultipleEffectProvideFix
pub static MULTIPLE_EFFECT_PROVIDE_FIX: Fixable = Fixable {
    error_codes: &[377033],
    fix_ids: &["multipleEffectProvide_fix"],
    fix: Fix::File(join_provides),
};

// Go: fixables/multiple_effect_provide.go runMultipleEffectProvideFix
fn join_provides(ctx: &mut ActionContext<'_, '_>) {
    let sf = ctx.source_file;
    for m in analyze_multiple_effect_provide(ctx.tp, sf) {
        if !ctx.touches(m.chunk[0]) {
            continue;
        }
        ctx.action("Combine into a single provide", &mut |tracker| {
            let start = get_token_pos_of_node(m.chunk[0], sf, false);
            let end = m.chunk[m.chunk.len() - 1].end();
            tracker.delete_range(sf, TextRange::new(start, end));

            let f = tracker.node_factory();
            let effect = if m.effect_module_node.kind() == SyntaxKind::Identifier {
                f.new_identifier(m.effect_module_node.text())
            } else {
                f.new_identifier(find_effect_module_identifier(sf))
            };
            let layer = f.new_identifier(find_module_identifier(sf, "Layer"));
            let layers = m.layer_args.iter().map(|&layer| f.deep_clone_node(layer));
            let layers = call(f, access(f, layer, "mergeAll"), &layers.collect::<Vec<_>>());
            let provide = call(f, access(f, effect, "provide"), &[layers]);
            set_parent_in_children(provide);
            tracker.insert_node_at(sf, start, provide, NodeOptions::default());
        });
    }
}
