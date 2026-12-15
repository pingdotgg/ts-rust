//! Port of Effect-TS/tsgo `internal/fixables/effect_fn_iife.go`.

use crate::effect::ls::prelude::*;

// Go: fixables/effect_fn_iife.go:12 EffectFnIifeFix
pub static EFFECT_FN_IIFE_FIX: Fixable = Fixable {
    error_codes: &[377011],
    fix_ids: &["effectFnIife_toEffectGen"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], call_gen),
};

// Go: fixables/effect_fn_iife.go runEffectFnIifeFix
fn call_gen(ctx: &mut ActionContext<'_, '_>, node: Node) {
    let sf = ctx.source_file;
    let Some(result) = ctx.tp.effect_fn_call(node.expression()) else {
        return;
    };
    let generator = result.generator_function();
    if generator.is_nil() || !generator.parameters().is_empty() || !ctx.touches(node) {
        return;
    }
    ctx.action("Convert to Effect.gen", &mut |tracker| {
        let f = tracker.node_factory();
        let effect_gen = tracker.effect_method(result.effect_module(), "gen");
        let mut new = call(f, effect_gen, &[f.deep_clone_node(generator)]);
        if !result.pipe_arguments().is_empty() {
            let steps = result.pipe_arguments().into_iter();
            let steps: Vec<Node> = steps.map(|step| f.deep_clone_node(step)).collect();
            new = call(f, access(f, new, "pipe"), &steps);
        }
        tracker.replace_by_new(node, new);
    });
}
