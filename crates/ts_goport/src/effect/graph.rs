//! Port of Effect-TS/tsgo `internal/graph/graph.go`: a generic directed
//! graph data structure for modeling typed relationships between nodes.
//!
//! PORT: Go keeps nodes and edges in maps and sorts the keys before every
//! ordered walk. The keys count up from 0, so the port keeps them in `Vec`s,
//! whose iteration order is the sorted key order. Go `iter.Seq2` walks become
//! iterators of `(index, &data)`. Go functions that no rule uses (the
//! traversals, the searches, the maps and the filters) are not ported.

use crate::prelude::*;

/// Go `NodeIndex`: identifies a node in the graph. Indices are
/// auto-incremented and never reused.
pub type NodeIndex = i32;

/// Go `EdgeIndex`: identifies an edge in the graph. Indices are
/// auto-incremented and never reused.
pub type EdgeIndex = i32;

/// Go `Direction`: the direction of traversal or query.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    /// Follows edges from source to target.
    Outgoing,
    /// Follows edges from target to source.
    Incoming,
}

impl Direction {
    /// The Go string value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Outgoing => "Outgoing",
            Direction::Incoming => "Incoming",
        }
    }
}

/// Go `Edge`: a directed edge between two nodes with associated data.
#[derive(Clone, Debug)]
pub struct Edge<E> {
    pub source: NodeIndex,
    pub target: NodeIndex,
    pub data: E,
}

/// Go `MermaidOptions`: configures Mermaid flowchart rendering.
/// A `None` callback is a Go nil func.
pub struct MermaidOptions<'a, N, E> {
    pub node_label: Option<Box<dyn Fn(&N) -> String + 'a>>,
    pub node_shape: Option<Box<dyn Fn(&N) -> (String, String) + 'a>>,
    pub edge_label: Option<Box<dyn Fn(&E) -> String + 'a>>,
    pub edge_shape: Option<Box<dyn Fn(&E) -> (String, String) + 'a>>,
    pub direction: String,
}

impl<N, E> Default for MermaidOptions<'_, N, E> {
    fn default() -> Self {
        MermaidOptions {
            node_label: None,
            node_shape: None,
            edge_label: None,
            edge_shape: None,
            direction: String::new(),
        }
    }
}

/// Go `Graph`: a generic directed graph with typed node and edge data.
/// It uses adjacency lists for O(1) lookups.
// PORT: slot `i` of a `Vec` is the Go map entry with key `i`. `None` is a
// node or an edge that was removed. The Go next indices are the lengths.
#[derive(Clone)]
pub struct Graph<N, E> {
    nodes: Vec<Option<N>>,
    edges: Vec<Option<Edge<E>>>,
    adjacency: Vec<Vec<EdgeIndex>>,
    reverse_adjacency: Vec<Vec<EdgeIndex>>,
}

impl<N, E> Default for Graph<N, E> {
    fn default() -> Self {
        Self::new()
    }
}

/// Go `removeFromSlice`: removes the first occurrence of `val` from `slice`.
fn remove_from_slice(slice: &mut Vec<EdgeIndex>, val: EdgeIndex) {
    if let Some(i) = slice.iter().position(|v| *v == val) {
        slice.remove(i);
    }
}

/// The (index, value) pairs of the slots that hold a value.
fn entries<T>(slots: &[Option<T>]) -> impl Iterator<Item = (i32, &T)> {
    (0..)
        .zip(slots)
        .filter_map(|(i, slot)| Some((i, slot.as_ref()?)))
}

impl<N, E> Graph<N, E> {
    /// Go `New`: creates an empty directed graph.
    #[must_use]
    pub fn new() -> Self {
        Graph {
            nodes: Vec::new(),
            edges: Vec::new(),
            adjacency: Vec::new(),
            reverse_adjacency: Vec::new(),
        }
    }

    /// The edges of a node: the outgoing ones, or the incoming ones. None
    /// for a node that does not exist.
    fn adjacent(&self, node: NodeIndex, direction: Direction) -> &[EdgeIndex] {
        let lists = match direction {
            Direction::Outgoing => &self.adjacency,
            Direction::Incoming => &self.reverse_adjacency,
        };
        lists.get(node as usize).map_or(&[], Vec::as_slice)
    }

