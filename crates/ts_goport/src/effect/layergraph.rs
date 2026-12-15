//! Port of Effect-TS/tsgo `internal/layergraph` (`types.go`, `extract.go`,
//! `outline.go`, `format.go`, `mermaidurl.go`, `providers.go`, `magic.go`). It models
//! how Effect Layers are composed in source code. It builds directed graphs
//! where nodes represent Layer expressions and edges represent composition
//! relationships (pipe, call, array literal, symbol). The Layer hover
//! (`effect::ls::hover`) formats them as text and Mermaid diagrams.
//!
//! `magic.go` orders the outline graph for the layerMagic
//! refactor (`effect::ls::refactors::layer_magic`).

use std::cmp::Reverse;
use std::fmt::Write as _;

use crate::effect::graph::{Direction, Graph, NodeIndex};
use crate::effect::typeparser::*;
use crate::gostd::compress::zlib;
use crate::gostd::slices::sort_slice;
use crate::prelude::*;

/// Layers, and how they are made of each other.
pub type LayerGraph = Graph<LayerNode, LayerGraphEdgeInfo>;

// Go: layergraph/types.go LayerGraphNodeInfo, LayerOutlineGraphNodeInfo
#[derive(Clone, Copy, Debug, Default)]
pub struct LayerNode {
    pub node: Node,
    /// What stands for the layer in a text: the name of the variable or the
    /// property that has it as its value.
    pub display_node: Node,
    pub is_layer: bool,
    /// The services that the layer gives, sorted by name.
    pub provides: List<TypeId>,
    /// `provides` without the services that the layer also requires.
    pub actual_provides: List<TypeId>,
    pub requires: List<TypeId>,
}

/// Go `EdgeRelationship`: how two layers are related.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EdgeRelationship {
    /// Function call argument
    #[default]
    Call,
    /// Pipe composition
    Pipe,
    /// Array literal element
    ArrayLiteral,
    /// Symbol reference (following an identifier)
    Symbol,
}

/// Go `LayerGraphEdgeInfo`: the relationship, and the index of the argument or
/// element.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayerGraphEdgeInfo {
    pub relationship: EdgeRelationship,
    pub index: i32,
}

