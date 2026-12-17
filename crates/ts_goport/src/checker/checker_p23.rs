//! Port of `checker/checker.go` lines 20351-21263 (reportErrorsFromWidening
//! through appendIndexInfo).

use crate::checker::checker_p24::has_sorted_properties;
use crate::prelude::*;
use goport_cell::small::SmallVec;

impl Checker {
    // Go: checker/checker.go:20888 reportErrorsFromWidening
    pub fn report_errors_from_widening(
        &mut self,
        declaration: Node,
        t: TypeId,
        widening_kind: WideningKind,
    ) {
        if self.no_implicit_any
            && t.object_flags()
                .intersects(ObjectFlags::CONTAINS_WIDENING_TYPE)
        {
            if widening_kind == WideningKind::NORMAL
                || is_function_like_declaration(declaration)
                    && self.should_report_errors_from_widening_with_contextual_signature(
                        declaration,
                        widening_kind,
                    )
            {
                // Report implicit any error within type if possible, otherwise report error on declaration
                if !self.report_widening_errors_in_type(t) {
                    self.report_implicit_any(declaration, t, widening_kind);
                }
            }
        }
    }

    // Go: checker/checker.go:20899 shouldReportErrorsFromWideningWithContextualSignature
    pub fn should_report_errors_from_widening_with_contextual_signature(
        &mut self,
        declaration: Node,
        widening_kind: WideningKind,
    ) -> bool {
        let signature = self.get_contextual_signature_for_function_like_declaration(declaration);
        if signature.is_nil() {
            return true;
        }
        let mut return_type = self.get_return_type_of_signature(signature);
        let flags = get_function_flags(declaration);
        if widening_kind == WideningKind::FUNCTION_RETURN {
            if flags.intersects(FunctionFlags::GENERATOR) {
                let iteration_type = self.get_iteration_type_of_generator_function_return_type(
                    IterationTypeKind::RETURN,
                    return_type,
                    flags.intersects(FunctionFlags::ASYNC),
                );
                if iteration_type.is_some() {
                    return_type = iteration_type;
                }
            } else if flags.intersects(FunctionFlags::ASYNC) {
                let awaited_type = self.get_awaited_type_no_alias(return_type);
                if awaited_type.is_some() {
                    return_type = awaited_type;
                }
            }
            return self.is_generic_type(return_type);
        } else if widening_kind == WideningKind::GENERATOR_YIELD {
            let yield_type = self.get_iteration_type_of_generator_function_return_type(
                IterationTypeKind::YIELD,
                return_type,
                flags.intersects(FunctionFlags::ASYNC),
            );
            return yield_type.is_some() && self.is_generic_type(yield_type);
        } else if widening_kind == WideningKind::GENERATOR_NEXT {
            let next_type = self.get_iteration_type_of_generator_function_return_type(
                IterationTypeKind::NEXT,
                return_type,
                flags.intersects(FunctionFlags::ASYNC),
            );
            return next_type.is_some() && self.is_generic_type(next_type);
        }
        false
    }

    // Reports implicit any errors that occur as a result of widening 'null' and 'undefined'
    // to 'any'. A call to reportWideningErrorsInType is normally accompanied by a call to
    // getWidenedType. But in some cases getWidenedType is called without reporting errors
    // (type argument inference is an example).
    //
    // The return value indicates whether an error was in fact reported. The particular circumstances
    // are on a best effort basis. Currently, if the null or undefined that causes widening is inside
    // an object literal property (arbitrarily deeply), this function reports an error. If no error is
    // reported, reportImplicitAnyError is a suitable fallback to report a general error.
    // Go: checker/checker.go:20933 reportWideningErrorsInType
    pub fn report_widening_errors_in_type(&mut self, t: TypeId) -> bool {
        let mut error_reported = false;
        if t.object_flags()
            .intersects(ObjectFlags::CONTAINS_WIDENING_TYPE)
        {
            if t.flags().intersects(TypeFlags::UNION) {
                let types = t.types();
                if types.iter().any(|&s| self.is_empty_object_type(s)) {
                    error_reported = true;
                } else {
                    for s in types {
                        error_reported = error_reported || self.report_widening_errors_in_type(s);
                    }
                }
            } else if self.is_array_or_tuple_type(t) {
                for s in self.get_type_arguments(t) {
                    error_reported = error_reported || self.report_widening_errors_in_type(s);
                }
            } else if self.is_object_literal_type(t) {
                for p in self.get_properties_of_object_type(t) {
                    let s = self.get_type_of_symbol(p);
                    if s.object_flags()
                        .intersects(ObjectFlags::CONTAINS_WIDENING_TYPE)
                    {
                        error_reported = self.report_widening_errors_in_type(s);
                        if !error_reported {
                            // we need to account for property types coming from object literal type normalization in unions
                            let t_value_declaration = t.symbol().value_declaration();
                            let value_declaration = p
                                .declarations()
                                .iter()
                                .copied()
                                .find(|&d| {
                                    let value_declaration = d.symbol().value_declaration();
                                    value_declaration.is_some()
                                        && value_declaration.parent() == t_value_declaration
                                })
                                .unwrap_or(Node::NIL);
                            if value_declaration.is_some() {
                                let prop_string = self.symbol_to_string(p);
                                let widened_type = self.get_widened_type(s);
                                let type_string = self.type_to_string(widened_type);
                                self.error(
                                    value_declaration,
                                    diag::Object_literal_s_property_0_implicitly_has_an_1_type,
                                    args![prop_string, type_string],
                                );
                                error_reported = true;
                            }
                        }
                    }
                }
            }
        }
        error_reported
    }

    // Go: checker/checker.go:20971 getTypePredicateFromBody
    pub fn get_type_predicate_from_body(&mut self, fn_: Node) -> TypePredicateId {
        match fn_.kind() {
            SyntaxKind::Constructor | SyntaxKind::GetAccessor | SyntaxKind::SetAccessor => {
                return TypePredicateId::NIL;
            }
            _ => {}
        }
        let function_flags = get_function_flags(fn_);
        if function_flags != FunctionFlags::NORMAL {
            return TypePredicateId::NIL;
        }
        let single_return = self.single_return(fn_);
        if single_return.is_nil() {
            return TypePredicateId::NIL;
        }
        self.check_if_expression_refines_any_parameter(fn_, single_return)
    }

    /// The expression that `fn_` returns. Only attempt to infer a type predicate if
    /// there's exactly one return.
    pub(super) fn single_return(&mut self, fn_: Node) -> Node {
        let body = fn_.body();
        if body.is_some() && !is_block(body) {
            // arrow function
            return body;
        }
        let mut single_return = Node::NIL;
        let bailed_early = for_each_return_statement(body, |return_statement: Node| {
            if single_return.is_some() || return_statement.expression().is_nil() {
                return true;
            }
            single_return = return_statement.expression();
            false
        });
        // Without a return nobody asks for the end of the function: that question
        // checks calls.
        if bailed_early || single_return.is_nil() || self.function_has_implicit_return(fn_) {
            return Node::NIL;
        }
        single_return
    }

    // Go: checker/checker.go:21001 checkIfExpressionRefinesAnyParameter
    pub fn check_if_expression_refines_any_parameter(
        &mut self,
        fn_: Node,
        expr: Node,
    ) -> TypePredicateId {
        let expr = skip_parentheses(expr);
        let return_type = self.check_expression_cached(expr);
        if !return_type.flags().intersects(TypeFlags::BOOLEAN) {
            return TypePredicateId::NIL;
        }
        for (i, param) in fn_.parameters().iter().enumerate() {
            let init_type = self.get_type_of_symbol(param.symbol());
            if init_type.is_nil()
                || init_type.flags().intersects(TypeFlags::BOOLEAN)
                || !is_identifier(param.name())
                || self.is_symbol_assigned(param.symbol())
                || is_rest_parameter(param)
            {
                // Refining "x: boolean" to "x is true" or "x is false" isn't useful.
                continue;
            }
            let true_type = self.check_if_expression_refines_parameter(fn_, expr, param, init_type);
            if true_type.is_some() {
                return self.new_type_predicate(
                    TypePredicateKind::IDENTIFIER,
                    param.name().text(),
                    i as i32,
                    true_type,
                );
            }
        }
        TypePredicateId::NIL
    }

