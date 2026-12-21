//! Go `binder/binder.go` lines 911-1816 (bindFunctionExpression .. bindIterativeStatement).

use super::*;
use crate::prelude::*;
use goport_cell::known;

impl Binder<'_> {
    /// The test of Go `bindFunctionExpression`, `bindPropertyOrMethodOrAccessor`
    /// and `bindFunctionDeclaration` for an async function.
    fn note_async_function(&mut self, node: Node) {
        if !self.info.is_declaration_file
            && !node.flags().intersects(NodeFlags::AMBIENT)
            && is_async_function(node)
        {
            self.emit_flags |= NodeFlags::HAS_ASYNC_FUNCTIONS;
        }
    }

    // Go: binder/binder.go:924 bindFunctionExpression
    pub(super) fn bind_function_expression(&mut self, node: Node) {
        self.note_async_function(node);
        node.set_flow_node(self.current_flow);
        let mut binding_name = Name::from(INTERNAL_SYMBOL_NAME_FUNCTION);
        if is_function_expression(node) && node.name().is_some() {
            self.check_strict_mode_function_name(node);
            binding_name = node.name().text_name();
        }
        self.bind_anonymous_declaration(node, SymbolFlags::FUNCTION, binding_name);
    }

    // Go: binder/binder.go:937 bindCallExpression
    pub(super) fn bind_call_expression(&mut self, node: Node) {
        // We're only inspecting call expressions to detect CommonJS modules, so we can skip
        // this check if we've already seen the module indicator
        if !self.seen_common_js_module_indicator
            && is_require_call(node, false /*requireStringLiteralLikeArgument*/)
        {
            self.set_common_js_module_indicator();
        }
    }

    // Go: binder/binder.go:948 setCommonJSModuleIndicator
    /// Reports whether the file is a CommonJS module, which the parser has
    /// already determined. The file symbol is created at the first CommonJS
    /// construct in the walk, rather than up front, to preserve symbol
    /// creation order.
    fn set_common_js_module_indicator(&mut self) -> bool {
        let external_module_indicator = self.info.external_module_indicator;
        if self.info.common_js_module_indicator.is_nil() {
            go_assert!(
                external_module_indicator.is_some() && external_module_indicator != self.file,
                "parser missed a CommonJS module indicator"
            );
            return false;
        }
        if !self.seen_common_js_module_indicator {
            self.seen_common_js_module_indicator = true;
            if external_module_indicator.is_nil() {
                self.bind_source_file_as_external_module();
            }
        }
        true
    }

    // Go: binder/binder.go:968 bindClassLikeDeclaration
    pub(super) fn bind_class_like_declaration(&mut self, node: Node) {
        if !node.flags().intersects(NodeFlags::AMBIENT) {
            self.check_strict_mode_eval_or_arguments(node, node.name());
        }
        if is_class_declaration(node) {
            self.bind_block_scoped_declaration(
                node,
                SymbolFlags::CLASS,
                SymbolFlags::CLASS_EXCLUDES,
            );
        } else {
            let name = match node.name() {
                Node::NIL => Name::from(INTERNAL_SYMBOL_NAME_CLASS),
                name => name.text_name(),
            };
            self.bind_anonymous_declaration(node, SymbolFlags::CLASS, name);
        }
        let symbol = node.symbol();
        // TypeScript 1.0 spec (April 2014): 8.4
        // Every class automatically contains a static property member named 'prototype', the
        // type of which is an instantiation of the class type with type Any supplied as a type
        // argument for each type parameter. It is an error to explicitly declare a static
        // property member with the name 'prototype'.
        //
        // Note: we check for this here because this class may be merging into a module.  The
        // module might have an exported variable called 'prototype'.  We can't allow that as
        // that would clash with the built-in 'prototype' for the class.
        let prototype_symbol = self.new_symbol(
            SymbolFlags::PROPERTY | SymbolFlags::PROTOTYPE,
            Name(known!("prototype")),
        );
        let exports = get_exports(&self.heap, symbol);
        let symbol_export = exports.get(prototype_symbol.name());
        if symbol_export.is_some() {
            self.error_on_node(
                symbol_export.declarations()[0],
                diag::Duplicate_identifier_0,
                args![symbol_name(prototype_symbol)],
            );
        }
        exports.set(&self.heap, prototype_symbol.name(), prototype_symbol);
        prototype_symbol.set_parent(symbol);
    }

    // Go: binder/binder.go:1002 bindPropertyOrMethodOrAccessor
    pub(super) fn bind_property_or_method_or_accessor(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) {
        self.note_async_function(node);
        if self.current_flow.is_some()
            && is_object_literal_or_class_expression_method_or_accessor(node)
        {
            node.set_flow_node(self.current_flow);
        }
        if has_dynamic_name(node) {
            self.bind_anonymous_declaration(node, symbol_flags, INTERNAL_SYMBOL_NAME_COMPUTED);
        } else {
            self.declare_symbol_and_add_to_symbol_table(node, symbol_flags, symbol_excludes);
        }
    }

    // Go: binder/binder.go:1016 bindFunctionOrConstructorType
    pub(super) fn bind_function_or_constructor_type(&mut self, node: Node) {
        // For a given function symbol "<...>(...) => T" we want to generate a symbol identical
        // to the one we would get for: { <...>(...): T }
        //
        // We do that by making an anonymous type literal symbol, and then setting the function
        // symbol as its sole member. To the rest of the system, this symbol will be indistinguishable
        // from an actual type literal symbol you would have gotten had you used the long form.
        let name = self.get_declaration_name(node);
        let symbol = self.new_symbol(SymbolFlags::SIGNATURE, name);
        self.add_declaration_to_symbol(symbol, node, SymbolFlags::SIGNATURE);
        let type_literal_symbol =
            self.new_symbol(SymbolFlags::TYPE_LITERAL, INTERNAL_SYMBOL_NAME_TYPE);
        self.add_declaration_to_symbol(type_literal_symbol, node, SymbolFlags::TYPE_LITERAL);
        let members = SymbolTable::new(&self.heap);
        members.set(&self.heap, name, symbol);
        type_literal_symbol.set_members(&self.heap, members);
    }

    // Go: binder/binder.go:1031 addLateBoundAssignmentDeclarationToSymbol
    fn add_late_bound_assignment_declaration_to_symbol(&mut self, node: Node, symbol: SymbolId) {
        let exports = get_exports(&self.heap, symbol);
        let mut assignment_symbol = exports.get(INTERNAL_SYMBOL_NAME_ASSIGNMENT_DECLARATION);
        if assignment_symbol.is_nil() {
            assignment_symbol = self.new_symbol(
                SymbolFlags::NONE,
                INTERNAL_SYMBOL_NAME_ASSIGNMENT_DECLARATION,
            );
            exports.set(
                &self.heap,
                INTERNAL_SYMBOL_NAME_ASSIGNMENT_DECLARATION,
                assignment_symbol,
            );
        }
        assignment_symbol.set_declarations(assignment_symbol.declarations().push(&self.heap, node));
    }

    // Go: binder/binder.go:1041 bindModuleExportsAssignment
    pub(super) fn bind_module_exports_assignment(&mut self, node: Node) {
        if self.set_common_js_module_indicator() {
            let flags = if expression_is_alias(node.right()) {
                SymbolFlags::ALIAS
            } else {
                SymbolFlags::PROPERTY
            };
            let file_symbol = self.file.symbol();
            let symbol = self.declare_symbol(
                get_exports(&self.heap, file_symbol),
                file_symbol,
                node,
                flags,
                SymbolFlags::NONE,
            );
            set_value_declaration(&self.heap, symbol, node);
        }
    }

    // Go: binder/binder.go:1050 bindExpandoPropertyAssignment
    pub(super) fn bind_expando_property_assignment(&mut self, node: Node) {
        self.expando_assignments.push(ExpandoAssignmentInfo {
            node,
            container: self.container,
            block_scope_container: self.block_scope_container,
        });
    }

    // Go: binder/binder.go:1058 bindDeferredExpandoAssignments
    pub(super) fn bind_deferred_expando_assignments(&mut self) {
        for info in std::mem::take(&mut self.expando_assignments) {
            self.container = info.container;
            self.block_scope_container = info.block_scope_container;
            self.bind_deferred_expando_assignment(info.node);
        }
    }

    // Go: binder/binder.go:1069 bindCommonJSTypeExports
    // If the given module symbol has an export= symbol, promote exports with a type or namespace meaning
    // from the module symbol onto the export= symbol and, if any such exports exist, mark the export=
    // symbol as a namespace module.
    fn bind_common_js_type_exports(&self, module_symbol: SymbolId) {
        let module_exports = module_symbol.exports();
        let export_equals = module_exports.get(INTERNAL_SYMBOL_NAME_EXPORT_EQUALS);
        if export_equals.is_some() {
            for symbol in module_exports.values() {
                if symbol.name() != INTERNAL_SYMBOL_NAME_EXPORT_EQUALS
                    && symbol
                        .flags()
                        .intersects(SymbolFlags::TYPE | SymbolFlags::NAMESPACE)
                {
                    let exports = get_exports(&self.heap, export_equals);
                    exports.set(&self.heap, symbol.name(), symbol);
                    export_equals.add_flags(SymbolFlags::NAMESPACE_MODULE);
                }
            }
        }
    }

    // Go: binder/binder.go:1081 bindDeferredExpandoAssignment
    fn bind_deferred_expando_assignment(&mut self, node: Node) {
        let parent = get_parent_of_property_assignment(node);
        let symbol = get_initializer_symbol(self.lookup_entity(parent, self.block_scope_container));
        if symbol.is_some() {
            self.file_bind.has_expando_assignments = true;
            if has_dynamic_name(node) {
                self.bind_anonymous_declaration(
                    node,
                    SymbolFlags::PROPERTY | SymbolFlags::ASSIGNMENT,
                    INTERNAL_SYMBOL_NAME_COMPUTED,
                );
                self.add_late_bound_assignment_declaration_to_symbol(node, symbol);
            } else {
                // We declare expandos only when there are no non-expando declarations for that name.
                let exports = get_exports(&self.heap, symbol);
                let existing = exports.get(self.get_declaration_name(node));
                if existing.is_nil() || existing.flags().intersects(SymbolFlags::ASSIGNMENT) {
                    self.declare_symbol(
                        exports,
                        symbol,
                        node,
                        SymbolFlags::PROPERTY | SymbolFlags::ASSIGNMENT,
                        SymbolFlags::PROPERTY_EXCLUDES,
                    );
                }
            }
        }
    }

    // Go: binder/binder.go:1108 bindExportsOrObjectDefineProperty
    pub(super) fn bind_exports_or_object_define_property(&mut self, node: Node) {
        if self.set_common_js_module_indicator() {
            let flags = if is_binary_expression(node) && expression_is_alias(node.right()) {
                SymbolFlags::ALIAS
            } else {
                SymbolFlags::FUNCTION_SCOPED_VARIABLE
            };
            let file_symbol = self.file.symbol();
            self.declare_symbol(
                get_exports(&self.heap, file_symbol),
                file_symbol,
                node,
                flags,
                SymbolFlags::FUNCTION_SCOPED_VARIABLE_EXCLUDES,
            );
        }
    }
}