    /// Go `AddNode`: adds a node with the given data and returns its index.
    pub fn add_node(&mut self, data: N) -> NodeIndex {
        let idx = self.nodes.len() as NodeIndex;
        self.nodes.push(Some(data));
        self.adjacency.push(Vec::new());
        self.reverse_adjacency.push(Vec::new());
        idx
    }

    /// Go `GetNode`: the data for the node at the given index. `None` is the
    /// Go `false` result: the node does not exist.
    #[must_use]
    pub fn get_node(&self, index: NodeIndex) -> Option<&N> {
        self.nodes.get(index as usize)?.as_ref()
    }

    /// Go `HasNode`: true if a node with the given index exists.
    #[must_use]
    pub fn has_node(&self, index: NodeIndex) -> bool {
        self.get_node(index).is_some()
    }

    /// Go `RemoveEdge`: removes the edge at the given index.
    fn remove_edge(&mut self, index: EdgeIndex) {
        let Some(edge) = self.edges.get_mut(index as usize).and_then(Option::take) else {
            return;
        };
        remove_from_slice(&mut self.adjacency[edge.source as usize], index);
        remove_from_slice(&mut self.reverse_adjacency[edge.target as usize], index);
    }

    /// Go `RemoveNode`: removes the node at the given index and all its
    /// incident edges.
    pub fn remove_node(&mut self, index: NodeIndex) {
        if !self.has_node(index) {
            return;
        }

        // A self-loop appears in both lists: its second removal is a no-op.
        let incoming = self.adjacent(index, Direction::Incoming);
        let edges = [self.adjacent(index, Direction::Outgoing), incoming].concat();
        for ei in edges {
            self.remove_edge(ei);
        }
        self.nodes[index as usize] = None;
    }

    /// Go `NodeCount`: the number of nodes in the graph.
    #[must_use]
    pub fn node_count(&self) -> i32 {
        self.nodes().count() as i32
    }

    /// Go `AddEdge`: adds a directed edge from source to target with the
    /// given data. It panics if either source or target does not exist.
    pub fn add_edge(&mut self, source: NodeIndex, target: NodeIndex, data: E) -> EdgeIndex {
        if !self.has_node(source) {
            panic!("graph: source node does not exist");
        }
        if !self.has_node(target) {
            panic!("graph: target node does not exist");
        }
        let idx = self.edges.len() as EdgeIndex;
        self.edges.push(Some(Edge {
            source,
            target,
            data,
        }));
        self.adjacency[source as usize].push(idx);
        self.reverse_adjacency[target as usize].push(idx);
        idx
    }

    /// Go `HasEdge`: true if there is an edge from source to target.
    #[must_use]
    pub fn has_edge(&self, source: NodeIndex, target: NodeIndex) -> bool {
        self.neighbors_directed(source, Direction::Outgoing)
            .contains(&target)
    }

