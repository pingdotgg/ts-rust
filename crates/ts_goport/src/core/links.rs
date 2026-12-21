//! `LinkStore`: links of nodes that are not objects of a checker's heap. The
//! links of a checker are in `checker/links.rs`.

use super::Node;
use goport_cell::heap::Bump;
use goport_cell::index::IndexTable;
use goport_cell::list::Word;
use std::marker::PhantomData;

// Go: core/linkstore.go:9 LinkStore
/// Go `core.LinkStore[*ast.Node, V]` for a `V` of 4 bytes. Nil has no value.
#[derive(Default)]
pub struct LinkStore<V> {
    /// The bits of each value plus 1, by `Node::id`. 0: no value.
    // PERF: the value is in the table, not in a list that the table points to.
    values: IndexTable,
    /// The memory of `values`.
    heap: Bump,
    kind: PhantomData<fn() -> V>,
}

impl<V: Word + Default> LinkStore<V> {
    // Go: core/linkstore.go:14 (*LinkStore).Get
    /// The value of `node`, made when it has none.
    pub fn get(&mut self, node: Node) -> V {
        self.try_get(node).unwrap_or_else(|| {
            self.set(node, V::default());
            V::default()
        })
    }

    /// Go `*store.Get(node) = value`.
    pub fn set(&mut self, node: Node, value: V) {
        let entry = self.values.make(&self.heap, node.id());
        entry.init(value.to_bits() + 1);
    }

    // Go: core/linkstore.go:27 (*LinkStore).Has
    #[inline]
    #[must_use]
    pub fn has(&self, node: Node) -> bool {
        self.values.find(node.known_id()).plain() != 0
    }

    // Go: core/linkstore.go:32 (*LinkStore).TryGet
    #[inline]
    #[must_use]
    pub fn try_get(&self, node: Node) -> Option<V> {
        let bits = self.values.find(node.known_id()).plain().checked_sub(1)?;
        Some(V::from_bits(bits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::astdata::SyntaxKind;
    use crate::prelude::NodeFactory;

    /// `get` makes a default value. `has` and `try_get` see only nodes with
    /// a value, and make none.
    #[test]
    fn link_store_pages_keep_records_by_key() {
        let factory = NodeFactory::new();
        let nodes: Vec<Node> = (0..200)
            .map(|_| factory.new_token(SyntaxKind::DotToken))
            .collect();
        let mut store = LinkStore::<u32>::default();
        for (i, &node) in nodes.iter().enumerate() {
            assert!(!store.has(node) && store.try_get(node).is_none(), "{i}");
            assert_eq!(node.known_id(), 0, "a read gives no id");
            assert_eq!(store.get(node), 0);
            assert_eq!(store.try_get(node), Some(0), "a default value is a value");
            store.set(node, i as u32 + 7);
        }
        for (i, &node) in nodes.iter().enumerate() {
            assert_eq!(store.try_get(node), Some(i as u32 + 7));
        }
        assert!(!LinkStore::<u32>::default().has(nodes[0]), "another store");
        // Nil does not take the place of the nodes without an id.
        store.set(Node::NIL, 1);
        assert!(!store.has(Node::NIL));
        assert!(!store.has(factory.new_token(SyntaxKind::DotToken)));
    }
}
