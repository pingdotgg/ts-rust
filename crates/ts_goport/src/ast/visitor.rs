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
//!   and `visitNode`). The exported ones keep the plain snake names
//!   (`visit_node`, `visit_nodes`, `visit_modifiers`,
//!   `visit_embedded_statement`), as the printer plan's contract gives them.
//!   The unexported hook-aware ones get a `_hooked` suffix.

use super::factory::NodeSlots;
use super::node::hook;
use crate::prelude::*;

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
pub struct NodeVisitorHooks<'a, C> {
    /// Overrides visiting a Node. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_node: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a TokenNode. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_token: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a NodeList. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_nodes: Option<VisitNodesHook<'a, C>>,
    /// Overrides visiting a ModifierList. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_modifiers: Option<VisitModifiersHook<'a, C>>,
    /// Overrides visiting a Node when it is the embedded statement body of an iteration statement, `if` statement, or `with` statement. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_embedded_statement: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a Node when it is the embedded statement body of an iteration statement. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_iteration_body: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a ParameterList. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_parameters: Option<VisitNodesHook<'a, C>>,
    /// Overrides visiting a function body. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_function_body: Option<VisitNodeHook<'a, C>>,
    /// Overrides visiting a variable environment. Only invoked by the VisitEachChild method on a given Node subtype.
    pub visit_top_level_statements: Option<VisitNodesHook<'a, C>>,
}

impl<C> Default for NodeVisitorHooks<'_, C> {
    fn default() -> Self {
        Self {
            visit_node: None,
            visit_token: None,
            visit_nodes: None,
            visit_modifiers: None,
            visit_embedded_statement: None,
            visit_iteration_body: None,
            visit_parameters: None,
            visit_function_body: None,
            visit_top_level_statements: None,
        }
    }
}

impl<C> Clone for NodeVisitorHooks<'_, C> {
    fn clone(&self) -> Self {
        Self {
            visit_node: self.visit_node.clone(),
            visit_token: self.visit_token.clone(),
            visit_nodes: self.visit_nodes.clone(),
            visit_modifiers: self.visit_modifiers.clone(),
            visit_embedded_statement: self.visit_embedded_statement.clone(),
            visit_iteration_body: self.visit_iteration_body.clone(),
            visit_parameters: self.visit_parameters.clone(),
            visit_function_body: self.visit_function_body.clone(),
            visit_top_level_statements: self.visit_top_level_statements.clone(),
        }
    }
}

// Go: ast/visitor.go:9 NodeVisitor
/// Go `ast.NodeVisitor`.
pub struct NodeVisitor<'a, C = ()> {
    /// Required. The callback used to visit a node. `None` is Go `nil`.
    pub visit: Option<VisitFn<'a, C>>,
    /// Required. The NodeFactory used to produce new nodes when passed to VisitEachChild.
    // PORT: Go stores `*NodeFactory`; `None` means the visitor's own default
    // factory (Go `&NodeFactory{}` in `NewNodeVisitor`). Read it with `factory()`.
    pub factory: Option<&'a NodeFactory>,
    default_factory: NodeFactory,
    /// Hooks to be invoked when visiting a node.
    pub hooks: NodeVisitorHooks<'a, C>,
    /// The emit context whose visit methods stand in for the parameters,
    /// function body, iteration body, top-level statements and embedded
    /// statement hooks when those hooks are unset. It replaces five `Rc`
    /// closures that `EmitContext::new_node_visitor` allocated per visitor.
    pub emit_context: Option<&'a crate::printer::EmitContext>,
    /// PORT: state that Go callbacks capture. See the module comment.
    pub ctx: C,
}

/// The plan name for `NodeVisitor`.
pub type Visitor<'a, C = ()> = NodeVisitor<'a, C>;

// Go: ast/visitor.go:28 NewNodeVisitor
// PORT: Go takes a nilable func; set `visit` to `None` after creation for a
// nil callback. `ctx` is the callback state (see the module comment).
pub fn new_node_visitor<'a, C>(
    visit: impl Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a,
    factory: Option<&'a NodeFactory>,
    hooks: NodeVisitorHooks<'a, C>,
    ctx: C,
) -> NodeVisitor<'a, C> {
    NodeVisitor {
        visit: Some(VisitFn::Rc(Rc::new(visit))),
        factory,
        default_factory: NodeFactory::default(),
        hooks,
        emit_context: None,
        ctx,
    }
}

