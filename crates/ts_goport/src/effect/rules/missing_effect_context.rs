// Go: internal/rules/missing_effect_context.go

use crate::effect::layergraph::*;use super::prelude::*;

/// An Effect needs services that the expected Effect type does not have.
pub static MISSING_EFFECT_CONTEXT: Rule = Rule {
    name: "missingEffectContext",
    default_severity: Severity::Error,
    codes: &[377004],
    only: None,
    check: Check::File(|ctx| {
        for error in ctx.tp.checker.get_relation_errors(ctx.source_file) {
            let found = ctx.tp.effect_type(error.source);
            let expected = ctx.tp.effect_type(error.target);
            let (Some(found), Some(expected)) = (found, expected) else {
                continue;
            };
            let missing = ctx.tp.members_outside(found.r, expected.r);
            if !missing.is_empty() {
                let services = ctx.tp.union_text(&missing);
                let related = providers_of(ctx, error.error_node, &missing);
                ctx.report_related(
                    ctx.get_error_range(error.error_node),
                    diag::This_Effect_requires_a_service_that_is_missing_from_the_expected_Effect_context_Colon_0_effect_missingEffectContext,
                    &[&services],
                    related,
                );
            }
        }
    }),
};

// Go: rules/missing_effect_context.go missingEffectContextRelatedInformation
/// The layers that give a missing service, but only to other layers of the same
/// composition.
fn providers_of(
    ctx: &mut RuleContext<'_, '_>,
    error_node: Node,
    missing: &[TypeId],
) -> Vec<Diagnostic> {
    let sf = ctx.source_file;
    let mut related = Vec::new();
    let Some(provide) = provide_before(ctx.tp, sf, error_node) else {
        return related;
    };
    let layer = provide.args().at(0);
    if layer.is_nil() {
        return related;
    }
    let t = ctx.tp.get_type_at_location(layer);
    let given = ctx.tp.layer_type(t).map_or(TypeId::NIL, |layer| layer.r_out);
    let given = ctx.tp.unroll_union_members(given);
    let options = ExtractLayerGraphOptions {
        follow_symbols_depth: 2,
        ..ExtractLayerGraphOptions::default()
    };
    let graph = extract_layer_graph(ctx.tp, layer, sf, options);
    let layers = extract_outline_graph(ctx.tp, &graph);
    let mut seen: Vec<(String, i32)> = Vec::new();
    for &service in missing {
        if gives(ctx.tp, given, service) {
            continue;
        }
        let name = ctx.tp.checker.type_to_string_exported(service);
        for (_, layer) in layers.nodes() {
            let key = (name.clone(), layer.display_node.pos());
            if gives(ctx.tp, layer.actual_provides, service) && !seen.contains(&key) {
                seen.push(key);
                related.push(ctx.related(
                    layer.display_node,
                    diag::This_layer_provides_the_missing_service_0_effect_missingEffectContext,
                    &[&name],
                ));
            }
        }
    }
    if !related.is_empty() {
        related.insert(0, ctx.related(
            provide.callee(),
            diag::Adjusting_this_layer_composition_could_provide_the_missing_service_effect_missingEffectContext,
            &[],
        ));
    }
    related
}

// Go: rules/missing_effect_context.go findRelatedProvideLocation
/// The last `Effect.provide` before the step of a flow that has the error.
fn provide_before(tp: &mut TypeParser<'_>, sf: Node, error_node: Node) -> Option<Step> {
    let target = skip_parentheses(error_node);
    for flow in tp.piping_flows(sf, true) {
        let (node, steps) = (flow.node(), flow.transformations());
        if node.is_nil() || error_node.pos() < node.pos() || node.end() < error_node.end() {
            continue;
        }
        let failed = steps.iter().position(|step| {
            let callee = skip_parentheses(step.callee());
            callee == target
                || callee.is_some()
                    && callee.pos() == target.pos()
                    && target.end() >= callee.end()
        });
        let before = steps.iter().take(failed.unwrap_or(0)).rev();
        for &step in before {
            if tp.is_effect_api(step.callee(), member!("provide")) {
                return Some(step);
            }
        }
    }
    None
}

/// One of the services is the same type as `wanted`.
fn gives(tp: &mut TypeParser<'_>, services: List<TypeId>, wanted: TypeId) -> bool {
    services.into_iter().any(|service| {
        service == wanted
            || tp.checker.is_type_assignable_to(service, wanted)
                && tp.checker.is_type_assignable_to(wanted, service)
    })
}
