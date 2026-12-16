//! Port of Go `ast.NodeVisitor` (`ast/visitor.go`) and of the
//! `VisitEachChild` methods. Go has one for each node type. Here one loop over
//! the child table (`Node::child_slots`) does the work of all of them.
//!
//! PORT: a Go visitor is a struct with a func `Visit` and hooks, and its
//! closures capture their state. Here a visitor is any type with the trait
//! [`NodeVisitor`]: the state is its own fields. So a transformer is the
//! visitor of its transform. The walks (`visit_node`, `visit_each_child`, ...)
//! are plain functions over `&mut dyn NodeVisitor`, and the trait has a method
//! for each of them, so Go `tx.Visitor().VisitNode(n)` is
//! `self.visit_node(n)`.

use super::ast_generated::NAME;
use super::factory::NodeSlots;
use super::node::{HEADER, hook};
use crate::core::go_panic;
use crate::prelude::*;
use crate::printer::EmitContext;

// Go: ast/visitor.go:9 NodeVisitor
/// Go `*ast.NodeVisitor`.
// PORT: no visitor has a nil `Visit`.
pub trait NodeVisitor<'a> {
    /// Go `v.Visit`: what the walk puts in the place of `node`. Nil: nothing.
    /// A SyntaxList: its nodes.
    fn visit(&mut self, node: Node) -> Node;

    /// Go `v.Factory`: it makes the changed nodes.
    fn factory(&self) -> &'a NodeFactory;

    /// The emit context of a visitor of Go `EmitContext.NewNodeVisitor`. Its
    /// methods are the Go hooks for parameters, function bodies, loop bodies,
    /// embedded statements and top-level statements.
    fn emit_context(&self) -> Option<&'a EmitContext> {
        None
    }

    // Go: ast/visitor.go:16 NodeVisitorHooks
    // What `visit_each_child` does with a child in place of the default.
    // `None`: the hook is nil.

    /// Go `Hooks.VisitNode`.
    fn hook_node(&mut self, _node: Node) -> Option<Node> {
        None
    }
    /// Go `Hooks.VisitToken`.
    fn hook_token(&mut self, _node: Node) -> Option<Node> {
        None
    }
    /// Go `Hooks.VisitNodes`.
    fn hook_nodes(&mut self, _nodes: NodeList) -> Option<NodeList> {
        None
    }
    /// Go `Hooks.VisitModifiers`.
    fn hook_modifiers(&mut self, _nodes: ModifierList) -> Option<ModifierList> {
        None
    }

    // The walks, for a visitor of a known type.

    /// The function `visit_node`.
    fn visit_node(&mut self, node: Node) -> Node
    where
        Self: Sized,
    {
        visit_node(self, node)
    }
    /// The function `visit_embedded_statement`.
    fn visit_embedded_statement(&mut self, node: Node) -> Node
    where
        Self: Sized,
    {
        visit_embedded_statement(self, node)
    }
    /// The function `visit_nodes`.
    fn visit_nodes(&mut self, nodes: NodeList) -> NodeList
    where
        Self: Sized,
    {
        visit_nodes(self, nodes)
    }
    /// The function `visit_modifiers`.
    fn visit_modifiers(&mut self, nodes: ModifierList) -> ModifierList
    where
        Self: Sized,
    {
        visit_modifiers(self, nodes)
    }
    /// The function `visit_slice`.
    fn visit_slice(&mut self, nodes: &[Node]) -> Nodes
    where
        Self: Sized,
    {
        visit_slice(self, nodes)
    }
    /// The function `visit_each_child`.
    fn visit_each_child(&mut self, node: Node) -> Node
    where
        Self: Sized,
    {
        visit_each_child(self, node)
    }
    /// The function `visit_fields`.
    fn visit_fields(
        &mut self,
        node: Node,
        modifiers: Option<ModifierList>,
        name: Option<Node>,
        types: bool,
    ) -> Node
    where
        Self: Sized,
    {
        visit_fields(self, node, modifiers, name, types)
    }
    /// Go `v.visitFunctionBody(node)`, for a transformer
    /// `tx.EmitContext().VisitFunctionBody(node, tx.Visitor())`.
    fn visit_function_body(&mut self, node: Node) -> Node
    where
        Self: Sized,
    {
        Node::of(visit_child(self, hook::FUNCTION_BODY, node.bits()))
    }
    /// The same for Go `VisitIterationBody`.
    fn visit_iteration_body(&mut self, node: Node) -> Node
    where
        Self: Sized,
    {
        Node::of(visit_child(self, hook::ITERATION_BODY, node.bits()))
    }
    /// The same for Go `VisitParameters`.
    fn visit_parameters(&mut self, nodes: NodeList) -> NodeList
    where
        Self: Sized,
    {
        NodeList::of(visit_child(self, hook::PARAMETERS, nodes.bits()))
    }

    /// The same visitor with another function as Go `Visit`, and no hooks. Go
    /// makes a second visitor: `tx.EmitContext().NewNodeVisitor(visit)`.
    fn with(&mut self, visit: fn(&mut Self, Node) -> Node) -> With<'_, Self>
    where
        Self: Sized,
    {
        With { state: self, visit }
    }
}

