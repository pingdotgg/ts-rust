// Go: internal/rules/schema_union_of_literals.go

use super::prelude::*;

pub static SCHEMA_UNION_OF_LITERALS: Rule = Rule {
    name: "schemaUnionOfLiterals",
    default_severity: Severity::Off,
    codes: &[377038],
    only: Some(EffectMajorVersion::V3),
    check: Check::Popped(&[SyntaxKind::CallExpression], |ctx, call| {
        if is_union_of_literals(ctx.tp, call) {
            ctx.report_node(call, diag::This_Schema_Union_contains_multiple_Schema_Literal_members_and_can_be_simplified_to_a_single_Schema_Literal_call_effect_schemaUnionOfLiterals, &[]);
        }
    }),
};

/// `Schema.Union(Schema.Literal(..), Schema.Literal(..))`
pub fn is_union_of_literals(tp: &mut TypeParser<'_>, call: Node) -> bool {
    call.arguments().len() >= 2
        && tp.is_schema_api(call.expression(), member!("Union"))
        && call.arguments().into_iter().all(|member| {
            member.kind() == SyntaxKind::CallExpression
                && tp.is_schema_api(member.expression(), member!("Literal"))
        })
}
