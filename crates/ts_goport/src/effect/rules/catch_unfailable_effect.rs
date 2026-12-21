// Go: internal/rules/catch_unfailable_effect.go

use super::prelude::*;

static CATCHES: [ExportMember; 6] = [
    ExportMember::new("catch"),
    ExportMember::new("catchAll"),
    ExportMember::new("catchIf"),
    ExportMember::new("catchSome"),
    ExportMember::new("catchTag"),
    ExportMember::new("catchTags"),
];

pub static CATCH_UNFAILABLE_EFFECT: Rule = Rule {
    name: "catchUnfailableEffect",
    default_severity: Severity::Suggestion,
    codes: &[377009],
    only: None,
    check: Check::Steps(|ctx, step| {
        if ctx.tp.is_one_of_effect(step.callee(), &CATCHES)
            && let Some(effect) = ctx.tp.effect_type(step.input_type())
            && effect.e.flags().intersects(TypeFlags::NEVER)
        {
            ctx.report_node(step.callee(), diag::The_previous_Effect_does_not_fail_so_this_error_handling_branch_will_never_run_effect_catchUnfailableEffect, &[]);
        }
    }),
};
