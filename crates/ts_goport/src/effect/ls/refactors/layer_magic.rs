//! Port of Effect-TS/tsgo `internal/refactors/layer_magic.go`.

use crate::effect::graph::Graph;
use crate::effect::layergraph::{
    ExtractLayerGraphOptions, LayerOutlineGraphNodeInfo, convert_outline_graph_to_layer_magic,
    extract_layer_graph, extract_outline_graph,
};
use crate::effect::ls::prelude::*;
use crate::effect::ls::refactors::async_await_to_gen::replace_expression_via_statement;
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

/// The layers in `node`, when there are at least two.
fn layers_of(
    ctx: &mut ActionContext<'_, '_>,
    node: Node,
) -> Option<Graph<LayerOutlineGraphNodeInfo, ()>> {
    let options = ExtractLayerGraphOptions {
        array_literal_as_merge: true,
        explode_only_layer_calls: true,
        follow_symbols_depth: 0,
        ..ExtractLayerGraphOptions::default()
    };
    let graph = extract_layer_graph(ctx.tp, &[node], ctx.source_file, options);
    let layers = extract_outline_graph(ctx.tp, &graph);
    (layers.node_count() > 1).then_some(layers)
}

fn full_name(tp: &mut TypeParser<'_>, t: TypeId) -> String {
    let flags = TypeFormatFlags::NO_TRUNCATION;
    tp.checker.type_to_string_ex(t, Node::NIL, flags, None)
}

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
    let magic = convert_outline_graph_to_layer_magic(ctx.tp, &layers, &wanted);
    let Some(first) = magic.nodes.first() else {
        return false;
    };
    let missing = magic.missing_output_types.iter();
    let missing: Vec<String> = missing.map(|&t| full_name(ctx.tp, t)).collect();
    let description = "Compose layers automatically with target output services";
    ctx.action(description, &mut |tracker| {
        let f = tracker.node_factory();
        let module = find_module_identifier(ctx.source_file, "Layer");
        let layer = |method| access(f, f.new_identifier(&*module), method);
        let start = if first.merges {
            f.deep_clone_node(first.node)
        } else {
            layer("empty")
        };
        let steps = magic.nodes.iter().skip(usize::from(first.merges));
        let steps = steps.map(|step| {
            let method = match (step.merges, step.provides) {
                (true, true) => "provideMerge",
                (true, false) => "merge",
                _ => "provide",
            };
            call(f, layer(method), &[f.deep_clone_node(step.node)])
        });
        let mut new = call(f, access(f, start, "pipe"), &steps.collect::<Vec<_>>());
        if !missing.is_empty() {
            let missing = missing.join(", ");
            let comment = format!(" Unable to find {missing} in the provided layers. ");
            new = with_comment(tracker, new, &comment);
        }
        replace_value(tracker, node, new);
    })
}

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
        for &t in &layer.provides {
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
    let given = given.into_iter().map(|t| (full_name(ctx.tp, t), t));
    let mut given: Vec<(String, TypeId)> = given.collect();
    sort_slice(&mut given, |a, b| a.0 < b.0);
    let (kept, new): (Vec<_>, Vec<_>) = given
        .into_iter()
        .partition(|&(_, t)| before.is_some() && ctx.tp.checker.is_type_assignable_to(t, before));
    ctx.action("Prepare layers for automatic composition", &mut |tracker| {
        let f = tracker.node_factory();
        let clones: Vec<Node> = nodes.iter().map(|&node| f.deep_clone_node(node)).collect();
        let array = f.new_array_literal_expression(f.new_node_list(&clones), false);
        let any = f.new_as_expression(array, f.new_keyword_type_node(SyntaxKind::AnyKeyword));
        let named = |name| f.new_type_reference_node(f.new_identifier(name), NodeList::NIL);
        let types: Vec<Node> = new.iter().map(|(name, _)| named(&**name)).collect();
        let mut wanted = match &*types {
            [] => named("never"),
            [one] => *one,
            all => f.new_union_type_node(f.new_node_list(all)),
        };
        if !kept.is_empty() {
            let names: Vec<&str> = kept.iter().map(|(name, _)| &**name).collect();
            wanted = with_comment(tracker, wanted, &format!(" {} ", names.join(" | ")));
        }
        let f = tracker.node_factory();
        let module = f.new_identifier(find_module_identifier(sf, "Layer"));
        let layer = f.new_qualified_name(module, f.new_identifier("Layer"));
        let layer = f.new_type_reference_node(layer, f.new_node_list(&[wanted]));
        let new = f.new_as_expression(any, layer);
        replace_value(tracker, node, new);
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
