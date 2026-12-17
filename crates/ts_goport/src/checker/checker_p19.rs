//! Go: checker/checker.go:17183-18108 (checkDeclarationInitializer ..
//! getTypeForBindingElementParent), including the cache key builder
//! (`CacheHashKey`, `keyBuilder` and the `get*Key` functions).

use crate::prelude::*;

use std::hash::Hasher as _;

impl Checker {
    // Go: checker/checker.go:17300 checkDeclarationInitializer
    pub fn check_declaration_initializer(
        &mut self,
        declaration: Node,
        check_mode: CheckMode,
        contextual_type: TypeId,
    ) -> TypeId {
        let initializer = declaration.initializer();
        let is_parameter = is_parameter_declaration(get_root_declaration(declaration));
        let mut t = self.get_quick_type_of_expression(initializer);
        if t.is_nil() {
            let check = |c: &mut Self| {
                if contextual_type.is_some() {
                    return c.check_expression_with_contextual_type(
                        initializer,
                        contextual_type,
                        InferenceContextId::NIL, /*inferenceContext*/
                        check_mode,
                    );
                }
                c.check_expression_cached_ex(initializer, check_mode)
            };
            t = if is_parameter {
                self.check_part_of_parameter(declaration, check)
            } else {
                check(self)
            };
        }
        if is_parameter {
            let name = declaration.name();
            match name.kind() {
                SyntaxKind::ObjectBindingPattern => {
                    if self.is_object_literal_type(t) {
                        return self.pad_object_literal_type(t, name);
                    }
                }
                SyntaxKind::ArrayBindingPattern => {
                    if self.is_tuple_type(t) {
                        return self.pad_tuple_type(t, name);
                    }
                }
                _ => {}
            }
        }
        t
    }

    // Go: checker/checker.go:17326 padObjectLiteralType
    pub fn pad_object_literal_type(&mut self, t: TypeId, pattern: Node) -> TypeId {
        let mut missing_elements: Vec<Node> = Vec::new();
        for e in pattern.elements().iter() {
            if e.initializer().is_some() {
                let name = self.get_property_name_from_binding_element(e);
                if name != INTERNAL_SYMBOL_NAME_MISSING.as_str()
                    && self.get_property_of_type(t, &name).is_nil()
                {
                    missing_elements.push(e);
                }
            }
        }
        if missing_elements.is_empty() {
            return t;
        }
        let members = SymbolTable::new(&self.heap);
        for prop in self.get_properties_of_object_type(t) {
            members.set(&self.heap, prop.name(), prop);
        }
        for e in missing_elements {
            let name = self.get_property_name_from_binding_element(e);
            let symbol = self.new_symbol(SymbolFlags::PROPERTY | SymbolFlags::OPTIONAL, &name);
            // Go reads the links (and gives the id) before the right side.
            let links = self.value_symbol_links(symbol);
            let resolved_type = self.get_type_from_binding_element(
                e, false, /*includePatternInType*/
                false, /*reportErrors*/
            );
            links.resolved_type().init(resolved_type);
            members.set(&self.heap, symbol.name(), symbol);
        }
        let index_infos = self.get_index_infos_of_type(t);
        let result = self.new_anonymous_type(t.symbol(), members, &[], &[], &index_infos);
        self.keep_sources(result, t, TypeId::NIL, 0);
        result.set_object_flags(t.object_flags());
        result
    }

    // Go: checker/checker.go:17353 getPropertyNameFromBindingElement
    pub fn get_property_name_from_binding_element(&mut self, e: Node) -> String {
        let expr_type = self.get_literal_type_from_property_name(e.property_name_or_name());
        if self.is_type_usable_as_property_name(expr_type) {
            return self.get_property_name_from_type(expr_type);
        }
        INTERNAL_SYMBOL_NAME_MISSING.to_string()
    }

    // Go: checker/checker.go:17361 padTupleType
    pub fn pad_tuple_type(&mut self, t: TypeId, pattern: Node) -> TypeId {
        let pattern_elements = pattern.elements();
        if t.target_tuple_type()
            .combined_flags()
            .intersects(ElementFlags::VARIABLE)
            || self.get_type_reference_arity(t) as usize >= pattern_elements.len()
        {
            return t;
        }
        let mut element_types: Vec<TypeId> = self.get_element_types(t).to_vec();
        let mut element_infos: Vec<TupleElementInfo> =
            t.target_tuple_type().element_infos().to_vec();
        let mut i = self.get_type_reference_arity(t) as usize;
        while i < pattern_elements.len() {
            let e = pattern_elements.get(i);
            if i < pattern_elements.len() - 1
                || !(is_binding_element(e) && has_dot_dot_dot_token(e))
            {
                let mut element_type = self.any_type;
                if !is_omitted_expression(e) && self.has_default_value(e) {
                    element_type = self.get_type_from_binding_element(
                        e, false, /*includePatternInType*/
                        false, /*reportErrors*/
                    );
                }
                element_types.push(element_type);
                element_infos.push(TupleElementInfo::new(
                    &self.heap,
                    ElementFlags::OPTIONAL,
                    Node::NIL,
                ));
                if !is_omitted_expression(e) && !self.has_default_value(e) {
                    let any_type = self.any_type;
                    self.report_implicit_any(e, any_type, WideningKind::NORMAL);
                }
            }
            i += 1;
        }
        let readonly = t.target_tuple_type().readonly();
        self.create_tuple_type_ex(&element_types, &element_infos, readonly)
    }

    // Go: checker/checker.go:17385 widenTypeInferredFromInitializer
    pub fn widen_type_inferred_from_initializer(&mut self, declaration: Node, t: TypeId) -> TypeId {
        let widened = self.get_widened_literal_type_for_initializer(declaration, t);
        if is_in_js_file(declaration) {
            if self.is_empty_literal_type(widened) {
                let any_type = self.any_type;
                self.report_implicit_any(declaration, any_type, WideningKind::NORMAL);
                return self.any_type;
            }
            if self.is_empty_array_literal_type(widened) {
                let any_array_type = self.any_array_type;
                self.report_implicit_any(declaration, any_array_type, WideningKind::NORMAL);
                return self.any_array_type;
            }
        }
        widened
    }

    // Go: checker/checker.go:17400 getWidenedLiteralTypeForInitializer
    pub fn get_widened_literal_type_for_initializer(
        &mut self,
        declaration: Node,
        t: TypeId,
    ) -> TypeId {
        if self
            .get_combined_node_flags_cached(declaration)
            .intersects(NodeFlags::CONSTANT)
            || is_declaration_readonly(declaration)
        {
            return t;
        }
        self.get_widened_literal_type(t)
    }

    // Go: checker/checker.go:17407 getTypeOfFuncClassEnumModule
    pub fn get_type_of_func_class_enum_module(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let mut t = self.get(links.resolved_type());
        if t.is_nil() {
            let frame = self.begin_fact(links.resolved_type());
            t = self.get_type_of_func_class_enum_module_worker(symbol);
            t = self.finish(frame, links.resolved_type(), t);
        }
        t
    }

    // Go: checker/checker.go:17415 getTypeOfFuncClassEnumModuleWorker
    pub fn get_type_of_func_class_enum_module_worker(&mut self, symbol: SymbolId) -> TypeId {
        let flags = symbol.flags();
        let value_declaration = symbol.value_declaration();
        if flags.intersects(SymbolFlags::MODULE) && self.is_shorthand_ambient_module_symbol(symbol)
        {
            return self.any_type;
        } else if flags.intersects(SymbolFlags::VALUE_MODULE)
            && value_declaration.is_some()
            && is_source_file(value_declaration)
            && source_file(value_declaration)
                .common_js_module_indicator()
                .is_some()
        {
            let resolved_module =
                self.resolve_external_module_symbol(symbol, false /*dontResolveAlias*/);
            if resolved_module != symbol {
                return self.get_type_of_symbol(resolved_module);
            }
        }
        let t = self.new_object_type(ObjectFlags::ANONYMOUS, symbol);
        if flags.intersects(SymbolFlags::CLASS) {
            let base_type_variable = self.get_base_type_variable_of_class(symbol);
            if base_type_variable.is_some() {
                return self.get_intersection_type(&[t, base_type_variable]);
            }
            return t;
        }
        if self.strict_null_checks && flags.intersects(SymbolFlags::OPTIONAL) {
            return self.get_optional_type(t, true /*isProperty*/);
        }
        t
    }

    // Go: checker/checker.go:17439 getBaseTypeVariableOfClass
    pub fn get_base_type_variable_of_class(&mut self, symbol: SymbolId) -> TypeId {
        let declared = self.get_declared_type_of_class_or_interface(symbol);
        let base_constructor_type = self.get_base_constructor_type_of_class(declared);
        let flags = base_constructor_type.flags();
        if flags.intersects(TypeFlags::TYPE_VARIABLE) {
            return base_constructor_type;
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            for t in base_constructor_type.types() {
                if t.flags().intersects(TypeFlags::TYPE_VARIABLE) {
                    return t;
                }
            }
            return TypeId::NIL;
        }
        TypeId::NIL
    }

