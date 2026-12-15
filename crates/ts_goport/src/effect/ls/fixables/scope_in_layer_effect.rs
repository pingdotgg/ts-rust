//! Port of Effect-TS/tsgo `internal/fixables/scope_in_layer_effect.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::scope_in_layer_effect::layers_with_scope;

pub static SCOPE_IN_LAYER_EFFECT_SCOPED_FIX: Fixable = Fixable {
    error_codes: &[377031],
    fix_ids: &["scopeInLayerEffect_scoped"],
    fix: Fix::File(|ctx| {
        let sf = ctx.source_file;
        for node in layers_with_scope(ctx.tp, sf) {
            let callee = node.expression();
            if node.kind() == SyntaxKind::CallExpression
                && ctx.touches(node)
                && ctx.action("Use scoped for Layer creation", &mut |tracker| {
                    let f = tracker.node_factory();
                    if method_of(callee).is_some() {
                        tracker.replace(method_of(callee), f.new_identifier("scoped"));
                    } else {
                        let layer = f.new_identifier(find_module_identifier(sf, "Layer"));
                        tracker.replace(callee, access(f, layer, "scoped"));
                    }
                })
            {
                return;
            }
        }
    }),
};