/// See `NodeVisitor::with`.
pub struct With<'v, V> {
    state: &'v mut V,
    visit: fn(&mut V, Node) -> Node,
}

impl<'a, V: NodeVisitor<'a>> NodeVisitor<'a> for With<'_, V> {
    fn visit(&mut self, node: Node) -> Node {
        (self.visit)(self.state, node)
    }
    fn factory(&self) -> &'a NodeFactory {
        self.state.factory()
    }
    fn emit_context(&self) -> Option<&'a EmitContext> {
        self.state.emit_context()
    }
}

/// A visitor that is a closure: Go `NewNodeVisitor(visit, factory, hooks)` with
/// no hooks. The closure gets the visitor, so that it can visit the children.
pub struct VisitWith<'c, 'a> {
    pub factory: &'a NodeFactory,
    pub visit: &'c dyn Fn(&mut dyn NodeVisitor<'a>, Node) -> Node,
}

impl<'a> NodeVisitor<'a> for VisitWith<'_, 'a> {
    fn visit(&mut self, node: Node) -> Node {
        let visit = self.visit;
        visit(self, node)
    }
    fn factory(&self) -> &'a NodeFactory {
        self.factory
    }
}

// Go: ast/visitor.go:35 VisitSourceFile
pub fn visit_source_file(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    let visited = visit_node(v, node);
    // PORT: Go `.AsSourceFile()` is a type assertion that panics on nil or another kind.
    assert!(
        visited.is_some() && visited.kind() == SyntaxKind::SourceFile,
        "VisitSourceFile: the result is not a SourceFile"
    );
    visited
}

// Go: ast/visitor.go:45 VisitNode
/// Visits a Node, possibly returning a new Node in its place.
///
///   - If the input node is nil, then the output is nil.
///   - If v.Visit returns nil, then the output is nil.
///   - If v.Visit returns a SyntaxList Node, then the output is the only child of the SyntaxList Node.
pub fn visit_node(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    if node.is_nil() {
        return node;
    }
    let mut visited = v.visit(node);
    if visited.kind() == SyntaxKind::SyntaxList {
        let nodes = visited.syntax_children();
        if nodes.len() != 1 {
            go_panic("Expected only a single node to be written to output".to_string());
        }
        visited = nodes.get(0);
        if visited.kind() == SyntaxKind::SyntaxList {
            go_panic("The result of visiting and lifting a Node may not be SyntaxList".to_string());
        }
    }
    visited
}

// Go: ast/visitor.go:74 VisitEmbeddedStatement
/// Visits an embedded Statement (i.e., the single statement body of a loop, `if..else` branch, etc.), possibly returning a new Statement in its place.
///
///   - If the input node is nil, then the output is nil.
///   - If v.Visit returns nil, then the output is nil.
///   - If v.Visit returns a SyntaxList Node, then the output is either the only child of the SyntaxList Node, or a Block containing the nodes in the list.
pub fn visit_embedded_statement(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    if node.is_nil() {
        return node;
    }
    let visited = v.visit(node);
    if visited.is_nil() {
        return visited;
    }
    lift_to_block(v, visited)
}

// Go: ast/visitor.go:94 VisitNodes
/// Visits a NodeList, possibly returning a new NodeList in its place.
///
///   - If the input NodeList is nil, the output is nil.
///   - If v.Visit returns nil, the visited Node will be absent in the output.
///   - If v.Visit returns a different Node than the input, a new NodeList will be generated and returned.
///   - If v.Visit returns a SyntaxList Node, then the children of that node will be merged into the output and a new NodeList will be returned.
///   - If this method returns a new NodeList for any reason, it will have the same Loc as the input NodeList.
pub fn visit_nodes(v: &mut dyn NodeVisitor<'_>, nodes: NodeList) -> NodeList {
    match visit_slice_changed(v, &nodes.nodes()) {
        Some(result) => v.factory().new_node_list_with_loc(&result, nodes.loc()),
        None => nodes,
    }
}

