// Go: internal/rules/schema_number.go

use super::prelude::*;

/// SchemaNumber warns that Schema.Number accepts NaN and the infinities.
pub static SCHEMA_NUMBER: Rule = Rule {
    name: "schemaNumber",
    default_severity: Severity::Suggestion,
    codes: &[377098],
    only: Some(EffectMajorVersion::V4),
    check: Check::File(|ctx| {
        // Of each file, as in Go: the checker can report an error for a flow.
        let flows = ctx.tp.piping_flows(ctx.source_file, false);
        for node in ctx.tp.nodes_of(ctx.source_file, NUMBER_REFERENCES) {
            let Some((name, finite)) = schema_number(ctx.tp, flows, node) else {
                continue;
            };
            ctx.report_node(name, diag::This_Schema_number_API_accepts_NaN_Infinity_and_Infinity_Use_0_for_finite_domain_numbers_If_non_finite_values_are_intentional_disable_this_diagnostic_for_that_line_effect_schemaNumber, &[finite]);
        }
    }),
};

pub static NUMBER_REFERENCES: &[SyntaxKind] =
    &[SyntaxKind::PropertyAccessExpression, SyntaxKind::Identifier];

/// The name of a schema that accepts each number, and the schema of the finite
/// ones. `flows`: the ones of the file.
pub fn schema_number(
    tp: &mut TypeParser<'_>,
    flows: List<PipingFlow>,
    node: Node,
) -> Option<(Node, &'static str)> {
    let finite = finite_schema(tp, node)?;
    if node.kind() == SyntaxKind::PropertyAccessExpression {
        return (!has_finite_check(tp, flows, node.name())).then_some((node.name(), finite));
    }
    // The name was found with its property access, or it is in an import.
    let mut outer = node.parent();
    while outer.kind() == SyntaxKind::PropertyAccessExpression {
        if finite_schema(tp, outer).is_some() {
            return None;
        }
        outer = outer.parent();
    }
    let import = find_ancestor(outer, |outer| {
        matches!(
            outer.kind(),
            SyntaxKind::ImportDeclaration | SyntaxKind::ImportEqualsDeclaration
        )
    });
    (import.is_nil() && !has_finite_check(tp, flows, node)).then_some((node, finite))
}

fn finite_schema(tp: &mut TypeParser<'_>, node: Node) -> Option<&'static str> {
    if tp.is_schema_api(node, member!("Number")) {
        Some("Schema.Finite")
    } else if tp.is_schema_api(node, member!("NumberFromString")) {
        Some("Schema.FiniteFromString")
    } else {
        None
    }
}

/// The schema gets `.check(Schema.isFinite())` or the same in a flow.
fn has_finite_check(tp: &mut TypeParser<'_>, flows: List<PipingFlow>, name: Node) -> bool {
    has_finite_method_check(tp, name)
        || flows.iter().any(|flow| {
            let subject = flow.subject_node();
            subject.is_some()
                && subject.pos() <= name.pos()
                && name.end() <= subject.end()
                && flow.transformations().iter().any(|step| {
                    tp.is_schema_api(step.callee(), member!("check"))
                        && has_finite_predicate(tp, &step.args())
                })
        })
}

fn has_finite_method_check(tp: &mut TypeParser<'_>, name: Node) -> bool {
    let mut schema = name;
    if module_of(name.parent()).is_some() && name.parent().name() == name {
        schema = name.parent();
    }
    loop {
        // `schema.method(..)`
        let method = schema.parent();
        let call = method.parent();
        if module_of(method) != schema
            || call.kind() != SyntaxKind::CallExpression
            || call.expression() != method
        {
            return false;
        }
        match method.name().text() {
            "annotate" => schema = call,
            "check" => return has_finite_predicate(tp, &call.arguments()),
            _ => return false,
        }
    }
}

fn has_finite_predicate(tp: &mut TypeParser<'_>, arguments: &[Node]) -> bool {
    arguments.iter().any(|&argument| {
        let callee = call_in(argument).expression();
        tp.is_schema_api(callee, member!("isFinite")) || tp.is_schema_api(callee, member!("isInt"))
    })
}
