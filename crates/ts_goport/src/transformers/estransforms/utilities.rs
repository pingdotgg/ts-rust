//! Port of Go `transformers/estransforms/utilities.go`.

use super::async_::{assignment_target_contains_super_property, is_update_expression};
use crate::prelude::*;
use crate::printer::factory::NodeFactory;
use crate::printer::{AutoGenerateOptions, EmitContext};
use crate::transformers::modifier_visitor::extract_modifiers;
use crate::transformers::transformer::impl_transformer;

/// Go `printer.AutoGenerateOptions{Flags: GeneratedIdentifierFlagsOptimistic | GeneratedIdentifierFlagsFileLevel}`.
pub(super) fn optimistic_file_level() -> AutoGenerateOptions {
    AutoGenerateOptions::of(
        GeneratedIdentifierFlags::OPTIMISTIC | GeneratedIdentifierFlags::FILE_LEVEL,
    )
}

/// Go `printer.AutoGenerateOptions{Flags: printer.GeneratedIdentifierFlagsReservedInNestedScopes}`.
pub(super) fn reserved_in_nested_scopes() -> AutoGenerateOptions {
    AutoGenerateOptions::of(GeneratedIdentifierFlags::RESERVED_IN_NESTED_SCOPES)
}

// Go: transformers/estransforms/utilities.go:10 convertClassDeclarationToClassExpression
pub(crate) fn convert_class_declaration_to_class_expression(
    emit_context: &EmitContext,
    node: Node,
) -> Node {
    let f = emit_context.factory();
    let updated = f.new_class_expression(
        extract_modifiers(
            emit_context,
            node.modifiers(),
            !ModifierFlags::EXPORT_DEFAULT,
        ),
        node.name(),
        node.type_parameter_list(),
        node.heritage_clauses(),
        node.member_list(),
    );
    emit_context.set_original(updated, node);
    set_node_loc(updated, node.loc());
    updated
}

// Go: transformers/estransforms/utilities.go:23 createNotNullCondition
pub(crate) fn create_not_null_condition(
    emit_context: &EmitContext,
    left: Node,
    right: Node,
    invert: bool,
) -> Node {
    let mut token = SyntaxKind::ExclamationEqualsEqualsToken;
    let mut op = SyntaxKind::AmpersandAmpersandToken;
    if invert {
        token = SyntaxKind::EqualsEqualsEqualsToken;
        op = SyntaxKind::BarBarToken;
    }

    let f = emit_context.factory();
    f.new_binary_expression(
        ModifierList::NIL,
        f.new_binary_expression(
            ModifierList::NIL,
            left,
            Node::NIL,
            f.new_token(token),
            f.new_keyword_expression(SyntaxKind::NullKeyword),
        ),
        Node::NIL,
        f.new_token(op),
        f.new_binary_expression(
            ModifierList::NIL,
            right,
            Node::NIL,
            f.new_token(token),
            f.new_void_zero_expression(),
        ),
    )
}

// Go: transformers/estransforms/utilities.go:55 superAccessState
/// superAccessState tracks super property/element accesses and super property assignments
/// within async function or async generator bodies. It is embedded by both asyncTransformer
/// and forawaitTransformer to share the tracking logic.
// PORT: Go stores the factory and a visitor. Here the state is the visitor.
pub(crate) struct SuperAccessState<'a> {
    emit_context: &'a EmitContext,

    /// Keeps track of property names accessed on super (`super.x`) within async functions.
    pub(crate) captured_super_properties: Option<IndexSet<String>>,
    /// Whether the async function contains an element access on super (`super[x]`).
    pub(crate) has_super_element_access: bool,
    pub(crate) has_super_property_assignment: bool,

    pub(crate) super_binding: Node,
    pub(crate) super_index_binding: Node,
}

impl_transformer!(SuperAccessState);

impl<'a> SuperAccessState<'a> {
    // Go: transformers/estransforms/utilities.go:69 superAccessState.initSuperAccessVisitor
    pub(crate) fn new(emit_context: &'a EmitContext) -> Self {
        Self {
            emit_context,
            captured_super_properties: None,
            has_super_element_access: false,
            has_super_property_assignment: false,
            super_binding: Node::NIL,
            super_index_binding: Node::NIL,
        }
    }

