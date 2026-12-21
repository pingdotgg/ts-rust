//! Port of Go `printer/emitcontext.go`.
//!
//! `EmitContext` stores side tables that transforms write and the printer
//! reads: emit flags, comment and source map ranges, original node links,
//! auto-generated name info and emit helpers.

use crate::flags_macros::go_enum;
use crate::prelude::*;

use super::factory::NodeFactory;
use super::helpers::EmitHelper;
use super::types::{EmitFlags, GeneratedIdentifierFlags};
use hashbrown::hash_map::Entry;
use std::sync::atomic::{AtomicU32, Ordering};

/// Go `*EmitHelper`. Go compares helpers by pointer.
// PORT: Go helpers are package-level `var`s, so a helper is a
// `&'static EmitHelper` and identity is `std::ptr::eq`.
pub type EmitHelperRef = &'static EmitHelper;

// Stores side-table information used during transformation that can be read by the printer to customize emit
//
// NOTE: EmitContext is not guaranteed to be thread-safe.
// PORT: Go mutates the context through a pointer that many objects share.
// Here the context is shared as `Rc<EmitContext>`, so each field is a
// `RefCell`. Methods never hold a borrow across a factory or visitor call.
pub struct EmitContext {
    /// Go `Factory`. Required. The NodeFactory to use to create new nodes.
    // PORT: the factory holds a `Weak` to this context, so a context is freed
    // with its last `Rc`.
    pub(crate) factory: NodeFactory,
    pub(crate) auto_generate: RefCell<FxHashMap<Node, AutoGenerateInfo>>,
    pub(crate) text_source: RefCell<FxHashMap<Node, Node>>,
    pub(crate) original: RefCell<Originals>,
    pub(crate) display: RefCell<FxHashMap<Node, NodeList>>,
    pub(crate) emit_nodes: RefCell<EmitNodes>,
    pub(crate) assigned_name: RefCell<FxHashMap<Node, Node>>,
    pub(crate) class_this: RefCell<FxHashMap<Node, Node>>,
    var_scope_stack: RefCell<Vec<VarScope>>,
    let_scope_stack: RefCell<Vec<VarScope>>,
    /// Go `collections.OrderedSet[*EmitHelper]`.
    // PORT: an insertion-ordered `Vec` with pointer-identity checks.
    pub(crate) emit_helpers: RefCell<Vec<EmitHelperRef>>,
}

/// Go `environmentFlags`.
pub(crate) type EnvironmentFlags = i32;

pub(crate) const ENVIRONMENT_FLAGS_IN_PARAMETERS: EnvironmentFlags = 1 << 0; // currently visiting a parameter list
pub(crate) const ENVIRONMENT_FLAGS_VARIABLES_HOISTED_IN_PARAMETERS: EnvironmentFlags = 1 << 1; // a temp variable was hoisted while visiting a parameter list

/// Go `varScope`.
#[derive(Default, Debug)]
pub(crate) struct VarScope {
    pub(crate) variables: Nodes,
    pub(crate) flags: EnvironmentFlags,
    pub(crate) initialization_statements: Nodes,
}

// Go: printer/emitcontext.go:45 NewEmitContext
/// The nodes that the context makes go to the memory of the thread
/// (`ast/heaps.rs`).
#[must_use]
pub fn new_emit_context() -> Rc<EmitContext> {
    new_emit_context_in(None)
}

/// `new_emit_context` for a context whose nodes go to `memory`. They are
/// freed with the context, or with its `PrintTables`: nothing else may keep
/// them. Go frees them at the same point (`emitContext.Factory.ReleaseArenas`,
/// compiler/emitter.go:331).
#[must_use]
pub fn new_emit_context_with_memory(memory: NodeMemory) -> Rc<EmitContext> {
    memory.give_to_thread();
    new_emit_context_in(Some(memory))
}

fn new_emit_context_in(memory: Option<NodeMemory>) -> Rc<EmitContext> {
    Rc::new_cyclic(|context| EmitContext {
        factory: NodeFactory::new(context, memory),
        auto_generate: RefCell::default(),
        text_source: RefCell::default(),
        original: RefCell::default(),
        display: RefCell::default(),
        emit_nodes: RefCell::default(),
        assigned_name: RefCell::default(),
        class_this: RefCell::default(),
        var_scope_stack: RefCell::default(),
        let_scope_stack: RefCell::default(),
        emit_helpers: RefCell::default(),
    })
}

/// The nodes and the side tables of an `EmitContext` after the transforms,
/// for a print on another thread (`program_emit`). The variable and lexical
/// scopes are not in it: they are empty then. Display type arguments are not
/// in it: only the node builder of a hover or a message makes them.
// PORT: not in Go, where threads share the context. The hooks of the context
// are `Rc`s, so the context itself stays on its thread.
pub struct PrintTables {
    auto_generate: FxHashMap<Node, AutoGenerateInfo>,
    text_source: FxHashMap<Node, Node>,
    original: Originals,
    emit_nodes: EmitNodes,
    assigned_name: FxHashMap<Node, Node>,
    class_this: FxHashMap<Node, Node>,
    emit_helpers: Vec<EmitHelperRef>,
    /// The nodes of the context (`new_emit_context_with_memory`).
    memory: NodeMemory,
}

impl EmitContext {
    /// Moves the nodes and the side tables out of this context.
    ///
    /// # Panics
    ///
    /// When the context does not own its nodes.
    #[must_use]
    pub fn take_print_tables(&self) -> PrintTables {
        let memory = self
            .factory
            .memory()
            .expect("a context that owns its nodes");
        debug_assert!(self.display.borrow().is_empty());
        PrintTables {
            auto_generate: self.auto_generate.take(),
            text_source: self.text_source.take(),
            original: self.original.take(),
            emit_nodes: self.emit_nodes.take(),
            assigned_name: self.assigned_name.take(),
            class_this: self.class_this.take(),
            emit_helpers: self.emit_helpers.take(),
            memory: memory.take(),
        }
    }

    /// A new context with the nodes and the side tables `tables`.
    #[must_use]
    pub fn from_print_tables(tables: PrintTables) -> Rc<EmitContext> {
        let c = new_emit_context_with_memory(tables.memory);
        c.auto_generate.replace(tables.auto_generate);
        c.text_source.replace(tables.text_source);
        c.original.replace(tables.original);
        c.emit_nodes.replace(tables.emit_nodes);
        c.assigned_name.replace(tables.assigned_name);
        c.class_this.replace(tables.class_this);
        c.emit_helpers.replace(tables.emit_helpers);
        c
    }
}

