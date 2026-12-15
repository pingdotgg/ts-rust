//! Port of Effect-TS/tsgo `internal/refactors/wrap_with_pipe.go` and
//! `wrap_with_effect_gen.go`.

use crate::effect::ls::prelude::*;

/// Puts the selected text in `pipe(..)`.
pub static WRAP_WITH_PIPE: Refactor = Refactor {
    kind: "wrapWithPipe",
    run: |ctx| {
        if ctx.span.pos() == ctx.span.end() {
            return;
        }
        let start = ctx.byte_pos_to_lsp_position(ctx.span.pos());
        let end = ctx.byte_pos_to_lsp_position(ctx.span.end());
        ctx.action("Wrap with pipe", &mut |tracker| {
            tracker.insert_text(ctx.source_file, start, "pipe(");
            tracker.insert_text(ctx.source_file, end, ")");
        });
    },
};

/// `Effect.gen(function*() { return yield* effect })`
pub static WRAP_WITH_EFFECT_GEN: Refactor = Refactor {
    kind: "wrapWithEffectGen",
    run: |ctx| {
        let effect = ctx.enclosing().find(|&node| {
            let parent = node.parent();
            let is_name =
                parent.kind() == SyntaxKind::VariableDeclaration && parent.initializer() != node;
            if !is_expression(node) || is_in_heritage_clause(node) || is_name {
                return false;
            }
            let t = ctx.tp.get_type_at_location(node);
            ctx.tp.strict_is_effect_type(t) && ctx.tp.effect_gen_call(node).is_none()
        });
        let Some(effect) = effect else {
            return;
        };
        let sf = ctx.source_file;
        let text = get_source_text_of_node_from_source_file(sf, effect, false);
        let module = find_effect_module_identifier(sf);
        let new = format!("{module}.gen(function*() {{ return yield* {text} }})");
        ctx.action("Wrap with Effect.gen", &mut |tracker| {
            tracker.replace_range_with_text(sf, ctx.lsp_range_of(effect), &new);
        });
    },
};

// Go: refactors/wrap_with_effect_gen.go isInHeritageClause
fn is_in_heritage_clause(node: Node) -> bool {
    let kinds = [
        SyntaxKind::HeritageClause,
        SyntaxKind::ClassDeclaration,
        SyntaxKind::SourceFile,
    ];
    let around = find_ancestor(node.parent(), |node| kinds.contains(&node.kind()));
    around.kind() == SyntaxKind::HeritageClause
}