// Go: binder/binder.go:1098 getParentOfPropertyAssignment
fn get_parent_of_property_assignment(node: Node) -> Node {
    match node.kind() {
        SyntaxKind::BinaryExpression => node.left().expression(),
        SyntaxKind::CallExpression => node.arguments().get(0),
        _ => panic!("Unhandled case in getParentOfPropertyAssignment"),
    }
}

// Go: binder/binder.go:1116 getInitializerSymbol
fn get_initializer_symbol(symbol: SymbolId) -> SymbolId {
    let declaration = symbol.value_declaration();
    if declaration.is_nil() {
        return SymbolId::NIL;
    }
    // For an assignment 'fn.xxx = ...', where 'fn' is a previously declared function or a previously
    // declared const variable initialized with a function expression or arrow function, we add expando
    // property declarations to the function's symbol. This also applies to class expressions in JS files,
    // and empty object literals in JS files when the declaration doesn't have a type annotation.
    let in_js_file = is_in_js_file(declaration);
    let initializer = match declaration.kind() {
        SyntaxKind::FunctionDeclaration => return symbol,
        SyntaxKind::ClassDeclaration if in_js_file => return symbol,
        SyntaxKind::VariableDeclaration
            if in_js_file || declaration.parent().flags().intersects(NodeFlags::CONST) =>
        {
            declaration.initializer()
        }
        SyntaxKind::BinaryExpression if in_js_file => declaration.right(),
        _ => return SymbolId::NIL,
    };
    if is_expando_initializer(declaration, initializer) {
        return initializer.symbol();
    }
    SymbolId::NIL
}

