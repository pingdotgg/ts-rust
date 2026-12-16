//! Port of Go `ast.NodeVisitor` (`ast/visitor.go`) and of the
//! `VisitEachChild` methods. Go has one for each node type. Here one loop over
//! the child table (`Node::child_slots`) does the work of all of them.
//!
//! PORT: Go visitor callbacks are closures that capture the visitor and any
//! state they need. Here:
//! - `NodeVisitor` owns a context value `ctx: C` (for example
//!   `&mut Checker`), so a callback can reach mutable state through the
//!   visitor it gets. `C` defaults to `()`.
//! - The `visit` callback and every hook get `(node, &mut NodeVisitor)`. Go
//!   `Visit(node)` gets only the node; the visitor argument replaces the Go
//!   closure capture of the visitor.
//! - `visit` is an `Rc<dyn Fn>` or a borrowed `&dyn Fn` ([`VisitFn::Ref`]);
//!   hooks are `Rc<dyn Fn>`. A callback can call back into the visitor (Go
//!   recursion through `v.VisitEachChild`). Keep callback state in
//!   `Cell`/`RefCell` or in `ctx`.
//! - Go has exported and unexported methods with the same name (`VisitNode`
//!   and `visitNode`). The unexported ones, which call the hooks, get a
//!   `_hooked` suffix here.

use super::factory::NodeSlots;
use super::node::hook;
use crate::prelude::*;
use crate::printer::EmitContext;

/// Go `NodeVisitor.Visit`.
// PORT: Go stores a func value. `Ref` borrows a callback from the caller's
// frame, so a per-call transformer visitor does not allocate
// (`TransformerVisit::with_visitor`). `Rc` is for a visitor that owns its callback.
pub enum VisitFn<'a, C> {
    Rc(Rc<dyn Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a>),
    Ref(&'a (dyn Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a)),
}

/// A Go hook over one node.
pub type VisitNodeHook<'a, C> = Rc<dyn Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a>;
/// A Go hook over a `NodeList`.
pub type VisitNodesHook<'a, C> = Rc<dyn Fn(NodeList, &mut NodeVisitor<'a, C>) -> NodeList + 'a>;
/// A Go hook over a `ModifierList`.
pub type VisitModifiersHook<'a, C> =
    Rc<dyn Fn(ModifierList, &mut NodeVisitor<'a, C>) -> ModifierList + 'a>;

// Go: ast/visitor.go:16 NodeVisitorHooks
/// These hooks are used to intercept the default behavior of the visitor.
// PORT: Go has five more: for embedded statements, iteration bodies,
// parameters, function bodies and top-level statements. Only its `EmitContext`
// sets them. Here `NodeVisitor::emit_context` stands in for them.
pub struct NodeVisitorHooks<'a, C> {
    /// Overrides visiting a Node. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_node: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a TokenNode. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_token: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a NodeList. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_nodes: Option<VisitNodesHook<'a, C>>,
    /// Overrides visiting a ModifierList. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_modifiers: Option<VisitModifiersHook<'a, C>>,
}

impl<C> Default for NodeVisitorHooks<'_, C> {
    fn default() -> Self {
        Self {
            visit_node: None,
            visit_token: None,
            visit_nodes: None,
            visit_modifiers: None,
        }
    }
}

impl<C> NodeVisitorHooks<'_, C> {
    /// The hooks on the heap, or `None` when no hook is set.
    fn boxed(self) -> Option<Box<Self>> {
        let set = self.visit_node.is_some()
            || self.visit_token.is_some()
            || self.visit_nodes.is_some()
            || self.visit_modifiers.is_some();
        set.then(|| Box::new(self))
    }
}

/// Go `NodeVisitor.Factory`.
enum VisitorFactory<'a> {
    Shared(&'a NodeFactory),
    /// Go `&NodeFactory{}` in `NewNodeVisitor`.
    Own(Box<NodeFactory>),
}

