//! Port of typescript-go `internal/parser/reparser.go`: JSDoc tags in JS
//! files become synthetic TypeScript nodes (unit U9).
//!
//! Hosted tags find a host node and add their children to it. Unhosted tags
//! add new statements to the reparse list.
//!
//! PORT: Go list appends (`list.Nodes = append(list.Nodes, n)`) make a new
//! list with the same `Loc`: a list cannot grow.

use crate::frontend::prelude::*;

impl<'a> Parser<'a> {
    // Go: parser/reparser.go:13 finishReparsedNode
    fn finish_reparsed_node(&mut self, node: Node, location_node: Node) {
        set_node_flags(node, self.context_flags | NodeFlags::REPARSED);
        set_node_loc(node, location_node.loc());
        self.override_parent_in_immediate_children(node);
    }

    // Go: parser/reparser.go:19 finishMutatedNode
    fn finish_mutated_node(&mut self, node: Node) {
        self.override_parent_in_immediate_children(node);
        // Wrapping an assignment's right side can make it a CommonJS export assignment.
        self.check_common_js_module_indicator(node);
    }

    // Go: parser/reparser.go:28 addDeepCloneReparse
    // Deep-clone the given node and add the clone to the reparsed clone list. The list is used by ast.GetReparsedNodeForNode
    // to locate reparsed clones of JSDoc nodes. Since the binder attaches symbols to reparsed nodes and not to JSDoc nodes, we
    // need the mapping when obtaining symbols and types from JSDoc nodes.
    fn add_deep_clone_reparse(&mut self, node: Node) -> Node {
        let clone = self.factory.deep_clone_reparse(node);
        if clone.is_some() {
            self.reparsed_clones.push(clone);
        }
        clone
    }

    // Go: parser/reparser.go:36 addTransformedReparse
    fn add_transformed_reparse(&mut self, new_node: Node, old: Node) -> Node {
        self.finish_reparsed_node(new_node, old);
        set_node_flags(
            new_node,
            new_node.flags() | NodeFlags::REPARSER_TRANSFORMED_LITERAL,
        );
        self.reparsed_clones.push(new_node);
        new_node
    }

    // Go: parser/reparser.go:43 checkNonIdentifierName
    fn check_non_identifier_name(&mut self, name: Node) -> Node {
        // Handles the case of anonymous functions
        if name.is_nil() {
            return Node::NIL;
        }
        if is_identifier(name) && !is_valid_identifier(name.text()) {
            let mut err_loc = name.loc();
            if err_loc.len() == 0 {
                // missing name, emit error on the character before the missing name node
                // PORT: Go `pos-1` is one Go byte back (`go_offset_before`).
                let pos = name.loc().pos();
                err_loc = TextRange::new(
                    crate::scanner_util::go_offset_before(self.source_text, pos),
                    pos,
                );
            }
            self.parse_error_at_range(err_loc, diag::Identifier_expected, args![]);
        }
        name
    }

    // Go: parser/reparser.go:60 reparseTags
    /// Hosted tags find a host and add their children to the correct location under the host.
    /// Unhosted tags add synthetic nodes to the reparse list.
    pub fn reparse_tags(&mut self, parent: Node, js_doc: &[Node]) {
        for &j in js_doc {
            let is_last = j == js_doc[js_doc.len() - 1];
            let tags = j.tags();
            if tags.is_nil() {
                continue;
            }
            for tag in tags.nodes().iter() {
                self.reparse_unhosted(tag, parent, j);
                if is_last {
                    self.reparse_hosted(tag, parent, j);
                }
            }
        }
    }

