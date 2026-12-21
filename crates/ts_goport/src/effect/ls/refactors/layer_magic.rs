//! Port of Effect-TS/tsgo `internal/refactors/layer_magic.go`.

use crate::effect::layergraph::*;
use crate::effect::ls::prelude::*;
use crate::effect::ls::refactors::effect_gen_to_fn::replace_expression_via_statement;
use crate::gostd::slices::sort_slice;

/// Composes layers. The first step makes `[layers] as any as Layer.Layer<A>`,
/// where the type says what the result must give. The second step makes the
/// composition of it.
pub static LAYER_MAGIC: Refactor = Refactor {
    kind: "layerMagicBuild",
    run: |ctx| {
        let nodes = ctx.enclosing();
        let nodes = nodes.take_while(|node| node.kind() != SyntaxKind::SourceFile);
        let nodes: Vec<Node> = nodes.map(expression_of).collect();
        if !nodes.iter().any(|&node| build(ctx, node)) {
            ctx.kind = "layerMagicPrepare";
            nodes.iter().any(|&node| prepare(ctx, node));
        }
    },
};

/// The value of a variable or a property for its name.
fn expression_of(node: Node) -> Node {
    let parent = node.parent();
    let is_name = node.kind() == SyntaxKind::Identifier
        && matches!(
            parent.kind(),
            SyntaxKind::VariableDeclaration | SyntaxKind::PropertyDeclaration
        )
        && parent.initializer().is_some()
        && parent.name() == node;
    if is_name { parent.initializer() } else { node }
}

/// `layers as any as Layer.Layer<A>`
fn is_prepared(node: Node) -> bool {
    node.kind() == SyntaxKind::AsExpression
        && node.type_().kind() == SyntaxKind::TypeReference
        && node.expression().kind() == SyntaxKind::AsExpression
        && node.expression().type_().kind() == SyntaxKind::AnyKeyword
}

// Go: layer_magic.go extractOutlineGraphForNode
/// The layers of an expression when there is more than one.
fn layers_of(ctx: &mut ActionContext<'_, '_>, node: Node) -> Option<LayerGraph> {
    let options = ExtractLayerGraphOptions {
        array_literal_as_merge: true,
        explode_only_layer_calls: true,
        follow_symbols_depth: 0,
    };
    let graph = extract_layer_graph(ctx.tp, node, ctx.source_file, options);
    let layers = extract_outline_graph(ctx.tp, &graph);
    (layers.node_count() > 1).then_some(layers)
}

/// `layers as any as Layer.Layer<..>` becomes a composition of the layers.
fn build(ctx: &mut ActionContext<'_, '_>, node: Node) -> bool {
    if !is_prepared(node) {
        return false;
    }
    let wanted = ctx.tp.get_type_at_location(node.type_());
    let Some(wanted) = ctx.tp.layer_type(wanted) else {
        return false;
    };
    let Some(layers) = layers_of(ctx, node.expression().expression()) else {
        return false;
    };
    let wanted = ctx.tp.unroll_union_members(wanted.r_out);
    let magic = layer_magic_from_output_types(layers, &wanted);
    if magic.nodes.is_empty() {
        return false;
    }
    let missing = magic.missing_output_types.iter();
    let missing: Vec<String> = missing.map(|&t| ctx.tp.full_name(t)).collect();
    let description = "Compose layers automatically with target output services";
    ctx.action(description, &mut |tracker| {
        let f = tracker.node_factory();
        let module = find_module_identifier(ctx.source_file, "Layer");
        let layer = |method| access(f, f.new_identifier(&*module), method);
        let mut start = Node::NIL;
        let mut steps = Vec::new();
        for step in &magic.nodes {
            let new = f.deep_clone_node(step.layer.node);
            if steps.is_empty() && start.is_nil() {
                if step.merges {
                    start = new;
                    continue;
                }
                start = layer("empty");
            }
            let method = if step.merges {
                "provideMerge"
            } else {
                "provide"
            };
            steps.push(call(f, layer(method), &[new]));
        }
        let mut new = call(f, access(f, start, "pipe"), &steps);
        if !missing.is_empty() {
            let missing = missing.join(", ");
            let comment = format!(" Unable to find {missing} in the provided layers. ");
            new = with_comment(tracker, new, &comment);
        }
        replace_value(tracker, node, new);
    })
}

/// A composition of layers becomes `[layers] as any as Layer.Layer<..>`.
fn prepare(ctx: &mut ActionContext<'_, '_>, node: Node) -> bool {
    if is_prepared(node) || !is_expression(node) {
        return false;
    }
    let Some(layers) = layers_of(ctx, node) else {
        return false;
    };
    let sf = ctx.source_file;
    let mut given: Vec<TypeId> = Vec::new();
    let mut nodes: Vec<Node> = Vec::new();
    for (_, layer) in layers.nodes() {
        for t in layer.provides {
            if !given.contains(&t) {
                given.push(t);
            }
        }
        if is_expression(layer.node) {
            nodes.push(layer.node);
        }
    }
    if nodes.is_empty() {
        return false;
    }
    let start = |node: &Node| astnav::get_start_of_node(*node, sf, false);
    sort_slice(&mut nodes, |a, b| start(a) < start(b));
    let before = ctx.tp.get_type_at_location(node);
    let before = ctx.tp.layer_type(before).map_or(TypeId::NIL, |t| t.r_out);
    let (mut kept, mut new) = (Vec::new(), Vec::new());
    for t in ctx.tp.sorted_by(given, TypeParser::full_name) {
        let is_kept = before.is_some() && ctx.tp.checker.is_type_assignable_to(t, before);
        let names = if is_kept { &mut kept } else { &mut new };
        names.push(ctx.tp.full_name(t));
    }
    ctx.action("Prepare layers for automatic composition", &mut |tracker| {
        let f = tracker.node_factory();
        for node in &mut nodes {
            *node = f.deep_clone_node(*node);
        }
        let array = f.new_array_literal_expression(f.new_node_list(&nodes), false);
        let any = f.new_as_expression(array, f.new_keyword_type_node(SyntaxKind::AnyKeyword));
        let named = |name| f.new_type_reference_node(f.new_identifier(name), NodeList::NIL);
        let types: Vec<Node> = new.iter().map(|name| named(&**name)).collect();
        let mut wanted = match &*types {
            [] => named("never"),
            [one] => *one,
            all => f.new_union_type_node(f.new_node_list(all)),
        };
        if !kept.is_empty() {
            wanted = with_comment(tracker, wanted, &format!(" {} ", kept.join(" | ")));
        }
        let f = tracker.node_factory();
        let module = f.new_identifier(find_module_identifier(sf, "Layer"));
        let layer = f.new_qualified_name(module, f.new_identifier("Layer"));
        let layer = f.new_type_reference_node(layer, f.new_node_list(&[wanted]));
        replace_value(tracker, node, f.new_as_expression(any, layer));
    })
}

fn with_comment(tracker: &mut Tracker, node: Node, text: &str) -> Node {
    let kind = SyntaxKind::MultiLineCommentTrivia;
    tracker
        .emit_context
        .add_synthetic_trailing_comment(node, kind, text, false)
}

/// Prints the whole statement again for the value of a variable.
fn replace_value(tracker: &mut Tracker, old: Node, new: Node) {
    set_parent_in_children(new);
    if old.parent().kind() == SyntaxKind::VariableDeclaration {
        replace_expression_via_statement(tracker, old, new);
    } else {
        tracker.replace(old, new);
    }
}
