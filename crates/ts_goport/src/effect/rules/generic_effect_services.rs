// Go: internal/rules/generic_effect_services.go

use super::prelude::*;

pub static GENERIC_EFFECT_SERVICES: Rule = Rule {
    name: "genericEffectServices",
    default_severity: Severity::Warning,
    codes: &[377043],
    only: Some(EffectMajorVersion::V3),
    check: Check::Outermost(&[SyntaxKind::ClassDeclaration], |ctx, class| {
        if class.name().is_nil()
            || class.type_parameter_list().is_nil()
            || class.heritage_clauses().is_nil()
        {
            return false;
        }
        let t = ctx.tp.type_of_name(class.name(), class);
        let is_tag = t.is_some() && ctx.tp.is_of_kind(t, EffectKind::Tag);
        if is_tag {
            ctx.report_node(class.name(), diag::Effect_Services_with_type_parameters_are_not_supported_because_they_cannot_be_properly_discriminated_at_runtime_which_may_cause_unexpected_behavior_effect_genericEffectServices, &[]);
        }
        is_tag
    }),
};
