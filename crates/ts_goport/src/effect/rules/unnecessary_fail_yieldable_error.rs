//! Port of Effect-TS/tsgo `internal/rules/unnecessary_fail_yieldable_error.go`.

use super::prelude::*;


// UnnecessaryFailYieldableError suggests yielding yieldable errors directly
// instead of wrapping with Effect.fail.
pub static UNNECESSARY_FAIL_YIELDABLE_ERROR: Rule = Rule {
    name: "unnecessaryFailYieldableError",
    default_severity: Severity::Suggestion,
    codes: &[377019],
    only: None,
    check: Check::Nodes(&[SyntaxKind::YieldExpression], |ctx, node| {
        if let Some(m) = analyze_unnecessary_fail_yieldable_error(ctx.tp, node) {
        ctx.report_node(m.at, diag::This_yield_Asterisk_Effect_fail_passes_a_yieldable_error_value_yield_Asterisk_represents_that_value_directly_without_wrapping_it_in_Effect_fail_effect_unnecessaryFailYieldableError, &[]);
    }
    }),
};


// UnnecessaryFailYieldableErrorMatch holds the AST nodes needed by both the
// diagnostic rule and the quick-fix for the unnecessaryFailYieldableError pattern.
#[derive(Clone, Debug)]
pub struct UnnecessaryFailYieldableErrorMatch {
    /// Where the rule reports it.
    pub at: Node,
    /// The yield* expression node
    pub yield_node: Node,
    /// The Effect.fail(...) call expression (fix replaces this)
    pub call_node: Node,
    /// The first argument to Effect.fail (the replacement text)
    pub fail_argument: Node,
}

// AnalyzeUnnecessaryFailYieldableError finds all yield* Effect.fail(...) calls
// where the argument is a yieldable error type that can be yielded directly.
pub fn analyze_unnecessary_fail_yieldable_error(
    tp: &mut TypeParser<'_>,
    n: Node,
) -> Option<UnnecessaryFailYieldableErrorMatch> {
            if n.asterisk_token().is_some()
                && n.expression().is_some()
                && n.expression().kind() == SyntaxKind::CallExpression
            {
                let call = n.expression();
                if call.expression().is_some()
                    && tp.is_effect_api(call.expression(), member!("fail"))
                {
                    if !call.arguments().is_empty() {
                        let arg = call.arguments().get(0);
                        let arg_type = tp.get_type_at_location(arg);
                        if arg_type.is_some() && tp.is_of_kind(arg_type, EffectKind::YieldableError) {
                            return Some(UnnecessaryFailYieldableErrorMatch {
                                at: n,
                                yield_node: n,
                                call_node: n.expression(),
                                fail_argument: arg,
                            });
                        }
                    }
                }
            }
    None
}
