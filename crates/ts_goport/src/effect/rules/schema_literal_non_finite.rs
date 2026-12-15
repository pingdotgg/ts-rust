// Go: internal/rules/schema_literal_non_finite.go

use super::prelude::*;

pub static SCHEMA_LITERAL_NON_FINITE: Rule = Rule {
    name: "schemaLiteralNonFinite",
    default_severity: Severity::Error,
    codes: &[377106],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let (callee, argument) = (call.expression(), call.arguments().at(0));
        if argument.is_nil() {
            return;
        }
        let mut values = vec![argument];
        if ctx.tp.is_schema_api(callee, member!("Literals")) {
            values = match argument.kind() {
                SyntaxKind::ArrayLiteralExpression => argument.elements().to_vec(),
                _ => return,
            };
        } else if !ctx.tp.is_schema_api(callee, member!("Literal"))
            && !ctx.tp.is_schema_api(callee, member!("tag"))
        {
            return;
        }
        for value in values {
            let (number, is_number) = ctx.tp.evaluate_constant_number(value, value);
            if is_number && !number.is_finite() {
                let text = get_text_of_node(value);
                ctx.report_node(value, diag::Schema_literal_values_must_be_finite_numbers_0_throws_during_schema_construction_Use_a_finite_literal_or_model_non_finite_values_with_a_refined_Schema_Number_effect_schemaLiteralNonFinite, &[&text]);
            }
        }
    }),
};
