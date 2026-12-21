// Go: internal/rules/multiple_effect_provide.go

use super::prelude::*;

pub static MULTIPLE_EFFECT_PROVIDE: Rule = Rule {
    name: "multipleEffectProvide",
    default_severity: Severity::Warning,
    codes: &[377033],
    only: None,
    check: Check::File(|ctx| {
        for chain in provide_chains(ctx.tp, ctx.source_file) {
            ctx.report_node(call_of(chain[0]), diag::This_expression_chains_multiple_Effect_provide_calls_Providing_Layers_in_multiple_calls_in_a_chain_can_break_service_lifecycle_behavior_compared_with_a_single_combined_provide_with_merged_layers_effect_multipleEffectProvide, &[]);
        }
    }),
};

/// The calls of `Effect.provide` with a layer that come one after the other, for
/// each place with two or more of them.
pub fn provide_chains(tp: &mut TypeParser<'_>, sf: Node) -> Vec<Vec<Step>> {
    let mut chains = Vec::new();
    for flow in tp.piping_flows(sf, true) {
        let mut chain = Vec::new();
        for step in flow.transformations() {
            if provides_layer(tp, step) {
                chain.push(step);
            } else {
                chains.push(std::mem::take(&mut chain));
            }
        }
        chains.push(chain);
    }
    chains.retain(|chain| chain.len() >= 2);
    chains
}

pub fn call_of(step: Step) -> Node {
    find_ancestor_kind(step.callee(), SyntaxKind::CallExpression)
}

fn provides_layer(tp: &mut TypeParser<'_>, step: Step) -> bool {
    if !tp.is_effect_api(step.callee(), member!("provide")) || step.args().is_empty() {
        return false;
    }
    let is_v4 = tp.supported_effect_version() == EffectMajorVersion::V4;
    let mut options = step.args().at(1).properties().into_iter();
    let is_local = options.any(|option| {
        option.kind() == SyntaxKind::PropertyAssignment
            && option.name().kind() == SyntaxKind::Identifier
            && option.name().text() == "local"
            && option.initializer().kind() == SyntaxKind::TrueKeyword
    });
    if is_v4 && is_local {
        return false;
    }
    let layer = tp.get_type_at_location(step.args().at(0));
    tp.layer_type(layer).is_some()
}