impl Binder<'_> {
    // Go: binder/binder.go:1143 bindThisPropertyAssignment
    pub(super) fn bind_this_property_assignment(&mut self, node: Node) {
        if !is_in_js_file(node) {
            return;
        }
        let left = node.left();
        if is_property_access_expression(left) && is_private_identifier(left.name())
            || self.this_container.is_nil()
        {
            return;
        }
        let (class_symbol, symbol_table) = self.get_this_class_and_symbol_table();
        if symbol_table.is_some() {
            if has_dynamic_name(node) {
                self.declare_symbol_ex(
                    symbol_table,
                    class_symbol,
                    node,
                    SymbolFlags::PROPERTY,
                    SymbolFlags::NONE,
                    true, /*isReplaceableByMethod*/
                    true, /*isComputedName*/
                );
                self.add_late_bound_assignment_declaration_to_symbol(node, class_symbol);
            } else {
                self.declare_symbol_ex(
                    symbol_table,
                    class_symbol,
                    node,
                    SymbolFlags::PROPERTY | SymbolFlags::ASSIGNMENT,
                    SymbolFlags::NONE,
                    true,  /*isReplaceableByMethod*/
                    false, /*isComputedName*/
                );
            }
        } else if self.this_container.kind() != SyntaxKind::FunctionDeclaration
            && self.this_container.kind() != SyntaxKind::FunctionExpression
        {
            // !!! constructor functions
            panic!(
                "Unhandled case in bindThisPropertyAssignment: Kind{:?}",
                self.this_container.kind()
            );
        }
    }

    // Go: binder/binder.go:1165 getThisClassAndSymbolTable
    fn get_this_class_and_symbol_table(&self) -> (SymbolId, SymbolTable) {
        let this_container = self.this_container;
        match this_container.kind() {
            SyntaxKind::Constructor
            | SyntaxKind::PropertyDeclaration
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::GetAccessor
            | SyntaxKind::SetAccessor
            | SyntaxKind::ClassStaticBlockDeclaration => {
                // this.property assignment in class member -- bind to the containing class
                let class_symbol = this_container.parent().symbol();
                let symbol_table = if is_static(this_container) {
                    get_exports(&self.heap, class_symbol)
                } else {
                    get_members(&self.heap, class_symbol)
                };
                (class_symbol, symbol_table)
            }
            // !!! constructor functions
            _ => (SymbolId::NIL, SymbolTable::NIL),
        }
    }

    // Go: binder/binder.go:1184 bindEnumDeclaration
    pub(super) fn bind_enum_declaration(&mut self, node: Node) {
        let (flags, excludes) = if is_enum_const(node) {
            (SymbolFlags::CONST_ENUM, SymbolFlags::CONST_ENUM_EXCLUDES)
        } else {
            (
                SymbolFlags::REGULAR_ENUM,
                SymbolFlags::REGULAR_ENUM_EXCLUDES,
            )
        };
        self.bind_block_scoped_declaration(node, flags, excludes);
    }

    // Go: binder/binder.go:1192 bindVariableDeclarationOrBindingElement
    pub(super) fn bind_variable_declaration_or_binding_element(&mut self, node: Node) {
        let name = node.name();
        self.check_strict_mode_eval_or_arguments(node, name);
        if name.is_some() && !is_binding_pattern(name) {
            if is_variable_declaration_initialized_to_require(node) {
                self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::ALIAS,
                    SymbolFlags::ALIAS_EXCLUDES,
                );
            } else if is_block_or_catch_scoped(node) {
                self.bind_block_scoped_declaration(
                    node,
                    SymbolFlags::BLOCK_SCOPED_VARIABLE,
                    SymbolFlags::BLOCK_SCOPED_VARIABLE_EXCLUDES,
                );
            } else if is_part_of_parameter_declaration(node) {
                // It is safe to walk up parent chain to find whether the node is a destructuring parameter declaration
                // because its parent chain has already been set up, since parents are set before descending into children.
                //
                // If node is a binding element in parameter declaration, we need to use ParameterExcludes.
                // Using ParameterExcludes flag allows the compiler to report an error on duplicate identifiers in Parameter Declaration
                // For example:
                //      function foo([a,a]) {} // Duplicate Identifier error
                //      function bar(a,a) {}   // Duplicate Identifier error, parameter declaration in this case is handled in bindParameter
                //                             // which correctly set excluded symbols
                self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::FUNCTION_SCOPED_VARIABLE,
                    SymbolFlags::PARAMETER_EXCLUDES,
                );
            } else {
                self.declare_symbol_and_add_to_symbol_table(
                    node,
                    SymbolFlags::FUNCTION_SCOPED_VARIABLE,
                    SymbolFlags::FUNCTION_SCOPED_VARIABLE_EXCLUDES,
                );
            }
        }
    }

    // Go: binder/binder.go:1217 bindParameter
    pub(super) fn bind_parameter(&mut self, node: Node) {
        let name = node.name();
        let parent = node.parent();
        if !node.flags().intersects(NodeFlags::AMBIENT) {
            // It is a SyntaxError if the identifier eval or arguments appears within a FormalParameterList of a
            // strict mode FunctionLikeDeclaration or FunctionExpression(13.1)
            self.check_strict_mode_eval_or_arguments(node, name);
        }
        if is_binding_pattern(name) {
            // Go gives -1 when the node is in no list.
            let index = parent
                .parameters()
                .iter()
                .position(|parameter| parameter == node)
                .map_or(-1, |index| index as i32);
            self.bind_anonymous_declaration(
                node,
                SymbolFlags::FUNCTION_SCOPED_VARIABLE,
                format!("__{index}"),
            );
        } else {
            self.declare_symbol_and_add_to_symbol_table(
                node,
                SymbolFlags::FUNCTION_SCOPED_VARIABLE,
                SymbolFlags::PARAMETER_EXCLUDES,
            );
        }
        // If this is a property-parameter, then also declare the property symbol into the
        // containing class.
        if is_parameter_property_declaration(node, parent) {
            let class_symbol = parent.parent().symbol();
            let flags = if node.question_token().is_some() {
                SymbolFlags::PROPERTY | SymbolFlags::OPTIONAL
            } else {
                SymbolFlags::PROPERTY
            };
            self.declare_symbol(
                get_members(&self.heap, class_symbol),
                class_symbol,
                node,
                flags,
                SymbolFlags::PROPERTY_EXCLUDES,
            );
        }
    }

    // Go: binder/binder.go:1239 bindFunctionDeclaration
    pub(super) fn bind_function_declaration(&mut self, node: Node) {
        self.note_async_function(node);
        self.check_strict_mode_function_name(node);
        self.bind_block_scoped_declaration(
            node,
            SymbolFlags::FUNCTION,
            SymbolFlags::FUNCTION_EXCLUDES,
        );
    }

    // Go: binder/binder.go:1258 bindAnonymousDeclaration
    pub(super) fn bind_anonymous_declaration(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        name: impl Into<Name>,
    ) {
        let symbol = self.new_symbol(symbol_flags, name);
        if symbol_flags.intersects(SymbolFlags::ENUM_MEMBER | SymbolFlags::CLASS_MEMBER) {
            symbol.set_parent(self.container.symbol());
        }
        self.add_declaration_to_symbol(symbol, node, symbol_flags);
    }

    // Go: binder/binder.go:1266 bindBlockScopedDeclaration
    pub(super) fn bind_block_scoped_declaration(
        &mut self,
        node: Node,
        symbol_flags: SymbolFlags,
        symbol_excludes: SymbolFlags,
    ) {
        let container = self.block_scope_container;
        if is_module_declaration(container)
            || is_source_file(container) && self.is_external_or_common_js_module()
        {
            self.declare_module_member(node, symbol_flags, symbol_excludes);
            return;
        }
        self.declare_symbol(
            self.get_locals(container),
            SymbolId::NIL, /*parent*/
            node,
            symbol_flags,
            symbol_excludes,
        );
    }

    // Go: binder/binder.go:1281 bindTypeParameter
    pub(super) fn bind_type_parameter(&mut self, node: Node) {
        if node.parent().kind() == SyntaxKind::InferType {
            let container = get_infer_type_container(node.parent());
            if container.is_some() {
                self.declare_symbol(
                    self.get_locals(container),
                    SymbolId::NIL, /*parent*/
                    node,
                    SymbolFlags::TYPE_PARAMETER,
                    SymbolFlags::TYPE_PARAMETER_EXCLUDES,
                );
            } else {
                let name = self.get_declaration_name(node);
                self.bind_anonymous_declaration(node, SymbolFlags::TYPE_PARAMETER, name);
            }
        } else {
            self.declare_symbol_and_add_to_symbol_table(
                node,
                SymbolFlags::TYPE_PARAMETER,
                SymbolFlags::TYPE_PARAMETER_EXCLUDES,
            );
        }
    }

    // Go: binder/binder.go:1294 lookupEntity
    fn lookup_entity(&self, node: Node, container: Node) -> SymbolId {
        if is_identifier(node) {
            return self.lookup_name(node.text_name(), container);
        }
        let table = if node.expression().kind() == SyntaxKind::ThisKeyword {
            self.get_this_class_and_symbol_table().1
        } else {
            get_initializer_symbol(self.lookup_entity(node.expression(), container)).exports()
        };
        if table.is_some() {
            let name = get_element_or_property_access_name(node);
            if name.is_some() {
                return table.get(name.text());
            }
        }
        SymbolId::NIL
    }

    // Go: binder/binder.go:1314 lookupName
    /// Looks in the scopes from `container` up to the container of the
    /// binder.
    fn lookup_name(&self, name: Name, mut container: Node) -> SymbolId {
        while container.is_some() {
            let local = container.locals().get(name);
            if local.is_some()
                && local
                    .flags()
                    .intersects(SymbolFlags::VALUE | SymbolFlags::EXPORT_VALUE | SymbolFlags::ALIAS)
            {
                let export_symbol = local.export_symbol();
                return if export_symbol.is_some() {
                    export_symbol
                } else {
                    local
                };
            }
            let symbol = container.symbol().exports().get(name);
            if symbol.is_some() || container == self.container {
                return symbol;
            }
            container = container.parent();
        }
        SymbolId::NIL
    }

    // Go: binder/binder.go:1336 checkContextualIdentifier
    // The binder visits every node in the syntax tree so it is a convenient place to perform a single localized
    // check for reserved words used as identifiers in strict mode code, as well as `yield` or `await` in
    // [Yield] or [Await] contexts, respectively.
    #[cold]
    pub(super) fn check_contextual_identifier(&mut self, node: Node) {
        // Report error only if there are no parse errors in file
        let flags = node.flags();
        if flags.intersects(NodeFlags::AMBIENT | NodeFlags::JS_DOC)
            || !self.info.diagnostics.is_empty()
            || is_identifier_name(node)
        {
            return;
        }
        // strict mode identifiers
        let original_keyword_kind = get_identifier_token(node.text());
        let message = if original_keyword_kind >= SyntaxKind::FIRST_FUTURE_RESERVED_WORD
            && original_keyword_kind <= SyntaxKind::LAST_FUTURE_RESERVED_WORD
        {
            self.get_strict_mode_identifier_message(node)
        } else if original_keyword_kind == SyntaxKind::AwaitKeyword
            && self.info.external_module_indicator.is_some()
            && is_in_top_level_context(node)
        {
            diag::Identifier_expected_0_is_a_reserved_word_at_the_top_level_of_a_module
        } else if original_keyword_kind == SyntaxKind::AwaitKeyword
            && flags.intersects(NodeFlags::AWAIT_CONTEXT)
            || original_keyword_kind == SyntaxKind::YieldKeyword
                && flags.intersects(NodeFlags::YIELD_CONTEXT)
        {
            diag::Identifier_expected_0_is_a_reserved_word_that_cannot_be_used_here
        } else {
            return;
        };
        self.error_on_node(node, message, args![declaration_name_to_string(node)]);
    }

    // Go: binder/binder.go:1358 checkPrivateIdentifier
    pub(super) fn check_private_identifier(&mut self, node: Node) {
        // Report error only if there are no parse errors in file
        if node.text() == "#constructor" && self.info.diagnostics.is_empty() {
            self.error_on_node(
                node,
                diag::X_constructor_is_a_reserved_word,
                args![declaration_name_to_string(node)],
            );
        }
    }

    // Go: binder/binder.go:1367 getStrictModeIdentifierMessage
    fn get_strict_mode_identifier_message(
        &self,
        node: Node,
    ) -> &'static crate::diagnostics::Message {
        // Provide specialized messages to help the user understand why we think they're in
        // strict mode.
        if get_containing_class(node).is_some() {
            return diag::Identifier_expected_0_is_a_reserved_word_in_strict_mode_Class_definitions_are_automatically_in_strict_mode;
        }
        if self.info.external_module_indicator.is_some() {
            return diag::Identifier_expected_0_is_a_reserved_word_in_strict_mode_Modules_are_automatically_in_strict_mode;
        }
        diag::Identifier_expected_0_is_a_reserved_word_in_strict_mode
    }

    // Go: binder/binder.go:1401 checkStrictModeFunctionName
    fn check_strict_mode_function_name(&mut self, node: Node) {
        if !node.flags().intersects(NodeFlags::AMBIENT) {
            // It is a SyntaxError if the identifier eval or arguments appears within a FormalParameterList of a strict mode FunctionDeclaration or FunctionExpression (13.1))
            self.check_strict_mode_eval_or_arguments(node, node.name());
        }
    }

    // Go: binder/binder.go:1419 checkStrictModeBinaryExpression
    pub(super) fn check_strict_mode_binary_expression(&mut self, node: Node) {
        let left = node.left();
        // `bind_binary_expression` tested the operator.
        if is_left_hand_side_expression(left) {
            // ECMA 262 (Annex C) The identifier eval or arguments may not appear as the LeftHandSideExpression of an
            // Assignment operator(11.13) or of a PostfixExpression(11.3)
            self.check_strict_mode_eval_or_arguments(node, left);
        }
    }

    // Go: binder/binder.go:1428 checkStrictModeCatchClause
    pub(super) fn check_strict_mode_catch_clause(&mut self, node: Node) {
        // It is a SyntaxError if a TryStatement with a Catch occurs within strict code and the Identifier of the
        // Catch production is eval or arguments
        self.check_strict_mode_eval_or_arguments(node, node.variable_declaration().name());
    }

    // Go: binder/binder.go:1437 checkStrictModeDeleteExpression
    pub(super) fn check_strict_mode_delete_expression(&mut self, node: Node) {
        // Grammar checking
        let expression = node.expression();
        if expression.kind() == SyntaxKind::Identifier {
            // When a delete operator occurs within strict mode code, a SyntaxError is thrown if its
            // UnaryExpression is a direct reference to a variable, function argument, or function name
            self.error_on_node(
                expression,
                diag::X_delete_cannot_be_called_on_an_identifier_in_strict_mode,
                args![],
            );
        }
    }

    // Go: binder/binder.go:1447 checkStrictModePostfixUnaryExpression
    pub(super) fn check_strict_mode_postfix_unary_expression(&mut self, node: Node) {
        // Grammar checking
        // The identifier eval or arguments may not appear as the LeftHandSideExpression of an
        // Assignment operator(11.13) or of a PostfixExpression(11.3) or as the UnaryExpression
        // operated upon by a Prefix Increment(11.4.4) or a Prefix Decrement(11.4.5) operator.
        self.check_strict_mode_eval_or_arguments(node, node.operand());
    }

    // Go: binder/binder.go:1455 checkStrictModePrefixUnaryExpression
    pub(super) fn check_strict_mode_prefix_unary_expression(&mut self, node: Node) {
        // Grammar checking
        let operator = node.operator();
        if operator == SyntaxKind::PlusPlusToken || operator == SyntaxKind::MinusMinusToken {
            self.add_assignment(node);
            self.check_strict_mode_eval_or_arguments(node, node.operand());
        }
    }

    // Go: binder/binder.go:1463 checkStrictModeWithStatement
    pub(super) fn check_strict_mode_with_statement(&mut self, node: Node) {
        // Grammar checking for withStatement
        self.error_on_first_token(
            node,
            diag::X_with_statements_are_not_allowed_in_strict_mode,
            args![],
        );
    }

    // Go: binder/binder.go:1468 checkStrictModeLabeledStatement
    pub(super) fn check_strict_mode_labeled_statement(&mut self, node: Node) {
        // Grammar checking for labeledStatement
        let statement = node.statement();
        if is_declaration_statement(statement) || is_variable_statement(statement) {
            self.error_on_first_token(node.label(), diag::A_label_is_not_allowed_here, args![]);
        }
    }

    // Go: binder/binder.go:1484 checkStrictModeEvalOrArguments
    fn check_strict_mode_eval_or_arguments(&mut self, context_node: Node, name: Node) {
        if is_eval_or_arguments_identifier(name) {
            // We check first if the name is inside class declaration or class expression; if so give explicit message
            // otherwise report generic error message.
            let message = self.get_strict_mode_eval_or_arguments_message(context_node);
            self.error_on_node(name, message, args![name.text()]);
        }
    }

    // Go: binder/binder.go:1492 getStrictModeEvalOrArgumentsMessage
    fn get_strict_mode_eval_or_arguments_message(
        &self,
        node: Node,
    ) -> &'static crate::diagnostics::Message {
        // Provide specialized messages to help the user understand why we think they're in strict mode
        if is_class_like(node) || get_containing_class(node).is_some() {
            return diag::Code_contained_in_a_class_is_evaluated_in_JavaScript_s_strict_mode_which_does_not_allow_this_use_of_0_For_more_information_see_https_Colon_Slash_Slashdeveloper_mozilla_org_Slashen_US_Slashdocs_SlashWeb_SlashJavaScript_SlashReference_SlashStrict_mode;
        }
        if self.info.external_module_indicator.is_some() {
            return diag::Invalid_use_of_0_Modules_are_automatically_in_strict_mode;
        }
        diag::Invalid_use_of_0_in_strict_mode
    }
}

