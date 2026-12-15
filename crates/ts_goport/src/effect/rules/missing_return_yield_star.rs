//! Port of Effect-TS/tsgo `internal/rules/missing_return_yield_star.go`.

use super::prelude::*;


// Go: rules.MissingReturnYieldStar
/// MissingReturnYieldStar suggests "return yield*" for Effects that never succeed.
pub static MISSING_RETURN_YIELD_STAR: Rule = Rule {
    name: "missingReturnYieldStar",
    default_severity: Severity::Error,
    codes: &[377006],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ExpressionStatement], |ctx, node| {
        if let Some(m) = analyze_missing_return_yield_star(ctx.tp, node) {
        ctx.report_node(m.at, diag::This_Effect_never_succeeds_using_return_yield_Asterisk_preserves_a_definitive_generator_exit_point_for_type_narrowing_and_tooling_support_effect_missingReturnYieldStar, &[]);
    }
    }),
};


// Go: rules.MissingReturnYieldStarMatch
/// MissingReturnYieldStarMatch holds the AST nodes needed by both the diagnostic rule
/// and the quick-fix for the missingReturnYieldStar pattern.
#[derive(Clone)]
pub struct MissingReturnYieldStarMatch {
    /// Where the rule reports it.
    pub at: Node,
    /// The yield* expression node (for diagnostic location)
    pub yield_node: Node,
    /// The expression statement node (for quickfix replacement)
    pub expr_stmt_node: Node,
}

// Go: rules.AnalyzeMissingReturnYieldStar
/// AnalyzeMissingReturnYieldStar finds all yield* expressions inside Effect generators
/// where the yielded Effect never succeeds, suggesting "return yield*" instead.
pub fn analyze_missing_return_yield_star(
    tp: &mut TypeParser<'_>,
    n: Node,
) -> Option<MissingReturnYieldStarMatch> {
        let expr = n.expression();
        let unwrapped = skip_outer_expressions(expr, OuterExpressionKinds::OEK_ALL);
        if unwrapped.is_some() && unwrapped.kind() == SyntaxKind::YieldExpression {
            if unwrapped.asterisk_token().is_some()
                && unwrapped.expression().is_some()
                && should_report_missing_return_yield_star(tp, n, unwrapped, unwrapped.expression())
            {
                return Some(MissingReturnYieldStarMatch {
                    at: unwrapped,
                    yield_node: unwrapped,
                    expr_stmt_node: n,
                });
            }
        }
    None
}


// Go: rules.shouldReportMissingReturnYieldStar
// PORT: Go also returns false for a nil checker; the type parser always has one.
fn should_report_missing_return_yield_star(
    tp: &mut TypeParser<'_>,
    expr_stmt_node: Node,
    yield_node: Node,
    expr: Node,
) -> bool {
    if expr_stmt_node.is_nil() || yield_node.is_nil() || expr.is_nil() {
        return false;
    }

    if !tp
        .get_effect_context_flags(expr_stmt_node)
        .intersects(EffectContextFlags::CAN_YIELD_EFFECT)
    {
        return false;
    }

    let t = tp.get_type_at_location(expr);
    if t.is_nil() {
        return false;
    }
    let Some(effect) = tp.effect_yieldable_type(t) else {
        return false;
    };
    if effect.a.is_nil() {
        return false;
    }
    effect.a.flags().intersects(TypeFlags::NEVER)
}