impl LayerGraphEdgeInfo {
    /// Go `MarshalJSON`.
    #[must_use]
    pub fn marshal_json(&self) -> String {
        let index = self.index;
        match self.relationship {
            EdgeRelationship::Call => {
                format!(r#"{{"relationship":"call","argumentIndex":{index}}}"#)
            }
            EdgeRelationship::ArrayLiteral => {
                format!(r#"{{"relationship":"arrayLiteral","index":{index}}}"#)
            }
            EdgeRelationship::Pipe => r#"{"relationship":"pipe"}"#.to_string(),
            EdgeRelationship::Symbol => r#"{"relationship":"symbol"}"#.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ExtractLayerGraphOptions {
    /// Treat array elements as merged layers
    pub array_literal_as_merge: bool,
    /// Only explode call expressions on Layer module methods
    pub explode_only_layer_calls: bool,
    /// How many levels of symbol resolution to follow (0 = none)
    pub follow_symbols_depth: i32,
}

/// What the walk of `extract_layer_graph` knows of a node.
#[derive(Clone, Copy, Default)]
struct Visit {
    node: Node,
    /// The levels of symbols that are left to follow.
    depth: i32,
    in_pipe: bool,
    /// The parts of the node are visited.
    expanded: bool,
    layer: Option<NodeIndex>,
}

fn visit_of(visits: &mut Vec<Visit>, node: Node) -> &mut Visit {
    let known = visits.iter().position(|visit| visit.node == node);
    let index = known.unwrap_or(visits.len());
    if known.is_none() {
        visits.push(Visit {
            node,
            ..Visit::default()
        });
    }
    &mut visits[index]
}

// Go: layergraph/extract.go ExtractLayerGraph
/// The graph of the layers that `root` is made of. A node is visited two times:
/// to visit its parts, and then to connect it with them.
pub fn extract_layer_graph(
    tp: &mut TypeParser<'_>,
    root: Node,
    sf: Node,
    options: ExtractLayerGraphOptions,
) -> LayerGraph {
    let mut graph = LayerGraph::new();
    let mut visits = Vec::new();
    visit_of(&mut visits, root).depth = options.follow_symbols_depth;
    let mut stack = vec![root];
    let layer_module = named_import(sf, "effect", "Layer");
    while let Some(node) = stack.pop() {
        let visit = *visit_of(&mut visits, node);
        if let Some((relationship, parts)) =
            parts_of(tp, node, visit.depth, &options, &layer_module)
        {
            if !visit.expanded {
                visit_of(&mut visits, node).expanded = true;
                stack.push(node);
                stack.extend(parts);
                for (i, part) in parts.into_iter().enumerate() {
                    let part = visit_of(&mut visits, part);
                    part.depth = visit.depth - i32::from(relationship == EdgeRelationship::Symbol);
                    part.in_pipe |= relationship == EdgeRelationship::Pipe && i > 0;
                }
                continue;
            }
            let mut layers: Vec<NodeIndex> = Vec::new();
            for part in parts {
                layers.extend(visit_of(&mut visits, part).layer);
            }
            let needs_all = matches!(
                relationship,
                EdgeRelationship::Pipe | EdgeRelationship::Call
            );
            if needs_all && layers.len() == parts.len() || !needs_all && !layers.is_empty() {
                let edge = |index| LayerGraphEdgeInfo {
                    relationship,
                    index,
                };
                let mut related = &*layers;
                if relationship == EdgeRelationship::Pipe {
                    for (i, pair) in (0..).zip(layers.windows(2)) {
                        graph.add_edge(pair[1], pair[0], edge(i));
                    }
                    related = &layers[layers.len() - 1..];
                }
                let layer = graph.add_node(layer_node(tp, node, visit.in_pipe));
                visit_of(&mut visits, node).layer = Some(layer);
                for (i, &part) in (0..).zip(related) {
                    graph.add_edge(layer, part, edge(i));
                }
                continue;
            }
            if relationship == EdgeRelationship::ArrayLiteral {
                continue;
            }
            if needs_all {
                for part in parts {
                    if let Some(layer) = visit_of(&mut visits, part).layer.take() {
                        graph.remove_node(layer);
                    }
                }
            }
        }
        if is_expression(node) {
            let layer = layer_node(tp, node, visit.in_pipe);
            if layer.is_layer {
                visit_of(&mut visits, node).layer = Some(graph.add_node(layer));
            }
        }
    }
    graph
}

/// The nodes that `node` is made of: what is piped, the arguments of a call, the
/// elements of an array or the value of a name.
fn parts_of(
    tp: &mut TypeParser<'_>,
    node: Node,
    depth: i32,
    options: &ExtractLayerGraphOptions,
    layer_module: &str,
) -> Option<(EdgeRelationship, List<Node>)> {
    if let Some(pipe) = tp.parse_pipe_call(node) {
        let parts = [&[pipe.subject()], &*pipe.args()].concat();
        let parts = List::new(&tp.checker.heap, &parts);
        return Some((EdgeRelationship::Pipe, parts));
    }
    if node.kind() == SyntaxKind::CallExpression {
        let callee = node.expression();
        let is_layer_call = callee.kind() == SyntaxKind::PropertyAccessExpression
            && callee.expression().kind() == SyntaxKind::Identifier
            && get_text_of_node(callee.expression()) == layer_module;
        if is_layer_call || !options.explode_only_layer_calls {
            let parts = List::new(&tp.checker.heap, &node.arguments());
            return Some((EdgeRelationship::Call, parts));
        }
    }
    if options.array_literal_as_merge && node.kind() == SyntaxKind::ArrayLiteralExpression {
        let parts = List::new(&tp.checker.heap, &node.elements());
        return Some((EdgeRelationship::ArrayLiteral, parts));
    }
    if depth > 0 && is_simple_identifier(node) {
        let mut symbol = tp.get_symbol_at_location(node);
        if symbol.is_some() && symbol.flags().intersects(SymbolFlags::ALIAS) {
            let aliased = tp.checker.skip_alias(symbol);
            if aliased.is_some() {
                symbol = aliased;
            }
        }
        if symbol.is_some()
            && let [declaration] = *symbol.declarations()
        {
            let value = match declaration.kind() {
                SyntaxKind::VariableDeclaration | SyntaxKind::PropertyDeclaration => {
                    declaration.initializer()
                }
                _ if is_expression(declaration) => declaration,
                _ => Node::NIL,
            };
            if value.is_some() {
                let parts = List::new(&tp.checker.heap, &[value]);
                return Some((EdgeRelationship::Symbol, parts));
            }
        }
    }
    None
}

// Go: layergraph/extract.go isSimpleIdentifier
fn is_simple_identifier(mut node: Node) -> bool {
    while node.kind() == SyntaxKind::PropertyAccessExpression
        && node.name().kind() == SyntaxKind::Identifier
    {
        node = node.expression();
    }
    node.kind() == SyntaxKind::Identifier
}

// Go: layergraph/extract.go extractNodeInfo
fn layer_node(tp: &mut TypeParser<'_>, node: Node, in_pipe: bool) -> LayerNode {
    let parent = node.parent();
    let declares_value = matches!(
        parent.kind(),
        SyntaxKind::VariableDeclaration | SyntaxKind::PropertyDeclaration
    );
    let is_value = declares_value && parent.initializer() == node;
    let mut info = LayerNode {
        node,
        display_node: if is_value { parent.name() } else { node },
        ..LayerNode::default()
    };
    let t = if in_pipe {
        // The step of a pipe is a function that returns the layer.
        let flags = ContextFlags::NONE;
        let step = tp.checker.get_contextual_type_exported(node, flags);
        tp.single_return_type(step)
    } else {
        tp.get_type_at_location(node)
    };
    if let Some(layer) = tp.layer_type(t) {
        let services = |tp: &mut TypeParser<'_>, t| -> Vec<TypeId> {
            let all = tp.unroll_union_members(t).into_iter();
            all.filter(|t| !t.flags().intersects(TypeFlags::NEVER))
                .collect()
        };
        let provides = services(tp, layer.r_out);
        let requires = services(tp, layer.r_in);
        let actual = provides.iter().copied();
        let actual = actual.filter(|&t| !tp.checker.is_type_assignable_to(t, layer.r_in));
        let actual = actual.collect();
        info.is_layer = true;
        info.provides = tp.sorted_by_name(provides);
        info.requires = tp.sorted_by_name(requires);
        info.actual_provides = tp.sorted_by_name(actual);
    }
    info
}

impl TypeParser<'_> {
    pub fn sorted_by_name(&mut self, types: Vec<TypeId>) -> List<TypeId> {
        self.sorted_by(types, |tp, t| tp.checker.type_to_string(t))
    }

    pub fn sorted_by(
        &mut self,
        mut types: Vec<TypeId>,
        name: fn(&mut Self, TypeId) -> String,
    ) -> List<TypeId> {
        sort_slice(&mut types, |&a, &b| name(self, a) < name(self, b));
        List::new(&self.checker.heap, &types)
    }

    /// The name of a type, as long as it is.
    pub fn full_name(&mut self, t: TypeId) -> String {
        let flags = TypeFormatFlags::NO_TRUNCATION;
        self.checker.type_to_string_ex(t, Node::NIL, flags, None)
    }
}

// Go: layergraph/outline.go ExtractOutlineGraph
/// The layers that are not made of others, each with an edge to the layers that
/// give what it needs.
pub fn extract_outline_graph(tp: &mut TypeParser<'_>, layers: &LayerGraph) -> LayerGraph {
    let mut outline = LayerGraph::new();
    let mut known: Vec<SymbolId> = Vec::new();
    let mut given: Vec<(TypeId, NodeIndex)> = Vec::new();
    for (_, layer) in layers.externals(Direction::Outgoing) {
        let symbol = tp.get_symbol_at_location(layer.node);
        if symbol.is_nil() || !known.contains(&symbol) {
            known.push(symbol);
            let index = outline.add_node(*layer);
            given.extend(layer.actual_provides.iter().map(|&t| (t, index)));
        }
    }
    let mut services: Vec<TypeId> = Vec::new();
    for &(t, _) in &given {
        if !services.contains(&t) {
            services.push(t);
        }
    }
    let services = tp.sorted_by_name(services);
    for index in 0..outline.node_count() {
        let requires = outline
            .get_node(index)
            .map_or(List::NIL, |layer| layer.requires);
        for required in requires {
            for service in services {
                if required != service && !tp.checker.is_type_assignable_to(required, service) {
                    continue;
                }
                for &(_, provider) in given.iter().filter(|given| given.0 == service) {
                    if !outline.has_edge(index, provider) {
                        outline.add_edge(index, provider, LayerGraphEdgeInfo::default());
                    }
                }
            }
        }
    }
    outline
}

// ---------------------------------------------------------------------------
// format.go, mermaidurl.go, providers.go
// ---------------------------------------------------------------------------

/// Puts texts in the place of some characters.
fn escape(text: &str, table: &[(char, &str)]) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match table.iter().find(|(from, _)| *from == c) {
            Some((_, to)) => out.push_str(to),
            None => out.push(c),
        }
    }
    out
}

