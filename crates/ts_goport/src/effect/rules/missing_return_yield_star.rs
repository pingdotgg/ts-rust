// Go: internal/rules/missing_return_yield_star.go

use super::prelude::*;

pub static MISSING_RETURN_YIELD_STAR: Rule = Rule {
    name: "missingReturnYieldStar",
    default_severity: Severity::Error,
    codes: &[377006],
    only: None,
    check: Check::Nodes(&[SyntaxKind::ExpressionStatement], |ctx, statement| {
        let node = last_yield(ctx.tp, statement);
        if node.is_some() {
            ctx.report_node(node, diag::This_Effect_never_succeeds_using_return_yield_Asterisk_preserves_a_definitive_generator_exit_point_for_type_narrowing_and_tooling_support_effect_missingReturnYieldStar, &[]);
        }
    }),
};

/// The `yield*` in the statement when the Effect never succeeds, so that nothing
/// comes after it. Nil for another statement.
pub fn last_yield(tp: &mut TypeParser<'_>, statement: Node) -> Node {
    let node = skip_outer_expressions(statement.expression(), OuterExpressionKinds::OEK_ALL);
    if node.kind() != SyntaxKind::YieldExpression
        || node.asterisk_token().is_nil()
        || node.expression().is_nil()
        || !tp.can_yield_effect(statement)
    {
        return Node::NIL;
    }
    let t = tp.get_type_at_location(node.expression());
    let effect = tp.effect_yieldable_type(t);
    let is_last = effect.is_some_and(|effect| effect.a.flags().intersects(TypeFlags::NEVER));
    if is_last { node } else { Node::NIL }
}
