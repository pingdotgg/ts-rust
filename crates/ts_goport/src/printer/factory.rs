//! Port of Go `printer/factory.go`: the printer `NodeFactory`, which wraps
//! `ast.NodeFactory` with `EmitContext` hooks and adds emit-time helpers.

use crate::gostd::debug::unexpected_kind;
use crate::prelude::*;

use super::emit_context::{
    AutoGenerateInfo, AutoGenerateOptions, EmitContext, next_auto_generate_id,
};
use super::helpers::*;
use super::types::{EmitFlags, GeneratedIdentifierFlags};
use super::utilities::format_generated_name;
use std::rc::Weak;

// Go: printer/factory.go:284 CreateEntityNameFromExpression
/// The entity name with the text of `node`, an identifier or a chain of
/// property accesses with identifier names.
#[must_use]
pub fn create_entity_name_from_expression(f: &crate::ast::NodeFactory, node: Node) -> Node {
    if is_identifier(node) {
        return f.deep_clone_node(node);
    }
    go_assert!(is_property_access_expression(node) && is_identifier(node.name()));
    f.new_qualified_name(
        create_entity_name_from_expression(f, node.expression()),
        f.deep_clone_node(node.name()),
    )
}

// Go: printer/factory.go:14 NodeFactory
/// Go `printer.NodeFactory`. It derefs to `ast::NodeFactory`, as Go embeds it.
// PORT: Go `EmitContext.Factory` points back to this factory, and this factory
// points to its `EmitContext`. The factory keeps a `Weak`, so the pair is no
// `Rc` cycle and a context is freed with its last `Rc` (each declaration
// diagnostic and emit makes one, so a cycle leaked one per file and program
// version). The context owns its factory, so it is alive while the factory is
// used.
pub struct NodeFactory {
    pub ast: crate::ast::NodeFactory,
    context: Weak<EmitContext>,
}

impl std::ops::Deref for NodeFactory {
    type Target = crate::ast::NodeFactory;

    fn deref(&self) -> &crate::ast::NodeFactory {
        &self.ast
    }
}

impl NodeFactory {
    // Go: printer/factory.go:19 NewNodeFactory
    /// The factory of `context`. `memory` is for the nodes
    /// (`new_emit_context_with_memory`).
    // PORT: an associated fn, so the name does not clash with Go
    // `ast.NewNodeFactory`.
    pub(super) fn new(context: &Weak<EmitContext>, memory: Option<NodeMemory>) -> Self {
        Self {
            ast: crate::ast::NodeFactory::for_context(context.clone(), memory),
            context: context.clone(),
        }
    }

    /// Go `f.emitContext`.
    #[must_use]
    pub fn emit_context(&self) -> Rc<EmitContext> {
        self.context
            .upgrade()
            .expect("a printer factory outlived its EmitContext")
    }

    // Go: ast/ast.go:98 AsNodeFactory (promoted from the embedded ast.NodeFactory)
    #[must_use]
    pub fn as_node_factory(&self) -> &crate::ast::NodeFactory {
        &self.ast
    }

    // Go: printer/factory.go:30 newGeneratedIdentifier
    // Go: printer/factory.go:108 newGeneratedPrivateIdentifier
    /// A name whose text the printer makes. `private_name`: a private
    /// identifier.
    fn new_generated_name(
        &self,
        private_name: bool,
        kind: GeneratedIdentifierFlags,
        text: &str,
        node: Node,
        options: AutoGenerateOptions,
    ) -> Node {
        let ec = self.emit_context();
        let id = next_auto_generate_id();
        let text = if text.is_empty() {
            let base = if node.is_nil() {
                format!("(auto@{})", id.0)
            } else if is_member_name(node) {
                node.text().to_string()
            } else {
                let node = ec.get_node_for_generated_name_worker(node, id);
                format!("(generated@{})", get_node_id(node))
            };
            format_generated_name(private_name, &options.prefix, &base, &options.suffix)
        } else if private_name && !text.starts_with('#') {
            panic!("First character of private identifier must be #: {text}");
        } else {
            text.to_string()
        };
        let name = if private_name {
            self.new_private_identifier(text)
        } else {
            self.new_identifier(text)
        };
        let auto_generate = AutoGenerateInfo {
            id,
            flags: kind | options.flags.without(GeneratedIdentifierFlags::KIND_MASK),
            prefix: options.prefix,
            suffix: options.suffix,
            node,
        };
        // PORT: Go allocates the nil map here; the Rust map always exists.
        ec.auto_generate.borrow_mut().insert(name, auto_generate);
        name
    }

    /// `new_generated_name` with the text of `node`.
    fn new_generated_node_name(
        &self,
        private_name: bool,
        node: Node,
        mut options: AutoGenerateOptions,
    ) -> Node {
        if !options.prefix.is_empty() || !options.suffix.is_empty() {
            options.flags |= GeneratedIdentifierFlags::OPTIMISTIC;
        }
        self.new_generated_name(
            private_name,
            GeneratedIdentifierFlags::NODE,
            "",
            node,
            options,
        )
    }

    // Go: printer/factory.go:63 NewTempVariable
    /// Allocates a new temp variable name, but does not record it in the environment. It is recommended to pass this to either
    /// `AddVariableDeclaration` or `AddLexicalDeclaration` to ensure it is properly tracked, if you are not otherwise handling
    /// it yourself.
    pub fn new_temp_variable(&self) -> Node {
        self.new_temp_variable_ex(AutoGenerateOptions::default())
    }

    // Go: printer/factory.go:70 NewTempVariableEx
    /// Allocates a new temp variable name, but does not record it in the environment. It is recommended to pass this to either
    /// `AddVariableDeclaration` or `AddLexicalDeclaration` to ensure it is properly tracked, if you are not otherwise handling
    /// it yourself.
    pub fn new_temp_variable_ex(&self, options: AutoGenerateOptions) -> Node {
        self.new_generated_name(
            false,
            GeneratedIdentifierFlags::AUTO,
            "",
            Node::NIL, /*node*/
            options,
        )
    }

    // Go: printer/factory.go:75 NewLoopVariable
    /// Allocates a new loop variable name.
    pub fn new_loop_variable(&self) -> Node {
        self.new_loop_variable_ex(AutoGenerateOptions::default())
    }

    // Go: printer/factory.go:80 NewLoopVariableEx
    /// Allocates a new loop variable name.
    pub fn new_loop_variable_ex(&self, options: AutoGenerateOptions) -> Node {
        self.new_generated_name(
            false,
            GeneratedIdentifierFlags::LOOP,
            "",
            Node::NIL, /*node*/
            options,
        )
    }

    // Go: printer/factory.go:85 NewUniqueName
    /// Allocates a new unique name based on the provided text.
    pub fn new_unique_name(&self, text: &str) -> Node {
        self.new_unique_name_ex(text, AutoGenerateOptions::default())
    }

    // Go: printer/factory.go:90 NewUniqueNameEx
    /// Allocates a new unique name based on the provided text.
    pub fn new_unique_name_ex(&self, text: &str, options: AutoGenerateOptions) -> Node {
        self.new_generated_name(
            false,
            GeneratedIdentifierFlags::UNIQUE,
            text,
            Node::NIL, /*node*/
            options,
        )
    }

    // Go: printer/factory.go:95 NewGeneratedNameForNode
    /// Allocates a new unique name based on the provided node.
    pub fn new_generated_name_for_node(&self, node: Node) -> Node {
        self.new_generated_name_for_node_ex(node, AutoGenerateOptions::default())
    }