    // Go: checker/checker.go:21021 checkIfExpressionRefinesParameter
    pub fn check_if_expression_refines_parameter(
        &mut self,
        fn_: Node,
        expr: Node,
        param: Node,
        init_type: TypeId,
    ) -> TypeId {
        let mut antecedent = get_flow_node_of_node(expr);
        if antecedent.is_nil() && is_return_statement(expr.parent()) {
            antecedent = get_flow_node_of_node(expr.parent());
        }
        if antecedent.is_nil() {
            antecedent = self.new_synthetic_flow_node(FlowFlags::START, Node::NIL, FlowNodeId::NIL);
        }
        let true_condition =
            self.new_synthetic_flow_node(FlowFlags::TRUE_CONDITION, expr, antecedent);
        let true_type = self.get_flow_type_of_reference_ex(
            param.name(),
            init_type,
            init_type,
            fn_,
            true_condition,
        );
        if true_type == init_type {
            return TypeId::NIL;
        }
        // "x is T" means that x is T if and only if it returns true. If it returns false then x is not T.
        // This means that if the function is called with an argument of type trueType, there can't be anything left in the `else` branch. It must reduce to `never`.
        let false_condition =
            self.new_synthetic_flow_node(FlowFlags::FALSE_CONDITION, expr, antecedent);
        let false_flow_type = self.get_flow_type_of_reference_ex(
            param.name(),
            init_type,
            true_type,
            fn_,
            false_condition,
        );
        let false_subtype = self.get_reduced_type(false_flow_type);
        if false_subtype.flags().intersects(TypeFlags::NEVER) {
            return true_type;
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:21044 addOptionalTypeMarker
    pub fn add_optional_type_marker(&mut self, t: TypeId) -> TypeId {
        if self.strict_null_checks {
            let optional_type = self.optional_type;
            return self.get_union_type(&[t, optional_type]);
        }
        t
    }

    // Go: checker/checker.go:21051 instantiateSignature
    pub fn instantiate_signature(&mut self, sig: SignatureId, m: MapperId) -> SignatureId {
        let erase = m == self.permissive_mapper;
        self.instantiate_signature_ex(sig, m, erase /*eraseTypeParameters*/)
    }

    // Go: checker/checker.go:21055 instantiateSignatureEx
    pub fn instantiate_signature_ex(
        &mut self,
        sig: SignatureId,
        mut m: MapperId,
        erase_type_parameters: bool,
    ) -> SignatureId {
        let type_parameters = sig.type_parameters();
        let mut fresh_type_parameters = List::NIL;
        if !type_parameters.is_empty() && !erase_type_parameters {
            // First create a fresh set of type parameters, then include a mapping from the old to the
            // new type parameters in the mapper function. Finally store this mapper in the new type
            // parameters such that we can use it when instantiating constraints.
            let fresh: SmallVec<[TypeId; 8]> = type_parameters
                .into_iter()
                .map(|tp| self.clone_type_parameter(tp))
                .collect();
            fresh_type_parameters = self.list(&fresh);
            let fresh_mapper = self.new_type_mapper_shared(type_parameters, fresh_type_parameters);
            m = self.combine_type_mappers(fresh_mapper, m);
            for tp in fresh_type_parameters {
                tp.as_type_parameter().set_mapper(m);
            }
        }
        // Don't compute resolvedReturnType and resolvedTypePredicate now,
        // because using `mapper` now could trigger inferences to become fixed. (See `createInferenceContext`.)
        // See GH#17600.
        let this_parameter = self.instantiate_symbol(sig.this_parameter(), m);
        let parameters =
            self.instantiate_shared_list(sig.parameters(), m, Checker::instantiate_symbol);
        let result = self.new_signature(
            sig.flags() & SignatureFlags::PROPAGATING_FLAGS,
            sig.declaration(),
            fresh_type_parameters,
            this_parameter,
            parameters,
            TypeId::NIL,          /*resolvedReturnType*/
            TypePredicateId::NIL, /*resolvedTypePredicate*/
            sig.min_argument_count(),
        );
        result.set_target(sig);
        result.set_mapper(m);
        result
    }

    // Go: checker/checker.go:21078 instantiateIndexInfo
    pub fn instantiate_index_info(&mut self, info: IndexInfoId, m: MapperId) -> IndexInfoId {
        let value_type = info.value_type();
        let new_value_type = self.instantiate_type(value_type, m);
        if new_value_type == value_type {
            return info;
        }
        self.new_index_info(
            info.key_type(),
            new_value_type,
            info.is_readonly(),
            info.declaration(),
            &info.components(),
        )
    }

    // Go: checker/checker.go:21374 resolveAnonymousTypeMembers
    pub fn resolve_anonymous_type_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        let d = t.as_object_type();
        if d.target().is_some() {
            self.start_type_members(t, resolved, SymbolTable::NIL);
            let properties = self.get_properties_of_object_type(d.target());
            let members = self.create_instantiated_symbol_table(&properties, d.mapper());
            let calls = self.get_signatures_of_type(d.target(), SignatureKind::CALL);
            let call_signatures = self.instantiate_signatures(&calls, d.mapper());
            let constructs = self.get_signatures_of_type(d.target(), SignatureKind::CONSTRUCT);
            let construct_signatures = self.instantiate_signatures(&constructs, d.mapper());
            let target_index_infos = self.get_index_infos_of_type(d.target());
            let index_infos = self.instantiate_index_infos(&target_index_infos, d.mapper());
            self.check_index_infos(t, &index_infos);
            let signatures = self.join_signatures(&call_signatures, &construct_signatures);
            self.write_type_members_ex(
                resolved,
                members,
                true, /*in_order*/
                signatures,
                call_signatures.len(),
                self.list(&index_infos),
            );
            return;
        }
        let symbol = self.get_merged_symbol(t.symbol());
        if symbol.flags().intersects(SymbolFlags::TYPE_LITERAL) {
            self.start_type_members(t, resolved, SymbolTable::NIL);
            let members = self.get_members_of_symbol(symbol);
            let call_symbol = members.get(INTERNAL_SYMBOL_NAME_CALL);
            let call_signatures = self.get_signatures_of_symbol(call_symbol);
            let new_symbol = members.get(INTERNAL_SYMBOL_NAME_NEW);
            let construct_signatures = self.get_signatures_of_symbol(new_symbol);
            let index_infos = self.get_index_infos_of_symbol(symbol);
            self.check_index_infos(t, &index_infos);
            self.write_type_members(
                resolved,
                members,
                &call_signatures,
                &construct_signatures,
                &index_infos,
            );
            return;
        }
        // Combinations of function, class, enum and module
        let mut members = self.get_exports_of_symbol(symbol);
        if symbol == self.global_this_symbol {
            let vars_only = SymbolTable::new(&self.heap);
            for p in members.values() {
                if !p.flags().intersects(SymbolFlags::BLOCK_SCOPED)
                    && !(p.flags().intersects(SymbolFlags::VALUE_MODULE)
                        && !p.declarations().is_empty()
                        && p.declarations().into_iter().all(is_ambient_module))
                {
                    vars_only.set(&self.heap, p.name(), p);
                }
            }
            members = vars_only;
        }
        let mut base_constructor_index_info = IndexInfoId::NIL;
        if symbol.flags().intersects(SymbolFlags::CLASS) {
            let class_type = self.get_declared_type_of_class_or_interface(symbol);
            let base_constructor_type = self.get_base_constructor_type_of_class(class_type);
            if base_constructor_type
                .flags()
                .intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::TYPE_VARIABLE)
            {
                // Base static members are usually all shadowed (e.g. 'prototype'), in which case
                // the exports table can be used as is.
                let base_properties = self.get_properties_of_type(base_constructor_type);
                let inherited = (base_properties.iter())
                    .position(|&base| self.is_inherited_member(members, base));
                if let Some(first) = inherited {
                    members = members.copy(&self.heap);
                    self.add_inherited_members(members, &base_properties[first..]);
                }
            } else if base_constructor_type == self.any_type {
                base_constructor_index_info = self.any_base_type_index_info;
            }
        }
        // The code above can ask for the members of `t`. As in Go, that
        // resolves them once more, and these ones come last and stay.
        self.start_type_members(t, resolved, members);
        let mut index_infos: Vec<IndexInfoId> = Vec::new();
        let index_symbol = members.get(INTERNAL_SYMBOL_NAME_INDEX);
        if index_symbol.is_some() {
            let sibling_symbols: Vec<SymbolId> = members.values().collect();
            index_infos = self.get_index_infos_of_index_symbol(index_symbol, &sibling_symbols);
        } else {
            if base_constructor_index_info.is_some() {
                index_infos.push(base_constructor_index_info);
            }
            if symbol.flags().intersects(SymbolFlags::ENUM) {
                let declared_type = self.get_declared_type_of_symbol(symbol);
                if declared_type.flags().intersects(TypeFlags::ENUM)
                    || self.get_properties(resolved).into_iter().any(|prop| {
                        let prop_type = self.get_type_of_symbol(prop);
                        prop_type.flags().intersects(TypeFlags::NUMBER_LIKE)
                    })
                {
                    index_infos.push(self.enum_number_index_info);
                }
            }
        }
        resolved.set_index_infos(self.list(&index_infos));
        // Code runs between these writes, so each one clears the weak bit.
        resolved.clear_weak_bits();
        // We resolve the members before computing the signatures because a signature may use
        // typeof with a qualified name expression that circularly references the type we are
        // in the process of resolving (see issue #6072). The temporarily empty signature list
        // will never be observed because a qualified name can't reference signatures.
        if symbol
            .flags()
            .intersects(SymbolFlags::FUNCTION | SymbolFlags::METHOD)
        {
            let signatures = self.get_signatures_of_symbol(symbol);
            resolved.set_signatures_list(self.list(&signatures));
            resolved.set_call_signature_count(signatures.len() as i32);
            resolved.clear_weak_bits();
        }
        // And likewise for construct signatures for classes
        if symbol.flags().intersects(SymbolFlags::CLASS) {
            let class_type = self.get_declared_type_of_class_or_interface(symbol);
            let constructor_symbol = symbol.members().get(INTERNAL_SYMBOL_NAME_CONSTRUCTOR);
            let mut construct_signatures = self.get_signatures_of_symbol(constructor_symbol);
            if construct_signatures.is_empty() {
                construct_signatures = self.get_default_construct_signatures(class_type);
            }
            let signatures = self.append_to_list(resolved.signatures(), &construct_signatures);
            resolved.set_signatures_list(signatures);
            resolved.clear_weak_bits();
        }
    }

