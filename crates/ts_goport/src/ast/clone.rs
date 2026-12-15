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