const TAG_ENTITIES: [(char, &str); 3] = [('"', "#quot;"), ('<', "#lt;"), ('>', "#gt;")];

// Go: layergraph/format.go mermaidEntityEncode
/// mermaidEntityEncode replaces characters that have special meaning in mermaid
/// with their mermaid entity-code equivalents.
fn mermaid_entity_encode(text: &str) -> String {
    let text: String = go_runes(text).into_iter().collect();
    let [quote, less, greater] = TAG_ENTITIES;
    let entities = [
        ('#', "#35;"),
        quote,
        less,
        greater,
        ('(', "#40;"),
        (')', "#41;"),
        ('{', "#123;"),
        ('}', "#125;"),
    ];
    escape(&text, &entities)
}

// Go: graph/mermaid.go escapeMermaidLabel
fn escape_mermaid_label(label: &str) -> String {
    let [quote, less, greater] = TAG_ENTITIES;
    let entities = [
        ('#', "#35;"),
        quote,
        less,
        greater,
        ('&', "#amp;"),
        ('[', "#91;"),
        (']', "#93;"),
        ('{', "#123;"),
        ('}', "#125;"),
        ('(', "#40;"),
        (')', "#41;"),
        ('|', "#124;"),
        ('\\', "#92;"),
        ('\n', "<br/>"),
    ];
    escape(label, &entities)
}

fn first_50_bytes(text: String) -> String {
    if go_len(&text) > 50 {
        go_slice(&text, 0, 50).into_owned()
    } else {
        text
    }
}

// Go: layergraph/format.go mermaidSafe
/// mermaidSafe collapses newlines/whitespace, truncates to 50 chars, and encodes quotes/angle brackets.
fn mermaid_safe(value: &str) -> String {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    escape(&first_50_bytes(value), &TAG_ENTITIES)
        .trim()
        .to_string()
}

// Go: layergraph/format.go getNodeText
/// The text of a layer in its own file. A static property has the name of its
/// class before it.
fn layer_text(node: Node) -> String {
    let sf = get_source_file_of_node(node);
    let text = |node| {
        let text = get_source_text_of_node_from_source_file(sf, node, false);
        text.trim().to_string()
    };
    let own = text(node);
    let (property, class) = (node.parent(), node.parent().parent());
    if property.kind() == SyntaxKind::PropertyDeclaration
        && property.name() == node
        && class.kind() == SyntaxKind::ClassDeclaration
        && class.name().is_some()
    {
        let class = text(class.name());
        if !class.is_empty() && !own.is_empty() {
            return format!("{class}.{own}");
        }
    }
    own
}

// Go: layergraph/format.go formatLocation
/// Where a layer is, as a text in the file `from`.
fn layer_location(node: Node, from: Node) -> String {
    let sf = get_source_file_of_node(node);
    let pos = get_token_pos_of_node(node, sf, false);
    let (line, character) = get_ecma_line_and_utf16_character_of_position(sf, pos);
    let location = format!("ln {} col {character}", line + 1);
    if sf == from {
        return location;
    }
    let file = source_file_file_name(sf).rsplit('/').next();
    format!("in {} at {location}", file.unwrap_or_default())
}

/// The two kinds of services of a layer in the nested graph.
const NESTED_KINDS: [(&str, &str, fn(&LayerNode) -> List<TypeId>); 2] = [
    ("requires", "Requires", |layer| layer.requires),
    ("provides", "Provides", |layer| layer.provides),
];

// Go: layergraph/format.go FormatNestedLayerGraph
/// Renders a layer graph as a nested mermaid flowchart. Each layer is a subgraph
/// containing individual type nodes for provides and requires.
pub fn format_nested_layer_graph(tp: &mut TypeParser<'_>, graph: &LayerGraph, sf: Node) -> String {
    let mut out = String::new();
    let mut line = |indent: usize, text: std::fmt::Arguments<'_>| {
        _ = write!(out, "\n{:indent$}{text}", "");
    };
    for (idx, layer) in graph.nodes() {
        let text = mermaid_safe(&layer_text(layer.display_node));
        let location = mermaid_safe(&layer_location(layer.display_node, sf));
        line(
            2,
            format_args!("subgraph {idx} [\"`{text}<br/><small>_{location}_</small>`\"]"),
        );
        line(4, format_args!("subgraph {idx}_wrap[\" \"]"));
        for (kind, label, services) in NESTED_KINDS {
            let services = services(layer);
            if services.is_empty() {
                continue;
            }
            line(6, format_args!("subgraph {idx}_{kind} [{label}]"));
            for (i, service) in services.into_iter().enumerate() {
                let name = mermaid_safe(&tp.full_name(service));
                line(8, format_args!("{idx}_{kind}_{i}[\"{name}\"]"));
            }
            line(6, format_args!("end"));
            line(6, format_args!("style {idx}_{kind} stroke:none"));
        }
        line(4, format_args!("end"));
        line(4, format_args!("style {idx}_wrap fill:transparent"));
        line(4, format_args!("style {idx}_wrap stroke:none"));
        line(2, format_args!("end"));
        line(2, format_args!("style {idx} fill:transparent"));
    }
    for edge in graph.edges() {
        let mut connected = false;
        for (kind, _, services) in NESTED_KINDS {
            let services = |index| graph.get_node(index).map_or(List::NIL, services);
            let targets = services(edge.target);
            for (i, source) in services(edge.source).into_iter().enumerate() {
                if let Some(j) = targets.iter().position(|&t| t == source) {
                    let (source, target) = (edge.source, edge.target);
                    line(
                        2,
                        format_args!("{source}_{kind}_{i} -.-> {target}_{kind}_{j}"),
                    );
                    connected = true;
                }
            }
        }
        if !connected {
            line(2, format_args!("{} -.-x {}", edge.source, edge.target));
        }
    }
    if !out.is_empty() {
        out.insert_str(0, "flowchart TB");
    }
    out
}