    // Go: parser/reparser.go:76 reparseUnhosted
    fn reparse_unhosted(&mut self, tag: Node, parent: Node, js_doc: Node) {
        match tag.kind() {
            SyntaxKind::JsDocTypedefTag => {
                let type_expression = tag.type_expression();
                if type_expression.is_nil() {
                    return;
                }
                let full_name = tag.name();
                let is_namespace = full_name.is_some() && is_module_declaration(full_name);
                let modifiers = if is_namespace {
                    self.create_export_modifier(tag)
                } else {
                    ModifierList::NIL
                };
                let innermost = self.get_innermost_name_of_js_doc_namespace(full_name);
                let checked = self.check_non_identifier_name(innermost);
                let name = self.add_deep_clone_reparse(checked);
                let type_alias = self.factory.new_js_type_alias_declaration(
                    modifiers,
                    name,
                    NodeList::NIL,
                    Node::NIL,
                );
                let type_parameters =
                    self.gather_type_parameters(js_doc, true /*typedefOrCallback*/);
                type_alias.set_type_parameter_list(type_parameters);
                let t = match type_expression.kind() {
                    SyntaxKind::JsDocTypeExpression => {
                        self.add_deep_clone_reparse(type_expression.type_())
                    }
                    SyntaxKind::JsDocTypeLiteral => {
                        self.reparse_js_doc_type_literal(type_expression)
                    }
                    kind => panic!(
                        "typedef tag type expression should be a name reference or a type expressionKind{kind:?}"
                    ),
                };
                type_alias.set_type(t);
                self.finish_reparsed_node(type_alias, tag);
                self.jsdoc_infos.push(JsDocInfo {
                    parent: type_alias,
                    js_docs: self.factory.new_node_slice(&[js_doc]),
                });
                set_node_flags(type_alias, type_alias.flags() | NodeFlags::HAS_JS_DOC);
                let result =
                    self.wrap_in_js_doc_namespace(full_name, type_alias, false /*nested*/);
                self.reparse_list.push(result);
            }
            SyntaxKind::JsDocCallbackTag => {
                let type_expression = tag.type_expression();
                if type_expression.is_nil() {
                    return;
                }
                let full_name = tag.name();
                let is_namespace = full_name.is_some() && is_module_declaration(full_name);
                let modifiers = if is_namespace {
                    self.create_export_modifier(tag)
                } else {
                    ModifierList::NIL
                };
                let function_type = self.reparse_js_doc_signature(
                    type_expression,
                    tag,
                    js_doc,
                    tag,
                    ModifierList::NIL,
                );
                let innermost = self.get_innermost_name_of_js_doc_namespace(full_name);
                let name = self.add_deep_clone_reparse(innermost);
                let type_alias = self.factory.new_js_type_alias_declaration(
                    modifiers,
                    name,
                    NodeList::NIL,
                    function_type,
                );
                let type_parameters =
                    self.gather_type_parameters(js_doc, true /*typedefOrCallback*/);
                type_alias.set_type_parameter_list(type_parameters);
                self.finish_reparsed_node(type_alias, tag);
                self.jsdoc_infos.push(JsDocInfo {
                    parent: type_alias,
                    js_docs: self.factory.new_node_slice(&[js_doc]),
                });
                set_node_flags(type_alias, type_alias.flags() | NodeFlags::HAS_JS_DOC);
                let result =
                    self.wrap_in_js_doc_namespace(full_name, type_alias, false /*nested*/);
                self.reparse_list.push(result);
            }
            SyntaxKind::JsDocImportTag => {
                if tag.import_clause().is_nil() {
                    return;
                }
                let import_clause = self.add_deep_clone_reparse(tag.import_clause());
                import_clause.set_phase_modifier(SyntaxKind::TypeKeyword);
                let modifiers = self.factory.deep_clone_reparse_modifiers(tag.modifiers());
                let module_specifier = self.add_deep_clone_reparse(tag.module_specifier());
                let attributes = self.add_deep_clone_reparse(tag.attributes());
                let import_declaration = self.factory.new_js_import_declaration(
                    modifiers,
                    import_clause,
                    module_specifier,
                    attributes,
                );
                self.finish_reparsed_node(import_declaration, tag);
                self.reparse_list.push(import_declaration);
            }
            SyntaxKind::JsDocOverloadTag => {
                // Create overload signatures only for function, method, and constructor declarations outside object literals
                if (is_function_declaration(parent)
                    || is_method_declaration(parent)
                    || is_constructor_declaration(parent))
                    && self.parsing_contexts & (1 << (ParsingContext::ObjectLiteralMembers as i32))
                        == 0
                {
                    let signature = self.reparse_js_doc_signature(
                        tag.type_expression(),
                        parent,
                        js_doc,
                        tag,
                        parent.modifiers(),
                    );
                    self.reparse_list.push(signature);
                }
            }
            _ => {}
        }
    }

