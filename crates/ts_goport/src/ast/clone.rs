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
struct DeepCloneVisitor<'a> {
    f: &'a NodeFactory,
    synthetic_location: bool,
}

impl<'a> NodeVisitor<'a> for DeepCloneVisitor<'a> {
    fn visit(&mut self, node: Node) -> Node {
        let mut c = self.visit_each_child(node);
        if c == node {
            c = self.f.clone_node(node); // forcibly clone leaf nodes, which will then cascade new nodes/arrays upwards via `update` calls
        }
        // In strada, `factory.cloneNode` was dynamic and did _not_ clone positions for any "special cases", meanwhile
        // Node.Clone in corsa reliably uses `Update` calls for all nodes and so copies locations by default.
        // Deep clones are done to copy a node across files, so here, we explicitly make the location range synthetic on all cloned nodes
        if self.synthetic_location {
            set_node_loc(c, TextRange::new(-1, -1));
        }
        c
    }

    fn factory(&self) -> &'a NodeFactory {
        self.f
    }

    fn hook_nodes(&mut self, nodes: NodeList) -> Option<NodeList> {
        if nodes.is_nil() {
            return Some(nodes);
        }
        let mut new_list = self.visit_nodes(nodes);
        if new_list == nodes {
            new_list = self.f.clone_node_list(nodes);
        }
        if self.synthetic_location {
            make_location_synthetic(new_list, nodes);
        }
        Some(new_list)
    }

    fn hook_modifiers(&mut self, nodes: ModifierList) -> Option<ModifierList> {
        if nodes.is_nil() {
            return Some(nodes);
        }
        let mut new_list = self.visit_modifiers(nodes);
        if new_list == nodes {
            new_list = self.f.clone_modifier_list(nodes);
        }
        if self.synthetic_location {
            make_location_synthetic(new_list.node_list(), nodes.node_list());
        }
        Some(new_list)
    }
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
    fn deep_clone_visitor(&self, synthetic_location: bool) -> DeepCloneVisitor<'_> {
        DeepCloneVisitor {
            f: self,
            synthetic_location,
        }
    }

    // Go: ast/deepclone.go:71 DeepCloneNode
    #[must_use]
    pub fn deep_clone_node(&self, node: Node) -> Node {
        self.deep_clone_visitor(true).visit_node(node)
    }

    // Go: ast/deepclone.go:75 DeepCloneReparse
    #[must_use]
    pub fn deep_clone_reparse(&self, node: Node) -> Node {
        let mut node = node;
        if node.is_some() {
            node = self.deep_clone_visitor(false).visit_node(node);
            set_parent_in_children(node);
            set_node_flags(node, node.flags() | NodeFlags::REPARSED);
        }
        node
    }

    // Go: ast/deepclone.go:84 DeepCloneReparseModifiers
    #[must_use]
    pub fn deep_clone_reparse_modifiers(&self, modifiers: ModifierList) -> ModifierList {
        self.deep_clone_visitor(false).visit_modifiers(modifiers)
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

            let mut same = VisitWith {
                factory: &f,
                visit: &|v, n| visit_each_child(v, n),
            };
            assert_eq!(same.visit_node(statement), statement);

            let mut rename = VisitWith {
                factory: &f,
                visit: &|v, n| {
                    if !is_identifier(n) {
                        return visit_each_child(v, n);
                    }
                    let new = f.new_identifier(n.text());
                    set_node_loc(new, n.loc());
                    new
                },
            };
            assert_eq!(tree(rename.visit_node(statement)), old);
        }
    }
}