/// PORT: not in Go. ts#64649: the emit nodes of parse-tree nodes in the
/// emit context of a file's JS part after its script transforms
/// (`EmitContext::export_parse_emit_nodes`). Go runs the JS and d.ts parts
/// of a file in one context (compiler/emitter.go:50-53), so the d.ts
/// transforms and printer read what the JS transforms wrote on parse-tree
/// nodes: `EFNoTrailingSourceMap` on the names of changed parameters
/// (legacydecorators.go:145, esdecorator.go:1821), `EFNoLeadingComments` on
/// member names (esdecorator.go:1439), the type nodes of typed variable
/// names (typeeraser.go:192). Where the port runs the two parts in two
/// contexts (`program_emit`: the JS part on the emit pool), the d.ts part
/// imports all of these entries into its new context before its transforms
/// (`EmitContext::import_parse_emit_nodes`).
///
/// What the d.ts part does not get, none of which a d.ts part reads:
/// - entries whose key the JS part made: a d.ts tree holds parse-tree nodes
///   and nodes that the d.ts part made, never a node that the JS part made;
/// - the other tables (`original`, `auto_generate`, ...): the JS transforms
///   key them only with nodes that they made;
/// - the external helpers module name (an identifier that the JS part made,
///   see `export_parse_emit_nodes`);
/// - what the JS print writes after the export (Go printer.go:1601,
///   `EFNoSourceMap` on a function body): a d.ts never prints a body.
pub struct ParseEmitNodes(Vec<(Node, EmitNode)>);

impl EmitContext {
    /// The emit node of every parse-tree key of this context, each a full
    /// copy (`ParseEmitNodes`). The one field that is not copied is the
    /// external helpers module name: that identifier is freed with the JS
    /// part, and the d.ts printer has `NoEmitHelpers` and no helper name
    /// identifier (Go printer.go:1157, :4638), so it never reads it.
    ///
    /// # Panics
    ///
    /// When a type node (Go typeeraser.go:192 `SetTypeNode(name, n.Type)`)
    /// is not a parse-tree node: it would be freed with the JS part. Go sets
    /// only the parsed or reparsed (JSDoc `@type`) type of a parse-tree
    /// variable declaration, so this is a port error, and it stops the emit
    /// instead of a d.ts that differs from Go.
    #[must_use]
    pub fn export_parse_emit_nodes(&self) -> ParseEmitNodes {
        let emit_nodes = self.emit_nodes.borrow();
        let entries = emit_nodes
            .parsed_keys
            .iter()
            .filter(|&&node| is_parse_tree_node(node))
            .filter_map(|&node| {
                let mut emit_node = emit_nodes.try_get(node)?.clone();
                emit_node.external_helpers_module_name = Node::NIL;
                assert!(
                    emit_node.type_node.is_nil() || is_parse_tree_node(emit_node.type_node),
                    "the JS transforms set a type node that is not a parse-tree node"
                );
                Some((node, emit_node))
            })
            .collect();
        ParseEmitNodes(entries)
    }

    /// Adds the emit nodes `nodes` (`export_parse_emit_nodes` of a JS part)
    /// to this new context of the file's d.ts part, before its declaration
    /// transforms: an update or clone in those transforms copies them
    /// (Go `SetOriginalEx`, emitcontext.go:434), so they must be here first.
    pub fn import_parse_emit_nodes(&self, nodes: ParseEmitNodes) {
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        for (node, emit_node) in nodes.0 {
            *emit_nodes.get(node) = emit_node;
        }
    }
}

impl EmitContext {
    /// Go `c.Factory`.
    #[must_use]
    pub fn factory(&self) -> &NodeFactory {
        &self.factory
    }

    // Go: printer/emitcontext.go:55 onUpdate
    pub(crate) fn on_update(&self, updated: Node, original: Node) {
        self.set_original(updated, original);
    }

    // Go: printer/emitcontext.go:59 onClone
    pub(crate) fn on_clone(&self, updated: Node, original: Node) {
        self.set_original(updated, original);
        if is_identifier(updated) || is_private_identifier(updated) {
            if let Some(auto_generate) = self.get_auto_generate_info(original) {
                self.auto_generate
                    .borrow_mut()
                    .insert(updated, auto_generate);
            }
        }
    }

    //
    // Environment tracking
    //

    // Go: printer/emitcontext.go:89 StartVariableEnvironment
    // Starts a new VariableEnvironment used to track hoisted `var` statements and function declarations.
    //
    // NOTE: This is the equivalent of `transformContext.startLexicalEnvironment` in Strada.
    pub fn start_variable_environment(&self) {
        self.var_scope_stack.borrow_mut().push(VarScope::default());
        self.start_lexical_environment();
    }

    // Go: printer/emitcontext.go:97 EndVariableEnvironment
    // Ends the current VariableEnvironment, returning a list of statements that should be emitted at the start of the current scope.
    //
    // NOTE: This is the equivalent of `transformContext.endLexicalEnvironment` in Strada.
    pub fn end_variable_environment(&self) -> Nodes {
        let scope = self.var_scope_stack.borrow_mut().pop();
        let scope = scope.expect("stack is empty");
        let mut statements = Nodes::new();
        if !scope.variables.is_empty() {
            statements.push(
                self.factory(),
                self.new_hoisted_statement(&scope.variables, NodeFlags::NONE),
            );
        }
        statements.extend(self.factory(), &scope.initialization_statements);
        statements.extend(self.factory(), &self.end_lexical_environment());
        statements
    }

    /// The `var` or `let` statement of the variables of an environment.
    fn new_hoisted_statement(&self, variables: &[Node], flags: NodeFlags) -> Node {
        let f = self.factory();
        let var_decl_list = f.new_variable_declaration_list(f.new_node_list(variables), flags);
        let var_statement =
            f.new_variable_statement(ModifierList::NIL /*modifiers*/, var_decl_list);
        self.set_emit_flags(var_statement, EmitFlags::CUSTOM_PROLOGUE);
        var_statement
    }

    // Go: printer/emitcontext.go:116 EndAndMergeVariableEnvironmentList
    // Invokes c.EndVariableEnvironment() and merges the results into `statements`
    pub fn end_and_merge_variable_environment_list(&self, statements: NodeList) -> NodeList {
        self.merge_environment_list(statements, &self.end_variable_environment())
    }

    // Go: printer/emitcontext.go:132 EndAndMergeVariableEnvironment
    // Invokes c.EndVariableEnvironment() and merges the results into `statements`
    pub fn end_and_merge_variable_environment(&self, statements: &[Node]) -> Nodes {
        self.merge_environment(statements, &self.end_variable_environment())
    }

    // Go: printer/emitcontext.go:144 AddVariableDeclaration
    // Adds a `var` declaration to the current VariableEnvironment
    //
    // NOTE: This is the equivalent of `transformContext.hoistVariableDeclaration` in Strada.
    pub fn add_variable_declaration(&self, name: Node) {
        let var_decl = self.factory().new_variable_declaration(
            name,
            Node::NIL, /*exclamationToken*/
            Node::NIL, /*typeNode*/
            Node::NIL, /*initializer*/
        );
        self.set_emit_flags(var_decl, EmitFlags::NO_NESTED_SOURCE_MAPS);
        self.with_var_scope(|scope| {
            scope.variables.push(self.factory(), var_decl);
            if scope.flags & ENVIRONMENT_FLAGS_IN_PARAMETERS != 0 {
                scope.flags |= ENVIRONMENT_FLAGS_VARIABLES_HOISTED_IN_PARAMETERS;
            }
        });
    }

    /// Go `c.varScopeStack.Peek()`.
    fn with_var_scope<R>(&self, f: impl FnOnce(&mut VarScope) -> R) -> R {
        let mut stack = self.var_scope_stack.borrow_mut();
        f(stack.last_mut().expect("stack is empty"))
    }

