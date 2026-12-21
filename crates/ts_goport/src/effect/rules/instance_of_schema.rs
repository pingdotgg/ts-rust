// Go: internal/rules/instance_of_schema.go

use super::prelude::*;

/// InstanceOfSchema suggests using Schema.is instead of instanceof for Effect
/// Schema types.
pub static INSTANCE_OF_SCHEMA: Rule = Rule {
    name: "instanceOfSchema",
    default_severity: Severity::Off,
    codes: &[377042],
    only: None,
    check: Check::Popped(&[SyntaxKind::BinaryExpression], |ctx, node| {
        if is_instance_of_schema(ctx.tp, node) {
            ctx.report_node(node, diag::This_code_uses_instanceof_with_an_Effect_Schema_type_Schema_is_is_the_schema_aware_runtime_check_for_this_case_effect_instanceOfSchema, &[]);
        }
    }),
};

pub fn is_instance_of_schema(tp: &mut TypeParser<'_>, node: Node) -> bool {
    if !is_instance_of_expression(node) {
        return false;
    }
    let right = tp.get_type_at_location(node.right());
    right.is_some() && tp.is_of_kind(right, EffectKind::Schema)
}
