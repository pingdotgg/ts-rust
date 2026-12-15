//! Port of Effect-TS/tsgo `internal/graph/graph.go`: a generic directed
//! graph data structure for modeling typed relationships between nodes.
//!
//! PORT: Go keeps nodes and edges in maps and sorts the keys before every
//! ordered walk. The keys count up from 0, so the port keeps them in `Vec`s,
//! whose iteration order is the sorted key order. Go walks of the unsorted maps (`Reverse`,
//! `FilterNodes`, `FilterEdges`, `MapNodes`, `MapEdges`) have no defined
//! order; the port walks them in index order, which is one of Go's orders.
//! Go `iter.Seq2` walks become iterators of `(index, &data)`. The traversals
//! (`DFS`, `DFSPostOrder`, `BFS`, `Topo`) compute the whole order first; they
//! have no side effects, so a caller that stops early sees the same items.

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

/// Go `TraversalConfig`: configures traversal algorithms (DFS, BFS, etc.).
/// When `start` is empty, defaults to all source nodes (nodes with no
/// incoming edges). When `direction` is empty (Go `""`, here `None`),
/// defaults to `Outgoing`.
#[derive(Clone, Debug, Default)]
pub struct TraversalConfig {
    pub start: Vec<NodeIndex>,
    pub direction: Option<Direction>,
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

/// Go `isAcyclicStackEntry`: used by `IsAcyclic` for iterative DFS cycle
/// detection.
#[derive(Clone, Copy, Debug)]
pub struct IsAcyclicStackEntry {
    pub node: NodeIndex,
    pub neighbor_idx: i32,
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

    /// Go `UpdateNode`: applies `f` to the data of the node at the given
    /// index. If the node does not exist, this is a no-op.
    pub fn update_node(&mut self, index: NodeIndex, f: impl FnOnce(N) -> N)
    where
        N: Clone,
    {
        if let Some(data) = self.get_node(index) {
            let data = f(data.clone());
            self.nodes[index as usize] = Some(data);
        }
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

    /// Go `GetEdge`: the edge at the given index. `None` is the Go `false`
    /// result: the edge does not exist.
    #[must_use]
    pub fn get_edge(&self, index: EdgeIndex) -> Option<&Edge<E>> {
        self.edges.get(index as usize)?.as_ref()
    }

    /// Go `HasEdge`: true if there is an edge from source to target.
    #[must_use]
    pub fn has_edge(&self, source: NodeIndex, target: NodeIndex) -> bool {
        self.neighbors_directed(source, Direction::Outgoing)
            .contains(&target)
    }

    /// Go `OutgoingEdges`: the edge indices for all outgoing edges from the
    /// given node. The returned indices preserve insertion order.
    #[must_use]
    pub fn outgoing_edges(&self, node_index: NodeIndex) -> Vec<EdgeIndex> {
        self.adjacent(node_index, Direction::Outgoing).to_vec()
    }

    /// Go `IncomingEdges`: the edge indices for all incoming edges to the
    /// given node. The returned indices preserve insertion order.
    #[must_use]
    pub fn incoming_edges(&self, node_index: NodeIndex) -> Vec<EdgeIndex> {
        self.adjacent(node_index, Direction::Incoming).to_vec()
    }

    /// Go `UpdateEdge`: applies `f` to the data of the edge at the given
    /// index. If the edge does not exist, this is a no-op.
    pub fn update_edge(&mut self, index: EdgeIndex, f: impl FnOnce(E) -> E)
    where
        E: Clone,
    {
        if let Some(Some(edge)) = self.edges.get_mut(index as usize) {
            edge.data = f(edge.data.clone());
        }
    }

    /// Go `RemoveEdge`: removes the edge at the given index.
    pub fn remove_edge(&mut self, index: EdgeIndex) {
        let Some(edge) = self.edges.get_mut(index as usize).and_then(Option::take) else {
            return;
        };
        remove_from_slice(&mut self.adjacency[edge.source as usize], index);
        remove_from_slice(&mut self.reverse_adjacency[edge.target as usize], index);
    }

    /// Go `EdgeCount`: the number of edges in the graph.
    #[must_use]
    pub fn edge_count(&self) -> i32 {
        self.edges().count() as i32
    }

    /// Go `Nodes`: iterates all nodes as (index, data) pairs, sorted by index.
    pub fn nodes(&self) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        entries(&self.nodes)
    }