    // Go: parser/reparser.go:148 reparseJSDocSignature
    fn reparse_js_doc_signature(
        &mut self,
        js_signature: Node,
        fun: Node,
        js_doc: Node,
        tag: Node,
        modifiers: ModifierList,
    ) -> Node {
        let cloned_modifiers = self.factory.deep_clone_reparse_modifiers(modifiers);
        let signature = match fun.kind() {
            SyntaxKind::FunctionDeclaration => {
                let checked = self.check_non_identifier_name(fun.name());
                let name = self.factory.deep_clone_reparse(checked);
                self.factory.new_function_declaration(
                    cloned_modifiers,
                    Node::NIL,
                    name,
                    NodeList::NIL,
                    NodeList::NIL,
                    Node::NIL,
                    Node::NIL,
                    Node::NIL,
                )
            }
            SyntaxKind::MethodDeclaration => {
                let checked = self.check_non_identifier_name(fun.name());
                let name = self.factory.deep_clone_reparse(checked);
                self.factory.new_method_declaration(
                    cloned_modifiers,
                    Node::NIL,
                    name,
                    Node::NIL,
                    NodeList::NIL,
                    NodeList::NIL,
                    Node::NIL,
                    Node::NIL,
                    Node::NIL,
                )
            }
            SyntaxKind::Constructor => self.factory.new_constructor_declaration(
                cloned_modifiers,
                NodeList::NIL,
                NodeList::NIL,
                Node::NIL,
                Node::NIL,
                Node::NIL,
            ),
            SyntaxKind::JsDocCallbackTag => {
                let any = self.factory.new_keyword_type_node(SyntaxKind::AnyKeyword);
                self.factory
                    .new_function_type_node(NodeList::NIL, NodeList::NIL, any)
            }
            kind => panic!("Unexpected kind Kind{kind:?}"),
        };

        if tag.kind() != SyntaxKind::JsDocCallbackTag {
            let type_parameters =
                self.gather_type_parameters(js_doc, false /*typedefOrCallback*/);
            signature.set_type_parameter_list(type_parameters);
        }
        let mut parameters: Vec<Node> = Vec::new();
        for (pi, param) in js_signature.parameters().iter().enumerate() {
            let mut parameter = Node::NIL;
            if param.kind() == SyntaxKind::JsDocThisTag {
                let this_ident = self.factory.new_identifier("this");
                set_node_loc(this_ident, param.loc());
                set_node_flags(this_ident, self.context_flags | NodeFlags::REPARSED);
                parameter = self.factory.new_parameter_declaration(
                    ModifierList::NIL,
                    Node::NIL,
                    this_ident,
                    Node::NIL,
                    Node::NIL,
                    Node::NIL,
                );
                if param.type_expression().is_some() {
                    let t = self.add_deep_clone_reparse(param.type_expression().type_());
                    parameter.set_type(t);
                }
            } else if param.kind() == SyntaxKind::JsDocParameterTag
                || param.kind() == SyntaxKind::JsDocPropertyTag
            {
                // Skip sub-property parameters (e.g., @param x.y) - these have QualifiedNames
                // and describe properties of a parent parameter, not standalone parameters.
                if is_qualified_name(param.name()) {
                    continue;
                }
                let mut dot_dot_dot_token = Node::NIL;
                let mut param_type = Node::NIL;

                let type_expression = param.type_expression();
                if type_expression.is_some() {
                    if type_expression.type_().kind() == SyntaxKind::JsDocVariadicType {
                        dot_dot_dot_token = self.factory.new_token(SyntaxKind::DotDotDotToken);
                        set_node_loc(dot_dot_dot_token, param.loc());
                        set_node_flags(dot_dot_dot_token, self.context_flags | NodeFlags::REPARSED);

                        let variadic_type = type_expression.type_();
                        param_type = self.reparse_js_doc_type_literal(variadic_type.type_());
                    } else {
                        param_type = self.reparse_js_doc_type_literal(type_expression.type_());
                    }
                }
                let mut name = param.name();
                if is_identifier(name) && !is_valid_identifier(name.text()) {
                    // drop invalid chars for _, if empty, write _0, etc., so we have a valid param name to emit later
                    let mut result = String::new();
                    for (i, ch) in name.text().char_indices() {
                        if i == 0 {
                            if !is_identifier_start(ch) {
                                result.push('_');
                            } else {
                                result.push(ch);
                            }
                            continue;
                        } else if !is_identifier_part(ch) {
                            result.push('_');
                        } else {
                            result.push(ch);
                        }
                    }
                    if result.is_empty() {
                        result.push('_');
                        result.push_str(&pi.to_string());
                    }
                    let ident = self.factory.new_identifier(result);
                    name = self.add_transformed_reparse(ident, name);
                } else {
                    name = self.add_deep_clone_reparse(name);
                }
                let question = self.make_question_if_optional(param);
                parameter = self.factory.new_parameter_declaration(
                    ModifierList::NIL,
                    dot_dot_dot_token,
                    name,
                    question,
                    param_type,
                    Node::NIL,
                );
            }
            self.finish_reparsed_node(parameter, param);
            parameters.push(parameter);
            self.reparse_js_doc_comment(parameter, param);
        }
        let parameter_list = self.new_node_list(js_signature.parameter_list().loc(), &parameters);
        signature.set_parameter_list(parameter_list);

        if js_signature.type_().is_some() && js_signature.type_().type_expression().is_some() {
            let t = self.add_deep_clone_reparse(js_signature.type_().type_expression().type_());
            signature.set_type(t);
        }
        let loc = if tag.kind() == SyntaxKind::JsDocOverloadTag {
            tag.tag_name()
        } else {
            js_signature
        };
        self.finish_reparsed_node(signature, loc);
        signature
    }

