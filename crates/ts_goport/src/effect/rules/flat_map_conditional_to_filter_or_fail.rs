// Go: internal/rules/flat_map_conditional_to_filter_or_fail.go

use super::option_match_to_from_option::is_synchronous_function;
use super::prelude::*;

/// FlatMapConditionalToFilterOrFail suggests using Effect.filterOrFail or
/// Effect.filterOrElse when an Effect.flatMap callback only validates.
pub static FLAT_MAP_CONDITIONAL_TO_FILTER_OR_FAIL: Rule = Rule {
    name: "flatMapConditionalToFilterOrFail",
    default_severity: Severity::Suggestion,
    codes: &[377120],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some(m) = flat_map_conditional(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_0_expresses_this_conditional_validation_more_directly_than_Effect_flatMap_with_an_identity_Effect_succeed_branch_effect_flatMapConditionalToFilterOrFail, &[m.method]);
        }
    }),
};

pub struct Filter {
    pub method: &'static str,
    pub parameter: Node,
    /// The value passes when `predicate` is true, or false when `negated`.
    pub predicate: Node,
    pub negated: bool,
    /// The error, or the effect for a value that does not pass.
    pub otherwise: Node,
}

pub fn flat_map_conditional(tp: &mut TypeParser<'_>, step: Step) -> Option<Filter> {
    if !tp.step_calls(step, 1, member!("flatMap")) {
        return None;
    }
    let callback = tp.parse_returning_dispatch(step.args()[0], false)?;
    let (&[parameter], &[branch]) = (&*callback.params, &*callback.dispatch.branches) else {
        return None;
    };
    let fallback = callback.dispatch.fallback;
    if fallback.is_nil() || branch.value.is_some() || !is_synchronous_function(callback.node) {
        return None;
    }
    let symbol = tp.unassigned_parameter(parameter);
    if symbol.is_nil() {
        return None;
    }
    let passes = is_identity_succeed(tp, branch.result, symbol);
    if passes == is_identity_succeed(tp, fallback, symbol) {
        return None;
    }
    let other = if passes { fallback } else { branch.result };
    let fail = tp.effect_call(other, member!("fail"));
    let (method, otherwise) = if fail.is_some() {
        ("filterOrFail", fail.arguments().at(0))
    } else if tp.is_effect_expression(other) {
        ("filterOrElse", other)
    } else {
        return None;
    };
    Some(Filter {
        method,
        parameter,
        predicate: branch.subject,
        negated: !passes,
        otherwise,
    })
}

fn is_identity_succeed(tp: &mut TypeParser<'_>, node: Node, symbol: SymbolId) -> bool {
    let call = tp.effect_call(node, member!("succeed"));
    tp.refers_to(call.arguments().at(0), symbol)
}
