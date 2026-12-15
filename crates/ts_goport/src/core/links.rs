//! Links of nodes. Port of `core/linkstore.go`, for node keys. The links of a
//! checker are in `checker/links.rs`.

use super::Node;
use goport_cell::heap::Bump;
use goport_cell::index::IndexTable;
use rustc_hash::FxHashMap;

/// Gives each node that has links an index, for an `IndexTable`. Only this
/// type knows how a node becomes an index.
#[derive(Default)]
pub struct NodeIndex {
    /// The index before the first node of a file, by file id. A file takes
    /// an index for each of its nodes. The id of a file version is not used
    /// again, so a new version has no links.
    files: IndexTable,
    /// The synthetic nodes, and nil.
    others: FxHashMap<Node, u32>,
    last: u32,
}

impl NodeIndex {
    /// The index of `node`. 0 when it has none: no entry is set there.
    #[inline]
    #[must_use]
    pub fn get(&self, node: Node) -> u32 {
        let before = self.files.get((node.0 >> 32) as u32);
        if before != 0 {
            before + node.0 as u32
        } else {
            self.other(node)
        }
    }

    #[inline(never)]
    fn other(&self, node: Node) -> u32 {
        self.others.get(&node).copied().unwrap_or(0)
    }

    /// The index of `node`, to set an entry. `heap` is the heap of all calls.
    #[inline(never)]
    pub fn give(&mut self, heap: &Bump, node: Node) -> u32 {
        let index = self.get(node);
        if index != 0 {
            return index;
        }
        if node.is_nil() || crate::ast::synthetic::is_synthetic_node(node) {
            self.last += 1;
            self.others.insert(node, self.last);
            return self.last;
        }
        let before = self.last + 1;
        self.last = before + crate::ast::file_store_slot_count(node.file_index()) as u32;
        self.files.set(heap, (node.0 >> 32) as u32, before);
        before + node.0 as u32
    }

    fn copy(&self, heap: &Bump) -> Self {
        Self {
            files: self.files.copy(heap),
            others: self.others.clone(),
            last: self.last,
        }
    }
}

// Go: core/linkstore.go:3 LinkStore
/// Go `core.LinkStore[*ast.Node, V]`, for links that are not objects of a
/// checker's heap: each node has the place of its value in a list.
#[derive(Default)]
pub struct LinkStore<V> {
    nodes: NodeIndex,
    /// The place in `values`, from 1.
    places: IndexTable,
    values: Vec<V>,
    /// The memory of the tables.
    heap: Bump,
}

impl<V: Default> LinkStore<V> {
    // Go: core/linkstore.go:8 (*LinkStore).Get
    /// The value of `node`, made when it has none.
    pub fn get(&mut self, node: Node) -> &mut V {
        let mut place = self.place(node);
        if place == 0 {
            self.values.push(V::default());
            place = self.values.len();
            let index = self.nodes.give(&self.heap, node);
            self.places.set(&self.heap, index, place as u32);
        }
        &mut self.values[place - 1]
    }

    // Go: core/linkstore.go:18 (*LinkStore).Has
    #[inline]
    #[must_use]
    pub fn has(&self, node: Node) -> bool {
        self.place(node) != 0
    }

    // Go: core/linkstore.go:23 (*LinkStore).TryGet
    #[inline]
    #[must_use]
    pub fn try_get(&self, node: Node) -> Option<&V> {
        self.values.get(self.place(node).wrapping_sub(1))
    }

    #[inline]
    fn place(&self, node: Node) -> usize {
        self.places.get(self.nodes.get(node)) as usize
    }

    /// Drops the values of synthetic nodes that are freed.
    // PORT: not in Go, whose stores keep such nodes alive.
    pub fn forget(&mut self, freed: impl Iterator<Item = Node>) {
        if self.nodes.others.is_empty() {
            return;
        }
        for node in freed {
            let place = self.place(node);
            if place != 0 {
                self.values[place - 1] = V::default();
            }
            self.nodes.others.remove(&node);
        }
    }
}

impl<V: Clone> Clone for LinkStore<V> {
    fn clone(&self) -> Self {
        let heap = Bump::new();
        Self {
            nodes: self.nodes.copy(&heap),
            places: self.places.copy(&heap),
            values: self.values.clone(),
            heap,
        }
    }
}
