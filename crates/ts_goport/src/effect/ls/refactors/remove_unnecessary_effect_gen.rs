//! Port of Effect-TS/tsgo `internal/refactors/remove_unnecessary_effect_gen.go`.

use crate::effect::ls::fixables::unnecessary_effect_gen::keep_only_effect;
use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_effect_gen::unnecessary_effect_gen;

pub static REMOVE_UNNECESSARY_EFFECT_GEN: Refactor = Refactor {
    kind: "removeUnnecessaryEffectGen",
    run: |ctx| {
        for node in ctx.enclosing() {
            let Some(only) = unnecessary_effect_gen(ctx.tp, node) else {
                continue;
            };
            ctx.action("Remove unnecessary Effect.gen", &mut |tracker| {
                let f = tracker.node_factory();
                let module = if only.effect_module.kind() == SyntaxKind::Identifier {
                    f.deep_clone_node(only.effect_module)
                } else {
                    f.new_identifier("Effect")
                };
                keep_only_effect(tracker, node, &only, access(f, module, "asVoid"));
            });
            return;
        }
    },
};
