use crate::diagnostics::Message;
use crate::prelude::*;

// Port of checker/exports.go (all): the exported Checker API that the
// language service calls.
//
// PORT: names. When the unexported Go twin has the same snake name, the
// exported method ends in `_exported` (PORTING.md). The names follow
// `checker-api-tools/names_exports_services.tsv` column 5.
// PORT: Go package-level functions in this file (`IsTypeUsableAsPropertyName`,
// `GetPropertyNameFromType`, `GetDeclarationModifierFlagsFromSymbol`,
// `IsTupleType`) are Checker methods here.
// PORT: a Go `[]*T` result is a `Vec<T>` or a `List<T>`.

impl Checker {
    // Go: checker/exports.go:20 GetStringType
    pub fn get_string_type(&self) -> TypeId {
        self.string_type
    }

    // Go: checker/exports.go:24 GetNumberType
    pub fn get_number_type(&self) -> TypeId {
        self.number_type
    }

    // Go: checker/exports.go:28 GetBooleanType
    pub fn get_boolean_type(&self) -> TypeId {
        self.boolean_type
    }

    // Go: checker/exports.go:32 GetVoidType
    pub fn get_void_type(&self) -> TypeId {
        self.void_type
    }

    // Go: checker/exports.go:36 GetUndefinedType
    pub fn get_undefined_type(&self) -> TypeId {
        self.undefined_type
    }

    // Go: checker/exports.go:40 GetNullType
    pub fn get_null_type(&self) -> TypeId {
        self.null_type
    }

    // Go: checker/exports.go:44 GetAnyType
    pub fn get_any_type(&self) -> TypeId {
        self.any_type
    }

    // Go: checker/exports.go:52 GetNeverType
    pub fn get_never_type(&self) -> TypeId {
        self.never_type
    }

    // Go: checker/exports.go:56 GetUnknownType
    pub fn get_unknown_type(&self) -> TypeId {
        self.unknown_type
    }

    // Go: checker/exports.go:60 GetBigIntType
    pub fn get_big_int_type(&self) -> TypeId {
        self.bigint_type
    }

    // Go: checker/exports.go:64 GetESSymbolType
    pub fn get_es_symbol_type(&self) -> TypeId {
        self.es_symbol_type
    }

    // Go: checker/exports.go:68 GetNonPrimitiveType
    pub fn get_non_primitive_type(&self) -> TypeId {
        self.non_primitive_type
    }

