// Go: internal/rules/match_effect_to_match.go

use super::prelude::*;

/// MatchEffectToMatch suggests using Effect.match when both handlers of an
/// Effect.matchEffect only return Effect.succeed.
pub static MATCH_EFFECT_TO_MATCH: Rule = Rule {
    name: "matchEffectToMatch",
    default_severity: Severity::Suggestion,
    codes: &[377125],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some(m) = match_effect_to_match(ctx.tp, step) {
            let old = if m.method == "match" {
                "matchEffect"
            } else {
                "matchCauseEffect"
            };
            ctx.report_node(step.callee(), diag::Effect_0_expresses_this_non_effectful_fold_more_directly_than_Effect_1_with_Effect_succeed_handlers_effect_matchEffectToMatch, &[m.method, old]);
        }
    }),
};

pub fn match_effect_to_match(tp: &mut TypeParser<'_>, step: Step) -> Option<Renamed> {
    let method = if tp.step_calls(step, 1, member!("matchEffect")) {
        "match"
    } else if tp.step_calls(step, 1, member!("matchCauseEffect")) {
        "matchCause"
    } else {
        return None;
    };
    let parts = handler_values(tp, step, [member!("succeed"), member!("succeed")])?;
    Some(Renamed { method, parts })
}

/// What the handlers `onFailure` and `onSuccess` of `step` return, when each is
/// a call of its constructor: the call and its argument.
pub fn handler_values(
    tp: &mut TypeParser<'_>,
    step: Step,
    constructors: [&ExportMember; 2],
) -> Option<[(Node, Node); 2]> {
    let handlers = ["onFailure", "onSuccess"]
        .map(|name| object_literal_property_initializer(step.args()[0], name));
    if handlers.iter().any(|handler| handler.is_nil()) {
        return None;
    }
    let mut values = [(Node::NIL, Node::NIL); 2];
    for i in 0..2 {
        let returned = lazy_expression(handlers[i], LazyExpressionFlags::NONE);
        let flow = tp.longest_piping_flow_at(returned, false)?;
        let last = flow.transformations().len().checked_sub(1)?;
        let constructor = flow.transformations()[last].callee();
        if !tp.is_effect_api(constructor, constructors[i]) {
            return None;
        }
        values[i] = (returned, flow.transformation_input_node(last));
        if values[i].1.is_nil() {
            return None;
        }
    }
    Some(values)
}
