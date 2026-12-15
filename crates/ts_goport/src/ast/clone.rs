//! Go `ast/deepclone.go`, and the `Clone` methods of the lists. For the
//! `Clone` of a node see `NodeFactory::clone_node`.

use crate::prelude::*;

impl NodeFactory {
    // Go: ast/ast.go:149 (list *NodeList) Clone
    #[must_use]
    pub fn clone_node_list(&self, list: NodeList) -> NodeList {
        self.new_node_list_with_loc(&list.nodes(), list.loc())
    }

    // Go: ast/ast.go:174 (list *ModifierList) Clone
    #[must_use]
    pub fn clone_modifier_list(&self, list: ModifierList) -> ModifierList {
        self.new_modifier_list_with_loc(&list.nodes(), list.loc())
    }
}

// Go: ast/deepclone.go:6 getDeepCloneVisitor
// Ideally, this would get cached on the node factory so there's only ever one set of closures made per factory
fn get_deep_clone_visitor<'a>(f: &'a NodeFactory, synthetic_location: bool) -> NodeVisitor<'a, ()> {
    new_node_visitor(
        move |node: Node, visitor: &mut NodeVisitor<'a, ()>| {
            let visited = visitor.visit_each_child(node);
            if visited != node {
                if synthetic_location {
                    set_node_loc(visited, TextRange::new(-1, -1));
                }
                return visited;
            }
            let c = f.clone_node(node); // forcibly clone leaf nodes, which will then cascade new nodes/arrays upwards via `update` calls
            // In strada, `factory.cloneNode` was dynamic and did _not_ clone positions for any "special cases", meanwhile
            // Node.Clone in corsa reliably uses `Update` calls for all nodes and so copies locations by default.
            // Deep clones are done to copy a node across files, so here, we explicitly make the location range synthetic on all cloned nodes
            if synthetic_location {
                set_node_loc(c, TextRange::new(-1, -1));
            }
            c
        },
        Some(f),
        NodeVisitorHooks {
            visit_nodes: Some(Rc::new(
                move |nodes: NodeList, v: &mut NodeVisitor<'a, ()>| {
                    if nodes.is_nil() {
                        return NodeList::NIL;
                    }
                    let visited = v.visit_nodes(nodes);
                    let new_list = if visited != nodes {
                        visited
                    } else {
                        v.factory().clone_node_list(nodes)
                    };
                    if synthetic_location {
                        make_location_synthetic(new_list, nodes);
                    }
                    new_list
                },
            )),
            visit_modifiers: Some(Rc::new(
                move |nodes: ModifierList, v: &mut NodeVisitor<'a, ()>| {
                    if nodes.is_nil() {
                        return ModifierList::NIL;
                    }
                    let visited = v.visit_modifiers(nodes);
                    let new_list = if visited != nodes {
                        visited
                    } else {
                        v.factory().clone_modifier_list(nodes)
                    };
                    if synthetic_location {
                        make_location_synthetic(new_list.node_list(), nodes.node_list());
                    }
                    new_list
                },
            )),
            ..NodeVisitorHooks::default()
        },
        (),
    )
}

/// The list part of Go `getDeepCloneVisitor` for `syntheticLocation`.
fn make_location_synthetic(new_list: NodeList, old: NodeList) {
    new_list.set_loc(TextRange::new(-1, -1));
    if old.has_trailing_comma() {
        let nodes = new_list.nodes();
        set_node_loc(nodes[nodes.len() - 1], TextRange::new(-2, -2));
    }
}

impl NodeFactory {
    // Go: ast/deepclone.go:71 DeepCloneNode
    #[must_use]
    pub fn deep_clone_node(&self, node: Node) -> Node {
        get_deep_clone_visitor(self, true /*syntheticLocation*/).visit_node(node)
    }

    // Go: ast/deepclone.go:75 DeepCloneReparse
    #[must_use]
    pub fn deep_clone_reparse(&self, node: Node) -> Node {
        let mut node = node;
        if node.is_some() {
            node = get_deep_clone_visitor(self, false /*syntheticLocation*/).visit_node(node);
            set_parent_in_children(node);
            set_node_flags(node, node.flags() | NodeFlags::REPARSED);
        }
        node
    }

    // Go: ast/deepclone.go:84 DeepCloneReparseModifiers
    #[must_use]
    pub fn deep_clone_reparse_modifiers(&self, modifiers: ModifierList) -> ModifierList {
        get_deep_clone_visitor(self, false /*syntheticLocation*/).visit_modifiers(modifiers)
    }
}

#[cfg(test)]
mod tests {
    use super::super::node::tests::{SOURCE, collect, parse};
    use super::*;

    /// (kind, range, text, facts) of each node of `root`.
    fn tree(root: Node) -> Vec<(SyntaxKind, TextRange, &'static str, SubtreeFacts)> {
        let mut nodes = Vec::new();
        collect(root, &mut nodes);
        let text = |n: Node| if is_identifier(n) { n.text() } else { "" };
        nodes
            .iter()
            .map(|&n| (n.kind(), n.loc(), text(n), n.subtree_facts()))
            .collect()
    }

    /// A deep clone, and a visit that replaces each identifier, make every
    /// node again with the same fields.
    #[test]
    fn clones_and_updates_keep_the_tree() {
        let f = NodeFactory::new();
        for statement in parse(SOURCE).statements() {
            let old = tree(statement);
            assert_eq!(tree(f.deep_clone_reparse(statement)), old);
            // Go gives the nodes of the other deep clone no range.
            let mut no_loc = old.clone();
            for node in &mut no_loc {
                node.1 = TextRange::undefined();
            }
            assert_eq!(tree(f.deep_clone_node(statement)), no_loc);

            let mut same = new_node_visitor(
                |n, v| v.visit_each_child(n),
                Some(&f),
                NodeVisitorHooks::default(),
                (),
            );
            assert_eq!(same.visit_node(statement), statement);

            let mut rename = new_node_visitor(
                |n, v| {
                    if !is_identifier(n) {
                        return v.visit_each_child(n);
                    }
                    let new = f.new_identifier(n.text());
                    set_node_loc(new, n.loc());
                    new
                },
                Some(&f),
                NodeVisitorHooks::default(),
                (),
            );
            assert_eq!(tree(rename.visit_node(statement)), old);
        }
    }
}
