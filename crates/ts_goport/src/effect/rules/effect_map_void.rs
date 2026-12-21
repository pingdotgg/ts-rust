// Go: internal/rules/effect_map_void.go

use super::effect_succeed_with_void::is_void_expression;
use super::prelude::*;

/// EffectMapVoid suggests using Effect.asVoid instead of Effect.map with a
/// callback that gives no value.
pub static EFFECT_MAP_VOID: Rule = Rule {
    name: "effectMapVoid",
    default_severity: Severity::Suggestion,
    codes: &[377018],
    only: None,
    check: Check::Steps(|ctx, step| {
        if effect_map_void(ctx.tp, step).is_some() {
            ctx.report_node(step.callee(), diag::This_expression_discards_the_success_value_through_mapping_Effect_asVoid_represents_that_form_directly_effect_effectMapVoid, &[]);
        }
    }),
};

pub fn effect_map_void(tp: &mut TypeParser<'_>, step: Step) -> Option<Replaced> {
    let found = tp.step_calls(step, 1, member!("map")) && is_void_callback(step.args()[0]);
    found.then_some(Replaced {
        method: "asVoid",
        arguments: Default::default(),
    })
}

/// `node` is `() => void 0`, `() => undefined` or a function with no statement.
fn is_void_callback(node: Node) -> bool {
    if let Some(lazy) = parse_lazy_expression(node, LazyExpressionFlags::THUNK) {
        return is_void_expression(lazy.expression);
    }
    matches!(
        node.kind(),
        SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
    ) && node.type_parameters().is_empty()
        && node.parameters().is_empty()
        && node.body().kind() == SyntaxKind::Block
        && node.body().statements().is_empty()
}