    // Go: parser/reparser.go:246 reparseJSDocTypeLiteral
    fn reparse_js_doc_type_literal(&mut self, t: Node) -> Node {
        if t.is_nil() {
            return Node::NIL;
        }
        if t.kind() == SyntaxKind::JsDocTypeLiteral {
            let js_type_literal = t;
            let is_array_type = js_type_literal.is_array_type();
            let mut properties: Vec<Node> = Vec::new();
            for prop in js_type_literal.js_doc_property_tags() {
                if prop.kind() != SyntaxKind::JsDocPropertyTag
                    && prop.kind() != SyntaxKind::JsDocParameterTag
                {
                    continue;
                }
                let mut name = prop.name();
                if name.kind() == SyntaxKind::QualifiedName {
                    name = name.right();
                }
                if is_identifier(name) && !is_valid_identifier(name.text()) {
                    let literal = self
                        .factory
                        .new_string_literal(name.text(), TokenFlags::NONE);
                    name = self.add_transformed_reparse(literal, name);
                } else {
                    name = self.add_deep_clone_reparse(name);
                }
                let question = self.make_question_if_optional(prop);
                let property = self.factory.new_property_signature_declaration(
                    ModifierList::NIL,
                    name,
                    question,
                    Node::NIL,
                    Node::NIL,
                );
                if prop.type_expression().is_some() {
                    let property_type =
                        self.reparse_js_doc_type_literal(prop.type_expression().type_());
                    property.set_type(property_type);
                }
                self.finish_reparsed_node(property, prop);
                properties.push(property);
                self.reparse_js_doc_comment(property, prop);
            }
            let members = self.new_node_list(js_type_literal.loc(), &properties);
            let mut t = self.factory.new_type_literal_node(members);
            if is_array_type {
                self.finish_reparsed_node(t, js_type_literal);
                t = self.factory.new_array_type_node(t);
            }
            self.finish_reparsed_node(t, js_type_literal);
            return t;
        }
        self.add_deep_clone_reparse(t)
    }

    // Go: parser/reparser.go:287 reparseJSDocComment
    fn reparse_js_doc_comment(&mut self, node: Node, tag: Node) {
        let comment = tag.comment_list();
        if comment.is_some() {
            let nodes: Vec<Node> = comment
                .nodes()
                .iter()
                .map(|n| self.factory.deep_clone_reparse(n))
                .collect();
            let new_comment = self.factory.new_node_list_with_loc(&nodes, comment.loc());
            let prop_js_doc = self.factory.new_js_doc(new_comment, NodeList::NIL);
            self.finish_reparsed_node(prop_js_doc, tag);
            set_node_parent(prop_js_doc, node);
            self.jsdoc_infos.push(JsDocInfo {
                parent: node,
                js_docs: self.factory.new_node_slice(&[prop_js_doc]),
            });
            set_node_flags(node, node.flags() | NodeFlags::HAS_JS_DOC);
        }
    }

    // Go: parser/reparser.go:299 gatherTypeParameters
    fn gather_type_parameters(&mut self, j: Node, typedef_or_callback: bool) -> NodeList {
        let mut type_parameters: Vec<Node> = Vec::new();
        let mut pos = -1;
        let mut end_pos = -1;
        let mut first_template = true;
        for tag in j.tags().nodes().iter() {
            // When a JSDoc comment contains an `@typedef` or `@callback` tag, `@template` type parameter
            // declarations apply to the type being defined.
            if !typedef_or_callback && (is_js_doc_typedef_tag(tag) || is_js_doc_callback_tag(tag)) {
                return NodeList::NIL;
            }
            if !is_js_doc_template_tag(tag) {
                continue;
            }
            if first_template {
                pos = tag.pos();
                first_template = false;
            }
            end_pos = tag.end();
            let constraint = tag.constraint();
            let mut first_type_parameter = true;
            for tp in tag.type_parameters().iter() {
                let reparse;
                if constraint.is_some() && first_type_parameter {
                    let modifiers = self.factory.deep_clone_reparse_modifiers(tp.modifiers());
                    let checked = self.check_non_identifier_name(tp.name());
                    let name = self.add_deep_clone_reparse(checked);
                    let constraint_type = self.add_deep_clone_reparse(constraint.type_());
                    let default_type = self.add_deep_clone_reparse(tp.default_type());
                    reparse = self.factory.new_type_parameter_declaration(
                        modifiers,
                        name,
                        constraint_type,
                        Node::NIL, // expression
                        default_type,
                    );
                    self.finish_reparsed_node(reparse, tp);
                } else {
                    reparse = self.add_deep_clone_reparse(tp);
                }
                type_parameters.push(reparse);
                first_type_parameter = false;
            }
        }
        if type_parameters.is_empty() {
            NodeList::NIL
        } else {
            self.new_node_list(TextRange::new(pos, end_pos), &type_parameters)
        }
    }

