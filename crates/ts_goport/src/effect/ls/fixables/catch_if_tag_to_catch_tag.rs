//! Port of Effect-TS/tsgo `internal/fixables/catch_if_tag_to_catch_tag.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_if_tag_to_catch_tag::catch_if_tag_to_catch_tag;

pub static CATCH_IF_TAG_TO_CATCH_TAG_FIX: Fixable = Fixable {
    error_codes: &[377131],
    fix_ids: &["catchIfTagToCatchTag_fix"],
    fix: Fix::Steps(|ctx, step| {
        if let Some(tag) = catch_if_tag_to_catch_tag(ctx.tp, step) {
            ctx.change_step(step, "catchTag", &mut |tracker| {
                let f = tracker.node_factory();
                let tag = f.new_string_literal(tag, TokenFlags::NONE);
                let handler = f.deep_clone_node(step.args()[1]);
                let callee = tracker.effect_method(step.module(), "catchTag");
                tracker.replace_step(step, callee, &[tag, handler]);
            });
        }
    }),
};