    // Go: printer/factory.go:100 NewGeneratedNameForNodeEx
    /// Allocates a new unique name based on the provided node.
    pub fn new_generated_name_for_node_ex(&self, node: Node, options: AutoGenerateOptions) -> Node {
        self.new_generated_node_name(false, node, options)
    }

    // Go: printer/factory.go:141 NewUniquePrivateName
    /// Allocates a new unique private name based on the provided text.
    pub fn new_unique_private_name(&self, text: &str) -> Node {
        self.new_unique_private_name_ex(text, AutoGenerateOptions::default())
    }

    // Go: printer/factory.go:146 NewUniquePrivateNameEx
    /// Allocates a new unique private name based on the provided text.
    pub fn new_unique_private_name_ex(&self, text: &str, options: AutoGenerateOptions) -> Node {
        self.new_generated_name(
            true,
            GeneratedIdentifierFlags::UNIQUE,
            text,
            Node::NIL, /*node*/
            options,
        )
    }

    // Go: printer/factory.go:151 NewGeneratedPrivateNameForNode
    /// Allocates a new unique private name based on the provided node.
    pub fn new_generated_private_name_for_node(&self, node: Node) -> Node {
        self.new_generated_private_name_for_node_ex(node, AutoGenerateOptions::default())
    }

    // Go: printer/factory.go:156 NewGeneratedPrivateNameForNodeEx
    /// Allocates a new unique private name based on the provided node.
    pub fn new_generated_private_name_for_node_ex(
        &self,
        node: Node,
        options: AutoGenerateOptions,
    ) -> Node {
        self.new_generated_node_name(true, node, options)
    }

    // Go: printer/factory.go:166 NewStringLiteralFromNode
    /// Allocates a new StringLiteral whose source text is derived from the provided node. This is often used to create a
    /// string representation of an Identifier or NumericLiteral.
    pub fn new_string_literal_from_node(&self, text_source_node: Node) -> Node {
        let mut text = "";
        match text_source_node.kind() {
            SyntaxKind::Identifier
            | SyntaxKind::PrivateIdentifier
            | SyntaxKind::JsxNamespacedName
            | SyntaxKind::StringLiteral
            | SyntaxKind::NumericLiteral
            | SyntaxKind::BigIntLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
            | SyntaxKind::TemplateHead
            | SyntaxKind::TemplateMiddle
            | SyntaxKind::TemplateTail
            | SyntaxKind::RegularExpressionLiteral => {
                text = text_source_node.text();
            }
            _ => {}
        }
        let node = self.new_string_literal(text, TokenFlags::NONE);
        // PORT: Go allocates the nil map here; the Rust map always exists.
        self.emit_context()
            .text_source
            .borrow_mut()
            .insert(node, text_source_node);
        node
    }

    //
    // Common Tokens
    //

    // Go: printer/factory.go:194 NewThisExpression
    pub fn new_this_expression(&self) -> Node {
        self.new_keyword_expression(SyntaxKind::ThisKeyword)
    }

    // Go: printer/factory.go:198 NewTrueExpression
    // Go: printer/factory.go:202 NewFalseExpression
    /// `true` or `false`.
    pub fn new_boolean_expression(&self, value: bool) -> Node {
        self.new_keyword_expression(if value {
            SyntaxKind::TrueKeyword
        } else {
            SyntaxKind::FalseKeyword
        })
    }

    //
    // Common Operators
    //

    /// A binary expression without modifiers and type.
    pub fn new_operation(&self, left: Node, operator: SyntaxKind, right: Node) -> Node {
        self.new_binary_expression(
            ModifierList::NIL, /*modifiers*/
            left,
            Node::NIL, /*typeNode*/
            self.new_token(operator),
            right,
        )
    }

    // Go: printer/factory.go:210 NewCommaExpression
    pub fn new_comma_expression(&self, left: Node, right: Node) -> Node {
        self.new_operation(left, SyntaxKind::CommaToken, right)
    }

    // Go: printer/factory.go:214 NewAssignmentExpression
    pub fn new_assignment_expression(&self, left: Node, right: Node) -> Node {
        self.new_operation(left, SyntaxKind::EqualsToken, right)
    }

    // Go: printer/factory.go:218 NewLogicalORExpression
    pub fn new_logical_or_expression(&self, left: Node, right: Node) -> Node {
        self.new_operation(left, SyntaxKind::BarBarToken, right)
    }

    // Go: printer/factory.go:222 NewLogicalANDExpression
    pub fn new_logical_and_expression(&self, left: Node, right: Node) -> Node {
        self.new_operation(left, SyntaxKind::AmpersandAmpersandToken, right)
    }

    // func (f *NodeFactory) NewLogicalANDExpression(left *ast.Expression, right *ast.Expression) *ast.Expression
    // func (f *NodeFactory) NewBitwiseORExpression(left *ast.Expression, right *ast.Expression) *ast.Expression
    // func (f *NodeFactory) NewBitwiseXORExpression(left *ast.Expression, right *ast.Expression) *ast.Expression
    // func (f *NodeFactory) NewBitwiseANDExpression(left *ast.Expression, right *ast.Expression) *ast.Expression

    // Go: printer/factory.go:230 NewStrictEqualityExpression
    pub fn new_strict_equality_expression(&self, left: Node, right: Node) -> Node {
        self.new_operation(left, SyntaxKind::EqualsEqualsEqualsToken, right)
    }

    // Go: printer/factory.go:234 NewStrictInequalityExpression
    pub fn new_strict_inequality_expression(&self, left: Node, right: Node) -> Node {
        self.new_operation(left, SyntaxKind::ExclamationEqualsEqualsToken, right)
    }

    //
    // Compound Nodes
    //

    // Go: printer/factory.go:242 NewVoidZeroExpression
    pub fn new_void_zero_expression(&self) -> Node {
        self.new_void_expression(self.new_numeric_literal("0", TokenFlags::NONE))
    }
}

// Go: printer/factory.go:246 flattenCommaElement
fn flatten_comma_element(f: &NodeFactory, node: Node, expressions: &mut Nodes) {
    if is_binary_expression(node)
        && node_is_synthesized(node)
        && node.operator_token().kind() == SyntaxKind::CommaToken
    {
        flatten_comma_element(f, node.left(), expressions);
        flatten_comma_element(f, node.right(), expressions);
    } else {
        expressions.push(f, node);
    }
}

impl NodeFactory {
    // Go: printer/factory.go:256 flattenCommaElements
    // Go: printer/factory.go:265 InlineExpressions
    /// Converts a slice of expressions into a single comma-delimited expression. Returns nil if expressions is nil or empty.
    pub fn inline_expressions(&self, expressions: &[Node]) -> Node {
        if let [expression] = expressions {
            return *expression;
        }
        let mut flat = Nodes::new();
        for &expression in expressions {
            flatten_comma_element(self, expression, &mut flat);
        }
        let mut inlined = Node::NIL;
        for next in flat {
            inlined = if inlined.is_nil() {
                next
            } else {
                self.new_comma_expression(inlined, next)
            };
        }
        inlined
    }

    //
    // Utilities
    //