// Go: ast/visitor.go:9 NodeVisitor
/// Go `ast.NodeVisitor`.
pub struct NodeVisitor<'a, C = ()> {
    /// Required. The callback used to visit a node. `None` is Go `nil`.
    pub visit: Option<VisitFn<'a, C>>,
    /// The NodeFactory used to produce new nodes when passed to VisitEachChild.
    factory: VisitorFactory<'a>,
    /// Hooks to be invoked when visiting a node.
    // PERF: few visitors have one, and the transforms make a visitor for each
    // node that they visit.
    hooks: Option<Box<NodeVisitorHooks<'a, C>>>,
    /// The emit context whose visit methods stand in for the hooks of Go that
    /// `NodeVisitorHooks` does not have.
    pub emit_context: Option<&'a EmitContext>,
    /// PORT: state that Go callbacks capture. See the module comment.
    pub ctx: C,
}

// Go: ast/visitor.go:28 NewNodeVisitor
// PORT: Go takes a nilable func; set `visit` to `None` after creation for a
// nil callback. `ctx` is the callback state (see the module comment). A
// `factory` of `None` is Go `nil`.
pub fn new_node_visitor<'a, C>(
    visit: impl Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a,
    factory: Option<&'a NodeFactory>,
    hooks: NodeVisitorHooks<'a, C>,
    ctx: C,
) -> NodeVisitor<'a, C> {
    NodeVisitor::new(VisitFn::Rc(Rc::new(visit)), factory, hooks, ctx)
}

/// As `new_node_visitor`, with a borrowed callback (no allocation).
pub fn new_node_visitor_ref<'a, C>(
    visit: &'a (dyn Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a),
    factory: Option<&'a NodeFactory>,
    hooks: NodeVisitorHooks<'a, C>,
    ctx: C,
) -> NodeVisitor<'a, C> {
    NodeVisitor::new(VisitFn::Ref(visit), factory, hooks, ctx)
}

impl<'a, C> NodeVisitor<'a, C> {
    fn new(
        visit: VisitFn<'a, C>,
        factory: Option<&'a NodeFactory>,
        hooks: NodeVisitorHooks<'a, C>,
        ctx: C,
    ) -> Self {
        NodeVisitor {
            visit: Some(visit),
            factory: match factory {
                Some(factory) => VisitorFactory::Shared(factory),
                None => VisitorFactory::Own(Box::default()),
            },
            hooks: hooks.boxed(),
            emit_context: None,
            ctx,
        }
    }

    /// Go `v.Factory`.
    #[must_use]
    pub fn factory(&self) -> &NodeFactory {
        match &self.factory {
            VisitorFactory::Shared(factory) => factory,
            VisitorFactory::Own(factory) => factory,
        }
    }

    /// Calls `v.Visit(node)`. The caller checks that `visit` is set.
    pub fn call_visit(&mut self, node: Node) -> Node {
        if let Some(VisitFn::Ref(visit)) = self.visit {
            return visit(node, self);
        }
        let Some(VisitFn::Rc(visit)) = &self.visit else {
            panic!("NodeVisitor.Visit is nil");
        };
        let visit = visit.clone();
        visit(node, self)
    }