    /**
     * The base constructor of a class can resolve to
     * * undefinedType if the class has no extends clause,
     * * errorType if an error occurred during resolution of the extends expression,
     * * nullType if the extends expression is the null value,
     * * anyType if the extends expression has type any, or
     * * an object type with at least one construct signature.
     */
    // Go: checker/checker.go:17460 getBaseConstructorTypeOfClass
    pub fn get_base_constructor_type_of_class(&mut self, t: TypeId) -> TypeId {
        let slot = t.as_interface_type().resolved_base_constructor_type();
        let known = self.get(slot);
        if known.is_some() {
            return known;
        }
        let frame = self.begin_fact(slot);
        let resolved = self.get_base_constructor_type_of_class_worker(t);
        if resolved.is_nil() {
            self.end(frame);
            return self.error_type;
        }
        self.finish_first(frame, slot, resolved)
    }

    /// Nil when the resolution of `t` runs already.
    fn get_base_constructor_type_of_class_worker(&mut self, t: TypeId) -> TypeId {
        let base_type_node = self.get_base_type_node_of_class(t);
        if base_type_node.is_nil() {
            return self.undefined_type;
        }
        if !self.push_type_resolution(
            t.into(),
            TypeSystemPropertyName::RESOLVED_BASE_CONSTRUCTOR_TYPE,
        ) {
            return TypeId::NIL;
        }
        let base_constructor_type = self.check_expression(base_type_node.expression());
        if base_constructor_type
            .flags()
            .intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
        {
            // Resolving the members of a class requires us to resolve the base class of that class.
            // We force resolution here such that we catch circularities now.
            self.resolve_structured_type_members(base_constructor_type);
        }
        if !self.pop_type_resolution() {
            let symbol_string = self.symbol_to_string(t.symbol());
            self.error(
                t.symbol().value_declaration(),
                diag::X_0_is_referenced_directly_or_indirectly_in_its_own_base_expression,
                args![symbol_string],
            );
            return self.error_type;
        }
        if !base_constructor_type.flags().intersects(TypeFlags::ANY)
            && base_constructor_type != self.null_widening_type
            && !self.is_constructor_type(base_constructor_type)
        {
            // PORT: Go calls `c.error` (which adds the diagnostic) and then
            // mutates the returned `*ast.Diagnostic` with `AddRelatedInfo`.
            // Diagnostics are owned values here, so the related info is
            // attached first and the diagnostic is added afterwards. `c.error`
            // is exactly `NewDiagnosticForNode` + `addDiagnostic`, and the
            // diagnostics collection keeps its entries sorted, so the result
            // is the same.
            let type_string = self.type_to_string(base_constructor_type);
            let mut err = new_diagnostic_for_node(
                base_type_node.expression(),
                diag::Type_0_is_not_a_constructor_function_type,
                args![type_string],
            );
            if base_constructor_type
                .flags()
                .intersects(TypeFlags::TYPE_PARAMETER)
            {
                let constraint = self.get_constraint_from_type_parameter(base_constructor_type);
                let mut ctor_return = self.unknown_type;
                if constraint.is_some() {
                    let ctor_sigs =
                        self.get_signatures_of_type(constraint, SignatureKind::CONSTRUCT);
                    if !ctor_sigs.is_empty() {
                        ctor_return = self.get_return_type_of_signature(ctor_sigs[0]);
                    }
                }
                let base_symbol = base_constructor_type.symbol();
                let declarations = base_symbol.declarations();
                if !declarations.is_empty() {
                    let symbol_string = self.symbol_to_string(base_symbol);
                    let ctor_return_string = self.type_to_string(ctor_return);
                    err.add_related_info(Some(create_diagnostic_for_node(
                        declarations[0],
                        diag::Did_you_mean_for_0_to_be_constrained_to_type_new_args_Colon_any_1,
                        args![symbol_string, ctor_return_string],
                    )));
                }
            }
            self.add_diagnostic_then_related(err);
            return self.error_type;
        }
        base_constructor_type
    }

