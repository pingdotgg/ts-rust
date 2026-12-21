// Go: internal/rules/effect_map_flatten.go

use super::prelude::*;

pub static EFFECT_MAP_FLATTEN: Rule = Rule {
    name: "effectMapFlatten",
    default_severity: Severity::Suggestion,
    codes: &[377086],
    only: None,
    check: Check::File(|ctx| {
        for flow in ctx.tp.piping_flows(ctx.source_file, false) {
            for steps in flow.transformations().windows(2) {
                let (map, flatten) = (steps[0], steps[1]);
                let kinds = [TransformationKind::Pipe, TransformationKind::Pipeable];
                if kinds.contains(&map.kind())
                    && flatten.kind() == map.kind()
                    && !map.args().is_empty()
                    && ctx.tp.is_effect_api(map.callee(), member!("map"))
                    && ctx.tp.step_calls(flatten, 0, member!("flatten"))
                {
                    ctx.report_node(flatten.callee(), diag::Effect_map_Effect_flatten_is_the_same_as_Effect_flatMap_that_expresses_the_same_steps_more_directly_effect_effectMapFlatten, &[]);
                }
            }
        }
    }),
};
