// Go: internal/fixables/multiple_effect_provide.go

use crate::effect::ls::prelude::*;
use crate::effect::rules::multiple_effect_provide::{call_of, provide_chains};

pub static MULTIPLE_EFFECT_PROVIDE_FIX: Fixable = Fixable {
    error_codes: &[377033],
    fix_ids: &["multipleEffectProvide_fix"],
    fix: Fix::File(|ctx| {
        let sf = ctx.source_file;
        for chain in provide_chains(ctx.tp, sf) {
            let (first, last) = (call_of(chain[0]), call_of(chain[chain.len() - 1]));
            if !ctx.touches(first) {
                continue;
            }
            ctx.action("Combine into a single provide", &mut |tracker| {
                let start = get_token_pos_of_node(first, sf, false);
                tracker.delete_range(sf, TextRange::new(start, last.end()));
                let f = tracker.node_factory();
                let effect = match chain[0].module() {
                    module if module.kind() == SyntaxKind::Identifier => module.text(),
                    _ => find_effect_module_identifier(sf),
                };
                let layer = f.new_identifier(find_module_identifier(sf, "Layer"));
                let layers = chain
                    .iter()
                    .map(|step| f.deep_clone_node(step.args().at(0)));
                let layers = call(f, access(f, layer, "mergeAll"), &layers.collect::<Vec<_>>());
                let provide = call(f, access(f, f.new_identifier(effect), "provide"), &[layers]);
                set_parent_in_children(provide);
                tracker.insert_node_at(sf, start, provide, NodeOptions::default());
            });
        }
    }),
};