    // Go: printer/emitcontext.go:169 StartLexicalEnvironment
    // Starts a new LexicalEnvironment used to track block-scoped `let`, `const`, and `using` declarations.
    //
    // NOTE: This is the equivalent of `transformContext.startBlockScope` in Strada.
    // NOTE: This is *not* the same as `startLexicalEnvironment` in Strada as that method is incorrectly named.
    pub fn start_lexical_environment(&self) {
        self.let_scope_stack.borrow_mut().push(VarScope::default());
    }

    // Go: printer/emitcontext.go:177 EndLexicalEnvironment
    // Ends the current EndLexicalEnvironment, returning a list of statements that should be emitted at the start of the current scope.
    //
    // NOTE: This is the equivalent of `transformContext.endLexicalEnvironment` in Strada.
    // NOTE: This is *not* the same as `endLexicalEnvironment` in Strada as that method is incorrectly named.
    pub fn end_lexical_environment(&self) -> Nodes {
        let scope = self.let_scope_stack.borrow_mut().pop();
        let variables = scope.expect("stack is empty").variables;
        if variables.is_empty() {
            return Nodes::new();
        }
        Nodes::of(
            self.factory(),
            &[self.new_hoisted_statement(&variables, NodeFlags::LET)],
        )
    }

    // Go: printer/emitcontext.go:217 AddLexicalDeclaration
    // Adds a `let` declaration to the current LexicalEnvironment.
    pub fn add_lexical_declaration(&self, name: Node) {
        let var_decl = self.factory().new_variable_declaration(
            name,
            Node::NIL, /*exclamationToken*/
            Node::NIL, /*typeNode*/
            Node::NIL, /*initializer*/
        );
        self.set_emit_flags(var_decl, EmitFlags::NO_NESTED_SOURCE_MAPS);
        let mut stack = self.let_scope_stack.borrow_mut();
        let scope = stack.last_mut().expect("stack is empty");
        scope.variables.push(self.factory(), var_decl);
    }

    // Go: printer/emitcontext.go:225 MergeEnvironmentList
    // Merges declarations produced by c.EndVariableEnvironment() or c.EndLexicalEnvironment() into a statement list
    pub fn merge_environment_list(&self, statements: NodeList, declarations: &[Node]) -> NodeList {
        match self.merge_environment_(&statements.nodes(), declarations) {
            Some(result) => self
                .factory()
                .new_node_list_with_loc(&result, statements.loc()),
            None => statements,
        }
    }

    // Go: printer/emitcontext.go:235 MergeEnvironment
    // Merges declarations produced by c.EndVariableEnvironment() or c.EndLexicalEnvironment() into a slice of statements
    pub fn merge_environment(&self, statements: &[Node], declarations: &[Node]) -> Nodes {
        match self.merge_environment_(statements, declarations) {
            Some(result) => result,
            None => Nodes::of(self.factory(), statements),
        }
    }

    // Go: printer/emitcontext.go:240 mergeEnvironment
    /// `None`: nothing changed.
    fn merge_environment_(&self, statements: &[Node], declarations: &[Node]) -> Option<Nodes> {
        if declarations.is_empty() {
            return None;
        }

        // When we merge new lexical statements into an existing statement list, we merge them in the following manner:
        //
        // Given:
        //
        // | Left                               | Right                               |
        // |------------------------------------|-------------------------------------|
        // | [standard prologues (left)]        | [standard prologues (right)]        |
        // | [hoisted functions (left)]         | [hoisted functions (right)]         |
        // | [hoisted variables (left)]         | [hoisted variables (right)]         |
        // | [lexical init statements (left)]   | [lexical init statements (right)]   |
        // | [other statements (left)]          |                                     |
        //
        // The resulting statement list will be:
        //
        // | Result                              |
        // |-------------------------------------|
        // | [standard prologues (right)]        |
        // | [standard prologues (left)]         |
        // | [hoisted functions (right)]         |
        // | [hoisted functions (left)]          |
        // | [hoisted variables (right)]         |
        // | [hoisted variables (left)]          |
        // | [lexical init statements (right)]   |
        // | [lexical init statements (left)]    |
        // | [other statements (left)]           |
        //
        // NOTE: It is expected that new lexical init statements must be evaluated before existing lexical init statements,
        // as the prior transformation may depend on the evaluation of the lexical init statements to be in the correct state.

        let left = self.prologue_ends(statements);
        let right = self.prologue_ends(declarations);
        if right[3] != declarations.len() {
            panic!("Expected declarations to be valid standard or custom prologues");
        }

        let f = self.factory();
        let left_prologues = &statements[..left[0]];
        // standard prologues from right that are not already in left
        let mut merged = Nodes::filter(f, &declarations[..right[0]], &mut |prologue| {
            let text = prologue.expression().text();
            !left_prologues
                .iter()
                .any(|left| left.expression().text() == text)
        });
        merged.extend(f, left_prologues);
        // hoisted functions, then hoisted variables
        for i in 0..2 {
            merged.extend(f, &declarations[right[i]..right[i + 1]]);
            merged.extend(f, &statements[left[i]..left[i + 1]]);
        }
        merged.extend(f, &declarations[right[2]..]);
        merged.extend(f, &statements[left[2]..]);
        (merged.len() != statements.len()).then_some(merged)
    }

    // Go: printer/utilities.go:736 findSpanEndWithEmitContext
    // Go: printer/utilities.go:744 findSpanEnd
    /// Where the standard prologues, the hoisted functions, the hoisted
    /// variables and the other custom prologues of `statements` end.
    fn prologue_ends(&self, statements: &[Node]) -> [usize; 4] {
        let mut end = 0;
        let mut span_end = |test: &dyn Fn(Node) -> bool| {
            while statements.get(end).is_some_and(|&node| test(node)) {
                end += 1;
            }
            end
        };
        [
            span_end(&is_prologue_directive),
            span_end(&|node| self.is_hoisted_function(node)),
            span_end(&|node| self.is_hoisted_variable_statement(node)),
            span_end(&|node| self.is_custom_prologue(node)),
        ]
    }

    // Go: printer/emitcontext.go:334 isCustomPrologue
    fn is_custom_prologue(&self, node: Node) -> bool {
        self.emit_flags(node).intersects(EmitFlags::CUSTOM_PROLOGUE)
    }

    // Go: printer/emitcontext.go:338 isHoistedFunction
    fn is_hoisted_function(&self, node: Node) -> bool {
        self.is_custom_prologue(node) && is_function_declaration(node)
    }

    // Go: printer/emitcontext.go:346 isHoistedVariableStatement
    fn is_hoisted_variable_statement(&self, node: Node) -> bool {
        self.is_custom_prologue(node)
            && is_variable_statement(node)
            && node
                .declaration_list()
                .declarations()
                .nodes()
                .iter()
                .all(is_hoisted_variable)
    }

    //
    // Name Generation
    //

