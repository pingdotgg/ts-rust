//! Port of Effect-TS/tsgo `internal/graph/graph.go`: a generic directed
//! graph data structure for modeling typed relationships between nodes.
//!
//! PORT: Go keeps nodes and edges in maps and sorts the keys before every
//! ordered walk. The port keeps them in `BTreeMap`s, whose iteration order
//! is the sorted key order. Go `iter.Seq2` walks become iterators of
//! `(index, &data)`. Go functions that no rule uses (the traversals, the
//! searches, the maps and the filters) are not ported.

use crate::prelude::*;
use std::collections::BTreeMap;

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
/// It uses adjacency lists backed by maps for O(1) lookups.
pub struct Graph<N, E> {
    pub nodes: BTreeMap<NodeIndex, N>,
    pub edges: BTreeMap<EdgeIndex, Edge<E>>,
    pub adjacency: FxHashMap<NodeIndex, Vec<EdgeIndex>>,
    pub reverse_adjacency: FxHashMap<NodeIndex, Vec<EdgeIndex>>,
    pub next_node_index: NodeIndex,
    pub next_edge_index: EdgeIndex,
}

impl<N, E> Default for Graph<N, E> {
    fn default() -> Self {
        Self::new()
    }
}

/// Go `removeFromSlice`: removes the first occurrence of `val` from `slice`.
#[must_use]
pub fn remove_from_slice(mut slice: Vec<EdgeIndex>, val: EdgeIndex) -> Vec<EdgeIndex> {
    for (i, v) in slice.iter().enumerate() {
        if *v == val {
            slice.remove(i);
            return slice;
        }
    }
    slice
}

impl<N, E> Graph<N, E> {
    /// Go `New`: creates an empty directed graph.
    #[must_use]
    pub fn new() -> Self {
        Graph {
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            adjacency: FxHashMap::default(),
            reverse_adjacency: FxHashMap::default(),
            next_node_index: 0,
            next_edge_index: 0,
        }
    }

    /// Go `AddNode`: adds a node with the given data and returns its index.
    pub fn add_node(&mut self, data: N) -> NodeIndex {
        let idx = self.next_node_index;
        self.nodes.insert(idx, data);
        self.adjacency.insert(idx, Vec::new());
        self.reverse_adjacency.insert(idx, Vec::new());
        self.next_node_index += 1;
        idx
    }

    /// Go `GetNode`: the data for the node at the given index. `None` is the
    /// Go `false` result: the node does not exist.
    #[must_use]
    pub fn get_node(&self, index: NodeIndex) -> Option<&N> {
        self.nodes.get(&index)
    }

    /// Go `HasNode`: true if a node with the given index exists.
    #[must_use]
    pub fn has_node(&self, index: NodeIndex) -> bool {
        self.nodes.contains_key(&index)
    }

    /// Go `RemoveNode`: removes the node at the given index and all its
    /// incident edges.
    pub fn remove_node(&mut self, index: NodeIndex) {
        if !self.has_node(index) {
            return;
        }

        // Collect all edge indices to remove (deduplicate since self-loops appear in both lists)
        let mut edge_set: FxHashSet<EdgeIndex> = FxHashSet::default();
        for ei in self.adjacency.get(&index).into_iter().flatten() {
            edge_set.insert(*ei);
        }
        for ei in self.reverse_adjacency.get(&index).into_iter().flatten() {
            edge_set.insert(*ei);
        }

        // Remove each edge from the opposite node's adjacency lists and from edges map
        for ei in edge_set {
            // PORT: Go reads a missing edge as the zero `Edge` (source and
            // target 0).
            let (source, target) = match self.edges.get(&ei) {
                Some(edge) => (edge.source, edge.target),
                None => (0, 0),
            };
            if source != index {
                let list = self.adjacency.remove(&source).unwrap_or_default();
                self.adjacency.insert(source, remove_from_slice(list, ei));
            }
            if target != index {
                let list = self.reverse_adjacency.remove(&target).unwrap_or_default();
                self.reverse_adjacency
                    .insert(target, remove_from_slice(list, ei));
            }
            self.edges.remove(&ei);
        }

        self.nodes.remove(&index);
        self.adjacency.remove(&index);
        self.reverse_adjacency.remove(&index);
    }

    /// Go `NodeCount`: the number of nodes in the graph.
    #[must_use]
    pub fn node_count(&self) -> i32 {
        self.nodes.len() as i32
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
        let idx = self.next_edge_index;
        self.edges.insert(
            idx,
            Edge {
                source,
                target,
                data,
            },
        );
        self.adjacency.entry(source).or_default().push(idx);
        self.reverse_adjacency.entry(target).or_default().push(idx);
        self.next_edge_index += 1;
        idx
    }

