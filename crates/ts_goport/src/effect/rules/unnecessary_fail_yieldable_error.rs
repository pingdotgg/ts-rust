// Go: internal/rules/unnecessary_fail_yieldable_error.go

use super::prelude::*;

pub static UNNECESSARY_FAIL_YIELDABLE_ERROR: Rule = Rule {
    name: "unnecessaryFailYieldableError",
    default_severity: Severity::Suggestion,
    codes: &[377019],
    only: None,
    check: Check::Nodes(&[SyntaxKind::YieldExpression], |ctx, node| {
        if yieldable_error(ctx.tp, node).is_some() {
            ctx.report_node(node, diag::This_yield_Asterisk_Effect_fail_passes_a_yieldable_error_value_yield_Asterisk_represents_that_value_directly_without_wrapping_it_in_Effect_fail_effect_unnecessaryFailYieldableError, &[]);
        }
    }),
};

/// The error in `yield* Effect.fail(error)` when `yield* error` is the same.
pub fn yieldable_error(tp: &mut TypeParser<'_>, node: Node) -> Node {
    let call = node.expression();
    if node.asterisk_token().is_nil()
        || call.kind() != SyntaxKind::CallExpression
        || !tp.is_effect_api(call.expression(), member!("fail"))
    {
        return Node::NIL;
    }
    let error = call.arguments().at(0);
    let t = tp.get_type_at_location(error);
    let is_yieldable = t.is_some() && tp.is_of_kind(t, EffectKind::YieldableError);
    if is_yieldable { error } else { Node::NIL }
}