    // Go: printer/emitcontext.go:357 HasAutoGenerateInfo
    // Gets whether a given name has an associated AutoGenerateInfo entry.
    #[must_use]
    pub fn has_auto_generate_info(&self, node: Node) -> bool {
        if node.is_some() {
            // PERF: no hash of the key while the map is empty.
            let auto_generate = self.auto_generate.borrow();
            return !auto_generate.is_empty() && auto_generate.contains_key(&node);
        }
        false
    }

    /// True when some node has an auto-generate record (`AutoGenerate`).
    // PORT: no Go counterpart. The printer skips name walks that can
    // change nothing (`Printer::generate_all_member_names`).
    #[must_use]
    pub fn has_any_auto_generate_info(&self) -> bool {
        !self.auto_generate.borrow().is_empty()
    }

    // Go: printer/emitcontext.go:366 GetAutoGenerateInfo
    // Gets the associated AutoGenerateInfo entry for a given name.
    // PORT: Go returns the shared `*AutoGenerateInfo`; this returns a copy.
    #[must_use]
    pub fn get_auto_generate_info(&self, name: Node) -> Option<AutoGenerateInfo> {
        if name.is_nil() {
            return None;
        }
        self.auto_generate.borrow().get(&name).copied()
    }

    // Go: printer/emitcontext.go:374 GetNodeForGeneratedName
    // Walks the associated AutoGenerateInfo entries of a name to find the root Nopde from which the name should be generated.
    #[must_use]
    pub fn get_node_for_generated_name(&self, name: Node) -> Node {
        match self.get_auto_generate_info(name) {
            Some(info) if info.flags.is_node() => {
                self.get_node_for_generated_name_worker(info.node, info.id)
            }
            _ => name,
        }
    }

    // Go: printer/emitcontext.go:381 getNodeForGeneratedNameWorker
    pub(crate) fn get_node_for_generated_name_worker(
        &self,
        mut node: Node,
        auto_generate_id: AutoGenerateId,
    ) -> Node {
        let mut original = self.original(node);
        while original.is_some() {
            node = original;
            if is_member_name(node) {
                // if "node" is a different generated name (having a different "autoGenerateId"), use it and stop traversing.
                let auto_generate = self.auto_generate.borrow().get(&node).cloned();
                let Some(auto_generate) = auto_generate else {
                    break;
                };
                if auto_generate.flags.is_node() && auto_generate.id != auto_generate_id {
                    break;
                }
                if auto_generate.flags.is_node() {
                    original = auto_generate.node;
                    continue;
                }
            }
            original = self.original(node);
        }
        node
    }

    //
    // Original Node Tracking
    //

    // Go: printer/emitcontext.go:426 SetOriginal
    // Sets the original node for a given node.
    //
    // NOTE: This is the equivalent to `setOriginalNode` in Strada.
    pub fn set_original(&self, node: Node, original: Node) {
        self.set_original_ex(node, original, false);
    }

    // Go: printer/emitcontext.go:430 UnsetOriginal
    pub fn unset_original(&self, node: Node) {
        self.original.borrow_mut().remove(node);
    }

    // Go: printer/emitcontext.go:434 SetOriginalEx
    pub fn set_original_ex(&self, node: Node, original: Node, allow_overwrite: bool) {
        if original.is_nil() {
            panic!("Original cannot be nil.");
        }

        // PERF: one lookup of `node`, not a get and an insert.
        if !self
            .original
            .borrow_mut()
            .set(node, original, allow_overwrite)
        {
            return;
        }
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        // PERF: copy only the fields that `copy_from` reads, not
        // the whole boxed emit node with its comment lists.
        if let Some(source) = emit_nodes.try_get(original).map(|e| e.copied_fields()) {
            emit_nodes.get(node).copy_from(source);
        }
        let mut display = self.display.borrow_mut();
        // PERF: no lookup in the usual case, an empty table.
        if !display.is_empty()
            && let Some(&type_arguments) = display.get(&original)
        {
            display.insert(node, type_arguments);
        }
    }

    // Go: printer/emitcontext.go:564 DisplayTypeArguments
    /// The type arguments shown with `node`: after an identifier in an entity
    /// name or property access, as in `C<string>.x`, or in place of a
    /// signature's type parameters, as in `<string>(value: string)`. They may
    /// include type parameter declarations, as in
    /// `C<out T extends string = "a">.prototype`. Nil when there are none.
    #[inline]
    #[must_use]
    pub fn display_type_arguments(&self, node: Node) -> NodeList {
        let display = self.display.borrow();
        if display.is_empty() {
            return NodeList::NIL;
        }
        display.get(&node).copied().unwrap_or(NodeList::NIL)
    }

    // Go: printer/emitcontext.go:568 SetDisplayTypeArguments
    pub fn set_display_type_arguments(&self, node: Node, type_arguments: NodeList) {
        self.display.borrow_mut().insert(node, type_arguments);
    }

    // Go: printer/emitcontext.go:577 ClearDisplayTypeArguments
    /// Removes all display type arguments, so they are not retained once
    /// their nodes have been printed.
    pub fn clear_display_type_arguments(&self) {
        self.display.borrow_mut().clear();
    }

    // Go: printer/emitcontext.go:462 Original
    // Gets the original node for a given node.
    //
    // NOTE: This is the equivalent to reading `node.original` in Strada.
    #[must_use]
    pub fn original(&self, node: Node) -> Node {
        self.original.borrow().get(node)
    }

    // Go: printer/emitcontext.go:470 MostOriginal
    // Gets the most original node associated with this node by walking Original pointers.
    //
    // NOTE: This method is analogous to `getOriginalNode` in the old compiler, but the name has changed to avoid accidental
    // conflation with `SetOriginal`/`Original`
    #[must_use]
    pub fn most_original(&self, mut node: Node) -> Node {
        if node.is_some() {
            let mut original = self.original(node);
            while original.is_some() {
                node = original;
                original = self.original(node);
            }
        }
        node
    }

    // Go: printer/emitcontext.go:484 ParseNode
    // Gets the original parse tree node for a given node.
    //
    // NOTE: This is the equivalent to `getParseTreeNode` in Strada.
    #[must_use]
    pub fn parse_node(&self, node: Node) -> Node {
        let node = self.most_original(node);
        if node.is_some() && is_parse_tree_node(node) {
            return node;
        }
        Node::NIL
    }

    // Go: printer/emitcontext.go:492 IsFileLevelUniqueName
    // PORT: `source_file_has_identifier` is Go `(*SourceFile).HasIdentifier`
    // (tsgo#4731, the syntax lane's part).
    pub fn is_file_level_unique_name(
        &self,
        source_file: Node,
        name: &str,
        has_global_name: Option<&dyn Fn(&str) -> bool>,
    ) -> bool {
        if let Some(has_global_name) = has_global_name
            && has_global_name(name)
        {
            return false;
        }
        let source_file = self.most_original(source_file);
        !source_file_has_identifier(source_file, name)
    }
}

// Go: printer/emitcontext.go:342 isHoistedVariable
fn is_hoisted_variable(node: Node) -> bool {
    is_identifier(node.name()) && node.initializer().is_nil()
}

/// Go `AutoGenerateOptions`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AutoGenerateOptions {
    pub flags: GeneratedIdentifierFlags,
    pub prefix: Name,
    pub suffix: Name,
}

