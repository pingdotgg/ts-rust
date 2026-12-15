// Go: internal/rules/catch_all_tag_dispatch_to_catch_tag.go

use super::result_dispatch::{TagHandler, Tagged, tag_handler};
use super::prelude::*;

/// CatchAllTagDispatchToCatchTag suggests using Effect.catchTag or
/// Effect.catchTags when the handler of a catch selects on the `_tag`.
pub static CATCH_ALL_TAG_DISPATCH_TO_CATCH_TAG: Rule = Rule {
    name: "catchAllTagDispatchToCatchTag",
    default_severity: Severity::Suggestion,
    codes: &[377122],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some((method, handler)) = catch_all_tag_dispatch(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Branching_on_0_tag_inside_Effect_1_hand_rolls_tagged_error_dispatch_use_Effect_catchTag_or_Effect_catchTags_which_re_fail_unmatched_errors_automatically_effect_catchAllTagDispatchToCatchTag, &[handler.name, method]);
        }
    }),
};

pub fn catch_all_tag_dispatch(
    tp: &mut TypeParser<'_>,
    step: Step,
) -> Option<(&'static str, TagHandler)> {
    let method = if tp.step_calls(step, 1, member!("catch")) {
        "catch"
    } else if tp.step_calls(step, 1, member!("catchAll")) {
        "catchAll"
    } else {
        return None;
    };
    let mut handler = tag_handler(tp, step.args()[0], Tagged::Error)?;
    for branch in &mut handler.branches {
        if tp.mentions(branch.result, handler.symbol) {
            branch.parameters[1] = handler.name;
        }
    }
    Some((method, handler))
}
