// Go: internal/rules/promise_all_in_effect.go

use super::prelude::*;

/// PromiseAllInEffect reports `Promise.all` and `Promise.allSettled` of a list of
/// any length in Effect code: nothing limits how many promises run at once.
pub static PROMISE_ALL_IN_EFFECT: Rule = Rule {
    name: "promiseAllInEffect",
    default_severity: Severity::Off,
    codes: &[377198],
    only: None,
    check: Check::AllSteps(|ctx, step| {
        let Some(method) = promise_of_list(ctx.tp, step) else {
            return;
        };
        let is_v3 = ctx.tp.supported_effect_version() == EffectMajorVersion::V3;
        let replacement = match method {
            "Promise.all" => "Effect.forEach",
            _ if is_v3 => "Effect.all(..., { mode: \"either\" })",
            _ => "Effect.all(..., { mode: \"result\" })",
        };
        ctx.report_node(
            step.callee(),
            diag::X_0_starts_every_promise_at_once_with_no_concurrency_bound_and_they_keep_running_when_the_fiber_is_interrupted_Use_1_with_a_concurrency_option_instead_effect_promiseAllInEffect,
            &[method, replacement],
        );
    }),
};

/// The name of the function when `step` is `Promise.all` or `Promise.allSettled`
/// in Effect code, for a list that can have any length.
fn promise_of_list(tp: &mut TypeParser<'_>, step: Step) -> Option<&'static str> {
    let callee = step.callee();
    if !is_access_expression(callee) {
        return None;
    }
    let name = get_element_or_property_access_name(callee);
    let symbol = tp.reference_symbol_at_node(name);
    if symbol.is_nil() {
        return None;
    }
    let [member, method] = match symbol.name().as_str() {
        "all" => ["all", "Promise.all"],
        "allSettled" => ["allSettled", "Promise.allSettled"],
        _ => return None,
    };
    let promise = tp
        .checker
        .resolve_name_exported("Promise", Node::NIL, SymbolFlags::VALUE, false);
    let object = tp.get_symbol_at_location(skip_parentheses(callee.expression()));
    let found = promise.is_some()
        && tp.resolve_to_global_symbol(object) == promise
        && tp.is_global_member(name, "Promise", member)
        && tp
            .get_effect_context_flags(callee)
            .intersects(EffectContextFlags::IN_EFFECT)
        && is_list_of_any_length(tp, step.input_type());
    found.then_some(method)
}

fn is_list_of_any_length(tp: &mut TypeParser<'_>, t: TypeId) -> bool {
    if t.is_nil() {
        return false;
    }
    let flags = t.flags();
    if flags.intersects(TypeFlags::UNION) {
        let members = tp.unroll_union_members(t);
        return members
            .into_iter()
            .all(|member| is_list_of_any_length(tp, member));
    }
    if flags.intersects(TypeFlags::INTERSECTION) {
        let parts = t.types();
        return !parts
            .iter()
            .any(|&part| tp.checker.is_tuple_type(part) && !tuple_has_any_length(part))
            && parts.iter().any(|&part| is_list_of_any_length(tp, part));
    }
    if flags.intersects(TypeFlags::INSTANTIABLE) {
        let constraint = tp.checker.get_base_constraint_of_type(t);
        return constraint.is_some() && constraint != t && is_list_of_any_length(tp, constraint);
    }
    tp.checker.get_element_type_of_array_type(t).is_some()
        || tp.checker.is_tuple_type(t) && tuple_has_any_length(t)
}

/// The tuple has a part such as `...string[]`.
pub fn tuple_has_any_length(tuple: TypeId) -> bool {
    let mut elements = tuple.target_tuple_type().element_infos().into_iter();
    elements.any(|element| element.flags().intersects(ElementFlags::VARIABLE))
}