    // Go: printer/factory.go:284 CreateExpressionFromEntityName
    pub fn create_expression_from_entity_name(&self, node: Node) -> Node {
        if is_qualified_name(node) {
            let left = self.create_expression_from_entity_name(node.left());
            let right = self.as_node_factory().clone_node(node.right());
            set_node_loc(right, node.right().loc());
            // TODO(rbuckton): Does this need to be parented?
            set_node_parent(right, node.right().parent());
            let prop_access =
                self.new_property_access_expression(left, Node::NIL, right, NodeFlags::NONE);
            set_node_loc(prop_access, node.loc());
            return prop_access;
        }
        let res = self.as_node_factory().clone_node(node);
        set_node_loc(res, node.loc());
        // TODO(rbuckton): Does this need to be parented?
        set_node_parent(res, node.parent());
        res
    }

    // Go: printer/factory.go:302 RestoreEnclosingLabel
    pub fn restore_enclosing_label(&self, node: Node, outermost_labeled_statement: Node) -> Node {
        if outermost_labeled_statement.is_nil() {
            return node;
        }
        let mut inner_label = node;
        if is_labeled_statement(outermost_labeled_statement.statement()) {
            inner_label =
                self.restore_enclosing_label(node, outermost_labeled_statement.statement());
        }
        self.update_labeled_statement(
            outermost_labeled_statement,
            outermost_labeled_statement.label(),
            inner_label,
        )
    }

    // Go: printer/factory.go:318 CreateForOfBindingStatement
    /// CreateForOfBindingStatement creates a statement to bind the iteration value.
    pub fn create_for_of_binding_statement(&self, node: Node, bound_value: Node) -> Node {
        if is_variable_declaration_list(node) {
            let Some(first_declaration) = node.declarations().nodes().first() else {
                // `for (const of b)`: Go reads the first of no declarations.
                crate::core::go_panic_fmt(format_args!(
                    "runtime error: index out of range [0] with length 0"
                ))
            };
            let updated_declaration = self.update_variable_declaration(
                first_declaration,
                first_declaration.name(),
                Node::NIL, /*exclamationToken*/
                Node::NIL, /*type*/
                bound_value,
            );
            let statement = self.new_variable_statement(
                ModifierList::NIL,
                self.update_variable_declaration_list(
                    node,
                    self.new_node_list(&[updated_declaration]),
                    node.flags(),
                ),
            );
            set_node_loc(statement, node.loc());
            return statement;
        }
        let updated_expression = self.new_assignment_expression(node, bound_value);
        set_node_loc(updated_expression, node.loc());
        let statement = self.new_expression_statement(updated_expression);
        set_node_loc(statement, node.loc());
        statement
    }

    // Go: printer/factory.go:346 NewTypeCheck
    pub fn new_type_check(&self, value: Node, tag: &str) -> Node {
        if tag == "null" {
            self.new_strict_equality_expression(
                value,
                self.new_keyword_expression(SyntaxKind::NullKeyword),
            )
        } else if tag == "undefined" {
            self.new_strict_equality_expression(value, self.new_void_zero_expression())
        } else {
            self.new_strict_equality_expression(
                self.new_type_of_expression(value),
                self.new_string_literal(tag, TokenFlags::NONE),
            )
        }
    }

    // Go: printer/factory.go:356 NewMethodCall
    pub fn new_method_call(
        &self,
        object: Node,
        method_name: Node,
        arguments_list: &[Node],
    ) -> Node {
        let callee =
            self.new_property_access_expression(object, Node::NIL, method_name, NodeFlags::NONE);
        // Preserve the optionality of `object`.
        let flags = if is_call_expression(object) {
            object.flags() & NodeFlags::OPTIONAL_CHAIN
        } else {
            NodeFlags::NONE
        };
        self.new_call_expression(
            callee,
            Node::NIL,
            NodeList::NIL,
            self.new_node_list(arguments_list),
            flags,
        )
    }

    // Go: printer/factory.go:376 NewGlobalMethodCall
    pub fn new_global_method_call(
        &self,
        global_object_name: &str,
        method_name: &str,
        arguments_list: &[Node],
    ) -> Node {
        self.new_method_call(
            self.new_identifier(global_object_name),
            self.new_identifier(method_name),
            arguments_list,
        )
    }

    // Go: printer/factory.go:380 NewFunctionCallCall
    pub fn new_function_call_call(
        &self,
        target: Node,
        this_arg: Node,
        arguments_list: &[Node],
    ) -> Node {
        if this_arg.is_nil() {
            panic!("Attempted to construct function call call without this argument expression");
        }
        let mut args = Nodes::of(self, &[this_arg]);
        args.extend(self, arguments_list);
        self.new_method_call(target, self.new_identifier("call"), &args)
    }

    // Go: printer/factory.go:388 NewArraySliceCall
    pub fn new_array_slice_call(&self, array: Node, start: i32) -> Node {
        let mut args = Nodes::new();
        if start != 0 {
            args.push(
                self,
                self.new_numeric_literal(start.to_string(), TokenFlags::NONE),
            );
        }
        self.new_method_call(array, self.new_identifier("slice"), &args)
    }

    // Go: printer/factory.go:408 isIgnorableParen
    /// Determines whether a node is a parenthesized expression that can be ignored when recreating outer expressions.
    ///
    /// A parenthesized expression can be ignored when all of the following are true:
    ///
    /// - It's `pos` and `end` are not -1
    /// - It does not have a custom source map range
    /// - It does not have a custom comment range
    /// - It does not have synthetic leading or trailing comments
    ///
    /// If an outermost parenthesized expression is ignored, but the containing expression requires a parentheses around
    /// the expression to maintain precedence, a new parenthesized expression should be created automatically when
    /// the containing expression is created/updated.
    fn is_ignorable_paren(&self, node: Node) -> bool {
        is_parenthesized_expression(node)
            && node_is_synthesized(node)
            && range_is_synthesized(self.emit_context().source_map_range(node))
            && range_is_synthesized(self.emit_context().comment_range(node)) // &&
        // len(emitContext.SyntheticLeadingComments(node)) == 0 &&
        // len(emitContext.SyntheticTrailingComments(node)) == 0
    }

    // Go: printer/factory.go:417 updateOuterExpression
    fn update_outer_expression(
        &self,
        outer_expression: Node, /*OuterExpression*/
        expression: Node,
    ) -> Node {
        match outer_expression.kind() {
            SyntaxKind::ParenthesizedExpression => {
                self.update_parenthesized_expression(outer_expression, expression)
            }
            SyntaxKind::TypeAssertionExpression => {
                self.update_type_assertion(outer_expression, outer_expression.type_(), expression)
            }
            SyntaxKind::AsExpression => {
                self.update_as_expression(outer_expression, expression, outer_expression.type_())
            }
            SyntaxKind::SatisfiesExpression => self.update_satisfies_expression(
                outer_expression,
                expression,
                outer_expression.type_(),
            ),
            SyntaxKind::NonNullExpression => self.update_non_null_expression(
                outer_expression,
                expression,
                outer_expression.flags(),
            ),
            SyntaxKind::ExpressionWithTypeArguments => self.update_expression_with_type_arguments(
                outer_expression,
                expression,
                outer_expression.type_argument_list(),
            ),
            SyntaxKind::PartiallyEmittedExpression => {
                self.update_partially_emitted_expression(outer_expression, expression)
            }
            kind => unexpected_kind("Unexpected outer expression kind", kind),
        }
    }

    // Go: printer/factory.go:438 RestoreOuterExpressions
    pub fn restore_outer_expressions(
        &self,
        outer_expression: Node,
        inner_expression: Node,
        kinds: OuterExpressionKinds,
    ) -> Node {
        if outer_expression.is_some()
            && is_outer_expression(outer_expression, kinds)
            && !self.is_ignorable_paren(outer_expression)
        {
            return self.update_outer_expression(
                outer_expression,
                self.restore_outer_expressions(
                    outer_expression.expression(),
                    inner_expression,
                    OuterExpressionKinds::OEK_ALL,
                ),
            );
        }
        inner_expression
    }