    // Go: transformers/estransforms/utilities.go:77 superAccessState.visitSuperAccessNode
    /// visitSuperAccessNode walks the async/generator body and replaces super property/element
    /// accesses with _super/_superIndex references. This is necessary because the async body
    /// ends up inside a generator function where `super` is not valid.
    fn visit(&mut self, node: Node) -> Node {
        match node.kind() {
            SyntaxKind::CallExpression => {
                if is_super_property(node.expression()) {
                    return self.substitute_call_expression_with_super_access(node);
                }
                self.visit_each_child(node)
            }
            SyntaxKind::PropertyAccessExpression => {
                if node.expression().kind() == SyntaxKind::SuperKeyword {
                    // super.x → _super.x
                    let f = self.emit_context.factory();
                    return f.new_property_access_expression(
                        self.super_binding,
                        Node::NIL,
                        node.name(),
                        NodeFlags::NONE,
                    );
                }
                self.visit_each_child(node)
            }
            SyntaxKind::ElementAccessExpression => {
                if node.expression().kind() == SyntaxKind::SuperKeyword {
                    // super[x] → _superIndex(x) or _superIndex(x).value
                    return self
                        .create_super_element_access_in_async_method(node.argument_expression());
                }
                self.visit_each_child(node)
            }
            // Don't recurse into non-arrow function scopes or classes
            SyntaxKind::FunctionExpression
            | SyntaxKind::FunctionDeclaration
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::Constructor
            | SyntaxKind::ClassDeclaration
            | SyntaxKind::ClassExpression => node,
            _ => self.visit_each_child(node),
        }
    }

    // Go: transformers/estransforms/utilities.go:111 superAccessState.substituteSuperAccessesInBody
    pub(crate) fn substitute_super_accesses_in_body(&mut self, body: Node) -> Node {
        self.visit_node(body)
    }

    // Go: transformers/estransforms/utilities.go:116 superAccessState.substituteCallExpressionWithSuperAccess
    /// substituteCallExpressionWithSuperAccess handles super.x(args) and super[x](args).
    fn substitute_call_expression_with_super_access(&mut self, call: Node) -> Node {
        let expression = call.expression();
        let target;

        if is_property_access_expression(expression) {
            // super.x(args) → _super.x.call(this, args)
            target = self.emit_context.factory().new_property_access_expression(
                self.super_binding,
                Node::NIL,
                expression.name(),
                NodeFlags::NONE,
            );
        } else if is_element_access_expression(expression) {
            // super[x](args) → _superIndex(x).call(this, args) or _superIndex(x).value.call(this, args)
            target =
                self.create_super_element_access_in_async_method(expression.argument_expression());
        } else {
            return self.visit_each_child(call);
        }

        let ec = self.emit_context;
        let f = ec.factory();
        let call_target = f.new_property_access_expression(
            target,
            Node::NIL,
            f.new_identifier("call"),
            NodeFlags::NONE,
        );

        let mut all_args: Vec<Node> = vec![f.new_this_expression()];
        if call.argument_list().is_some() {
            let visited_args = self.visit_nodes(call.argument_list());
            if visited_args.is_some() {
                all_args.extend(visited_args.nodes().iter());
            }
        }

        let result = f.new_call_expression(
            call_target,
            Node::NIL,
            NodeList::NIL,
            f.new_node_list(&all_args),
            NodeFlags::NONE,
        );
        set_node_loc(result, call.loc());
        result
    }

    // Go: transformers/estransforms/utilities.go:158 superAccessState.createSuperElementAccessInAsyncMethod
    /// createSuperElementAccessInAsyncMethod creates _superIndex(x) or _superIndex(x).value.
    pub(crate) fn create_super_element_access_in_async_method(
        &self,
        argument_expression: Node,
    ) -> Node {
        let f = self.emit_context.factory();
        let super_index_call = f.new_call_expression(
            self.super_index_binding,
            Node::NIL,
            NodeList::NIL,
            f.new_node_list(&[argument_expression]),
            NodeFlags::NONE,
        );
        if self.has_super_property_assignment {
            return f.new_property_access_expression(
                super_index_call,
                Node::NIL,
                f.new_identifier("value"),
                NodeFlags::NONE,
            );
        }
        super_index_call
    }

