// Go: internal/rules/flat_map_provide_service_to_provide_service_effect.go

use super::prelude::*;

/// FlatMapProvideServiceToProvideServiceEffect suggests using
/// Effect.provideServiceEffect when a callback of Effect.flatMap or Effect.andThen
/// only gives its parameter to Effect.provideService.
pub static FLAT_MAP_PROVIDE_SERVICE_TO_PROVIDE_SERVICE_EFFECT: Rule = Rule {
    name: "flatMapProvideServiceToProvideServiceEffect",
    default_severity: Severity::Suggestion,
    codes: &[377194],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some(method) = provides_result(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_provideServiceEffect_provides_this_service_from_the_acquiring_effect_directly_instead_of_Effect_0_forwarding_its_parameter_to_Effect_provideService_effect_flatMapProvideServiceToProvideServiceEffect, &[method]);
        }
    }),
};

/// The name of the function that `step` calls, when its callback is
/// `(service) => effect.pipe(Effect.provideService(Key, service))`.
fn provides_result(tp: &mut TypeParser<'_>, step: Step) -> Option<&'static str> {
    if is_optional_chain(step.callee()) {
        return None;
    }
    let method = if tp.step_calls(step, 1, member!("flatMap")) {
        "flatMap"
    } else if tp.step_calls(step, 1, member!("andThen")) {
        "andThen"
    } else {
        return None;
    };
    let callback = parse_lazy_expression(step.args()[0], LazyExpressionFlags::NONE)?;
    let &[parameter] = &callback.params[..] else {
        return None;
    };
    if !is_plain_parameter(parameter) {
        return None;
    }
    let symbol = tp.get_symbol_at_location(parameter.name());
    let returned = skip_parentheses(callback.expression);
    let flow = tp.longest_piping_flow_at(returned, false)?;
    let &provide = flow.transformations().last()?;
    if is_optional_chain(provide.callee()) || !tp.step_calls(provide, 2, member!("provideService"))
    {
        return None;
    }
    // The parameter is the service and nothing else, so the effect does not need
    // the callback around it.
    let service = skip_parentheses(provide.args()[1]);
    if !tp.is_name_of(service, symbol)
        || tp.references_to_symbol(returned, symbol) != [service]
        || tp.uses_function_own_bindings(callback.node, returned)
    {
        return None;
    }
    let acquired = joined_effect_type(tp, step.input_type())?;
    joined_effect_type(tp, provide.input_type())?;
    let key = tp.get_type_at_location(provide.args()[0]);
    let mut wanted = tp.service_type(key);
    if wanted.is_none() {
        wanted = tp.context_tag(key);
    }
    if !tp.checker.is_type_assignable_to(acquired.a, wanted?.shape)
        || !provide.type_arguments().is_nil()
    {
        return None;
    }
    // Effect.provideServiceEffect gives the type that the step has now.
    let result = joined_effect_type(tp, step.out_type())?;
    let provided = joined_effect_type(tp, provide.out_type())?;
    let mut is_same = |t: TypeId, parts: &[TypeId]| {
        let expected = match *parts {
            [one] => one,
            _ => tp.checker.get_union_type(parts),
        };
        tp.checker.is_type_identical_to(t, expected)
    };
    (is_same(result.a, &[provided.a])
        && is_same(result.e, &[acquired.e, provided.e])
        && is_same(result.r, &[acquired.r, provided.r]))
    .then_some(method)
}

/// The type arguments of an Effect. For a union of Effects each one is a union.
// Go: rules/flat_map_provide_service_to_provide_service_effect.go joinedStrictEffectChannels
fn joined_effect_type(tp: &mut TypeParser<'_>, t: TypeId) -> Option<Effect> {
    if t.is_nil() || !t.flags().intersects(TypeFlags::UNION) {
        return tp.strict_effect_type(t);
    }
    let members = t.types();
    let effects = members.iter().map(|&member| tp.strict_effect_type(member));
    let effects = effects.collect::<Option<Vec<Effect>>>()?;
    let mut join = |part: fn(&Effect) -> TypeId| {
        let parts: Vec<TypeId> = effects.iter().map(part).collect();
        tp.checker.get_union_type(&parts)
    };
    Some(Effect {
        a: join(|effect| effect.a),
        e: join(|effect| effect.e),
        r: join(|effect| effect.r),
    })
}
