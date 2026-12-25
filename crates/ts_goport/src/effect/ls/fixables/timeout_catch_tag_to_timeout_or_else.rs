//! Port of Effect-TS/tsgo `internal/fixables/timeout_catch_tag_to_timeout_or_else.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::timeout_catch_tag_to_timeout_or_else::timeout_with_catch_tag;

pub static TIMEOUT_CATCH_TAG_TO_TIMEOUT_OR_ELSE_FIX: Fixable = Fixable {
    error_codes: &[377127],
    fix_ids: &["timeoutCatchTagToTimeoutOrElse_fix"],
    fix: Fix::Steps(|ctx, timeout| {
        let Some((catch, method)) = timeout_with_catch_tag(ctx.tp, timeout) else {
            return;
        };
        // The new call cannot have them.
        if timeout.has_type_arguments() {
            return;
        }
        ctx.change_step(catch, method, &mut |tracker| {
            let callee = tracker.effect_method(module_of(catch.callee()), method);
            let f = tracker.node_factory();
            let mut argument = f.deep_clone_node(timeout.args()[0]);
            if method == "timeoutOrElse" {
                let mut handler = f.deep_clone_node(catch.args()[1]);
                let old = skip_parentheses(catch.args()[1]);
                if !old.parameters().is_empty() {
                    handler = f.new_arrow_function(
                        ModifierList::NIL,
                        NodeList::NIL,
                        f.new_node_list(&[]),
                        f.deep_clone_node(old.type_()),
                        Node::NIL,
                        f.new_token(SyntaxKind::EqualsGreaterThanToken),
                        f.deep_clone_node(old.body()),
                    );
                }
                let properties = [
                    property(f, "duration", argument),
                    property(f, "orElse", handler),
                ];
                argument = f.new_object_literal_expression(f.new_node_list(&properties), true);
            }
            let new = StepReplacement {
                callee,
                type_arguments: NodeList::NIL,
                arguments: f.new_node_list(&[argument]),
            };
            let (start, end) = (timeout.index() as i32, catch.index() as i32);
            let (sf, flow) = (ctx.source_file, timeout.flow());
            tracker.collapse_piping_flow_transformations(sf, flow, start, end, new);
        });
    }),
};
