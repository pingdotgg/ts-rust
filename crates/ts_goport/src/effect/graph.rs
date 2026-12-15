//! Port of Effect-TS/tsgo `internal/graph/graph.go`: a generic directed
//! graph data structure for modeling typed relationships between nodes.
//!
//! PORT: Go keeps nodes and edges in maps and sorts the keys before every
//! ordered walk. The keys count up from 0, so the port keeps them in `Vec`s,
//! whose iteration order is the sorted key order. Go functions that no rule
//! uses (the traversals, the searches, the maps and the filters) are not
//! ported.

/// Go `NodeIndex`: identifies a node in the graph. Indices are
/// auto-incremented and never reused.
pub type NodeIndex = i32;

/// Go `Direction`: the direction of traversal or query.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    /// Follows edges from source to target.
    Outgoing,
    /// Follows edges from target to source.
    Incoming,
}

/// Go `Edge`: a directed edge between two nodes with associated data.
#[derive(Clone, Copy, Debug)]
pub struct Edge<E> {
    pub source: NodeIndex,
    pub target: NodeIndex,
    pub data: E,
}

/// Go `Graph`. The edges are in the order in which they were added.
pub struct Graph<N, E> {
    nodes: Vec<Option<N>>,
    edges: Vec<Edge<E>>,
}

impl<N, E> Graph<N, E> {
    #[must_use]
    pub fn new() -> Self {
        Graph {
            nodes: Vec::new(),
            edges: Vec::new(),
        }
    }

    pub fn add_node(&mut self, data: N) -> NodeIndex {
        self.nodes.push(Some(data));
        self.node_count() - 1
    }

    #[must_use]
    pub fn get_node(&self, index: NodeIndex) -> Option<&N> {
        self.nodes.get(index as usize)?.as_ref()
    }

    /// Removes the node and its edges.
    pub fn remove_node(&mut self, index: NodeIndex) {
        self.edges
            .retain(|edge| edge.source != index && edge.target != index);
        self.nodes[index as usize] = None;
    }

    /// The number of nodes that were ever added.
    #[must_use]
    pub fn node_count(&self) -> NodeIndex {
        self.nodes.len() as NodeIndex
    }

    pub fn add_edge(&mut self, source: NodeIndex, target: NodeIndex, data: E) {
        self.edges.push(Edge {
            source,
            target,
            data,
        });
    }

    #[must_use]
    pub fn has_edge(&self, source: NodeIndex, target: NodeIndex) -> bool {
        self.edges
            .iter()
            .any(|edge| edge.source == source && edge.target == target)
    }

    /// The nodes in the order of their index.
    pub fn nodes(&self) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        let nodes = (0..).zip(&self.nodes);
        nodes.filter_map(|(index, node)| Some((index, node.as_ref()?)))
    }

    #[must_use]
    pub fn edges(&self) -> &[Edge<E>] {
        &self.edges
    }

    #[must_use]
    pub fn neighbors_directed(&self, node: NodeIndex, direction: Direction) -> Vec<NodeIndex> {
        let ends = self.edges.iter().map(|edge| match direction {
            Direction::Outgoing => (edge.source, edge.target),
            Direction::Incoming => (edge.target, edge.source),
        });
        ends.filter(|&(from, _)| from == node)
            .map(|(_, to)| to)
            .collect()
    }

    /// The nodes that have no edges in this direction.
    pub fn externals(&self, direction: Direction) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        self.nodes()
            .filter(move |&(node, _)| self.neighbors_directed(node, direction).is_empty())
    }

    pub fn reverse(&mut self) {
        for edge in &mut self.edges {
            std::mem::swap(&mut edge.source, &mut edge.target);
        }
    }
}
