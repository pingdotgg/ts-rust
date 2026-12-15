// Go: internal/rules/non_object_effect_service_type.go

use super::prelude::*;

/// NonObjectEffectServiceType checks that Effect.Service does not declare a
/// primitive service type.
pub static NON_OBJECT_EFFECT_SERVICE_TYPE: Rule = Rule {
    name: "nonObjectEffectServiceType",
    default_severity: Severity::Error,
    codes: &[377048],
    only: Some(EffectMajorVersion::V3),
    check: Check::Outermost(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        let parent = ctx.tp.class_parent(class, &EFFECT_SERVICE);
        let Some(parent) = parent.filter(|_| class.name().is_some()) else {
            return false;
        };
        let mut found = false;
        if parent.options.kind() == SyntaxKind::ObjectLiteralExpression {
            for property in parent.options.properties() {
                if makes_primitive(ctx.tp, property) {
                    found = true;
                    ctx.report_node(property.name(), diag::Effect_Service_is_declared_with_a_primitive_service_type_Effect_Service_models_object_shaped_services_primitive_values_use_Context_Tag_or_Effect_Tag_directly_effect_nonObjectEffectServiceType, &[]);
                }
            }
        }
        found
    }),
};

/// The property of the options makes a service with a primitive type.
fn makes_primitive(tp: &mut TypeParser<'_>, property: Node) -> bool {
    if property.kind() != SyntaxKind::PropertyAssignment
        || property.name().kind() != SyntaxKind::Identifier
    {
        return false;
    }
    let name = get_text_of_node(property.name());
    if !matches!(&*name, "succeed" | "sync" | "effect" | "scoped") {
        return false;
    }
    let value = tp.get_type_at_location(property.initializer());
    if value.is_nil() {
        return false;
    }
    match &*name {
        "succeed" => is_primitive_type(tp, value),
        "sync" => {
            let made = tp.return_types(value);
            made.into_iter()
                .any(|t| t.is_some() && is_primitive_type(tp, t))
        }
        _ => {
            if let Some(effect) = tp.effect_type(value) {
                return is_primitive_type(tp, effect.a);
            }
            let made = tp.return_types(value);
            made.into_iter().any(|t| {
                let effect = tp.effect_type(t);
                effect.is_some_and(|effect| is_primitive_type(tp, effect.a))
            })
        }
    }
}

fn is_primitive_type(tp: &mut TypeParser<'_>, t: TypeId) -> bool {
    let primitive = TypeFlags::STRING
        | TypeFlags::NUMBER
        | TypeFlags::BOOLEAN
        | TypeFlags::STRING_LITERAL
        | TypeFlags::NUMBER_LITERAL
        | TypeFlags::BOOLEAN_LITERAL
        | TypeFlags::UNDEFINED
        | TypeFlags::NULL;
    tp.unroll_union_members(t)
        .iter()
        .any(|member| member.flags().intersects(primitive))
}