    // Go: checker/checker.go:17512 isFunctionType
    pub fn is_function_type(&mut self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::OBJECT)
            && !self
                .get_signatures_of_type(t, SignatureKind::CALL)
                .is_empty()
    }

    // Go: checker/checker.go:17516 isConstructorType
    pub fn is_constructor_type(&mut self, t: TypeId) -> bool {
        if !self
            .get_signatures_of_type(t, SignatureKind::CONSTRUCT)
            .is_empty()
        {
            return true;
        }
        if t.flags().intersects(TypeFlags::TYPE_VARIABLE) {
            let constraint = self.get_base_constraint_of_type(t);
            return constraint.is_some() && self.is_mixin_constructor_type(constraint);
        }
        false
    }

    // A type is a mixin constructor if it has a single construct signature taking no type parameters and a single
    // rest parameter of type any[].
    // Go: checker/checker.go:17529 isMixinConstructorType
    pub fn is_mixin_constructor_type(&mut self, t: TypeId) -> bool {
        let signatures = self.get_signatures_of_type(t, SignatureKind::CONSTRUCT);
        if signatures.len() == 1 {
            let s = signatures[0];
            if s.type_parameters().is_empty()
                && s.parameters().len() == 1
                && self.signature_has_rest_parameter(s)
            {
                let param = s.parameters()[0];
                let param_type = self.get_type_of_parameter(param);
                return self.is_type_any(param_type)
                    || self.get_element_type_of_array_type(param_type) == self.any_type;
            }
        }
        false
    }

    // Go: checker/checker.go:17541 signatureHasRestParameter
    pub fn signature_has_rest_parameter(&self, sig: SignatureId) -> bool {
        sig.has_rest_parameter()
    }

    // Go: checker/checker.go:17545 getTypeOfParameter
    pub fn get_type_of_parameter(&mut self, symbol: SymbolId) -> TypeId {
        let declaration = symbol.value_declaration();
        let t = self.get_type_of_symbol(symbol);
        let is_optional = self.parameter_declaration_is_optional(symbol, declaration);
        self.add_optionality_ex(t, false, is_optional)
    }

    /// The declaration test of Go `getTypeOfParameter`.
    ///
    /// PORT: memo, no Go counterpart. The test reads only the AST of the
    /// symbol's `value_declaration`, which does not change once the symbol is
    /// a signature parameter, so it runs once per symbol
    /// (`optional_parameter`). Go reads no links here, so this gives no id.
    fn parameter_declaration_is_optional(&mut self, symbol: SymbolId, declaration: Node) -> bool {
        let test =
            |d: Node| d.is_some() && (d.initializer().is_some() || is_optional_declaration(d));
        match self.optional_parameter(symbol) {
            Tristate::Unknown => {
                let optional = test(declaration);
                self.set_optional_parameter(symbol, bool_to_tristate(optional));
                optional
            }
            memo => {
                debug_assert_eq!(memo.is_true(), test(declaration));
                memo.is_true()
            }
        }
    }

    // Go: checker/checker.go:17550 getConstraintOfType
    pub fn get_constraint_of_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER) {
            return self.get_constraint_of_type_parameter(t);
        } else if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            return self.get_constraint_of_indexed_access(t);
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            return self.get_constraint_of_conditional_type(t);
        }
        self.get_base_constraint_of_type(t)
    }

    // Go: checker/checker.go:17562 getConstraintOfTypeParameter
    pub fn get_constraint_of_type_parameter(&mut self, type_parameter: TypeId) -> TypeId {
        if self.has_non_circular_base_constraint(type_parameter) {
            return self.get_constraint_from_type_parameter(type_parameter);
        }
        TypeId::NIL
    }

    // This is a worker function. Use getConstraintOfTypeParameter which guards against circular constraints
    // Go: checker/checker.go:17574 getConstraintFromTypeParameter
    pub fn get_constraint_from_type_parameter(&mut self, t: TypeId) -> TypeId {
        if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
            return TypeId::NIL;
        }

        let slot = t.as_type_parameter().type_parameter_constraint();
        let mut constraint = self.get(slot);
        if constraint.is_nil() {
            let frame = self.begin_fact(slot);
            let tp_target = t.as_type_parameter().target();
            let tp_mapper = t.as_type_parameter().mapper();
            if tp_target.is_some() {
                let target_constraint = self.get_constraint_of_type_parameter(tp_target);
                constraint = self.instantiate_type(target_constraint, tp_mapper);
            } else {
                let constraint_declaration = self.get_constraint_declaration(t);
                if constraint_declaration.is_some() {
                    constraint = self.get_type_from_type_node(constraint_declaration);
                    if constraint.flags().intersects(TypeFlags::ANY)
                        && !self.is_error_type(constraint)
                    {
                        // use stringNumberSymbolType as the base constraint for mapped type key constraints (unknown isn;t assignable to that, but `any` was),
                        // use unknown otherwise
                        if is_mapped_type_node(constraint_declaration.parent().parent()) {
                            constraint = self.string_number_symbol_type;
                        } else {
                            constraint = self.unknown_type;
                        }
                    }
                } else {
                    constraint = self.get_inferred_type_parameter_constraint(t, false);
                }
            }
            if constraint.is_nil() {
                constraint = self.no_constraint_type;
            }
            constraint = self.finish(frame, slot, constraint);
        }
        if constraint != self.no_constraint_type {
            return constraint;
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:17612 getConstraintOrUnknownFromTypeParameter
    pub fn get_constraint_or_unknown_from_type_parameter(&mut self, t: TypeId) -> TypeId {
        let result = self.get_constraint_from_type_parameter(t);
        if result.is_some() {
            result
        } else {
            self.unknown_type
        }
    }

    // Go: checker/checker.go:17617 getInferredTypeParameterConstraint
    pub fn get_inferred_type_parameter_constraint(
        &mut self,
        t: TypeId,
        omit_type_references: bool,
    ) -> TypeId {
        let mut inferences: Vec<TypeId> = Vec::new();
        if t.symbol().is_some() {
            for declaration in t.symbol().declarations() {
                if is_infer_type_node(declaration.parent()) {
                    // When an 'infer T' declaration is immediately contained in a type reference node
                    // (such as 'Foo<infer T>'), T's constraint is inferred from the constraint of the
                    // corresponding type parameter in 'Foo'. When multiple 'infer T' declarations are
                    // present, we form an intersection of the inferred constraint types.
                    let mut child = declaration.parent();
                    let mut parent = child.parent();
                    while parent.is_some() && is_parenthesized_type_node(parent) {
                        child = parent;
                        parent = child.parent();
                    }
                    if is_type_reference_node(parent) && !omit_type_references {
                        let type_parameters =
                            self.get_type_parameters_for_type_reference_or_import(parent);
                        if !type_parameters.is_empty() {
                            let index = parent.type_arguments().iter().position(|n| n == child);
                            if let Some(index) = index {
                                if index < type_parameters.len() {
                                    let declared_constraint = self
                                        .get_constraint_of_type_parameter(type_parameters[index]);
                                    if declared_constraint.is_some() {
                                        // Type parameter constraints can reference other type parameters so
                                        // constraints need to be instantiated. If instantiation produces the
                                        // type parameter itself, we discard that inference. For example, in
                                        //   type Foo<T extends string, U extends T> = [T, U];
                                        //   type Bar<T> = T extends Foo<infer X, infer X> ? Foo<X, X> : T;
                                        // the instantiated constraint for U is X, so we discard that inference.
                                        let mapper =
                                            self.new_deferred_type_mapper(&type_parameters, parent);
                                        let constraint =
                                            self.instantiate_type(declared_constraint, mapper);
                                        if constraint != t {
                                            inferences.push(constraint);
                                        }
                                    }
                                }
                            }
                        }
                    } else if is_parameter_declaration(parent)
                        && parent.dot_dot_dot_token().is_some()
                        || is_rest_type_node(parent)
                        || is_named_tuple_member(parent) && parent.dot_dot_dot_token().is_some()
                    {
                        let unknown_type = self.unknown_type;
                        let array_type = self.create_array_type(unknown_type);
                        inferences.push(array_type);
                    } else if is_template_literal_type_span(parent) {
                        inferences.push(self.string_type);
                    } else if is_type_parameter_declaration(parent)
                        && is_mapped_type_node(parent.parent())
                    {
                        inferences.push(self.string_number_symbol_type);
                    } else if is_mapped_type_node(parent)
                        && parent.type_().is_some()
                        && skip_parentheses(parent.type_()) == declaration.parent()
                        && is_conditional_type_node(parent.parent())
                        && parent.parent().extends_type() == parent
                        && is_mapped_type_node(parent.parent().check_type())
                        && parent.parent().check_type().type_().is_some()
                    {
                        let check_mapped_type = parent.parent().check_type();
                        let node_type = self.get_type_from_type_node(check_mapped_type.type_());
                        let check_mapped_type_parameter = check_mapped_type.type_parameter();
                        let tp_symbol = self.get_symbol_of_declaration(check_mapped_type_parameter);
                        let source = self.get_declared_type_of_type_parameter(tp_symbol);
                        let target = if check_mapped_type_parameter.constraint().is_some() {
                            self.get_type_from_type_node(check_mapped_type_parameter.constraint())
                        } else {
                            self.string_number_symbol_type
                        };
                        let mapper = self.new_simple_type_mapper(source, target);
                        let instantiated = self.instantiate_type(node_type, mapper);
                        inferences.push(instantiated);
                    }
                }
            }
        }
        if !inferences.is_empty() {
            return self.get_intersection_type(&inferences);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:17690 getTypeParametersForTypeReferenceOrImport
    pub fn get_type_parameters_for_type_reference_or_import(&mut self, node: Node) -> Span<TypeId> {
        let t = self.get_type_from_type_node(node);
        if !self.is_error_type(t) {
            let symbol = self.get_resolved_symbol_or_nil(node);
            if symbol.is_some() {
                return self.get_type_parameters_for_type_and_symbol(t, symbol);
            }
        }
        List::NIL.all()
    }

    // Go: checker/checker.go:17701 getTypeParametersForTypeAndSymbol
    pub fn get_type_parameters_for_type_and_symbol(
        &mut self,
        t: TypeId,
        symbol: SymbolId,
    ) -> Span<TypeId> {
        if !self.is_error_type(t) {
            if symbol.flags().intersects(SymbolFlags::TYPE_ALIAS) {
                let type_parameters =
                    self.get(self.find_type_alias_links(symbol).type_parameters());
                if !type_parameters.is_empty() {
                    return type_parameters.all();
                }
            }
            if t.object_flags().intersects(ObjectFlags::REFERENCE) {
                return t.target_interface_type().local_type_parameters();
            }
        }
        List::NIL.all()
    }

    // Go: checker/checker.go:17715 getEffectiveTypeArgumentAtIndex
    pub fn get_effective_type_argument_at_index(
        &mut self,
        node: Node,
        type_parameters: &[TypeId],
        index: i32,
    ) -> TypeId {
        let type_arguments = node.type_arguments();
        if (index as usize) < type_arguments.len() {
            return self.get_type_from_type_node(type_arguments.get(index as usize));
        }
        self.get_effective_type_arguments(node, type_parameters)[index as usize]
    }

    // Go: checker/checker.go:17723 getConstraintOfIndexedAccess
    pub fn get_constraint_of_indexed_access(&mut self, t: TypeId) -> TypeId {
        if self.has_non_circular_base_constraint(t) {
            return self.get_constraint_from_indexed_access(t);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:17730 getConstraintFromIndexedAccess
    pub fn get_constraint_from_indexed_access(&mut self, t: TypeId) -> TypeId {
        let slot = t.as_indexed_access_type().resolved_constraint();
        let mut constraint = self.get(slot);
        if constraint.is_nil() {
            // The constraint is cached because it can be expensive to compute (e.g. when the index type is constrained
            // to a large union) and type relations may request it many times, such as once per constituent of a target union.
            let frame = self.begin_fact(slot);
            let mut value = self.compute_constraint_from_indexed_access(t);
            if value.is_nil() {
                value = self.no_constraint_type;
            }
            constraint = self.finish(frame, slot, value);
        }
        if constraint == self.no_constraint_type {
            return TypeId::NIL;
        }
        constraint
    }

    // Go: checker/checker.go:17743 computeConstraintFromIndexedAccess
    fn compute_constraint_from_indexed_access(&mut self, t: TypeId) -> TypeId {
        let d = t.as_indexed_access_type();
        if self.is_mapped_type_generic_indexed_access(t) {
            // For indexed access types of the form { [P in K]: E }[X], where K is non-generic and X is generic,
            // we substitute an instantiation of E where P is replaced with X.
            return self.substitute_indexed_mapped_type(d.object_type(), d.index_type());
        }
        let index_constraint = self.get_simplified_type_or_constraint(d.index_type());
        if index_constraint.is_some() && index_constraint != d.index_type() {
            let indexed_access = self.get_indexed_access_type_or_undefined(
                d.object_type(),
                index_constraint,
                d.access_flags(),
                Node::NIL,
                TypeAliasId::NIL,
            );
            if indexed_access.is_some() {
                return indexed_access;
            }
        }
        let object_constraint = self.get_simplified_type_or_constraint(d.object_type());
        if object_constraint.is_some() && object_constraint != d.object_type() {
            return self.get_indexed_access_type_or_undefined(
                object_constraint,
                d.index_type(),
                d.access_flags(),
                Node::NIL,
                TypeAliasId::NIL,
            );
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:17764 getConstraintOfConditionalType
    pub fn get_constraint_of_conditional_type(&mut self, t: TypeId) -> TypeId {
        if self.has_non_circular_base_constraint(t) {
            if self.is_restrictive_in_job(t) {
                if self.others_have_constraint(t) {
                    // Another job can get that one.
                    self.never_final();
                }
            } else if self.get_distributive_constraint(t).is_some() {
                self.need_distributive_constraint(t, true);
            }
            return self.get_constraint_from_conditional_type(t);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:17771 getConstraintFromConditionalType
    // The caller looks at `is_restrictive_in_job`.
    pub fn get_constraint_from_conditional_type(&mut self, t: TypeId) -> TypeId {
        let constraint = self.get_constraint_of_distributive_conditional_type(t);
        if constraint.is_some() {
            return constraint;
        }
        self.get_default_constraint_of_conditional_type(t)
    }

    // Go: checker/checker.go:17779 getDefaultConstraintOfConditionalType
    pub fn get_default_constraint_of_conditional_type(&mut self, t: TypeId) -> TypeId {
        let d = t.as_conditional_type();
        let mut resolved = self.get(d.resolved_default_constraint());
        if resolved.is_nil() {
            let frame = self.begin_fact(d.resolved_default_constraint());
            // An `any` branch of a conditional type would normally be viral - specifically, without special handling here,
            // a conditional type with a single branch of type `any` would be assignable to anything, since it's constraint would simplify to
            // just `any`. This result is _usually_ unwanted - so instead here we elide an `any` branch from the constraint type,
            // in effect treating `any` like `never` rather than `unknown` in this location.
            let true_constraint = self.get_inferred_true_type_from_conditional_type(t);
            let false_constraint = self.get_false_type_from_conditional_type(t);
            resolved = if self.is_type_any(true_constraint) {
                false_constraint
            } else if self.is_type_any(false_constraint) {
                true_constraint
            } else {
                self.get_union_type(&[true_constraint, false_constraint])
            };
            resolved = self.finish(frame, d.resolved_default_constraint(), resolved);
        }
        resolved
    }

    /// Go `c.cachedTypes[restrictiveInstantiation of t] == t` in
    /// getConstraintOfDistributiveConditionalType (checker.go:17707): is the
    /// conditional type `t` made by getRestrictiveInstantiation?
    ///
    /// Go marks also a type that is its own restrictive form, but only when
    /// somebody asked for that form (checker.go:25079). Rule `known`: only a
    /// question of this job counts (`is_restrictive_in_job`).
    fn is_restrictive_instantiation(&self, t: TypeId) -> bool {
        if self.shared_rules.known {
            return false;
        }
        let form = self.get(CachedType(CachedTypeKey {
            kind: CachedTypeKind::RESTRICTIVE_INSTANTIATION,
            type_id: t,
        }));
        form == t
    }

    // Go: checker/checker.go:17800 getConstraintOfDistributiveConditionalType
    // The caller looks at `is_restrictive_in_job`.
    pub fn get_constraint_of_distributive_conditional_type(&mut self, t: TypeId) -> TypeId {
        if self.is_restrictive_in_job(t) {
            self.ask_distributive_constraint(t);
            return TypeId::NIL;
        }
        self.get_distributive_constraint(t)
    }

    /// The constraint of the distributive conditional type `t` when nobody has
    /// asked for the restrictive form that it is, or nil.
    pub fn get_distributive_constraint(&mut self, t: TypeId) -> TypeId {
        let slot = t
            .as_conditional_type()
            .resolved_constraint_of_distributive();
        let mut constraint = self.get(slot);
        if constraint.is_nil() {
            let frame = self.begin_fact(slot);
            constraint = self.compute_constraint_of_distributive_conditional_type(t);
            constraint = self.finish(frame, slot, constraint);
        }
        if constraint == self.no_constraint_type {
            return TypeId::NIL;
        }
        self.ask_distributive_constraint(t);
        constraint
    }

    /// The constraint of the check type of the conditional type `t`, or nil. It
    /// is another type than the check type.
    fn constraint_of_check_type(&mut self, t: TypeId) -> TypeId {
        let check_type = t.as_conditional_type().check_type();
        let mut constraint = self.get_simplified_type(check_type, false /*writing*/);
        if constraint == check_type {
            constraint = self.get_constraint_of_type(constraint);
            // This constraint goes into another type, so its base is not enough.
            if check_type.flags().intersects(TypeFlags::CONDITIONAL)
                && self.has_asked_constraint(check_type)
                && self.get_distributive_constraint(check_type).is_some()
            {
                self.need_distributive_constraint(check_type, false);
            }
        }
        if constraint == check_type {
            return TypeId::NIL;
        }
        constraint
    }

    /// The part of Go `getConstraintOfDistributiveConditionalType` that runs
    /// once for each type.
    fn compute_constraint_of_distributive_conditional_type(&mut self, t: TypeId) -> TypeId {
        let d = t.as_conditional_type();
        {
            // Check if we have a conditional type of the form 'T extends U ? X : Y', where T is a constrained
            // type parameter. If so, create an instantiation of the conditional type where T is replaced
            // with its constraint. We do this because if the constraint is a union type it will be distributed
            // over the conditional type and possibly reduced. For example, 'T extends undefined ? never : T'
            // removes 'undefined' from T.
            // We skip returning a distributive constraint for a restrictive instantiation of a conditional type
            // as the constraint for all type params (check type included) have been replace with `unknown`, which
            // is going to produce even more false positive/negative results than the distribute constraint already does.
            // Please note: the distributive constraint is a kludge for emulating what a negated type could to do filter
            // a union - once negated types exist and are applied to the conditional false branch, this "constraint"
            // likely doesn't need to exist.
            if d.root().is_distributive() && !self.is_restrictive_instantiation(t) {
                let constraint = self.constraint_of_check_type(t);
                if constraint.is_some() {
                    let mapper =
                        self.prepend_type_mapping(d.root().check_type(), constraint, d.mapper());
                    let instantiated = self.get_conditional_type_instantiation(
                        t,
                        mapper,
                        true, /*forConstraint*/
                        TypeAliasId::NIL,
                    );
                    if !instantiated.flags().intersects(TypeFlags::NEVER) {
                        return instantiated;
                    }
                }
            }
        }
        self.no_constraint_type
    }

    // Go: checker/checker.go:17835 getDeclaredTypeOfClassOrInterface
    pub fn get_declared_type_of_class_or_interface(&mut self, symbol: SymbolId) -> TypeId {
        let declared_type = self.declared_type_links(symbol).declared_type();
        let mut t = self.get(declared_type);
        if t.is_nil() {
            let kind = if symbol.flags().intersects(SymbolFlags::CLASS) {
                ObjectFlags::CLASS
            } else {
                ObjectFlags::INTERFACE
            };
            // Other threads must not see the type without its type parameters.
            let frame = self.begin();
            t = self.new_object_type(kind, symbol);
            self.set_unfinished(declared_type, t);
            let reads = self.open_reads();
            let outer_type_parameters =
                self.get_outer_type_parameters_of_class_or_interface(symbol);
            // A function around the class can get type parameters from its
            // context. Then the type comes with the context.
            let is_final = reads == self.open_reads();
            let outer_type_parameter_count = outer_type_parameters.len();
            let type_parameters = self
                .append_local_type_parameters_of_class_or_interface_or_type_alias(
                    outer_type_parameters,
                    symbol,
                );
            // A class or interface is generic if it has type parameters or a "this" type. We always give classes a "this" type
            // because it is not feasible to analyze all members to determine if the "this" type escapes the class (in particular,
            // property types inferred from initializers and method return types inferred from return statements are very hard
            // to exhaustively analyze). We give interfaces a "this" type if we can't definitely determine that they are free of
            // "this" references.
            // PORT: Go `typeParameters != nil`. The Go helpers only return a
            // non-nil slice when it has elements, so this checks for elements.
            if !type_parameters.is_empty()
                || kind == ObjectFlags::CLASS
                || !self.is_thisless_interface(symbol)
            {
                t.set_object_flags(t.object_flags() | ObjectFlags::REFERENCE);
                let this_type = self.new_type_parameter(symbol);
                this_type.as_type_parameter().set_is_this_type(true);
                this_type.type_parameter_constraint().init(t);
                let mut all_type_parameters = type_parameters;
                all_type_parameters.push(this_type);
                t.set_this_type(this_type);
                t.set_all_type_parameters(self.list(&all_type_parameters));
                t.set_outer_type_parameter_count(outer_type_parameter_count as i32);
                let type_parameters = t.type_parameters();
                t.resolved_type_arguments()
                    .init(self.list(&type_parameters));
                t.set_target(t);
                let key = instantiation_key(t.bits(), get_type_list_key(&type_parameters));
                let _ = self.set_final(Instantiation(key, 0), t);
            }
            t = if is_final {
                self.finish_final(frame, declared_type, t)
            } else {
                self.finish(frame, declared_type, t)
            };
        }
        t
    }

    /**
     * Returns true if the interface given by the symbol is free of "this" references.
     *
     * Specifically, the result is true if the interface itself contains no references
     * to "this" in its body, if all base types are interfaces,
     * and if none of the base interfaces have a "this" type.
     */
    // Go: checker/checker.go:17872 isThislessInterface
    fn is_thisless_interface(&mut self, symbol: SymbolId) -> bool {
        for declaration in symbol.declarations() {
            if is_interface_declaration(declaration) {
                if declaration.flags().intersects(NodeFlags::CONTAINS_THIS) {
                    return false;
                }
                let base_type_nodes = get_extends_heritage_clause_elements(declaration);
                for node in base_type_nodes {
                    let name = get_heritage_clause_element_name(node);
                    if is_entity_name(name) || is_entity_name_expression(name) {
                        let base_symbol = self.resolve_entity_name(
                            name,
                            SymbolFlags::TYPE,
                            true, /*ignoreErrors*/
                            false,
                            Node::NIL,
                        );
                        if self.has_frames() && self.low() == 0 {
                            // A circle of imports: who asks first decides
                            // which names are found, and finds its errors.
                            self.first_decides();
                        }
                        if base_symbol.is_nil()
                            || !base_symbol.flags().intersects(SymbolFlags::INTERFACE)
                        {
                            return false;
                        }
                        let declared = self.get_declared_type_of_class_or_interface(base_symbol);
                        if self.has_frames()
                            && self.is_unfinished(
                                self.declared_type_links(base_symbol).declared_type(),
                            )
                        {
                            // A circle of interfaces (TS2310): the one that is
                            // asked for first decides which get a `this` type.
                            // The declared type is public at once, so the
                            // other files do not see that it is a question.
                            self.reach_limit();
                        }
                        if declared.as_interface_type().this_type().is_some() {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

// Go: checker/checker.go:17893 CacheHashKey
// PORT: Go `CacheHashKey` is an `xxh3.Uint128` (`{Hi, Lo uint64}`). It is
// 4-byte aligned so cache entries with a 4-byte value take 20 bytes, not 24.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C, packed(4))]
pub struct CacheHashKey {
    pub hi: u64,
    pub lo: u64,
}

// PORT: the key is already a hash, so map hashing feeds only its low half to
// the hasher. Equality still compares both halves. No code depends on the
// iteration order of maps with these keys.
impl std::hash::Hash for CacheHashKey {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(self.lo);
    }
}

impl CacheHashKey {
    // Go: checker/checker.go:17895 CacheHashKey.IsZero
    pub fn is_zero(&self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    /// Go `CacheHashKey(xxh3.HashString128(c))` of one character. A hashed
    /// key is never so small.
    #[must_use]
    pub const fn special(c: u8) -> Self {
        Self {
            hi: 0,
            lo: (c as u64) << 32,
        }
    }
}

/// Go `CacheHashKey(xxh3.HashString128(text))`.
pub fn text_key(text: &str) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_string(text);
    b.hash()
}

// Go: checker/checker.go:17899 keyBuilder
// PORT: Go puts the bytes of a key in a buffer and hashes them with xxh3.
// Nothing prints or sorts a key, so another good hash gives the same program.
// PERF: this one has no buffer. A write is one 64-bit word, mixed into both
// halves of the key with one multiplication each. The high 3 bits of a word
// tell what it is, so two different keys never write the same words.
#[derive(Clone, Copy, Debug)]
pub struct KeyBuilder {
    hi: u64,
    lo: u64,
}

impl Default for KeyBuilder {
    // Digits of pi, as the factors below.
    #[inline(always)]
    fn default() -> Self {
        Self {
            hi: 0x243f_6a88_85a3_08d3,
            lo: 0x1319_8a2e_0370_7344,
        }
    }
}

impl KeyBuilder {
    // 0 is a number.
    const BYTE: u64 = 1 << 61;
    const TYPE: u64 = 2 << 61;
    const TYPES: u64 = 3 << 61;
    const TEXT: u64 = 4 << 61;
    const ALIAS: u64 = 5 << 61;
    const ONLY_TYPES: u64 = 6 << 61;

    // Go: checker/checker.go:17905 keyBuilder.hash
    #[inline(always)]
    pub fn hash(&self) -> CacheHashKey {
        CacheHashKey {
            hi: self.hi,
            lo: self.lo,
        }
    }

    #[inline(always)]
    fn write_word(&mut self, word: u64) {
        let mix = |half: u64, factor: u64| {
            let product = u128::from(half ^ word) * u128::from(factor);
            (product >> 64) as u64 ^ product as u64
        };
        self.hi = mix(self.hi, 0xa409_3822_299f_31d1);
        self.lo = mix(self.lo, 0x9e37_79b9_7f4a_7c15);
    }

    // Go: checker/checker.go:17925 keyBuilder.writeByte
    #[inline]
    pub fn write_byte(&mut self, c: u8) {
        self.write_word(Self::BYTE | u64::from(c));
    }

    // Go: checker/checker.go:17933 keyBuilder.writeString
    // PORT: with the length, so a key with two strings needs no more.
    pub fn write_string(&mut self, s: &str) {
        let (words, rest) = s.as_bytes().as_chunks::<8>();
        self.write_word(Self::TEXT | s.len() as u64);
        for &word in words {
            self.write_word(u64::from_le_bytes(word));
        }
        if !rest.is_empty() {
            self.write_word(rest.iter().fold(0, |word, &c| word << 8 | u64::from(c)));
        }
    }

    // Go: checker/checker.go:17944 keyBuilder.writeUint32
    #[inline]
    pub fn write_uint32(&mut self, v: u32) {
        self.write_word(Self::TYPE | u64::from(v));
    }

    // Go: checker/checker.go:17952 keyBuilder.writeUint64
    #[inline]
    pub fn write_uint64(&mut self, v: u64) {
        self.write_word(v);
    }

    // Go: checker/checker.go:17960 keyBuilder.writeInt
    pub fn write_int(&mut self, value: i32) {
        self.write_uint64(value as i64 as u64);
    }

    // Go: checker/checker.go:17964 keyBuilder.writeSymbol
    pub fn write_symbol(&mut self, s: SymbolId) {
        self.write_uint64(get_symbol_id(s));
    }

    // Go: checker/checker.go:17968 keyBuilder.writeType
    // PORT: Go writes `t.id`. The handle is as unique and needs no read of `t`.
    #[inline]
    pub fn write_type(&mut self, t: TypeId) {
        self.write_uint32(t.bits());
    }

    // Go: checker/checker.go:17972 keyBuilder.writeTypes
    #[inline(always)]
    pub fn write_types(&mut self, types: &[TypeId]) {
        self.write_type_list(Self::TYPES, types);
    }

    // PERF: the first word has the length and the first type. The other words
    // of a long list have two types. A short list was often just written, type
    // by type, and a read of two types at once waits until both are in the
    // cache.
    #[inline(always)]
    fn write_type_list(&mut self, tag: u64, types: &[TypeId]) {
        let word = |a: u64, b: TypeId| a << 32 | u64::from(b.bits());
        let first = types.first().copied().unwrap_or_default();
        self.write_word(tag | word(types.len() as u64, first));
        let mut rest = types.get(1..).unwrap_or_default();
        if rest.len() > 7 {
            let (pairs, last) = rest.as_chunks::<2>();
            for &[a, b] in pairs {
                self.write_word(word(a.bits().into(), b));
            }
            rest = last;
        }
        for t in rest {
            self.write_word(t.bits().into());
        }
    }

    // Go: checker/checker.go:17980 keyBuilder.writeAlias
    // PORT: Go writes a zero for no alias. Here `get_type_list_key` has a tag.
    #[inline]
    pub fn write_alias(&mut self, alias: TypeAliasId) {
        if alias.is_some() {
            self.write_alias_parts(alias.symbol(), &alias.type_arguments());
        }
    }

    /// `write_alias` of an alias that is not built yet.
    #[inline]
    fn write_alias_parts(&mut self, symbol: SymbolId, type_arguments: &[TypeId]) {
        self.write_word(Self::ALIAS | get_symbol_id(symbol));
        self.write_types(type_arguments);
    }

    // Go: checker/checker.go:17990 keyBuilder.writeGenericTypeReferences
    // PORT: false when a type parameter has a constraint, which Go tests before
    // (`Checker::get_relation_key`).
    pub fn write_generic_type_references(
        &mut self,
        c: &mut Checker,
        source: TypeId,
        target: TypeId,
        ignore_constraints: bool,
    ) -> bool {
        let mut type_parameters: Vec<TypeId> = Vec::new();
        let mut write = |ref_| {
            self.write_type_reference_for_key(c, ref_, ignore_constraints, &mut type_parameters)
        };
        write(source) && write(target)
    }

    // PORT: the recursive `writeTypeReference` closure inside Go
    // `keyBuilder.writeGenericTypeReferences`, with its captured variables
    // passed explicitly. It begins with the `,` that Go writes before the target.
    fn write_type_reference_for_key(
        &mut self,
        c: &mut Checker,
        ref_: TypeId,
        ignore_constraints: bool,
        type_parameters: &mut Vec<TypeId>,
    ) -> bool {
        self.write_byte(b',');
        self.write_type(ref_.target());
        for t in c.get(ref_.as_type_reference().resolved_type_arguments()) {
            if t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                if !ignore_constraints && c.get_constraint_of_type_parameter(t).is_some() {
                    return false;
                }
                let index = match type_parameters.iter().position(|&p| p == t) {
                    Some(index) => index,
                    None => {
                        let index = type_parameters.len();
                        type_parameters.push(t);
                        index
                    }
                };
                self.write_byte(b'=');
                self.write_int(index as i32);
            } else if !c.could_contain_type_variables(t) {
                self.write_byte(b'-');
                self.write_type(t);
            } else {
                self.write_byte(b'<');
                if !self.write_type_reference_for_key(c, t, ignore_constraints, type_parameters) {
                    return false;
                }
                self.write_byte(b'>');
            }
        }
        true
    }

    // Go: checker/checker.go:18019 keyBuilder.writeNodeId
    // PORT: Go `ast.NodeId` is a `uint64` (`get_node_id` returns `u64`).
    pub fn write_node_id(&mut self, id: u64) {
        self.write_uint64(id);
    }

    // Go: checker/checker.go:18023 keyBuilder.writeNode
    pub fn write_node(&mut self, node: Node) {
        if node.is_some() {
            self.write_node_id(get_node_id(node));
        }
    }
}

/// The key of one instantiation of `target` in `Checker::instantiations`. Go
/// has a map for each target, with only `key` in it. `target` is the handle
/// of the target type or conditional root, or of the alias symbol.
#[must_use]
pub fn instantiation_key(target: u32, key: CacheHashKey) -> CacheHashKey {
    let mix = u64::from(target).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    CacheHashKey {
        hi: key.hi ^ mix,
        lo: key.lo.wrapping_add(mix.rotate_left(32)),
    }
}

// Go: checker/checker.go:18029 getTypeListKey
// PORT: never equal to `get_type_instantiation_key` with no alias. The
// declared type of a type alias has this key, so Go makes the instantiation
// with its own type parameters again.
pub fn get_type_list_key(types: &[TypeId]) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_type_list(KeyBuilder::ONLY_TYPES, types);
    b.hash()
}

// Go: checker/checker.go:18035 getAliasKey
pub fn get_alias_key(alias: TypeAliasId) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_alias(alias);
    b.hash()
}

// Go: checker/checker.go:18041 getUnionKey
pub fn get_union_key(types: &[TypeId], origin: TypeId, alias: TypeAliasId) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    if origin.is_nil() {
        b.write_types(types);
    } else if origin.flags().intersects(TypeFlags::UNION) {
        b.write_byte(b'|');
        b.write_types(&origin.types());
    } else if origin.flags().intersects(TypeFlags::INTERSECTION) {
        b.write_byte(b'&');
        b.write_types(&origin.types());
    } else if origin.flags().intersects(TypeFlags::INDEX) {
        // origin type id alone is insufficient, as `keyof x` may resolve to multiple WIP values while `x` is still resolving
        b.write_byte(b'#');
        b.write_type(origin);
        b.write_byte(b'|');
        b.write_types(types);
    } else {
        panic!("Unhandled case in getUnionKey");
    }
    b.write_alias(alias);
    b.hash()
}

// Go: checker/checker.go:18065 getIntersectionKey
pub fn get_intersection_key(
    types: &[TypeId],
    flags: IntersectionFlags,
    alias: TypeAliasId,
) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_types(types);
    if !flags.intersects(IntersectionFlags::NO_CONSTRAINT_REDUCTION) {
        b.write_alias(alias);
    } else {
        b.write_byte(b'*');
    }
    b.hash()
}

// Go: checker/checker.go:18076 getTupleKey
pub fn get_tuple_key(element_infos: &[TupleElementInfo], readonly: bool) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    for e in element_infos {
        if e.flags().intersects(ElementFlags::REQUIRED) {
            b.write_byte(b'#');
        } else if e.flags().intersects(ElementFlags::OPTIONAL) {
            b.write_byte(b'?');
        } else if e.flags().intersects(ElementFlags::REST) {
            b.write_byte(b'.');
        } else {
            b.write_byte(b'*');
        }
        if e.labeled_declaration().is_some() {
            b.write_node(e.labeled_declaration());
        }
    }
    if readonly {
        b.write_byte(b'!');
    }
    b.hash()
}

// Go: checker/checker.go:18099 getTypeAliasInstantiationKey
pub fn get_type_alias_instantiation_key(
    type_arguments: &[TypeId],
    alias: TypeAliasId,
) -> CacheHashKey {
    get_type_instantiation_key(type_arguments, alias, false)
}

// Go: checker/checker.go:18103 getTypeInstantiationKey
pub fn get_type_instantiation_key(
    type_arguments: &[TypeId],
    alias: TypeAliasId,
    single_signature: bool,
) -> CacheHashKey {
    let alias_type_arguments = alias.type_arguments();
    type_instantiation_key_parts(
        type_arguments,
        alias
            .is_some()
            .then(|| (alias.symbol(), &alias_type_arguments[..])),
        single_signature,
    )
}

/// Go `getTypeInstantiationKey` and `getConditionalTypeKey`, which have the
/// same body: `writeTypes(typeArguments)`, `writeAlias(alias)` and then
/// `'!'` when `flag`. The alias is given as its symbol and type arguments,
/// so a caller can hash an alias that it has not built yet.
#[inline]
pub fn type_instantiation_key_parts(
    type_arguments: &[TypeId],
    alias: Option<(SymbolId, &[TypeId])>,
    flag: bool,
) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_types(type_arguments);
    if let Some((symbol, alias_type_arguments)) = alias {
        b.write_alias_parts(symbol, alias_type_arguments);
    }
    if flag {
        b.write_byte(b'!');
    }
    b.hash()
}

// Go: checker/checker.go:18113 getIndexedAccessKey
pub fn get_indexed_access_key(
    object_type: TypeId,
    index_type: TypeId,
    access_flags: AccessFlags,
    alias: TypeAliasId,
) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_type(object_type);
    b.write_type(index_type);
    b.write_uint32(access_flags.0);
    b.write_alias(alias);
    b.hash()
}

// Go: checker/checker.go:18122 getTemplateTypeKey
pub fn get_template_type_key(texts: &[&str], types: &[TypeId]) -> CacheHashKey {
    let mut b = KeyBuilder::default();
    b.write_types(types);
    for s in texts {
        b.write_string(s);
    }
    b.hash()
}

// Go: checker/checker.go:18136 getConditionalTypeKey
pub fn get_conditional_type_key(
    type_arguments: &[TypeId],
    alias: TypeAliasId,
    for_constraint: bool,
) -> CacheHashKey {
    get_type_instantiation_key(type_arguments, alias, for_constraint)
}

/// What `Checker::is_type_reference_with_generic_arguments` finds.
#[derive(Default)]
struct Parameters {
    /// A type argument is a type parameter, or a reference that has one.
    any: bool,
    /// The base constraint of one of them is not known yet.
    lacks_constraint: bool,
}

impl Checker {
    // Go: checker/checker.go:18146 getRelationKey
    // PORT: perf. A plain key is returned as its key bytes, not hashed (see
    // `RelationKey`). The key of two references without a type parameter is
    // plain too: the target and the arguments of a reference decide its id
    // (`relation_id`).
    #[inline]
    pub fn get_relation_key(
        &mut self,
        source: TypeId,
        target: TypeId,
        intersection_state: IntersectionState,
        is_identity: bool,
        ignore_constraints: bool,
    ) -> (RelationKey, bool) {
        let (mut source, mut target) = (source, target);
        // The order of the ids, as in Go, and not of the places in memory: a
        // generic key names the type parameters by their position, so the order
        // decides which pairs have one key.
        if is_identity {
            if source.number() > target.number() {
                std::mem::swap(&mut source, &mut target);
            }
            if self.has_frames() && self.age_decides_error(source, target) {
                self.first_decides();
            }
        }
        let (mut source_id, mut target_id) = (source.id(), target.id());
        if let Some(source_has_parameter) = self.generic_arguments(source, ignore_constraints)
            && let Some(target_has_parameter) = self.generic_arguments(target, ignore_constraints)
        {
            if source_has_parameter || target_has_parameter {
                return self.generic_relation_key(
                    source,
                    target,
                    intersection_state,
                    ignore_constraints,
                );
            }
            if source.is_clone() {
                source_id = self.relation_id(source);
            }
            if target.is_clone() {
                target_id = self.relation_id(target);
            }
        }
        (
            RelationKey::of_ids(
                source_id.into(),
                target_id.into(),
                intersection_state.0.into(),
            ),
            false,
        )
    }

    /// Go asks the older one of two types first for the constraints of its type
    /// parameters, and the other one only when the older one is a generic
    /// reference. To ask for a constraint that is being computed is an error.
    /// True: only one of the two orders has it, so the file that has made the
    /// older type decides.
    fn age_decides_error(&mut self, source: TypeId, target: TypeId) -> bool {
        if !(self.type_resolutions.iter()).any(TypeResolution::is_of_base_constraint) {
            return false;
        }
        let [mut source_asks, mut target_asks] = [false; 2];
        let source_is_generic = self.is_generic_reference(source, 4, &mut source_asks);
        let target_is_generic = self.is_generic_reference(target, 4, &mut target_asks);
        (source_asks || source_is_generic && target_asks)
            != (target_asks || target_is_generic && source_asks)
    }

    /// `is_type_reference_with_generic_arguments`, but it asks for no constraint.
    /// `asks_open`: that one asks for a constraint that is being computed.
    fn is_generic_reference(&mut self, t: TypeId, max_depth: i32, asks_open: &mut bool) -> bool {
        self.is_non_deferred_type_reference(t)
            && self.get_type_arguments(t).into_iter().all(|t| {
                if t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                    *asks_open |= self.type_resolutions.iter().any(|open| {
                        open.is_of_base_constraint() && open.target == TypeSystemEntity::Type(t)
                    });
                    return true;
                }
                !self.could_contain_type_variables(t)
                    || max_depth > 0 && self.is_generic_reference(t, max_depth - 1, asks_open)
            })
    }

    /// The branch of Go `getRelationKey` for references with a type parameter,
    /// out of line. True: the type parameter has a constraint.
    #[inline(never)]
    fn generic_relation_key(
        &mut self,
        source: TypeId,
        target: TypeId,
        intersection_state: IntersectionState,
        ignore_constraints: bool,
    ) -> (RelationKey, bool) {
        let mut b = KeyBuilder::default();
        if !b.write_generic_type_references(self, source, target, ignore_constraints) {
            let key = RelationKey::plain(source, target, intersection_state);
            return (key, true);
        }
        b.write_uint32(intersection_state.0);
        (RelationKey::generic(b.hash()), false)
    }

    /// The id of the reference that `t` is a copy of (`clone_type_reference`): Go
    /// gives both the same key.
    #[inline(never)]
    fn relation_id(&mut self, t: TypeId) -> u32 {
        let type_arguments = self.get(t.as_type_reference().resolved_type_arguments());
        let key = instantiation_key(t.target().bits(), get_type_list_key(&type_arguments));
        let original = self.get(Instantiation(key, 0));
        debug_assert!(original.is_some(), "a copy of a deferred reference");
        let named = if original.is_some() { original } else { t };
        named.id()
    }

    /// Go `isTypeReferenceWithGenericArguments` as `get_relation_key` asks for
    /// it. `None`: no. `Some(true)`: yes, and a type argument is a type
    /// parameter, or a reference that has one.
    #[inline]
    fn generic_arguments(&mut self, t: TypeId, ignore_constraints: bool) -> Option<bool> {
        if !self.is_non_deferred_type_reference(t) {
            return None;
        }
        // PORT: memo, no Go counterpart. A non-deferred reference keeps its
        // non-empty resolved list for good, and the result depends only on
        // that list, so the walk runs once per type. Relation keys ask this
        // on every comparison. But Go asks for the constraints each time, and
        // that shows until they are there: this can close the circle of one.
        if t.generic_arguments_known() && (ignore_constraints || t.constraints_known()) {
            return t.has_generic_arguments().then(|| t.has_type_parameters());
        }
        self.find_generic_arguments(t, ignore_constraints)
    }

    /// The first question of `generic_arguments` for `t`, and each one until the
    /// constraints are known.
    #[inline(never)]
    fn find_generic_arguments(&mut self, t: TypeId, ignore_constraints: bool) -> Option<bool> {
        let mut found = Parameters::default();
        let result =
            self.is_type_reference_with_generic_arguments(t, 4, ignore_constraints, &mut found);
        if !self
            .get(t.as_type_reference().resolved_type_arguments())
            .is_empty()
        {
            let shared = self.has_frames();
            t.put_has_generic_arguments(result, shared);
            t.put_has_type_parameters(found.any, shared);
            t.put_generic_arguments_known(true, shared);
            if !found.lacks_constraint {
                t.put_constraints_known(true, shared);
            }
        }
        result.then_some(found.any)
    }

    // Go: checker/checker.go:18168 isTypeReferenceWithGenericArguments
    // Return true if the given type is a non-deferred type reference for which every type argument is either
    // a type parameter, a type that doesn't contain type variables, or itself a non-deferred type reference
    // that satisfies these conditions.
    // PORT: Go also notes if a type argument has a constraint. Here
    // `write_generic_type_references` finds it. This asks for the constraints
    // when Go does, because the first question for one can make types.
    fn is_type_reference_with_generic_arguments(
        &mut self,
        t: TypeId,
        max_depth: i32,
        ignore_constraints: bool,
        found: &mut Parameters,
    ) -> bool {
        self.is_non_deferred_type_reference(t)
            && self.get_type_arguments(t).into_iter().all(|t| {
                if t.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                    found.any = true;
                    if !ignore_constraints {
                        self.get_constraint_of_type_parameter(t);
                    }
                    found.lacks_constraint |= t.resolved_base_constraint().ready().is_none();
                    return true;
                }
                !self.could_contain_type_variables(t)
                    || max_depth > 0
                        && self.is_type_reference_with_generic_arguments(
                            t,
                            max_depth - 1,
                            ignore_constraints,
                            found,
                        )
            })
    }

    // Go: checker/checker.go:18187 isNonDeferredTypeReference
    pub fn is_non_deferred_type_reference(&self, t: TypeId) -> bool {
        t.object_flags().intersects(ObjectFlags::REFERENCE) && t.node().is_nil()
    }

    // Go: checker/checker.go:18191 isNullOrUndefined
    pub fn is_null_or_undefined(&mut self, node: Node) -> bool {
        let expr = skip_parentheses(node);
        match expr.kind() {
            SyntaxKind::NullKeyword => true,
            SyntaxKind::Identifier => self.get_resolved_symbol(expr) == self.undefined_symbol,
            _ => false,
        }
    }

    // Go: checker/checker.go:18202 checkRightHandSideOfForOf
    pub fn check_right_hand_side_of_for_of(&mut self, statement: Node) -> TypeId {
        let use_ = if statement.await_modifier().is_some() {
            IterationUse::FOR_AWAIT_OF
        } else {
            IterationUse::FOR_OF
        };
        let expression_type = self.check_non_null_expression(statement.expression());
        let undefined_type = self.undefined_type;
        self.check_iterated_type_or_element_type(
            use_,
            expression_type,
            undefined_type,
            statement.expression(),
        )
    }

    // Return the inferred type for a binding element
    // Go: checker/checker.go:18208 getTypeForBindingElement
    pub fn get_type_for_binding_element(&mut self, declaration: Node) -> TypeId {
        let check_mode = if has_dot_dot_dot_token(declaration) {
            CheckMode::REST_BINDING_ELEMENT
        } else {
            CheckMode::NORMAL
        };
        let parent_type = self.get_type_for_binding_element_parent(
            declaration.parent().parent(),
            declaration,
            check_mode,
        );
        if parent_type.is_some() {
            return self.get_binding_element_type_from_parent_type(
                declaration,
                parent_type,
                false, /*noTupleBoundsCheck*/
            );
        }
        TypeId::NIL
    }

    /// Is this a parameter that has its type only from an initializer? Then the
    /// rule of `get_type_of_initializer_for` is for the elements of its pattern.
    fn has_type_of_initializer(&self, node: Node) -> bool {
        self.shared_rules.known
            && is_parameter_declaration(node)
            && node.type_().is_nil()
            && node.initializer().is_some()
            && !is_parameter_typed_by_context(node)
    }

    /// Does `t`, the type of a binding pattern, get an error when it is widened?
    /// Its flags do not tell that for the types of its properties.
    fn has_widening_part(&mut self, t: TypeId) -> bool {
        let flags = t.object_flags();
        flags.intersects(ObjectFlags::CONTAINS_WIDENING_TYPE)
            || flags.intersects(ObjectFlags::OBJECT_LITERAL)
                && self
                    .get_properties_of_object_type(t)
                    .into_iter()
                    .any(|property| {
                        let t = self.get_type_of_symbol(property);
                        self.has_widening_part(t)
                    })
    }

    /// In a store the check of a signature can run after the call around it
    /// (`Once::Signature`). Go has the context of the first candidate there, and
    /// only the type of the symbol of the parameter `node` still comes from it.
    pub(super) fn comes_after_call(&self, node: Node) -> bool {
        self.has_frames()
            && is_parameter_typed_by_context(node)
            && self.get(ContextChecked(node.parent())) != NodeCheckFlags::NONE
            && !self.is_unfinished(ContextChecked(node.parent()))
    }

    /// Rule `known`: the type of `parameter` for `element` of its pattern, or for
    /// the narrowing by the whole pattern when `element` is nil.
    ///
    /// Go reads the type of the parameter when this checker has asked for it
    /// before. That type is widened: `{}` takes in all other parts of a union,
    /// and a property that only a part has is missing. Else Go takes the type of
    /// the initializer. In a store another job can have asked. So this gives the
    /// type of the initializer. When the element gets another answer from the
    /// widened type, each job finds out itself, and when the type of the parameter
    /// is known, the file is checked alone.
    fn get_type_of_initializer_for(&mut self, parameter: Node, element: Node) -> TypeId {
        let t = self.get_type_for_variable_like_declaration(
            parameter,
            false, /*includeOptionality*/
            CheckMode::NORMAL,
        );
        if t.is_nil() || self.strict_null_checks && is_optional_declaration(parameter) {
            return t;
        }
        let widened = self.get_widened_type(t);
        if widened != t && !self.is_same_for_element(t, widened, element) {
            self.never_final();
            let symbol = self.get_symbol_of_declaration(parameter);
            let known = self.peek(self.value_symbol_links(symbol).resolved_type());
            if known.is_some() {
                self.first_decides();
            }
        }
        t
    }

    /// See `get_type_of_initializer_for`. The type of a name is widened, too.
    fn is_same_for_element(&mut self, t: TypeId, widened: TypeId, element: Node) -> bool {
        if element.is_nil() {
            return !t.flags().intersects(TypeFlags::UNION);
        }
        if !is_object_binding_pattern(element.parent()) {
            return false;
        }
        if has_dot_dot_dot_token(element) {
            let mut properties = self.get_properties_of_type(t).into_iter();
            return properties.all(|property| {
                let other = self.get_property_of_type(widened, property.name());
                other.is_some()
                    && self.get_type_of_symbol(other) == self.get_type_of_symbol(property)
            });
        }
        let name = element.property_name_or_name();
        if is_binding_pattern(name) {
            return false;
        }
        let key = self.get_literal_type_from_property_name(name);
        if !self.is_type_usable_as_property_name(key) {
            return false;
        }
        let name = self.get_property_name_from_type_as_name(key);
        let a = self.get_property_of_type(t, name);
        let b = self.get_property_of_type(widened, name);
        let is_optional = |property: SymbolId| property.flags().intersects(SymbolFlags::OPTIONAL);
        if a.is_nil() || b.is_nil() || is_optional(a) != is_optional(b) {
            return false;
        }
        let (a, b) = (self.get_type_of_symbol(a), self.get_type_of_symbol(b));
        if a == b {
            return true;
        }
        if element.initializer().is_some() {
            // The type of the name is a union with the type of the default.
            return false;
        }
        let pattern = element.name();
        if is_binding_pattern(pattern) {
            let mut elements = pattern.elements().iter();
            return !a.flags().intersects(TypeFlags::UNION)
                && elements.all(|element| self.is_same_for_element(a, b, element));
        }
        self.get_widened_type(a) == self.get_widened_type(b)
            && !(self.no_implicit_any && !self.strict_null_checks && self.has_widening_part(a))
    }

    // Return the type of a binding element parent. We check SymbolLinks first to see if a type has been
    // assigned by contextual typing.
    // PORT: `element` is the one that asks, or nil for the whole pattern.
    // Go: checker/checker.go:18219 getTypeForBindingElementParent
    pub fn get_type_for_binding_element_parent(
        &mut self,
        node: Node,
        element: Node,
        check_mode: CheckMode,
    ) -> TypeId {
        if check_mode == CheckMode::NORMAL && self.has_type_of_initializer(node) {
            return self.get_type_of_initializer_for(node, element);
        }
        let is_after_call = check_mode != CheckMode::NORMAL && self.comes_after_call(node);
        // Rule `known`: Go reads the type of the symbol when somebody has asked
        // for it before. That type is widened, and an error about the default of
        // an element is lost.
        let can_widen = self.shared_rules.known
            && check_mode == CheckMode::NORMAL
            && node.type_().is_nil()
            && !is_parameter_typed_by_context(node)
            && self.no_implicit_any
            && !self.strict_null_checks
            && has_default(node.name());
        if can_widen {
            self.never_final();
        }
        if check_mode == CheckMode::NORMAL || is_after_call {
            // We can use a cached resolved type if no optionality was included in that type.
            let symbol = self.get_symbol_of_declaration(node);
            if symbol.is_some() {
                let resolved_type = self.get(self.value_symbol_links(symbol).resolved_type());
                if resolved_type.is_some()
                    && !(self.strict_null_checks && is_optional_declaration(node))
                {
                    if can_widen {
                        let own =
                            self.get_type_for_variable_like_declaration(node, false, check_mode);
                        if own != resolved_type && self.has_widening_part(own) {
                            self.first_decides();
                        }
                    }
                    return resolved_type;
                }
            }
        }
        self.get_type_for_variable_like_declaration(
            node, false, /*includeOptionality*/
            check_mode,
        )
    }
}

/// Does an element of `pattern`, or of a pattern in it, have a default?
fn has_default(pattern: Node) -> bool {
    is_binding_pattern(pattern)
        && pattern.elements().iter().any(|element| {
            is_binding_element(element)
                && (element.initializer().is_some() || has_default(element.name()))
        })
}

/// Does assignParameterType (checker.go:10673) give this parameter its type?
fn is_parameter_typed_by_context(node: Node) -> bool {
    is_parameter_declaration(node)
        && node.type_().is_nil()
        && (is_function_expression_or_arrow_function(node.parent())
            || is_object_literal_method(node.parent()))
}

#[cfg(test)]
mod key_hash_tests {
    use super::*;
    use std::collections::HashMap;

    fn random(mut x: u64) -> impl FnMut() -> u64 {
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        }
    }

    /// Different type lists have different keys in each half, also lists of
    /// few types with near numbers. The name of the test is from before the
    /// hash had its own form.
    #[test]
    fn xxh3_and_type_key_match_reference() {
        let mut next = random(0x2545_f491_4f6c_dd1d);
        let mut halves = [HashMap::new(), HashMap::new()];
        let mut lists: Vec<Vec<TypeId>> = vec![vec![]];
        for a in 0..300 {
            lists.push(vec![TypeId::of(a)]);
            lists.extend((0..300).map(|b| vec![TypeId::of(a), TypeId::of(b)]));
        }
        for _ in 0..200_000 {
            let (len, bits) = (next() % 9, next() % 25);
            let list = (0..len).map(|_| TypeId::of(next() as u32 >> bits));
            lists.push(list.collect());
        }
        for list in &lists {
            let key = get_type_list_key(list);
            for (half, keys) in [key.hi, key.lo].into_iter().zip(&mut halves) {
                assert_eq!(keys.entry(half).or_insert(list), &list);
            }
        }
    }

    /// Two keys are equal when, and only when, the same values were written.
    /// The test keeps its name from before tsgo#4784 renamed `KeyHasher` to
    /// `KeyBuilder`.
    #[test]
    fn key_hasher_and_short_keys_match_bytes() {
        let mut next = random(0x9e37_79b9_7f4a_7c15);
        let mut keys = HashMap::new();
        for _ in 0..200_000 {
            let mut b = KeyBuilder::default();
            let mut written = Vec::new();
            for _ in 0..next() % 5 {
                // Small values, so the same key comes again.
                let v = next() >> 8 & 3;
                let kind = next() % 5;
                let text = &"\0\0abcdefghijklmnop"[..(next() % 18) as usize];
                let types: Vec<TypeId> = (0..v).map(|_| TypeId::of(next() as u32 & 1)).collect();
                match kind {
                    0 => b.write_byte(v as u8),
                    1 => b.write_uint32(v as u32),
                    2 => b.write_uint64(v),
                    3 => b.write_string(text),
                    _ => b.write_types(&types),
                }
                written.push(match kind {
                    3 => format!("{text:?}"),
                    4 => format!("{types:?}"),
                    _ => format!("{kind} {v}"),
                });
            }
            let key = b.hash();
            let written = written.join(", ");
            assert_eq!(
                keys.entry((key.hi, key.lo)).or_insert(written.clone()),
                &written
            );
            assert_eq!(
                keys.entry((!key.hi, 0)).or_insert(written.clone()),
                &written
            );
            assert_eq!(
                keys.entry((!key.lo, 1)).or_insert(written.clone()),
                &written
            );
        }
        assert!(keys.len() > 3 * 10_000);
        let (a, b) = (TypeId::of(1), TypeId::of(2));
        assert_ne!(
            type_instantiation_key_parts(&[a, b], None, false),
            type_instantiation_key_parts(&[a, b], None, true)
        );
        assert_ne!(
            type_instantiation_key_parts(&[a, b], None, false),
            get_type_list_key(&[a, b])
        );
        assert_ne!(
            get_template_type_key(&["a", "bc"], &[a]),
            get_template_type_key(&["ab", "c"], &[a])
        );
    }
}
