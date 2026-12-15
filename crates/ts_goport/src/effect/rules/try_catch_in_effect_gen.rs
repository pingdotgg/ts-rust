// Go: internal/rules/try_catch_in_effect_gen.go

use super::prelude::*;

pub static TRY_CATCH_IN_EFFECT_GEN: Rule = Rule {
    name: "tryCatchInEffectGen",
    default_severity: Severity::Suggestion,
    codes: &[377012],
    only: None,
    check: Check::Nodes(&[SyntaxKind::TryStatement], |ctx, node| {
        if node.catch_clause().is_some() && ctx.tp.can_yield_effect(node) {
            ctx.report_node(node, diag::This_Effect_generator_contains_try_Slashcatch_in_this_context_error_handling_is_expressed_with_Effect_APIs_such_as_Effect_try_Effect_tryPromise_Effect_catch_Effect_catchTag_effect_tryCatchInEffectGen, &[]);
        }
    }),
};