    // Go: ast/visitor.go:35 VisitSourceFile
    pub fn visit_source_file(&mut self, node: Node) -> Node {
        let visited = self.visit_node(node);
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
    ///   - If v.Visit is nil, then the output is the input.
    ///   - If v.Visit returns nil, then the output is nil.
    ///   - If v.Visit returns a SyntaxList Node, then the output is the only child of the SyntaxList Node.
    pub fn visit_node(&mut self, node: Node) -> Node {
        if node.is_nil() || self.visit.is_none() {
            return node;
        }

        let mut visited = self.call_visit(node);
        if visited.is_some() && visited.kind() == SyntaxKind::SyntaxList {
            let nodes = visited.syntax_children();
            if nodes.len() != 1 {
                panic!("Expected only a single node to be written to output");
            }
            visited = nodes.get(0);
            if visited.is_some() && visited.kind() == SyntaxKind::SyntaxList {
                panic!("The result of visiting and lifting a Node may not be SyntaxList");
            }
        }
        visited
    }

    // Go: ast/visitor.go:74 VisitEmbeddedStatement
    /// Visits an embedded Statement (i.e., the single statement body of a loop, `if..else` branch, etc.), possibly returning a new Statement in its place.
    ///
    ///   - If the input node is nil, then the output is nil.
    ///   - If v.Visit is nil, then the output is the input.
    ///   - If v.Visit returns nil, then the output is nil.
    ///   - If v.Visit returns a SyntaxList Node, then the output is either the only child of the SyntaxList Node, or a Block containing the nodes in the list.
    pub fn visit_embedded_statement(&mut self, node: Node) -> Node {
        if node.is_nil() || self.visit.is_none() {
            return node;
        }

        let visited = self.call_visit(node);
        if visited.is_nil() {
            return Node::NIL;
        }
        self.lift_to_block(visited)
    }

    // Go: ast/visitor.go:94 VisitNodes
    /// Visits a NodeList, possibly returning a new NodeList in its place.
    ///
    ///   - If the input NodeList is nil, the output is nil.
    ///   - If v.Visit is nil, then the output is the input.
    ///   - If v.Visit returns nil, the visited Node will be absent in the output.
    ///   - If v.Visit returns a different Node than the input, a new NodeList will be generated and returned.
    ///   - If v.Visit returns a SyntaxList Node, then the children of that node will be merged into the output and a new NodeList will be returned.
    ///   - If this method returns a new NodeList for any reason, it will have the same Loc as the input NodeList.
    pub fn visit_nodes(&mut self, nodes: NodeList) -> NodeList {
        if nodes.is_nil() || self.visit.is_none() {
            return nodes;
        }

        if let Some(result) = self.visit_slice_changed(&nodes.nodes()) {
            return self.factory().new_node_list_with_loc(&result, nodes.loc());
        }

        nodes
    }

    // Go: ast/visitor.go:116 VisitModifiers
    /// Visits a ModifierList, possibly returning a new ModifierList in its place.
    ///
    ///   - If the input ModifierList is nil, the output is nil.
    ///   - If v.Visit is nil, then the output is the input.
    ///   - If v.Visit returns nil, the visited Node will be absent in the output.
    ///   - If v.Visit returns a different Node than the input, a new ModifierList will be generated and returned.
    ///   - If v.Visit returns a SyntaxList Node, then the children of that node will be merged into the output and a new NodeList will be returned.
    ///   - If this method returns a new NodeList for any reason, it will have the same Loc as the input NodeList.
    pub fn visit_modifiers(&mut self, nodes: ModifierList) -> ModifierList {
        if nodes.is_nil() || self.visit.is_none() {
            return nodes;
        }

        if let Some(result) = self.visit_slice_changed(&nodes.nodes()) {
            return self
                .factory()
                .new_modifier_list_with_loc(&result, nodes.loc());
        }

        nodes
    }

    // Go: ast/visitor.go:137 VisitSlice
    /// Visits a slice of Nodes, returning the resulting slice and a value indicating whether the slice was changed.
    ///
    ///   - If the input slice is nil, the output is nil.
    ///   - If v.Visit is nil, then the output is the input.
    ///   - If v.Visit returns nil, the visited Node will be absent in the output.
    ///   - If v.Visit returns a different Node than the input, a new slice will be generated and returned.
    ///   - If v.Visit returns a SyntaxList Node, then the children of that node will be merged into the output and a new slice will be returned.
    // PORT: an unchanged result is a copy of the input, not the same slice.
    pub fn visit_slice(&mut self, nodes: &[Node]) -> (Vec<Node>, bool) {
        match self.visit_slice_changed(nodes) {
            Some(updated) => (updated, true),
            None => (nodes.to_vec(), false),
        }
    }

    /// The body of `visit_slice`. `None` means "not changed".
    fn visit_slice_changed(&mut self, nodes: &[Node]) -> Option<Vec<Node>> {
        let mut updated: Option<Vec<Node>> = None;
        for (i, &node) in nodes.iter().enumerate() {
            // A callback can set `visit` to nil.
            if self.visit.is_none() {
                if let Some(updated) = &mut updated {
                    updated.extend_from_slice(&nodes[i..]);
                }
                break;
            }
            let visited = self.call_visit(node);
            if updated.is_none() && visited == node && visited.is_some() {
                continue;
            }
            let updated = updated.get_or_insert_with(|| {
                let mut updated = Vec::with_capacity(nodes.len());
                updated.extend_from_slice(&nodes[..i]);
                updated
            });
            if visited.kind() == SyntaxKind::SyntaxList {
                updated.extend(visited.syntax_children());
            } else if visited.is_some() {
                updated.push(visited);
            }
        }
        updated
    }

    // Go: ast/visitor.go:186 VisitEachChild
    /// Visits each child of a Node, possibly returning a new Node of the same kind in its place.
    pub fn visit_each_child(&mut self, node: Node) -> Node {
        if node.is_nil() || self.visit.is_none() {
            return node;
        }

        visit_each_child(node, self)
    }

    // Go: ast/visitor.go:260 liftToBlock
    fn lift_to_block(&mut self, node: Node) -> Node {
        let node = if node.is_some() && node.kind() != SyntaxKind::SyntaxList {
            node
        } else {
            let nodes = node.syntax_children();
            if nodes.len() == 1 {
                nodes.get(0)
            } else {
                let list = self.factory().new_node_list(&nodes);
                self.factory().new_block(list, true /*multiLine*/)
            }
        };
        if node.kind() == SyntaxKind::SyntaxList {
            panic!("The result of visiting and lifting a Node may not be SyntaxList");
        }
        node
    }

    // Go: ast/visitor.go:194 visitNode
    fn visit_node_hooked(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.as_ref().and_then(|h| h.visit_node.clone()) {
            return hook(node, self);
        }
        self.visit_node(node)
    }

    // Go: ast/visitor.go:201 visitEmbeddedStatement
    fn visit_embedded_statement_hooked(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.as_ref().and_then(|h| h.visit_node.clone()) {
            let visited = hook(node, self);
            return self.lift_to_block(visited);
        }
        self.visit_embedded_statement(node)
    }

    // Go: ast/visitor.go:225 visitToken
    fn visit_token(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.as_ref().and_then(|h| h.visit_token.clone()) {
            return hook(node, self);
        }
        self.visit_node(node)
    }

    // Go: ast/visitor.go:232 visitNodes
    fn visit_nodes_hooked(&mut self, nodes: NodeList) -> NodeList {
        if let Some(hook) = self.hooks.as_ref().and_then(|h| h.visit_nodes.clone()) {
            return hook(nodes, self);
        }
        self.visit_nodes(nodes)
    }

    // Go: ast/visitor.go:239 visitModifiers
    fn visit_modifiers_hooked(&mut self, nodes: ModifierList) -> ModifierList {
        if let Some(hook) = self.hooks.as_ref().and_then(|h| h.visit_modifiers.clone()) {
            return hook(nodes, self);
        }
        self.visit_modifiers(nodes)
    }
}

/// A `NodeVisitor` of any context type: the part of it that `visit_each_child`
/// and the visit methods of `EmitContext` use. The methods are those of
/// `NodeVisitor` with the same names.
// SIZE: so these have one copy, not one for each context type.
pub trait ChildVisitor<'a> {
    fn factory(&self) -> &NodeFactory;
    fn emit_context(&self) -> Option<&'a EmitContext>;
    fn visit_node(&mut self, node: Node) -> Node;
    fn visit_nodes(&mut self, nodes: NodeList) -> NodeList;
    fn visit_embedded_statement(&mut self, node: Node) -> Node;
    fn visit_node_hooked(&mut self, node: Node) -> Node;
    fn visit_token(&mut self, node: Node) -> Node;
    fn visit_nodes_hooked(&mut self, nodes: NodeList) -> NodeList;
    fn visit_modifiers_hooked(&mut self, nodes: ModifierList) -> ModifierList;
    fn visit_embedded_statement_hooked(&mut self, node: Node) -> Node;
}

