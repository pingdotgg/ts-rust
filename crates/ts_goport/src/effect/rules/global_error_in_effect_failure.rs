//! Port of Effect-TS/tsgo `internal/rules/global_error_in_effect_failure.go`.

use crate::effect::diag;
use crate::effect::etscore::*;
use crate::effect::rule::*;
use crate::effect::typeparser::*;
use crate::prelude::*;

/// GlobalErrorInEffectFailure detects when `new Error(...)` expressions appear inside an Effect
/// context where the failure channel (E type parameter) contains the global Error type.
pub static GLOBAL_ERROR_IN_EFFECT_FAILURE: Rule = Rule {
    name: "globalErrorInEffectFailure",
    default_severity: Severity::Warning,
    codes: &[377023],
    run: run_global_error_in_effect_failure,
};

fn run_global_error_in_effect_failure(ctx: &mut RuleContext<'_, '_>) {
    fn visit(ctx: &mut RuleContext<'_, '_>, n: Node) {
        if n.kind() == SyntaxKind::NewExpression {
            check_global_error_in_effect_failure(ctx, n);
        }
    }

    let sf = ctx.source_file;
    // PERF: Go walks the tree; the node order has the same nodes in the same
    // order.
    for &n in ctx.tp.node_order(sf).nodes() {
        visit(ctx, n);
    }
}

/// checkGlobalErrorInEffectFailure checks a single new expression for the global-error-in-failure pattern.
fn check_global_error_in_effect_failure(
    ctx: &mut RuleContext<'_, '_>,
    node: Node,
) {
    // Get the type of the new expression
    let new_expr_type = ctx.tp.get_type_at_location(node);
    if new_expr_type.is_nil() {
        return;
    }

    // Skip if not a global Error type
    if !ctx.tp.is_global_error_type(new_expr_type) {
        return;
    }

    // Walk up the parent chain to find an enclosing Effect type
    let tp = &mut *ctx.tp;
    let ancestor = find_ancestor_or_quit(node.parent(), |current| {
        let current_type = tp.get_type_at_location(current);
        if current_type.is_nil() {
            return FindAncestorResult::FIND_ANCESTOR_FALSE;
        }

        let Some(effect_type) = tp.effect_type(current_type) else {
            return FindAncestorResult::FIND_ANCESTOR_FALSE;
        };

        // Found an Effect type — check if the failure channel contains global Error
        if tp
            .unroll_union_members(effect_type.e)
            .into_iter()
            .any(|member| tp.is_global_error_type(member))
        {
            return FindAncestorResult::FIND_ANCESTOR_TRUE;
        }

        // Effect type found but failure channel doesn't contain global Error — stop searching
        FindAncestorResult::FIND_ANCESTOR_QUIT
    });

    if ancestor.is_some() {
        ctx.report_node(node, diag::Global_Error_loses_type_safety_as_untagged_errors_merge_together_in_the_Effect_failure_channel_Consider_using_a_tagged_error_and_optionally_wrapping_the_original_in_a_cause_property_effect_globalErrorInEffectFailure, &[]); return;
    }
}
