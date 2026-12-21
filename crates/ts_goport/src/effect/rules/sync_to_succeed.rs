// Go: internal/rules/sync_to_succeed.go

use super::prelude::*;

pub static SYNC_TO_SUCCEED: Rule = Rule {
    name: "syncToSucceed",
    default_severity: Severity::Suggestion,
    codes: &[377103],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        if constant_thunk(ctx.tp, call).is_some() {
            ctx.report_node(call.expression(), diag::Effect_succeed_expresses_this_constant_value_more_directly_than_Effect_sync_effect_syncToSucceed, &[]);
        }
    }),
};

/// The `() => value` in `Effect.sync(() => value)` when the value is always the
/// same.
pub fn constant_thunk(tp: &mut TypeParser<'_>, call: Node) -> Option<ParsedLazyExpression> {
    if call.arguments().len() != 1 || !tp.is_effect_api(call.expression(), member!("sync")) {
        return None;
    }
    let lazy = parse_lazy_expression(call.arguments().at(0), LazyExpressionFlags::THUNK)?;
    tp.is_expression_value_stable_at_location(lazy.expression, call)
        .then_some(lazy)
}