    // Go: parser/reparser.go:348 reparseHosted
    fn reparse_hosted(&mut self, tag: Node, parent: Node, js_doc: Node) {
        let mut parent = parent;
        match tag.kind() {
            SyntaxKind::JsDocTypeTag => {
                match parent.kind() {
                    SyntaxKind::VariableStatement => {
                        if parent.declaration_list().is_some() {
                            for declaration in
                                parent.declaration_list().declarations().nodes().iter()
                            {
                                if declaration.type_().is_nil() && tag.type_expression().is_some() {
                                    let t =
                                        self.add_deep_clone_reparse(tag.type_expression().type_());
                                    declaration.set_type(t);
                                    self.finish_mutated_node(declaration);
                                    return;
                                }
                            }
                        }
                    }
                    SyntaxKind::VariableDeclaration
                    | SyntaxKind::ExportAssignment
                    | SyntaxKind::PropertyDeclaration
                    | SyntaxKind::PropertyAssignment
                    | SyntaxKind::ShorthandPropertyAssignment
                    | SyntaxKind::GetAccessor => {
                        if parent.type_().is_nil() && tag.type_expression().is_some() {
                            let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                            parent.set_type(t);
                            self.finish_mutated_node(parent);
                            return;
                        }
                    }
                    SyntaxKind::Parameter => {
                        if parent.type_().is_nil() && tag.type_expression().is_some() {
                            let t = self.reparse_js_doc_type_literal(tag.type_expression().type_());
                            parent.set_type(t);
                            self.finish_mutated_node(parent);
                            return;
                        }
                    }
                    SyntaxKind::ExpressionStatement => {
                        if parent.expression().kind() == SyntaxKind::BinaryExpression {
                            let bin = parent.expression();
                            let kind = get_assignment_declaration_kind(bin);
                            if kind != JSDeclarationKind::NONE && tag.type_expression().is_some() {
                                let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                                bin.set_type(t);
                                self.finish_mutated_node(bin);
                                return;
                            }
                        }
                    }
                    SyntaxKind::ReturnStatement | SyntaxKind::ParenthesizedExpression => {
                        if parent.expression().is_some() && tag.type_expression().is_some() {
                            let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                            let cast = self.make_new_cast(
                                t,
                                parent.expression(),
                                true, /*isAssertion*/
                            );
                            parent.set_expression(cast);
                            self.finish_mutated_node(parent);
                            return;
                        }
                    }
                    _ => {}
                }
                let fun = get_function_like_host(parent);
                if fun.is_some() {
                    let no_typed_params =
                        fun.parameters().iter().all(|param| param.type_().is_nil());
                    if fun.type_parameter_list().is_nil()
                        && fun.type_().is_nil()
                        && no_typed_params
                        && tag.type_expression().is_some()
                    {
                        let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                        fun.set_full_signature(t);
                        self.finish_mutated_node(fun);
                    }
                }
            }
            SyntaxKind::JsDocSatisfiesTag => match parent.kind() {
                SyntaxKind::VariableStatement => {
                    if parent.declaration_list().is_some() {
                        for declaration in parent.declaration_list().declarations().nodes().iter() {
                            if declaration.initializer().is_some()
                                && tag.type_expression().is_some()
                            {
                                let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                                let cast = self.make_new_cast(
                                    t,
                                    declaration.initializer(),
                                    false, /*isAssertion*/
                                );
                                declaration.set_initializer(cast);
                                self.finish_mutated_node(declaration);
                                break;
                            }
                        }
                    }
                }
                SyntaxKind::VariableDeclaration
                | SyntaxKind::PropertyDeclaration
                | SyntaxKind::PropertyAssignment => {
                    if parent.initializer().is_some() && tag.type_expression().is_some() {
                        let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                        let cast =
                            self.make_new_cast(t, parent.initializer(), false /*isAssertion*/);
                        parent.set_initializer(cast);
                        self.finish_mutated_node(parent);
                    }
                }
                SyntaxKind::ShorthandPropertyAssignment => {
                    let initializer = parent.object_assignment_initializer();
                    if initializer.is_some() && tag.type_expression().is_some() {
                        let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                        let cast = self.make_new_cast(t, initializer, false /*isAssertion*/);
                        parent.set_object_assignment_initializer(cast);
                        self.finish_mutated_node(parent);
                    }
                }
                SyntaxKind::ReturnStatement
                | SyntaxKind::ParenthesizedExpression
                | SyntaxKind::ExportAssignment => {
                    if parent.expression().is_some() && tag.type_expression().is_some() {
                        let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                        let cast =
                            self.make_new_cast(t, parent.expression(), false /*isAssertion*/);
                        parent.set_expression(cast);
                        self.finish_mutated_node(parent);
                    }
                }
                SyntaxKind::ExpressionStatement => {
                    if parent.expression().kind() == SyntaxKind::BinaryExpression {
                        let bin = parent.expression();
                        let kind = get_assignment_declaration_kind(bin);
                        if kind != JSDeclarationKind::NONE && tag.type_expression().is_some() {
                            let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                            let cast =
                                self.make_new_cast(t, bin.right(), false /*isAssertion*/);
                            bin.set_right(cast);
                            self.finish_mutated_node(bin);
                        }
                    }
                }
                _ => {}
            },
            SyntaxKind::JsDocTemplateTag => {
                let fun = get_function_like_host(parent);
                if fun.is_some() {
                    // Go tests the nodes, not the list: `<>` counts as none.
                    if fun.type_parameters().is_empty() && fun.full_signature().is_nil() {
                        let type_parameters =
                            self.gather_type_parameters(js_doc, false /*typedefOrCallback*/);
                        fun.set_type_parameter_list(type_parameters);
                        self.finish_mutated_node(fun);
                    }
                } else if parent.kind() == SyntaxKind::ClassDeclaration
                    || parent.kind() == SyntaxKind::ClassExpression
                {
                    // PORT: Go has one branch per class kind with the same body.
                    if parent.type_parameter_list().is_nil() {
                        let type_parameters =
                            self.gather_type_parameters(js_doc, false /*typedefOrCallback*/);
                        parent.set_type_parameter_list(type_parameters);
                        self.finish_mutated_node(parent);
                    }
                }
            }
            SyntaxKind::JsDocParameterTag => {
                let fun = get_function_like_host(parent);
                if fun.is_some() && fun.full_signature().is_nil() {
                    let parameter_tag = tag;
                    let param = find_matching_parameter(fun, parameter_tag, js_doc);
                    if param.is_some() {
                        if param.type_().is_nil() && parameter_tag.type_expression().is_some() {
                            let t = self.reparse_js_doc_type_literal(
                                parameter_tag.type_expression().type_(),
                            );
                            param.set_type(t);
                        }
                        if param.question_token().is_nil() {
                            let question = self.make_question_if_optional(parameter_tag);
                            if question.is_some() {
                                param.set_question_token(question);
                            }
                        }
                        self.finish_mutated_node(param);
                    }
                }
            }
            SyntaxKind::JsDocThisTag => {
                let fun = get_function_like_host(parent);
                if fun.is_some() {
                    let params = fun.parameters();
                    if params.is_empty()
                        || (params.get(0).name().kind() != SyntaxKind::ThisKeyword
                            && !is_this_identifier(params.get(0).name()))
                    {
                        let this_ident = self.factory.new_identifier("this");
                        let this_param = self.factory.new_parameter_declaration(
                            ModifierList::NIL, /* modifiers */
                            Node::NIL,         /* dotDotDotToken */
                            this_ident,
                            Node::NIL, /* questionToken */
                            Node::NIL, /* type */
                            Node::NIL, /* initializer */
                        );
                        if tag.type_expression().is_some() {
                            let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                            this_param.set_type(t);
                        }
                        self.finish_reparsed_node(this_param, tag.tag_name());

                        let mut new_params: Vec<Node> = Vec::with_capacity(params.len() + 1);
                        new_params.push(this_param);
                        new_params.extend(params.iter());

                        let list = self.new_node_list(fun.parameter_list().loc(), &new_params);
                        fun.set_parameter_list(list);
                        self.finish_mutated_node(fun);
                    }
                }
            }
            SyntaxKind::JsDocReturnTag => {
                let fun = get_function_like_host(parent);
                if fun.is_some()
                    && fun.full_signature().is_nil()
                    && fun.type_().is_nil()
                    && tag.type_expression().is_some()
                {
                    let t = self.add_deep_clone_reparse(tag.type_expression().type_());
                    fun.set_type(t);
                    self.finish_mutated_node(fun);
                }
            }
            SyntaxKind::JsDocReadonlyTag
            | SyntaxKind::JsDocPrivateTag
            | SyntaxKind::JsDocPublicTag
            | SyntaxKind::JsDocProtectedTag
            | SyntaxKind::JsDocOverrideTag => {
                if parent.kind() == SyntaxKind::ExpressionStatement {
                    parent = parent.expression();
                }
                // In object literals these aren't class-like members, so JSDoc modifiers like @override
                // or @readonly aren't real modifiers there; reparsing them produces spurious grammar errors (#4437).
                // PORT: Go returns in the MethodDeclaration, GetAccessor and
                // SetAccessor case and falls through to the shared body otherwise.
                if matches!(
                    parent.kind(),
                    SyntaxKind::MethodDeclaration
                        | SyntaxKind::GetAccessor
                        | SyntaxKind::SetAccessor
                ) && self.parsing_contexts & (1 << (ParsingContext::ObjectLiteralMembers as i32))
                    != 0
                {
                    return;
                }
                match parent.kind() {
                    SyntaxKind::PropertyDeclaration
                    | SyntaxKind::MethodDeclaration
                    | SyntaxKind::Constructor
                    | SyntaxKind::GetAccessor
                    | SyntaxKind::SetAccessor
                    | SyntaxKind::BinaryExpression => {
                        let keyword = match tag.kind() {
                            SyntaxKind::JsDocReadonlyTag => SyntaxKind::ReadonlyKeyword,
                            SyntaxKind::JsDocPrivateTag => SyntaxKind::PrivateKeyword,
                            SyntaxKind::JsDocPublicTag => SyntaxKind::PublicKeyword,
                            SyntaxKind::JsDocProtectedTag => SyntaxKind::ProtectedKeyword,
                            _ => SyntaxKind::OverrideKeyword,
                        };
                        let modifier = self.factory.new_modifier(keyword);
                        set_node_loc(modifier, tag.loc());
                        set_node_flags(modifier, self.context_flags | NodeFlags::REPARSED);
                        let mut nodes = parent.modifier_nodes().to_vec();
                        nodes.push(modifier);
                        let loc = if parent.modifiers().is_nil() {
                            tag.loc()
                        } else {
                            parent.modifiers().loc()
                        };
                        let list = self.new_modifier_list(loc, &nodes);
                        parent.set_modifiers(list);
                        self.finish_mutated_node(parent);
                    }
                    _ => {}
                }
            }
            SyntaxKind::JsDocImplementsTag => {
                let class = get_class_like_data(parent);
                if class.is_some() {
                    let class_name = tag.class_name();

                    let heritage_clauses = class.heritage_clauses();
                    if heritage_clauses.is_some() {
                        let implements_clause = heritage_clauses
                            .nodes()
                            .iter()
                            .find(|node| node.token() == SyntaxKind::ImplementsKeyword)
                            .unwrap_or(Node::NIL);
                        if implements_clause.is_some() {
                            let old_types = implements_clause.types();
                            let mut types = old_types.nodes().to_vec();
                            types.push(self.add_deep_clone_reparse(class_name));
                            let list = self.factory.new_node_list_with_loc(&types, old_types.loc());
                            implements_clause.set_types(list);
                            self.finish_mutated_node(implements_clause);
                            return;
                        }
                    }
                    let clone = self.add_deep_clone_reparse(class_name);
                    let types_list = self.new_node_list(class_name.loc(), &[clone]);

                    let heritage_clause = self
                        .factory
                        .new_heritage_clause(SyntaxKind::ImplementsKeyword, types_list);
                    self.finish_reparsed_node(heritage_clause, class_name);

                    let new_heritage_clauses = if heritage_clauses.is_nil() {
                        self.new_node_list(class_name.loc(), &[heritage_clause])
                    } else {
                        let mut clauses = heritage_clauses.nodes().to_vec();
                        clauses.push(heritage_clause);
                        self.factory
                            .new_node_list_with_loc(&clauses, heritage_clauses.loc())
                    };
                    class.set_heritage_clauses(new_heritage_clauses);
                    self.finish_mutated_node(parent);
                }
            }
            SyntaxKind::JsDocAugmentsTag => {
                let class = get_class_like_data(parent);
                if class.is_some() && class.heritage_clauses().is_some() {
                    let extends_clause = class
                        .heritage_clauses()
                        .nodes()
                        .iter()
                        .find(|node| node.token() == SyntaxKind::ExtendsKeyword)
                        .unwrap_or(Node::NIL);
                    if extends_clause.is_some() && extends_clause.types().nodes().len() == 1 {
                        let target = extends_clause.types().nodes().get(0);
                        let source = tag.class_name();
                        if target.type_argument_list().is_nil()
                            && source.type_argument_list().is_some()
                            && target.expression().kind() != SyntaxKind::NullKeyword
                            && (!is_entity_name_expression(target.expression())
                                || is_same_entity_name(target.expression(), source.type_name()))
                        {
                            self.set_reparsed_type_arguments(target, source.type_argument_list());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Go: parser/reparser.go:623 setReparsedTypeArguments
    fn set_reparsed_type_arguments(&mut self, target: Node, source: NodeList) {
        let mut type_arguments: Vec<Node> = Vec::with_capacity(source.nodes().len());
        for type_argument in source.nodes().iter() {
            type_arguments.push(self.add_deep_clone_reparse(type_argument));
        }
        let list = self.new_node_list(source.loc(), &type_arguments);
        target.set_type_argument_list(list);
        self.finish_mutated_node(target);
    }

    // Go: parser/reparser.go:632 makeQuestionIfOptional
    fn make_question_if_optional(&mut self, parameter: Node) -> Node {
        let mut question_token = Node::NIL;
        if parameter.is_bracketed()
            || parameter.type_expression().is_some()
                && parameter.type_expression().type_().kind() == SyntaxKind::JsDocOptionalType
        {
            question_token = self.factory.new_token(SyntaxKind::QuestionToken);
            set_node_loc(question_token, parameter.loc());
            set_node_flags(question_token, self.context_flags | NodeFlags::REPARSED);
        }
        question_token
    }

    // Go: parser/reparser.go:695 makeNewCast
    fn make_new_cast(&mut self, t: Node, e: Node, is_assertion: bool) -> Node {
        let assert = if is_assertion {
            self.factory.new_as_expression(e, t)
        } else {
            self.factory.new_satisfies_expression(e, t)
        };
        self.finish_node_with_end(assert, e.pos(), e.end());
        assert
    }

    // Go: parser/reparser.go:717 createExportModifier
    fn create_export_modifier(&mut self, location_node: Node) -> ModifierList {
        let export_modifier = self.factory.new_modifier(SyntaxKind::ExportKeyword);
        set_node_loc(export_modifier, location_node.loc());
        set_node_flags(export_modifier, self.context_flags | NodeFlags::REPARSED);
        self.new_modifier_list(location_node.loc(), &[export_modifier])
    }

    // Go: parser/reparser.go:728 getInnermostNameOfJSDocNamespace
    /// Returns the innermost identifier from a JSDoc namespace chain
    /// (ModuleDeclaration). For a simple identifier, it returns the identifier
    /// itself. For "A.B.C", it returns the identifier "C".
    fn get_innermost_name_of_js_doc_namespace(&self, full_name: Node) -> Node {
        let mut full_name = full_name;
        if full_name.is_nil() {
            return Node::NIL;
        }
        while full_name.kind() == SyntaxKind::ModuleDeclaration {
            let body = full_name.body();
            if body.is_nil() {
                return full_name.name();
            }
            full_name = body;
        }
        full_name
    }

    // Go: parser/reparser.go:750 wrapInJSDocNamespace
    /// Wraps a statement (typically a type alias) in namespace declarations
    /// for a JSDoc dotted name. For name "A.B.C" and a type alias for C, this
    /// makes `namespace A { namespace B { type C = ... } }`. If the name is a
    /// simple identifier (not a ModuleDeclaration), it returns the statement.
    fn wrap_in_js_doc_namespace(&mut self, full_name: Node, statement: Node, nested: bool) -> Node {
        if full_name.is_nil() || !is_module_declaration(full_name) {
            return statement;
        }
        // Recursively wrap from outermost to innermost. Inner namespaces always get an export modifier
        // so members are accessible via dotted access from outside. The outermost namespace is treated as
        // exported only in module files via IsImplicitlyExportedJSDocDeclaration (in the binder), so it
        // does not get an explicit export modifier here.
        let wrapped =
            self.wrap_in_js_doc_namespace(full_name.body(), statement, true /*nested*/);
        let statements = self.new_node_list(full_name.loc(), &[wrapped]);
        let block = self.factory.new_module_block(statements);
        self.finish_reparsed_node(block, full_name);
        let modifiers = if nested {
            self.create_export_modifier(full_name)
        } else {
            ModifierList::NIL
        };
        let name = self.add_deep_clone_reparse(full_name.name());
        let result = self.factory.new_module_declaration(
            modifiers,
            SyntaxKind::NamespaceKeyword,
            name,
            Node::NIL,
            block,
        );
        self.finish_reparsed_node(result, full_name);
        self.reparsed_clones.push(result);
        result
    }
}

// Go: parser/reparser.go:612 isSameEntityName
/// True when an entity name expression, such as a.b, spells the same name as
/// an entity name.
fn is_same_entity_name(expression: Node, name: Node) -> bool {
    if is_identifier(expression) && is_identifier(name) {
        return expression.text() == name.text();
    }
    is_property_access_expression(expression)
        && is_qualified_name(name)
        && expression.name().text() == name.right().text()
        && is_same_entity_name(expression.expression(), name.left())
}

// Go: parser/reparser.go:642 findMatchingParameter
// PORT: returns the parameter node, or nil for Go `(nil, false)`.
fn find_matching_parameter(fun: Node, parameter_tag: Node, js_doc: Node) -> Node {
    let mut tag_index: i64 = -1;
    let mut param_count: i64 = -1;
    for tag in js_doc.tags().nodes().iter() {
        if tag.kind() == SyntaxKind::JsDocParameterTag {
            param_count += 1;
            if tag == parameter_tag {
                tag_index = param_count;
                break;
            }
        }
    }
    for (parameter_index, parameter) in fun.parameters().iter().enumerate() {
        let parameter_index = parameter_index as i64;
        if parameter.name().kind() == SyntaxKind::Identifier {
            if parameter_tag.name().kind() == SyntaxKind::Identifier
                && ((parameter.name().text() == parameter_tag.name().text())
                    || (parameter_index == tag_index && parameter_tag.name().text().is_empty()))
            {
                return parameter;
            }
        } else if parameter_index == tag_index {
            return parameter;
        }
    }
    Node::NIL
}

// Go: parser/reparser.go:667 skipSatisfiesExpressions
fn skip_satisfies_expressions(node: Node) -> Node {
    let mut node = node;
    while node.is_some() && node.kind() == SyntaxKind::SatisfiesExpression {
        node = node.expression();
    }
    node
}

// Go: parser/reparser.go:674 getFunctionLikeHost
fn get_function_like_host(host: Node) -> Node {
    let mut fun = host;
    match host.kind() {
        SyntaxKind::VariableStatement => {
            let nodes = host.declaration_list().declarations().nodes();
            if !nodes.is_empty() {
                fun = nodes.get(0).initializer();
            }
        }
        SyntaxKind::PropertyAssignment | SyntaxKind::PropertyDeclaration => {
            fun = host.initializer();
        }
        SyntaxKind::ExportAssignment | SyntaxKind::ReturnStatement => {
            fun = host.expression();
        }
        SyntaxKind::ExpressionStatement => {
            fun = get_right_most_assigned_expression(host.expression());
        }
        _ => {}
    }
    fun = skip_satisfies_expressions(fun);
    if is_function_like(fun) {
        return fun;
    }
    Node::NIL
}

// Go: parser/reparser.go:706 getClassLikeData
// PORT: Go returns the `*ClassLikeBase` data. Here the class node (or nil);
// callers read and write its fields through the node.
fn get_class_like_data(parent: Node) -> Node {
    match parent.kind() {
        SyntaxKind::ClassDeclaration | SyntaxKind::ClassExpression => parent,
        _ => Node::NIL,
    }
}
