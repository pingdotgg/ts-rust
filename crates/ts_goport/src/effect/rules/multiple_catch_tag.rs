// Go: internal/rules/multiple_catch_tag.go

use super::prelude::*;

pub static MULTIPLE_CATCH_TAG: Rule = Rule {
    name: "multipleCatchTag",
    default_severity: Severity::Suggestion,
    codes: &[377092],
    only: None,
    check: Check::File(|ctx| {
        for flow in ctx.tp.piping_flows(ctx.source_file, true) {
            let mut chain: Vec<Node> = Vec::new();
            // The tags of the errors that the handlers of the chain add.
            let mut added: Vec<TypeId> = Vec::new();
            for step in flow.transformations() {
                let caught = caught_tag(ctx.tp, step);
                let is_next = caught.is_some_and(|(tag, _)| {
                    let checker = &mut *ctx.tp.checker;
                    !added.iter().any(|&other| {
                        checker.is_type_assignable_to(tag, other)
                            && checker.is_type_assignable_to(other, tag)
                    })
                });
                if !is_next {
                    report(ctx, &chain);
                    chain.clear();
                    added.clear();
                }
                if let Some((_, error)) = caught {
                    chain.push(step.callee());
                    for member in ctx.tp.unroll_union_members(error) {
                        if !member.flags().intersects(TypeFlags::NEVER) {
                            added.push(ctx.tp.get_type_of_property_by_name(member, "_tag"));
                        }
                    }
                    added.retain(|tag| tag.is_some());
                }
            }
            report(ctx, &chain);
        }
    }),
};

fn report(ctx: &mut RuleContext<'_, '_>, chain: &[Node]) {
    if let [first, others @ ..] = chain
        && !others.is_empty()
    {
        let related = ctx.related_nodes(others, diag::This_catchTag_transformation_is_part_of_a_consecutive_chain_that_can_be_collapsed_into_catchTags_effect_multipleCatchTag);
        let place = ctx.get_error_range(*first);
        ctx.report_related(place, diag::These_0_consecutive_catchTag_transformations_can_be_collapsed_into_a_single_catchTags_call_effect_multipleCatchTag, &[&chain.len().to_string()], related);
    }
}

/// `Effect.catchTag("Tag", handler)`: the type of the tag, and the error of what
/// the handler returns.
fn caught_tag(tp: &mut TypeParser<'_>, step: Step) -> Option<(TypeId, TypeId)> {
    if !tp.is_effect_package_export(step.callee(), member!("catchTag")) || step.args().len() != 2 {
        return None;
    }
    let tag = unwrap_expression(step.args().at(0));
    if !is_string_literal(tag) {
        return None;
    }
    let tag = tp.get_type_at_location(tag);
    let handler = tp.get_type_at_location(step.args().at(1));
    let returned = tp.single_return_type(handler);
    let effect = tp
        .effect_type(returned)
        .or_else(|| tp.stream_type(returned))?;
    (tag.is_some() && effect.e.is_some()).then_some((tag, effect.e))
}
