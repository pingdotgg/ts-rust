//! Port of Effect-TS/tsgo `internal/rules/effect_map_flatten.go`.

use super::prelude::*;


/// EffectMapFlatten suggests using Effect.flatMap instead of Effect.map followed
/// by Effect.flatten in piping flows.
pub static EFFECT_MAP_FLATTEN: Rule = Rule {
    name: "effectMapFlatten",
    default_severity: Severity::Suggestion,
    codes: &[377086],
    only: None,
    check: Check::File(run_effect_map_flatten),
};

fn run_effect_map_flatten(ctx: &mut RuleContext<'_, '_>) {
    for m in analyze_effect_map_flatten(ctx.tp, ctx.source_file) {
        ctx.report(m.location, diag::Effect_map_Effect_flatten_is_the_same_as_Effect_flatMap_that_expresses_the_same_steps_more_directly_effect_effectMapFlatten, &[]);
    }
}

#[derive(Clone, Debug)]
pub struct EffectMapFlattenMatch {
    pub source_file: Node,
    pub location: TextRange,
    pub node: Node,
}

/// AnalyzeEffectMapFlatten finds adjacent Effect.map(...), Effect.flatten pairs
/// in pipe/pipeable flows.
pub fn analyze_effect_map_flatten(tp: &mut TypeParser<'_>, sf: Node) -> Vec<EffectMapFlattenMatch> {
    let mut matches = Vec::new();

    let flows = tp.piping_flows(sf, false);
    for flow in flows {
        let is_map: &mut StepPredicate<'_> = &mut |tp, transformation| {
            !transformation.args().is_empty()
                && tp.is_effect_api(transformation.callee(), member!("map"))
        };
        let is_flatten: &mut StepPredicate<'_> = &mut |tp, transformation| {
            transformation.args().is_empty()
                && tp.is_effect_api(
                    transformation.callee(),
                    member!("flatten"),
                )
        };
        let sequences = flow.find_transformation_sequences(tp, &mut [is_map, is_flatten]);
        for sequence in sequences {
            let map_transformation = flow.transformations()[sequence as usize];
            let flatten_transformation = flow.transformations()[sequence as usize + 1];
            if (map_transformation.kind() != TransformationKind::Pipe
                && map_transformation.kind() != TransformationKind::Pipeable)
                || flatten_transformation.kind() != map_transformation.kind()
            {
                continue;
            }

            matches.push(EffectMapFlattenMatch {
                source_file: sf,
                location: get_error_range_for_node(sf, flatten_transformation.callee()),
                node: flatten_transformation.callee(),
            });
        }
    }

    matches
}