impl<'a, C> ChildVisitor<'a> for NodeVisitor<'a, C> {
    fn factory(&self) -> &NodeFactory {
        NodeVisitor::factory(self)
    }

    fn emit_context(&self) -> Option<&'a EmitContext> {
        self.emit_context
    }

    fn visit_node(&mut self, node: Node) -> Node {
        NodeVisitor::visit_node(self, node)
    }

    fn visit_nodes(&mut self, nodes: NodeList) -> NodeList {
        NodeVisitor::visit_nodes(self, nodes)
    }

    fn visit_embedded_statement(&mut self, node: Node) -> Node {
        NodeVisitor::visit_embedded_statement(self, node)
    }

    fn visit_node_hooked(&mut self, node: Node) -> Node {
        NodeVisitor::visit_node_hooked(self, node)
    }

    fn visit_token(&mut self, node: Node) -> Node {
        NodeVisitor::visit_token(self, node)
    }

    fn visit_nodes_hooked(&mut self, nodes: NodeList) -> NodeList {
        NodeVisitor::visit_nodes_hooked(self, nodes)
    }

    fn visit_modifiers_hooked(&mut self, nodes: ModifierList) -> ModifierList {
        NodeVisitor::visit_modifiers_hooked(self, nodes)
    }

    fn visit_embedded_statement_hooked(&mut self, node: Node) -> Node {
        NodeVisitor::visit_embedded_statement_hooked(self, node)
    }
}