impl AutoGenerateOptions {
    /// Go `AutoGenerateOptions{Flags: flags}`.
    #[must_use]
    pub fn of(flags: GeneratedIdentifierFlags) -> Self {
        Self {
            flags,
            ..Self::default()
        }
    }
}

/// Go `nextAutoGenerateId atomic.Uint32`. Use `next_auto_generate_id()` for
/// Go `AutoGenerateId(nextAutoGenerateId.Add(1))`.
pub static NEXT_AUTO_GENERATE_ID: AtomicU32 = AtomicU32::new(0);

/// Go `AutoGenerateId(nextAutoGenerateId.Add(1))`.
#[must_use]
pub fn next_auto_generate_id() -> AutoGenerateId {
    AutoGenerateId(NEXT_AUTO_GENERATE_ID.fetch_add(1, Ordering::Relaxed) + 1)
}

/// Go `AutoGenerateId`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AutoGenerateId(pub u32);

/// Go `AutoGenerateInfo`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AutoGenerateInfo {
    pub flags: GeneratedIdentifierFlags, // Specifies whether to auto-generate the text for an identifier.
    pub id: AutoGenerateId, // Ensures unique generated identifiers get unique names, but clones get the same name.
    pub prefix: Name,       // Optional prefix to apply to the start of the generated name
    pub suffix: Name,       // Optional suffix to apply to the end of the generated name
    pub node: Node, // For a GeneratedIdentifierFlagsNode, the node from which to generate an identifier
}

//
// Emit-related Data
//

/// Go `emitNodeFlags`.
pub(crate) type EmitNodeFlags = u32;

pub(crate) const HAS_COMMENT_RANGE: EmitNodeFlags = 1 << 0;
pub(crate) const HAS_SOURCE_MAP_RANGE: EmitNodeFlags = 1 << 1;

// Go: printer/emitcontext.go:511 SnippetKind
go_enum!(SnippetKind, i32 {
    TAB_STOP = 0; // SnippetKindTabStop
});

// Go: printer/emitcontext.go:517 SnippetElement
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnippetElement {
    pub kind: SnippetKind,
    pub order: i32,
}

/// Go `SynthesizedComment`.
#[derive(Clone, Debug)]
pub struct SynthesizedComment {
    pub kind: SyntaxKind,
    pub loc: TextRange,
    pub has_leading_new_line: bool,
    pub has_trailing_new_line: bool,
    pub text: String,
}

/// Go `emitNode`.
#[derive(Clone, Default)]
pub(crate) struct EmitNode {
    pub(crate) flags: EmitNodeFlags,
    pub(crate) emit_flags: EmitFlags,
    pub(crate) comment_range: TextRange,
    pub(crate) source_map_range: TextRange,
    pub(crate) helpers: Vec<EmitHelperRef>,
    pub(crate) external_helpers_module_name: Node,
    pub(crate) leading_comments: Vec<SynthesizedComment>,
    pub(crate) trailing_comments: Vec<SynthesizedComment>,
    pub(crate) type_node: Node,
    /// Go nil `*SnippetElement` is `None`.
    pub(crate) snippet_element: Option<SnippetElement>,
}

impl EmitNode {
    /// An emit node with the fields of this one that `copy_from` reads, so
    /// a copy needs no box and no comment list clone.
    fn copied_fields(&self) -> EmitNode {
        EmitNode {
            flags: self.flags,
            emit_flags: self.emit_flags,
            comment_range: self.comment_range,
            source_map_range: self.source_map_range,
            helpers: self.helpers.clone(),
            external_helpers_module_name: self.external_helpers_module_name,
            snippet_element: self.snippet_element,
            ..EmitNode::default()
        }
    }

    // Go: printer/emitcontext.go:545 copyFrom
    // NOTE: This method is not guaranteed to be thread-safe
    // PORT: `source` is a copy (`copied_fields`), so its helper list moves
    // here; Go clones it (`slices.Clone`).
    pub(crate) fn copy_from(&mut self, source: EmitNode) {
        self.flags = source.flags;
        self.emit_flags = source.emit_flags;
        self.comment_range = source.comment_range;
        self.source_map_range = source.source_map_range;
        self.helpers = source.helpers;
        self.external_helpers_module_name = source.external_helpers_module_name;
        if let Some(snippet_element) = source.snippet_element {
            self.snippet_element = Some(snippet_element);
        }
    }
}

/// Go `core.AppendIfUnique` for `*EmitHelper` (pointer identity).
fn append_helper_if_unique(helpers: &mut Vec<EmitHelperRef>, helper: EmitHelperRef) {
    if !helpers.iter().any(|h| std::ptr::eq(*h, helper)) {
        helpers.push(helper);
    }
}