    // Go: checker/checker.go:21174 createInstantiatedSymbolTable
    pub fn create_instantiated_symbol_table(
        &mut self,
        symbols: &[SymbolId],
        m: MapperId,
    ) -> SymbolTable {
        if symbols.is_empty() {
            return SymbolTable::NIL;
        }
        let result = SymbolTable::with_capacity(&self.heap, symbols.len());
        for &symbol in symbols {
            let name = symbol.name();
            let instantiated = self.instantiate_symbol(symbol, m);
            result.set(&self.heap, name, instantiated);
        }
        result
    }

    // Go: checker/checker.go:21476 instantiateSymbol
    pub fn instantiate_symbol(&mut self, symbol: SymbolId, m: MapperId) -> SymbolId {
        if symbol.is_nil() || m.is_nil() {
            return symbol;
        }
        let links = self.value_symbol_links(symbol);
        let resolved_type = self.peek(links.resolved_type());
        if m.maps_this_only() && self.is_thisless(symbol) {
            return symbol;
        }
        // If the type of the symbol is already resolved, and if that type could not possibly
        // be affected by instantiation, simply return the symbol itself.
        if resolved_type.is_some() && !self.could_contain_type_variables(resolved_type) {
            if self.has_frames() && self.has_variables_in_alias_only(resolved_type) {
                // `get_type_of_instantiated_symbol` decides. It does not
                // matter if another thread knows the type.
                return self.new_instantiated_symbol(symbol, m);
            }
            if !symbol.flags().intersects(SymbolFlags::SET_ACCESSOR) {
                return symbol;
            }
            // If we're a setter, check writeType.
            let write_type = self.peek(links.write_type());
            if write_type.is_some() && !self.could_contain_type_variables(write_type) {
                return symbol;
            }
        }
        self.new_instantiated_symbol(symbol, m)
    }

    /// A text of a signature with the mapper `m` names `written`, a parameter of
    /// its declaration (`y is string`). Go keeps the written type only when the
    /// signature has the same symbol, so when the type of the parameter was known
    /// before the instantiation. Does the first file that asks decide that?
    pub(crate) fn is_parameter_by_order(&mut self, written: SymbolId, m: MapperId) -> bool {
        m.is_some()
            && self.has_frames()
            && is_parameter_declaration(written.value_declaration())
            && !(m.maps_this_only() && self.is_thisless(written))
            && {
                let t = self.get_type_of_symbol(written);
                !self.could_contain_type_variables(t)
            }
    }

    /// The second part of Go `instantiateSymbol`.
    fn new_instantiated_symbol(&mut self, symbol: SymbolId, m: MapperId) -> SymbolId {
        let mut symbol = symbol;
        let mut m = m;
        let links = self.value_symbol_links(symbol);
        if symbol.check_flags().intersects(CheckFlags::INSTANTIATED) {
            // If symbol being instantiated is itself a instantiation, fetch the original target and combine the
            // type mappers. This ensures that original type identities are properly preserved and that aliases
            // always reference a non-aliases.
            symbol = links.target();
            m = self.combine_type_mappers(links.mapper(), m);
        }
        // Create a new transient symbol that shares the underlying data with the original symbol.
        let result = self.instantiated_symbol_of(symbol);
        let result_links = self.new_value_symbol_links(result);
        result_links.set_target(symbol);
        result_links.set_mapper(m);
        result_links.set_name_type(&self.heap, links.name_type());
        result
    }

    // Returns true if the parameter or class/interface member given by the symbol is free of "this" references. The
    // function may return false for symbols that are actually free of "this" references because it is not
    // feasible to perform a complete analysis in all cases. In particular, property members with types
    // inferred from their initializers and function members with inferred return types are conservatively
    // assumed not to be free of "this" references.
    // Go: checker/checker.go:21239 isThisless
    pub fn is_thisless(&self, symbol: SymbolId) -> bool {
        let declarations = symbol.declarations();
        if declarations.len() == 1 {
            let declaration = declarations[0];
            if declaration.is_some() {
                match declaration.kind() {
                    SyntaxKind::Parameter => {
                        return is_thisless_variable_like_declaration(declaration);
                    }
                    SyntaxKind::PropertyDeclaration | SyntaxKind::PropertySignature => {
                        return is_thisless_variable_like_declaration(declaration);
                    }
                    SyntaxKind::MethodDeclaration
                    | SyntaxKind::MethodSignature
                    | SyntaxKind::Constructor
                    | SyntaxKind::GetAccessor
                    | SyntaxKind::SetAccessor => {
                        return is_thisless_function_like_declaration(declaration);
                    }
                    _ => {}
                }
            }
        }
        false
    }

