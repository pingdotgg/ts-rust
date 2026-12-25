// Go: internal/rules/effect_in_void_success.go

use super::prelude::*;

pub static EFFECT_IN_VOID_SUCCESS: Rule = Rule {
    name: "effectInVoidSuccess",
    default_severity: Severity::Warning,
    codes: &[377020],
    only: None,
    check: Check::FileWith(TypeTraits::EFFECT_IN_SUCCESS, |ctx| {
        for (place, expected, real) in typed_places(ctx.tp, ctx.source_file) {
            if expected == real {
                continue;
            }
            let Some(real) = ctx.tp.effect_type(real) else {
                continue;
            };
            let Some(expected) = ctx.tp.effect_type(expected) else {
                continue;
            };
            if !expected.a.flags().intersects(TypeFlags::VOID) {
                continue;
            }
            let lost = ctx.tp.first_effect_of(real.a);
            if lost.is_some() {
                let text = ctx.tp.checker.type_to_string_exported(lost);
                ctx.report_node(place, diag::There_is_a_nested_0_in_the_void_success_channel_beware_that_this_could_lead_to_nested_Effect_Effect_that_won_t_be_executed_effect_effectInVoidSuccess, &[&text]);
            }
        }
    }),
};

// Go: typeparser/expected_and_real_type.go ExpectedAndRealTypes
/// The places where a value goes into a variable, a parameter, a property or a
/// result, with the type that is expected there and the type of the value. The
/// outer places come first.
fn typed_places(tp: &mut TypeParser<'_>, sf: Node) -> Vec<(Node, TypeId, TypeId)> {
    let mut places = Vec::new();
    let mut nodes = vec![sf];
    let mut i = 0;
    while let Some(&node) = nodes.get(i) {
        i += 1;
        // The walk goes into this one node, or into the nodes in `inside`.
        let mut next = Node::NIL;
        let mut inside = node;
        match node.kind() {
            SyntaxKind::VariableDeclaration if node.initializer().is_some() => {
                next = node.initializer();
                let expected = tp.get_type_at_location(node.name());
                places.push((node.name(), expected, tp.get_type_at_location(next)));
            }
            SyntaxKind::CallExpression => {
                let signature = tp.checker.get_resolved_signature_exported(node);
                if signature.is_some() {
                    let arguments = node.arguments().into_iter();
                    for (&parameter, argument) in signature.parameters().iter().zip(arguments) {
                        let expected = tp.checker.get_type_of_symbol_at_location(parameter, node);
                        places.push((argument, expected, tp.get_type_at_location(argument)));
                    }
                }
            }
            SyntaxKind::Identifier
            | SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral => {
                let expected = type_of_member_name(tp, node);
                if expected.is_some() {
                    places.push((node, expected, tp.get_type_at_location(node)));
                }
            }
            SyntaxKind::BinaryExpression
                if node.operator_token().kind() == SyntaxKind::EqualsToken =>
            {
                next = node.right();
                let expected = tp.get_type_at_location(node.left());
                places.push((node.left(), expected, tp.get_type_at_location(next)));
            }
            SyntaxKind::ReturnStatement if node.expression().is_some() => {
                let function = get_containing_function(node);
                let expected = tp.return_type_of(function, true);
                if expected.is_some() {
                    places.push((node, expected, tp.get_type_at_location(node.expression())));
                }
            }
            SyntaxKind::ArrowFunction if node.body().kind() != SyntaxKind::Block => {
                inside = node.body();
                let expected = if node.type_parameters().is_empty() {
                    tp.checker
                        .get_contextual_type_exported(inside, ContextFlags::NONE)
                } else {
                    tp.return_type_of(node, true)
                };
                if expected.is_some() {
                    places.push((inside, expected, tp.get_type_at_location(inside)));
                }
            }
            SyntaxKind::SatisfiesExpression => {
                next = node.expression();
                let expected = tp.get_type_at_location(node.type_());
                places.push((next, expected, tp.get_type_at_location(next)));
            }
            _ => {}
        }
        if next.is_some() {
            nodes.push(next);
            continue;
        }
        inside.for_each_child(|child| {
            nodes.push(child);
            false
        });
    }
    places
}

/// The type that the object literal around `{ name: value }` has to have for
/// this name.
fn type_of_member_name(tp: &mut TypeParser<'_>, name: Node) -> TypeId {
    let member = name.parent();
    let object = member.parent();
    let kinds = [
        SyntaxKind::PropertyAssignment,
        SyntaxKind::ShorthandPropertyAssignment,
    ];
    if !kinds.contains(&member.kind())
        || member.name() != name
        || object.kind() != SyntaxKind::ObjectLiteralExpression
    {
        return TypeId::NIL;
    }
    let expected = tp
        .checker
        .get_contextual_type_exported(object, ContextFlags::NONE);
    let text = match name.kind() {
        SyntaxKind::Identifier => tp.text_of(name),
        SyntaxKind::StringLiteral => name.text(),
        _ => "",
    };
    if text.is_empty() {
        return TypeId::NIL;
    }
    tp.type_of_property(expected, text, name)
}
