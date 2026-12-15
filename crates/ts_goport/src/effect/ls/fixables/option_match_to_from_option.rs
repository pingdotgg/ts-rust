//! Port of Effect-TS/tsgo `internal/fixables/option_match_to_from_option.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::option_match_to_from_option::{OptionToEffect, options_to_effects};

pub static OPTION_MATCH_TO_FROM_OPTION_FIX: Fixable = Fixable {
    error_codes: &[377118],
    fix_ids: &["optionMatchToFromOption_fix"],
    fix: Fix::File(|ctx| {
        for m in options_to_effects(ctx.tp, ctx.source_file) {
            if m.can_fix
                && ctx.touches(m.at)
                && ctx.action("Replace with Effect.fromOption", &mut |t| {
                    use_from_option(t, m)
                })
            {
                return;
            }
        }
    }),
};

fn use_from_option(tracker: &mut Tracker, m: OptionToEffect) {
    let callee = tracker.effect_method(m.effect_module, "fromOption");
    let f = tracker.node_factory();
    let mut arguments = Vec::new();
    if m.option.is_some() {
        arguments.push(f.deep_clone_node(m.option));
    }
    if !m.default_failure {
        arguments.push(arrow(f, &[], f.deep_clone_node(m.failure)));
    }
    if m.node.is_some() {
        let new = call(f, callee, &arguments);
        tracker.replace_by_new(m.node, new);
    } else {
        tracker.replace_step(m.step, callee, &arguments);
    }
}