// Go: binder/binder.go:1247 getInferTypeContainer
fn get_infer_type_container(node: Node) -> Node {
    let extends_type = find_ancestor(node, |n| {
        let parent = n.parent();
        is_conditional_type_node(parent) && parent.extends_type() == n
    });
    extends_type.parent()
}

// Go: binder/binder.go:1380 isUseStrictPrologueDirective
// Should be called only on prologue directives (ast.IsPrologueDirective(node) should be true)
pub fn is_use_strict_prologue_directive(source_file: Node, node: Node) -> bool {
    let node_text = get_source_text_of_node_from_source_file(
        source_file,
        node.expression(),
        false, /*includeTrivia*/
    );
    // Note: the node text must be exactly "use strict" or 'use strict'.  It is not ok for the
    // string to contain unicode escapes (as per ES5).
    node_text == "\"use strict\"" || node_text == "'use strict'"
}

// Go: binder/binder.go:1387 FindUseStrictPrologue
pub fn find_use_strict_prologue(source_file: Node, statements: &[Node]) -> Node {
    statements
        .iter()
        .copied()
        .take_while(|&statement| is_prologue_directive(statement))
        .find(|&statement| is_use_strict_prologue_directive(source_file, statement))
        .unwrap_or(Node::NIL)
}

// Go: binder/binder.go:1476 isEvalOrArgumentsIdentifier
fn is_eval_or_arguments_identifier(node: Node) -> bool {
    is_identifier(node) && {
        let name = node.name_text().0;
        name == known!("eval") || name == known!("arguments")
    }
}

