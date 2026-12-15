// Go: internal/rules/all_of_map_to_for_each.go

use super::prelude::*;

/// AllOfMapToForEach suggests using Effect.forEach instead of Effect.all over
/// the effects that Array.map makes.
pub static ALL_OF_MAP_TO_FOR_EACH: Rule = Rule {
    name: "allOfMapToForEach",
    default_severity: Severity::Suggestion,
    codes: &[377113],
    only: None,
    check: Check::File(|ctx| {
        let sf = ctx.source_file;
        let mut found = Vec::new();
        for node in ctx.tp.nodes_of(sf, &[SyntaxKind::CallExpression]) {
            if all_of_map_to_for_each(ctx.tp, node).is_some() {
                found.push(ctx.get_error_range(node.expression()));
            }
        }
        for step in ctx.tp.steps(sf) {
            // `xs.map(f).pipe(Effect.all)`
            if step.index() == 0
                || !step.args().is_empty()
                || !matches!(
                    step.kind(),
                    TransformationKind::Pipe | TransformationKind::Pipeable
                )
                || !ctx.tp.is_effect_api(step.callee(), member!("all"))
            {
                continue;
            }
            let previous = step.flow().transformations()[step.index() as usize - 1].callee();
            let call = previous.parent();
            if call.expression() == previous && mapped_effects(ctx.tp, call).is_some() {
                found.push(ctx.get_error_range(step.callee()));
            }
        }
        crate::gostd::slices::stable_sort_by(&mut found, |a, b| a.pos().cmp(&b.pos()));
        for range in found {
            ctx.report(range, diag::Effect_forEach_expresses_this_effectful_array_mapping_more_directly_than_Effect_all_over_Array_map_effect_allOfMapToForEach, &[]);
        }
    }),
};

/// The call `xs.map(f)` in the call `Effect.all(xs.map(f))` or
/// `Effect.all(xs.map(f), options)`.
pub fn all_of_map_to_for_each(tp: &mut TypeParser<'_>, node: Node) -> Option<Node> {
    let args = node.arguments();
    if args.is_empty()
        || args.len() > 2
        || !tp.is_effect_api(node.expression(), member!("all"))
        || contains_spread_element(&args)
    {
        return None;
    }
    let map = mapped_effects(tp, args[0])?;
    if args.len() == 2 {
        let options = tp.get_type_at_location(args[1]);
        if options.is_some() {
            let mode = tp.checker.get_property_of_type_exported(options, "mode");
            if mode.is_some() {
                return None;
            }
        }
    }
    Some(map)
}

/// The call `xs.map(f)` when `node` is one, `xs` is an array and `f` gives an
/// effect.
fn mapped_effects(tp: &mut TypeParser<'_>, node: Node) -> Option<Node> {
    let map = skip_parentheses(node);
    let args = map.arguments();
    let receiver = module_of(map.expression());
    if args.len() != 1
        || contains_spread_element(&args)
        || receiver.is_nil()
        || map.expression().name().text() != "map"
    {
        return None;
    }
    let t = tp.get_type_at_location(receiver);
    if t.is_nil() || !tp.checker.is_array_type(t) && !tp.checker.is_readonly_array_type(t) {
        return None;
    }
    let result = tp.get_type_at_location(map);
    if result.is_nil() {
        return None;
    }
    let element = tp.checker.get_number_index_type(result);
    tp.effect_type(element).map(|_| map)
}

pub fn contains_spread_element(nodes: &[Node]) -> bool {
    nodes
        .iter()
        .any(|node| node.is_nil() || node.kind() == SyntaxKind::SpreadElement)
}
