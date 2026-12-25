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
            let same_value = only.gives_same_value(ctx.tp);
            ctx.action("Remove unnecessary Effect.gen", &mut |tracker| {
                let as_void = tracker.effect_method(Node::NIL, "asVoid");
                keep_only_effect(tracker, node, only.effect, same_value, as_void);
            });
            return;
        }
    },
};