impl Binder<'_> {
    // Go: binder/binder.go:1506 bindContainer
    // All container nodes are kept on a linked list in declaration order. This list is used by
    // the getLocalNameOfContainer function in the type checker to validate that the local name
    // used for a container is unique.
    #[inline(never)]
    pub(super) fn bind_container(&mut self, node: Node, container_flags: ContainerFlags) {
        let kind = node.kind();
        // Before we recurse into a node's children, we first save the existing parent, container
        // and block-container.  Then after we pop out of processing the children, we restore
        // these saved values.
        let save_container = self.container;
        let save_this_container = self.this_container;
        let saved_block_scope_container = self.block_scope_container;
        // Depending on what kind of node this is, we may have to adjust the current container
        // and block-container.   If the current node is a container, then it is automatically
        // considered the current block-container as well.
        //
        // However, we do not proactively create the .locals for block-containers because it's
        // totally normal and common for block-containers to never actually have a block-scoped
        // variable in them.  We don't want to end up allocating an object for every 'block' we
        // run into when most of them won't be necessary.
        if container_flags.intersects(ContainerFlags::IS_CONTAINER) {
            self.container = node;
            self.block_scope_container = node;
            if container_flags.intersects(ContainerFlags::HAS_LOCALS) {
                self.add_to_container_chain(node);
            }
        } else if container_flags.intersects(ContainerFlags::IS_BLOCK_SCOPED_CONTAINER) {
            self.block_scope_container = node;
            self.add_to_container_chain(node);
        }
        if container_flags.intersects(ContainerFlags::IS_THIS_CONTAINER) {
            self.this_container = node;
        }
        if container_flags.intersects(ContainerFlags::IS_CONTROL_FLOW_CONTAINER) {
            let save_current_flow = self.current_flow;
            let save_break_target = self.current_break_target;
            let save_continue_target = self.current_continue_target;
            let save_return_target = self.current_return_target;
            let save_exception_target = self.current_exception_target;
            let save_active_labels = std::mem::take(&mut self.active_labels);
            let save_has_explicit_return = self.has_explicit_return;
            let save_seen_this_keyword = self.seen_this_keyword;
            let is_immediately_invoked = (container_flags
                .intersects(ContainerFlags::IS_FUNCTION_EXPRESSION)
                && !has_syntactic_modifier(node, ModifierFlags::ASYNC)
                && !is_generator_function_expression(node)
                && get_immediately_invoked_function_expression(node).is_some())
                || kind == SyntaxKind::ClassStaticBlockDeclaration;
            // A non-async, non-generator IIFE is considered part of the containing control flow. Return statements behave
            // similarly to break statements that exit to a label just past the statement body.
            if !is_immediately_invoked {
                self.current_flow = self.new_flow_node(FlowFlags::START);
                if container_flags.intersects(
                    ContainerFlags::IS_FUNCTION_EXPRESSION
                        | ContainerFlags::IS_OBJECT_LITERAL_OR_CLASS_EXPRESSION_METHOD_OR_ACCESSOR,
                ) {
                    self.current_flow.set_node(node);
                }
            }
            // We create a return control flow graph for IIFEs and constructors. For constructors
            // we use the return control flow graph in strict property initialization checks.
            self.current_return_target =
                if is_immediately_invoked || kind == SyntaxKind::Constructor {
                    self.new_flow_node(FlowFlags::BRANCH_LABEL)
                } else {
                    FlowNodeId::NIL
                };
            self.current_exception_target = FlowNodeId::NIL;
            self.current_break_target = FlowNodeId::NIL;
            self.current_continue_target = FlowNodeId::NIL;
            self.has_explicit_return = false;
            self.seen_this_keyword = false;
            self.bind_children(node);
            // Reset flags (for incremental scenarios)
            let mut flags = node
                .flags()
                .without(NodeFlags::REACHABILITY_AND_EMIT_FLAGS | NodeFlags::CONTAINS_THIS);
            if !self.current_flow.flags().intersects(FlowFlags::UNREACHABLE)
                && container_flags.intersects(ContainerFlags::IS_FUNCTION_LIKE)
                && has_body_data(kind)
                && node_is_present(node.body())
            {
                flags |= NodeFlags::HAS_IMPLICIT_RETURN;
                if self.has_explicit_return {
                    flags |= NodeFlags::HAS_EXPLICIT_RETURN;
                }
                node.set_end_flow_node(self.current_flow);
            }
            if self.seen_this_keyword {
                flags |= NodeFlags::CONTAINS_THIS;
            }
            if kind == SyntaxKind::SourceFile {
                flags |= self.emit_flags;
            }
            node.set_flags(flags);
            if self.current_return_target.is_some() {
                self.add_antecedent(self.current_return_target, self.current_flow);
                self.current_flow = self.finish_flow_label(self.current_return_target);
                if kind == SyntaxKind::Constructor
                    || kind == SyntaxKind::ClassStaticBlockDeclaration
                {
                    node.set_return_flow_node(self.current_flow);
                }
            }
            if !is_immediately_invoked {
                self.current_flow = save_current_flow;
            }
            self.current_break_target = save_break_target;
            self.current_continue_target = save_continue_target;
            self.current_return_target = save_return_target;
            self.current_exception_target = save_exception_target;
            self.active_labels = save_active_labels;
            self.has_explicit_return = save_has_explicit_return;
            self.seen_this_keyword = save_seen_this_keyword
                || self.seen_this_keyword
                    && container_flags.intersects(ContainerFlags::PROPAGATES_THIS_KEYWORD);
        } else if container_flags.intersects(ContainerFlags::IS_INTERFACE) {
            let save_seen_this_keyword = self.seen_this_keyword;
            self.seen_this_keyword = false;
            self.bind_children(node);
            // ContainsThis cannot overlap with HasExtendedUnicodeEscape on Identifier
            let flags = node.flags().without(NodeFlags::CONTAINS_THIS);
            node.set_flags(if self.seen_this_keyword {
                flags | NodeFlags::CONTAINS_THIS
            } else {
                flags
            });
            self.seen_this_keyword = save_seen_this_keyword;
        } else {
            self.bind_children(node);
        }
        if kind == SyntaxKind::SourceFile && is_in_js_file(node) {
            // Binding of top-level JSTypeAliasDeclaration nodes is deferred to ensure CommonJS module
            // indicators, if any, are processed first.
            for statement in node.statements() {
                if is_js_type_alias_declaration(statement) {
                    self.bind_block_scoped_declaration(
                        statement,
                        SymbolFlags::TYPE_ALIAS,
                        SymbolFlags::TYPE_ALIAS_EXCLUDES,
                    );
                }
            }
            go_assert!(
                self.seen_common_js_module_indicator
                    == self.info.common_js_module_indicator.is_some(),
                "binder missed a CommonJS module indicator"
            );
            if self.seen_common_js_module_indicator {
                self.declare_common_js_variable("module");
                self.declare_common_js_variable("exports");
            }
        }
        if kind == SyntaxKind::SourceFile && self.is_external_or_common_js_module()
            || is_ambient_module(node)
        {
            self.bind_common_js_type_exports(node.symbol());
        }
        self.container = save_container;
        self.this_container = save_this_container;
        self.block_scope_container = saved_block_scope_container;
    }

    // Go: binder/binder.go:1656 declareCommonJSVariable
    fn declare_common_js_variable(&mut self, name: &str) {
        let locals = self.get_locals(self.file);
        if locals.get(name).is_nil() {
            let symbol = self.new_symbol(
                SymbolFlags::FUNCTION_SCOPED_VARIABLE | SymbolFlags::MODULE_EXPORTS,
                name,
            );
            let declarations = List::NIL.push(&self.heap, self.file);
            symbol.set_declarations(declarations);
            symbol.set_value_declaration(&self.heap, self.file);
            if name == "module" {
                let exports_property = self.new_symbol(
                    SymbolFlags::MODULE_EXPORTS | SymbolFlags::PROPERTY,
                    "exports",
                );
                exports_property.set_declarations(declarations);
                exports_property.set_value_declaration(&self.heap, self.file);
                exports_property.set_parent(symbol);
                let members = SymbolTable::with_capacity(&self.heap, 1);
                members.set(&self.heap, "exports", exports_property);
                symbol.set_members(&self.heap, members);
            }
            locals.set(&self.heap, name, symbol);
        }
    }

    // Go: binder/binder.go:1674 bindChildren
    //
    // PORT: every bind leaves `in_assignment_pattern` as it found it, and it is
    // rarely set. So only a set value is saved.
    // PERF: the calls here are tail calls. No register is saved.
    pub(super) fn bind_children(&mut self, node: Node) {
        if self.in_assignment_pattern {
            self.bind_children_in_assignment_pattern(node);
        } else {
            self.bind_children_by_kind(node);
        }
    }

    /// `bind_children` when `in_assignment_pattern` is set.
    #[cold]
    fn bind_children_in_assignment_pattern(&mut self, node: Node) {
        // Most nodes aren't valid in an assignment pattern, so we clear the value here
        // and set it before we descend into nodes that could actually be part of an assignment pattern.
        self.in_assignment_pattern = self.current_flow != self.unreachable_flow
            && match node.kind() {
                SyntaxKind::ObjectLiteralExpression
                | SyntaxKind::ArrayLiteralExpression
                | SyntaxKind::PropertyAssignment
                | SyntaxKind::SpreadElement => true,
                // Carry over whether we are in an assignment pattern to
                // binary expressions that could actually be an initializer
                SyntaxKind::BinaryExpression => is_destructuring_assignment(node),
                _ => false,
            };
        self.bind_children_by_kind(node);
        self.in_assignment_pattern = true;
    }

    fn bind_children_by_kind(&mut self, node: Node) {
        if self.current_flow == self.unreachable_flow {
            node.try_set_flow_node(FlowNodeId::NIL);
            if is_potentially_executable_node(node) {
                add_node_flags(node, NodeFlags::UNREACHABLE);
            }
            return self.bind_each_child(node);
        }

        let kind = node.kind();
        if SyntaxKind::FIRST_STATEMENT <= kind && kind <= SyntaxKind::LAST_STATEMENT {
            node.try_set_flow_node(self.current_flow);
        }

        match kind {
            SyntaxKind::WhileStatement => self.bind_while_statement(node),
            SyntaxKind::DoStatement => self.bind_do_statement(node),
            SyntaxKind::ForStatement => self.bind_for_statement(node),
            SyntaxKind::ForInStatement | SyntaxKind::ForOfStatement => {
                self.bind_for_in_or_for_of_statement(node);
            }
            SyntaxKind::IfStatement => self.bind_if_statement(node),
            SyntaxKind::ReturnStatement => self.bind_return_statement(node),
            SyntaxKind::ThrowStatement => self.bind_throw_statement(node),
            SyntaxKind::BreakStatement => self.bind_break_statement(node),
            SyntaxKind::ContinueStatement => self.bind_continue_statement(node),
            SyntaxKind::TryStatement => self.bind_try_statement(node),
            SyntaxKind::SwitchStatement => self.bind_switch_statement(node),
            SyntaxKind::CaseBlock => self.bind_case_block(node),
            SyntaxKind::CaseClause | SyntaxKind::DefaultClause => {
                self.bind_case_or_default_clause(node);
            }
            SyntaxKind::ExpressionStatement => self.bind_expression_statement(node),
            SyntaxKind::LabeledStatement => self.bind_labeled_statement(node),
            SyntaxKind::PrefixUnaryExpression => self.bind_prefix_unary_expression_flow(node),
            SyntaxKind::PostfixUnaryExpression => self.bind_postfix_unary_expression_flow(node),
            SyntaxKind::BinaryExpression => {
                if is_destructuring_assignment(node) {
                    self.bind_destructuring_assignment_flow(node);
                } else {
                    self.bind_binary_expression_flow(node);
                }
            }
            SyntaxKind::DeleteExpression => self.bind_delete_expression_flow(node),
            SyntaxKind::ConditionalExpression => self.bind_conditional_expression_flow(node),
            SyntaxKind::VariableDeclaration => self.bind_variable_declaration_flow(node),
            SyntaxKind::PropertyAccessExpression | SyntaxKind::ElementAccessExpression => {
                self.bind_access_expression_flow(node);
            }
            SyntaxKind::CallExpression => self.bind_call_expression_flow(node),
            SyntaxKind::NonNullExpression => self.bind_non_null_expression_flow(node),
            SyntaxKind::SourceFile => {
                self.bind_each_statement_functions_first(node.statement_list());
                self.bind(node.end_of_file_token());
            }
            SyntaxKind::Block | SyntaxKind::ModuleBlock => {
                self.bind_each_statement_functions_first(node.statement_list());
            }
            SyntaxKind::BindingElement => self.bind_binding_element_flow(node),
            SyntaxKind::Parameter => self.bind_parameter_flow(node),
            _ => self.bind_each_child(node),
        }
    }

    // Go: binder/binder.go:1773 bindEachChild
    pub(super) fn bind_each_child(&mut self, node: Node) {
        node.each_child(|child| self.bind(child));
    }

    // Go: binder/binder.go:1777 bindEach
    pub(super) fn bind_each(&mut self, nodes: NodeSlice) {
        for node in nodes {
            self.bind(node);
        }
    }

    // Go: binder/binder.go:1783 bindNodeList
    pub(super) fn bind_node_list(&mut self, node_list: NodeList) {
        self.bind_each(node_list.nodes());
    }

    // Go: binder/binder.go:1789 bindModifiers
    pub(super) fn bind_modifiers(&mut self, modifiers: ModifierList) {
        self.bind_each(modifiers.nodes());
    }

    // Go: binder/binder.go:1795 bindEachStatementFunctionsFirst
    fn bind_each_statement_functions_first(&mut self, statements: NodeList) {
        for node in statements.nodes() {
            if node.kind() == SyntaxKind::FunctionDeclaration {
                self.bind(node);
            }
        }
        for node in statements.nodes() {
            if node.kind() != SyntaxKind::FunctionDeclaration {
                self.bind(node);
            }
        }
    }

    // Go: binder/binder.go:1808 setContinueTarget
    pub(super) fn set_continue_target(&mut self, node: Node, target: FlowNodeId) -> FlowNodeId {
        let mut node = node.parent();
        for label in self.active_labels.iter_mut().rev() {
            if node.kind() != SyntaxKind::LabeledStatement {
                break;
            }
            label.continue_target = target;
            node = node.parent();
        }
        target
    }

    // Go: binder/binder.go:1818 doWithConditionalBranches
    pub(super) fn do_with_conditional_branches(
        &mut self,
        action: impl FnOnce(&mut Self, Node),
        value: Node,
        true_target: FlowNodeId,
        false_target: FlowNodeId,
    ) {
        let saved_true_target = std::mem::replace(&mut self.current_true_target, true_target);
        let saved_false_target = std::mem::replace(&mut self.current_false_target, false_target);
        action(self, value);
        self.current_true_target = saved_true_target;
        self.current_false_target = saved_false_target;
    }

    // Go: binder/binder.go:1828 bindCondition
    pub(super) fn bind_condition(
        &mut self,
        node: Node,
        true_target: FlowNodeId,
        false_target: FlowNodeId,
    ) {
        self.do_with_conditional_branches(Self::bind, node, true_target, false_target);
        self.bind_condition_flows(node, true_target, false_target);
    }

    /// The end of Go `bindCondition`, after the bind of `node`.
    pub(super) fn bind_condition_flows(
        &mut self,
        node: Node,
        true_target: FlowNodeId,
        false_target: FlowNodeId,
    ) {
        if node.is_nil()
            || !is_logical_assignment_expression(node)
                && !is_logical_expression(node)
                && !(is_optional_chain(node) && is_outermost_optional_chain(node))
        {
            self.add_condition_antecedents(node, true_target, false_target);
        }
    }

    // Go: binder/binder.go:1836 bindIterativeStatement
    pub(super) fn bind_iterative_statement(
        &mut self,
        node: Node,
        break_target: FlowNodeId,
        continue_target: FlowNodeId,
    ) {
        let save_break_target = std::mem::replace(&mut self.current_break_target, break_target);
        let save_continue_target =
            std::mem::replace(&mut self.current_continue_target, continue_target);
        self.bind(node);
        self.current_break_target = save_break_target;
        self.current_continue_target = save_continue_target;
    }
}
