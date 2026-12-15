// Go: internal/rules/overridden_schema_constructor.go

use super::prelude::*;

/// OverriddenSchemaConstructor detects a constructor in a class that extends a
/// Schema.
pub static OVERRIDDEN_SCHEMA_CONSTRUCTOR: Rule = Rule {
    name: "overriddenSchemaConstructor",
    default_severity: Severity::Error,
    codes: &[377044],
    only: None,
    check: Check::Popped(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let constructor = overridden_constructor(ctx.tp, class);
        if constructor.is_some() {
            ctx.report_node(constructor, diag::This_Schema_subclass_defines_its_own_constructor_For_Schema_classes_constructor_overrides_break_decoding_behavior_for_the_class_shape_Custom_construction_can_be_expressed_through_a_static_new_method_instead_effect_overriddenSchemaConstructor, &[]);
        }
    }),
};

/// The constructor of a class that extends a Schema. Nil when there is none, or
/// when it only calls `super` with its two parameters.
pub fn overridden_constructor(tp: &mut TypeParser<'_>, class: Node) -> Node {
    let extends_schema = get_extends_heritage_clause_elements(class)
        .into_iter()
        .filter(|parent| parent.kind() == SyntaxKind::ExpressionWithTypeArguments)
        .any(|parent| {
            let t = tp.get_type_at_location(parent.expression());
            t.is_some() && tp.is_of_kind(t, EffectKind::Schema)
        });
    if !extends_schema {
        return Node::NIL;
    }
    let mut members = class.members().iter();
    let found = members.find(|&member| {
        member.kind() == SyntaxKind::Constructor && !only_calls_super(member)
    });
    found.unwrap_or(Node::NIL)
}

/// `constructor(a, b) { super(a, b) }`
fn only_calls_super(constructor: Node) -> bool {
    let body = constructor.body();
    if body.kind() != SyntaxKind::Block || body.statements().len() != 1 {
        return false;
    }
    let statement = body.statements().get(0);
    if statement.kind() != SyntaxKind::ExpressionStatement {
        return false;
    }
    let call = statement.expression();
    if call.kind() != SyntaxKind::CallExpression
        || call.expression().kind() != SyntaxKind::SuperKeyword
    {
        return false;
    }
    let (parameters, arguments) = (constructor.parameters(), call.arguments());
    let same = |(parameter, argument): (Node, Node)| {
        parameter.name().kind() == SyntaxKind::Identifier
            && argument.kind() == SyntaxKind::Identifier
            && get_text_of_node(parameter.name()) == get_text_of_node(argument)
    };
    parameters.len() == 2
        && arguments.len() == 2
        && parameters.iter().zip(arguments.iter()).all(same)
}