    // Go: printer/factory.go:449 EnsureUseStrict
    /// Ensures `"use strict"` is the first statement of a slice of statements.
    pub fn ensure_use_strict(&self, statements: &[Node]) -> Nodes {
        let mut result = Nodes::new();
        if !statements.first().is_some_and(|&statement| {
            is_prologue_directive(statement) && statement.expression().text() == "use strict"
        }) {
            let use_strict = self.new_string_literal("use strict", TokenFlags::NONE);
            result.push(self, self.new_expression_statement(use_strict));
        }
        result.extend(self, statements);
        result
    }

    // Go: printer/factory.go:463 SplitStandardPrologue
    /// Splits a slice of statements into two parts: standard prologue statements and the rest of the statements
    // PORT: Go returns a nil `rest` slice when every statement is a prologue;
    // here it is an empty slice.
    #[must_use]
    pub fn split_standard_prologue<'a>(&self, source: &'a [Node]) -> (&'a [Node], &'a [Node]) {
        for (i, &statement) in source.iter().enumerate() {
            if !is_prologue_directive(statement) {
                return (&source[..i], &source[i..]);
            }
        }
        (source, &[])
    }

    // Go: printer/factory.go:473 SplitCustomPrologue
    /// Splits a slice of statements into two parts: custom prologue statements (e.g., with `EFCustomPrologue` set) and the rest of the statements
    // PORT: Go returns a nil `prologue` slice when no statement stops the
    // scan; here it is an empty slice.
    #[must_use]
    pub fn split_custom_prologue<'a>(&self, source: &'a [Node]) -> (&'a [Node], &'a [Node]) {
        for (i, &statement) in source.iter().enumerate() {
            if is_prologue_directive(statement)
                || !self
                    .emit_context()
                    .emit_flags(statement)
                    .intersects(EmitFlags::CUSTOM_PROLOGUE)
            {
                return (&source[..i], &source[i..]);
            }
        }
        (&[], source)
    }
}

//
// Declaration Names
//

// Go: printer/factory.go:486 NameOptions
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NameOptions {
    /// indicates whether comments may be emitted for the name.
    pub allow_comments: bool,
    /// indicates whether source maps may be emitted for the name.
    pub allow_source_maps: bool,
}

// Go: printer/factory.go:491 AssignedNameOptions
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AssignedNameOptions {
    /// indicates whether comments may be emitted for the name.
    pub allow_comments: bool,
    /// indicates whether source maps may be emitted for the name.
    pub allow_source_maps: bool,
    /// indicates whether the assigned name of a declaration shouldn't be considered.
    pub ignore_assigned_name: bool,
}

impl NodeFactory {
    // Go: printer/factory.go:497 getName
    fn get_name(&self, node: Node, mut emit_flags: EmitFlags, opts: AssignedNameOptions) -> Node {
        let mut node_name = Node::NIL;
        if node.is_some() {
            if opts.ignore_assigned_name {
                node_name = get_non_assigned_name_of_declaration(node);
            } else {
                node_name = get_name_of_declaration(node);
            }
        }

        if node_name.is_some() {
            let name = self.as_node_factory().clone_node(node_name);
            if !opts.allow_comments {
                emit_flags |= EmitFlags::NO_COMMENTS;
            }
            if !opts.allow_source_maps {
                emit_flags |= EmitFlags::NO_SOURCE_MAP;
            }
            self.emit_context().add_emit_flags(name, emit_flags);
            return name;
        }

        self.new_generated_name_for_node(node)
    }

    // Go: printer/factory.go:525 GetLocalName
    /// Gets the local name of a declaration. This is primarily used for declarations that can be referred to by name in the
    /// declaration's immediate scope (classes, enums, namespaces). A local name will *never* be prefixed with a module or
    /// namespace export modifier like "exports." when emitted as an expression.
    pub fn get_local_name(&self, node: Node) -> Node {
        self.get_local_name_ex(node, AssignedNameOptions::default())
    }

    // Go: printer/factory.go:532 GetLocalNameEx
    /// Gets the local name of a declaration. This is primarily used for declarations that can be referred to by name in the
    /// declaration's immediate scope (classes, enums, namespaces). A local name will *never* be prefixed with a module or
    /// namespace export modifier like "exports." when emitted as an expression.
    pub fn get_local_name_ex(&self, node: Node, opts: AssignedNameOptions) -> Node {
        self.get_name(node, EmitFlags::LOCAL_NAME, opts)
    }

    // Go: printer/factory.go:540 GetExportName
    /// Gets the export name of a declaration. This is primarily used for declarations that can be
    /// referred to by name in the declaration's immediate scope (classes, enums, namespaces). An
    /// export name will *always* be prefixed with an module or namespace export modifier like
    /// `"exports."` when emitted as an expression if the name points to an exported symbol.
    pub fn get_export_name(&self, node: Node) -> Node {
        self.get_export_name_ex(node, AssignedNameOptions::default())
    }

    // Go: printer/factory.go:548 GetExportNameEx
    /// Gets the export name of a declaration. This is primarily used for declarations that can be
    /// referred to by name in the declaration's immediate scope (classes, enums, namespaces). An
    /// export name will *always* be prefixed with an module or namespace export modifier like
    /// `"exports."` when emitted as an expression if the name points to an exported symbol.
    pub fn get_export_name_ex(&self, node: Node, opts: AssignedNameOptions) -> Node {
        self.get_name(node, EmitFlags::EXPORT_NAME, opts)
    }

    // Go: printer/factory.go:553 GetDeclarationName
    /// Gets the name of a declaration to use during emit.
    pub fn get_declaration_name(&self, node: Node) -> Node {
        self.get_declaration_name_ex(node, NameOptions::default())
    }

    // Go: printer/factory.go:558 GetDeclarationNameEx
    /// Gets the name of a declaration to use during emit.
    pub fn get_declaration_name_ex(&self, node: Node, opts: NameOptions) -> Node {
        self.get_name(
            node,
            EmitFlags::NONE,
            AssignedNameOptions {
                allow_comments: opts.allow_comments,
                allow_source_maps: opts.allow_source_maps,
                ..Default::default()
            },
        )
    }

    // Go: printer/factory.go:562 GetNamespaceMemberName
    pub fn get_namespace_member_name(&self, ns: Node, mut name: Node, opts: NameOptions) -> Node {
        if !self.emit_context().has_auto_generate_info(name) {
            name = self.as_node_factory().clone_node(name);
        }
        let qualified_name = self.new_property_access_expression(
            ns,
            Node::NIL, /*questionDotToken*/
            name,
            NodeFlags::NONE,
        );
        self.emit_context()
            .assign_comment_and_source_map_ranges(qualified_name, name);
        if !opts.allow_comments {
            self.emit_context()
                .add_emit_flags(qualified_name, EmitFlags::NO_COMMENTS);
        }
        if !opts.allow_source_maps {
            self.emit_context()
                .add_emit_flags(qualified_name, EmitFlags::NO_SOURCE_MAP);
        }
        qualified_name
    }