    /// The new symbol of Go `instantiateSymbol` for source `s`: its flags with
    /// TRANSIENT, the check flags it keeps with INSTANTIATED, and the data that
    /// Go `newSharedDataSymbol` (checker.go:14346, #64691) shares with `s`: name,
    /// declarations, value declaration, parent, members, exports and export
    /// symbol.
    /// PORT: Go shares one `symbolData`, so a later set on either symbol writes
    /// both. Here the instance has a copy of a part of it (`share_data`). Only
    /// a merge changes these fields of a symbol after it can be instantiated,
    /// and it gives them to the instances again (`share_data_with_instances`).
    pub(crate) fn instantiated_symbol_of(&mut self, s: SymbolId) -> SymbolId {
        let kept = CheckFlags::READONLY
            | CheckFlags::LATE
            | CheckFlags::OPTIONAL_PARAMETER
            | CheckFlags::REST_PARAMETER
            | CheckFlags::PLAIN_DECLARATIONS;
        let result = self.new_symbol_ex(
            s.flags(),
            s.name(),
            CheckFlags::INSTANTIATED | s.check_flags() & kept,
        );
        result.share_data(s);
        result
    }
}

// A variable-like declaration is free of this references if it has a type annotation
// that is thisless, or if it has no type annotation and no initializer (and is thus of type any).
// Go: checker/checker.go:21258 isThislessVariableLikeDeclaration
pub fn is_thisless_variable_like_declaration(node: Node) -> bool {
    let type_node = node.type_();
    if type_node.is_some() {
        return is_thisless_type(type_node);
    }
    node.initializer().is_nil()
}

// A type is free of this references if it's the any, string, number, boolean, symbol, or void keyword, a string
// literal type, an array with an element type that is free of this references, or a type reference that is
// free of this references.
// Go: checker/checker.go:21269 isThislessType
pub fn is_thisless_type(node: Node) -> bool {
    match node.kind() {
        SyntaxKind::AnyKeyword
        | SyntaxKind::UnknownKeyword
        | SyntaxKind::StringKeyword
        | SyntaxKind::NumberKeyword
        | SyntaxKind::BigIntKeyword
        | SyntaxKind::BooleanKeyword
        | SyntaxKind::SymbolKeyword
        | SyntaxKind::ObjectKeyword
        | SyntaxKind::VoidKeyword
        | SyntaxKind::UndefinedKeyword
        | SyntaxKind::NeverKeyword
        | SyntaxKind::LiteralType => true,
        SyntaxKind::ArrayType => is_thisless_type(node.element_type()),
        SyntaxKind::TypeReference => node.type_arguments().iter().all(is_thisless_type),
        _ => false,
    }
}

// A function-like declaration is considered free of `this` references if it has a return type
// annotation that is free of this references and if each parameter is thisless and if
// each type parameter (if present) is thisless.
// Go: checker/checker.go:21285 isThislessFunctionLikeDeclaration
pub fn is_thisless_function_like_declaration(node: Node) -> bool {
    let return_type = node.type_();
    (is_constructor_declaration(node) || return_type.is_some() && is_thisless_type(return_type))
        && node
            .parameters()
            .iter()
            .all(is_thisless_variable_like_declaration)
        && node
            .type_parameters()
            .iter()
            .all(is_thisless_type_parameter)
}

// A type parameter is thisless if its constraint is thisless, or if it has no constraint. */
// Go: checker/checker.go:21293 isThislessTypeParameter
pub fn is_thisless_type_parameter(node: Node) -> bool {
    let constraint = node.constraint();
    constraint.is_nil() || is_thisless_type(constraint)
}

impl Checker {
    // Go: checker/checker.go:21298 getDefaultConstructSignatures
    pub fn get_default_construct_signatures(&mut self, class_type: TypeId) -> Vec<SignatureId> {
        let base_constructor_type = self.get_base_constructor_type_of_class(class_type);
        let base_signatures =
            self.get_signatures_of_type(base_constructor_type, SignatureKind::CONSTRUCT);
        let declaration = get_class_like_declaration_of_symbol(class_type.symbol());
        let is_abstract =
            declaration.is_some() && has_syntactic_modifier(declaration, ModifierFlags::ABSTRACT);
        if base_signatures.is_empty() {
            let flags = if is_abstract {
                SignatureFlags::CONSTRUCT | SignatureFlags::ABSTRACT
            } else {
                SignatureFlags::CONSTRUCT
            };
            let local_type_parameters = self.class_local_type_parameters(class_type);
            return vec![self.new_signature(
                flags,
                Node::NIL,
                local_type_parameters,
                SymbolId::NIL,
                List::NIL,
                class_type,
                TypePredicateId::NIL,
                0,
            )];
        }
        let base_type_node = self.get_base_type_node_of_class(class_type);
        let is_java_script = declaration.is_some() && is_in_js_file(declaration);
        let type_arguments = self.get_type_arguments_from_node(base_type_node);
        let type_arg_count = type_arguments.len() as i32;
        let mut result: Vec<SignatureId> = Vec::new();
        for base_sig in base_signatures {
            let base_sig_type_parameters = base_sig.type_parameters();
            let min_type_argument_count =
                self.get_min_type_argument_count(&base_sig_type_parameters);
            let type_param_count = base_sig_type_parameters.len() as i32;
            if is_java_script
                || type_arg_count >= min_type_argument_count && type_arg_count <= type_param_count
            {
                let sig = if type_param_count != 0 {
                    let filled = self.fill_missing_type_arguments(
                        &type_arguments,
                        &base_sig_type_parameters,
                        min_type_argument_count,
                        is_java_script,
                    );
                    self.create_signature_instantiation(base_sig, &filled)
                } else {
                    self.clone_signature(base_sig)
                };
                sig.set_type_parameters(self.class_local_type_parameters(class_type));
                sig.resolved_return_type().init(class_type);
                if is_abstract {
                    sig.set_flags(sig.flags() | SignatureFlags::ABSTRACT);
                } else {
                    sig.set_flags(sig.flags().without(SignatureFlags::ABSTRACT));
                }
                result.push(sig);
            }
        }
        result
    }