impl EmitContext {
    // Go: printer/emitcontext.go:581 EmitFlags
    #[must_use]
    pub fn emit_flags(&self, node: Node) -> EmitFlags {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            return emit_node.emit_flags;
        }
        EmitFlags::NONE
    }

    // Go: printer/emitcontext.go:588 SetEmitFlags
    pub fn set_emit_flags(&self, node: Node, flags: EmitFlags) {
        self.emit_nodes.borrow_mut().get(node).emit_flags = flags;
    }

    // Go: printer/emitcontext.go:592 AddEmitFlags
    pub fn add_emit_flags(&self, node: Node, flags: EmitFlags) {
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        let emit_node = emit_nodes.get(node);
        emit_node.emit_flags = emit_node.emit_flags | flags;
    }

    // Go: printer/emitcontext.go:596 EmitContext.SnippetElement
    #[must_use]
    pub fn snippet_element(&self, node: Node) -> Option<SnippetElement> {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            return emit_node.snippet_element;
        }
        None
    }

    // Go: printer/emitcontext.go:603 SetSnippetElement
    pub fn set_snippet_element(&self, node: Node, snippet_element: SnippetElement) {
        self.emit_nodes.borrow_mut().get(node).snippet_element = Some(snippet_element);
    }

    // Go: printer/emitcontext.go:608 CommentRange
    // Gets the range to use for a node when emitting comments.
    #[must_use]
    pub fn comment_range(&self, node: Node) -> TextRange {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            if emit_node.flags & HAS_COMMENT_RANGE != 0 {
                return emit_node.comment_range;
            }
        }
        node.loc()
    }

    // Go: printer/emitcontext.go:616 SetCommentRange
    // Sets the range to use for a node when emitting comments.
    pub fn set_comment_range(&self, node: Node, loc: TextRange) {
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        let emit_node = emit_nodes.get(node);
        emit_node.comment_range = loc;
        emit_node.flags |= HAS_COMMENT_RANGE;
    }

    // Go: printer/emitcontext.go:623 AssignCommentRange
    // Sets the range to use for a node when emitting comments.
    pub fn assign_comment_range(&self, to: Node, from: Node) {
        self.set_comment_range(to, self.comment_range(from));
    }

    // Go: printer/emitcontext.go:628 SourceMapRange
    // Gets the range to use for a node when emitting source maps.
    #[must_use]
    pub fn source_map_range(&self, node: Node) -> TextRange {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            if emit_node.flags & HAS_SOURCE_MAP_RANGE != 0 {
                return emit_node.source_map_range;
            }
        }
        node.loc()
    }

    // Go: printer/emitcontext.go:636 SetSourceMapRange
    // Sets the range to use for a node when emitting source maps.
    pub fn set_source_map_range(&self, node: Node, loc: TextRange) {
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        let emit_node = emit_nodes.get(node);
        emit_node.source_map_range = loc;
        emit_node.flags |= HAS_SOURCE_MAP_RANGE;
    }

    // Go: printer/emitcontext.go:643 AssignSourceMapRange
    // Sets the range to use for a node when emitting source maps.
    pub fn assign_source_map_range(&self, to: Node, from: Node) {
        self.set_source_map_range(to, self.source_map_range(from));
    }

    // Go: printer/emitcontext.go:648 AssignCommentAndSourceMapRanges
    // Sets the range to use for a node when emitting comments and source maps.
    pub fn assign_comment_and_source_map_ranges(&self, to: Node, from: Node) {
        // PORT: Go gets `emitNode` for `to` first. The Rust borrow is taken
        // after the reads; `Get` creates the same entry either way.
        let comment_range = self.comment_range(from);
        let source_map_range = self.source_map_range(from);
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        let emit_node = emit_nodes.get(to);
        emit_node.comment_range = comment_range;
        emit_node.source_map_range = source_map_range;
        emit_node.flags |= HAS_COMMENT_RANGE | HAS_SOURCE_MAP_RANGE;
    }

    // Go: printer/emitcontext.go:676 AssignedName
    #[must_use]
    pub fn assigned_name(&self, node: Node) -> Node {
        self.assigned_name
            .borrow()
            .get(&node)
            .copied()
            .unwrap_or(Node::NIL)
    }

    // Go: printer/emitcontext.go:680 TextSource
    #[must_use]
    pub fn text_source(&self, node: Node) -> Node {
        self.text_source
            .borrow()
            .get(&node)
            .copied()
            .unwrap_or(Node::NIL)
    }

    // Go: printer/emitcontext.go:684 SetAssignedName
    pub fn set_assigned_name(&self, node: Node, name: Node) {
        self.assigned_name.borrow_mut().insert(node, name);
    }

    // Go: printer/emitcontext.go:691 ClassThis
    #[must_use]
    pub fn class_this(&self, node: Node) -> Node {
        self.class_this
            .borrow()
            .get(&node)
            .copied()
            .unwrap_or(Node::NIL)
    }

    // Go: printer/emitcontext.go:695 SetClassThis
    pub fn set_class_this(&self, node: Node, class_this: Node) {
        self.class_this.borrow_mut().insert(node, class_this);
    }

    // Go: printer/emitcontext.go:702 RequestEmitHelper
    pub fn request_emit_helper(&self, helper: EmitHelperRef) {
        if helper.scoped {
            panic!("Cannot request a scoped emit helper");
        }
        for h in helper.dependencies.iter() {
            self.request_emit_helper(h);
        }
        append_helper_if_unique(&mut self.emit_helpers.borrow_mut(), helper);
    }

    // Go: printer/emitcontext.go:712 ReadEmitHelpers
    pub fn read_emit_helpers(&self) -> Vec<EmitHelperRef> {
        self.emit_helpers.take()
    }

    // Go: printer/emitcontext.go:718 AddEmitHelper
    pub fn add_emit_helper(&self, node: Node, helper: &[EmitHelperRef]) {
        let mut emit_nodes = self.emit_nodes.borrow_mut();
        let emit_node = emit_nodes.get(node);
        for h in helper {
            append_helper_if_unique(&mut emit_node.helpers, h);
        }
    }

    // Go: printer/emitcontext.go:753 GetEmitHelpers
    #[must_use]
    pub fn get_emit_helpers(&self, node: Node) -> Vec<EmitHelperRef> {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            return emit_node.helpers.clone();
        }
        Vec::new()
    }

    // Go: printer/emitcontext.go:761 GetExternalHelpersModuleName
    #[must_use]
    pub fn get_external_helpers_module_name(&self, node: Node) -> Node {
        let parse_node = self.parse_node(node);
        if parse_node.is_some() {
            if let Some(emit_node) = self.emit_nodes.borrow().try_get(parse_node) {
                return emit_node.external_helpers_module_name;
            }
        }
        Node::NIL
    }

    // Go: printer/emitcontext.go:770 SetExternalHelpersModuleName
    pub fn set_external_helpers_module_name(&self, node: Node, name: Node) {
        let parse_node = self.parse_node(node);
        if parse_node.is_nil() {
            panic!(
                "Node must be a parse tree node or have an Original pointer to a parse tree node."
            );
        }

        self.emit_nodes
            .borrow_mut()
            .get(parse_node)
            .external_helpers_module_name = name;
    }

    // Go: printer/emitcontext.go:780 HasRecordedExternalHelpers
    #[must_use]
    pub fn has_recorded_external_helpers(&self, node: Node) -> bool {
        let parse_node = self.parse_node(node);
        if parse_node.is_some() {
            return match self.emit_nodes.borrow().try_get(parse_node) {
                None => false,
                Some(emit_node) => {
                    emit_node.external_helpers_module_name.is_some()
                        || emit_node.emit_flags.intersects(EmitFlags::EXTERNAL_HELPERS)
                }
            };
        }
        false
    }

    // Go: printer/emitcontext.go:788 IsCallToHelper
    #[must_use]
    pub fn is_call_to_helper(&self, first_segment: Node, helper_name: &str) -> bool {
        is_call_expression(first_segment)
            && is_identifier(first_segment.expression())
            && self
                .emit_flags(first_segment.expression())
                .intersects(EmitFlags::HELPER_NAME)
            && first_segment.expression().text() == helper_name
    }

    //
    // Visitor Hooks
    //

    // Go: printer/emitcontext.go:799 VisitVariableEnvironment
    pub fn visit_variable_environment(
        &self,
        nodes: NodeList,
        visitor: &mut dyn NodeVisitor<'_>,
    ) -> NodeList {
        self.start_variable_environment();
        let visited = visit_nodes(visitor, nodes);
        self.end_and_merge_variable_environment_list(visited)
    }

    // Go: printer/emitcontext.go:804 VisitParameters
    pub fn visit_parameters(&self, nodes: NodeList, visitor: &mut dyn NodeVisitor<'_>) -> NodeList {
        self.start_variable_environment();
        let old_flags = self.with_var_scope(|scope| {
            let old_flags = scope.flags;
            scope.flags |= ENVIRONMENT_FLAGS_IN_PARAMETERS;
            old_flags
        });
        let mut nodes = visit_nodes(visitor, nodes);

        // As of ES2015, any runtime execution of that occurs in for a parameter (such as evaluating an
        // initializer or a binding pattern), occurs in its own lexical scope. As a result, any expression
        // that we might transform that introduces a temporary variable would fail as the temporary variable
        // exists in a different lexical scope. To address this, we move any binding patterns and initializers
        // in a parameter list to the body if we detect a variable being hoisted while visiting a parameter list
        // when the emit target is greater than ES2015. (Which is now all targets.)
        let flags = self.with_var_scope(|scope| scope.flags);
        if flags & ENVIRONMENT_FLAGS_VARIABLES_HOISTED_IN_PARAMETERS != 0 {
            nodes = self.add_default_value_assignments_if_needed(nodes);
        }
        self.with_var_scope(|scope| scope.flags = old_flags);
        // !!! c.suspendVariableEnvironment()
        nodes
    }

    // Go: printer/emitcontext.go:825 addDefaultValueAssignmentsIfNeeded
    fn add_default_value_assignments_if_needed(&self, node_list: NodeList) -> NodeList {
        if node_list.is_nil() {
            return node_list;
        }
        let mut result: Option<Nodes> = None;
        let nodes = node_list.nodes();
        for (i, parameter) in nodes.iter().enumerate() {
            let updated = self.add_default_value_assignment_if_needed(parameter);
            if updated != parameter {
                result.get_or_insert_with(|| Nodes::of(self.factory(), &nodes[..i]));
            }
            if let Some(result) = &mut result {
                result.push(self.factory(), updated);
            }
        }
        if let Some(result) = result {
            return self
                .factory()
                .new_node_list_with_loc(&result, node_list.loc());
        }
        node_list
    }

    // Go: printer/emitcontext.go:848 addDefaultValueAssignmentIfNeeded
    fn add_default_value_assignment_if_needed(&self, parameter: Node) -> Node {
        // A rest parameter cannot have a binding pattern or an initializer,
        // so let's just ignore it.
        if parameter.dot_dot_dot_token().is_some() {
            return parameter;
        } else if is_binding_pattern(parameter.name()) {
            return self.add_default_value_assignment_for_binding_pattern(parameter);
        } else if parameter.initializer().is_some() {
            return self.add_default_value_assignment_for_initializer(
                parameter,
                parameter.name(),
                parameter.initializer(),
            );
        }
        parameter
    }

    // Go: printer/emitcontext.go:861 addDefaultValueAssignmentForBindingPattern
    fn add_default_value_assignment_for_binding_pattern(&self, parameter: Node) -> Node {
        let f = self.factory();
        let init_node = if parameter.initializer().is_some() {
            f.new_conditional_expression(
                f.new_strict_equality_expression(
                    f.new_generated_name_for_node(parameter),
                    f.new_void_zero_expression(),
                ),
                f.new_token(SyntaxKind::QuestionToken),
                parameter.initializer(),
                f.new_token(SyntaxKind::ColonToken),
                f.new_generated_name_for_node(parameter),
            )
        } else {
            f.new_generated_name_for_node(parameter)
        };
        self.add_initialization_statement(f.new_variable_statement(
            ModifierList::NIL,
            f.new_variable_declaration_list(
                f.new_node_list(&[f.new_variable_declaration(
                    parameter.name(),
                    Node::NIL,
                    parameter.type_(),
                    init_node,
                )]),
                NodeFlags::NONE,
            ),
        ));
        f.update_parameter_declaration(
            parameter,
            parameter.modifiers(),
            parameter.dot_dot_dot_token(),
            f.new_generated_name_for_node(parameter),
            parameter.question_token(),
            parameter.type_(),
            Node::NIL,
        )
    }

    // Go: printer/emitcontext.go:897 addDefaultValueAssignmentForInitializer
    fn add_default_value_assignment_for_initializer(
        &self,
        parameter: Node,
        name: Node,
        initializer: Node,
    ) -> Node {
        let f = self.factory();
        self.add_emit_flags(
            initializer,
            EmitFlags::NO_SOURCE_MAP | EmitFlags::NO_COMMENTS,
        );
        let name_clone = f.clone_node(name);
        self.add_emit_flags(name_clone, EmitFlags::NO_SOURCE_MAP);
        let init_assignment = f.new_assignment_expression(name_clone, initializer);
        set_node_loc(init_assignment, parameter.loc());
        self.add_emit_flags(init_assignment, EmitFlags::NO_COMMENTS);
        let init_block = f.new_block(
            f.new_node_list(&[f.new_expression_statement(init_assignment)]),
            false,
        );
        set_node_loc(init_block, parameter.loc());
        self.add_emit_flags(
            init_block,
            EmitFlags::SINGLE_LINE
                | EmitFlags::NO_TRAILING_SOURCE_MAP
                | EmitFlags::NO_TOKEN_SOURCE_MAPS
                | EmitFlags::NO_COMMENTS,
        );
        self.add_initialization_statement(f.new_if_statement(
            f.new_type_check(f.clone_node(name), "undefined"),
            init_block,
            Node::NIL,
        ));
        f.update_parameter_declaration(
            parameter,
            parameter.modifiers(),
            parameter.dot_dot_dot_token(),
            parameter.name(),
            parameter.question_token(),
            parameter.type_(),
            Node::NIL,
        )
    }

    // Go: printer/emitcontext.go:926 AddInitializationStatement
    pub fn add_initialization_statement(&self, node: Node) {
        self.add_emit_flags(node, EmitFlags::CUSTOM_PROLOGUE);
        self.with_var_scope(|scope| scope.initialization_statements.push(self.factory(), node));
    }

    // Go: printer/emitcontext.go:935 ConvertToFunctionBlock
    pub fn convert_to_function_block(&self, node: Node, multi_line: bool) -> Node {
        if is_block(node) {
            return node;
        }
        let f = self.factory();
        let return_statement = f.new_return_statement(node);
        set_node_loc(return_statement, node.loc());
        let statements = f.new_node_list_with_loc(&[return_statement], node.loc());
        let block = f.new_block(statements, multi_line);
        set_node_loc(block, node.loc());
        block
    }

    // Go: printer/emitcontext.go:948 VisitFunctionBody
    pub fn visit_function_body(&self, node: Node, visitor: &mut dyn NodeVisitor<'_>) -> Node {
        // !!! c.resumeVariableEnvironment()
        let updated = visit_node(visitor, node);
        let declarations = self.end_variable_environment();
        if declarations.is_empty() {
            return updated;
        }

        let f = self.factory();
        if updated.is_nil() {
            return f.new_block(f.new_node_list(&declarations), true /*multiLine*/);
        }

        if !is_block(updated) {
            self.add_emit_flags(updated, EmitFlags::NO_COMMENTS);
            let block = self.convert_to_function_block(updated, false /*multiLine*/);
            return f.update_block(
                block,
                self.merge_environment_list(block.statement_list(), &declarations),
                block.multi_line(),
            );
        }

        f.update_block(
            updated,
            self.merge_environment_list(updated.statement_list(), &declarations),
            updated.multi_line(),
        )
    }

    // Go: printer/emitcontext.go:977 VisitIterationBody
    pub fn visit_iteration_body(&self, body: Node, visitor: &mut dyn NodeVisitor<'_>) -> Node {
        if body.is_nil() {
            return Node::NIL;
        }

        self.start_lexical_environment();
        let updated = self.visit_embedded_statement(body, visitor);
        if updated.is_nil() {
            panic!("Expected visitor to return a statement.");
        }

        let mut statements = self.end_lexical_environment();
        if !statements.is_empty() {
            let f = self.factory();
            if is_block(updated) {
                statements.extend(f, &updated.statements());
                let statements_list =
                    f.new_node_list_with_loc(&statements, updated.statement_list().loc());
                return f.update_block(updated, statements_list, updated.multi_line());
            }
            statements.push(f, updated);
            return f.new_block(f.new_node_list(&statements), true /*multiLine*/);
        }

        updated
    }

    // Go: printer/emitcontext.go:1003 VisitEmbeddedStatement
    pub fn visit_embedded_statement(&self, node: Node, visitor: &mut dyn NodeVisitor<'_>) -> Node {
        if node.is_nil() {
            return Node::NIL;
        }
        let embedded_statement = visit_embedded_statement(visitor, node);
        if embedded_statement.is_nil() || is_not_emitted_statement(embedded_statement) {
            let empty_statement = visitor.factory().new_empty_statement();
            set_node_loc(empty_statement, node.loc());
            self.set_original(empty_statement, node);
            self.assign_comment_range(empty_statement, node);
            return empty_statement;
        }
        embedded_statement
    }

    // Go: printer/emitcontext.go:1018 SetSyntheticLeadingComments
    pub fn set_synthetic_leading_comments(
        &self,
        node: Node,
        comments: Vec<SynthesizedComment>,
    ) -> Node {
        self.emit_nodes.borrow_mut().get(node).leading_comments = comments;
        node
    }

    // Go: printer/emitcontext.go:1023 AddSyntheticLeadingComment
    pub fn add_synthetic_leading_comment(
        &self,
        node: Node,
        kind: SyntaxKind,
        text: &str,
        has_trailing_new_line: bool,
    ) -> Node {
        self.emit_nodes
            .borrow_mut()
            .get(node)
            .leading_comments
            .push(SynthesizedComment {
                kind,
                loc: TextRange::new(-1, -1),
                has_leading_new_line: false,
                has_trailing_new_line,
                text: text.to_string(),
            });
        node
    }

    // Go: printer/emitcontext.go:1028 GetSyntheticLeadingComments
    #[must_use]
    pub fn get_synthetic_leading_comments(&self, node: Node) -> Vec<SynthesizedComment> {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            return emit_node.leading_comments.clone();
        }
        Vec::new()
    }

    // Go: printer/emitcontext.go:1035 SetSyntheticTrailingComments
    pub fn set_synthetic_trailing_comments(
        &self,
        node: Node,
        comments: Vec<SynthesizedComment>,
    ) -> Node {
        self.emit_nodes.borrow_mut().get(node).trailing_comments = comments;
        node
    }

    // Go: printer/emitcontext.go:1040 AddSyntheticTrailingComment
    pub fn add_synthetic_trailing_comment(
        &self,
        node: Node,
        kind: SyntaxKind,
        text: &str,
        has_trailing_new_line: bool,
    ) -> Node {
        self.emit_nodes
            .borrow_mut()
            .get(node)
            .trailing_comments
            .push(SynthesizedComment {
                kind,
                loc: TextRange::new(-1, -1),
                has_leading_new_line: false,
                has_trailing_new_line,
                text: text.to_string(),
            });
        node
    }

    // Go: printer/emitcontext.go:1045 GetSyntheticTrailingComments
    #[must_use]
    pub fn get_synthetic_trailing_comments(&self, node: Node) -> Vec<SynthesizedComment> {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            return emit_node.trailing_comments.clone();
        }
        Vec::new()
    }

    // Go: printer/emitcontext.go:1054 SetTypeNode
    // SetTypeNode stores the original type node on a name node when the type is erased,
    // so the emitter can use the type's position for comment preservation.
    pub fn set_type_node(&self, node: Node, type_node: Node) {
        self.emit_nodes.borrow_mut().get(node).type_node = type_node;
    }

    // Go: printer/emitcontext.go:1059 GetTypeNode
    // GetTypeNode gets the type node stored on a name node by the type eraser.
    #[must_use]
    pub fn get_type_node(&self, node: Node) -> Node {
        if let Some(emit_node) = self.emit_nodes.borrow().try_get(node) {
            return emit_node.type_node;
        }
        Node::NIL
    }

    // Go: printer/emitcontext.go:1066 NewNotEmittedStatement
    pub fn new_not_emitted_statement(&self, node: Node) -> Node {
        let statement = self.factory().new_not_emitted_statement();
        set_node_loc(statement, node.loc());
        self.set_original(statement, node);
        self.assign_comment_range(statement, node);
        statement
    }
}