    // Go: printer/factory.go:581 GetExternalModuleOrNamespaceExportName
    /// Gets the export name of a declaration for use in expressions.
    ///
    /// An export name will *always* be prefixed with a module or namespace export modifier like
    /// `"exports."` when emitted as an expression if the name points to an exported symbol.
    pub fn get_external_module_or_namespace_export_name(
        &self,
        ns: Node,
        node: Node,
        allow_comments: bool,
        allow_source_maps: bool,
    ) -> Node {
        if ns.is_some() && has_syntactic_modifier(node, ModifierFlags::EXPORT) {
            let name_opts = NameOptions {
                allow_comments,
                allow_source_maps,
            };
            return self.get_namespace_member_name(
                ns,
                self.get_declaration_name_ex(node, name_opts),
                name_opts,
            );
        }
        self.get_export_name_ex(
            node,
            AssignedNameOptions {
                allow_comments,
                allow_source_maps,
                ..Default::default()
            },
        )
    }

    //
    // Emit Helpers
    //

    // Go: printer/factory.go:594 NewUnscopedHelperName
    /// Allocates a new Identifier representing a reference to a helper function.
    pub fn new_unscoped_helper_name(&self, name: &str) -> Node {
        let node = self.new_identifier(name);
        self.emit_context()
            .set_emit_flags(node, EmitFlags::HELPER_NAME);
        node
    }

    /// Go `context.RequestEmitHelper(helper)` and a call of the helper. Nil
    /// arguments at the end are left out.
    fn new_helper_call(&self, helper: EmitHelperRef, mut arguments: &[Node]) -> Node {
        self.emit_context().request_emit_helper(helper);
        while let [rest @ .., Node::NIL] = arguments {
            arguments = rest;
        }
        self.new_call(self.new_unscoped_helper_name(helper.import_name), arguments)
    }

    /// Go `NewCallExpression(callee, nil, nil, NewNodeList(arguments), NodeFlagsNone)`.
    pub fn new_call(&self, callee: Node, arguments: &[Node]) -> Node {
        self.new_call_expression(
            callee,
            Node::NIL,     /*questionDotToken*/
            NodeList::NIL, /*typeArguments*/
            self.new_node_list(arguments),
            NodeFlags::NONE,
        )
    }

    /// Go `NewPropertyAccessExpression(expression, nil, NewIdentifier(name), NodeFlagsNone)`.
    pub fn new_property_access(&self, expression: Node, name: &str) -> Node {
        self.new_property_access_expression(
            expression,
            Node::NIL, /*questionDotToken*/
            self.new_identifier(name),
            NodeFlags::NONE,
        )
    }

    /// Go `NewVariableDeclaration(name, nil, nil, initializer)`.
    pub fn new_plain_variable(&self, name: Node, initializer: Node) -> Node {
        self.new_variable_declaration(
            name,
            Node::NIL, /*exclamationToken*/
            Node::NIL, /*typeNode*/
            initializer,
        )
    }

    /// Go `NewVariableStatement(nil, NewVariableDeclarationList(NewNodeList(declarations), flags))`.
    pub fn new_plain_variable_statement(&self, declarations: &[Node], flags: NodeFlags) -> Node {
        self.new_variable_statement(
            ModifierList::NIL,
            self.new_variable_declaration_list(self.new_node_list(declarations), flags),
        )
    }

    /// Go `NewBlock(NewNodeList(statements), multiLine)`.
    pub fn new_block_of(&self, statements: &[Node], multi_line: bool) -> Node {
        self.new_block(self.new_node_list(statements), multi_line)
    }

    /// Go `NewArrayLiteralExpression(NewNodeList(elements), multiLine)`.
    pub fn new_array_of(&self, elements: &[Node], multi_line: bool) -> Node {
        self.new_array_literal_expression(self.new_node_list(elements), multi_line)
    }

    /// Go `NewObjectLiteralExpression(NewNodeList(properties), multiLine)`.
    pub fn new_object_of(&self, properties: &[Node], multi_line: bool) -> Node {
        self.new_object_literal_expression(self.new_node_list(properties), multi_line)
    }

    /// `this`, or `void 0` in a function without a lexical `this`.
    fn new_this_or_void_zero(&self, has_lexical_this: bool) -> Node {
        if has_lexical_this {
            self.new_keyword_expression(SyntaxKind::ThisKeyword)
        } else {
            self.new_void_zero_expression()
        }
    }

    // TypeScript Helpers

    // Go: printer/factory.go:602 NewDecorateHelper
    pub fn new_decorate_helper(
        &self,
        decorator_expressions: &[Node],
        target: Node,
        member_name: Node,
        descriptor: Node,
    ) -> Node {
        let decorators = self.new_array_of(decorator_expressions, true);
        let descriptor = if member_name.is_some() {
            descriptor
        } else {
            Node::NIL
        };
        self.new_helper_call(
            &DECORATE_HELPER,
            &[decorators, target, member_name, descriptor],
        )
    }

    // Go: printer/factory.go:624 NewMetadataHelper
    pub fn new_metadata_helper(&self, metadata_key: &str, metadata_value: Node) -> Node {
        self.new_helper_call(
            &METADATA_HELPER,
            &[
                self.new_string_literal(metadata_key, TokenFlags::NONE),
                metadata_value,
            ],
        )
    }

    // Go: printer/factory.go:639 NewParamHelper
    pub fn new_param_helper(
        &self,
        expression: Node,
        parameter_offset: i32,
        location: TextRange,
    ) -> Node {
        let offset = self.new_numeric_literal(parameter_offset.to_string(), TokenFlags::NONE);
        let helper = self.new_helper_call(&PARAM_HELPER, &[offset, expression]);
        set_node_loc(helper, location);
        helper
    }

    // ESNext Helpers

    // Go: printer/factory.go:654 NewAddDisposableResourceHelper
    pub fn new_add_disposable_resource_helper(
        &self,
        env_binding: Node,
        value: Node,
        async_: bool,
    ) -> Node {
        self.new_helper_call(
            &ADD_DISPOSABLE_RESOURCE_HELPER,
            &[env_binding, value, self.new_boolean_expression(async_)],
        )
    }

    // Go: printer/factory.go:665 NewDisposeResourcesHelper
    pub fn new_dispose_resources_helper(&self, env_binding: Node) -> Node {
        self.new_helper_call(&DISPOSE_RESOURCES_HELPER, &[env_binding])
    }
}

// Class Fields Helpers

// Go: printer/factory.go:678 PrivateIdentifierKind
/// Go `type PrivateIdentifierKind string`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PrivateIdentifierKind(pub &'static str);

impl PrivateIdentifierKind {
    pub const FIELD: Self = Self("f");
    pub const METHOD: Self = Self("m");
    pub const ACCESSOR: Self = Self("a");
    pub const UNTRANSFORMED: Self = Self("untransformed");
}

impl NodeFactory {
    // Go: printer/factory.go:687 NewClassPrivateFieldGetHelper
    pub fn new_class_private_field_get_helper(
        &self,
        receiver: Node,
        state: Node,
        kind: PrivateIdentifierKind,
        fn_: Node,
    ) -> Node {
        let kind = self.new_string_literal(kind.0, TokenFlags::NONE);
        self.new_helper_call(
            &CLASS_PRIVATE_FIELD_GET_HELPER,
            &[receiver, state, kind, fn_],
        )
    }

    // Go: printer/factory.go:704 NewClassPrivateFieldSetHelper
    pub fn new_class_private_field_set_helper(
        &self,
        receiver: Node,
        state: Node,
        value: Node,
        kind: PrivateIdentifierKind,
        fn_: Node,
    ) -> Node {
        let kind = self.new_string_literal(kind.0, TokenFlags::NONE);
        self.new_helper_call(
            &CLASS_PRIVATE_FIELD_SET_HELPER,
            &[receiver, state, value, kind, fn_],
        )
    }