// Go: layergraph/format.go FormatOutlineGraph
/// The mermaid flowchart of an outline graph. Each layer has its text and, when
/// it is in another file than `sf`, its location.
pub fn format_outline_graph(outline: &LayerGraph, sf: Node) -> String {
    let mut out = String::from("flowchart TD");
    for (index, layer) in outline.nodes() {
        let node = layer.display_node;
        let mut label = mermaid_entity_encode(&layer_text(node));
        if get_source_file_of_node(node) != sf {
            let location = mermaid_entity_encode(&layer_location(node, sf));
            label += &format!("\n_{location}_");
        }
        _ = write!(out, "\n  {index}[\"{}\"]", escape_mermaid_label(&label));
    }
    for edge in outline.edges() {
        _ = write!(out, "\n  {} --> {}", edge.source, edge.target);
    }
    out
}

// Go: layergraph/providers.go ExtractProvidersAndRequirers, format.go FormatQuickInfo
/// The services that the outer layers of the graph give and need, each with the
/// inner layers that they come from.
pub fn format_quick_info(tp: &mut TypeParser<'_>, graph: &LayerGraph, sf: Node) -> String {
    let outer = graph.externals(Direction::Incoming);
    let outer: Vec<NodeIndex> = outer.map(|(index, _)| index).collect();
    let mut text = String::new();
    let kinds: [(&str, fn(&LayerNode) -> List<TypeId>); 2] = [
        ("provided", |layer| layer.provides),
        ("required", |layer| layer.requires),
    ];
    for (kind, services) in kinds {
        let mut types: Vec<TypeId> = Vec::new();
        for layer in outer.iter().filter_map(|&index| graph.get_node(index)) {
            for t in services(layer) {
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
        if !text.is_empty() && !types.is_empty() {
            text.push_str("\n * ");
        }
        for t in tp.sorted_by_name(types) {
            let layers = walk_leaves_matching(graph, &outer, &mut |layer| {
                let mut services = services(layer).into_iter();
                services.any(|s| s == t || tp.checker.is_type_assignable_to(s, t))
            });
            _ = write!(text, "\n * - {} {kind} ", tp.full_name(t));
            for (i, layer) in layers.iter().enumerate() {
                let node = layer.display_node;
                let location = layer_location(node, sf);
                let before = match i {
                    0 if location.starts_with("in ") => "",
                    0 => "at ",
                    _ => ", ",
                };
                let layer = first_50_bytes(layer_text(node).replace('\n', " "));
                _ = write!(text, "{before}{location} by `{layer}`");
            }
        }
    }
    if text.is_empty() {
        text
    } else {
        format!("/**{text}\n */")
    }
}

// Go: layergraph/mermaidurl.go EncodeMermaidUrl
/// Encodes a mermaid diagram code string into a shareable URL.
/// The format is: `<baseUrl>pako:<base64url-no-padding(zlib-compress(json({code})))>`
#[must_use]
pub fn encode_mermaid_url(base_url: &str, diagram: &str) -> String {
    let json = format!("{{\"code\":{}}}", json_string(diagram));
    let encoded = base64_raw_url_encoding_encode_to_string(&zlib(json.as_bytes()));
    format!("{base_url}pako:{encoded}")
}

/// The text of a JSON string.
// Go: encoding/json Marshal of a string (HTML escaping is on)
pub fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in go_runes(s) {
        let short = match c {
            '"' | '\\' => c,
            '\u{08}' => 'b',
            '\u{0C}' => 'f',
            '\n' => 'n',
            '\r' => 'r',
            '\t' => 't',
            '\0'..' ' | '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                _ = write!(out, "\\u{:04x}", u32::from(c));
                continue;
            }
            _ => {
                out.push(c);
                continue;
            }
        };
        out.extend(['\\', short]);
    }
    out.push('"');
    out
}

// Go: encoding/base64 RawURLEncoding.EncodeToString
fn base64_raw_url_encoding_encode_to_string(src: &[u8]) -> String {
    const ENCODE_URL: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let (mut bits, mut count) = (0u32, 0);
    for &byte in src {
        bits = bits << 8 | u32::from(byte);
        count += 8;
        while count >= 6 {
            count -= 6;
            out.push(char::from(ENCODE_URL[(bits >> count) as usize & 0x3F]));
        }
    }
    if count > 0 {
        out.push(char::from(
            ENCODE_URL[(bits << (6 - count)) as usize & 0x3F],
        ));
    }
    out
}