// ──────────────────────────────────────────────────────────────────────
// Node-keyed side tables
// ──────────────────────────────────────────────────────────────────────

/// Go `EmitContext.original`: the original node of each node that has one.
#[derive(Clone, Default)]
pub(crate) struct Originals(FxHashMap<Node, Node>);

impl Originals {
    #[inline]
    fn get(&self, node: Node) -> Node {
        self.0.get(&node).copied().unwrap_or(Node::NIL)
    }

    /// Sets the original of `node`. True when it had none.
    fn set(&mut self, node: Node, original: Node, allow_overwrite: bool) -> bool {
        match self.0.entry(node) {
            Entry::Vacant(entry) => {
                entry.insert(original);
                return true;
            }
            Entry::Occupied(mut entry) if allow_overwrite => {
                entry.insert(original);
            }
            Entry::Occupied(entry) if *entry.get() != original => {
                panic!("Original node already set.")
            }
            Entry::Occupied(_) => {}
        }
        false
    }

    fn remove(&mut self, node: Node) {
        self.0.remove(&node);
    }
}

/// Go `EmitContext.emitNodes`: the emit node of each node that has one.
#[derive(Clone, Default)]
pub(crate) struct EmitNodes {
    nodes: FxHashMap<Node, Box<EmitNode>>,
    /// PORT: not in Go. The keys that are parsed nodes, in the order of their
    /// first record, for `EmitContext::export_parse_emit_nodes`.
    parsed_keys: Vec<Node>,
}