    // Go: printer/factory.go:721 NewClassPrivateFieldInHelper
    pub fn new_class_private_field_in_helper(&self, state: Node, receiver: Node) -> Node {
        self.new_helper_call(&CLASS_PRIVATE_FIELD_IN_HELPER, &[state, receiver])
    }

    // Go: printer/factory.go:733 NewObjectDefinePropertyCall
    /// Creates `Object.defineProperty(target, name, descriptor)`.
    pub fn new_object_define_property_call(
        &self,
        target: Node,
        name: Node,
        descriptor: Node,
    ) -> Node {
        self.new_global_method_call("Object", "defineProperty", &[target, name, descriptor])
    }

    // Go: printer/factory.go:749 NewReflectGetCall
    /// Creates `Reflect.get(target, propertyKey, receiver)`.
    pub fn new_reflect_get_call(&self, target: Node, property_key: Node, receiver: Node) -> Node {
        self.new_global_method_call("Reflect", "get", &[target, property_key, receiver])
    }

    // Go: printer/factory.go:765 NewReflectSetCall
    /// Creates `Reflect.set(target, propertyKey, value, receiver)`.
    pub fn new_reflect_set_call(
        &self,
        target: Node,
        property_key: Node,
        value: Node,
        receiver: Node,
    ) -> Node {
        self.new_global_method_call("Reflect", "set", &[target, property_key, value, receiver])
    }

    // Go: printer/factory.go:781 NewFunctionBindCall
    /// Creates `target.bind(thisArg, ...args)`.
    pub fn new_function_bind_call(
        &self,
        target: Node,
        this_arg: Node,
        arguments_list: &[Node],
    ) -> Node {
        let mut args = Nodes::new();
        args.push(self, this_arg);
        args.extend(self, arguments_list);
        self.new_method_call(target, self.new_identifier("bind"), &args)
    }

    // Go: printer/factory.go:789 NewImmediatelyInvokedArrowFunction
    /// Creates `(() => { ...statements })()` — an immediately invoked arrow function.
    pub fn new_immediately_invoked_arrow_function(&self, statements: &[Node]) -> Node {
        let arrow = self.new_plain_arrow_function(&[], self.new_block_of(statements, true));
        self.new_call(self.new_parenthesized_expression(arrow), &[])
    }

    // Go: printer/factory.go:809 NewExportDefault
    /// Creates `export default <expression>;`.
    pub fn new_export_default(&self, expression: Node) -> Node {
        self.new_export_assignment(ModifierList::NIL, false, Node::NIL, expression)
    }

    // Go: printer/factory.go:814 NewExternalModuleExport
    /// Creates `export { <name> };`.
    pub fn new_external_module_export(&self, name: Node) -> Node {
        let specifier = self.new_export_specifier(false, Node::NIL, name);
        let named_exports = self.new_named_exports(self.new_node_list(&[specifier]));
        self.new_export_declaration(
            ModifierList::NIL,
            false,
            named_exports,
            Node::NIL,
            Node::NIL,
        )
    }

    // ES2018 Helpers

    // Go: printer/factory.go:822 NewAssignHelper
    /// Chains a sequence of expressions using the __assign helper or Object.assign if available in the target
    pub fn new_assign_helper(
        &self,
        attributes_segments: &[Node],
        _script_target: ScriptTarget,
    ) -> Node {
        self.new_global_method_call("Object", "assign", attributes_segments)
    }

    // ES2018 Destructuring Helpers

    // Go: printer/factory.go:828 NewRestHelper
    // PORT: Go `computedTempVariables == nil` is `None`.
    pub fn new_rest_helper(
        &self,
        value: Node,
        elements: &[Node],
        computed_temp_variables: Option<&[Node]>,
        location: TextRange,
    ) -> Node {
        let mut property_names = Nodes::new();
        let mut computed_temp_variable_offset = 0usize;
        let but_last = elements.split_last().map_or(&[][..], |(_, rest)| rest);
        for &element in but_last {
            let property_name = try_get_property_name_of_binding_or_assignment_element(element);
            if property_name.is_nil() {
                continue;
            }
            if !is_computed_property_name(property_name) {
                property_names.push(self, self.new_string_literal_from_node(property_name));
                continue;
            }
            go_assert!(
                computed_temp_variables.is_some(),
                "Encountered computed property name but 'computedTempVariables' argument was not provided."
            );
            let temp = computed_temp_variables.unwrap_or(&[])[computed_temp_variable_offset];
            computed_temp_variable_offset += 1;
            // typeof _tmp === "symbol" ? _tmp : _tmp + ""
            let to_text = self.new_operation(
                temp,
                SyntaxKind::PlusToken,
                self.new_string_literal("", TokenFlags::NONE),
            );
            property_names.push(
                self,
                self.new_conditional_expression(
                    self.new_type_check(temp, "symbol"),
                    self.new_token(SyntaxKind::QuestionToken),
                    temp,
                    self.new_token(SyntaxKind::ColonToken),
                    to_text,
                ),
            );
        }
        let prop_names = self.new_array_of(&property_names, false);
        set_node_loc(prop_names, location);
        self.new_helper_call(&REST_HELPER, &[value, prop_names])
    }

    // ES2018 Helpers

    // Go: printer/factory.go:872 NewAwaitHelper
    /// Allocates a new Call expression to the `__await` helper.
    pub fn new_await_helper(&self, expression: Node) -> Node {
        self.new_helper_call(&AWAIT_HELPER, &[expression])
    }

    // Go: printer/factory.go:884 NewAsyncGeneratorHelper
    /// Allocates a new Call expression to the `__asyncGenerator` helper.
    pub fn new_async_generator_helper(&self, generator_func: Node, has_lexical_this: bool) -> Node {
        self.emit_context().request_emit_helper(&AWAIT_HELPER);

        // Mark this node as originally an async function body
        self.emit_context().add_emit_flags(
            generator_func,
            EmitFlags::ASYNC_FUNCTION_BODY | EmitFlags::REUSE_TEMP_VARIABLE_SCOPE,
        );

        self.new_helper_call(
            &ASYNC_GENERATOR_HELPER,
            &[
                self.new_this_or_void_zero(has_lexical_this),
                self.new_identifier("arguments"),
                generator_func,
            ],
        )
    }

    // Go: printer/factory.go:915 NewAsyncDelegatorHelper
    /// Allocates a new Call expression to the `__asyncDelegator` helper.
    pub fn new_async_delegator_helper(&self, expression: Node) -> Node {
        self.emit_context().request_emit_helper(&AWAIT_HELPER);
        self.new_helper_call(&ASYNC_DELEGATOR_HELPER, &[expression])
    }

    // Go: printer/factory.go:928 NewAsyncValuesHelper
    /// Allocates a new Call expression to the `__asyncValues` helper.
    pub fn new_async_values_helper(&self, expression: Node) -> Node {
        self.new_helper_call(&ASYNC_VALUES_HELPER, &[expression])
    }

    // !!! ES2017 Helpers

