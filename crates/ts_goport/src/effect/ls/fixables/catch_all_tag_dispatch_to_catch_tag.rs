//! Port of Effect-TS/tsgo `internal/fixables/catch_all_tag_dispatch_to_catch_tag.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::catch_all_tag_dispatch_to_catch_tag::catch_all_tag_dispatch;
use crate::effect::rules::result_dispatch::TagBranch;

pub static CATCH_ALL_TAG_DISPATCH_TO_CATCH_TAG_FIX: Fixable = Fixable {
    error_codes: &[377122],
    fix_ids: &["catchAllTagDispatchToCatchTag_fix"],
    fix: Fix::Steps(|ctx, step| {
        let Some((_, handler)) = catch_all_tag_dispatch(ctx.tp, step) else {
            return;
        };
        if ctx.touches(step.callee()) && handler.can_fix(ctx.tp) {
            ctx.action(
                "Replace with Effect.catchTag or Effect.catchTags",
                &mut |tracker| {
                    let methods = ["catchTag", "catchTags"];
                    catch_by_tag(tracker, step, methods, Node::NIL, &handler.branches);
                },
            );
        }
    }),
};

/// Lets the step call `methods[0]("A", handler)` for one branch and
/// `methods[1]({ A: handler, .. })` for more. A given `outer_tag` goes first.
pub(super) fn catch_by_tag(
    tracker: &mut Tracker,
    step: Step,
    methods: [&str; 2],
    outer_tag: Node,
    branches: &[TagBranch],
) {
    let method = methods[usize::from(branches.len() > 1)];
    let callee = tracker.effect_method(step.module(), method);
    let f = tracker.node_factory();
    let quoted = |tag| f.new_string_literal(tag, TokenFlags::NONE);
    let handler = |branch: &TagBranch| {
        let names = branch.parameters.iter().filter(|name| !name.is_empty());
        let (nil, none) = (Node::NIL, ModifierList::NIL);
        let parameters: Vec<Node> = names
            .map(|name| {
                let name = f.new_identifier(*name);
                f.new_parameter_declaration(none, nil, name, nil, nil, nil)
            })
            .collect();
        arrow(f, &parameters, f.deep_clone_node(branch.result))
    };
    let mut arguments = Vec::new();
    if outer_tag.is_some() {
        arguments.push(f.deep_clone_node(outer_tag));
    }
    if let [branch] = branches {
        arguments.extend([quoted(branch.tag), handler(branch)]);
    } else {
        let properties: Vec<Node> = branches
            .iter()
            .map(|branch| {
                let is_name =
                    outer_tag.is_nil() && is_identifier_text(branch.tag, LanguageVariant::STANDARD);
                let name = if is_name {
                    f.new_identifier(branch.tag)
                } else {
                    quoted(branch.tag)
                };
                let (nil, none) = (Node::NIL, ModifierList::NIL);
                f.new_property_assignment(none, name, nil, nil, handler(branch))
            })
            .collect();
        let properties = f.new_node_list(&properties);
        arguments.push(f.new_object_literal_expression(properties, false));
    }
    tracker.replace_step(step, callee, &arguments);
}