impl EmitNodes {
    #[inline]
    fn try_get(&self, node: Node) -> Option<&EmitNode> {
        self.nodes.get(&node).map(|emit_node| &**emit_node)
    }

    #[inline]
    fn get(&mut self, node: Node) -> &mut EmitNode {
        self.nodes.entry(node).or_insert_with(|| {
            if !is_synthetic_node(node) {
                self.parsed_keys.push(node);
            }
            Box::default()
        })
    }
}

fn forget_keys<V>(map: &mut FxHashMap<Node, V>, nodes: &[Node]) {
    if !map.is_empty() {
        for node in nodes {
            map.remove(node);
        }
    }
}

impl EmitContext {
    /// Drops the records of `nodes`, the nodes of a to-string call that ends
    /// (`exit_print_scope`).
    // PORT: not in Go, where these maps keep the nodes alive (the checker's
    // to-string builder never clears them) but no code reads them again.
    pub fn forget_nodes(&self, nodes: &[Node]) {
        forget_keys(&mut self.emit_nodes.borrow_mut().nodes, nodes);
        forget_keys(&mut self.original.borrow_mut().0, nodes);
        for map in [&self.text_source, &self.assigned_name, &self.class_this] {
            forget_keys(&mut map.borrow_mut(), nodes);
        }
        forget_keys(&mut self.auto_generate.borrow_mut(), nodes);
        self.clear_display_type_arguments();
    }
}