// Go: layergraph/providers.go walkLeavesMatching
/// Performs a breadth-first walk from the given start indices, following only
/// neighbors that match the predicate. Leaf nodes (no matching neighbors) that
/// themselves match the predicate are collected.
fn walk_leaves_matching(
    graph: &LayerGraph,
    start: &[NodeIndex],
    predicate: &mut dyn FnMut(&LayerNode) -> bool,
) -> Vec<LayerNode> {
    let mut result: Vec<LayerNode> = Vec::new();
    let mut queue = start.to_vec();
    let mut done = 0;
    while done < queue.len() {
        let current = queue[done];
        done += 1;
        if queue[..done - 1].contains(&current) {
            continue;
        }
        let mut matches = |index| graph.get_node(index).filter(|&layer| predicate(layer));
        let next = graph.neighbors_directed(current, Direction::Outgoing);
        let next: Vec<NodeIndex> = next.into_iter().filter(|&n| matches(n).is_some()).collect();
        if next.is_empty() {
            result.extend(matches(current));
        }
        queue.extend(next);
    }
    result
}

// ---------------------------------------------------------------------------
// magic.go
// ---------------------------------------------------------------------------

/// Go `LayerMagicNode`: a layer in composition order.
#[derive(Clone, Copy, Debug)]
pub struct LayerMagicNode {
    /// Whether this node should be merged (provides a needed output)
    pub merges: bool,
    pub layer: LayerNode,
}

/// Go `LayerMagicResult`
#[derive(Clone, Debug)]
pub struct LayerMagicResult {
    /// Ordered list of nodes for composition
    pub nodes: Vec<LayerMagicNode>,
    /// Output types that couldn't be satisfied
    pub missing_output_types: Vec<TypeId>,
}

// Go: layergraph/magic.go ConvertOutlineGraphToLayerMagic
/// Orders the layers of an outline graph so that each one comes before the
/// layers that it needs, and marks those that give an output type.
pub fn layer_magic_from_output_types(
    mut outline: LayerGraph,
    output_types: &[TypeId],
) -> LayerMagicResult {
    let mut missing = output_types.to_vec();
    outline.reverse();
    let roots = outline.externals(Direction::Incoming);
    let roots: Vec<NodeIndex> = roots.map(|(index, _)| index).collect();
    let mut nodes = Vec::new();
    for layer in dfs_post_order_with_order(&outline, &in_layer_order(&outline, roots)) {
        if is_expression(layer.node) {
            let before = missing.len();
            missing.retain(|t| !layer.actual_provides.contains(t));
            let merges = missing.len() < before;
            nodes.push(LayerMagicNode { merges, layer });
        }
    }
    LayerMagicResult {
        nodes,
        missing_output_types: missing,
    }
}

// Go: layergraph/magic.go dfsPostOrderWithOrder
/// Performs a depth-first post-order traversal with children visited in the
/// order determined by compareNodesByOrder.
fn dfs_post_order_with_order(graph: &LayerGraph, start: &[NodeIndex]) -> Vec<LayerNode> {
    let mut discovered: Vec<NodeIndex> = Vec::new();
    let mut result: Vec<LayerNode> = Vec::new();
    let mut stack: Vec<(NodeIndex, bool)> = Vec::new();
    stack.extend(start.iter().rev().map(|&index| (index, false)));
    while let Some((index, expanded)) = stack.pop() {
        if expanded {
            result.extend(graph.get_node(index));
        } else if !discovered.contains(&index) {
            discovered.push(index);
            stack.push((index, true));
            let next = neighbors_outgoing_sorted(graph, index);
            stack.extend(next.iter().rev().map(|&index| (index, false)));
        }
    }
    result
}

// Go: layergraph/magic.go neighborsOutgoingSorted
fn neighbors_outgoing_sorted(graph: &LayerGraph, index: NodeIndex) -> Vec<NodeIndex> {
    in_layer_order(graph, graph.neighbors_directed(index, Direction::Outgoing))
}

fn in_layer_order(graph: &LayerGraph, mut nodes: Vec<NodeIndex>) -> Vec<NodeIndex> {
    crate::gostd::slices::stable_sort_by(&mut nodes, |&a, &b| {
        compare_nodes_by_order(graph, a, b).cmp(&0)
    });
    nodes
}

// Go: layergraph/magic.go compareNodesByOrder
/// compareNodesByOrder returns negative if node a should come before node b.
/// Layer shape first, then more provides first, then more requires first, then by node index.
fn compare_nodes_by_order(graph: &LayerGraph, a: NodeIndex, b: NodeIndex) -> i64 {
    let order = |index: NodeIndex| {
        let layer = graph.get_node(index).copied().unwrap_or_default();
        let (provides, requires) = (layer.provides.len(), layer.requires.len());
        // Go: layergraph/magic.go layerOrderRank
        let rank = match (provides > 0, requires > 0) {
            (true, true) => 0,
            (true, false) => 1,
            (false, false) => 2,
            (false, true) => 3,
        };
        (rank, Reverse(provides), Reverse(requires), index)
    };
    order(a).cmp(&order(b)) as i64
}

#[cfg(test)]
mod tests {
    //! Ports of `internal/layergraph` `format_test.go`, `mermaidurl_test.go`,
    //! `providers_test.go`, `types_test.go` and `magic_test.go`.
    //! One `#[test]` per Go test function; the table rows keep their Go
    //! names in the messages.

    use super::*;
    use std::io::Read as _;