    /// Go `HasEdge`: true if there is an edge from source to target.
    #[must_use]
    pub fn has_edge(&self, source: NodeIndex, target: NodeIndex) -> bool {
        for ei in self.adjacency.get(&source).into_iter().flatten() {
            // PORT: Go reads a missing edge as the zero `Edge` (target 0).
            let edge_target = self.edges.get(ei).map_or(0, |e| e.target);
            if edge_target == target {
                return true;
            }
        }
        false
    }

    /// Go `Nodes`: iterates all nodes as (index, data) pairs, sorted by index.
    pub fn nodes(&self) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        self.nodes.iter().map(|(k, v)| (*k, v))
    }

    /// Go `Edges`: iterates all edges as (index, edge) pairs, sorted by index.
    pub fn edges(&self) -> impl Iterator<Item = (EdgeIndex, &Edge<E>)> + '_ {
        self.edges.iter().map(|(k, v)| (*k, v))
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
        let adj_list = if direction == Direction::Incoming {
            self.reverse_adjacency.get(&node_index)
        } else {
            self.adjacency.get(&node_index)
        };
        let adj_list: &[EdgeIndex] = adj_list.map(Vec::as_slice).unwrap_or(&[]);
        let mut result = Vec::with_capacity(adj_list.len());
        for ei in adj_list {
            if let Some(edge) = self.edges.get(ei) {
                if direction == Direction::Incoming {
                    result.push(edge.source);
                } else {
                    result.push(edge.target);
                }
            }
        }
        result
    }

    /// Go `Externals`: all nodes with no edges in the given direction, in
    /// index order. `Externals(Outgoing)` yields sink/leaf nodes (no
    /// outgoing edges). `Externals(Incoming)` yields source/root nodes (no
    /// incoming edges).
    pub fn externals(&self, direction: Direction) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        self.nodes.iter().filter_map(move |(k, data)| {
            let adj_list = if direction == Direction::Incoming {
                self.reverse_adjacency.get(k)
            } else {
                self.adjacency.get(k)
            };
            if adj_list.map_or(0, Vec::len) == 0 {
                Some((*k, data))
            } else {
                None
            }
        })
    }

    /// Go `Neighbors`: all neighbor node indices (union of outgoing targets
    /// and incoming sources), deduplicated and sorted by index for
    /// determinism.
    #[must_use]
    pub fn neighbors(&self, node_index: NodeIndex) -> Vec<NodeIndex> {
        let mut seen: FxHashSet<NodeIndex> = FxHashSet::default();
        for ei in self.adjacency.get(&node_index).into_iter().flatten() {
            if let Some(edge) = self.edges.get(ei) {
                seen.insert(edge.target);
            }
        }
        for ei in self
            .reverse_adjacency
            .get(&node_index)
            .into_iter()
            .flatten()
        {
            if let Some(edge) = self.edges.get(ei) {
                seen.insert(edge.source);
            }
        }
        let mut result: Vec<NodeIndex> = seen.into_iter().collect();
        crate::gostd::slices::stable_sort_by(&mut result, Ord::cmp);
        result
    }

    /// Go `Reverse`: reverses the direction of all edges in the graph
    /// in-place.
    pub fn reverse(&mut self) {
        for edge in self.edges.values_mut() {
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

/// Go `Clone`: a deep copy of the graph. Node and edge data values are
/// shallow-copied, but all internal maps and slices are independently
/// allocated.
impl<N: Clone, E: Clone> Clone for Graph<N, E> {
    fn clone(&self) -> Self {
        let mut c = Graph {
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            adjacency: FxHashMap::with_capacity_and_hasher(
                self.adjacency.len(),
                Default::default(),
            ),
            reverse_adjacency: FxHashMap::with_capacity_and_hasher(
                self.reverse_adjacency.len(),
                Default::default(),
            ),
            next_node_index: self.next_node_index,
            next_edge_index: self.next_edge_index,
        };
        c.nodes
            .extend(self.nodes.iter().map(|(k, v)| (*k, v.clone())));
        c.edges
            .extend(self.edges.iter().map(|(k, v)| (*k, v.clone())));
        for (k, v) in &self.adjacency {
            c.adjacency.insert(*k, v.clone());
        }
        for (k, v) in &self.reverse_adjacency {
            c.reverse_adjacency.insert(*k, v.clone());
        }
        c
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