    /// `get_property_name_from_type` as a `Name`.
    ///
    /// PORT: a number literal type keeps its name after the first call, so
    /// each mapped member does not format the number again. The literal value
    /// never changes.
    pub fn get_property_name_from_type_as_name(&self, t: TypeId) -> Name {
        let flags = t.flags();
        if flags.intersects(TypeFlags::STRING_LITERAL) && t.literal_kind() == LiteralKind::String {
            return self.property_name_of_text(t.literal_text());
        }
        if flags.intersects(TypeFlags::NUMBER_LITERAL) {
            let literal = t.as_literal_type();
            let mut name = literal.property_name().plain();
            if name.is_empty() {
                name = self.get_property_name_from_type(t).into();
                name = literal.property_name().put(name, self.has_frames());
            }
            return name;
        }
        if flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
            return t.as_unique_es_symbol_type().name();
        }
        self.get_property_name_from_type(t).into()
    }

    // Go: checker/checker.go:21335 resolveMappedTypeMembers
    pub fn resolve_mapped_type_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        let members = SymbolTable::new(&self.heap);
        let mut index_infos: Vec<IndexInfoId> = Vec::new();
        // Resolve upfront such that recursive references see an empty object type.
        self.start_type_members(t, resolved, SymbolTable::NIL);
        // In { [P in K]: T }, we refer to P as the type parameter type, K as the constraint type,
        // and T as the template type.
        let type_parameter = self.get_type_parameter_from_mapped_type(t);
        let constraint_type = self.get_constraint_type_from_mapped_type(t);
        let mapped_type = {
            let target = t.as_mapped_type().target();
            if target.is_some() { target } else { t }
        };
        let name_type = self.get_name_type_from_mapped_type(mapped_type);
        let should_link_prop_declarations =
            self.get_mapped_type_name_type_kind(mapped_type) != MappedTypeNameTypeKind::REMAPPING;
        let template_type = self.get_template_type_from_mapped_type(mapped_type);
        let modifiers_type_raw = self.get_modifiers_type_from_mapped_type(t);
        let modifiers_type = self.get_apparent_type(modifiers_type_raw);
        // The 'T' in 'keyof T'
        let template_modifiers = self.get_mapped_type_modifiers(t);
        let include = TypeFlags::STRING_OR_NUMBER_LITERAL_OR_UNIQUE;
        let keyof = self.is_mapped_type_with_keyof_constraint_declaration(t);
        // False when a member has not the name and the declarations of the
        // property that it is made for.
        let mut in_order = keyof && has_sorted_properties(modifiers_type);
        {
            // PORT: Go closure `addMemberForKeyTypeWorker`. It writes `members` (a
            // table handle) and `indexInfos` (captured by `&mut`).
            let mut add_member_for_key_type_worker =
                |c: &mut Checker, key_type: TypeId, prop_name_type: TypeId| {
                    // If the current iteration type constituent is a string literal type, create a property.
                    // Otherwise, for type string create a string index signature.
                    if c.is_type_usable_as_property_name(prop_name_type) {
                        let prop_name = c.get_property_name_from_type_as_name(prop_name_type);
                        // String enum members from separate enums with identical values
                        // are distinct types with the same property name. Make the resulting
                        // property symbol's name type be the union of those enum member types.
                        let existing_prop = members.get(prop_name);
                        if existing_prop.is_some() {
                            let links = c.value_symbol_links(existing_prop);
                            let name_type = c.get_union_type(&[links.name_type(), prop_name_type]);
                            links.set_name_type(&c.heap, name_type);
                            let links = c.mapped_symbol_links(existing_prop);
                            links.set_key_type(c.get_union_type(&[links.key_type(), key_type]));
                        } else {
                            let mut modifiers_prop = SymbolId::NIL;
                            if c.is_type_usable_as_property_name(key_type) {
                                let key_name = c.get_property_name_from_type_as_name(key_type);
                                modifiers_prop = c.get_property_of_type(modifiers_type, key_name);
                            }
                            let is_optional = template_modifiers
                                .intersects(MappedTypeModifiers::INCLUDE_OPTIONAL)
                                || !template_modifiers
                                    .intersects(MappedTypeModifiers::EXCLUDE_OPTIONAL)
                                    && modifiers_prop.is_some()
                                    && modifiers_prop.flags().intersects(SymbolFlags::OPTIONAL);
                            let is_readonly = template_modifiers
                                .intersects(MappedTypeModifiers::INCLUDE_READONLY)
                                || !template_modifiers
                                    .intersects(MappedTypeModifiers::EXCLUDE_READONLY)
                                    && modifiers_prop.is_some()
                                    && c.is_readonly_symbol(modifiers_prop);
                            let strip_optional = c.strict_null_checks
                                && !is_optional
                                && modifiers_prop.is_some()
                                && modifiers_prop.flags().intersects(SymbolFlags::OPTIONAL);
                            let mut late_flag = CheckFlags::NONE;
                            if modifiers_prop.is_some() {
                                late_flag = modifiers_prop.check_flags() & CheckFlags::LATE;
                            }
                            let prop = c.new_symbol(
                                SymbolFlags::PROPERTY
                                    | if is_optional {
                                        SymbolFlags::OPTIONAL
                                    } else {
                                        SymbolFlags::NONE
                                    },
                                prop_name,
                            );
                            prop.set_check_flags(
                                late_flag
                                    | CheckFlags::MAPPED
                                    | if is_readonly {
                                        CheckFlags::READONLY
                                    } else {
                                        CheckFlags::NONE
                                    }
                                    | if strip_optional {
                                        CheckFlags::STRIP_OPTIONAL
                                    } else {
                                        CheckFlags::NONE
                                    },
                            );
                            c.new_value_symbol_links(prop);
                            let links = c.mapped_symbol_links(prop);
                            links.set_containing_type(t);
                            links.set_name_type(prop_name_type);
                            links.set_key_type(key_type);
                            links.set_synthetic_origin(modifiers_prop);
                            if modifiers_prop.is_some() && should_link_prop_declarations {
                                prop.set_declarations(modifiers_prop.declarations());
                                in_order &= prop_name == modifiers_prop.name();
                            } else {
                                in_order = false;
                            }
                            members.set(&c.heap, prop_name, prop);
                        }
                    } else if c.is_valid_index_key_type(prop_name_type)
                        || prop_name_type
                            .flags()
                            .intersects(TypeFlags::ANY | TypeFlags::ENUM)
                    {
                        let mut index_key_type = prop_name_type;
                        let prop_name_flags = prop_name_type.flags();
                        if prop_name_flags.intersects(TypeFlags::ANY | TypeFlags::STRING) {
                            index_key_type = c.string_type;
                        } else if prop_name_flags.intersects(TypeFlags::NUMBER | TypeFlags::ENUM) {
                            index_key_type = c.number_type;
                        }
                        let t_mapper = t.as_mapped_type().mapper();
                        let prop_mapper = c.append_type_mapping(t_mapper, type_parameter, key_type);
                        let prop_type = c.instantiate_type(template_type, prop_mapper);
                        let modifiers_index_info =
                            c.get_applicable_index_info(modifiers_type, prop_name_type);
                        let is_readonly = template_modifiers
                            .intersects(MappedTypeModifiers::INCLUDE_READONLY)
                            || !template_modifiers
                                .intersects(MappedTypeModifiers::EXCLUDE_READONLY)
                                && modifiers_index_info.is_some()
                                && modifiers_index_info.is_readonly();
                        let index_info = c.new_index_info(
                            index_key_type,
                            prop_type,
                            is_readonly,
                            Node::NIL,
                            &[],
                        );
                        let current = std::mem::take(&mut index_infos);
                        index_infos = c.append_index_info(current, index_info, true /*union*/);
                    }
                };
            let mut add_member_for_key_type = |c: &mut Checker, key_type: TypeId| {
                let mut prop_name_type = key_type;
                if name_type.is_some() {
                    let t_mapper = t.as_mapped_type().mapper();
                    let name_mapper = c.append_type_mapping(t_mapper, type_parameter, key_type);
                    prop_name_type = c.instantiate_type(name_type, name_mapper);
                }
                c.for_each_type(prop_name_type, &mut |c: &mut Checker, u: TypeId| {
                    add_member_for_key_type_worker(c, key_type, u);
                });
            };
            if keyof {
                // We have a { [P in keyof T]: X }
                self.for_each_mapped_type_property_key_type_and_index_signature_key_type(
                    modifiers_type,
                    include,
                    false, /*stringsOnly*/
                    &mut add_member_for_key_type,
                );
            } else {
                let lower_bound = self.get_lower_bound_of_key_type(constraint_type);
                self.for_each_type(lower_bound, &mut add_member_for_key_type);
            }
        }
        let index_infos = self.list(&index_infos);
        self.write_type_members_ex(resolved, members, in_order, List::NIL, 0, index_infos);
    }

    // Go: checker/checker.go:21425 getTypeOfMappedSymbol
    pub fn get_type_of_mapped_symbol(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let slot = links.resolved_type();
        let known = self.get(slot);
        if known.is_some() {
            return known;
        }
        let frame = self.begin_fact(slot);
        let mapped_type = links.containing_type();
        let pushed = self.push_type_resolution(
            TypeSystemEntity::Symbol(symbol),
            TypeSystemPropertyName::TYPE,
        );
        if mapped_type.is_nil() {
            // Go reads `mappedType.AsMappedType()` on both branches: a
            // symbol of another checker has no links here.
            // Go loads `t.kind` in the `castType` of `AsMappedType` (offset 0xc): addr=0xc
            // (types.go:821, checker.go:21430 and :21433).
            crate::core::go_nil_dereference_at(0xc);
        }
        if !pushed {
            mapped_type
                .as_mapped_type()
                .put_contains_error(true, self.has_frames());
            self.end(frame);
            return self.error_type;
        }
        let mapped_type_target = mapped_type.as_mapped_type().target();
        let template_type =
            self.get_template_type_from_mapped_type(if mapped_type_target.is_some() {
                mapped_type_target
            } else {
                mapped_type
            });
        let mapped_type_mapper = mapped_type.as_mapped_type().mapper();
        let type_parameter = self.get_type_parameter_from_mapped_type(mapped_type);
        let key_type = self.find_mapped_symbol_links(symbol).key_type();
        let mapper = self.append_type_mapping(mapped_type_mapper, type_parameter, key_type);
        let mut prop_type = self.instantiate_type(template_type, mapper);
        // When creating an optional property in strictNullChecks mode, if 'undefined' isn't assignable to the
        // type, we include 'undefined' in the type. Similarly, when creating a non-optional property in strictNullChecks
        // mode, if the underlying property is optional we remove 'undefined' from the type.
        if self.strict_null_checks
            && symbol.flags().intersects(SymbolFlags::OPTIONAL)
            && !self.maybe_type_of_kind(prop_type, TypeFlags::UNDEFINED | TypeFlags::VOID)
        {
            prop_type = self.get_optional_type(prop_type, true /*isProperty*/);
        } else if symbol.check_flags().intersects(CheckFlags::STRIP_OPTIONAL) {
            prop_type = self.remove_missing_or_undefined_type(prop_type);
        }
        if !self.pop_type_resolution() {
            prop_type = self.error_type;
            // The message can ask for this type.
            if self.get(slot).is_nil() {
                let _ = self.set(slot, prop_type);
            }
            let symbol_string = self.symbol_to_string(symbol);
            let type_string = self.type_to_string(mapped_type);
            self.error_at_current_node(
                diag::Type_of_property_0_circularly_references_itself_in_mapped_type_1,
                args![symbol_string, type_string],
            );
        }
        self.finish_first(frame, slot, prop_type)
    }

    // Return the lower bound of the key type in a mapped type. Intuitively, the lower
    // bound includes those keys that are known to always be present, for example because
    // because of constraints on type parameters (e.g. 'keyof T' for a constrained T).
    // Go: checker/checker.go:21462 getLowerBoundOfKeyType
    pub fn get_lower_bound_of_key_type(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::INDEX) {
            let t = self.get_apparent_type(t.as_index_type().target());
            if self.is_generic_tuple_type(t) {
                return self.get_known_keys_of_tuple_type(t);
            }
            return self.get_index_type(t);
        } else if flags.intersects(TypeFlags::CONDITIONAL) {
            let conditional = t.as_conditional_type();
            let root = conditional.root();
            if root.is_distributive() {
                let check_type = conditional.check_type();
                let constraint = self.get_lower_bound_of_key_type(check_type);
                if constraint != check_type {
                    let mapper = self.prepend_type_mapping(
                        root.check_type(),
                        constraint,
                        conditional.mapper(),
                    );
                    return self.get_conditional_type_instantiation(
                        t,
                        mapper,
                        false, /*forConstraint*/
                        TypeAliasId::NIL,
                    );
                }
            }
            return t;
        } else if flags.intersects(TypeFlags::UNION) {
            return self.map_type_ex(
                t,
                &mut |c: &mut Checker, t: TypeId| c.get_lower_bound_of_key_type(t),
                true, /*noReductions*/
            );
        } else if flags.intersects(TypeFlags::INTERSECTION) {
            // Similarly to getTypeFromIntersectionTypeNode, we preserve the special string & {}, number & {},
            // and bigint & {} intersections that are used to prevent subtype reduction in union types.
            let types = t.types();
            if types.len() == 2
                && types[0]
                    .flags()
                    .intersects(TypeFlags::STRING | TypeFlags::NUMBER | TypeFlags::BIG_INT)
                && types[1] == self.empty_type_literal_type
            {
                return t;
            }
            let mapped: Vec<TypeId> = types
                .iter()
                .map(|&u| self.get_lower_bound_of_key_type(u))
                .collect();
            return self.get_intersection_type(&mapped);
        }
        t
    }

    // Go: checker/checker.go:21493 resolveUnionTypeMembers
    pub fn resolve_union_type_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        // The members and properties collections are empty for union types. To get all properties of a union
        // type use getPropertiesOfType (only the language service uses this).
        let types = t.types();
        let call_signature_lists: Vec<Vec<SignatureId>> = types
            .iter()
            .map(|&u| {
                if u == self.global_function_type {
                    return vec![self.unknown_signature];
                }
                self.get_signatures_of_type(u, SignatureKind::CALL).to_vec()
            })
            .collect();
        let mut call_signatures = self.get_union_signatures(&types, &call_signature_lists);
        if call_signatures.is_empty() {
            call_signatures = self.get_array_member_call_signatures(t);
        }
        let construct_signature_lists: Vec<Vec<SignatureId>> = types
            .iter()
            .map(|&u| {
                self.get_signatures_of_type(u, SignatureKind::CONSTRUCT)
                    .to_vec()
            })
            .collect();
        let construct_signatures = self.get_union_signatures(&types, &construct_signature_lists);
        let index_infos = self.get_union_index_infos(&types);
        self.write_type_members(
            resolved,
            SymbolTable::NIL,
            &call_signatures,
            &construct_signatures,
            &index_infos,
        );
    }

    // Go: checker/checker.go:21512 getArrayMemberCallSignatures
    pub fn get_array_member_call_signatures(&mut self, t: TypeId) -> Vec<SignatureId> {
        // Check if union is exclusively instantiations of a member of the global Array or ReadonlyArray type.
        let mut member_name = Name::EMPTY;
        for (i, u) in t.types().into_iter().enumerate() {
            let symbol = u.symbol();
            if !u.object_flags().intersects(ObjectFlags::INSTANTIATED)
                || symbol.is_nil()
                || symbol.parent().is_nil()
                || !self.is_array_or_tuple_symbol(symbol.parent())
            {
                return Vec::new();
            }
            if i == 0 {
                member_name = symbol.name();
            } else if member_name != symbol.name() {
                return Vec::new();
            }
        }
        // Transform the type from `(A[] | B[])["member"]` to `(A | B)[]["member"]` (since we pretend array is covariant anyway).
        let array_arg = self.map_type(t, &mut |c: &mut Checker, u: TypeId| {
            let array_type = if c.is_readonly_array_symbol(u.symbol().parent()) {
                c.global_readonly_array_type
            } else {
                c.global_array_type
            };
            let type_parameter = array_type.as_interface_type().type_parameters()[0];
            c.get_mapped_type(type_parameter, u.mapper())
        });
        let readonly = self.some_type(t, &mut |c: &mut Checker, u: TypeId| {
            c.is_readonly_array_symbol(u.symbol().parent())
        });
        let array_type = self.create_array_type_ex(array_arg, readonly);
        let prop_type = self.get_type_of_property_of_type(array_type, member_name);
        self.get_signatures_of_type(prop_type, SignatureKind::CALL)
            .to_vec()
    }

    // Go: checker/checker.go:21535 isArrayOrTupleSymbol
    pub fn is_array_or_tuple_symbol(&mut self, symbol: SymbolId) -> bool {
        if symbol.is_nil() {
            return false;
        }
        let global_array_symbol = self.global_array_type.go_read(0x10).symbol();
        if global_array_symbol.is_nil() {
            return false;
        }
        let global_readonly_array_symbol = self.global_readonly_array_type.go_read(0x10).symbol();
        if global_readonly_array_symbol.is_nil() {
            return false;
        }
        self.get_symbol_if_same_reference(symbol, global_array_symbol)
            .is_some()
            || self
                .get_symbol_if_same_reference(symbol, global_readonly_array_symbol)
                .is_some()
    }

    // Go: checker/checker.go:21542 isReadonlyArraySymbol
    pub fn is_readonly_array_symbol(&mut self, symbol: SymbolId) -> bool {
        if symbol.is_nil() {
            return false;
        }
        let global_readonly_array_symbol = self.global_readonly_array_type.go_read(0x10).symbol();
        if global_readonly_array_symbol.is_nil() {
            return false;
        }
        self.get_symbol_if_same_reference(symbol, global_readonly_array_symbol)
            .is_some()
    }

    // The signatures of a union type are those signatures that are present in each of the constituent types.
    // Generic signatures must match exactly, but non-generic signatures are allowed to have extra optional
    // parameters and may differ in return types. When signatures differ in return types, the resulting return
    // type is the union of the constituent return types.
    // Go: checker/checker.go:21553 getUnionSignatures
    // PORT: `types` are the types that have the lists.
    pub fn get_union_signatures(
        &mut self,
        types: &[TypeId],
        signature_lists: &[Vec<SignatureId>],
    ) -> Vec<SignatureId> {
        let mut result: Vec<SignatureId> = Vec::new();
        let mut index_with_length_over_one: usize = 0;
        let mut count_length_over_one: i32 = 0;
        for i in 0..signature_lists.len() {
            if signature_lists[i].is_empty() {
                return Vec::new();
            }
            if signature_lists[i].len() > 1 {
                index_with_length_over_one = i;
                count_length_over_one += 1;
            }
            for &signature in &signature_lists[i] {
                // Only process signatures with parameter lists that aren't already in the result list
                if result.is_empty()
                    || self
                        .find_matching_signature(
                            &result, signature, false, /*partialMatch*/
                            false, /*ignoreThisTypes*/
                            true,  /*ignoreReturnTypes*/
                        )
                        .is_nil()
                {
                    // PORT: Go checks `unionSignatures != nil`. Go findMatchingSignatures
                    // never returns an empty non-nil slice, so `!is_empty()` matches.
                    let union_signatures =
                        self.find_matching_signatures(signature_lists, signature, i as i32);
                    if !union_signatures.is_empty() {
                        let mut s = signature;
                        // Union the result types when more than one signature matches
                        if union_signatures.len() > 1 {
                            let mut this_parameter = signature.this_parameter();
                            let first_this_parameter_of_union_signatures = union_signatures
                                .iter()
                                .map(|&sig| sig.this_parameter())
                                .find(|p| p.is_some())
                                .unwrap_or(SymbolId::NIL);
                            if first_this_parameter_of_union_signatures.is_some() {
                                let mut this_types: Vec<TypeId> = Vec::new();
                                for &sig in &union_signatures {
                                    let sig_this_parameter = sig.this_parameter();
                                    if sig_this_parameter.is_some() {
                                        let this_type = self.get_type_of_symbol(sig_this_parameter);
                                        if this_type.is_some() {
                                            this_types.push(this_type);
                                        }
                                    }
                                }
                                let this_type = self.get_intersection_type(&this_types);
                                this_parameter = self.create_symbol_with_type(
                                    first_this_parameter_of_union_signatures,
                                    this_type,
                                );
                            }
                            s = self.create_union_signature(signature, &union_signatures);
                            s.set_this_parameter(this_parameter);
                        }
                        result.push(s);
                    }
                }
            }
        }
        if result.is_empty() && count_length_over_one <= 1 {
            // No sufficiently similar signature existed to subsume all the other signatures in the union - time to see if we can make a single
            // signature that handles all of them. We only do this when there are overloads in only one constituent. (Overloads are conditional in
            // nature and having overloads in multiple constituents would necessitate making a power set of signatures from the type, whose
            // ordering would be non-obvious)
            let master_list = &signature_lists[index_with_length_over_one];
            let mut results: Vec<SignatureId> = master_list.clone();
            for (i, signatures) in signature_lists.iter().enumerate() {
                if signatures != master_list
                    || !self.share_signatures(types[i], types[index_with_length_over_one])
                {
                    let signature = signatures[0];
                    debug_assert!(
                        signature.is_some(),
                        "getUnionSignatures bails early on empty signature lists and should not have empty lists on second pass"
                    );
                    let signature_type_parameters = signature.type_parameters();
                    if !signature_type_parameters.is_empty()
                        && results.iter().any(|&s| {
                            let s_type_parameters = s.type_parameters();
                            !s_type_parameters.is_empty()
                                && !self.compare_type_parameters_identical(
                                    &signature_type_parameters,
                                    &s_type_parameters,
                                )
                        })
                    {
                        results = Vec::new();
                    } else {
                        results = results
                            .iter()
                            .map(|&sig| {
                                self.combine_union_or_intersection_member_signatures(
                                    sig, signature, true, /*isUnion*/
                                )
                            })
                            .collect();
                    }
                    if results.is_empty() {
                        break;
                    }
                }
            }
            result = results;
        }
        result
    }

    /// Go `core.Same` of the equal signature lists of two types: are they one
    /// slice? A type can have the slice of its base type (`inherit_signatures`).
    fn share_signatures(&mut self, a: TypeId, b: TypeId) -> bool {
        let a = self.get_reduced_apparent_type(a);
        let b = self.get_reduced_apparent_type(b);
        let mut list = |t| self.resolve_structured_type_members(t).signatures();
        a == b || list(a).same(list(b))
    }

    // Go: checker/checker.go:21624 combineUnionOrIntersectionMemberSignatures
    pub fn combine_union_or_intersection_member_signatures(
        &mut self,
        left: SignatureId,
        right: SignatureId,
        is_union: bool,
    ) -> SignatureId {
        let left_type_parameters = left.type_parameters();
        let right_type_parameters = right.type_parameters();
        let type_params = if left_type_parameters.is_empty() {
            right_type_parameters
        } else {
            left_type_parameters
        };
        let mut param_mapper = MapperId::NIL;
        if !left_type_parameters.is_empty() && !right_type_parameters.is_empty() {
            // We just use the type parameter defaults from the first signature
            param_mapper = self.new_type_mapper_shared(right_type_parameters, left_type_parameters);
        }
        let mut flags = (left.flags() | right.flags())
            & SignatureFlags::PROPAGATING_FLAGS.without(SignatureFlags::HAS_REST_PARAMETER);
        let declaration = left.declaration();
        let params =
            self.combine_union_or_intersection_parameters(left, right, param_mapper, is_union);
        let last_param = params.last().copied().unwrap_or(SymbolId::NIL);
        if last_param.is_some()
            && last_param
                .check_flags()
                .intersects(CheckFlags::REST_PARAMETER)
        {
            flags |= SignatureFlags::HAS_REST_PARAMETER;
        }
        let this_param = self.combine_union_or_intersection_this_param(
            left.this_parameter(),
            right.this_parameter(),
            param_mapper,
            is_union,
        );
        let min_arg_count = std::cmp::max(left.min_argument_count(), right.min_argument_count());
        let result = self.new_signature(
            flags,
            declaration,
            type_params,
            this_param,
            self.list(&params),
            TypeId::NIL,
            TypePredicateId::NIL,
            min_arg_count,
        );
        let left_composite = left.composite();
        let mut left_signatures = if left_composite.is_some() && left_composite.is_union() {
            left_composite.signatures().to_vec()
        } else {
            vec![left]
        };
        left_signatures.push(right);
        result.set_composite(CompositeSignature::new(
            &self.heap,
            is_union,
            &left_signatures,
        ));
        let left_is_same_composite =
            left_composite.is_some() && left_composite.is_union() == is_union;
        if param_mapper.is_some() {
            if left_is_same_composite && left.mapper().is_some() {
                let combined = self.combine_type_mappers(left.mapper(), param_mapper);
                result.set_mapper(combined);
            } else {
                result.set_mapper(param_mapper);
            }
        } else if left_is_same_composite {
            result.set_mapper(left.mapper());
        }
        result
    }

    // Go: checker/checker.go:21663 combineUnionOrIntersectionParameters
    pub fn combine_union_or_intersection_parameters(
        &mut self,
        left: SignatureId,
        right: SignatureId,
        mapper: MapperId,
        is_union: bool,
    ) -> Vec<SymbolId> {
        let left_count = self.get_parameter_count(left);
        let right_count = self.get_parameter_count(right);
        let (longest_count, longest, shorter) = if left_count >= right_count {
            (left_count, left, right)
        } else {
            (right_count, right, left)
        };
        let either_has_effective_rest =
            self.has_effective_rest_parameter(left) || self.has_effective_rest_parameter(right);
        let needs_extra_rest_element =
            either_has_effective_rest && !self.has_effective_rest_parameter(longest);
        let mut params: Vec<SymbolId> = vec![
            SymbolId::NIL;
            (longest_count + if needs_extra_rest_element { 1 } else { 0 })
                as usize
        ];
        for i in 0..longest_count {
            let mut longest_param_type = self.try_get_type_at_position(longest, i);
            if longest == right {
                longest_param_type = self.instantiate_type(longest_param_type, mapper);
            }
            let mut shorter_param_type = {
                let pt = self.try_get_type_at_position(shorter, i);
                if pt.is_some() { pt } else { self.unknown_type }
            };
            if shorter == right {
                shorter_param_type = self.instantiate_type(shorter_param_type, mapper);
            }
            let combined_param_type = self.get_union_or_intersection_type(
                &[longest_param_type, shorter_param_type],
                !is_union,
                UnionReduction::LITERAL,
            );
            let is_rest_param =
                either_has_effective_rest && !needs_extra_rest_element && i == (longest_count - 1);
            let is_optional = i >= self.get_min_argument_count(longest)
                && i >= self.get_min_argument_count(shorter);
            let mut left_name = Name::EMPTY;
            let mut right_name = Name::EMPTY;
            if i < left_count {
                left_name = self.get_parameter_name_at_position(left, i).into();
            }
            if i < right_count {
                right_name = self.get_parameter_name_at_position(right, i).into();
            }
            let mut param_name = Name::EMPTY;
            if left_name == right_name {
                param_name = left_name;
            } else if left_name.is_empty() {
                param_name = right_name;
            } else if right_name.is_empty() {
                param_name = left_name;
            }
            if param_name.is_empty() {
                param_name = format!("arg{i}").into();
            }
            let param_symbol = self.new_symbol_ex(
                SymbolFlags::FUNCTION_SCOPED_VARIABLE
                    | if is_optional && !is_rest_param {
                        SymbolFlags::OPTIONAL
                    } else {
                        SymbolFlags::NONE
                    },
                param_name,
                if is_rest_param {
                    CheckFlags::REST_PARAMETER
                } else if is_optional {
                    CheckFlags::OPTIONAL_PARAMETER
                } else {
                    CheckFlags::NONE
                },
            );
            let resolved_type = if is_rest_param {
                self.create_array_type(combined_param_type)
            } else {
                combined_param_type
            };
            self.value_symbol_links(param_symbol)
                .resolved_type()
                .init(resolved_type);
            params[i as usize] = param_symbol;
        }
        if needs_extra_rest_element {
            let rest_param_symbol = self.new_symbol_ex(
                SymbolFlags::FUNCTION_SCOPED_VARIABLE,
                "args",
                CheckFlags::REST_PARAMETER,
            );
            // Go `links := c.valueSymbolLinks.Get(restParamSymbol)` gives the id here.
            let links = self.value_symbol_links(rest_param_symbol);
            let type_at_position = self.get_type_at_position(shorter, longest_count);
            let mut resolved_type = self.create_array_type(type_at_position);
            links.resolved_type().init(resolved_type);
            if shorter == right {
                resolved_type = self.instantiate_type(resolved_type, mapper);
                links.resolved_type().init(resolved_type);
            }
            params[longest_count as usize] = rest_param_symbol;
        }
        params
    }

    // Go: checker/checker.go:21729 combineUnionOrIntersectionThisParam
    pub fn combine_union_or_intersection_this_param(
        &mut self,
        left: SymbolId,
        right: SymbolId,
        mapper: MapperId,
        is_union: bool,
    ) -> SymbolId {
        if left.is_nil() {
            return right;
        }
        if right.is_nil() {
            return left;
        }
        // A signature `this` type might be a read or a write position... It's very possible that it should be invariant
        // and we should refuse to merge signatures if there are `this` types and they do not match. However, so as to be
        // permissive when calling, for now, we'll intersect the `this` types just like we do for param types in union signatures.
        let left_type = self.get_type_of_symbol(left);
        let right_type = self.get_type_of_symbol(right);
        let right_instantiated = self.instantiate_type(right_type, mapper);
        let this_type = self.get_union_or_intersection_type(
            &[left_type, right_instantiated],
            !is_union,
            UnionReduction::LITERAL,
        );
        self.create_symbol_with_type(left, this_type)
    }

    // Go: checker/checker.go:21743 resolveIntersectionTypeMembers
    pub fn resolve_intersection_type_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        // The members and properties collections are empty for intersection types. To get all properties of an
        // intersection type use getPropertiesOfType (only the language service uses this).
        let mut call_signatures: Vec<SignatureId> = Vec::new();
        let mut construct_signatures: Vec<SignatureId> = Vec::new();
        let mut index_infos: Vec<IndexInfoId> = Vec::new();
        let types = t.types();
        let (mixin_flags, mixin_count) = self.find_mixins(&types);
        for (i, &u) in types.iter().enumerate() {
            // When an intersection type contains mixin constructor types, the construct signatures from
            // those types are discarded and their return types are mixed into the return types of all
            // other construct signatures in the intersection type. For example, the intersection type
            // '{ new(...args: any[]) => A } & { new(s: string) => B }' has a single construct signature
            // 'new(s: string) => A & B'.
            if !mixin_flags[i] {
                let mut signatures = self
                    .get_signatures_of_type(u, SignatureKind::CONSTRUCT)
                    .to_vec();
                if !signatures.is_empty() && mixin_count > 0 {
                    signatures = signatures
                        .iter()
                        .map(|&s| {
                            let clone = self.clone_signature(s);
                            let return_type = self.get_return_type_of_signature(s);
                            let mixed = self.include_mixin_type(
                                return_type,
                                &types,
                                &mixin_flags,
                                i as i32,
                            );
                            clone.resolved_return_type().init(mixed);
                            clone
                        })
                        .collect();
                }
                construct_signatures = self.append_signatures(construct_signatures, &signatures);
            }
            let call = self.get_signatures_of_type(u, SignatureKind::CALL);
            call_signatures = self.append_signatures(call_signatures, &call);
            for info in self.get_index_infos_of_type(u) {
                index_infos = self.append_index_info(index_infos, info, false /*union*/);
            }
        }
        self.write_type_members(
            resolved,
            SymbolTable::NIL,
            &call_signatures,
            &construct_signatures,
            &index_infos,
        );
    }

    // Go: checker/checker.go:21776 appendSignatures
    pub fn append_signatures(
        &mut self,
        mut signatures: Vec<SignatureId>,
        new_signatures: &[SignatureId],
    ) -> Vec<SignatureId> {
        for &sig in new_signatures {
            let should_append = signatures.is_empty()
                || signatures.iter().all(|&s| {
                    self.compare_signatures_identical(
                        s,
                        sig,
                        false, /*partialMatch*/
                        false, /*ignoreThisTypes*/
                        false, /*ignoreReturnTypes*/
                        &mut |c: &mut Checker, s: TypeId, t: TypeId| {
                            c.compare_types_identical(s, t)
                        },
                    ) == Ternary::FALSE
                });
            if should_append {
                signatures.push(sig);
            }
        }
        signatures
    }

    // Go: checker/checker.go:21787 appendIndexInfo
    pub fn append_index_info(
        &mut self,
        mut index_infos: Vec<IndexInfoId>,
        new_info: IndexInfoId,
        union: bool,
    ) -> Vec<IndexInfoId> {
        for i in 0..index_infos.len() {
            let info = index_infos[i];
            if info.key_type() == new_info.key_type() {
                let value_types = [info.value_type(), new_info.value_type()];
                let value_type;
                let is_readonly;
                if union {
                    value_type = self.get_union_type(&value_types);
                    is_readonly = info.is_readonly() || new_info.is_readonly();
                } else {
                    value_type = self.get_intersection_type(&value_types);
                    is_readonly = info.is_readonly() && new_info.is_readonly();
                }
                index_infos[i] =
                    self.new_index_info(info.key_type(), value_type, is_readonly, Node::NIL, &[]);
                return index_infos;
            }
        }
        index_infos.push(new_info);
        index_infos
    }
}
