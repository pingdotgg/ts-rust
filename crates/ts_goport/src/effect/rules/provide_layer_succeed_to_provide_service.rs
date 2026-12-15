// Go: internal/rules/provide_layer_succeed_to_provide_service.go

use super::prelude::*;

/// ProvideLayerSucceedToProvideService suggests using Effect.provideService
/// when Effect.provide gets a layer of one service that is made in place.
pub static PROVIDE_LAYER_SUCCEED_TO_PROVIDE_SERVICE: Rule = Rule {
    name: "provideLayerSucceedToProvideService",
    default_severity: Severity::Suggestion,
    codes: &[377124],
    only: Some(EffectMajorVersion::V4),
    check: Check::Steps(|ctx, step| {
        if let Some(m) = provide_layer_succeed_to_provide_service(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_0_provides_this_inline_single_service_layer_directly_effect_provideLayerSucceedToProvideService, &[m.method]);
        }
    }),
};

pub fn provide_layer_succeed_to_provide_service(
    tp: &mut TypeParser<'_>,
    step: Step,
) -> Option<Replaced> {
    if !tp.step_calls(step, 1, member!("provide")) {
        return None;
    }
    // The layer is `Layer.succeed(service)(implementation)`.
    let node = skip_parentheses(step.args()[0]);
    let flow = tp.longest_piping_flow_at(node, false)?;
    let &[layer] = &*flow.transformations() else {
        return None;
    };
    if flow.node() != node
        || flow.subject_node().is_nil()
        || layer.args().len() != 1
        || layer.has_type_arguments()
    {
        return None;
    }
    let method = if tp.is_layer_api(layer.callee(), member!("succeed")) {
        "provideService"
    } else if tp.is_layer_api(layer.callee(), member!("effect")) {
        "provideServiceEffect"
    } else {
        return None;
    };
    let service = layer.args()[0];
    let service_type = tp.get_type_at_location(service);
    let is_service = service_type.is_some()
        && (tp.is_of_kind(service_type, EffectKind::Service)
            || tp.is_of_kind(service_type, EffectKind::Tag));
    is_service.then_some(Replaced {
        method,
        arguments: [service, flow.subject_node()],
    })
}
