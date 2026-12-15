// Go: internal/rules/layer_merge_all_with_dependencies.go

use super::prelude::*;

/// LayerMergeAllWithDependencies detects a layer in Layer.mergeAll that
/// provides what another layer of the same call requires.
pub static LAYER_MERGE_ALL_WITH_DEPENDENCIES: Rule = Rule {
    name: "layerMergeAllWithDependencies",
    default_severity: Severity::Warning,
    codes: &[377035],
    only: None,
    check: Check::Popped(&[SyntaxKind::CallExpression], |ctx, node| {
        for (i, names) in merged_providers(ctx.tp, node) {
            ctx.report_node(node.arguments().get(i), diag::This_layer_provides_0_which_is_required_by_another_layer_in_the_same_Layer_mergeAll_call_Layer_mergeAll_creates_layers_in_parallel_so_dependencies_between_layers_will_not_be_satisfied_Consider_moving_this_layer_into_a_Layer_provideMerge_after_the_Layer_mergeAll_effect_layerMergeAllWithDependencies, &[&names]);
        }
    }),
};

/// The arguments of `Layer.mergeAll(..)` that provide what another argument
/// requires, with the names of these types.
pub fn merged_providers(tp: &mut TypeParser<'_>, node: Node) -> Vec<(usize, String)> {
    let args = node.arguments();
    if args.len() < 2 || !tp.is_layer_api(node.expression(), member!("mergeAll")) {
        return Vec::new();
    }
    let mut required: Vec<(Node, TypeId)> = Vec::new();
    // The last provider of a type counts.
    let mut provided: Vec<(TypeId, Node)> = Vec::new();
    for arg in args {
        let t = tp.get_type_at_location(arg);
        let Some(layer) = tp.layer_type(t) else {
            continue;
        };
        for t in tp.unroll_union_members(layer.r_out) {
            if t.flags().intersects(TypeFlags::NEVER)
                || tp.checker.is_type_assignable_to(t, layer.r_in)
            {
                continue;
            }
            match provided.iter_mut().find(|(other, _)| *other == t) {
                Some(entry) => entry.1 = arg,
                None => provided.push((t, arg)),
            }
        }
        required.push((arg, layer.r_in));
    }
    let mut used: Vec<(Node, TypeId)> = Vec::new();
    for &(consumer, requirements) in &required {
        for &(t, provider) in &provided {
            if provider != consumer && tp.checker.is_type_assignable_to(t, requirements) {
                used.push((provider, t));
            }
        }
    }
    let mut found = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        let mut names: Vec<String> = Vec::new();
        for &(_, t) in used.iter().filter(|(provider, _)| *provider == arg) {
            let name = tp.checker.type_to_string_exported(t);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if !names.is_empty() {
            found.push((i, names.join(", ")));
        }
    }
    found
}