    /// Go `Edges`: iterates all edges as (index, edge) pairs, sorted by index.
    pub fn edges(&self) -> impl Iterator<Item = (EdgeIndex, &Edge<E>)> + '_ {
        entries(&self.edges)
    }

    /// Go `FindNode`: the index of the first node (in index order) matching
    /// the predicate. Returns (0, false) if no node matches.
    pub fn find_node(&self, mut predicate: impl FnMut(&N) -> bool) -> (NodeIndex, bool) {
        for (k, data) in self.nodes() {
            if predicate(data) {
                return (k, true);
            }
        }
        (0, false)
    }

    /// Go `FindNodes`: the indices of all nodes matching the predicate, in
    /// index order.
    pub fn find_nodes(&self, mut predicate: impl FnMut(&N) -> bool) -> Vec<NodeIndex> {
        let mut result = Vec::new();
        for (k, data) in self.nodes() {
            if predicate(data) {
                result.push(k);
            }
        }
        result
    }

    /// Go `FindEdge`: the index of the first edge (in index order) matching
    /// the predicate. The predicate receives (edgeData, source, target).
    /// Returns (0, false) if no edge matches.
    pub fn find_edge(
        &self,
        mut predicate: impl FnMut(&E, NodeIndex, NodeIndex) -> bool,
    ) -> (EdgeIndex, bool) {
        for (k, edge) in self.edges() {
            if predicate(&edge.data, edge.source, edge.target) {
                return (k, true);
            }
        }
        (0, false)
    }

    /// Go `FindEdges`: the indices of all edges matching the predicate, in
    /// index order. The predicate receives (edgeData, source, target).
    pub fn find_edges(
        &self,
        mut predicate: impl FnMut(&E, NodeIndex, NodeIndex) -> bool,
    ) -> Vec<EdgeIndex> {
        let mut result = Vec::new();
        for (k, edge) in self.edges() {
            if predicate(&edge.data, edge.source, edge.target) {
                result.push(k);
            }
        }
        result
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
        let edges = edges.iter().filter_map(|&ei| self.get_edge(ei));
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

    /// Go `FilterNodes`: removes all nodes that do not satisfy the
    /// predicate. Incident edges of removed nodes are also removed.
    pub fn filter_nodes(&mut self, mut predicate: impl FnMut(&N) -> bool) {
        let mut to_remove: Vec<NodeIndex> = Vec::new();
        for (idx, data) in self.nodes() {
            if !predicate(data) {
                to_remove.push(idx);
            }
        }
        for idx in to_remove {
            self.remove_node(idx);
        }
    }

    /// Go `FilterEdges`: removes all edges whose data does not satisfy the
    /// predicate. All nodes are preserved.
    pub fn filter_edges(&mut self, mut predicate: impl FnMut(&E) -> bool) {
        let mut to_remove: Vec<EdgeIndex> = Vec::new();
        for (idx, edge) in self.edges() {
            if !predicate(&edge.data) {
                to_remove.push(idx);
            }
        }
        for idx in to_remove {
            self.remove_edge(idx);
        }
    }

    /// Go `MapNodes`: applies `f` to every node's data in-place.
    pub fn map_nodes(&mut self, mut f: impl FnMut(N) -> N)
    where
        N: Clone,
    {
        for data in self.nodes.iter_mut().flatten() {
            *data = f(data.clone());
        }
    }

    /// Go `MapEdges`: applies `f` to every edge's data in-place.
    pub fn map_edges(&mut self, mut f: impl FnMut(E) -> E)
    where
        E: Clone,
    {
        for edge in self.edges.iter_mut().flatten() {
            edge.data = f(edge.data.clone());
        }
    }

    /// Go `sortedNeighborsDirected`: neighbor node indices reachable via
    /// edges in the given direction, sorted by edge index for deterministic
    /// traversal order.
    fn sorted_neighbors_directed(
        &self,
        node_index: NodeIndex,
        direction: Direction,
    ) -> Vec<NodeIndex> {
        let mut sorted = self.adjacent(node_index, direction).to_vec();
        crate::gostd::slices::stable_sort_by(&mut sorted, Ord::cmp);
        self.edge_ends(&sorted, direction)
    }

    /// Go `resolveTraversalConfig`: the start nodes and direction for a
    /// traversal, applying defaults when the config fields are empty.
    fn resolve_traversal_config(&self, config: TraversalConfig) -> (Vec<NodeIndex>, Direction) {
        let direction = config.direction.unwrap_or(Direction::Outgoing);
        let mut start = config.start;
        if start.is_empty() {
            for (idx, _) in self.externals(Direction::Incoming) {
                start.push(idx);
            }
        }
        (start, direction)
    }

    /// The data of a visited node.
    /// PORT: Go `g.nodes[node]` gives the zero `N` for a start index that is
    /// not in the graph; the port panics there.
    fn node_data(&self, node: NodeIndex) -> &N {
        self.get_node(node).expect("a node of the graph")
    }

    /// Go `DFS`: an iterative pre-order depth-first search, yielding
    /// (index, data) pairs. Neighbors are visited in deterministic
    /// edge-index order.
    pub fn dfs(&self, config: TraversalConfig) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        let (start, direction) = self.resolve_traversal_config(config);
        let mut discovered: FxHashSet<NodeIndex> = FxHashSet::default();
        let mut order: Vec<NodeIndex> = Vec::new();
        // Initialize stack with start nodes in reverse order so the first is popped first.
        let mut stack: Vec<NodeIndex> = Vec::with_capacity(start.len());
        for i in (0..start.len()).rev() {
            stack.push(start[i]);
        }
        while let Some(node) = stack.pop() {
            if discovered.contains(&node) {
                continue;
            }
            discovered.insert(node);
            // Yield pre-order
            order.push(node);
            // Push neighbors in reverse order so lower-indexed neighbors are visited first
            let neighbors = self.sorted_neighbors_directed(node, direction);
            for i in (0..neighbors.len()).rev() {
                if !discovered.contains(&neighbors[i]) {
                    stack.push(neighbors[i]);
                }
            }
        }
        order.into_iter().map(move |n| (n, self.node_data(n)))
    }