    /// Go `Nodes`: iterates all nodes as (index, data) pairs, sorted by index.
    pub fn nodes(&self) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        entries(&self.nodes)
    }

    /// Go `Edges`: iterates all edges as (index, edge) pairs, sorted by index.
    pub fn edges(&self) -> impl Iterator<Item = (EdgeIndex, &Edge<E>)> + '_ {
        entries(&self.edges)
    }

    /// Go `NeighborsDirected`: the neighbor node indices reachable via edges
    /// in the given direction. For Outgoing, returns target nodes. For
    /// Incoming, returns source nodes. Does not deduplicate: if multiple
    /// edges connect to the same neighbor, it appears multiple times.
    #[must_use]
    pub fn neighbors_directed(
        &self,
        node_index: NodeIndex,
        direction: Direction,
    ) -> Vec<NodeIndex> {
        self.edge_ends(self.adjacent(node_index, direction), direction)
    }

    /// The node at the far end of each edge, in the given direction.
    fn edge_ends(&self, edges: &[EdgeIndex], direction: Direction) -> Vec<NodeIndex> {
        let end = |edge: &Edge<E>| match direction {
            Direction::Incoming => edge.source,
            Direction::Outgoing => edge.target,
        };
        let edges = edges
            .iter()
            .filter_map(|&ei| self.edges.get(ei as usize)?.as_ref());
        edges.map(end).collect()
    }

    /// Go `Externals`: all nodes with no edges in the given direction, in
    /// index order. `Externals(Outgoing)` yields sink/leaf nodes (no
    /// outgoing edges). `Externals(Incoming)` yields source/root nodes (no
    /// incoming edges).
    pub fn externals(&self, direction: Direction) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        self.nodes()
            .filter(move |&(k, _)| self.adjacent(k, direction).is_empty())
    }

    /// Go `Neighbors`: all neighbor node indices (union of outgoing targets
    /// and incoming sources), deduplicated and sorted by index for
    /// determinism.
    #[must_use]
    pub fn neighbors(&self, node_index: NodeIndex) -> Vec<NodeIndex> {
        let mut result = self.neighbors_directed(node_index, Direction::Outgoing);
        result.extend(self.neighbors_directed(node_index, Direction::Incoming));
        crate::gostd::slices::stable_sort_by(&mut result, Ord::cmp);
        result.dedup();
        result
    }

    /// Go `Reverse`: reverses the direction of all edges in the graph
    /// in-place.
    pub fn reverse(&mut self) {
        for edge in self.edges.iter_mut().flatten() {
            std::mem::swap(&mut edge.source, &mut edge.target);
        }
        std::mem::swap(&mut self.adjacency, &mut self.reverse_adjacency);
    }

    /// Go `ToMermaid`: renders the graph as a Mermaid flowchart diagram
    /// string.
    #[must_use]
    pub fn to_mermaid(&self, options: MermaidOptions<'_, N, E>) -> String {
        let direction = if options.direction.is_empty() {
            "TB"
        } else {
            options.direction.as_str()
        };
        // PORT: a Go nil callback is replaced by its default here, at the
        // call, instead of a stored default func.
        let node_label = |data: &N| -> String {
            match &options.node_label {
                Some(f) => f(data),
                // PORT: Go `fmt.Sprint(data)` has no generic port.
                None => unported!("fmt.Sprint"),
            }
        };
        let node_shape = |data: &N| -> (String, String) {
            match &options.node_shape {
                Some(f) => f(data),
                None => ("[".to_string(), "]".to_string()),
            }
        };
        let edge_label = |data: &E| -> String {
            match &options.edge_label {
                Some(f) => f(data),
                // PORT: Go `fmt.Sprint(data)` has no generic port.
                None => unported!("fmt.Sprint"),
            }
        };
        let edge_shape = |data: &E| -> (String, String) {
            match &options.edge_shape {
                Some(f) => f(data),
                None => ("-->".to_string(), String::new()),
            }
        };

        let mut lines: Vec<String> = Vec::new();
        lines.push(format!("flowchart {direction}"));

        // Nodes in index order
        for (idx, data) in self.nodes() {
            let label = escape_mermaid_label(&node_label(data));
            let (open, close_shape) = node_shape(data);
            lines.push(format!("  {idx}{open}\"{label}\"{close_shape}"));
        }

        // Edges in index order
        for (_, edge) in self.edges() {
            let label = escape_mermaid_label(&edge_label(&edge.data));
            let (open, close_shape) = edge_shape(&edge.data);
            if !label.is_empty() {
                lines.push(format!(
                    "  {} {open}|\"{label}\"|{close_shape} {}",
                    edge.source, edge.target
                ));
            } else {
                lines.push(format!(
                    "  {} {open}{close_shape} {}",
                    edge.source, edge.target
                ));
            }
        }

        lines.join("\n")
    }
}

/// Go `escapeMermaidLabel`: escapes special characters in a Mermaid label.
#[must_use]
pub fn escape_mermaid_label(label: &str) -> String {
    let mut label = label.replace('#', "#35;");
    label = label.replace('"', "#quot;");
    label = label.replace('<', "#lt;");
    label = label.replace('>', "#gt;");
    label = label.replace('&', "#amp;");
    label = label.replace('[', "#91;");
    label = label.replace(']', "#93;");
    label = label.replace('{', "#123;");
    label = label.replace('}', "#125;");
    label = label.replace('(', "#40;");
    label = label.replace(')', "#41;");
    label = label.replace('|', "#124;");
    label = label.replace('\\', "#92;");
    label = label.replace('\n', "<br/>");
    label
}