/// As `new_node_visitor`, with a borrowed callback (no allocation).
pub fn new_node_visitor_ref<'a, C>(
    visit: &'a (dyn Fn(Node, &mut NodeVisitor<'a, C>) -> Node + 'a),
    factory: Option<&'a NodeFactory>,
    hooks: NodeVisitorHooks<'a, C>,
    ctx: C,
) -> NodeVisitor<'a, C> {
    NodeVisitor {
        visit: Some(VisitFn::Ref(visit)),
        factory,
        default_factory: NodeFactory::default(),
        hooks,
        emit_context: None,
        ctx,
    }
}

impl<'a, C> NodeVisitor<'a, C> {
    /// Go `v.Factory`.
    #[must_use]
    pub fn factory(&self) -> &NodeFactory {
        self.factory.unwrap_or(&self.default_factory)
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

        if let Some(result) = self.visit_slice_changed(nodes.nodes().iter()) {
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

        if let Some(result) = self.visit_slice_changed(nodes.nodes().iter()) {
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
    // `visit_slice_changed` gives `None` instead of that copy.
    pub fn visit_slice(&mut self, nodes: &[Node]) -> (Vec<Node>, bool) {
        match self.visit_slice_changed(nodes.iter().copied()) {
            Some(updated) => (updated, true),
            None => (nodes.to_vec(), false),
        }
    }

    /// Go `VisitSlice` over any node sequence (a `&[Node]` or a
    /// `NodeSlice`). `None` means "not changed": Go returns the input slice,
    /// so the caller keeps its own input and nothing is copied.
    // PORT: the body of Go `VisitSlice` (ast/visitor.go:138).
    // PERF: `nodes` is read in place. The clone of the iterator rereads the
    // unchanged prefix only when a node changes (Go `slices.Clone(nodes[:i])`).
    pub fn visit_slice_changed<I>(&mut self, nodes: I) -> Option<Vec<Node>>
    where
        I: Iterator<Item = Node> + Clone,
    {
        if self.visit.is_none() {
            return None;
        }

        let prefix = nodes.clone();
        let mut rest = nodes;
        let mut i = 0;
        while let Some(node) = rest.next() {
            if self.visit.is_none() {
                break;
            }

            let mut visited = self.call_visit(node);
            if visited.is_nil() || visited != node {
                let mut updated: Vec<Node> = Vec::with_capacity(prefix.size_hint().0);
                updated.extend(prefix.take(i));

                loop {
                    // finish prior loop
                    if visited.is_nil() {
                        // do nothing
                    } else if visited.kind() == SyntaxKind::SyntaxList {
                        updated.extend(visited.syntax_children());
                    } else {
                        updated.push(visited);
                    }

                    // loop over remaining elements
                    let Some(next) = rest.next() else {
                        break;
                    };

                    if self.visit.is_some() {
                        visited = self.call_visit(next);
                    } else {
                        updated.push(next);
                        updated.extend(rest);
                        break;
                    }
                }

                return Some(updated);
            }
            i += 1;
        }

        None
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
                let list = self.factory().new_node_list(&nodes.to_vec());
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
        if let Some(hook) = self.hooks.visit_node.clone() {
            return hook(node, self);
        }
        self.visit_node(node)
    }

    // Go: ast/visitor.go:201 visitEmbeddedStatement
    fn visit_embedded_statement_hooked(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.visit_embedded_statement.clone() {
            return hook(node, self);
        }
        if let Some(ec) = self.emit_context {
            return ec.visit_embedded_statement(node, self);
        }
        if let Some(hook) = self.hooks.visit_node.clone() {
            let visited = hook(node, self);
            return self.lift_to_block(visited);
        }
        self.visit_embedded_statement(node)
    }

    // Go: ast/visitor.go:211 visitIterationBody
    fn visit_iteration_body(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.visit_iteration_body.clone() {
            return hook(node, self);
        }
        if let Some(ec) = self.emit_context {
            return ec.visit_iteration_body(node, self);
        }
        self.visit_embedded_statement_hooked(node)
    }

    // Go: ast/visitor.go:218 visitFunctionBody
    fn visit_function_body(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.visit_function_body.clone() {
            return hook(node, self);
        }
        if let Some(ec) = self.emit_context {
            return ec.visit_function_body(node, self);
        }
        self.visit_node_hooked(node)
    }

    // Go: ast/visitor.go:225 visitToken
    fn visit_token(&mut self, node: Node) -> Node {
        if let Some(hook) = self.hooks.visit_token.clone() {
            return hook(node, self);
        }
        self.visit_node(node)
    }

    // Go: ast/visitor.go:232 visitNodes
    fn visit_nodes_hooked(&mut self, nodes: NodeList) -> NodeList {
        if let Some(hook) = self.hooks.visit_nodes.clone() {
            return hook(nodes, self);
        }
        self.visit_nodes(nodes)
    }

    // Go: ast/visitor.go:239 visitModifiers
    fn visit_modifiers_hooked(&mut self, nodes: ModifierList) -> ModifierList {
        if let Some(hook) = self.hooks.visit_modifiers.clone() {
            return hook(nodes, self);
        }
        self.visit_modifiers(nodes)
    }

    // Go: ast/visitor.go:246 visitParameters
    fn visit_parameters(&mut self, nodes: NodeList) -> NodeList {
        if let Some(hook) = self.hooks.visit_parameters.clone() {
            return hook(nodes, self);
        }
        if let Some(ec) = self.emit_context {
            return ec.visit_parameters(nodes, self);
        }
        self.visit_nodes_hooked(nodes)
    }

    // Go: ast/visitor.go:253 visitTopLevelStatements
    fn visit_top_level_statements(&mut self, nodes: NodeList) -> NodeList {
        if let Some(hook) = self.hooks.visit_top_level_statements.clone() {
            return hook(nodes, self);
        }
        if let Some(ec) = self.emit_context {
            return ec.visit_variable_environment(nodes, self);
        }
        self.visit_nodes_hooked(nodes)
    }
}

/// A `NodeVisitor` of any context type, for `visit_each_child`.
// SIZE: one copy of the loop, not one for each context type.
trait ChildVisitor {
    fn factory(&self) -> &NodeFactory;
    /// The word of the visited field `word`. `hook` is its code in the child
    /// table: Go has one of the `visit*` methods for it.
    fn visit_child(&mut self, hook: u32, word: u32) -> u32;
    fn visit_token(&mut self, node: Node) -> Node;
}

impl<C> ChildVisitor for NodeVisitor<'_, C> {
    fn factory(&self) -> &NodeFactory {
        NodeVisitor::factory(self)
    }

    fn visit_child(&mut self, hook: u32, word: u32) -> u32 {
        let (node, list) = (Node::of(word), NodeList::of(word));
        match hook {
            hook::NODE => self.visit_node_hooked(node).bits(),
            hook::EMBEDDED_STATEMENT => self.visit_embedded_statement_hooked(node).bits(),
            hook::ITERATION_BODY => self.visit_iteration_body(node).bits(),
            hook::FUNCTION_BODY => self.visit_function_body(node).bits(),
            hook::MODIFIERS => self.visit_modifiers_hooked(ModifierList::of(word)).bits(),
            hook::PARAMETERS => self.visit_parameters(list).bits(),
            hook::TOP_LEVEL_STATEMENTS => self.visit_top_level_statements(list).bits(),
            hook::SLICE => {
                // Go `core.SameMap(nodes, v.visitNode)`: nil results stay.
                let old = list.nodes();
                let new: Vec<Node> = old.iter().map(|n| self.visit_node_hooked(n)).collect();
                if old.iter().eq(new.iter().copied()) {
                    word
                } else {
                    NodeVisitor::factory(self).raw_list(&new)
                }
            }
            _ => self.visit_nodes_hooked(list).bits(),
        }
    }

    fn visit_token(&mut self, node: Node) -> Node {
        NodeVisitor::visit_token(self, node)
    }
}

// Go: ast/ast_generated.go:9114 (n *Node) VisitEachChild
/// Go `node.VisitEachChild(v)`: visits each child field, nil fields too, and
/// updates the node.
fn visit_each_child(node: Node, v: &mut dyn ChildVisitor) -> Node {
    if is_source_file(node) {
        // Go: ast/ast.go:2519 (*SourceFile) VisitEachChild
        let statements = v.visit_child(hook::TOP_LEVEL_STATEMENTS, node.statement_list().bits());
        let end = v.visit_token(node.end_of_file_token());
        return v
            .factory()
            .update_source_file(node, NodeList::of(statements), end);
    }
    let mut slots = NodeSlots::of(node);
    let mut changed = false;
    for (i, (hook, word)) in node.visit_slots() {
        let visited = v.visit_child(hook, word);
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