/// The word of the visited field `word`. `hook` is its code in the child
/// table: Go has one of the `visit*` methods for it.
fn visit_child(v: &mut dyn ChildVisitor<'_>, hook: u32, word: u32) -> u32 {
    let (node, list) = (Node::of(word), NodeList::of(word));
    match (hook, v.emit_context()) {
        (hook::NODE, _) => v.visit_node_hooked(node).bits(),
        // Go: ast/visitor.go:201 visitEmbeddedStatement
        (hook::EMBEDDED_STATEMENT, Some(ec)) => ec.visit_embedded_statement(node, v).bits(),
        // Go: ast/visitor.go:211 visitIterationBody
        (hook::ITERATION_BODY, Some(ec)) => ec.visit_iteration_body(node, v).bits(),
        (hook::EMBEDDED_STATEMENT | hook::ITERATION_BODY, None) => {
            v.visit_embedded_statement_hooked(node).bits()
        }
        // Go: ast/visitor.go:218 visitFunctionBody
        (hook::FUNCTION_BODY, Some(ec)) => ec.visit_function_body(node, v).bits(),
        (hook::FUNCTION_BODY, None) => v.visit_node_hooked(node).bits(),
        (hook::MODIFIERS, _) => v.visit_modifiers_hooked(ModifierList::of(word)).bits(),
        // Go: ast/visitor.go:246 visitParameters
        (hook::PARAMETERS, Some(ec)) => ec.visit_parameters(list, v).bits(),
        // Go: ast/visitor.go:253 visitTopLevelStatements
        (hook::TOP_LEVEL_STATEMENTS, Some(ec)) => ec.visit_variable_environment(list, v).bits(),
        (hook::SLICE, _) => {
            // Go `core.SameMap(nodes, v.visitNode)`: nil results stay.
            let old = list.nodes();
            let new: Vec<Node> = old.iter().map(|n| v.visit_node_hooked(n)).collect();
            if old.iter().eq(new.iter().copied()) {
                word
            } else {
                v.factory().raw_list(&new)
            }
        }
        _ => v.visit_nodes_hooked(list).bits(),
    }
}

// Go: ast/ast_generated.go:9114 (n *Node) VisitEachChild
/// Go `node.VisitEachChild(v)`: visits each child field, nil fields too, and
/// updates the node.
fn visit_each_child(node: Node, v: &mut dyn ChildVisitor<'_>) -> Node {
    if is_source_file(node) {
        // Go: ast/ast.go:2519 (*SourceFile) VisitEachChild
        let statements = node.statement_list().bits();
        let statements = visit_child(v, hook::TOP_LEVEL_STATEMENTS, statements);
        let end = v.visit_token(node.end_of_file_token());
        return v
            .factory()
            .update_source_file(node, NodeList::of(statements), end);
    }
    let mut slots = NodeSlots::of(node);
    let mut changed = false;
    for (i, (hook, word)) in node.visit_slots() {
        let visited = visit_child(v, hook, word);
        slots.words()[i] = visited;
        changed |= visited != word;
    }
    if !changed {
        return node;
    }
    v.factory().copy_with(node, slots.words())
}

impl Node {
    /// `NodeVisitor::visit_each_child` for a visitor that has a callback.
    pub fn visit_each_child<C>(self, v: &mut NodeVisitor<'_, C>) -> Node {
        visit_each_child(self, v)
    }
}
