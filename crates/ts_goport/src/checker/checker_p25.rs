#[cfg(debug_assertions)]
use crate::checker::recheck::Call;
use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::frames::FINAL;
use goport_cell::small::SmallVec;

// PORT: cross-file decisions for this range.
// - Go `map[CacheHashKey]*Type` of each target (`ObjectType.instantiations`,
//   `TypeAliasLinks.instantiations`, `ConditionalRoot.instantiations`) is
//   one map of the checker: `Checker::instantiations` with
//   `instantiation_key(target, key)`.

impl Checker {
    // Go: checker/checker.go:23130 getObjectTypeInstantiation
    pub fn get_object_type_instantiation(
        &mut self,
        t: TypeId,
        m: MapperId,
        alias: TypeAliasId,
    ) -> TypeId {
        let t_object_flags = t.object_flags();
        let is_reference = t_object_flags.intersects(ObjectFlags::REFERENCE);
        let target = if is_reference {
            // Deferred type reference
            self.linked_type(t.node())
        } else if t_object_flags.intersects(ObjectFlags::INSTANTIATED) {
            t.target()
        } else {
            t
        };
        // PERF: the target keeps the list of its declaration, so most calls
        // do not read the symbol, the declaration and the links.
        let mut outer_type_parameters = if is_reference {
            List::NIL
        } else {
            target.instantiation_parameters().plain()
        };
        // Set when the list comes with the context of a function around the
        // declaration. The key of the new type does not have the list, so the
        // new type comes with the context too.
        let mut open_list = None;
        if outer_type_parameters.is_nil() {
            let slot;
            (slot, outer_type_parameters) = self.outer_type_parameters_of_declaration(t, target);
            // `pad_object_literal_type` copies the flags of an instantiated
            // type, but not its target. Go stops when it needs the target.
            if !is_reference && target.is_nil() && outer_type_parameters.is_empty() {
                return t;
            }
            if self.get_final(slot).is_nil() {
                open_list = Some(slot);
            } else if !is_reference {
                let field = target.as_object_type().instantiation_parameters();
                outer_type_parameters = field.put(outer_type_parameters, self.has_frames());
            }
        }
        if outer_type_parameters.is_empty() {
            return t;
        }
        // We are instantiating an anonymous type that has one or more type parameters in scope. Apply the
        // mapper to the type parameters to produce the effective list of type arguments, and compute the
        // instantiation cache key from the type IDs of the type arguments.
        let mut type_arguments = SmallVec::new();
        self.map_type_parameters(outer_type_parameters, t.mapper(), m, &mut type_arguments);
        // Go `c.instantiateTypeAlias(t.alias, m)` when `alias` is nil. The
        // alias itself is made only on a cache miss.
        let mut alias_symbol = alias.symbol();
        let mut alias_type_arguments: SmallVec<[TypeId; 8]> = SmallVec::new();
        if alias.is_nil() {
            alias_symbol = t.alias().symbol();
            self.instantiate_types_into(&t.alias().type_arguments(), m, &mut alias_type_arguments);
        } else {
            alias_type_arguments.extend_from_slice(&alias.type_arguments());
        }
        let key_alias = alias_symbol
            .get()
            .map(|symbol| (symbol, &alias_type_arguments[..]));
        let key = instantiation_key(
            target.bits(),
            type_instantiation_key_parts(
                &type_arguments,
                key_alias,
                t_object_flags.intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE),
            ),
        );
        let mut result = self.known_instantiation(key);
        if result.is_some() {
            // Its mapper holds the `m` of its first creator (checker.go:22899).
            if target
                .object_flags()
                .intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE)
            {
                self.first_decides();
            }
            return result;
        }
        // Go adds the target as the instantiation with its own type
        // parameters when it makes the map.
        // PERF: this compare gives the same answer without an entry.
        // The identity instantiation isn't the declared type itself when the type is declared in a
        // distributive context, as instantiation maps distributed type parameters back to their
        // non-distributed form.
        let own_alias = target.alias();
        if type_arguments[..] == outer_type_parameters[..]
            && alias_symbol == own_alias.symbol()
            && alias_type_arguments[..] == own_alias.type_arguments()[..]
            && !t_object_flags.intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE)
            && !self.is_in_distributive_context(instantiated_declaration(t), SymbolId::NIL)
        {
            return target;
        }
        let new_alias = if alias.is_nil() && alias_symbol.is_some() {
            TypeAliasId::new(&self.heap, alias_symbol, self.list(&alias_type_arguments))
        } else {
            alias
        };
        let mut new_mapper =
            self.new_type_mapper_shared(outer_type_parameters, self.list(&type_arguments));
        let target_object_flags = target.object_flags();
        if target_object_flags.intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE) && m.is_some() {
            new_mapper = self.combine_type_mappers(new_mapper, m);
        }
        let outer = self.begin_instantiation();
        // PORT: Go sets the flags after the type is in its map. Other threads
        // must not find it without them: they would compute them in another way.
        if target_object_flags.intersects(ObjectFlags::MAPPED) {
            #[cfg(debug_assertions)]
            self.note_call(
                Instantiation(key, 0),
                Call::ObjectType(target, new_mapper, new_alias),
            );
            let frame = self.begin_fact(Instantiation(key, 0));
            if let Some(list) = open_list {
                let _ = self.get(list);
            }
            let of = MappedInstantiation {
                type_parameters: outer_type_parameters,
                key,
                is_open: open_list.is_some(),
            };
            result = self.instantiate_mapped_type(target, of, new_mapper, new_alias);
            self.carry_type_variable_flags(result, &type_arguments);
            let slot = self.end_instantiation(outer, key);
            self.finish(frame, slot, result)
        } else {
            // No frame: the new type depends on its key and the list only.
            result = if target_object_flags.intersects(ObjectFlags::REFERENCE) {
                self.create_deferred_type_reference(t.target(), t.node(), new_mapper, new_alias)
            } else {
                self.instantiate_anonymous_type(target, new_mapper, new_alias)
            };
            self.carry_type_variable_flags(result, &type_arguments);
            let slot = self.end_instantiation(outer, key);
            let mut is_open = open_list.is_some();
            if target_object_flags.intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE)
                && self.has_frames()
            {
                // The type has `m`. While an inference context of `m` is open,
                // the type belongs to the job that makes the inferences.
                let time = m.open_since();
                if time != FINAL {
                    self.sees_unfinished(time);
                    is_open = true;
                }
            }
            let winner = if is_open {
                self.set(slot, result)
            } else {
                self.set_final(slot, result)
            };
            // Another thread was faster, so the type has the `m` of its job (as
            // for a hit).
            if winner != result
                && target_object_flags.intersects(ObjectFlags::SINGLE_SIGNATURE_TYPE)
            {
                self.first_decides();
            }
            winner
        }
    }

    /// The last part of Go `getObjectTypeInstantiation`.
    fn carry_type_variable_flags(&mut self, result: TypeId, type_arguments: &[TypeId]) {
        if result.flags().intersects(TypeFlags::OBJECT_FLAGS_TYPE)
            && !result
                .object_flags()
                .intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED)
        {
            // if `result` is one of the object types we tried to make (it may not be, due to how `instantiateMappedType` works), we can carry forward the type variable containment check from the input type arguments
            let could_contain = type_arguments
                .iter()
                .any(|&a| self.could_contain_type_variables(a));
            let object_flags = result.object_flags();
            if !object_flags.intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED) {
                // Other threads can have a reference with no node, too: an array
                // that a mapped type became. `could_contain` says nothing sure
                // about it, so its first reader computes the flag.
                let is_shared = self.has_frames()
                    && object_flags.intersects(ObjectFlags::REFERENCE)
                    && result.node().is_nil();
                let extra = if !is_shared
                    && object_flags.intersects(
                        ObjectFlags::MAPPED | ObjectFlags::ANONYMOUS | ObjectFlags::REFERENCE,
                    ) {
                    ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED
                        | if could_contain {
                            ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES
                        } else {
                            ObjectFlags::NONE
                        }
                } else if !could_contain {
                    // If none of the type arguments for the outer type parameters contain type variables, it follows
                    // that the instantiated type doesn't reference type variables.
                    // Intrinsics have `CouldContainTypeVariablesComputed` pre-set, so this should only cover unions and intersections resulting from `instantiateMappedType`
                    ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED
                } else {
                    ObjectFlags::NONE
                };
                result.add_object_flags(extra, self.has_frames());
            }
        }
    }

    /// The part of Go `getObjectTypeInstantiation` that finds the type
    /// parameters of the declaration of `t`, whose target is `target`.
    /// Gives its slot too.
    fn outer_type_parameters_of_declaration(
        &mut self,
        t: TypeId,
        target: TypeId,
    ) -> (Fact<List<TypeId>>, List<TypeId>) {
        let t_object_flags = t.object_flags();
        let declaration = instantiated_declaration(t);
        let slot = self.type_node_links(declaration).outer_type_parameters();
        let mut outer_type_parameters = self.get(slot);
        if outer_type_parameters.is_nil() {
            // The first time an anonymous type is instantiated we compute and store a list of the type
            // parameters that are in scope (and therefore potentially referenced). For type literals that
            // aren't the right hand side of a generic type alias declaration we optimize by reducing the
            // set of type parameters to those that are possibly referenced in the literal.
            let reads = self.unfinished_reads();
            let mut type_parameters =
                self.get_outer_type_parameters(declaration, true /*includeThisTypes*/);
            // A function around the declaration can get type parameters from
            // its context. Then the list comes with the context.
            let is_final = reads == self.unfinished_reads();
            if target.alias().type_arguments().is_empty() {
                if t_object_flags
                    .intersects(ObjectFlags::REFERENCE | ObjectFlags::INSTANTIATION_EXPRESSION_TYPE)
                {
                    type_parameters
                        .retain(|&tp| self.is_type_parameter_possibly_referenced(tp, declaration));
                } else if target
                    .symbol()
                    .flags()
                    .intersects(SymbolFlags::METHOD | SymbolFlags::TYPE_LITERAL)
                {
                    let declarations = t.symbol().declarations();
                    type_parameters.retain(|&tp| {
                        declarations
                            .iter()
                            .any(|&d| self.is_type_parameter_possibly_referenced(tp, d))
                    });
                }
            }
            // An empty list is not nil, so the walk runs once per declaration.
            outer_type_parameters = self.list_non_nil(&type_parameters);
            outer_type_parameters = if is_final {
                self.set_final(slot, outer_type_parameters)
            } else {
                self.set(slot, outer_type_parameters)
            };
        }
        (slot, outer_type_parameters)
    }

    // Go: checker/checker.go:22929 isTypeParameterPossiblyReferenced
    pub fn is_type_parameter_possibly_referenced(&mut self, tp: TypeId, node: Node) -> bool {
        // If the type parameter doesn't have exactly one declaration, if there are intervening statement blocks
        // between the node and the type parameter declaration, if the node contains actual references to the
        // type parameter, or if the node contains type queries that we can't prove couldn't contain references to the type parameter,
        // we consider the type parameter possibly referenced.
        let tp_symbol = tp.symbol();
        if tp_symbol.is_some() && tp_symbol.declarations().len() == 1 {
            let container = tp_symbol.declarations()[0].parent();
            let mut n = node;
            while n != container {
                if n.is_nil()
                    || is_block(n)
                    || is_conditional_type_node(n)
                        && self.contains_reference_p25(tp, n.extends_type())
                {
                    return true;
                }
                n = n.parent();
            }
            return self.contains_reference_p25(tp, node);
        }
        true
    }

    // PORT: Go `containsReference`, the recursive closure inside
    // `isTypeParameterPossiblyReferenced`. It captures `tp`.
    fn contains_reference_p25(&mut self, tp: TypeId, node: Node) -> bool {
        match node.kind() {
            SyntaxKind::ThisType => {
                return tp.as_type_parameter().is_this_type();
            }
            SyntaxKind::TypeReference => {
                // use worker because we're looking for === equality
                if !tp.as_type_parameter().is_this_type()
                    && node.type_arguments().is_empty()
                    && self.get_symbol_from_type_reference(node) == tp.symbol()
                {
                    return true;
                }
            }
            SyntaxKind::TypeQuery => {
                let entity_name = node.expr_name();
                let first_identifier = get_first_identifier(entity_name);
                if !is_this_identifier(first_identifier) {
                    let first_identifier_symbol = self.get_resolved_symbol(first_identifier);
                    let tp_declaration = tp.symbol().declarations()[0]; // There is exactly one declaration, otherwise `containsReference` is not called
                    let tp_scope = if is_type_parameter_declaration(tp_declaration) {
                        tp_declaration.parent() // Type parameter is a regular type parameter, e.g. foo<T>
                    } else if tp.as_type_parameter().is_this_type() {
                        tp_declaration // Type parameter is the this type, and its declaration is the class declaration.
                    } else {
                        Node::NIL
                    };
                    if tp_scope.is_some() {
                        return first_identifier_symbol
                            .declarations()
                            .iter()
                            .any(|&d| is_node_descendant_of(d, tp_scope))
                            || node
                                .type_arguments()
                                .iter()
                                .any(|a| self.contains_reference_p25(tp, a));
                    }
                }
                return true;
            }
            SyntaxKind::MethodDeclaration | SyntaxKind::MethodSignature => {
                let return_type = node.type_();
                return return_type.is_nil() && node.body().is_some()
                    || node
                        .type_parameters()
                        .iter()
                        .any(|p| self.contains_reference_p25(tp, p))
                    || node
                        .parameters()
                        .iter()
                        .any(|p| self.contains_reference_p25(tp, p))
                    || return_type.is_some() && self.contains_reference_p25(tp, return_type);
            }
            _ => {}
        }
        node.for_each_child(&mut |child: Node| self.contains_reference_p25(tp, child))
    }

    // Go: checker/checker.go:22984 instantiateAnonymousType
    pub fn instantiate_anonymous_type(
        &mut self,
        t: TypeId,
        mut m: MapperId,
        mut alias: TypeAliasId,
    ) -> TypeId {
        let t_object_flags = t.object_flags();
        let t_symbol = t.symbol();
        let result = self.new_object_type(
            t_object_flags.without(
                ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED
                    | ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES,
            ) | ObjectFlags::INSTANTIATED,
            t_symbol,
        );
        if t_object_flags.intersects(ObjectFlags::MAPPED) {
            // Go: checker/checker.go:22988
            result
                .as_mapped_type()
                .set_declaration(t.as_mapped_type().declaration());
            // C.f. instantiateSignature
            let orig_type_parameter = self.get_type_parameter_from_mapped_type(t);
            let fresh_type_parameter = self.clone_type_parameter(orig_type_parameter);
            result
                .as_mapped_type()
                .mapped_type_parameter()
                .init(fresh_type_parameter);
            let simple = self.new_simple_type_mapper(orig_type_parameter, fresh_type_parameter);
            m = self.combine_type_mappers(simple, m);
            fresh_type_parameter.as_type_parameter().set_mapper(m);
        } else if t_object_flags.intersects(ObjectFlags::INSTANTIATION_EXPRESSION_TYPE) {
            result
                .as_instantiation_expression_type()
                .set_node(t.as_instantiation_expression_type().node());
        }
        if alias.is_nil() {
            alias = self.instantiate_type_alias(t.alias(), m);
        }
        result.set_alias(alias);
        if !alias.type_arguments().is_empty() {
            let flags =
                self.get_propagating_flags_of_types(&alias.type_arguments(), TypeFlags::NONE);
            result.set_object_flags(result.object_flags() | flags);
        }
        result.set_target(t);
        result.set_mapper(m);
        result
    }

    // Go: checker/checker.go:23011 getConditionalTypeInstantiation
    pub fn get_conditional_type_instantiation(
        &mut self,
        t: TypeId,
        mapper: MapperId,
        for_constraint: bool,
        alias: TypeAliasId,
    ) -> TypeId {
        self.get_conditional_type_instantiation_combined(
            t,
            MapperId::NIL,
            mapper,
            for_constraint,
            alias,
        )
    }

    /// Go `getConditionalTypeInstantiation(t, c.combineTypeMappers(m1, m2), ...)`.
    /// PERF: the mapper is only used to map the outer type parameters, so
    /// the combined mapper is applied and not made.
    pub fn get_conditional_type_instantiation_combined(
        &mut self,
        t: TypeId,
        m1: MapperId,
        m2: MapperId,
        for_constraint: bool,
        alias: TypeAliasId,
    ) -> TypeId {
        let root = t.as_conditional_type().root();
        let outer_type_parameters = root.outer_type_parameters();
        if !outer_type_parameters.is_empty() {
            // We are instantiating a conditional type that has one or more type parameters in scope. Apply the
            // mapper to the type parameters to produce the effective list of type arguments, and compute the
            // instantiation cache key from the type IDs of the type arguments.
            let mut type_arguments = SmallVec::new();
            self.map_type_parameters(outer_type_parameters, m1, m2, &mut type_arguments);
            let key = instantiation_key(
                root.bits(),
                get_conditional_type_key(&type_arguments, alias, for_constraint),
            );
            let slot = Instantiation(key, 0);
            let mut result = self.known_instantiation(key);
            if result.is_nil() {
                let outer = self.begin_instantiation();
                let new_mapper =
                    self.new_type_mapper_shared(outer_type_parameters, self.list(&type_arguments));
                #[cfg(debug_assertions)]
                self.note_call(
                    slot,
                    Call::ConditionalType(t, new_mapper, for_constraint, alias),
                );
                let frame = self.begin_fact(slot);
                let check_type = root.check_type();
                let mut distribution_type = TypeId::NIL;
                if root.is_distributive() {
                    let mapped = self.get_mapped_type(check_type, new_mapper);
                    distribution_type = self.get_reduced_type(mapped);
                }
                // Distributive conditional types are distributed over union types. For example, when the
                // distributive conditional type T extends U ? X : Y is instantiated with A | B for T, the
                // result is (A extends U ? X : Y) | (B extends U ? X : Y).
                if distribution_type.is_some()
                    && check_type != distribution_type
                    && distribution_type
                        .flags()
                        .intersects(TypeFlags::UNION | TypeFlags::NEVER)
                {
                    let mut tags =
                        self.tag_loop(root, &type_arguments, distribution_type, for_constraint);
                    result = self.map_type_with_alias(
                        distribution_type,
                        &mut |c: &mut Checker, t: TypeId| -> TypeId {
                            let evaluate = |c: &mut Checker| {
                                let prepended = c.prepend_type_mapping(check_type, t, new_mapper);
                                c.get_conditional_type(
                                    root,
                                    prepended,
                                    for_constraint,
                                    TypeAliasId::NIL,
                                )
                            };
                            match &mut tags {
                                Some(tags) => c.map_tagged_member(tags, t, evaluate),
                                None => evaluate(c),
                            }
                        },
                        alias,
                    );
                } else {
                    result = self.get_conditional_type(root, new_mapper, for_constraint, alias);
                }
                let slot = self.end_instantiation(outer, key);
                result = self.finish(frame, slot, result);
            }
            return result;
        }
        t
    }

    // Go: checker/checker.go:23044 cloneTypeParameter
    pub fn clone_type_parameter(&mut self, tp: TypeId) -> TypeId {
        let result = self.new_type_parameter(tp.symbol());
        result.as_type_parameter().set_target(tp);
        result
    }

    // Go: checker/checker.go:23355 getHomomorphicTypeVariable
    pub fn get_homomorphic_type_variable(&mut self, t: TypeId) -> TypeId {
        let constraint_type = self.get_constraint_type_from_mapped_type(t);
        let constraint_type = self.get_actual_type_variable(constraint_type);
        if constraint_type.flags().intersects(TypeFlags::INDEX) {
            let index_target = constraint_type.as_index_type().target();
            let type_variable = self.get_actual_type_variable(index_target);
            if type_variable.flags().intersects(TypeFlags::TYPE_PARAMETER) {
                return type_variable;
            }
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:23366 instantiateMappedType
    fn instantiate_mapped_type(
        &mut self,
        t: TypeId,
        of: MappedInstantiation,
        m: MapperId,
        alias: TypeAliasId,
    ) -> TypeId {
        // For a homomorphic mapped type { [P in keyof T]: X }, where T is some type variable, the mapping
        // operation depends on T as follows:
        // * If T is a primitive type no mapping is performed and the result is simply T.
        // * If T is a union type we distribute the mapped type over the union.
        // * If T is an array we map to an array where the element type has been transformed.
        // * If T is a tuple we map to a tuple where the element types have been transformed.
        // * If T is an intersection of array or tuple types we map to an intersection of transformed array or tuple types.
        // * Otherwise we map to an object type where the type of each property has been transformed.
        // For example, when T is instantiated to a union type A | B, we produce { [P in keyof A]: X } |
        // { [P in keyof B]: X }, and when when T is instantiated to a union type A | undefined, we produce
        // { [P in keyof A]: X } | undefined.
        let type_variable = self.get_homomorphic_type_variable(t);
        if type_variable.is_some() {
            let mapped_type_variable = self.instantiate_type(type_variable, m);
            if type_variable != mapped_type_variable {
                let reduced = self.get_reduced_type(mapped_type_variable);
                return self.map_type_with_alias(
                    reduced,
                    &mut |c: &mut Checker, s: TypeId| -> TypeId {
                        c.instantiate_mapped_type_constituent_p25(s, t, of, type_variable, m)
                    },
                    alias,
                );
            }
        }
        // If the constraint type of the instantiation is the wildcard type, return the wildcard type.
        let constraint_type = self.get_constraint_type_from_mapped_type(t);
        if self.instantiate_type(constraint_type, m) == self.wildcard_type {
            return self.wildcard_type;
        }
        self.instantiate_anonymous_type(t, m, alias)
    }

    // PORT: Go `instantiateConstituent`, the recursive closure inside
    // `instantiateMappedType`. It captures `t` (with `d := t.AsMappedType()`),
    // `typeParameters`, `typeVariable` and `m`.
    fn instantiate_mapped_type_constituent_p25(
        &mut self,
        s: TypeId,
        t: TypeId,
        of: MappedInstantiation,
        type_variable: TypeId,
        m: MapperId,
    ) -> TypeId {
        let s_flags = s.flags();
        if !s_flags.intersects(
            TypeFlags::ANY_OR_UNKNOWN
                | TypeFlags::INSTANTIABLE_NON_PRIMITIVE
                | TypeFlags::OBJECT
                | TypeFlags::INTERSECTION,
        ) || s == self.wildcard_type
            || self.is_error_type(s)
        {
            return s;
        }
        if t.as_mapped_type().declaration().name_type().is_nil() {
            if self.is_array_type(s)
                || s_flags.intersects(TypeFlags::ANY)
                    && !self.is_resolving_base_constraint(type_variable)
                    && self.has_array_or_type_type_constraint(type_variable)
            {
                let prepended = self.prepend_type_mapping(type_variable, s, m);
                return self.instantiate_mapped_array_type(s, t, prepended);
            }
            if self.is_tuple_type(s) {
                return self.instantiate_mapped_tuple_type(s, t, type_variable, m);
            }
            if self.is_array_or_tuple_or_intersection(s) {
                let mapped: Vec<TypeId> = s
                    .types()
                    .into_iter()
                    .map(|u| {
                        self.instantiate_mapped_type_constituent_p25(u, t, of, type_variable, m)
                    })
                    .collect();
                return self.get_intersection_type(&mapped);
            }
        }
        self.get_mapped_type_constituent_instantiation(t, of, type_variable, s, m)
    }

    // Returns the instantiation of the homomorphic mapped type t for a single constituent of its type variable.
    // The result is cached under the key getObjectTypeInstantiation computes when the result is itself instantiated,
    // such that instantiating it again yields the same type instead of a structurally identical duplicate. The key
    // is independent of any alias of the enclosing instantiation, since that alias doesn't propagate to constituents.
    // Go: checker/checker.go:23415 getMappedTypeConstituentInstantiation
    fn get_mapped_type_constituent_instantiation(
        &mut self,
        t: TypeId,
        of: MappedInstantiation,
        type_variable: TypeId,
        s: TypeId,
        m: MapperId,
    ) -> TypeId {
        let mapper = self.prepend_type_mapping(type_variable, s, m);
        if self.mapper_map(mapper, type_variable) != s {
            // When s is itself a type parameter mapped by m, the merged mapper maps the type variable to the mapping
            // of s. The result then differs from the instantiation for its key, so it isn't cached.
            return self.instantiate_anonymous_type(t, mapper, TypeAliasId::NIL);
        }
        // Go `c.instantiateTypeAlias(t.alias, mapper)`. The alias itself is
        // made only on a cache miss.
        let mut alias_type_arguments: SmallVec<[TypeId; 8]> = SmallVec::new();
        self.instantiate_types_into(
            &t.alias().type_arguments(),
            mapper,
            &mut alias_type_arguments,
        );
        let type_arguments: SmallVec<[TypeId; 8]> = of
            .type_parameters
            .iter()
            .map(|&tp| self.mapper_map(mapper, tp))
            .collect();
        let alias_symbol = t.alias().symbol();
        let key_alias = alias_symbol
            .get()
            .map(|symbol| (symbol, &alias_type_arguments[..]));
        let key = instantiation_key(
            t.bits(),
            type_instantiation_key_parts(
                &type_arguments,
                key_alias,
                false, /*singleSignature*/
            ),
        );
        let known = self.known_instantiation(key);
        if known.is_some() {
            return known;
        }
        let alias = if alias_symbol.is_some() {
            TypeAliasId::new(&self.heap, alias_symbol, self.list(&alias_type_arguments))
        } else {
            TypeAliasId::NIL
        };
        let result = self.instantiate_anonymous_type(t, mapper, alias);
        if key == of.key {
            // `get_object_type_instantiation` gives it to the slot.
            return result;
        }
        // As there: the new type depends on its key and the list only.
        let slot = Instantiation(key, 0);
        if of.is_open {
            self.set(slot, result)
        } else {
            self.set_final(slot, result)
        }
    }

    /// The test of Go `instantiateConstituent` that avoids a circular
    /// constraint. A `true` is right only for who asks.
    fn is_resolving_base_constraint(&mut self, type_variable: TypeId) -> bool {
        let start = self.find_resolution_cycle_start_index(
            TypeSystemEntity::Type(type_variable),
            TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT,
        );
        if start < 0 {
            return false;
        }
        self.close_cycle(self.type_resolutions[start as usize].time);
        true
    }

    // Go: checker/checker.go:23106 hasArrayOrTypeTypeConstraint
    pub fn has_array_or_type_type_constraint(&mut self, type_variable: TypeId) -> bool {
        let constraint = self.get_constraint_of_type_parameter(type_variable);
        constraint.is_some()
            && self.every_type(constraint, &mut |c: &mut Checker, t: TypeId| {
                c.is_array_or_tuple_type(t)
            })
    }

    // Go: checker/checker.go:23111 instantiateMappedArrayType
    pub fn instantiate_mapped_array_type(
        &mut self,
        array_type: TypeId,
        mapped_type: TypeId,
        m: MapperId,
    ) -> TypeId {
        let number_type = self.number_type;
        let element_type = self.instantiate_mapped_type_template(
            mapped_type,
            number_type,
            true, /*isOptional*/
            m,
        );
        if self.is_error_type(element_type) {
            return self.error_type;
        }
        let is_readonly = self.is_readonly_array_type(array_type);
        let modifiers = self.get_mapped_type_modifiers(mapped_type);
        self.create_array_type_ex(
            element_type,
            get_modified_readonly_state(is_readonly, modifiers),
        )
    }

    // Go: checker/checker.go:23119 instantiateMappedTupleType
    pub fn instantiate_mapped_tuple_type(
        &mut self,
        tuple_type: TypeId,
        mapped_type: TypeId,
        type_variable: TypeId,
        m: MapperId,
    ) -> TypeId {
        // We apply the mapped type's template type to each of the fixed part elements. For variadic elements, we
        // apply the mapped type itself to the variadic element type. For other elements in the variable part of the
        // tuple, we surround the element type with an array type and apply the mapped type to that. This ensures
        // that we get sequential property key types for the fixed part of the tuple, and property key type number
        // for the remaining elements. For example
        //
        //   type Keys<T> = { [K in keyof T]: K };
        //   type Foo<T extends any[]> = Keys<[string, string, ...T, string]>; // ["0", "1", ...Keys<T>, number]
        //
        let element_infos = tuple_type.target_tuple_type().element_infos();
        let fixed_length = tuple_type.target_tuple_type().fixed_length();
        let mut fixed_mapper = m;
        if fixed_length != 0 {
            fixed_mapper = self.prepend_type_mapping(type_variable, tuple_type, m);
        }
        let modifiers = self.get_mapped_type_modifiers(mapped_type);
        let element_types = self.get_element_types(tuple_type);
        let mut new_element_types: Vec<TypeId> = vec![TypeId::NIL; element_types.len()];
        let mut new_element_infos = element_infos.to_vec();
        for (i, e) in element_types.into_iter().enumerate() {
            let flags = element_infos[i].flags();
            let mapped: TypeId;
            if (i as i32) < fixed_length {
                let key = self.get_string_literal_type(&i.to_string());
                mapped = self.instantiate_mapped_type_template(
                    mapped_type,
                    key,
                    flags.intersects(ElementFlags::OPTIONAL),
                    fixed_mapper,
                );
            } else if flags.intersects(ElementFlags::VARIADIC) {
                let prepended = self.prepend_type_mapping(type_variable, e, m);
                mapped = self.instantiate_type(mapped_type, prepended);
            } else {
                let array_type = self.create_array_type(e);
                let prepended = self.prepend_type_mapping(type_variable, array_type, m);
                let instantiated = self.instantiate_type(mapped_type, prepended);
                let element = self.get_element_type_of_array_type(instantiated);
                mapped = if element.is_nil() {
                    self.unknown_type
                } else {
                    element
                };
            }
            if modifiers.intersects(MappedTypeModifiers::INCLUDE_OPTIONAL) {
                if flags.intersects(ElementFlags::REQUIRED) {
                    new_element_infos[i] = TupleElementInfo::new(
                        &self.heap,
                        ElementFlags::OPTIONAL,
                        element_infos[i].labeled_declaration(),
                    );
                }
            } else if modifiers.intersects(MappedTypeModifiers::EXCLUDE_OPTIONAL) {
                if flags.intersects(ElementFlags::OPTIONAL) {
                    new_element_infos[i] = TupleElementInfo::new(
                        &self.heap,
                        ElementFlags::REQUIRED,
                        element_infos[i].labeled_declaration(),
                    );
                }
            }
            new_element_types[i] = mapped;
        }
        let tuple_readonly = tuple_type.target_tuple_type().readonly();
        let mapped_modifiers = self.get_mapped_type_modifiers(mapped_type);
        let new_readonly = get_modified_readonly_state(tuple_readonly, mapped_modifiers);
        if new_element_types.contains(&self.error_type) {
            return self.error_type;
        }
        self.create_tuple_type_ex(&new_element_types, &new_element_infos, new_readonly)
    }

    // Go: checker/checker.go:23172 instantiateMappedTypeTemplate
    pub fn instantiate_mapped_type_template(
        &mut self,
        t: TypeId,
        key: TypeId,
        is_optional: bool,
        m: MapperId,
    ) -> TypeId {
        let type_parameter = self.get_type_parameter_from_mapped_type(t);
        let template_mapper = self.append_type_mapping(m, type_parameter, key);
        let mapped_target = t.as_mapped_type().target();
        let template_source = if mapped_target.is_some() {
            mapped_target
        } else {
            t
        };
        let template_type = self.get_template_type_from_mapped_type(template_source);
        let prop_type = self.instantiate_type(template_type, template_mapper);
        let modifiers = self.get_mapped_type_modifiers(t);
        if self.strict_null_checks
            && modifiers.intersects(MappedTypeModifiers::INCLUDE_OPTIONAL)
            && !self.maybe_type_of_kind(prop_type, TypeFlags::UNDEFINED | TypeFlags::VOID)
        {
            self.get_optional_type(prop_type, true /*isProperty*/)
        } else if self.strict_null_checks
            && modifiers.intersects(MappedTypeModifiers::EXCLUDE_OPTIONAL)
            && is_optional
        {
            self.remove_missing_or_undefined_type(prop_type)
        } else {
            prop_type
        }
    }
}

// Go: checker/checker.go:23186 getModifiedReadonlyState
pub fn get_modified_readonly_state(state: bool, modifiers: MappedTypeModifiers) -> bool {
    if modifiers.intersects(MappedTypeModifiers::INCLUDE_READONLY) {
        return true;
    } else if modifiers.intersects(MappedTypeModifiers::EXCLUDE_READONLY) {
        return false;
    }
    state
}

impl Checker {
    // Go: checker/checker.go:23196 getTypeParameterFromMappedType
    pub fn get_type_parameter_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        let mut type_parameter = self.get(t.as_mapped_type().mapped_type_parameter());
        if type_parameter.is_nil() {
            let declaration = t.as_mapped_type().declaration();
            let symbol = self.get_symbol_of_declaration(declaration.type_parameter());
            type_parameter = self.get_declared_type_of_type_parameter(symbol);
            type_parameter =
                self.set_final(t.as_mapped_type().mapped_type_parameter(), type_parameter);
        }
        type_parameter
    }

    // Go: checker/checker.go:23204 getConstraintTypeFromMappedType
    pub fn get_constraint_type_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        let slot = t.as_mapped_type().mapped_constraint_type();
        let constraint_type = self.get(slot);
        if constraint_type.is_some() {
            return constraint_type;
        }
        let frame = self.begin_fact(slot);
        let type_parameter = self.get_type_parameter_from_mapped_type(t);
        let constraint = self.get_constraint_of_type_parameter(type_parameter);
        let constraint_type = if constraint.is_some() {
            constraint
        } else {
            self.error_type
        };
        self.finish(frame, slot, constraint_type)
    }

    // Go: checker/checker.go:23212 getNameTypeFromMappedType
    pub fn get_name_type_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        let m = t.as_mapped_type();
        let name_type_node = m.declaration().name_type();
        if name_type_node.is_nil() {
            return TypeId::NIL;
        }
        let mut name_type = self.get(m.mapped_name_type());
        if name_type.is_nil() {
            let frame = self.begin_fact(m.mapped_name_type());
            let type_from_node = self.get_type_from_type_node(name_type_node);
            name_type = self.instantiate_type(type_from_node, m.mapper());
            name_type = self.finish(frame, m.mapped_name_type(), name_type);
        }
        name_type
    }

    // Go: checker/checker.go:23223 getTemplateTypeFromMappedType
    pub fn get_template_type_from_mapped_type(&mut self, t: TypeId) -> TypeId {
        let mut template_type = self.get(t.as_mapped_type().template_type());
        if template_type.is_nil() {
            let frame = self.begin_fact(t.as_mapped_type().template_type());
            let declaration = t.as_mapped_type().declaration();
            template_type = if declaration.type_().is_some() {
                let type_from_node = self.get_type_from_type_node(declaration.type_());
                let is_optional = self
                    .get_mapped_type_modifiers(t)
                    .intersects(MappedTypeModifiers::INCLUDE_OPTIONAL);
                let with_optionality =
                    self.add_optionality_ex(type_from_node /*isProperty*/, true, is_optional);
                self.instantiate_type(with_optionality, t.as_mapped_type().mapper())
            } else {
                self.error_type
            };
            template_type = self.finish(frame, t.as_mapped_type().template_type(), template_type);
        }
        template_type
    }

    // Go: checker/checker.go:23235 isMappedTypeWithKeyofConstraintDeclaration
    pub fn is_mapped_type_with_keyof_constraint_declaration(&self, t: TypeId) -> bool {
        let constraint_declaration = self.get_constraint_declaration_for_mapped_type(t);
        is_type_operator_node(constraint_declaration)
            && constraint_declaration.operator() == SyntaxKind::KeyOfKeyword
    }

    // Go: checker/checker.go:23240 getConstraintDeclarationForMappedType
    pub fn get_constraint_declaration_for_mapped_type(&self, t: TypeId) -> Node {
        t.as_mapped_type()
            .declaration()
            .type_parameter()
            .constraint()
    }

    // Go: checker/checker.go:23244 getApparentMappedTypeKeys
    pub fn get_apparent_mapped_type_keys(
        &mut self,
        name_type: TypeId,
        target_type: TypeId,
    ) -> TypeId {
        let modifiers_type_of_target = self.get_modifiers_type_from_mapped_type(target_type);
        let modifiers_type = self.get_apparent_type(modifiers_type_of_target);
        let mut mapped_keys: Vec<TypeId> = Vec::new();
        self.for_each_mapped_type_property_key_type_and_index_signature_key_type(
            modifiers_type,
            TypeFlags::STRING_OR_NUMBER_LITERAL_OR_UNIQUE,
            false,
            &mut |c: &mut Checker, t: TypeId| {
                let type_parameter = c.get_type_parameter_from_mapped_type(target_type);
                let mapper = c.append_type_mapping(target_type.mapper(), type_parameter, t);
                mapped_keys.push(c.instantiate_type(name_type, mapper));
            },
        );
        self.get_union_type(&mapped_keys)
    }

    // Go: checker/checker.go:23253 forEachMappedTypePropertyKeyTypeAndIndexSignatureKeyType
    pub fn for_each_mapped_type_property_key_type_and_index_signature_key_type(
        &mut self,
        t: TypeId,
        include: TypeFlags,
        strings_only: bool,
        cb: &mut dyn FnMut(&mut Checker, TypeId),
    ) {
        for prop in self.get_properties_of_type(t) {
            let key_type = self.get_literal_type_from_property(prop, include, false);
            cb(self, key_type);
        }
        if t.flags().intersects(TypeFlags::ANY) {
            let string_type = self.string_type;
            cb(self, string_type);
        } else {
            for info in self.get_index_infos_of_type(t) {
                let key_type = info.key_type();
                if !strings_only
                    || key_type
                        .flags()
                        .intersects(TypeFlags::STRING | TypeFlags::TEMPLATE_LITERAL)
                {
                    cb(self, key_type);
                }
            }
        }
    }

    // Go: checker/checker.go:23268 instantiateReverseMappedType
    pub fn instantiate_reverse_mapped_type(&mut self, t: TypeId, m: MapperId) -> TypeId {
        let r_mapped_type = t.as_reverse_mapped_type().mapped_type();
        let r_constraint_type = t.as_reverse_mapped_type().constraint_type();
        let r_source = t.as_reverse_mapped_type().source();
        let inner_mapped_type = self.instantiate_type(r_mapped_type, m);
        if !inner_mapped_type
            .object_flags()
            .intersects(ObjectFlags::MAPPED)
        {
            return t;
        }
        let inner_index_type = self.instantiate_type(r_constraint_type, m);
        if !inner_index_type.flags().intersects(TypeFlags::INDEX) {
            return t;
        }
        let source = self.instantiate_type(r_source, m);
        let instantiated = self.infer_type_for_homomorphic_mapped_type(
            source,
            inner_mapped_type,
            inner_index_type,
        );
        if instantiated.is_some() {
            return instantiated;
        }
        t
        // Nested invocation of `inferTypeForHomomorphicMappedType` or the `source` instantiated into something unmappable
    }

    // Go: checker/checker.go:23286 instantiateTypeAlias
    pub fn instantiate_type_alias(&mut self, alias: TypeAliasId, m: MapperId) -> TypeAliasId {
        if alias.is_nil() {
            return TypeAliasId::NIL;
        }
        let type_arguments = self.instantiate_types(&alias.type_arguments(), m);
        TypeAliasId::new(&self.heap, alias.symbol(), self.list(&type_arguments))
    }

    // Go: checker/checker.go:23293 instantiateTypes
    pub fn instantiate_types(&mut self, types: &[TypeId], m: MapperId) -> Vec<TypeId> {
        self.instantiate_list(types, m, Checker::instantiate_type)
    }

    /// Go `instantiateTypes` into a scratch list: `out` is cleared, then gets
    /// `instantiate_type(t, m)` for each `t` of `types`. Same calls in the
    /// same order as `instantiate_types`, with no heap list for up to 8.
    pub fn instantiate_types_into(
        &mut self,
        types: &[TypeId],
        m: MapperId,
        out: &mut SmallVec<[TypeId; 8]>,
    ) {
        out.clear();
        out.reserve(types.len());
        for &t in types {
            let instantiated = self.instantiate_type(t, m);
            out.push(instantiated);
        }
    }

    // Go: checker/checker.go:23301 instantiateSignatures
    pub fn instantiate_signatures(
        &mut self,
        signatures: &[SignatureId],
        m: MapperId,
    ) -> Vec<SignatureId> {
        self.instantiate_list(signatures, m, Checker::instantiate_signature)
    }

    // Go: checker/checker.go:23305 instantiateIndexInfos
    pub fn instantiate_index_infos(
        &mut self,
        index_infos: &[IndexInfoId],
        m: MapperId,
    ) -> Vec<IndexInfoId> {
        self.instantiate_list(index_infos, m, Checker::instantiate_index_info)
    }

    // Go: checker/checker.go:23309 instantiateList
    // PORT: Go returns the input slice itself when nothing changes. Rust
    // returns an owned copy in that case.
    pub fn instantiate_list<T: Copy + PartialEq>(
        &mut self,
        values: &[T],
        m: MapperId,
        instantiator: fn(&mut Checker, T, MapperId) -> T,
    ) -> Vec<T> {
        for (i, &value) in values.iter().enumerate() {
            let mapped = instantiator(self, value, m);
            if mapped != value {
                let mut result: Vec<T> = Vec::with_capacity(values.len());
                result.extend_from_slice(&values[..i]);
                result.push(mapped);
                for j in i + 1..values.len() {
                    result.push(instantiator(self, values[j], m));
                }
                return result;
            }
        }
        values.to_vec()
    }

    /// Go `instantiateList` for callers that only test `core.Same` on the
    /// result: `None` when no element changes (Go returns the input slice).
    pub fn instantiate_list_if_changed<T: Copy + PartialEq>(
        &mut self,
        values: &[T],
        m: MapperId,
        instantiator: fn(&mut Checker, T, MapperId) -> T,
    ) -> Option<Vec<T>> {
        for (i, &value) in values.iter().enumerate() {
            let mapped = instantiator(self, value, m);
            if mapped != value {
                let mut result: Vec<T> = Vec::with_capacity(values.len());
                result.extend_from_slice(&values[..i]);
                result.push(mapped);
                for &rest in &values[i + 1..] {
                    result.push(instantiator(self, rest, m));
                }
                return Some(result);
            }
        }
        None
    }

    // Go: checker/checker.go:23325 tryGetTypeFromTypeNode
    pub fn try_get_type_from_type_node(&mut self, node: Node) -> TypeId {
        let type_node = node.type_();
        if type_node.is_some() {
            return self.get_type_from_type_node(type_node);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:23333 getTypeFromTypeNode
    pub fn get_type_from_type_node(&mut self, node: Node) -> TypeId {
        let t = self.get_type_from_type_node_worker(node);
        self.get_conditional_flow_type_of_type(t, node)
    }

    // Go: checker/checker.go:23664 getTypeFromTypeNodeWorker
    pub fn get_type_from_type_node_worker(&mut self, node: Node) -> TypeId {
        match node.kind() {
            SyntaxKind::AnyKeyword | SyntaxKind::JsDocAllType => self.any_type,
            SyntaxKind::JsDocNonNullableType => self.get_type_from_type_node(node.type_()),
            SyntaxKind::JsDocNullableType => {
                let t = self.get_type_from_type_node(node.type_());
                if self.strict_null_checks {
                    self.get_nullable_type(t, TypeFlags::NULL)
                } else {
                    t
                }
            }
            SyntaxKind::JsDocVariadicType => {
                let t = self.get_type_from_type_node(node.type_());
                self.create_array_type(t)
            }
            SyntaxKind::JsDocOptionalType => {
                let t = self.get_type_from_type_node(node.type_());
                self.add_optionality(t)
            }
            SyntaxKind::UnknownKeyword => self.unknown_type,
            SyntaxKind::StringKeyword => self.string_type,
            SyntaxKind::NumberKeyword => self.number_type,
            SyntaxKind::BigIntKeyword => self.bigint_type,
            SyntaxKind::BooleanKeyword => self.boolean_type,
            SyntaxKind::SymbolKeyword => self.es_symbol_type,
            SyntaxKind::VoidKeyword => self.void_type,
            SyntaxKind::UndefinedKeyword => self.undefined_type,
            SyntaxKind::NullKeyword => self.null_type,
            SyntaxKind::NeverKeyword => self.never_type,
            SyntaxKind::ObjectKeyword => self.non_primitive_type,
            SyntaxKind::IntrinsicKeyword => self.intrinsic_marker_type,
            SyntaxKind::ThisType | SyntaxKind::ThisKeyword => {
                self.get_type_from_this_type_node(node)
            }
            SyntaxKind::LiteralType => self.get_type_from_literal_type_node(node),
            SyntaxKind::TypeReference | SyntaxKind::ExpressionWithTypeArguments => {
                self.get_type_from_type_reference(node)
            }
            SyntaxKind::TypePredicate => {
                if node.asserts_modifier().is_some() {
                    return self.void_type;
                }
                self.boolean_type
            }
            SyntaxKind::TypeQuery => self.get_type_from_type_query_node(node),
            SyntaxKind::ArrayType | SyntaxKind::TupleType => {
                self.get_type_from_array_or_tuple_type_node(node)
            }
            SyntaxKind::OptionalType => self.get_type_from_optional_type_node(node),
            SyntaxKind::UnionType => self.get_type_from_union_type_node(node),
            SyntaxKind::IntersectionType => self.get_type_from_intersection_type_node(node),
            SyntaxKind::NamedTupleMember => self.get_type_from_named_tuple_type_node(node),
            SyntaxKind::ParenthesizedType => self.get_type_from_type_node(node.type_()),
            SyntaxKind::RestType => self.get_type_from_rest_type_node(node),
            SyntaxKind::FunctionType | SyntaxKind::ConstructorType | SyntaxKind::TypeLiteral => {
                self.get_type_from_type_literal_or_function_or_constructor_type_node(node)
            }
            SyntaxKind::TypeOperator => self.get_type_from_type_operator_node(node),
            SyntaxKind::IndexedAccessType => self.get_type_from_indexed_access_type_node(node),
            SyntaxKind::TemplateLiteralType => self.get_type_from_template_type_node(node),
            SyntaxKind::MappedType => self.get_type_from_mapped_type_node(node),
            SyntaxKind::ConditionalType => self.get_type_from_conditional_type_node(node),
            SyntaxKind::InferType => self.get_type_from_infer_type_node(node),
            SyntaxKind::ImportType => self.get_type_from_import_type_node(node),
            SyntaxKind::Identifier
            | SyntaxKind::QualifiedName
            | SyntaxKind::PropertyAccessExpression => {
                // These aren't valid TypeNodes, but we treat them as such because `IsPartOfTypeNode` returns `true` for them
                // when they name a type. Callers should first ensure the node is a type expression by calling `IsPartOfTypeNode`.
                let symbol = self.get_symbol_at_location(node, false /*ignoreErrors*/);
                if symbol.is_some() {
                    return self.get_declared_type_of_symbol(symbol);
                }
                self.error_type
            }
            _ => self.error_type,
        }
    }

    // Go: checker/checker.go:23426 getTypeFromThisTypeNode
    pub fn get_type_from_this_type_node(&mut self, node: Node) -> TypeId {
        let mut linked = self.linked_type(node);
        if linked.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            let t = self.get_this_type(node);
            linked = t;
            linked = self.finish(frame, NodeType(node), linked);
        }
        linked
    }

    // Go: checker/checker.go:23434 getThisType
    pub fn get_this_type(&mut self, node: Node) -> TypeId {
        let container = get_this_container(
            node,  /*includeArrowFunctions*/
            false, /*includeClassComputedPropertyName*/
            false,
        );
        if container.is_some() {
            let parent = container.parent();
            if parent.is_some() && (is_class_like(parent) || is_interface_declaration(parent)) {
                if !is_static(container)
                    && (!is_constructor_declaration(container)
                        || is_node_descendant_of(node, container.body()))
                {
                    let symbol = self.get_symbol_of_declaration(parent);
                    let declared = self.get_declared_type_of_class_or_interface(symbol);
                    let this_type = declared.as_interface_type().this_type();
                    return if this_type.is_some() {
                        this_type
                    } else {
                        self.error_type
                    };
                }
            }
        }
        self.error(
            node,
            diag::A_this_type_is_available_only_in_a_non_static_member_of_a_class_or_interface,
            args![],
        );
        self.error_type
    }

    // Go: checker/checker.go:23448 getTypeFromLiteralTypeNode
    pub fn get_type_from_literal_type_node(&mut self, node: Node) -> TypeId {
        if node.literal().kind() == SyntaxKind::NullKeyword {
            return self.null_type;
        }
        let mut linked = self.linked_type(node);
        if linked.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            let t = self.check_expression(node.literal());
            let resolved = self.get_regular_type_of_literal_type(t);
            linked = resolved;
            linked = self.finish(frame, NodeType(node), linked);
        }
        linked
    }

    // Go: checker/checker.go:23459 getTypeFromTypeLiteralOrFunctionOrConstructorTypeNode
    pub fn get_type_from_type_literal_or_function_or_constructor_type_node(
        &mut self,
        node: Node,
    ) -> TypeId {
        let mut linked = self.linked_type(node);
        if linked.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            // Deferred resolution of members is handled by resolveObjectTypeMembers
            let alias = self.get_alias_for_type_node(node);
            let sym = node.symbol();
            let resolved =
                if sym.is_nil() || self.get_members_of_symbol(sym).is_empty() && alias.is_nil() {
                    self.empty_type_literal_type
                } else {
                    let t = self.new_object_type(ObjectFlags::ANONYMOUS, node.symbol());
                    t.set_alias(alias);
                    t
                };
            linked = resolved;
            linked = self.finish(frame, NodeType(node), linked);
        }
        linked
    }

    // Go: checker/checker.go:23475 getTypeFromIndexedAccessTypeNode
    pub fn get_type_from_indexed_access_type_node(&mut self, node: Node) -> TypeId {
        let mut linked = self.linked_type(node);
        if linked.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            let object_type = self.get_type_from_type_node(node.object_type());
            let index_type = self.get_type_from_type_node(node.index_type());
            let potential_alias = self.get_alias_for_type_node(node);
            let resolved = self.get_indexed_access_type_ex(
                object_type,
                index_type,
                AccessFlags::NONE,
                node,
                potential_alias,
            );
            linked = resolved;
            linked = self.finish(frame, NodeType(node), linked);
        }
        linked
    }

    // Go: checker/checker.go:23486 getTypeFromTypeOperatorNode
    pub fn get_type_from_type_operator_node(&mut self, node: Node) -> TypeId {
        let mut linked = self.linked_type(node);
        if linked.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            let arg_type = node.type_();
            let resolved = match node.operator() {
                SyntaxKind::KeyOfKeyword => {
                    let t = self.get_type_from_type_node(arg_type);
                    self.get_index_type(t)
                }
                SyntaxKind::UniqueKeyword => {
                    if arg_type.kind() == SyntaxKind::SymbolKeyword {
                        self.get_es_symbol_like_type_for_node(walk_up_parenthesized_types(
                            node.parent(),
                        ))
                    } else {
                        self.error_type
                    }
                }
                SyntaxKind::ReadonlyKeyword => self.get_type_from_type_node(arg_type),
                _ => panic!("Unhandled case in getTypeFromTypeOperatorNode"),
            };
            linked = resolved;
            linked = self.finish(frame, NodeType(node), linked);
        }
        linked
    }

    // Go: checker/checker.go:23508 getESSymbolLikeTypeForNode
    pub fn get_es_symbol_like_type_for_node(&mut self, node: Node) -> TypeId {
        if is_valid_es_symbol_declaration(node) {
            let symbol = self.get_symbol_of_node(node);
            if symbol.is_some() {
                if let Some(unique_type) = self.tables.unique_es_symbol_types.get(symbol) {
                    return unique_type;
                }
                let mut b = String::new();
                b.push_str(INTERNAL_SYMBOL_NAME_PREFIX);
                b.push('@');
                b.push_str(&symbol.name());
                b.push('@');
                b.push_str(&symbol_handle_number(symbol).to_string());
                let unique_type = self.new_unique_es_symbol_type(symbol, &b);
                return self
                    .tables
                    .unique_es_symbol_types
                    .insert(&self.heap, symbol, unique_type);
            }
        }
        self.es_symbol_type
    }

    // Go: checker/checker.go:23529 getTypeFromTypeReference
    pub fn get_type_from_type_reference(&mut self, node: Node) -> TypeId {
        // PORT: a cache hit reads the links once. The miss path stores the
        // result and returns it, which is what Go reads back from the links.
        let cached = self.linked_type(node);
        if cached.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            // Cache both the resolved symbol and the resolved type. The resolved symbol is needed when we check the
            // type reference in checkTypeReferenceNode.
            // handle LS queries on the `const` in `x as const` by resolving to the type of `x`
            let resolved =
                if is_const_type_reference(node) && is_assertion_expression(node.parent()) {
                    self.check_expression_cached(node.parent().expression())
                } else {
                    let t = self.get_intended_type_from_js_doc_type_reference(node);
                    if t.is_some() {
                        t
                    } else {
                        let symbol = self.get_symbol_from_type_reference(node);
                        let t = self.get_type_reference_type(node, symbol);
                        self.get_distributed_type_parameter(node, t)
                    }
                };
            return self.finish(frame, NodeType(node), resolved);
        }
        cached
    }

    // Go: checker/checker.go:23881 getDistributedTypeParameter
    pub fn get_distributed_type_parameter(&mut self, node: Node, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::TYPE_PARAMETER)
            && !t.as_type_parameter().is_distributed()
            && self.is_in_distributive_context(node, t.symbol())
        {
            // If node is contained in a distributive conditional type for the given type parameter,
            // return the distributed form of the type parameter.
            return self.get_distributed_type_from_type_parameter(t);
        }
        t
    }

    // Returns true if the node is, or is contained in, a distributive conditional type for the given type
    // parameter symbol, or for any type parameter when symbol is nil. Types declared in such a context may
    // reference distributed type parameters, so their identity instantiation isn't the declared type itself
    // (instantiation maps distributed type parameters back to their non-distributed form).
    // Go: checker/checker.go:23894 isInDistributiveContext
    pub fn is_in_distributive_context(&mut self, node: Node, symbol: SymbolId) -> bool {
        let mut n = node;
        while n.is_some() && !is_statement(n) {
            if is_conditional_type_node(n) {
                let check_type_node = n.check_type();
                if is_simple_identifier_type_reference(check_type_node) {
                    let s = self.get_symbol_from_type_reference(check_type_node);
                    if s.is_some()
                        && s.flags().intersects(SymbolFlags::TYPE_PARAMETER)
                        && (symbol.is_nil() || s == symbol)
                    {
                        return true;
                    }
                }
            }
            n = n.parent();
        }
        false
    }

    // Go: checker/checker.go:23561 getDistributedTypeFromTypeParameter
    pub fn get_distributed_type_from_type_parameter(&mut self, t: TypeId) -> TypeId {
        let mut distributed_type = self.get(t.as_type_parameter().distributed_type());
        if distributed_type.is_nil() {
            distributed_type = self.new_type_parameter(t.symbol());
            let tp = distributed_type.as_type_parameter();
            tp.set_is_distributed(true);
            tp.type_parameter_constraint().init(t);
            distributed_type =
                self.set_final(t.as_type_parameter().distributed_type(), distributed_type);
        }
        distributed_type
    }

    // Returns the given conditional type with references to the distributed form of its check type parameter
    // mapped back to the non-distributed form. This is the identity instantiation of the conditional type,
    // which is cached in the instantiation map of the conditional type's root.
    // Go: checker/checker.go:23920 getNonDistributedConditionalType
    pub fn get_non_distributed_conditional_type(&mut self, t: TypeId) -> TypeId {
        let check_type = t.as_conditional_type().check_type();
        let type_parameter = self.get_non_distributed_type_parameter(check_type);
        if type_parameter == check_type {
            return t;
        }
        let slot = CachedType(CachedTypeKey {
            kind: CachedTypeKind::NON_DISTRIBUTED_CONDITIONAL_TYPE,
            type_id: t,
        });
        let cached = self.get(slot);
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(slot);
        let mapper = self.new_simple_type_mapper(type_parameter, type_parameter);
        let result = self.instantiate_type(t, mapper);
        go_assert!(
            result.flags().intersects(TypeFlags::CONDITIONAL),
            "Identity instantiation of a conditional type should remain deferred"
        );
        self.finish(frame, slot, result)
    }

    // Go: checker/checker.go:23571 getNonDistributedTypeParameter
    pub fn get_non_distributed_type_parameter(&self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::TYPE_PARAMETER) && t.as_type_parameter().is_distributed()
        {
            return self.get(t.as_type_parameter().type_parameter_constraint());
        }
        t
    }

    // Go: checker/checker.go:23953 getIntendedTypeFromJSDocTypeReference
    pub fn get_intended_type_from_js_doc_type_reference(&mut self, node: Node) -> TypeId {
        if node.flags().intersects(NodeFlags::JS_DOC)
            && is_type_reference_node(node)
            && !is_heritage_type_reference(node)
        {
            let type_name = node.type_name();
            if is_identifier(type_name) {
                let type_args = node.type_arguments();
                match type_name.text() {
                    "String" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.string_type;
                    }
                    "Number" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.number_type;
                    }
                    "BigInt" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.bigint_type;
                    }
                    "Boolean" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.boolean_type;
                    }
                    "Void" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.void_type;
                    }
                    "Undefined" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.undefined_type;
                    }
                    "Null" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.null_type;
                    }
                    "Function" | "function" => {
                        self.check_no_type_arguments(node, SymbolId::NIL);
                        return self.global_function_type;
                    }
                    "array" => {
                        if type_args.is_empty() && !self.no_implicit_any {
                            return self.any_array_type;
                        }
                    }
                    "promise" => {
                        if type_args.is_empty() && !self.no_implicit_any {
                            let any_type = self.any_type;
                            return self.create_promise_type(any_type);
                        }
                    }
                    "Object" => {
                        if type_args.len() == 2 {
                            let record_symbol = self.get_global_record_symbol();
                            if record_symbol.is_some() {
                                let index_type = self.get_type_from_type_node(type_args.get(0));
                                if self.is_valid_index_key_type(index_type) {
                                    let value_type = self.get_type_from_type_node(type_args.get(1));
                                    return self.get_type_alias_instantiation(
                                        record_symbol,
                                        &[index_type, value_type],
                                        TypeAliasId::NIL,
                                    );
                                }
                            }
                            return self.any_type;
                        }
                        if !self.no_implicit_any {
                            self.check_no_type_arguments(node, SymbolId::NIL);
                            return self.any_type;
                        }
                    }
                    _ => {}
                }
            }
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:23639 getSymbolFromTypeReference
    pub fn get_symbol_from_type_reference(&mut self, node: Node) -> SymbolId {
        let mut linked = self.linked_symbol(node);
        if linked.is_nil() {
            // A name does not depend on what its reader has read before.
            let frame = self.begin_fact(NodeSymbol(node));
            // The `const` in a `const` assertion resolves to nothing; resolveName knows not to
            // report an error for it, so no special-casing is needed here.
            linked = self.resolve_type_reference_name(
                node,
                SymbolFlags::TYPE,
                false, /*ignoreErrors*/
            );
            linked = self.finish(frame, NodeSymbol(node), linked);
        }
        linked
    }

    // Go: checker/checker.go:23649 resolveTypeReferenceName
    pub fn resolve_type_reference_name(
        &mut self,
        type_reference: Node,
        meaning: SymbolFlags,
        ignore_errors: bool,
    ) -> SymbolId {
        let name = get_type_reference_name(type_reference);
        if name.is_nil() {
            return self.unknown_symbol;
        }
        let symbol = self.resolve_entity_name(
            name,
            meaning,
            ignore_errors,
            false,     /*dontResolveAlias*/
            Node::NIL, /*location*/
        );
        if symbol.is_some() && symbol != self.unknown_symbol {
            return symbol;
        }
        if ignore_errors {
            return self.unknown_symbol;
        }
        self.get_unresolved_symbol_for_entity_name(name)
    }

    // Go: checker/checker.go:23664 getUnresolvedSymbolForEntityName
    pub fn get_unresolved_symbol_for_entity_name(&mut self, name: Node) -> SymbolId {
        let identifier = match name.kind() {
            SyntaxKind::QualifiedName => name.right(),
            SyntaxKind::PropertyAccessExpression => name.name(),
            _ => name,
        };
        let text = identifier.text();
        if !text.is_empty() {
            let parent_symbol = match name.kind() {
                SyntaxKind::QualifiedName => {
                    self.get_unresolved_symbol_for_entity_name(name.left())
                }
                SyntaxKind::PropertyAccessExpression => {
                    self.get_unresolved_symbol_for_entity_name(name.expression())
                }
                _ => SymbolId::NIL,
            };
            let path = if parent_symbol.is_some() {
                format!("{}.{}", self.get_symbol_path(parent_symbol), text)
            } else {
                text.to_string()
            };
            let path = Name::from(path.as_str());
            if let Some(result) = self.tables.unresolved_symbols.get(path) {
                return result;
            }
            let result = self.new_symbol_ex(SymbolFlags::TYPE_ALIAS, text, CheckFlags::UNRESOLVED);
            result.set_parent(parent_symbol);
            let links = self.type_alias_links(result);
            links.declared_type().init(self.unresolved_type);
            return self
                .tables
                .unresolved_symbols
                .insert(&self.heap, path, result);
        }
        self.unknown_symbol
    }

    // Go: checker/checker.go:23701 getSymbolPath
    pub fn get_symbol_path(&self, symbol: SymbolId) -> String {
        let parent = symbol.parent();
        if parent.is_some() {
            return format!("{}.{}", self.get_symbol_path(parent), symbol.name());
        }
        symbol.name().to_string()
    }

    // Go: checker/checker.go:23708 getTypeReferenceType
    pub fn get_type_reference_type(&mut self, node: Node, symbol: SymbolId) -> TypeId {
        if symbol == self.unknown_symbol {
            return self.error_type;
        }
        let flags = symbol.flags();
        if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE) {
            return self.get_type_from_class_or_interface_reference(node, symbol);
        }
        if flags.intersects(SymbolFlags::TYPE_ALIAS) {
            return self.get_type_from_type_alias_reference(node, symbol);
        }
        // Get type from reference to named type that cannot be generic (enum or type parameter)
        let res = self.try_get_declared_type_of_symbol(symbol);
        if res.is_some() && self.check_no_type_arguments(node, symbol) {
            return self.get_regular_type_of_literal_type(res);
        }

        // !!! Resolving values as types for JS
        self.error_type
    }

    /**
     * Get type from type-reference that reference to class or interface
     */
    // Go: checker/checker.go:24102 getTypeFromClassOrInterfaceReference
    pub fn get_type_from_class_or_interface_reference(
        &mut self,
        node: Node,
        symbol: SymbolId,
    ) -> TypeId {
        let merged = self.get_merged_symbol(symbol);
        let t = self.get_declared_type_of_class_or_interface(merged);
        let type_parameters = t.as_interface_type().local_type_parameters();
        if !type_parameters.is_empty() {
            let num_type_arguments = node.type_arguments().len() as i32;
            let min_type_argument_count = self.get_min_type_argument_count(&type_parameters);
            let is_js = is_in_js_file(node);
            let is_js_implicit_any = !self.no_implicit_any && is_js;
            if !is_js_implicit_any
                && (num_type_arguments < min_type_argument_count
                    || num_type_arguments > type_parameters.len() as i32)
            {
                let message: &'static crate::diagnostics::Message;

                let missing_augments_tag = is_js && is_expression_with_type_arguments(node);
                if missing_augments_tag {
                    message = if (min_type_argument_count as usize) < type_parameters.len() {
                        diag::Expected_0_1_type_arguments_provide_these_with_an_extends_tag
                    } else {
                        diag::Expected_0_type_arguments_provide_these_with_an_extends_tag
                    };
                } else {
                    message = if (min_type_argument_count as usize) < type_parameters.len() {
                        diag::Generic_type_0_requires_between_1_and_2_type_arguments
                    } else {
                        diag::Generic_type_0_requires_1_type_argument_s
                    };
                }
                let type_str = self.type_to_string_ex(
                    t,
                    Node::NIL, /*enclosingDeclaration*/
                    TypeFormatFlags::WRITE_ARRAY_AS_GENERIC_TYPE,
                    None,
                );
                self.error(
                    node,
                    message,
                    args![type_str, min_type_argument_count, type_parameters.len()],
                );
                if !is_js {
                    // TODO: Adopt same permissive behavior in TS as in JS to reduce follow-on editing experience failures (requires editing fillMissingTypeArguments)
                    return self.error_type;
                }
            }
            if node.kind() == SyntaxKind::TypeReference
                && self.is_deferred_type_reference_node(
                    node,
                    num_type_arguments != type_parameters.len() as i32,
                )
            {
                return self.create_deferred_type_reference(
                    t,
                    node,
                    MapperId::NIL,    /*mapper*/
                    TypeAliasId::NIL, /*alias*/
                );
            }
            // In a type reference, the outer type parameters of the referenced class or interface are automatically
            // supplied as type arguments and the type reference only specifies arguments for the local type parameters
            // of the class or interface.
            let node_type_arguments = self.get_type_arguments_from_node(node);
            let local_type_arguments = self.fill_missing_type_arguments(
                &node_type_arguments,
                &type_parameters,
                min_type_argument_count,
                is_js,
            );
            // PORT: the arguments stay on the stack; `create_type_reference_ex`
            // copies them only on a cache miss.
            // PERF: copy loops, not `from_slice` (memmove and memcpy calls).
            let outer_type_parameters = t.as_interface_type().outer_type_parameters();
            let mut type_arguments: SmallVec<[TypeId; 8]> =
                SmallVec::with_capacity(outer_type_parameters.len() + local_type_arguments.len());
            type_arguments.extend(outer_type_parameters);
            type_arguments.extend(local_type_arguments.iter().copied());
            return self.create_type_reference_ex(t, &type_arguments, ObjectFlags::FROM_TYPE_NODE);
        }
        if self.check_no_type_arguments(node, symbol) {
            return t;
        }
        self.error_type
    }
}