    // Go: format_test.go TestMermaidEntityEncode
    #[test]
    fn mermaid_entity_encode_cases() {
        let tests = [
            ("empty string", "", ""),
            ("no special chars", "hello world", "hello world"),
            ("quotes", r#""hello""#, "#quot;hello#quot;"),
            ("angle brackets", "<div>", "#lt;div#gt;"),
            ("parentheses", "fn(x)", "fn#40;x#41;"),
            (
                "curly braces",
                r#"{"key":"value"}"#,
                "#123;#quot;key#quot;:#quot;value#quot;#125;",
            ),
            ("hash character", "color#red", "color#35;red"),
            ("no double encoding", "#", "#35;"),
            (
                "complex type with special chars",
                r#"IsGeneric<"With<Special>Chars#!">"#,
                "IsGeneric#lt;#quot;With#lt;Special#gt;Chars#35;!#quot;#gt;",
            ),
            (
                "JSON edge label",
                r#"{"relationship":"pipe"}"#,
                "#123;#quot;relationship#quot;:#quot;pipe#quot;#125;",
            ),
            (
                "JSON edge label with argumentIndex",
                r#"{"relationship":"call","argumentIndex":0}"#,
                "#123;#quot;relationship#quot;:#quot;call#quot;,#quot;argumentIndex#quot;:0#125;",
            ),
        ];
        for (name, input, expected) in tests {
            assert_eq!(mermaid_entity_encode(input), expected, "{name}");
        }
    }

    // Go: format_test.go TestMermaidSafe
    #[test]
    fn mermaid_safe_cases() {
        let tests = [
            ("simple text", "hello", "hello"),
            (
                "newlines replaced with space",
                "hello\nworld",
                "hello world",
            ),
            ("whitespace collapsed", "hello   world", "hello world"),
            (
                "truncated to 50 chars",
                "a234567890b234567890c234567890d234567890e234567890EXTRA",
                "a234567890b234567890c234567890d234567890e234567890",
            ),
            ("quotes encoded", r#"say "hello""#, "say #quot;hello#quot;"),
            (
                "angle brackets encoded",
                "List<number>",
                "List#lt;number#gt;",
            ),
            ("hash NOT encoded", "color#red", "color#red"),
            (
                "special chars type",
                r#"IsGeneric<"With<Special>Chars#!">"#,
                "IsGeneric#lt;#quot;With#lt;Special#gt;Chars#!#quot;#gt;",
            ),
            ("trimmed", "  hello  ", "hello"),
        ];
        for (name, input, expected) in tests {
            assert_eq!(mermaid_safe(input), expected, "{name}");
        }
    }

    /// Go `base64.RawURLEncoding.DecodeString` for the tests.
    fn base64_raw_url_decode(s: &str) -> Vec<u8> {
        const ENCODE_URL: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0u32);
        for ch in s.bytes() {
            let v = ENCODE_URL
                .iter()
                .position(|&e| e == ch)
                .unwrap_or_else(|| panic!("not base64url: {ch}"));
            acc = (acc << 6) | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }

    /// The inflated payload of a Mermaid URL: the text after "pako:",
    /// base64url decoded and zlib inflated.
    fn inflate_mermaid_url(url: &str, base_url: &str) -> String {
        let encoded = url
            .strip_prefix(base_url)
            .and_then(|rest| rest.strip_prefix("pako:"))
            .unwrap_or_else(|| panic!("expected prefix {base_url}pako:, got {url}"));
        let compressed = base64_raw_url_decode(encoded);
        let mut payload = String::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice())
            .read_to_string(&mut payload)
            .expect("zlib decompress");
        payload
    }

    // Go: mermaidurl_test.go TestEncodeMermaidURL
    // PORT: Go unmarshals the payload and compares the code. The port
    // compares the payload text, so the Go JSON escaping is checked too.
    #[test]
    fn encode_mermaid_url_roundtrip() {
        let diagram = "flowchart TB\n  A --> B";
        let base_url = "https://mermaid.live/edit#";
        let result = encode_mermaid_url(base_url, diagram);
        assert_eq!(
            inflate_mermaid_url(&result, base_url),
            r#"{"code":"flowchart TB\n  A --\u003e B"}"#
        );
    }

    // Go: mermaidurl_test.go TestEncodeMermaidURL_CustomBase
    #[test]
    fn encode_mermaid_url_custom_base() {
        let diagram = "flowchart LR\n  X --> Y";
        let base_url = "https://www.mermaidchart.com/play#";
        let result = encode_mermaid_url(base_url, diagram);
        assert_eq!(
            inflate_mermaid_url(&result, base_url),
            r#"{"code":"flowchart LR\n  X --\u003e Y"}"#
        );
    }

    // Go: mermaidurl_test.go TestEncodeMermaidURL_Deterministic
    #[test]
    fn encode_mermaid_url_deterministic() {
        let diagram = "flowchart TB\n  A --> B --> C";
        let base_url = "https://mermaid.live/edit#";
        assert_eq!(
            encode_mermaid_url(base_url, diagram),
            encode_mermaid_url(base_url, diagram)
        );
    }

    /// The payload of the Go JSON encoder (go1.27.1, as E0 builds it) for
    /// every escape class, and the outline payload of the Go hover test
    /// `TestEffectHoverLayerQuickInfo` (its URL inflated).
    #[test]
    fn encode_mermaid_url_payload_matches_go() {
        let base_url = "https://mermaid.live/edit#";
        let diagram = "flowchart TD\n  0[\"Database.Default\"]\n  1[\"Cache.Default\"]\n  1 --> 0";
        assert_eq!(
            inflate_mermaid_url(&encode_mermaid_url(base_url, diagram), base_url),
            r#"{"code":"flowchart TD\n  0[\"Database.Default\"]\n  1[\"Cache.Default\"]\n  1 --\u003e 0"}"#
        );
        assert_eq!(
            json_string("a\\b\u{8}\u{c}\r\t\u{1}<&>\u{2028}\u{2029}é"),
            r#""a\\b\b\f\r\t\u0001\u003c\u0026\u003e\u2028\u2029é""#
        );
    }

    #[test]
    fn base64_raw_url_encoding_matches_go() {
        // Go: base64.RawURLEncoding.EncodeToString of each input.
        let tests: [(&[u8], &str); 5] = [
            (b"", ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (&[0xfb, 0xff, 0xbf], "-_-_"),
        ];
        for (input, expected) in tests {
            assert_eq!(base64_raw_url_encoding_encode_to_string(input), expected);
        }
    }

    // Go: providers_test.go makeNodeInfo
    fn nil_types(n: usize) -> List<TypeId> {
        List::build(Box::leak(Box::new(Bump::new())), n, |_| TypeId::NIL)
    }

    /// A minimal LayerNode for testing walkLeavesMatching.
    /// When hasTag is true, Provides gets a non-empty slice so the predicate matches.
    fn make_node_info(has_tag: bool) -> LayerNode {
        let mut info = LayerNode::default();
        if has_tag {
            info.provides = nil_types(1);
        }
        info
    }

    // Go: providers_test.go tagPredicate
    /// Returns true for nodes where Provides is non-empty.
    fn tag_predicate(node: &LayerNode) -> bool {
        !node.provides.is_empty()
    }

    /// A graph with one node per tag and the given edges, and the
    /// walkLeavesMatching result count from node 0.
    fn walk_count(tags: &[bool], edges: &[(usize, usize)]) -> usize {
        let mut g: LayerGraph = LayerGraph::new();
        let nodes: Vec<NodeIndex> = tags
            .iter()
            .map(|&tag| g.add_node(make_node_info(tag)))
            .collect();
        for &(source, target) in edges {
            g.add_edge(nodes[source], nodes[target], LayerGraphEdgeInfo::default());
        }
        walk_leaves_matching(&g, &[nodes[0]], &mut tag_predicate).len()
    }

    // Go: providers_test.go TestWalkLeavesMatching
    #[test]
    fn walk_leaves_matching_cases() {
        // single node that matches
        assert_eq!(walk_count(&[true], &[]), 1);
        // single node that does not match
        assert_eq!(walk_count(&[false], &[]), 0);
        // linear chain, all match, emits deepest: root -> middle -> leaf
        assert_eq!(walk_count(&[true, true, true], &[(0, 1), (1, 2)]), 1);
        // linear chain, only root matches
        assert_eq!(walk_count(&[true, false, false], &[(0, 1), (1, 2)]), 1);
        // branching graph, multiple leaves match: root -> left, root -> right
        assert_eq!(walk_count(&[true, true, true], &[(0, 1), (0, 2)]), 2);
        // no nodes match predicate
        assert_eq!(walk_count(&[false, false], &[(0, 1)]), 0);
        // diamond graph, all match, emits only sink: A -> B, A -> C, B -> D, C -> D
        assert_eq!(
            walk_count(&[true, true, true, true], &[(0, 1), (0, 2), (1, 3), (2, 3)]),
            1
        );
    }

    // Go: types_test.go TestLayerGraphEdgeInfoMarshalJSON
    #[test]
    fn layer_graph_edge_info_marshal_json_cases() {
        let edge = |relationship, index| LayerGraphEdgeInfo {
            relationship,
            index,
        };
        let (call, array) = (EdgeRelationship::Call, EdgeRelationship::ArrayLiteral);
        let tests = [
            (
                "call edge",
                edge(call, 0),
                r#"{"relationship":"call","argumentIndex":0}"#,
            ),
            (
                "call edge with index 2",
                edge(call, 2),
                r#"{"relationship":"call","argumentIndex":2}"#,
            ),
            (
                "pipe edge",
                edge(EdgeRelationship::Pipe, 0),
                r#"{"relationship":"pipe"}"#,
            ),
            (
                "arrayLiteral edge",
                edge(array, 0),
                r#"{"relationship":"arrayLiteral","index":0}"#,
            ),
            (
                "arrayLiteral edge with index 3",
                edge(array, 3),
                r#"{"relationship":"arrayLiteral","index":3}"#,
            ),
            (
                "symbol edge",
                edge(EdgeRelationship::Symbol, 0),
                r#"{"relationship":"symbol"}"#,
            ),
        ];
        for (name, edge, expected) in tests {
            assert_eq!(edge.marshal_json(), expected, "{name}");
        }
    }

    // Go: magic_test.go makeOutlineNode
    // makeOutlineNode creates a LayerNode for testing with the given
    // number of provides and requires (using nil types, sufficient for ordering tests).
    // PORT: Go makes a bare CallExpression node; the port makes an identifier
    // (also an expression), one new node per call as in Go.
    fn make_outline_node(f: &NodeFactory, num_provides: usize, num_requires: usize) -> LayerNode {
        let node = f.new_identifier("n");
        LayerNode {
            node,
            display_node: node,
            is_layer: true,
            provides: nil_types(num_provides),
            actual_provides: nil_types(num_provides),
            requires: nil_types(num_requires),
        }
    }

    // Go: magic_test.go TestCompareNodesByOrder
    #[test]
    fn compare_nodes_by_order_counts() {
        let mut g: LayerGraph = LayerGraph::new();

        // Node A: 3 provides, 1 requires
        let idx_a = g.add_node(LayerNode {
            provides: nil_types(3),
            requires: nil_types(1),
            ..Default::default()
        });
        // Node B: 1 provides, 2 requires
        let idx_b = g.add_node(LayerNode {
            provides: nil_types(1),
            requires: nil_types(2),
            ..Default::default()
        });
        // Node C: 3 provides, 3 requires
        let idx_c = g.add_node(LayerNode {
            provides: nil_types(3),
            requires: nil_types(3),
            ..Default::default()
        });

        // A (3 provides) should come before B (1 provides) — compare returns negative
        let cmp = compare_nodes_by_order(&g, idx_a, idx_b);
        assert!(cmp < 0, "expected A < B (more provides first), got {cmp}");

        // B (1 provides) should come after A (3 provides) — compare returns positive
        let cmp = compare_nodes_by_order(&g, idx_b, idx_a);
        assert!(cmp > 0, "expected B > A, got {cmp}");

        // A (3 provides, 1 requires) vs C (3 provides, 3 requires) — tiebreak by requires
        let cmp = compare_nodes_by_order(&g, idx_a, idx_c);
        assert!(
            cmp > 0,
            "expected A > C (C has more requires, so C first), got {cmp}"
        );
    }

    // Go: magic_test.go TestCompareNodesByOrderLayerShapes
    #[test]
    fn compare_nodes_by_order_layer_shapes() {
        let f = NodeFactory::new();
        let mut g: LayerGraph = LayerGraph::new();

        let both_provides_and_requires = g.add_node(make_outline_node(&f, 1, 1));
        let only_provides = g.add_node(make_outline_node(&f, 1, 0));
        let no_provides_or_requires = g.add_node(make_outline_node(&f, 0, 0));
        let only_requires = g.add_node(make_outline_node(&f, 0, 1));

        let ordered = [
            both_provides_and_requires,
            only_provides,
            no_provides_or_requires,
            only_requires,
        ];
        for i in 0..ordered.len() - 1 {
            let cmp = compare_nodes_by_order(&g, ordered[i], ordered[i + 1]);
            assert!(
                cmp < 0,
                "expected node at order {i} to sort before order {}, got {cmp}",
                i + 1
            );
        }
    }

    // Go: magic_test.go TestDFSPostOrderWithOrder
    #[test]
    fn dfs_post_order_with_order_children_first() {
        // Build a small graph:
        //   A (3 provides) -> B (1 provides)
        //   A -> C (2 provides)
        //   B -> D (0 provides)
        let f = NodeFactory::new();
        let mut g: LayerGraph = LayerGraph::new();

        let idx_a = g.add_node(make_outline_node(&f, 3, 0));
        let idx_b = g.add_node(make_outline_node(&f, 1, 0));
        let idx_c = g.add_node(make_outline_node(&f, 2, 0));
        let idx_d = g.add_node(make_outline_node(&f, 0, 0));

        g.add_edge(idx_a, idx_b, LayerGraphEdgeInfo::default());
        g.add_edge(idx_a, idx_c, LayerGraphEdgeInfo::default());
        g.add_edge(idx_b, idx_d, LayerGraphEdgeInfo::default());

        let result = dfs_post_order_with_order(&g, &[idx_a]);

        // Post-order: children before parents
        // A's neighbors sorted by provides desc: C (2) before B (1)
        // Visiting C first (post-order): C has no children -> emit C
        // Then B: B has child D -> emit D, then B
        // Finally A
        // Expected order: C, D, B, A
        assert_eq!(result.len(), 4, "expected 4 nodes");

        let expected_provides = [2, 0, 1, 3];
        for (i, expected) in expected_provides.into_iter().enumerate() {
            assert_eq!(
                result[i].provides.len(),
                expected,
                "result[{i}] expected {expected} provides"
            );
        }
    }

    // Go: magic_test.go TestDFSPostOrderWithOrderMultipleRoots
    #[test]
    fn dfs_post_order_with_order_multiple_roots() {
        let f = NodeFactory::new();
        let mut g: LayerGraph = LayerGraph::new();

        let idx_a = g.add_node(make_outline_node(&f, 3, 0));
        let idx_b = g.add_node(make_outline_node(&f, 1, 0));

        // Two disconnected roots, sorted by provides desc: A (3) before B (1)
        let result = dfs_post_order_with_order(&g, &[idx_a, idx_b]);

        assert_eq!(result.len(), 2, "expected 2 nodes");
        // Start order is reversed on stack, so B pushed first, A on top
        // A popped first -> emitted first, then B
        assert_eq!(
            result[0].provides.len(),
            3,
            "expected first node to have 3 provides"
        );
        assert_eq!(
            result[1].provides.len(),
            1,
            "expected second node to have 1 provides"
        );
    }

    // Go: magic_test.go TestConvertOutlineGraphToLayerMagicOrdersUnrelatedLayers
    // PORT: Go calls `ConvertOutlineGraphToLayerMagic(nil, g, nil)`; with no
    // target types the type parser is not used, so the port calls the part
    // after the unroll step with no output types.
    #[test]
    fn convert_outline_graph_to_layer_magic_orders_unrelated_layers() {
        let f = NodeFactory::new();
        let mut g: LayerGraph = LayerGraph::new();

        let both_provides_and_requires = make_outline_node(&f, 1, 1);
        let only_provides = make_outline_node(&f, 1, 0);
        let no_provides_or_requires = make_outline_node(&f, 0, 0);
        let only_requires = make_outline_node(&f, 0, 1);

        // Add nodes in an order that differs from the expected composition order to
        // verify unrelated roots are sorted by their layer shape, not source order.
        g.add_node(no_provides_or_requires.clone());
        g.add_node(only_requires.clone());
        g.add_node(only_provides.clone());
        g.add_node(both_provides_and_requires.clone());

        let result = layer_magic_from_output_types(g, &[]);
        assert_eq!(result.nodes.len(), 4, "expected 4 nodes");

        let expected = [
            both_provides_and_requires,
            only_provides,
            no_provides_or_requires,
            only_requires,
        ];
        for (i, expected_node) in expected.iter().enumerate() {
            assert!(
                result.nodes[i].layer.node == expected_node.node,
                "result[{i}] expected provides={} requires={}, got provides={} requires={}",
                expected_node.provides.len(),
                expected_node.requires.len(),
                result.nodes[i].layer.provides.len(),
                result.nodes[i].layer.requires.len(),
            );
        }
    }

    // Go: magic_test.go TestNeighborsOutgoingSorted
    #[test]
    fn neighbors_outgoing_sorted_by_provides() {
        let f = NodeFactory::new();
        let mut g: LayerGraph = LayerGraph::new();

        let idx_a = g.add_node(make_outline_node(&f, 0, 0));
        let idx_b = g.add_node(make_outline_node(&f, 1, 0));
        let idx_c = g.add_node(make_outline_node(&f, 3, 0));
        let idx_d = g.add_node(make_outline_node(&f, 2, 0));

        g.add_edge(idx_a, idx_b, LayerGraphEdgeInfo::default());
        g.add_edge(idx_a, idx_c, LayerGraphEdgeInfo::default());
        g.add_edge(idx_a, idx_d, LayerGraphEdgeInfo::default());

        let neighbors = neighbors_outgoing_sorted(&g, idx_a);

        // Should be sorted by provides desc: C (3), D (2), B (1)
        assert_eq!(neighbors.len(), 3, "expected 3 neighbors");
        assert_eq!(
            neighbors[0], idx_c,
            "expected first neighbor to be C (3 provides)"
        );
        assert_eq!(
            neighbors[1], idx_d,
            "expected second neighbor to be D (2 provides)"
        );
        assert_eq!(
            neighbors[2], idx_b,
            "expected third neighbor to be B (1 provides)"
        );
    }
}
