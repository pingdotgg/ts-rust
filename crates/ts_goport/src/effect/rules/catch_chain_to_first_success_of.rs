// Go: internal/rules/catch_chain_to_first_success_of.go

use super::prelude::*;

pub static CATCH_CHAIN_TO_FIRST_SUCCESS_OF: Rule = Rule {
    name: "catchChainToFirstSuccessOf",
    default_severity: Severity::Suggestion,
    codes: &[377107],
    only: None,
    check: Check::File(|ctx| {
        for flow in ctx.tp.piping_flows(ctx.source_file, true) {
            // The names of the steps, and the errors of their fallbacks.
            let mut chain: Vec<(Node, TypeId)> = Vec::new();
            let (mut input, mut output) = (TypeId::NIL, TypeId::NIL);
            for step in flow.transformations() {
                let error = fallback_error(ctx.tp, step);
                if error.is_some() && chain.is_empty() {
                    input = error_of(ctx.tp, step.input_type());
                }
                let mut next = TypeId::NIL;
                if error.is_some() && input.is_some() {
                    next = error_of(ctx.tp, step.out_type());
                }
                if next.is_some() {
                    output = next;
                    chain.push((step.callee(), error));
                } else {
                    report(ctx, &chain, input, output);
                    chain.clear();
                }
            }
            report(ctx, &chain, input, output);
        }
    }),
};

/// Reports the chain when `Effect.firstSuccessOf` gives the same error.
fn report(ctx: &mut RuleContext<'_, '_>, chain: &[(Node, TypeId)], input: TypeId, output: TypeId) {
    let [others @ .., (last, last_error)] = chain else {
        return;
    };
    let checker = &mut *ctx.tp.checker;
    let mut goes_into = |from: TypeId, to: TypeId| {
        !from.flags().intersects(TypeFlags::ANY) && checker.is_type_assignable_to(from, to)
    };
    if !others.is_empty()
        && goes_into(*last_error, output)
        && goes_into(output, *last_error)
        && goes_into(input, output)
        && others.iter().all(|&(_, error)| goes_into(error, output))
    {
        ctx.report_node(*last, diag::Chained_Effect_catch_fallbacks_that_ignore_the_error_can_be_written_with_Effect_firstSuccessOf_Wrap_each_lazy_fallback_with_Effect_suspend_to_preserve_when_it_is_constructed_effect_catchChainToFirstSuccessOf, &[]);
    }
}

/// The error of the fallback in `Effect.catch(() => fallback)`.
fn fallback_error(tp: &mut TypeParser<'_>, step: Step) -> TypeId {
    if !tp.step_calls(step, 1, member!("catch"))
        || lazy_expression(step.args().at(0), LazyExpressionFlags::THUNK).is_nil()
    {
        return TypeId::NIL;
    }
    let handler = tp.get_type_at_location(step.args().at(0));
    let returned = tp.single_return_type(handler);
    error_of(tp, returned)
}

fn error_of(tp: &mut TypeParser<'_>, t: TypeId) -> TypeId {
    tp.strict_effect_type(t)
        .map_or(TypeId::NIL, |effect| effect.e)
}
