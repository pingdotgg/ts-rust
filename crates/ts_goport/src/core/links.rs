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
    /// The places of nodes that were freed.
    free: Vec<usize>,
    /// The memory of the tables.
    heap: Bump,
}

impl<V: Default> LinkStore<V> {
    // Go: core/linkstore.go:8 (*LinkStore).Get
    /// The value of `node`, made when it has none.
    pub fn get(&mut self, node: Node) -> &mut V {
        let place = self.place(node);
        let place = if place != 0 { place } else { self.add(node) };
        &mut self.values[place - 1]
    }

    #[inline(never)]
    fn add(&mut self, node: Node) -> usize {
        let place = self.free.pop().unwrap_or_else(|| {
            self.values.push(V::default());
            self.values.len()
        });
        let index = self.nodes.give(&self.heap, node);
        self.places.set(&self.heap, index, place as u32);
        place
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
                self.free.push(place);
                self.nodes.others.remove(&node);
            }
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
            free: self.free.clone(),
            heap,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::synthetic::SYNTHETIC_NODE_FILE;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
    use crate::prelude::ScriptKind;

    fn synthetic(n: u64) -> Node {
        Node((SYNTHETIC_NODE_FILE as u64) << 32 | n)
    }

    /// `get` makes a default value. `has` and `try_get` see only nodes with
    /// a value: not another node of the file, a node of another file, a
    /// synthetic node or nil. A copy has its own values.
    #[test]
    fn link_store_pages_keep_records_by_key() {
        let [first, second] = ["let a; let b; let c;", "let d;"].map(|text| {
            let options = SourceFileParseOptions {
                file_name: "/a.ts".to_string(),
                ..Default::default()
            };
            parse_source_file(&options, text, ScriptKind::TS).root
        });
        let mut nodes = vec![synthetic(5), Node::NIL, synthetic(6)];
        for file in [first, second] {
            nodes.extend(file.statements().iter());
        }
        assert_eq!(nodes.len(), 7);
        let mut store = LinkStore::<u32>::default();
        for (i, &node) in nodes.iter().enumerate() {
            assert!(!store.has(node) && store.try_get(node).is_none(), "{i}");
            assert_eq!(*store.get(node), 0);
            *store.get(node) = i as u32 + 7;
            assert!(store.has(node));
        }
        let copy = store.clone();
        *store.get(nodes[0]) = 1;
        assert_eq!(store.try_get(nodes[0]), Some(&1));
        for (i, &node) in nodes.iter().enumerate() {
            assert_eq!(copy.try_get(node), Some(&(i as u32 + 7)));
        }
    }

    /// `forget` drops the values of the freed nodes only, and a new node
    /// does not get the value of a freed one.
    #[test]
    fn link_store_remove_keeps_the_other_records() {
        let mut store = LinkStore::<u32>::default();
        for n in 1..8 {
            *store.get(synthetic(n)) = n as u32;
        }
        store.forget([2, 7, 2, 90].map(synthetic).into_iter());
        for n in 1..8 {
            let want = (![2, 7].contains(&n)).then_some(n as u32);
            assert_eq!(store.try_get(synthetic(n)).copied(), want, "{n}");
        }
        assert_eq!([*store.get(synthetic(8)), *store.get(synthetic(2))], [0, 0]);
        assert_eq!(store.try_get(synthetic(6)), Some(&6));
        assert_eq!(store.values.len(), 7);
    }
}