// Go: checker/checker.go:23578 isSimpleIdentifierTypeReference
pub fn is_simple_identifier_type_reference(node: Node) -> bool {
    is_type_reference_node(node)
        && is_identifier(node.type_name())
        && node.type_argument_list().is_nil()
}

// isHeritageTypeReference reports whether node names the class or interface
// in a heritage clause or a JSDoc @augments or @implements tag.
// Go: checker/checker.go:23949 isHeritageTypeReference
fn is_heritage_type_reference(node: Node) -> bool {
    let parent = node.parent();
    is_heritage_clause(parent) || is_js_doc_augments_tag(parent) || is_js_doc_implements_tag(parent)
}

/// The declaration in Go `getObjectTypeInstantiation`.
fn instantiated_declaration(t: TypeId) -> Node {
    if t.object_flags()
        .intersects(ObjectFlags::REFERENCE | ObjectFlags::INSTANTIATION_EXPRESSION_TYPE)
    {
        // Deferred type reference or instantiation expression
        t.node()
    } else if let Some(&declaration) = t.symbol().declarations().first() {
        declaration
    } else {
        // No symbol, or one that the checker made. Go stops here too, and a trace
        // goes on (`tracing::display`).
        if t.symbol().is_nil() {
            crate::core::go_nil_dereference_at(0x10);
        }
        crate::core::go_panic("runtime error: index out of range [0] with length 0".to_string())
    }
}

/// What `instantiate_mapped_type` needs of the call of
/// `get_object_type_instantiation` around it.
#[derive(Clone, Copy)]
struct MappedInstantiation {
    type_parameters: List<TypeId>,
    /// The key of the instantiation.
    key: CacheHashKey,
    /// `type_parameters` comes with the context of a function around the
    /// declaration.
    is_open: bool,
}