// Go: ast/visitor.go:116 VisitModifiers
/// `visit_nodes` for a ModifierList.
pub fn visit_modifiers(v: &mut dyn NodeVisitor<'_>, nodes: ModifierList) -> ModifierList {
    match visit_slice_changed(v, &nodes.nodes()) {
        Some(result) => v.factory().new_modifier_list_with_loc(&result, nodes.loc()),
        None => nodes,
    }
}

// Go: ast/visitor.go:137 VisitSlice
/// Visits a slice of Nodes, returning the resulting slice.
// PORT: an unchanged result is a copy of the input, not the same slice. Go
// also returns whether the slice was changed.
pub fn visit_slice(v: &mut dyn NodeVisitor<'_>, nodes: &[Node]) -> Nodes {
    match visit_slice_changed(v, nodes) {
        Some(updated) => updated,
        None => Nodes::of(v.factory(), nodes),
    }
}

/// The body of `visit_slice`. `None` means "not changed".
fn visit_slice_changed(v: &mut dyn NodeVisitor<'_>, nodes: &[Node]) -> Option<Nodes> {
    let mut updated: Option<Nodes> = None;
    for (i, &node) in nodes.iter().enumerate() {
        let visited = v.visit(node);
        if updated.is_none() && visited == node && visited.is_some() {
            continue;
        }
        let f = v.factory();
        updated
            .get_or_insert_with(|| Nodes::of(f, &nodes[..i]))
            .push_visited(f, visited);
    }
    updated
}

// Go: ast/visitor.go:260 liftToBlock
fn lift_to_block(v: &dyn NodeVisitor<'_>, mut node: Node) -> Node {
    if node.is_nil() || node.kind() == SyntaxKind::SyntaxList {
        let nodes = node.syntax_children();
        node = if nodes.len() == 1 {
            nodes.get(0)
        } else {
            let f = v.factory();
            f.new_block(f.new_node_list(&nodes), true /*multiLine*/)
        };
    }
    if node.kind() == SyntaxKind::SyntaxList {
        go_panic("The result of visiting and lifting a Node may not be SyntaxList".to_string());
    }
    node
}

// The unexported visit methods of Go, which call the hooks.

// Go: ast/visitor.go:194 visitNode
fn visit_child_node(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    match v.hook_node(node) {
        Some(visited) => visited,
        None => visit_node(v, node),
    }
}

// Go: ast/visitor.go:201 visitEmbeddedStatement
fn visit_child_statement(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    if let Some(ec) = v.emit_context() {
        return ec.visit_embedded_statement(node, v);
    }
    if let Some(visited) = v.hook_node(node) {
        return lift_to_block(v, visited);
    }
    visit_embedded_statement(v, node)
}

// Go: ast/visitor.go:225 visitToken
fn visit_child_token(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    match v.hook_token(node) {
        Some(visited) => visited,
        None => visit_node(v, node),
    }
}

// Go: ast/visitor.go:195 requiredChild
#[cold]
#[track_caller]
fn removed_required_child() -> ! {
    crate::core::go_panic("Visitor returned nil for a required child".to_string())
}

// Go: ast/visitor.go:240 visitNodes
fn visit_child_nodes(v: &mut dyn NodeVisitor<'_>, nodes: NodeList) -> NodeList {
    match v.hook_nodes(nodes) {
        Some(visited) => visited,
        None => visit_nodes(v, nodes),
    }
}