    // Go: printer/factory.go:942 NewAwaiterHelper
    /// Allocates a new Call expression to the `__awaiter` helper.
    pub fn new_awaiter_helper(
        &self,
        has_lexical_this: bool,
        arguments_expression: Node,
        parameters: NodeList,
        body: Node,
    ) -> Node {
        let params = if parameters.is_nil() {
            self.new_node_list(&[])
        } else {
            parameters
        };

        let generator_func = self.new_function_expression(
            ModifierList::NIL, /*modifiers*/
            self.new_token(SyntaxKind::AsteriskToken),
            Node::NIL,     /*name*/
            NodeList::NIL, /*typeParameters*/
            params,
            Node::NIL, /*returnType*/
            Node::NIL, /*fullSignature*/
            body,
        );

        // Mark this node as originally an async function body
        self.emit_context().add_emit_flags(
            generator_func,
            EmitFlags::ASYNC_FUNCTION_BODY | EmitFlags::REUSE_TEMP_VARIABLE_SCOPE,
        );

        let args_arg = if arguments_expression.is_some() {
            arguments_expression
        } else {
            self.new_void_zero_expression()
        };

        self.new_helper_call(
            &AWAITER_HELPER,
            &[
                self.new_this_or_void_zero(has_lexical_this),
                args_arg,
                self.new_void_zero_expression(),
                generator_func,
            ],
        )
    }

    // ES Decorator Helpers

    /// Go `NewPropertyAssignment(nil, NewIdentifier(name), nil, nil, value)`.
    pub fn new_named_property(&self, name: &str, value: Node) -> Node {
        self.new_property_assignment(
            ModifierList::NIL,
            self.new_identifier(name),
            Node::NIL,
            Node::NIL,
            value,
        )
    }

    /// Go `NewParameterDeclaration(nil, nil, name, nil, nil, nil)`.
    pub fn new_plain_parameter(&self, name: Node) -> Node {
        self.new_parameter_declaration(
            ModifierList::NIL,
            Node::NIL, /*dotDotDotToken*/
            name,
            Node::NIL, /*questionToken*/
            Node::NIL, /*typeNode*/
            Node::NIL, /*initializer*/
        )
    }

    /// `(...parameters) => body`, without modifiers and types.
    pub fn new_plain_arrow_function(&self, parameters: &[Node], body: Node) -> Node {
        self.new_arrow_function(
            ModifierList::NIL,              /*modifiers*/
            NodeList::NIL,                  /*typeParameters*/
            self.new_node_list(parameters), /*parameters*/
            Node::NIL,                      /*returnType*/
            Node::NIL,                      /*fullSignature*/
            self.new_token(SyntaxKind::EqualsGreaterThanToken),
            body,
        )
    }

    /// The object literal of a decorator context.
    fn new_context_object(&self, properties: &[(&str, Node)]) -> Node {
        let mut nodes = Nodes::new();
        for &(name, value) in properties {
            nodes.push(self, self.new_named_property(name, value));
        }
        self.new_object_of(&nodes, false)
    }

    // Go: printer/factory.go:1001 NewESDecorateClassContextObject
    pub fn new_es_decorate_class_context_object(&self, name_expr: Node, metadata: Node) -> Node {
        self.new_context_object(&[
            ("kind", self.new_string_literal("class", TokenFlags::NONE)),
            ("name", name_expr),
            ("metadata", metadata),
        ])
    }

    /// `obj.name`, or `obj[name]` for a computed name.
    fn new_es_decorate_class_element_access(&self, name_computed: bool, name_expr: Node) -> Node {
        let obj = self.new_identifier("obj");
        if name_computed {
            self.new_element_access_expression(obj, Node::NIL, name_expr, NodeFlags::NONE)
        } else {
            self.new_property_access_expression(obj, Node::NIL, name_expr, NodeFlags::NONE)
        }
    }

    // Go: printer/factory.go:1010 NewESDecorateClassElementAccessGetMethod
    pub fn new_es_decorate_class_element_access_get_method(
        &self,
        name_computed: bool,
        name_expr: Node,
    ) -> Node {
        let accessor = self.new_es_decorate_class_element_access(name_computed, name_expr);
        let obj_param = self.new_plain_parameter(self.new_identifier("obj"));
        self.new_named_property("get", self.new_plain_arrow_function(&[obj_param], accessor))
    }

    // Go: printer/factory.go:1034 NewESDecorateClassElementAccessSetMethod
    pub fn new_es_decorate_class_element_access_set_method(
        &self,
        name_computed: bool,
        name_expr: Node,
    ) -> Node {
        let accessor = self.new_es_decorate_class_element_access(name_computed, name_expr);
        let assignment = self.new_assignment_expression(accessor, self.new_identifier("value"));
        let stmt = self.new_expression_statement(assignment);
        let body = self.new_block_of(&[stmt], false);
        let parameters = ["obj", "value"].map(|p| self.new_plain_parameter(self.new_identifier(p)));
        self.new_named_property("set", self.new_plain_arrow_function(&parameters, body))
    }

    // Go: printer/factory.go:1063 NewESDecorateClassElementAccessHasMethod
    pub fn new_es_decorate_class_element_access_has_method(
        &self,
        name_computed: bool,
        name_expr: Node,
    ) -> Node {
        // The property name for the "in" expression
        let property_name = if !name_computed && name_expr.is_some() && is_identifier(name_expr) {
            self.new_string_literal_from_node(name_expr)
        } else {
            name_expr
        };
        let obj_param = self.new_plain_parameter(self.new_identifier("obj"));
        let in_expr = self.new_operation(
            property_name,
            SyntaxKind::InKeyword,
            self.new_identifier("obj"),
        );
        self.new_named_property("has", self.new_plain_arrow_function(&[obj_param], in_expr))
    }

    // Go: printer/factory.go:1099 NewESDecorateClassElementAccessObject
    /// Creates the "access" object for a class element decorator context.
    ///
    /// 15.7.3 CreateDecoratorAccessObject (kind, name)
    ///
    ///  2. If _kind_ is ~field~, ~method~, ~accessor~, or ~getter~, then
    ///     a. Let _getAccess_ be a new Abstract Closure with parameters (_object_) that captures _kind_ and _name_ ...
    ///     b. Perform ! CreateDataPropertyOrThrow(_access_, "get", _getAccess_).
    ///  3. If _kind_ is ~field~, ~accessor~, or ~setter~, then
    ///     a. Let _setAccess_ be a new Abstract Closure with parameters (_object_, _value_) that captures _kind_ and _name_ ...
    ///     b. Perform ! CreateDataPropertyOrThrow(_access_, "set", _setAccess_).
    pub fn new_es_decorate_class_element_access_object(
        &self,
        name_computed: bool,
        name_expr: Node,
        has_get: bool,
        has_set: bool,
    ) -> Node {
        let mut access_props = Nodes::new();

        // "has" method: obj => name in obj
        access_props.push(
            self,
            self.new_es_decorate_class_element_access_has_method(name_computed, name_expr),
        );

        // "get" method: obj => obj.name or obj => obj[name]
        if has_get {
            access_props.push(
                self,
                self.new_es_decorate_class_element_access_get_method(name_computed, name_expr),
            );
        }

        // "set" method: (obj, value) => { obj.name = value; } or (obj, value) => { obj[name] = value; }
        if has_set {
            access_props.push(
                self,
                self.new_es_decorate_class_element_access_set_method(name_computed, name_expr),
            );
        }

        self.new_object_of(&access_props, false)
    }

