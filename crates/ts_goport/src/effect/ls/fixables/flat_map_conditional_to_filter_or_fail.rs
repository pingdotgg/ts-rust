//! Port of Effect-TS/tsgo `internal/fixables/flat_map_conditional_to_filter_or_fail.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::flat_map_conditional_to_filter_or_fail::flat_map_conditional;
use crate::effect::rules::option_match_to_from_option::effect_module_expression;

pub static FLAT_MAP_CONDITIONAL_TO_FILTER_OR_FAIL_FIX: Fixable = Fixable {
    error_codes: &[377120],
    fix_ids: &["flatMapConditionalToFilterOrFail_fix"],
    fix: Fix::Steps(|ctx, step| {
        let Some(m) = flat_map_conditional(ctx.tp, step) else {
            return;
        };
        ctx.change_step(step, m.method, &mut |tracker| {
            let module = effect_module_expression(step.callee());
            let callee = tracker.effect_method(module, m.method);
            let f = tracker.node_factory();
            let mut predicate = f.deep_clone_node(m.predicate);
            if m.negated {
                predicate = f.new_prefix_unary_expression(SyntaxKind::ExclamationToken, predicate);
            }
            let function = |body| arrow(f, &[f.deep_clone_node(m.parameter)], body);
            let arguments = [
                function(predicate),
                function(f.deep_clone_node(m.otherwise)),
            ];
            tracker.replace_step(step, callee, &arguments);
        });
    }),
};