    // Go: transformers/estransforms/utilities.go:182 superAccessState.createSuperAccessVariableStatement
    /// createSuperAccessVariableStatement creates a variable named `_super` with accessor
    /// properties for the given property names.
    ///
    /// Create a variable declaration with a getter/setter (if binding) definition for each name:
    ///
    /// ```text
    /// const _super = Object.create(null, {
    ///     x: { get: () => super.x },                           // read-only
    ///     x: { get: () => super.x, set: (v) => super.x = v }, // read-write
    /// });
    /// ```
    pub(crate) fn create_super_access_variable_statement(&self) -> Node {
        let f = self.emit_context.factory();
        let mut accessors: Vec<Node> = Vec::new();

        let names: Vec<String> = self
            .captured_super_properties
            .as_ref()
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        for name in &names {
            let mut descriptor_properties: Vec<Node> = Vec::new();

            // getter: get: () => super.name
            let getter_body = f.new_property_access_expression(
                f.new_keyword_expression(SyntaxKind::SuperKeyword),
                Node::NIL,
                f.new_identifier(name.as_str()),
                NodeFlags::NONE,
            );
            let getter_arrow = f.new_arrow_function(
                ModifierList::NIL,
                NodeList::NIL,
                f.new_node_list(&[]),
                Node::NIL,
                Node::NIL,
                f.new_token(SyntaxKind::EqualsGreaterThanToken),
                getter_body,
            );
            let getter = f.new_property_assignment(
                ModifierList::NIL,
                f.new_identifier("get"),
                Node::NIL,
                Node::NIL,
                getter_arrow,
            );
            descriptor_properties.push(getter);

            if self.has_super_property_assignment {
                // setter: set: v => super.name = v
                let v_param = f.new_parameter_declaration(
                    ModifierList::NIL,
                    Node::NIL,
                    f.new_identifier("v"),
                    Node::NIL,
                    Node::NIL,
                    Node::NIL,
                );
                let super_prop = f.new_property_access_expression(
                    f.new_keyword_expression(SyntaxKind::SuperKeyword),
                    Node::NIL,
                    f.new_identifier(name.as_str()),
                    NodeFlags::NONE,
                );
                let assign_expr = f.new_assignment_expression(super_prop, f.new_identifier("v"));
                let setter_arrow = f.new_arrow_function(
                    ModifierList::NIL,
                    NodeList::NIL,
                    f.new_node_list(&[v_param]),
                    Node::NIL,
                    Node::NIL,
                    f.new_token(SyntaxKind::EqualsGreaterThanToken),
                    assign_expr,
                );
                let setter = f.new_property_assignment(
                    ModifierList::NIL,
                    f.new_identifier("set"),
                    Node::NIL,
                    Node::NIL,
                    setter_arrow,
                );
                descriptor_properties.push(setter);
            }

            let descriptor =
                f.new_object_literal_expression(f.new_node_list(&descriptor_properties), false);
            let accessor = f.new_property_assignment(
                ModifierList::NIL,
                f.new_identifier(name.as_str()),
                Node::NIL,
                Node::NIL,
                descriptor,
            );
            accessors.push(accessor);
        }

        let descriptors_object = f.new_object_literal_expression(f.new_node_list(&accessors), true);

        let object_create_call = f.new_call_expression(
            f.new_property_access_expression(
                f.new_identifier("Object"),
                Node::NIL,
                f.new_identifier("create"),
                NodeFlags::NONE,
            ),
            Node::NIL,
            NodeList::NIL,
            f.new_node_list(&[
                f.new_keyword_expression(SyntaxKind::NullKeyword),
                descriptors_object,
            ]),
            NodeFlags::NONE,
        );

        let decl = f.new_variable_declaration(
            self.super_binding,
            Node::NIL,
            Node::NIL,
            object_create_call,
        );
        let decl_list = f.new_variable_declaration_list(f.new_node_list(&[decl]), NodeFlags::CONST);
        f.new_variable_statement(ModifierList::NIL, decl_list)
    }

    // Go: transformers/estransforms/utilities.go:251 superAccessState.trackSuperAccess
    /// trackSuperAccess records super property/element accesses and super property assignments
    /// for the enclosing async method body. Called from both the main visitor and auxiliary
    /// visitors to ensure super accesses are tracked regardless of whether the node has
    /// transform flags.
    pub(crate) fn track_super_access(&mut self, node: Node) {
        let Some(captured) = self.captured_super_properties.as_mut() else {
            return;
        };
        match node.kind() {
            SyntaxKind::PropertyAccessExpression => {
                if node.expression().kind() == SyntaxKind::SuperKeyword {
                    captured.insert(node.name().text().to_string());
                }
            }
            SyntaxKind::ElementAccessExpression => {
                if node.expression().kind() == SyntaxKind::SuperKeyword {
                    self.has_super_element_access = true;
                }
            }
            SyntaxKind::BinaryExpression => {
                if is_assignment_operator(node.operator_token().kind())
                    && assignment_target_contains_super_property(node.left())
                {
                    self.has_super_property_assignment = true;
                }
            }
            SyntaxKind::PrefixUnaryExpression | SyntaxKind::PostfixUnaryExpression => {
                if is_update_expression(node)
                    && assignment_target_contains_super_property(node.operand())
                {
                    self.has_super_property_assignment = true;
                }
            }
            _ => {}
        }
    }
}

// Go: transformers/estransforms/utilities.go:280 createAccessorPropertyBackingField
/// createAccessorPropertyBackingField creates a private backing field for an `accessor` PropertyDeclaration.
pub(crate) fn create_accessor_property_backing_field(
    f: &NodeFactory,
    node: Node,
    modifiers: ModifierList,
    initializer: Node,
) -> Node {
    f.update_property_declaration(
        node,
        modifiers,
        f.new_generated_private_name_for_node_ex(
            node.name(),
            AutoGenerateOptions {
                suffix: "_accessor_storage".to_string(),
                ..Default::default()
            },
        ),
        Node::NIL, /*postfixToken*/
        Node::NIL, /*typeNode*/
        initializer,
    )
}