/// The word of the visited field `word`. `hook` is its code in the child
/// table: Go has one of the unexported `visit*` methods for it.
// Go: ast/visitor.go:219 visitIterationBody, :226 visitFunctionBody, :247
// visitModifiers, :254 visitParameters, :261 visitTopLevelStatements
fn visit_child(v: &mut dyn NodeVisitor<'_>, hook: u32, word: u32) -> u32 {
    let (node, list) = (Node::of(word), NodeList::of(word));
    match (hook, v.emit_context()) {
        (hook::NODE, _) => visit_child_node(v, node).bits(),
        (hook::ITERATION_BODY, Some(ec)) => ec.visit_iteration_body(node, v).bits(),
        (hook::FUNCTION_BODY, Some(ec)) => ec.visit_function_body(node, v).bits(),
        (hook::PARAMETERS, Some(ec)) => ec.visit_parameters(list, v).bits(),
        (hook::TOP_LEVEL_STATEMENTS, Some(ec)) => ec.visit_variable_environment(list, v).bits(),
        (hook::EMBEDDED_STATEMENT | hook::ITERATION_BODY, _) => {
            visit_child_statement(v, node).bits()
        }
        (hook::FUNCTION_BODY, _) => visit_child_node(v, node).bits(),
        (hook::MODIFIERS, _) => {
            let modifiers = ModifierList::of(word);
            match v.hook_modifiers(modifiers) {
                Some(visited) => visited.bits(),
                None => visit_modifiers(v, modifiers).bits(),
            }
        }
        (hook::SLICE, _) => {
            // Go `core.SameMap(nodes, ..)`: no element can go away.
            let old = list.nodes();
            let visit = |n| match visit_child_node(v, n) {
                Node::NIL => removed_required_child(),
                visited => visited,
            };
            let new: Vec<Node> = old.iter().map(visit).collect();
            if old.iter().eq(new.iter().copied()) {
                word
            } else {
                v.factory().raw_list(&new)
            }
        }
        _ => visit_child_nodes(v, list).bits(),
    }
}

/// `node` with its fields visited, as Go `f.UpdateX(node,
/// v.VisitModifiers(node.Modifiers()), v.VisitNode(node.Name()), ..)`. With
/// `Some`, the modifiers or the name are the new ones, and are not visited.
/// Without `types`, these fields go away: the type parameters, the type
/// arguments, the type, the full signature and the `?` or `!` after a name.
// PORT: the visits are the exported methods of Go: no hook and no variable
// environment.
pub fn visit_fields(
    v: &mut dyn NodeVisitor<'_>,
    node: Node,
    modifiers: Option<ModifierList>,
    name: Option<Node>,
    types: bool,
) -> Node {
    let mut slots = NodeSlots::of(node);
    if !types {
        slots.remove_types(node);
    }
    let name_offset = usize::from(NAME[node.class()]);
    for (i, (hook, _)) in node.child_slots().enumerate() {
        let word = slots.words()[i];
        slots.words()[i] = match (hook, modifiers, name) {
            (hook::MODIFIERS, Some(modifiers), _) => modifiers.bits(),
            (hook::MODIFIERS, None, _) => visit_modifiers(v, ModifierList::of(word)).bits(),
            (hook::LIST.., ..) => visit_nodes(v, NodeList::of(word)).bits(),
            (_, _, Some(name)) if HEADER + 4 * i == name_offset => name.bits(),
            _ => visit_node(v, Node::of(word)).bits(),
        };
    }
    v.factory().update(node, slots.words())
}

// Go: ast/visitor.go:187 VisitEachChild, ast/ast_generated.go:9114 (n *Node) VisitEachChild
/// Visits each child field of a Node, nil fields too, possibly returning a new
/// Node of the same kind in its place. Panics when the visit of a required
/// child that is there returns nil.
pub fn visit_each_child(v: &mut dyn NodeVisitor<'_>, node: Node) -> Node {
    if is_source_file(node) {
        // Go: ast/ast.go:2720 (*SourceFile) VisitEachChild
        let (old_statements, old_end) = (node.statement_list().bits(), node.end_of_file_token());
        let statements = visit_child(v, hook::TOP_LEVEL_STATEMENTS, old_statements);
        let end = visit_child_token(v, old_end);
        if statements == 0 && old_statements != 0 || end.is_nil() && old_end.is_some() {
            removed_required_child();
        }
        return v
            .factory()
            .update_source_file(node, NodeList::of(statements), end);
    }
    let mut slots = NodeSlots::of(node);
    let mut changed = false;
    for (i, (hook, word)) in node.child_slots().enumerate() {
        let visited = visit_child(v, hook, word);
        if visited == 0 && word != 0 && node.is_required_child(i) {
            removed_required_child();
        }
        slots.words()[i] = visited;
        changed |= visited != word;
    }
    if !changed {
        return node;
    }
    v.factory().copy_with(node, slots.words())
}