    // Go: checker/exports.go:96 GetBaseTypeOfLiteralType
    pub fn get_base_type_of_literal_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_base_type_of_literal_type(t)
    }

    // Go: checker/exports.go:111 GetUnknownSymbol
    pub fn get_unknown_symbol(&self) -> SymbolId {
        self.unknown_symbol
    }

    // Go: checker/exports.go:115 GetUndefinedSymbol
    pub fn get_undefined_symbol(&self) -> SymbolId {
        self.undefined_symbol
    }

    // Go: checker/exports.go:119 GetArgumentsSymbol
    pub fn get_arguments_symbol(&self) -> SymbolId {
        self.arguments_symbol
    }

    // Go: checker/exports.go:123 GetUnknownSignature
    pub fn get_unknown_signature(&self) -> SignatureId {
        self.unknown_signature
    }

    // Go: checker/exports.go:127 GetUnionType
    pub fn get_union_type_exported(&mut self, types: &[TypeId]) -> TypeId {
        self.get_union_type(types)
    }

    // Go: checker/exports.go:131 GetNameTypeOfSymbol
    pub fn get_name_type_of_symbol(&self, symbol: SymbolId) -> TypeId {
        self.value_symbol_links(symbol).name_type()
    }

    // Go: checker/exports.go:138 IsTypeUsableAsPropertyName
    pub fn is_type_usable_as_property_name_exported(&self, t: TypeId) -> bool {
        self.is_type_usable_as_property_name(t)
    }

    // Go: checker/exports.go:142 GetPropertyNameFromType
    pub fn get_property_name_from_type_exported(&self, t: TypeId) -> String {
        self.get_property_name_from_type(t)
    }

    // Go: checker/exports.go:146 GetGlobalSymbol
    pub fn get_global_symbol_exported(
        &mut self,
        name: &str,
        meaning: SymbolFlags,
        diagnostic: Option<&'static Message>,
    ) -> SymbolId {
        self.get_global_symbol(name, meaning, diagnostic)
    }

    // Go: checker/exports.go:150 GetMergedSymbol
    pub fn get_merged_symbol_exported(&self, symbol: SymbolId) -> SymbolId {
        self.get_merged_symbol(symbol)
    }

    // Go: checker/exports.go:166 TryFindAmbientModule
    pub fn try_find_ambient_module_exported(&mut self, module_name: &str) -> SymbolId {
        self.try_find_ambient_module(module_name, true /*withAugmentations*/)
    }

    // Go: checker/exports.go:170 GetImmediateAliasedSymbol
    pub fn get_immediate_aliased_symbol_exported(&mut self, symbol: SymbolId) -> SymbolId {
        self.get_immediate_aliased_symbol(symbol)
    }

    // Go: checker/exports.go:174 GetTargetSymbol
    pub fn get_target_symbol_exported(&mut self, symbol: SymbolId) -> SymbolId {
        self.get_target_symbol(symbol)
    }

    // Go: checker/exports.go:178 GetTypeOnlyAliasDeclaration
    pub fn get_type_only_alias_declaration_exported(&mut self, symbol: SymbolId) -> Node {
        self.get_type_only_alias_declaration(symbol)
    }

    // Go: checker/exports.go:182 ResolveExternalModuleName
    pub fn resolve_external_module_name_exported(
        &mut self,
        module_specifier: Node,
        import_attributes_type: TypeId,
    ) -> SymbolId {
        self.resolve_external_module_name(
            module_specifier,
            module_specifier,
            true, /*ignoreErrors*/
            import_attributes_type,
        )
    }

    // Go: checker/exports.go:190 GetTypeFromTypeNode
    pub fn get_type_from_type_node_exported(&mut self, node: Node) -> TypeId {
        self.get_type_from_type_node(node)
    }

    // Go: checker/exports.go:194 IsArrayLikeType
    pub fn is_array_like_type_exported(&mut self, t: TypeId) -> bool {
        self.is_array_like_type(t)
    }

    // Go: checker/exports.go:198 GetPropertiesOfType
    pub fn get_properties_of_type_exported(&mut self, t: TypeId) -> Vec<SymbolId> {
        self.get_properties_of_type(t).to_vec()
    }

    // Go: checker/exports.go:202 GetPropertyOfType
    pub fn get_property_of_type_exported(&mut self, t: TypeId, name: &str) -> SymbolId {
        self.get_property_of_type(t, name)
    }

    // Go: checker/exports.go:206 TypeHasCallOrConstructSignatures
    pub fn type_has_call_or_construct_signatures_exported(&mut self, t: TypeId) -> bool {
        self.type_has_call_or_construct_signatures(t)
    }

    // Go: checker/exports.go:218 IsPropertyAccessible
    // Checks if a property can be accessed in a location.
    // The location is given by the `node` parameter.
    // The node does not need to be a property access.
    // @param node location where to check property accessibility
    // @param isSuper whether to consider this a `super` property access, e.g. `super.foo`.
    // @param isWrite whether this is a write access, e.g. `++foo.x`.
    // @param containingType type where the property comes from.
    // @param property property symbol.
    pub fn is_property_accessible_exported(
        &mut self,
        node: Node,
        is_super: bool,
        is_write: bool,
        containing_type: TypeId,
        property: SymbolId,
    ) -> bool {
        self.is_property_accessible(node, is_super, is_write, containing_type, property)
    }

    // Go: checker/exports.go:222 GetTypeOfPropertyOfContextualType
    pub fn get_type_of_property_of_contextual_type_exported(
        &mut self,
        t: TypeId,
        name: &str,
    ) -> TypeId {
        self.get_type_of_property_of_contextual_type(t, name)
    }

    // Go: checker/exports.go:226 GetDeclarationModifierFlagsFromSymbol
    pub fn get_declaration_modifier_flags_from_symbol_exported(
        &self,
        s: SymbolId,
    ) -> ModifierFlags {
        self.get_declaration_modifier_flags_from_symbol(s)
    }

    // Go: checker/exports.go:230 WasCanceled
    pub fn was_canceled(&self) -> bool {
        self.was_canceled
    }

    // Go: checker/exports.go:234 GetSignaturesOfType
    pub fn get_signatures_of_type_exported(
        &mut self,
        t: TypeId,
        kind: SignatureKind,
    ) -> Vec<SignatureId> {
        self.get_signatures_of_type(t, kind).to_vec()
    }

    // Go: checker/exports.go:238 GetDeclaredTypeOfSymbol
    pub fn get_declared_type_of_symbol_exported(&mut self, symbol: SymbolId) -> TypeId {
        self.get_declared_type_of_symbol(symbol)
    }

    // Go: checker/exports.go:242 GetTypeOfSymbol
    pub fn get_type_of_symbol_exported(&mut self, symbol: SymbolId) -> TypeId {
        self.get_type_of_symbol(symbol)
    }

    // Go: checker/exports.go:246 GetNonMissingTypeOfSymbol
    pub fn get_non_missing_type_of_symbol_exported(&mut self, symbol: SymbolId) -> TypeId {
        self.get_non_missing_type_of_symbol(symbol)
    }

    // Go: checker/exports.go:250 GetConstraintOfTypeParameter
    pub fn get_constraint_of_type_parameter_exported(&mut self, type_parameter: TypeId) -> TypeId {
        self.get_constraint_of_type_parameter(type_parameter)
    }

    // Go: checker/exports.go:254 GetTrueTypeOfConditionalType
    pub fn get_true_type_of_conditional_type(&mut self, t: TypeId) -> TypeId {
        self.get_true_type_from_conditional_type(t)
    }

    // Go: checker/exports.go:258 GetFalseTypeOfConditionalType
    pub fn get_false_type_of_conditional_type(&mut self, t: TypeId) -> TypeId {
        self.get_false_type_from_conditional_type(t)
    }

    // Go: checker/exports.go:262 GetDefaultFromTypeParameter
    pub fn get_default_from_type_parameter_exported(&mut self, type_parameter: TypeId) -> TypeId {
        self.get_default_from_type_parameter(type_parameter)
    }

    // Go: checker/exports.go:270 GetBaseConstraintOfType
    pub fn get_base_constraint_of_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_base_constraint_of_type(t)
    }

    // Go: checker/exports.go:274 GetTypePredicateOfSignature
    pub fn get_type_predicate_of_signature_exported(
        &mut self,
        sig: SignatureId,
    ) -> TypePredicateId {
        self.get_type_predicate_of_signature(sig)
    }

    // Go: checker/exports.go:278 IsTupleType
    pub fn is_tuple_type_exported(&self, t: TypeId) -> bool {
        self.is_tuple_type(t)
    }

    // Go: checker/exports.go:286 IsTupleTypeTarget
    // PORT: a Go package function; a `Checker` method here.
    pub fn is_tuple_type_target(&self, t: TypeId) -> bool {
        self.is_tuple_type(t) && t.target() == t
    }

    // Go: checker/exports.go:290 IsArrayType
    pub fn is_array_type_exported(&self, t: TypeId) -> bool {
        self.is_array_type(t)
    }

    // Go: checker/exports.go:294 IsReadonlySymbol
    pub fn is_readonly_symbol_exported(&mut self, symbol: SymbolId) -> bool {
        self.is_readonly_symbol(symbol)
    }

    // Go: checker/exports.go:298 GetReturnTypeOfSignature
    pub fn get_return_type_of_signature_exported(&mut self, sig: SignatureId) -> TypeId {
        self.get_return_type_of_signature(sig)
    }

    // Go: checker/exports.go:302 HasEffectiveRestParameter
    pub fn has_effective_rest_parameter_exported(&mut self, signature: SignatureId) -> bool {
        self.has_effective_rest_parameter(signature)
    }

    // Go: checker/exports.go:306 GetLocalTypeParametersOfClassOrInterfaceOrTypeAlias
    pub fn get_local_type_parameters_of_class_or_interface_or_type_alias_exported(
        &mut self,
        symbol: SymbolId,
    ) -> Vec<TypeId> {
        self.get_local_type_parameters_of_class_or_interface_or_type_alias(symbol)
    }

    // Go: checker/exports.go:310 GetContextualTypeForObjectLiteralElement
    pub fn get_contextual_type_for_object_literal_element_exported(
        &mut self,
        element: Node,
        context_flags: ContextFlags,
    ) -> TypeId {
        self.get_contextual_type_for_object_literal_element(element, context_flags)
    }

    // Go: checker/exports.go:314 TypePredicateToString
    pub fn type_predicate_to_string_exported(&mut self, t: TypePredicateId) -> String {
        self.type_predicate_to_string(t)
    }

    // Go: checker/exports.go:318 GetExpandedParameters
    pub fn get_expanded_parameters_exported(
        &mut self,
        signature: SignatureId,
        skip_union_expanding: bool,
    ) -> Vec<Vec<SymbolId>> {
        self.get_expanded_parameters(signature, skip_union_expanding)
    }

    // Go: checker/exports.go:322 GetResolvedSignature
    pub fn get_resolved_signature_exported(&mut self, node: Node) -> SignatureId {
        self.get_resolved_signature(node, None, CheckMode::NORMAL)
    }

    // Go: checker/exports.go:327 GetTypeOfPropertyOfType
    // Return the type of the given property in the given type, or nil if no such property exists
    pub fn get_type_of_property_of_type_exported(&mut self, t: TypeId, name: &str) -> TypeId {
        self.get_type_of_property_of_type(t, name)
    }

    // Go: checker/exports.go:331 GetContextualTypeForArgumentAtIndex
    pub fn get_contextual_type_for_argument_at_index_exported(
        &mut self,
        node: Node,
        arg_index: i32,
    ) -> TypeId {
        self.get_contextual_type_for_argument_at_index(node, arg_index)
    }

    // Go: checker/exports.go:335 GetAwaitedType
    pub fn get_awaited_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_awaited_type(t)
    }

    // Go: checker/exports.go:339 GetIndexSignaturesAtLocation
    pub fn get_index_signatures_at_location_exported(&mut self, node: Node) -> Vec<Node> {
        self.get_index_signatures_at_location(node)
    }

    // Go: checker/exports.go:343 GetResolvedSymbol
    pub fn get_resolved_symbol_exported(&mut self, node: Node) -> SymbolId {
        self.get_resolved_symbol(node)
    }

    // Go: checker/exports.go:347 GetJsxNamespace
    pub fn get_jsx_namespace_exported(&mut self, location: Node) -> Name {
        self.get_jsx_namespace(location)
    }

    // Go: checker/exports.go:351 GetJsxFragmentFactory
    pub fn get_jsx_fragment_factory(&mut self, location: Node) -> String {
        let entity = self.get_jsx_fragment_factory_entity(location);
        if entity.is_some() {
            return get_first_identifier(entity).text().to_string();
        }
        String::new()
    }

    // Go: checker/exports.go:359 ResolveName
    // PORT: `resolve_name` is the Go function field `resolveName` (`fnfields.rs`).
    pub fn resolve_name_exported(
        &mut self,
        name: impl Into<Name>,
        location: Node,
        meaning: SymbolFlags,
        exclude_globals: bool,
    ) -> SymbolId {
        self.resolve_name(location, name, meaning, None, true, exclude_globals)
    }

    // Go: checker/exports.go:363 GetSymbolFlags
    pub fn get_symbol_flags_exported(&mut self, symbol: SymbolId) -> SymbolFlags {
        self.get_symbol_flags(symbol)
    }

    // Go: checker/exports.go:367 GetBaseTypes
    pub fn get_base_types_exported(&mut self, t: TypeId) -> List<TypeId> {
        self.get_base_types(t)
    }

    // Go: checker/exports.go:371 GetApparentType
    pub fn get_apparent_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_apparent_type(t)
    }

    // Go: checker/exports.go:375 GetReducedType
    pub fn get_reduced_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_reduced_type(t)
    }

    // Go: checker/exports.go:381 GetFullyQualifiedName
    // GetFullyQualifiedName returns the fully qualified name of a symbol, walking up
    // its parent chain (e.g. `"/path/to/module".Namespace.Name`).
    pub fn get_fully_qualified_name_exported(&mut self, symbol: SymbolId) -> String {
        self.get_fully_qualified_name(symbol, Node::NIL /*containingLocation*/)
    }

    // Go: checker/exports.go:385 GetBaseConstructorTypeOfClass
    pub fn get_base_constructor_type_of_class_exported(&mut self, t: TypeId) -> TypeId {
        self.get_base_constructor_type_of_class(t)
    }

    // Go: checker/exports.go:389 GetMemberOverrideModifierStatus
    pub fn get_member_override_modifier_status_exported(
        &mut self,
        node: Node,
        member: Node,
        member_symbol: SymbolId,
    ) -> MemberOverrideStatus {
        self.get_member_override_modifier_status(node, member, member_symbol)
    }

    // Go: checker/exports.go:393 GetRestTypeOfSignature
    pub fn get_rest_type_of_signature_exported(&mut self, sig: SignatureId) -> TypeId {
        self.get_rest_type_of_signature(sig)
    }

    // Go: checker/exports.go:397 GetTypeArguments
    pub fn get_type_arguments_exported(&mut self, t: TypeId) -> Vec<TypeId> {
        self.get_type_arguments(t).to_vec()
    }

    // Go: checker/exports.go:401 GetIndexInfoOfType
    pub fn get_index_info_of_type_exported(&mut self, t: TypeId, key_type: TypeId) -> IndexInfoId {
        self.get_index_info_of_type(t, key_type)
    }

    // Go: checker/exports.go:409 GetIndexInfosOfType
    pub fn get_index_infos_of_type_exported(&mut self, t: TypeId) -> Vec<IndexInfoId> {
        self.get_index_infos_of_type(t).to_vec()
    }

    // Go: checker/exports.go:413 GetIndexInfosOfIndexSymbol
    pub fn get_index_infos_of_index_symbol_exported(
        &mut self,
        symbol: SymbolId,
    ) -> Vec<IndexInfoId> {
        let mut sibling_symbols: Vec<SymbolId> = Vec::new();
        if symbol.parent().is_some() {
            sibling_symbols = self
                .get_members_of_symbol(symbol.parent())
                .values()
                .collect();
        }
        self.get_index_infos_of_index_symbol(symbol, &sibling_symbols)
    }

    // Go: checker/exports.go:421 IsContextSensitive
    pub fn is_context_sensitive_exported(&mut self, node: Node) -> bool {
        self.is_context_sensitive(node)
    }

    // Go: checker/exports.go:425 FillMissingTypeArguments
    pub fn fill_missing_type_arguments_exported(
        &mut self,
        type_arguments: &[TypeId],
        type_parameters: &[TypeId],
        min_type_argument_count: i32,
        is_java_script_implicit_any: bool,
    ) -> Vec<TypeId> {
        self.fill_missing_type_arguments(
            type_arguments,
            type_parameters,
            min_type_argument_count,
            is_java_script_implicit_any,
        )
    }

    // Go: checker/exports.go:433 GetWidenedLiteralType
    pub fn get_widened_literal_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_widened_literal_type(t)
    }

    // Go: checker/exports.go:437 IsTypeAssignableTo
    pub fn is_type_assignable_to_exported(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_assignable_to(source, target)
    }

    // Go: checker/exports.go:441 GetUnionTypeEx
    pub fn get_union_type_ex_exported(
        &mut self,
        types: &[TypeId],
        union_reduction: UnionReduction,
    ) -> TypeId {
        self.get_union_type_ex(types, union_reduction, TypeAliasId::NIL, TypeId::NIL)
    }

    // Go: checker/exports.go:445 RequiresAddingImplicitUndefined
    pub fn requires_adding_implicit_undefined_exported(&mut self, node: Node) -> bool {
        let mut enclosing_declaration = find_ancestor(node, is_declaration);
        if enclosing_declaration.is_nil() {
            enclosing_declaration = get_source_file_of_node(node);
        }
        let symbol = node.symbol();
        if symbol.is_nil() {
            return false;
        }
        // ts#64649, Go N' exports.go:395: the checker method, not the emit resolver.
        self.requires_adding_implicit_undefined(node, symbol, enclosing_declaration)
    }

    // Go: checker/exports.go:457 RemoveMissingOrUndefinedType
    pub fn remove_missing_or_undefined_type_exported(&mut self, t: TypeId) -> TypeId {
        self.remove_missing_or_undefined_type(t)
    }

    // Go: checker/exports.go:461 GetWidenedType
    pub fn get_widened_type_exported(&mut self, t: TypeId) -> TypeId {
        self.get_widened_type(t)
    }

    // Go: checker/exports.go:465 CompareSymbols
    pub fn compare_symbols_exported(&mut self, s1: SymbolId, s2: SymbolId) -> i32 {
        self.compare_symbols(s1, s2)
    }

    // Go: checker/exports.go:469 IsDistributedTypeParameter
    // PORT: a Go package function; a `Checker` method here.
    pub fn is_distributed_type_parameter(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::TYPE_PARAMETER) && t.as_type_parameter().is_distributed()
    }
}