    // Go: printer/factory.go:1123 NewESDecorateClassElementContextObject
    #[allow(clippy::too_many_arguments)]
    pub fn new_es_decorate_class_element_context_object(
        &self,
        kind: &str,
        name_computed: bool,
        name_expr: Node,
        is_static: bool,
        is_private: bool,
        has_get: bool,
        has_set: bool,
        metadata: Node,
    ) -> Node {
        // Build the name value for the context's "name" property
        let name_value = if !name_computed
            && name_expr.is_some()
            && (is_private_identifier(name_expr) || is_identifier(name_expr))
        {
            self.new_string_literal_from_node(name_expr)
        } else {
            name_expr
        };

        // Build the access object with has/get/set arrow functions
        let access_obj = self.new_es_decorate_class_element_access_object(
            name_computed,
            name_expr,
            has_get,
            has_set,
        );

        self.new_context_object(&[
            ("kind", self.new_string_literal(kind, TokenFlags::NONE)),
            ("name", name_value),
            ("static", self.new_boolean_expression(is_static)),
            ("private", self.new_boolean_expression(is_private)),
            ("access", access_obj),
            ("metadata", metadata),
        ])
    }

    // Go: printer/factory.go:1169 NewESDecorateHelper
    pub fn new_es_decorate_helper(
        &self,
        ctor: Node,
        descriptor_in: Node,
        decorators: Node,
        context_in: Node,
        initializers: Node,
        extra_initializers: Node,
    ) -> Node {
        self.new_helper_call(
            &ES_DECORATE_HELPER,
            &[
                ctor,
                descriptor_in,
                decorators,
                context_in,
                initializers,
                extra_initializers,
            ],
        )
    }

    // Go: printer/factory.go:1180 NewRunInitializersHelper
    pub fn new_run_initializers_helper(
        &self,
        this_arg: Node,
        initializers: Node,
        value: Node,
    ) -> Node {
        self.new_helper_call(&RUN_INITIALIZERS_HELPER, &[this_arg, initializers, value])
    }

    // ES2015 Helpers

    // Go: printer/factory.go:1199 NewTemplateObjectHelper
    pub fn new_template_object_helper(&self, cooked_array: Node, raw_array: Node) -> Node {
        self.new_helper_call(&MAKE_TEMPLATE_OBJECT_HELPER, &[cooked_array, raw_array])
    }

    // Go: printer/factory.go:1210 NewPropKeyHelper
    pub fn new_prop_key_helper(&self, expr: Node) -> Node {
        self.new_helper_call(&PROP_KEY_HELPER, &[expr])
    }

    // Go: printer/factory.go:1221 NewSetFunctionNameHelper
    pub fn new_set_function_name_helper(&self, fn_: Node, name: Node, prefix: &str) -> Node {
        let prefix = if prefix.is_empty() {
            Node::NIL
        } else {
            self.new_string_literal(prefix, TokenFlags::NONE)
        };
        self.new_helper_call(&SET_FUNCTION_NAME_HELPER, &[fn_, name, prefix])
    }

    // ES Module Helpers

    // Go: printer/factory.go:1241 NewImportDefaultHelper
    /// Allocates a new Call expression to the `__importDefault` helper.
    pub fn new_import_default_helper(&self, expression: Node) -> Node {
        self.new_helper_call(&IMPORT_DEFAULT_HELPER, &[expression])
    }

    // Go: printer/factory.go:1253 NewImportStarHelper
    /// Allocates a new Call expression to the `__importStar` helper.
    pub fn new_import_star_helper(&self, expression: Node) -> Node {
        self.new_helper_call(&IMPORT_STAR_HELPER, &[expression])
    }

    // Go: printer/factory.go:1265 NewExportStarHelper
    /// Allocates a new Call expression to the `__exportStar` helper.
    pub fn new_export_star_helper(
        &self,
        module_expression: Node,
        exports_expression: Node,
    ) -> Node {
        self.new_helper_call(
            &EXPORT_STAR_HELPER,
            &[module_expression, exports_expression],
        )
    }

    // Go: printer/factory.go:1276 NewAssignmentTargetWrapper
    pub fn new_assignment_target_wrapper(&self, param_name: Node, expression: Node) -> Node {
        let body = self.new_block_of(&[self.new_expression_statement(expression)], false);
        let set_accessor = self.new_set_accessor_declaration(
            ModifierList::NIL, /*modifiers*/
            self.new_identifier("value"),
            NodeList::NIL, /*typeParameters*/
            self.new_node_list(&[self.new_plain_parameter(param_name)]),
            Node::NIL, /*returnType*/
            Node::NIL, /*fullSignature*/
            body,
        );
        let obj_literal = self.new_object_of(&[set_accessor], false);
        // Explicit parens required because of v8 regression (https://bugs.chromium.org/p/v8/issues/detail?id=9560)
        self.new_property_access(self.new_parenthesized_expression(obj_literal), "value")
    }

    // Go: printer/factory.go:1301 NewRewriteRelativeImportExtensionsHelper (ts#64581)
    /// Allocates a new Call expression to the `__rewriteRelativeImportExtension` helper.
    /// ts#64581: with content mapper extension rewrites, the call also passes
    /// `preserveJsx` as a boolean, the rewrites as an object literal and, for
    /// a case-insensitive host, `true` for `ignoreCase`.
    // PORT: Go `caseSensitivity` is `use_case_sensitive_file_names`.
    pub fn new_rewrite_relative_import_extensions_helper(
        &self,
        first_argument: Node,
        preserve_jsx: bool,
        extra_extensions: &[crate::frontend::tspath::ExtensionRewrite],
        use_case_sensitive_file_names: bool,
    ) -> Node {
        let helper = &REWRITE_RELATIVE_IMPORT_EXTENSIONS_HELPER;
        if !crate::frontend::tspath::has_runtime_extension_rewrites(extra_extensions) {
            let preserve_jsx = if preserve_jsx {
                self.new_token(SyntaxKind::TrueKeyword)
            } else {
                Node::NIL
            };
            return self.new_helper_call(helper, &[first_argument, preserve_jsx]);
        }
        let preserve_jsx = self.new_token(if preserve_jsx {
            SyntaxKind::TrueKeyword
        } else {
            SyntaxKind::FalseKeyword
        });
        let mut properties = Nodes::new();
        for extension in extra_extensions {
            if !extension.runtime {
                continue;
            }
            properties.push(
                self,
                self.new_property_assignment(
                    ModifierList::NIL,
                    self.new_string_literal(extension.source.as_str(), TokenFlags::NONE),
                    Node::NIL,
                    Node::NIL,
                    self.new_string_literal(extension.target.as_str(), TokenFlags::NONE),
                ),
            );
        }
        let extensions = self.new_object_literal_expression(self.new_node_list(&properties), false);
        let ignore_case = if use_case_sensitive_file_names {
            Node::NIL
        } else {
            self.new_token(SyntaxKind::TrueKeyword)
        };
        self.new_helper_call(
            helper,
            &[first_argument, preserve_jsx, extensions, ignore_case],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::AssertUnwindSafe;

    // Go prints `%s` of the Kind in this panic (printer/factory.go:433
    // `panic(fmt.Sprintf("Unexpected outer expression kind: %s",
    // outerExpression.Kind))`), which is `Kind.String()`.
    #[test]
    fn unexpected_outer_expression_panic_names_the_go_kind() {
        let context = super::super::emit_context::new_emit_context();
        let f = &context.factory;
        let (outer, inner) = (f.new_identifier("x"), f.new_identifier("y"));
        let payload =
            std::panic::catch_unwind(AssertUnwindSafe(|| f.update_outer_expression(outer, inner)))
                .expect_err("no panic");
        assert_eq!(
            payload
                .downcast_ref::<crate::core::GoPanic>()
                .map(|panic| panic.message.as_str()),
            Some("Unexpected outer expression kind: KindIdentifier")
        );
    }
}
