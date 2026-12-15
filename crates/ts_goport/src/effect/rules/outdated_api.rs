// Go: internal/rules/outdated_api.go

use super::outdated_api_db::MIGRATION_HINTS;
use super::prelude::*;

pub static OUTDATED_API: Rule = Rule {
    name: "outdatedApi",
    default_severity: Severity::Warning,
    codes: &[377052, 377053],
    only: Some(EffectMajorVersion::V4),
    check: Check::File(|ctx| {
        let mut is_outdated = false;
        for node in ctx
            .tp
            .nodes_of(ctx.source_file, &[SyntaxKind::PropertyAccessExpression])
        {
            let (object, name) = (node.expression(), node.name().text());
            let Some(&hint) = MIGRATION_HINTS.get(name) else {
                continue;
            };
            let t = ctx.tp.get_type_at_location(object);
            if t.is_some()
                && ctx
                    .tp
                    .checker
                    .get_property_of_type_exported(t, name)
                    .is_nil()
                && ctx.tp.is_in_module(object, &EFFECT)
            {
                ctx.report_node(node.name(), diag::This_project_targets_Effect_v4_but_this_code_uses_the_Effect_v3_API_0_The_referenced_API_belongs_to_the_v3_surface_rather_than_the_configured_v4_surface_1_effect_outdatedApi, &[name, hint]);
                is_outdated = true;
            }
        }
        if is_outdated {
            ctx.report(TextRange::new(0, 0), diag::This_project_targets_Effect_v4_but_this_code_uses_Effect_v3_APIs_The_referenced_API_belongs_to_the_v3_surface_rather_than_the_configured_v4_surface_effect_outdatedApi, &[]);
        }
    }),
};
