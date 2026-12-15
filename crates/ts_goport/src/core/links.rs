//! `LinkStore`: links of nodes that are not objects of a checker's heap. The
//! links of a checker are in `checker/links.rs`.

use super::Node;
use goport_cell::heap::Bump;
use goport_cell::index::IndexTable;

// Go: core/linkstore.go:3 LinkStore
/// Go `core.LinkStore[*ast.Node, V]`. Each node has the place of its value in
/// a list. Nil has no value.
#[derive(Default)]
pub struct LinkStore<V> {
    /// The place in `values` by `Node::id`, from 1.
    places: IndexTable,
    values: Vec<V>,
    /// The memory of `places`.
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
            let entry = self.places.make(&self.heap, node.id());
            entry.init(place as u32);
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
        self.places.find(node.known_id()).plain() as usize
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
            assert_eq!(*store.get(node), 0);
            *store.get(node) = i as u32 + 7;
        }
        for (i, &node) in nodes.iter().enumerate() {
            assert_eq!(store.try_get(node), Some(&(i as u32 + 7)));
        }
        assert!(!LinkStore::<u32>::default().has(nodes[0]), "another store");
        // Nil does not take the place of the nodes without an id.
        *store.get(Node::NIL) = 1;
        assert!(!store.has(Node::NIL));
        assert!(!store.has(factory.new_token(SyntaxKind::DotToken)));
    }
}