    /// Go `DFSPostOrder`: an iterative post-order depth-first search,
    /// yielding (index, data) pairs. Children are emitted before their
    /// parents. Neighbors are visited in deterministic edge-index order.
    pub fn dfs_post_order(
        &self,
        config: TraversalConfig,
    ) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        let (start, direction) = self.resolve_traversal_config(config);
        let mut discovered: FxHashSet<NodeIndex> = FxHashSet::default();
        let mut order: Vec<NodeIndex> = Vec::new();

        // Initialize stack with start nodes in reverse order (first start node on top)
        let mut stack: Vec<DfsPostOrderEntry> = Vec::with_capacity(start.len());
        for i in (0..start.len()).rev() {
            stack.push(DfsPostOrderEntry {
                node: start[i],
                expanded: false,
            });
        }

        while let Some(top) = stack.pop() {
            if discovered.contains(&top.node) {
                if top.expanded {
                    // Second visit — yield post-order
                    order.push(top.node);
                }
                continue;
            }

            // First visit — mark discovered, push back with expanded=true, then push children
            discovered.insert(top.node);
            stack.push(DfsPostOrderEntry {
                node: top.node,
                expanded: true,
            });

            let neighbors = self.sorted_neighbors_directed(top.node, direction);
            for i in (0..neighbors.len()).rev() {
                if !discovered.contains(&neighbors[i]) {
                    stack.push(DfsPostOrderEntry {
                        node: neighbors[i],
                        expanded: false,
                    });
                }
            }
        }
        order.into_iter().map(move |n| (n, self.node_data(n)))
    }

    /// Go `BFS`: a breadth-first search traversal, yielding (index, data)
    /// pairs level by level. Neighbors are visited in deterministic
    /// edge-index order.
    pub fn bfs(&self, config: TraversalConfig) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        let (start, direction) = self.resolve_traversal_config(config);
        let mut discovered: FxHashSet<NodeIndex> = FxHashSet::default();
        let mut order: Vec<NodeIndex> = Vec::new();

        // Initialize queue with start nodes, marking them as discovered
        let mut queue: std::collections::VecDeque<NodeIndex> =
            std::collections::VecDeque::with_capacity(start.len());
        for s in start {
            if !discovered.contains(&s) {
                discovered.insert(s);
                queue.push_back(s);
            }
        }

        // Dequeue from front
        while let Some(node) = queue.pop_front() {
            order.push(node);

            let neighbors = self.sorted_neighbors_directed(node, direction);
            for neighbor in neighbors {
                if !discovered.contains(&neighbor) {
                    discovered.insert(neighbor);
                    queue.push_back(neighbor);
                }
            }
        }
        order.into_iter().map(move |n| (n, self.node_data(n)))
    }

    /// Go `Topo`: a topological sort using Kahn's algorithm, yielding
    /// (index, data) pairs. Only meaningful for acyclic graphs. For cyclic
    /// graphs, nodes involved in cycles are not yielded.
    pub fn topo(&self) -> impl Iterator<Item = (NodeIndex, &N)> + '_ {
        // Calculate in-degree for every node
        let mut in_degree: FxHashMap<NodeIndex, i32> = FxHashMap::default();
        for (idx, _) in self.nodes() {
            in_degree.insert(idx, self.adjacent(idx, Direction::Incoming).len() as i32);
        }

        // Initialize queue with all zero-in-degree nodes, sorted by index for determinism
        let mut queue: Vec<NodeIndex> = Vec::new();
        for (k, _) in self.externals(Direction::Incoming) {
            queue.push(k);
        }

        let mut order: Vec<NodeIndex> = Vec::new();
        while !queue.is_empty() {
            // Dequeue front
            let node = queue.remove(0);

            order.push(node);

            // For each outgoing neighbor, decrement in-degree
            let neighbors = self.sorted_neighbors_directed(node, Direction::Outgoing);
            for neighbor in neighbors {
                let degree = in_degree.entry(neighbor).or_insert(0);
                *degree -= 1;
                if *degree == 0 {
                    // Insert into queue maintaining sorted order for determinism
                    // PORT: Go `slices.BinarySearch` gives the first index
                    // whose value is not less than `neighbor`.
                    let pos = queue.partition_point(|&q| q < neighbor);
                    queue.insert(pos, neighbor);
                }
            }
        }
        order.into_iter().map(move |n| (n, self.node_data(n)))
    }

    /// Go `IsAcyclic`: true if the graph contains no cycles. Uses iterative
    /// DFS with recursion stack tracking to detect back edges.
    #[must_use]
    pub fn is_acyclic(&self) -> bool {
        let mut visited: FxHashSet<NodeIndex> = FxHashSet::default();
        let mut recursion_stack: FxHashSet<NodeIndex> = FxHashSet::default();

        for (start_node, _) in self.nodes() {
            if visited.contains(&start_node) {
                continue;
            }

            let mut stack = vec![IsAcyclicStackEntry {
                node: start_node,
                neighbor_idx: 0,
            }];
            visited.insert(start_node);
            recursion_stack.insert(start_node);

            while let Some(top) = stack.last_mut() {
                let neighbors = self.sorted_neighbors_directed(top.node, Direction::Outgoing);

                if (top.neighbor_idx as usize) < neighbors.len() {
                    let neighbor = neighbors[top.neighbor_idx as usize];
                    top.neighbor_idx += 1;

                    if recursion_stack.contains(&neighbor) {
                        return false;
                    }
                    if !visited.contains(&neighbor) {
                        visited.insert(neighbor);
                        recursion_stack.insert(neighbor);
                        stack.push(IsAcyclicStackEntry {
                            node: neighbor,
                            neighbor_idx: 0,
                        });
                    }
                } else {
                    let node = top.node;
                    recursion_stack.remove(&node);
                    stack.pop();
                }
            }
        }

        true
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

/// Go `dfsPostOrderEntry`: used by `DFSPostOrder` for the two-phase stack
/// approach.
#[derive(Clone, Copy, Debug)]
pub struct DfsPostOrderEntry {
    pub node: NodeIndex,
    pub expanded: bool,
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
