// Go: internal/rules/missing_layer_context.go

use super::prelude::*;

/// A Layer needs services that the expected Layer type does not have.
pub static MISSING_LAYER_CONTEXT: Rule = Rule {
    name: "missingLayerContext",
    default_severity: Severity::Error,
    codes: &[377034],
    only: None,
    check: Check::File(|ctx| {
        for error in ctx.tp.checker.get_relation_errors(ctx.source_file) {
            let found = ctx.tp.layer_type(error.source);
            let expected = ctx.tp.layer_type(error.target);
            let (Some(found), Some(expected)) = (found, expected) else {
                continue;
            };
            let missing = ctx.tp.members_outside(found.r_in, expected.r_in);
            if !missing.is_empty() {
                let missing = ctx.tp.sorted_by_name(missing);
                let missing = ctx.tp.union_text(&missing);
                ctx.report_node(
                    error.error_node,
                    diag::Missing_0_in_the_expected_Layer_context_effect_missingLayerContext,
                    &[&missing],
                );
            }
        }
    }),
};
