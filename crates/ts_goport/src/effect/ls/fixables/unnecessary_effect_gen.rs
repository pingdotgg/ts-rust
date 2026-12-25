//! Port of Effect-TS/tsgo `internal/fixables/unnecessary_effect_gen.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_effect_gen::unnecessary_effect_gen;

pub static UNNECESSARY_EFFECT_GEN_FIX: Fixable = Fixable {
    error_codes: &[377017],
    fix_ids: &["unnecessaryEffectGen_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        if let Some(only) = unnecessary_effect_gen(ctx.tp, node).filter(|_| ctx.touches(node)) {
            let same_value = only.gives_same_value(ctx.tp);
            ctx.action("Remove the Effect.gen, and keep the body", &mut |tracker| {
                let as_void = tracker.effect_method(only.effect_module, "asVoid");
                keep_only_effect(tracker, node, only.effect, same_value, as_void);
            });
        }
    }),
};

/// Puts the only effect of the Effect.gen `node` in its place.
pub fn keep_only_effect(
    tracker: &mut Tracker,
    node: Node,
    effect: Node,
    same_value: bool,
    as_void: Node,
) {
    if same_value {
        tracker.keep_part(node, effect);
        return;
    }
    let f = tracker.node_factory();
    let new = call(f, as_void, &[f.deep_clone_node(effect)]);
    tracker.replace_by_new(node, new);
}
