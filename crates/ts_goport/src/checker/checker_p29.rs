use std::borrow::Cow;

#[cfg(debug_assertions)]
use crate::checker::recheck::Call;
use crate::prelude::*;

/// Is `declaration` an index signature with a key type such as `string`?
fn has_keyword_key(declaration: Node) -> bool {
    if !is_index_signature_declaration(declaration) || declaration.parameters().len() != 1 {
        return false;
    }
    let key = declaration.parameters().get(0).type_();
    key.is_some()
        && matches!(
            key.kind(),
            SyntaxKind::StringKeyword | SyntaxKind::NumberKeyword | SyntaxKind::SymbolKeyword
        )
}

impl Checker {
    /// Is `t` the `T` of an `infer T` in `Foo<infer T>` without `extends`, and has the
    /// parameter of `Foo` in its place no constraint, or `unknown`? Then `T` has in each order no
    /// base constraint, `unknown`, or a circle (`get_inferred_type_parameter_constraint`).
    /// None of them makes `T & P` a constrained type variable or another type.
    // PERF: often `Foo` itself asks for `1 & T`, to see if `T` is `any`. That is
    // a circle in each file, and each file kept all that it found with it.
    fn stands_for_unconstrained(&self, t: TypeId) -> bool {
        if !t.flags().intersects(TypeFlags::TYPE_PARAMETER) || t.symbol().is_nil() {
            return false;
        }
        let declarations = t.symbol().declarations();
        if t.as_type_parameter().target().is_some() || declarations.len() != 1 {
            return false;
        }
        let infer = declarations[0].parent();
        let reference = infer.parent();
        if !is_infer_type_node(infer)
            || !is_type_reference_node(reference)
            || declarations[0].constraint().is_some()
        {
            return false;
        }
        // This only looks at what is public. So the job asks nothing that Go
        // does not ask here.
        let symbol = self.settled(NodeSymbol(reference));
        let index = reference.type_arguments().iter().position(|n| n == infer);
        let (true, Some(index)) = (symbol.is_some(), index) else {
            return false;
        };
        let parameters = self.settled(self.find_type_alias_links(symbol).type_parameters());
        let Some(parameter) = parameters.all().get(index).copied() else {
            return false;
        };
        let slot = parameter.as_type_parameter().type_parameter_constraint();
        let constraint = self.settled(slot);
        constraint == self.no_constraint_type || constraint == self.unknown_type
    }

    // Go: checker/checker.go:27028 intersectTypes
    pub fn intersect_types(&mut self, type1: TypeId, type2: TypeId) -> TypeId {
        if type1.is_nil() {
            return type2;
        }
        if type2.is_nil() {
            return type1;
        }
        self.get_intersection_type(&[type1, type2])
    }

    // We normalize combinations of intersection and union types based on the distributive property of the '&'
    // operator. Specifically, because X & (A | B) is equivalent to X & A | X & B, we can transform intersection
    // types with union type constituents into equivalent union types with intersection type constituents and
    // effectively ensure that union types are always at the top level in type representations.
    //
    // We do not perform structural deduplication on intersection types. Intersection types are created only by the &
    // type operator and we can't reduce those because we want to support recursive intersection types. For example,
    // a type alias of the form "type List<T> = T & { next: List<T> }" cannot be reduced during its declaration.
    // Also, unlike union types, the order of the constituent types is preserved in order that overload resolution
    // for intersections of types with signatures can be deterministic.
    // Go: checker/checker.go:27056 getIntersectionType
    pub fn get_intersection_type(&mut self, types: &[TypeId]) -> TypeId {
        self.get_intersection_type_ex(
            types,
            IntersectionFlags::NONE,
            TypeAliasId::NIL, /*alias*/
        )
    }

    // Go: checker/checker.go:27060 getIntersectionTypeEx
    // PORT: Go `orderedSet[*Type]` is a stack `TypeSet` here. It keeps
    // insertion order, and `contains` and `push` are Go `contains` and `add`
    // (checker/utilities.go:963, :971). Go `add` appends with no duplicate
    // test: each caller tests `contains` or a flag first
    // (addTypeToIntersection, checker.go:26882 and :26865). The map of a
    // large set is made in `add_types_to_intersection`. The reductions below
    // change the set in place, and `new_intersection_type` copies it only
    // when it creates the type.
    pub fn get_intersection_type_ex(
        &mut self,
        types: &[TypeId],
        flags: IntersectionFlags,
        alias: TypeAliasId,
    ) -> TypeId {
        let mut type_set = TypeSet::with_capacity(types.len());
        let includes = self.add_types_to_intersection::<false>(
            &mut type_set,
            &mut FxHashSet::default(),
            TypeFlags::NONE,
            types,
            usize::MAX,
        );
        let mut object_flags = ObjectFlags::NONE;
        // An intersection type is considered empty if it contains
        // the type never, or
        // more than one unit type or,
        // an object type and a nullable type (null or undefined), or
        // a string-like type and a type known to be non-string-like, or
        // a number-like type and a type known to be non-number-like, or
        // a symbol-like type and a type known to be non-symbol-like, or
        // a void-like type and a type known to be non-void-like, or
        // a non-primitive type and a type known to be primitive.
        if includes.intersects(TypeFlags::NEVER) {
            if type_set.contains(&self.silent_never_type) {
                return self.silent_never_type;
            }
            return self.never_type;
        }
        if self.includes_disjoint_domains(includes) {
            return self.never_type;
        }
        if includes.intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
            && includes.intersects(TypeFlags::STRING_LITERAL)
        {
            let is_empty_set = self.extract_redundant_template_literals(&mut type_set);
            if is_empty_set {
                return self.never_type;
            }
        }
        if includes.intersects(TypeFlags::ANY) {
            if includes.intersects(TypeFlags::INCLUDES_WILDCARD) {
                return self.wildcard_type;
            }
            if includes.intersects(TypeFlags::INCLUDES_ERROR) {
                return self.error_type;
            }
            return self.any_type;
        }
        if !self.strict_null_checks && includes.intersects(TypeFlags::NULLABLE) {
            if includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT) {
                return self.never_type;
            }
            if includes.intersects(TypeFlags::UNDEFINED) {
                return self.undefined_type;
            }
            return self.null_type;
        }
        if includes.intersects(TypeFlags::STRING)
            && includes.intersects(
                TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING,
            )
            || includes.intersects(TypeFlags::NUMBER)
                && includes.intersects(TypeFlags::NUMBER_LITERAL)
            || includes.intersects(TypeFlags::BIG_INT)
                && includes.intersects(TypeFlags::BIG_INT_LITERAL)
            || includes.intersects(TypeFlags::ES_SYMBOL)
                && includes.intersects(TypeFlags::UNIQUE_ES_SYMBOL)
            || includes.intersects(TypeFlags::VOID) && includes.intersects(TypeFlags::UNDEFINED)
            || includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT)
                && includes.intersects(TypeFlags::DEFINITELY_NON_NULLABLE)
        {
            if !flags.intersects(IntersectionFlags::NO_SUPERTYPE_REDUCTION) {
                self.remove_redundant_supertypes(&mut type_set, includes);
            }
        }
        if includes.intersects(TypeFlags::INCLUDES_MISSING_TYPE) {
            let undefined_type = self.undefined_type;
            // PORT: Go indexes with `slices.Index`, which panics on -1 the same way.
            let index = type_set
                .iter()
                .position(|&t| t == undefined_type)
                .expect("index out of range [-1]");
            type_set[index] = self.missing_type;
        }
        if type_set.is_empty() {
            return self.unknown_type;
        }
        if type_set.len() == 1 {
            return type_set[0];
        }
        let reads = self.open_reads();
        if type_set.len() == 2 && !flags.intersects(IntersectionFlags::NO_CONSTRAINT_REDUCTION) {
            let mut type_var_index = 0;
            if !type_set[0].flags().intersects(TypeFlags::TYPE_VARIABLE) {
                type_var_index = 1;
            }
            let type_variable = type_set[type_var_index];
            let primitive_type = type_set[1 - type_var_index];
            if type_variable.flags().intersects(TypeFlags::TYPE_VARIABLE)
                && (primitive_type
                    .flags()
                    .intersects(TypeFlags::PRIMITIVE | TypeFlags::NON_PRIMITIVE)
                    && !self.is_generic_string_like_type(primitive_type)
                    || includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT))
            {
                // We have an intersection T & P or P & T, where T is a type variable and P is a primitive type, the object type, or {}.
                let constraint = self.get_base_constraint_of_type(type_variable);
                // Check that T's constraint is similarly composed of primitive types, the object type, or {}.
                if constraint.is_some()
                    && self.every_type(constraint, &mut |c: &mut Checker, t: TypeId| {
                        c.is_primitive_or_object_or_empty_type(t)
                    })
                {
                    // If T's constraint is a subtype of P, simply return T. For example, given `T extends "a" | "b"`,
                    // the intersection `T & string` reduces to just T.
                    if self.is_type_strict_subtype_of(constraint, primitive_type) {
                        return type_variable;
                    }
                    if !(constraint.flags().intersects(TypeFlags::UNION)
                        && self.some_type(constraint, &mut |c: &mut Checker, n: TypeId| {
                            c.is_type_strict_subtype_of(n, primitive_type)
                        }))
                    {
                        // No constituent of T's constraint is a subtype of P. If P is also not a subtype of T's constraint,
                        // then the constraint and P are unrelated, and the intersection reduces to never. For example, given
                        // `T extends "a" | "b"`, the intersection `T & number` reduces to never.
                        if !self.is_type_strict_subtype_of(primitive_type, constraint) {
                            return self.never_type;
                        }
                    }
                    // Some constituent of T's constraint is a subtype of P, or P is a subtype of T's constraint. Thus,
                    // the intersection further constrains the type variable. For example, given `T extends string | number`,
                    // the intersection `T & "a"` is marked as a constrained type variable. Likewise, given `T extends "a" | 1`,
                    // the intersection `T & number` is marked as a constrained type variable.
                    object_flags = ObjectFlags::IS_CONSTRAINED_TYPE_VARIABLE;
                }
            }
        }
        let slot = Intersection(get_intersection_key(&type_set, flags, alias));
        let mut result = self.get(slot);
        if result.is_nil() {
            #[cfg(debug_assertions)]
            self.note_call(slot, Call::Intersection(types.to_vec(), flags, alias));
            // The flag is not in the key. It can come from a constraint that is
            // in work, a circle.
            let is_open = self.open_reads() != reads && self.has_read_unfinished();
            let frame = self.begin_fact(slot);
            if is_open && !type_set.iter().any(|&t| self.stands_for_unconstrained(t)) {
                self.never_final();
            }
            if includes.intersects(TypeFlags::UNION) {
                let reduced = self.intersect_unions_of_primitive_types(&mut type_set);
                let every_union_with_undefined =
                    type_set.iter().all(|&t| self.is_union_with_undefined(t));
                if reduced {
                    // When the intersection creates a reduced set (which might mean that *all* union types have
                    // disappeared), we restart the operation to get a new set of combined flags. Once we have
                    // reduced we'll never reduce again, so this occurs at most once.
                    result = self.get_intersection_type_ex(&type_set, flags, alias);
                } else if every_union_with_undefined {
                    let mut contained_undefined_type = self.undefined_type;
                    let mut some_contains_missing = false;
                    for &t in &type_set {
                        if self.contains_missing_type(t) {
                            some_contains_missing = true;
                            break;
                        }
                    }
                    if some_contains_missing {
                        contained_undefined_type = self.missing_type;
                    }
                    self.filter_types(&mut type_set, &mut |c: &mut Checker, t: TypeId| {
                        c.is_not_undefined_type(t)
                    });
                    let inner = self.get_intersection_type_ex(
                        &type_set,
                        flags,
                        TypeAliasId::NIL, /*alias*/
                    );
                    result = self.get_union_type_ex(
                        &[inner, contained_undefined_type],
                        UnionReduction::LITERAL,
                        alias,
                        TypeId::NIL, /*origin*/
                    );
                } else if type_set.iter().all(|&t| self.is_union_with_null(t)) {
                    self.filter_types(&mut type_set, &mut |c: &mut Checker, t: TypeId| {
                        c.is_not_null_type(t)
                    });
                    let inner = self.get_intersection_type_ex(
                        &type_set,
                        flags,
                        TypeAliasId::NIL, /*alias*/
                    );
                    let null_type = self.null_type;
                    result = self.get_union_type_ex(
                        &[inner, null_type],
                        UnionReduction::LITERAL,
                        alias,
                        TypeId::NIL, /*origin*/
                    );
                } else if type_set.len() >= 3 && types.len() > 2 {
                    // When we have three or more constituents, more than two inputs (to head off infinite reexpansion), some of which are unions, we employ a "divide and conquer" strategy
                    // where A & B & C & D is processed as (A & B) & (C & D). Since intersections of unions often produce far smaller
                    // unions of intersections than the full cartesian product (due to some intersections becoming `never`), this can
                    // dramatically reduce the overall work.
                    let middle = type_set.len() / 2;
                    let left = self.get_intersection_type_ex(
                        &type_set[..middle],
                        flags,
                        TypeAliasId::NIL, /*alias*/
                    );
                    let right = self.get_intersection_type_ex(
                        &type_set[middle..],
                        flags,
                        TypeAliasId::NIL, /*alias*/
                    );
                    result = self.get_intersection_type_ex(&[left, right], flags, alias);
                } else {
                    // We are attempting to construct a type of the form X & (A | B) & (C | D). Transform this into a type of
                    // the form X & A & C | X & A & D | X & B & C | X & B & D. If the estimated size of the resulting union type
                    // exceeds 100000 constituents, report an error.
                    if !self.check_cross_product_union(&type_set) {
                        self.end(frame);
                        return self.error_type;
                    }
                    let constituents = self.get_cross_product_intersections(&type_set, flags);
                    // We attach a denormalized origin type when at least one constituent of the cross-product union is an
                    // intersection (i.e. when the intersection didn't just reduce one or more unions to smaller unions) and
                    // the denormalized origin has fewer constituents than the union itself.
                    let mut origin = TypeId::NIL;
                    if constituents.iter().any(|&t| self.is_intersection_type(t))
                        && self.get_constituent_count_of_types(&constituents)
                            > self.get_constituent_count_of_types(&type_set)
                    {
                        origin = self.new_intersection_type(ObjectFlags::NONE, &type_set);
                    }
                    result = self.get_union_type_ex(
                        &constituents,
                        UnionReduction::LITERAL,
                        alias,
                        origin,
                    );
                }
            } else {
                let propagating = self.get_propagating_flags_of_types(
                    types,
                    TypeFlags::NULLABLE, /*excludeKinds*/
                );
                result = self.new_intersection_type(object_flags | propagating, &type_set);
                result.set_alias(alias);
            }
            result = self.finish(frame, slot, result);
        }
        result
    }

    // The disjoint-domain exit of get_intersection_type_ex: true when the `includes` of an
    // intersection make it empty (an object or non-primitive type with null or undefined under
    // strictNullChecks, or two disjoint domains). get_intersection_type_ex and the dead-row skip
    // of get_cross_product_intersections both use it, so they cannot drift apart.
    // Go: checker/checker.go:27060 getIntersectionTypeEx: the inline disjoint-domain test
    #[inline]
    fn includes_disjoint_domains(&self, includes: TypeFlags) -> bool {
        let dd = TypeFlags::DISJOINT_DOMAINS;
        self.strict_null_checks
            && includes.intersects(TypeFlags::NULLABLE)
            && includes.intersects(
                TypeFlags::OBJECT | TypeFlags::NON_PRIMITIVE | TypeFlags::INCLUDES_EMPTY_OBJECT,
            )
            || includes.intersects(TypeFlags::NON_PRIMITIVE)
                && includes.intersects(dd.without(TypeFlags::NON_PRIMITIVE))
            || includes.intersects(TypeFlags::STRING_LIKE)
                && includes.intersects(dd.without(TypeFlags::STRING_LIKE))
            || includes.intersects(TypeFlags::NUMBER_LIKE)
                && includes.intersects(dd.without(TypeFlags::NUMBER_LIKE))
            || includes.intersects(TypeFlags::BIG_INT_LIKE)
                && includes.intersects(dd.without(TypeFlags::BIG_INT_LIKE))
            || includes.intersects(TypeFlags::ES_SYMBOL_LIKE)
                && includes.intersects(dd.without(TypeFlags::ES_SYMBOL_LIKE))
            || includes.intersects(TypeFlags::VOID_LIKE)
                && includes.intersects(dd.without(TypeFlags::VOID_LIKE))
    }

    // Go: checker/checker.go:27229 isUnionWithUndefined
    pub fn is_union_with_undefined(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::UNION)
            && t.types()[0].flags().intersects(TypeFlags::UNDEFINED)
    }

    // Go: checker/checker.go:27233 isUnionWithNull
    pub fn is_union_with_null(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::UNION)
            && (t.types()[0].flags().intersects(TypeFlags::NULL)
                || t.types()[1].flags().intersects(TypeFlags::NULL))
    }

    // Go: checker/checker.go:27237 isIntersectionType
    pub fn is_intersection_type(&self, t: TypeId) -> bool {
        t.flags().intersects(TypeFlags::INTERSECTION)
    }

    // Go: checker/checker.go:27241 isPrimitiveUnion
    pub fn is_primitive_union(&self, t: TypeId) -> bool {
        t.object_flags().intersects(ObjectFlags::PRIMITIVE_UNION)
    }

    // Go: checker/checker.go:27245 isNotUndefinedType
    pub fn is_not_undefined_type(&self, t: TypeId) -> bool {
        !t.flags().intersects(TypeFlags::UNDEFINED)
    }

    // Go: checker/checker.go:27249 isNotNullType
    pub fn is_not_null_type(&self, t: TypeId) -> bool {
        !t.flags().intersects(TypeFlags::NULL)
    }

    // Add the given types to the given type set. Order is preserved, freshness is removed from literal
    // types, duplicates are removed, and nested types of the given kind are flattened into the set.
    // Go: checker/checker.go:27255 addTypesToIntersection
    /// PORT: a duplicate can only be in the first `others` types of the set.
    /// With `MAP`, `map` has the types of the set, as Go's
    /// `typeSet.valuesByKey`. A list that needs many comparisons makes it.
    // PERF: this test is made for a list, not for each type: that costs 2% in a
    // program with many small intersections.
    fn add_types_to_intersection<const MAP: bool>(
        &mut self,
        type_set: &mut TypeSet,
        map: &mut FxHashSet<TypeId>,
        mut includes: TypeFlags,
        types: &[TypeId],
        others: usize,
    ) -> TypeFlags {
        let len = type_set.len() + types.len();
        if !MAP && others.min(len) * types.len() > ORDERED_SET_MAP_THRESHOLD * len {
            let map = &mut type_set.iter().copied().collect();
            return self.add_types_to_intersection::<true>(type_set, map, includes, types, others);
        }
        for &t in types {
            let regular = self.get_regular_type_of_literal_type(t);
            includes =
                self.add_type_to_intersection::<MAP>(type_set, map, includes, regular, others);
        }
        includes
    }

    // Go: checker/checker.go:27262 addTypeToIntersection
    fn add_type_to_intersection<const MAP: bool>(
        &mut self,
        type_set: &mut TypeSet,
        map: &mut FxHashSet<TypeId>,
        mut includes: TypeFlags,
        mut t: TypeId,
        others: usize,
    ) -> TypeFlags {
        let flags = t.flags();
        if flags.intersects(TypeFlags::INTERSECTION) {
            // PERF: the types of an intersection are distinct. A union of
            // 3,000 functions makes 3,000 of them, each from the one before.
            let others = type_set.len();
            return self.add_types_to_intersection::<MAP>(
                type_set,
                map,
                includes,
                &t.types(),
                others,
            );
        }
        if self.is_empty_anonymous_object_type(t) {
            if !includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT) {
                includes |= TypeFlags::INCLUDES_EMPTY_OBJECT;
                // Go `typeSet.add(t)`: the checker's `orderedSet.add`
                // appends with no duplicate test. The flag test above keeps
                // a second empty object out.
                type_set.push(t);
                if MAP {
                    map.insert(t);
                }
            }
        } else {
            if flags.intersects(TypeFlags::ANY_OR_UNKNOWN) {
                if t == self.wildcard_type {
                    includes |= TypeFlags::INCLUDES_WILDCARD;
                }
                if self.is_error_type(t) {
                    includes |= TypeFlags::INCLUDES_ERROR;
                }
            } else if self.strict_null_checks || !flags.intersects(TypeFlags::NULLABLE) {
                if t == self.missing_type {
                    includes |= TypeFlags::INCLUDES_MISSING_TYPE;
                    t = self.undefined_type;
                }
                let is_new = if MAP {
                    map.insert(t)
                } else {
                    !type_set[..others.min(type_set.len())].contains(&t)
                };
                if is_new {
                    if t.flags().intersects(TypeFlags::UNIT) && includes.intersects(TypeFlags::UNIT)
                    {
                        // An enum member is a subtype of the plain literal with the same value.
                        if flags.intersects(TypeFlags::ENUM_LITERAL) {
                            let literal = self.get_matching_non_enum_literal(t);
                            if literal.is_some()
                                && let Some(i) = type_set.iter().position(|&u| u == literal)
                            {
                                type_set[i] = t;
                                if MAP {
                                    map.remove(&literal);
                                }
                                return includes | flags & TypeFlags::INCLUDES_MASK;
                            }
                        } else if flags.intersects(TypeFlags::STRING_OR_NUMBER_LITERAL)
                            && includes.intersects(TypeFlags::ENUM_LITERAL)
                            && (type_set.iter())
                                .any(|&existing| self.get_matching_non_enum_literal(existing) == t)
                        {
                            if MAP {
                                map.remove(&t);
                            }
                            return includes;
                        }
                        // We have seen two distinct unit types which means we should reduce to an
                        // empty intersection. Adding TypeFlags.NonPrimitive causes that to happen.
                        includes |= TypeFlags::NON_PRIMITIVE;
                    }
                    type_set.push(t);
                }
            }
            includes |= flags & TypeFlags::INCLUDES_MASK;
        }
        includes
    }

    // Go: checker/checker.go:27311 removeRedundantSupertypes
    // PORT: Go returns the filtered slice; Rust filters `types` in place.
    pub fn remove_redundant_supertypes(&mut self, types: &mut TypeSet, includes: TypeFlags) {
        let mut i = types.len();
        while i > 0 {
            i -= 1;
            let t = types[i];
            let tf = t.flags();
            let remove = tf.intersects(TypeFlags::STRING)
                && includes.intersects(
                    TypeFlags::STRING_LITERAL
                        | TypeFlags::TEMPLATE_LITERAL
                        | TypeFlags::STRING_MAPPING,
                )
                || tf.intersects(TypeFlags::NUMBER)
                    && includes.intersects(TypeFlags::NUMBER_LITERAL)
                || tf.intersects(TypeFlags::BIG_INT)
                    && includes.intersects(TypeFlags::BIG_INT_LITERAL)
                || tf.intersects(TypeFlags::ES_SYMBOL)
                    && includes.intersects(TypeFlags::UNIQUE_ES_SYMBOL)
                || tf.intersects(TypeFlags::VOID) && includes.intersects(TypeFlags::UNDEFINED)
                || self.is_empty_anonymous_object_type(t)
                    && includes.intersects(TypeFlags::DEFINITELY_NON_NULLABLE);
            if remove {
                types.remove(i);
            }
        }
    }

    /**
     * Returns true if the intersection of the template literals and string literals is the empty set,
     * for example `get${string}` & "setX", and should reduce to never.
     */
    // Go: checker/checker.go:27333 extractRedundantTemplateLiterals
    // PORT: Go returns the filtered slice and the flag; Rust filters `types`
    // in place and returns the flag.
    pub fn extract_redundant_template_literals(&mut self, types: &mut TypeSet) -> bool {
        let literals: Vec<TypeId> = types
            .iter()
            .copied()
            .filter(|&t| t.flags().intersects(TypeFlags::STRING_LITERAL))
            .collect();
        let mut i = types.len();
        while i > 0 {
            i -= 1;
            let t = types[i];
            if !t
                .flags()
                .intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
            {
                continue;
            }
            for &t2 in &literals {
                if self.is_type_subtype_of(t2, t) {
                    // For example, `get${T}` & "getX" is just "getX", and Lowercase<string> & "foo" is just "foo"
                    types.remove(i);
                    break;
                }
                if self.is_pattern_literal_type(t) {
                    return true;
                }
            }
        }
        false
    }

    // If the given list of types contains more than one union of primitive types, replace the
    // first with a union containing an intersection of those primitive types, then remove the
    // other unions and return true. Otherwise, do nothing and return false.
    // Go: checker/checker.go:27359 intersectUnionsOfPrimitiveTypes
    // PORT: Go returns the new slice and the flag; Rust changes `types` in
    // place and returns the flag.
    pub fn intersect_unions_of_primitive_types(&mut self, types: &mut TypeSet) -> bool {
        let index = match types.iter().position(|&t| self.is_primitive_union(t)) {
            Some(index) => index,
            None => return false,
        };
        // Remove all but the first union of primitive types and collect them in
        // the unionTypes array.
        let mut i = index + 1;
        let mut union_types: Vec<TypeId> = vec![types[index]];
        while i < types.len() {
            let t = types[i];
            if t.object_flags().intersects(ObjectFlags::PRIMITIVE_UNION) {
                union_types.push(t);
                types.remove(i);
            } else {
                i += 1;
            }
        }
        // Return false if there was only one union of primitive types
        if union_types.len() == 1 {
            return false;
        }
        // We have more than one union of primitive types, now intersect them. For each
        // type in each union we check if the type is matched in every union and if so
        // we include it in the result.
        let mut checked: Vec<TypeId> = Vec::new();
        let mut result: Vec<TypeId> = Vec::new();
        for &u in &union_types {
            for t in u.types() {
                if self.insert_type(&mut checked, t) {
                    if self.each_union_contains(&union_types, t) {
                        // undefinedType/missingType are always sorted first so we leverage that here
                        if t == self.undefined_type
                            && !result.is_empty()
                            && result[0] == self.missing_type
                        {
                            continue;
                        }
                        if t == self.missing_type
                            && !result.is_empty()
                            && result[0] == self.undefined_type
                        {
                            result[0] = self.missing_type;
                            continue;
                        }
                        self.insert_type(&mut result, t);
                    }
                }
            }
        }
        // Finally replace the first union with the result
        types[index] = self.get_union_type_from_sorted_list(
            &result,
            ObjectFlags::PRIMITIVE_UNION,
            TypeAliasId::NIL, /*alias*/
            TypeId::NIL,      /*origin*/
        );
        true
    }

    // Check that the given type has a match in every union. A given type is matched by
    // an identical type, a literal type by its corresponding primitive type, an enum member
    // by its plain literal, and missingType by undefinedType (and vice versa).
    // Go: checker/checker.go:27412 eachUnionContains
    pub fn each_union_contains(&self, union_types: &[TypeId], t: TypeId) -> bool {
        let literal = self.get_matching_non_enum_literal(t);
        for &u in union_types {
            if !self.union_contains_type(u, t, true /*matchSymbol*/)
                && (literal.is_nil() || !self.contains_type(&u.types(), literal))
            {
                return false;
            }
        }
        true
    }

    // Go: checker/checker.go:27422 unionContainsType
    pub fn union_contains_type(&self, union: TypeId, t: TypeId, match_symbol: bool) -> bool {
        let types = union.types();
        if self.contains_type(&types, t) {
            return true;
        }
        if t == self.missing_type {
            return self.contains_type(&types, self.undefined_type);
        }
        if t == self.undefined_type {
            return self.contains_type(&types, self.missing_type);
        }
        let mut primitive = TypeId::NIL;
        let tf = t.flags();
        if tf.intersects(TypeFlags::STRING_LITERAL) {
            primitive = self.string_type;
        } else if tf.intersects(TypeFlags::ENUM | TypeFlags::NUMBER_LITERAL) {
            primitive = self.number_type;
        } else if tf.intersects(TypeFlags::BIG_INT_LITERAL) {
            primitive = self.bigint_type;
        } else if tf.intersects(TypeFlags::UNIQUE_ES_SYMBOL) && match_symbol {
            primitive = self.es_symbol_type;
        }
        primitive.is_some() && self.contains_type(&types, primitive)
    }

    // Go: checker/checker.go:27447 getCrossProductIntersections
    // PORT: Go clones `types` for each row. Here one row buffer, a local of this call, holds
    // the row: each row writes every union column and the other columns keep `types[j]`, so
    // the buffer holds the same row as Go's clone. It must stay a local: a live row can enter
    // this function again (constraints, late-bound members, relations).
    // PORT: with strictNullChecks, a row that is_dead_cross_product_row accepts skips the
    // get_intersection_type_ex call. For such a row Go returns `neverType` at the disjoint-domain
    // exit before it makes a type, takes an id or fills a cache, and drops the row, so the
    // result and every effect are the same.
    pub fn get_cross_product_intersections(
        &mut self,
        types: &[TypeId],
        flags: IntersectionFlags,
    ) -> Vec<TypeId> {
        // Below the limit of `check_cross_product_union`.
        let count = self.get_cross_product_union_size(types) as i32;
        let mut intersections: Vec<TypeId> = Vec::new();
        let mut constituents = types.to_vec();
        for i in 0..count {
            let mut n = i;
            let mut j = types.len() as i32 - 1;
            while j >= 0 {
                let ju = j as usize;
                if types[ju].flags().intersects(TypeFlags::UNION) {
                    let source_types = types[ju].types();
                    let length = source_types.len() as i32;
                    constituents[ju] = source_types[(n % length) as usize];
                    n /= length;
                }
                j -= 1;
            }
            if self.strict_null_checks && self.is_dead_cross_product_row(&constituents) {
                continue;
            }
            if self.has_frames() && self.count_work(1) {
                break;
            }
            let t = self.get_intersection_type_ex(
                &constituents,
                flags,
                TypeAliasId::NIL, /*alias*/
            );
            if !t.flags().intersects(TypeFlags::NEVER) {
                intersections.push(t);
            }
        }
        intersections
    }

    // Whether get_intersection_type_ex(row) returns `never_type` at its disjoint-domain exit
    // (checker.go:26678) with no other effect. Call it only with strictNullChecks on. It
    // computes, from flags and identities only, the `includes` that add_types_to_intersection
    // would compute, and is false at the first member with an Object, Union, Intersection,
    // Any, Unknown or Never flag (those members take other branches of addTypeToIntersection,
    // and an object member can resolve late-bound members).
    // With strictNullChecks every other member goes into the type set, so Go adds NonPrimitive
    // ("two distinct unit types") exactly when the members with a Unit flag have 2 or more
    // identities, after regularization and with `missing_type` mapped to `undefined_type`.
    // But an enum member can be a subtype of a plain literal: then this is false too.
    // The inputs (TypeFlags of a type that is not a union, the regular type of a literal, the
    // intrinsic types and strictNullChecks) never change after creation, and nothing is kept
    // between rows or calls.
    fn is_dead_cross_product_row(&self, row: &[TypeId]) -> bool {
        let mut includes = TypeFlags::NONE;
        let mut unit = TypeId::NIL;
        for &m in row {
            let mut flags = m.flags();
            if flags.intersects(
                TypeFlags::OBJECT
                    | TypeFlags::UNION
                    | TypeFlags::INTERSECTION
                    | TypeFlags::ANY_OR_UNKNOWN
                    | TypeFlags::NEVER,
            ) {
                return false;
            }
            // Go `getRegularTypeOfLiteralType` (a row holds no union, so this is a field read).
            let mut t = m;
            if flags.intersects(TypeFlags::FRESHABLE) {
                t = m.regular_type();
                flags = t.flags();
            }
            if t == self.missing_type {
                t = self.undefined_type;
            }
            if flags.intersects(TypeFlags::UNIT) {
                if unit.is_nil() {
                    unit = t;
                } else if unit != t {
                    let is_enum = |t: TypeId| t.flags().intersects(TypeFlags::ENUM_LITERAL);
                    if is_enum(unit) != is_enum(t) {
                        return false;
                    }
                    includes |= TypeFlags::NON_PRIMITIVE;
                }
            }
            includes |= flags & TypeFlags::INCLUDES_MASK;
        }
        self.includes_disjoint_domains(includes)
    }

    // Go: checker/checker.go:27469 getConstituentCount
    pub fn get_constituent_count(&self, t: TypeId) -> i32 {
        if !t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) || t.alias().is_some() {
            return 1;
        }
        if t.flags().intersects(TypeFlags::UNION) && t.as_union_type().origin().is_some() {
            return self.get_constituent_count(t.as_union_type().origin());
        }
        self.get_constituent_count_of_types(&t.types())
    }

    // Go: checker/checker.go:27479 getConstituentCountOfTypes
    pub fn get_constituent_count_of_types(&self, types: &[TypeId]) -> i32 {
        let mut n = 0;
        for &t in types {
            n += self.get_constituent_count(t);
        }
        n
    }

    // Go: checker/checker.go:27487 filterTypes
    // PORT: Go writes into the caller's slice, so the parameter is `&mut [TypeId]`.
    pub fn filter_types(
        &mut self,
        types: &mut [TypeId],
        predicate: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) {
        for i in 0..types.len() {
            types[i] = self.filter_type(types[i], &mut *predicate);
        }
    }

    // Go: checker/checker.go:27493 IsEmptyAnonymousObjectType
    pub fn is_empty_anonymous_object_type(&mut self, t: TypeId) -> bool {
        let object_flags = t.object_flags();
        let symbol = t.symbol();
        if !object_flags.intersects(ObjectFlags::ANONYMOUS) {
            return false;
        }
        if self.has_frames() && self.is_empty_so_far(t) {
            return true;
        }
        let resolved = self.get(Members(t));
        let is_empty_literal = |c: &mut Checker| {
            symbol.is_some()
                && symbol.flags().intersects(SymbolFlags::TYPE_LITERAL)
                && c.get_members_of_symbol(symbol).is_empty()
        };
        if resolved.is_some() && self.is_empty_resolved_type(t, resolved) {
            // Rule `known`: Go calls a module or a reverse mapped type with no
            // members empty only after somebody resolved it. An object literal
            // has its members from the start.
            if self.shared_rules.known && !t.has_given_members() && !is_empty_literal(self) {
                self.first_decides();
            }
            return true;
        }
        let empty = is_empty_literal(self);
        if resolved.is_nil() && !empty {
            // The answer can be another one after the members are resolved.
            lazy::touch();
            self.managed_memo.note_other();
            if self.shared_rules.known && self.can_be_empty(t) {
                // Only an error makes a type literal with members empty. The
                // check of its file resolves it, so an import comes first.
                let is_literal =
                    symbol.is_some() && symbol.flags().intersects(SymbolFlags::TYPE_LITERAL);
                if is_literal && self.import_with(t).is_some() {
                    self.first_decides();
                } else {
                    self.never_final();
                }
            }
        }
        empty
    }

    /// In a store: are the members of `t` in work, and has it none so far? Go
    /// calls such a type empty, but who asks after the end gets its members.
    fn is_empty_so_far(&self, t: TypeId) -> bool {
        let Some((so_far, time)) = self.members_so_far(t) else {
            return false;
        };
        let is_empty = self.is_empty_resolved_type(t, so_far);
        if is_empty {
            self.close_cycle(time);
        }
        is_empty
    }

    /// In a store: `t` has these index signatures. When the type of one of them
    /// has an intersection with `t`, somebody asked for it before the members
    /// of `t`. Go leaves `t` out for who asks for the members first
    /// (`is_empty_so_far`), and then all others get that type.
    pub(crate) fn check_index_infos(&mut self, t: TypeId, index_infos: &[IndexInfoId]) {
        if self.has_frames()
            && (index_infos.iter()).any(|info| has_intersection_with(info.value_type(), t, 4))
        {
            self.first_decides();
        }
    }

    /// False when the anonymous type `t`, of which the members are not known,
    /// has a member for sure.
    fn can_be_empty(&mut self, t: TypeId) -> bool {
        let symbol = t.symbol();
        if symbol.is_nil() {
            return true;
        }
        // A function has a signature, a class and an enum have properties.
        let flags = symbol.flags();
        if flags.intersects(
            SymbolFlags::FUNCTION | SymbolFlags::METHOD | SymbolFlags::CLASS | SymbolFlags::ENUM,
        ) {
            return false;
        }
        // An instantiation has the members of its target. An object literal has
        // them from the start.
        if t.kind() == TypeKind::Object && t.target().is_some() && t.target().has_given_members() {
            let members = t.target().known_members();
            return members.is_nil() || self.is_empty_resolved_type(t.target(), members);
        }
        // An index signature with a bad key type and a computed name that is no
        // literal are errors and give none.
        !flags.intersects(SymbolFlags::TYPE_LITERAL)
            || !(self.get_members_of_symbol(symbol).iter()).any(|(name, member)| {
                if name == INTERNAL_SYMBOL_NAME_INDEX {
                    return member.declarations().iter().any(|&it| has_keyword_key(it));
                }
                name == INTERNAL_SYMBOL_NAME_CALL
                    || name == INTERNAL_SYMBOL_NAME_NEW
                    || self.is_named_member(member, &name)
            })
    }

    // Go: checker/checker.go:27498 isEmptyResolvedType
    // PORT: Go takes the `*StructuredType` of a type and compares it with
    // `anyFunctionType.AsStructuredType()`. Here `resolved` are the members of
    // `t`.
    pub fn is_empty_resolved_type(&self, t: TypeId, resolved: ResolvedMembers) -> bool {
        t != self.any_function_type
            && resolved.properties().is_empty()
            && resolved.signatures().is_empty()
            && resolved.index_infos().is_empty()
    }

    // Go: checker/checker.go:27502 isEmptyObjectType
    pub fn is_empty_object_type(&mut self, t: TypeId) -> bool {
        let flags = t.flags();
        if flags.intersects(TypeFlags::OBJECT) {
            if self.is_generic_mapped_type(t) {
                return false;
            }
            let resolved = self.resolve_structured_type_members(t);
            return self.is_empty_resolved_type(t, resolved);
        }
        if flags.intersects(TypeFlags::NON_PRIMITIVE) {
            return true;
        }
        if flags.intersects(TypeFlags::UNION) {
            for u in t.types() {
                if self.is_empty_object_type(u) {
                    return true;
                }
            }
            return false;
        }
        if flags.intersects(TypeFlags::INTERSECTION) {
            for u in t.types() {
                if !self.is_empty_object_type(u) {
                    return false;
                }
            }
            return true;
        }
        false
    }

    // Go: checker/checker.go:27516 isPatternLiteralPlaceholderType
    pub fn is_pattern_literal_placeholder_type(&self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            // Return true if the intersection consists of one or more placeholders and zero or
            // more object type tags.
            let mut seen_placeholder = false;
            for s in t.types() {
                if s.flags()
                    .intersects(TypeFlags::LITERAL | TypeFlags::NULLABLE)
                    || self.is_pattern_literal_placeholder_type(s)
                {
                    seen_placeholder = true;
                } else if !s.flags().intersects(TypeFlags::OBJECT) {
                    return false;
                }
            }
            return seen_placeholder;
        }
        t.flags()
            .intersects(TypeFlags::ANY | TypeFlags::STRING | TypeFlags::NUMBER | TypeFlags::BIG_INT)
            || self.is_pattern_literal_type(t)
    }

    // Go: checker/checker.go:27533 isPatternLiteralType
    pub fn is_pattern_literal_type(&self, t: TypeId) -> bool {
        // A pattern literal type is a template literal or a string mapping type that contains only
        // non-generic pattern literal placeholders.
        let flags = t.flags();
        flags.intersects(TypeFlags::TEMPLATE_LITERAL)
            && t.as_template_literal_type()
                .types()
                .iter()
                .all(|&u| self.is_pattern_literal_placeholder_type(u))
            || flags.intersects(TypeFlags::STRING_MAPPING)
                && self.is_pattern_literal_placeholder_type(t.target())
    }

    // Go: checker/checker.go:27540 isGenericStringLikeType
    pub fn is_generic_string_like_type(&self, t: TypeId) -> bool {
        t.flags()
            .intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
            && !self.is_pattern_literal_type(t)
    }

    // Go: checker/checker.go:27544 forEachType
    pub fn for_each_type(&mut self, t: TypeId, f: &mut dyn FnMut(&mut Checker, TypeId)) {
        if t.flags().intersects(TypeFlags::UNION) {
            for u in t.types() {
                f(self, u);
            }
        } else {
            f(self, t);
        }
    }

    // Go: checker/checker.go:27554 someType
    pub fn some_type(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) -> bool {
        if t.flags().intersects(TypeFlags::UNION) {
            for u in t.types() {
                if f(self, u) {
                    return true;
                }
            }
            return false;
        }
        f(self, t)
    }

    // Go: checker/checker.go:27561 everyType
    pub fn every_type(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) -> bool {
        if t.flags().intersects(TypeFlags::UNION) {
            for u in t.types() {
                if !f(self, u) {
                    return false;
                }
            }
            return true;
        }
        f(self, t)
    }

    // Go: checker/checker.go:27568 someContainedType
    pub fn some_contained_type(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) -> bool {
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return t.types().into_iter().any(|u| f(self, u));
        }
        f(self, t)
    }

    // Go: checker/checker.go:27575 everyContainedType
    pub fn every_contained_type(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) -> bool {
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            for u in t.types() {
                if !f(self, u) {
                    return false;
                }
            }
            return true;
        }
        f(self, t)
    }

    // Go: checker/checker.go:27582 filterType
    pub fn filter_type(
        &mut self,
        t: TypeId,
        f: &mut dyn FnMut(&mut Checker, TypeId) -> bool,
    ) -> TypeId {
        if t.flags().intersects(TypeFlags::UNION) {
            // PORT: Go `core.Same(types, core.Filter(types, f))` is true exactly
            // when nothing was filtered out. The filtered list is built only
            // once the first type is dropped, so a type that keeps every
            // constituent costs no copy.
            let types = t.types();
            let mut filtered: Option<Vec<TypeId>> = None;
            for (i, u) in types.into_iter().enumerate() {
                let keep = f(self, u);
                if let Some(list) = &mut filtered {
                    if keep {
                        list.push(u);
                    }
                } else if !keep {
                    let mut list = Vec::with_capacity(types.len() - 1);
                    list.extend_from_slice(&types[..i]);
                    filtered = Some(list);
                }
            }
            let Some(filtered) = filtered else {
                return t;
            };
            let origin = t.origin();
            let mut new_origin = TypeId::NIL;
            if origin.is_some() && origin.flags().intersects(TypeFlags::UNION) {
                // If the origin type is a (denormalized) union type, filter its non-union constituents. If that ends
                // up removing a smaller number of types than in the normalized constituent set (meaning some of the
                // filtered types are within nested unions in the origin), then we can't construct a new origin type.
                // Otherwise, if we have exactly one type left in the origin set, return that as the filtered type.
                // Otherwise, construct a new filtered origin type.
                let origin_types = origin.types();
                let mut origin_filtered: Vec<TypeId> = Vec::with_capacity(origin_types.len());
                for u in origin_types {
                    if u.flags().intersects(TypeFlags::UNION) || f(self, u) {
                        origin_filtered.push(u);
                    }
                }
                if origin_types.len() - origin_filtered.len() == types.len() - filtered.len() {
                    if origin_filtered.len() == 1 {
                        return origin_filtered[0];
                    }
                    new_origin = self.new_union_type(ObjectFlags::NONE, &origin_filtered);
                }
            }
            // filtering could remove intersections so `ContainsIntersections` might be forwarded "incorrectly"
            // it is purely an optimization hint so there is no harm in accidentally forwarding it
            let object_flags = t.object_flags()
                & (ObjectFlags::PRIMITIVE_UNION | ObjectFlags::CONTAINS_INTERSECTIONS);
            return self.get_union_type_from_sorted_list(
                &filtered,
                object_flags,
                TypeAliasId::NIL, /*alias*/
                new_origin,
            );
        }
        if t.flags().intersects(TypeFlags::NEVER) || f(self, t) {
            return t;
        }
        self.never_type
    }

    // Go: checker/checker.go:27635 removeType
    pub fn remove_type(&mut self, t: TypeId, target_type: TypeId) -> TypeId {
        if !t.flags().intersects(TypeFlags::UNION) {
            if t == target_type {
                return self.never_type;
            }
            return t;
        }
        let origin = t.origin();
        if origin.is_some()
            && origin.flags().intersects(TypeFlags::UNION)
            && self.contains_type(&origin.types(), target_type)
        {
            return self.filter_type(t, &mut |_c: &mut Checker, t: TypeId| t != target_type);
        }
        let types = t.types();
        if types.len() == 2 {
            // Two pointer comparisons decide a 2-member union.
            return match target_type {
                _ if target_type == types[0] => types[1],
                _ if target_type == types[1] => types[0],
                _ => t,
            };
        }
        if let Some(i) = self.find_type(&types, target_type) {
            // Remove the target type from the slice.
            // PORT: Go borrows a temporary type set here. A stack `TypeSet`
            // measured slower than this `Vec` on most perf cells.
            let mut filtered = Vec::with_capacity(types.len() - 1);
            filtered.extend_from_slice(&types[..i]);
            filtered.extend_from_slice(&types[i + 1..]);
            let object_flags = t.object_flags()
                & (ObjectFlags::PRIMITIVE_UNION | ObjectFlags::CONTAINS_INTERSECTIONS);
            return self.get_union_type_from_sorted_list(
                &filtered,
                object_flags,
                TypeAliasId::NIL, /*alias*/
                TypeId::NIL,      /*origin*/
            );
        }
        t
    }

    // Go: checker/checker.go:27667 containsType
    pub fn contains_type(&self, types: &[TypeId], t: TypeId) -> bool {
        self.find_type(types, t).is_some()
    }

    /// The place of `t` in the member list of a union: Go's binary search
    /// with `CompareTypes`.
    // PERF: a type that is in the list is found by its handle. Go's search
    // has no effect then: when the list was sorted, `compareSymbolsWorker`
    // gave ids to all symbols that the search can meet (see `union_runs`).
    // For a type that is not in the list, Go's search can give a symbol an
    // id, so it runs. A literal or intrinsic type has no symbol to compare.
    // In a long list the search is the faster way.
    pub(crate) fn find_type(&self, types: &[TypeId], t: TypeId) -> Option<usize> {
        if types.len() <= 1024 && !self.type_order.not_transitive.get() {
            let place = place_of_type(types, t);
            if place.is_some()
                || t.flags()
                    .intersects(TypeFlags::INTRINSIC | TypeFlags::LITERAL)
                    && !t.flags().intersects(TypeFlags::ENUM_LITERAL)
                    && t.alias().is_nil()
            {
                return place;
            }
        }
        let (i, found) = self.search_union_types(types, t);
        found.then_some(i)
    }

    /// The loops of `isTypeSubsetOfUnion` (relater.go:2947): `targets` has all
    /// of `sources`. Both are member lists of unions.
    pub(crate) fn contains_types(&self, targets: &[TypeId], sources: &[TypeId]) -> bool {
        if sources.len() > targets.len() {
            return false;
        }
        // Scan by identity unless a few source types are looked for in a large target.
        // Union types are sorted by CompareTypes, so the next source type can only appear after this one.
        let steps = (usize::BITS - targets.len().leading_zeros()) as usize;
        if sources.len() * steps * 8 >= targets.len() {
            let mut rest = targets.iter();
            return sources.iter().all(|&t| rest.any(|&x| x == t));
        }
        let mut rest = targets;
        sources.iter().all(|&t| {
            let (i, found) = self.search_union_types(rest, t);
            rest = rest.get(i + 1..).unwrap_or_default();
            found
        })
    }

    // Go: checker/checker.go:27672 insertType
    // PORT: Go returns the (possibly grown) slice.
    pub fn insert_type(&self, types: &mut Vec<TypeId>, t: TypeId) -> bool {
        let (i, found) = self.search_union_types(types, t);
        if !found {
            types.insert(i, t);
        }
        !found
    }

    // Go: checker/checker.go:27679 countTypes
    pub fn count_types(&self, t: TypeId) -> i32 {
        if t.flags().intersects(TypeFlags::UNION) {
            return t.types().len() as i32;
        }
        if t.flags().intersects(TypeFlags::NEVER) {
            return 0;
        }
        1
    }

    // Go: checker/checker.go:27689 isErrorType
    pub fn is_error_type(&self, t: TypeId) -> bool {
        // The only 'any' types that have alias symbols are those manufactured by getTypeFromTypeAliasReference for
        // a reference to an unresolved symbol. We want those to behave like the errorType.
        t == self.error_type || t.flags().intersects(TypeFlags::ANY) && t.alias().is_some()
    }
}

/// `types.iter().position(|&x| x == t)`.
// PERF: blocks without a branch inside, which the compiler makes SIMD code of.
fn place_of_type(types: &[TypeId], t: TypeId) -> Option<usize> {
    let has = |block: &[TypeId; 16]| block.iter().fold(false, |has, &x| has | (x == t));
    let blocks = types.as_chunks().0;
    let start = 16 * blocks.iter().position(has).unwrap_or(blocks.len());
    let place = types[start..].iter().position(|&x| x == t)?;
    Some(start + place)
}

impl Checker {
    // Go: checker/checker.go:27699 checkCrossProductUnion
    pub fn check_cross_product_union(&mut self, types: &[TypeId]) -> bool {
        let size = self.get_cross_product_union_size(types);
        if size >= 100_000 {
            if let Some(tr) = self.tracer {
                tr.instant(
                    crate::tracing::Phase::CheckTypes,
                    "checkCrossProductUnion_DepthLimit",
                    vec![("size", size.into())],
                );
            }
            self.error_at_current_node(
                diag::Expression_produces_a_union_type_that_is_too_complex_to_represent,
                args![],
            );
            return false;
        }
        true
    }

    // Go: checker/checker.go:27711 getCrossProductUnionSize
    // PORT: Go `int` is `i64` here, as a trace shows the size.
    pub fn get_cross_product_union_size(&self, types: &[TypeId]) -> i64 {
        let mut size: i64 = 1;
        for &t in types {
            if t.flags().intersects(TypeFlags::UNION) {
                let n = t.types().len() as i64;
                // Cap the result to avoid integer overflow when computing the cross product of many large unions.
                // In TypeScript, number overflow produces Infinity which naturally exceeds the limit check;
                // in Go, we must guard against int wrapping to zero or negative.
                if n > 0 && size > i64::MAX / n {
                    return i64::MAX;
                }
                size *= n;
            } else if t.flags().intersects(TypeFlags::NEVER) {
                return 0;
            }
        }
        size
    }

    // Go: checker/checker.go:27731 getIndexType
    pub fn get_index_type(&mut self, t: TypeId) -> TypeId {
        self.get_index_type_ex(t, IndexFlags::NONE)
    }

    // Go: checker/checker.go:27735 getIndexTypeEx
    pub fn get_index_type_ex(&mut self, t: TypeId, index_flags: IndexFlags) -> TypeId {
        let t = self.get_reduced_type(t);
        if self.is_no_infer_type(t) {
            let base_type = t.as_substitution_type().base_type();
            let index_type = self.get_index_type_ex(base_type, index_flags);
            return self.get_no_infer_type(index_type);
        }
        if self.should_defer_index_type(t, index_flags) {
            return self.get_index_type_for_generic_type(t, index_flags);
        }
        if t.flags().intersects(TypeFlags::UNION) {
            let mapped: Vec<TypeId> = t
                .types()
                .into_iter()
                .map(|u| self.get_index_type_ex(u, index_flags))
                .collect();
            return self.get_intersection_type(&mapped);
        }
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            let mapped: Vec<TypeId> = t
                .types()
                .into_iter()
                .map(|u| self.get_index_type_ex(u, index_flags))
                .collect();
            return self.get_union_type(&mapped);
        }
        if t.object_flags().intersects(ObjectFlags::MAPPED) {
            return self.get_index_type_for_mapped_type(t, index_flags);
        }
        if t == self.wildcard_type {
            return self.wildcard_type;
        }
        if t.flags().intersects(TypeFlags::UNKNOWN) {
            return self.never_type;
        }
        if t.flags().intersects(TypeFlags::ANY | TypeFlags::NEVER) {
            return self.string_number_symbol_type;
        }
        let include = (if index_flags.intersects(IndexFlags::NO_INDEX_SIGNATURES) {
            TypeFlags::STRING_LITERAL
        } else {
            TypeFlags::STRING_LIKE
        }) | (if index_flags.intersects(IndexFlags::STRINGS_ONLY) {
            TypeFlags::NONE
        } else {
            TypeFlags::NUMBER_LIKE | TypeFlags::ES_SYMBOL_LIKE
        });
        self.get_literal_type_from_properties(t, include, index_flags == IndexFlags::NONE)
    }

    // Go: checker/checker.go:27760 getExtractStringType
    pub fn get_extract_string_type(&mut self, t: TypeId) -> TypeId {
        let extract_type_alias = self.get_global_extract_symbol();
        if extract_type_alias.is_some() {
            let string_type = self.string_type;
            return self.get_type_alias_instantiation(
                extract_type_alias,
                &[t, string_type],
                TypeAliasId::NIL,
            );
        }
        self.string_type
    }

    // Go: checker/checker.go:27768 getLiteralTypeFromProperties
    pub fn get_literal_type_from_properties(
        &mut self,
        t: TypeId,
        include: TypeFlags,
        include_origin: bool,
    ) -> TypeId {
        let key = PropertiesTypesKey {
            type_id: t,
            include,
            include_origin,
        };
        let cached = self.get(PropertiesType(key));
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(PropertiesType(key));
        let mut origin = TypeId::NIL;
        if include_origin
            && t.object_flags()
                .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE)
            || t.alias().is_some()
        {
            origin = self.new_index_type(t, IndexFlags::NONE);
        }
        let props = self.lazy_properties_of_type(t);
        let index_infos = self.get_index_infos_of_type(t);
        let mut types: Vec<TypeId> = Vec::with_capacity(props.len() + index_infos.len());
        for prop in props.declared() {
            let prop_type = self.get_literal_type_from_property(prop, include, false);
            types.push(prop_type);
        }
        for info in index_infos {
            let key_type = info.key_type();
            if info != self.enum_number_index_info && self.is_key_type_included(key_type, include) {
                if key_type == self.string_type && include.intersects(TypeFlags::NUMBER) {
                    types.push(self.string_or_number_type);
                } else {
                    types.push(key_type);
                }
            }
        }
        let result =
            self.get_union_type_ex(&types, UnionReduction::LITERAL, TypeAliasId::NIL, origin);
        self.finish(frame, PropertiesType(key), result)
    }

    // Go: checker/checker.go:27797 getLiteralTypeFromProperty
    pub fn get_literal_type_from_property(
        &mut self,
        prop: SymbolId,
        include: TypeFlags,
        include_non_public: bool,
    ) -> TypeId {
        if include_non_public
            || !self
                .get_accessibility_from_symbol(prop)
                .intersects(ModifierFlags::NON_PUBLIC_ACCESSIBILITY_MODIFIER)
        {
            let late_bound = self.get_late_bound_symbol(prop);
            let mut t = self.value_symbol_links(late_bound).name_type();
            if t.is_nil() {
                // PERF: An id compare, with no text read.
                if prop.name().is_default_symbol_name() {
                    t = self.get_string_literal_type("default");
                } else {
                    let name = get_name_of_declaration(prop.value_declaration());
                    if name.is_some() {
                        t = self.get_literal_type_from_property_name(name);
                    }
                    if t.is_nil() && !self.is_known_symbol(prop) {
                        t = self.get_literal_type_of_name(symbol_text_name(prop).into());
                    }
                }
            }
            if t.is_some() && t.flags().intersects(include) {
                return t;
            }
        }
        self.never_type
    }

    /// `get_string_literal_type` for the name of a member.
    // PORT: the name of a private member holds the key of its class, and Go's holds the id of the class symbol. A
    // literal type has the text of Go, which a message can print and a template can split. `property_name_of_text`
    // finds the member again.
    #[inline]
    pub fn get_literal_type_of_name(&mut self, name: TableKey<'_>) -> TypeId {
        if is_internal_name(name.text()) {
            return self.get_literal_type_of_internal_name(name);
        }
        self.get_string_literal_type(name)
    }

    /// The key of the index info for a name with the internal prefix (`get_applicable_index_info_for_name`).
    #[inline(never)]
    pub fn get_key_type_of_internal_name(&mut self, name: TableKey<'_>) -> TypeId {
        if is_late_bound_name(name.text()) {
            return self.es_symbol_type;
        }
        self.get_literal_type_of_internal_name(name)
    }

    #[inline(never)]
    fn get_literal_type_of_internal_name(&mut self, name: TableKey<'_>) -> TypeId {
        match self.go_private_name_text(name.text()) {
            Some(text) => self.get_string_literal_type(text.as_str()),
            None => self.get_string_literal_type(name),
        }
    }

    /// The text of Go for the name of a private member, else None. A property
    /// that is made from a literal type has such a name and no declaration.
    pub fn go_private_name_text(&self, name: &str) -> Option<String> {
        with_number(name, &|key| {
            self.private_numbers().id_of_key.get(key).copied()
        })
    }

    /// The text of Go `symbol.Name` for a name in our symbol tables. Each name
    /// that somebody can see needs it, and each order of names.
    pub fn go_name(&self, name: Name) -> Cow<'static, str> {
        let text = self.go_private_name_text(name.as_str());
        text.map_or(Cow::Borrowed(name.as_str()), Cow::Owned)
    }

    /// The name in our symbol tables for the text of a literal type.
    // PORT: the text alone decides. "Has somebody asked for the literal type of
    // this name?" depends on the order of the files.
    #[inline]
    pub fn property_name_of_text(&self, text: Name) -> Name {
        if is_internal_name(&text) {
            return self.property_name_of_internal_text(text);
        }
        text
    }

    #[inline(never)]
    fn property_name_of_internal_text(&self, text: Name) -> Name {
        let name = with_number(&text, &|id| {
            self.private_numbers().key_of_id.get(id).copied()
        });
        name.map_or(text, Name::from)
    }

    fn private_numbers(&self) -> &PrivateNumbers {
        let files = self.program.source_files().map(|file| file.root);
        self.private_numbers
            .get_or_init(|| PrivateNumbers::new(files, self.program.shares_files))
    }

    // Go: checker/checker.go:27820 getLiteralTypeFromPropertyName
    pub fn get_literal_type_from_property_name(&mut self, name: Node) -> TypeId {
        if is_private_identifier(name) {
            return self.never_type;
        }
        if is_numeric_literal(name) {
            let t = self.check_expression(name);
            return self.get_regular_type_of_literal_type(t);
        }
        if is_computed_property_name(name) {
            let t = self.check_computed_property_name(name);
            return self.get_regular_type_of_literal_type(t);
        }
        if is_identifier(name) {
            // PERF: an identifier has its name, so this hashes no text. It is
            // never `INTERNAL_SYMBOL_NAME_MISSING`.
            return self.get_string_literal_type(name.text_name());
        }
        let property_name = get_property_name_for_property_name_node(name);
        if property_name != INTERNAL_SYMBOL_NAME_MISSING.as_str() {
            return self.get_string_literal_type(property_name);
        }
        if is_expression(name) {
            let t = self.check_expression(name);
            return self.get_regular_type_of_literal_type(t);
        }
        self.never_type
    }

    // Go: checker/checker.go:27840 isKeyTypeIncluded
    pub fn is_key_type_included(&self, key_type: TypeId, include: TypeFlags) -> bool {
        key_type.flags().intersects(include)
            || key_type.flags().intersects(TypeFlags::INTERSECTION)
                && key_type
                    .types()
                    .iter()
                    .any(|&t| self.is_key_type_included(t, include))
    }
}

/// Is `part` a member of an intersection that `t` is made of?
fn has_intersection_with(t: TypeId, part: TypeId, depth: u32) -> bool {
    let flags = t.flags();
    if flags.intersects(TypeFlags::INDEX | TypeFlags::STRING_MAPPING) {
        return depth != 0 && has_intersection_with(t.target(), part, depth - 1);
    }
    if !flags.intersects(TypeFlags::UNION_OR_INTERSECTION | TypeFlags::TEMPLATE_LITERAL) {
        return false;
    }
    let types = t.types();
    flags.intersects(TypeFlags::INTERSECTION) && types.contains(&part)
        || depth != 0 && (types.iter()).any(|&u| has_intersection_with(u, part, depth - 1))
}

// Go: checker/checker.go:27847 isInvalidComputedPropertyName
pub fn is_invalid_computed_property_name(node: Node) -> bool {
    if node.parent().is_nil() {
        // Go stops: the copy of a name has no parent.
        crate::core::go_nil_dereference_at(0x18);
    }
    let grandparent = node.parent().parent();
    (is_type_literal_node(grandparent)
        || is_class_like(grandparent)
        || is_interface_declaration(grandparent))
        && is_binary_expression(node.expression())
        && node.expression().operator_token().kind() == SyntaxKind::InKeyword
        && !is_accessor(node.parent())
}

impl Checker {
    // Go: checker/checker.go:27853 checkComputedPropertyName
    pub fn check_computed_property_name(&mut self, node: Node) -> TypeId {
        let mut resolved_type = self.linked_type(node);
        if resolved_type.is_nil() {
            let frame = self.begin_fact(NodeType(node));
            self.show_cycle(NodeType(node), self.circular_constraint_type);
            if is_invalid_computed_property_name(node) {
                return self.settle_part(frame, NodeType(node), self.error_type);
            }
            let t = self.check_expression(node.expression());
            resolved_type = self.get_regular_type_of_literal_type(t);
            self.close_part();
            // The tests below can ask for it again.
            lazy::settle(|| self.set_unfinished(NodeType(node), resolved_type));
            // This will allow types number, string, symbol or any. It will also allow enums, the unknown
            // type, and any union of these types (like string | number).
            if resolved_type.flags().intersects(TypeFlags::NULLABLE)
                || !self.is_type_assignable_to_kind(
                    resolved_type,
                    TypeFlags::STRING_LIKE | TypeFlags::NUMBER_LIKE | TypeFlags::ES_SYMBOL_LIKE,
                ) && {
                    let string_number_symbol_type = self.string_number_symbol_type;
                    !self.is_type_assignable_to(resolved_type, string_number_symbol_type)
                }
            {
                self.error(
                    node,
                    diag::A_computed_property_name_must_be_of_type_string_number_symbol_or_any,
                    args![],
                );
            }
            resolved_type = self.settle(frame, NodeType(node), resolved_type);
        } else if resolved_type == self.circular_constraint_type {
            self.cycle_decides();
        }
        resolved_type
    }

    // Go: checker/checker.go:27873 isNoInferType
    pub fn is_no_infer_type(&self, t: TypeId) -> bool {
        // A NoInfer<T> type is represented as a substitution type with a TypeFlags.Unknown constraint.
        t.flags().intersects(TypeFlags::SUBSTITUTION)
            && t.as_substitution_type()
                .constraint()
                .flags()
                .intersects(TypeFlags::UNKNOWN)
    }

    // Go: checker/checker.go:27878 getSubstitutionIntersection
    pub fn get_substitution_intersection(&mut self, t: TypeId) -> TypeId {
        if self.is_no_infer_type(t) {
            return t.as_substitution_type().base_type();
        }
        let constraint = t.as_substitution_type().constraint();
        let base_type = t.as_substitution_type().base_type();
        self.get_intersection_type(&[constraint, base_type])
    }

    // Go: checker/checker.go:27885 shouldDeferIndexType
    pub fn should_defer_index_type(&mut self, t: TypeId, index_flags: IndexFlags) -> bool {
        let flags = t.flags();
        flags.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE)
            || self.is_generic_tuple_type(t)
            || self.is_generic_mapped_type(t) && self.get_name_type_from_mapped_type(t).is_some()
            || flags.intersects(TypeFlags::UNION)
                && !index_flags.intersects(IndexFlags::NO_REDUCIBLE_CHECK)
                && self.is_generic_reducible_type(t)
            || flags.intersects(TypeFlags::INTERSECTION)
                && self.maybe_type_of_kind(t, TypeFlags::INSTANTIABLE)
                && t.types()
                    .into_iter()
                    .any(|u| self.is_empty_anonymous_object_type(u))
    }

    // Go: checker/checker.go:27893 getMappedTypeNameTypeKind
    pub fn get_mapped_type_name_type_kind(&mut self, t: TypeId) -> MappedTypeNameTypeKind {
        let name_type = self.get_name_type_from_mapped_type(t);
        if name_type.is_nil() {
            return MappedTypeNameTypeKind::NONE;
        }
        let type_parameter = self.get_type_parameter_from_mapped_type(t);
        if self.is_type_assignable_to(name_type, type_parameter) {
            return MappedTypeNameTypeKind::FILTERING;
        }
        MappedTypeNameTypeKind::REMAPPING
    }

    // Go: checker/checker.go:27904 getIndexTypeForGenericType
    pub fn get_index_type_for_generic_type(
        &mut self,
        t: TypeId,
        index_flags: IndexFlags,
    ) -> TypeId {
        let slot = CachedType(CachedTypeKey {
            kind: if index_flags.intersects(IndexFlags::STRINGS_ONLY) {
                CachedTypeKind::STRING_INDEX_TYPE
            } else {
                CachedTypeKind::INDEX_TYPE
            },
            type_id: t,
        });
        let index_type = self.get(slot);
        if index_type.is_some() {
            return index_type;
        }
        let index_type = self.new_index_type(t, index_flags & IndexFlags::STRINGS_ONLY);
        self.set_final(slot, index_type)
    }

    // This roughly mirrors `resolveMappedTypeMembers` in the nongeneric case, except only reports a union of the keys calculated,
    // rather than manufacturing the properties. We can't just fetch the `constraintType` since that would ignore mappings
    // and mapping the `constraintType` directly ignores how mapped types map _properties_ and not keys (thus ignoring subtype
    // reduction in the constraintType) when possible.
    // @param noIndexSignatures Indicates if _string_ index signatures should be elided. (other index signatures are always reported)
    // Go: checker/checker.go:27922 getIndexTypeForMappedType
    pub fn get_index_type_for_mapped_type(&mut self, t: TypeId, index_flags: IndexFlags) -> TypeId {
        let type_parameter = self.get_type_parameter_from_mapped_type(t);
        let constraint_type = self.get_constraint_type_from_mapped_type(t);
        let mapped_target = t.as_mapped_type().target();
        let name_type = self.get_name_type_from_mapped_type(if mapped_target.is_some() {
            mapped_target
        } else {
            t
        });
        if name_type.is_nil() && !index_flags.intersects(IndexFlags::NO_INDEX_SIGNATURES) {
            // no mapping and no filtering required, just quickly bail to returning the constraint in the common case
            return constraint_type;
        }
        let mut key_types: Vec<TypeId> = Vec::new();
        let mut add_member_for_key_type = |c: &mut Checker, key_type: TypeId| {
            let mut prop_name_type = key_type;
            if name_type.is_some() {
                let mapper =
                    c.append_type_mapping(t.as_mapped_type().mapper(), type_parameter, key_type);
                prop_name_type = c.instantiate_type(name_type, mapper);
            }
            // `keyof` currently always returns `string | number` for concrete `string` index signatures - the below ternary keeps that behavior for mapped types
            // See `getLiteralTypeFromProperties` where there's a similar ternary to cause the same behavior.
            key_types.push(if prop_name_type == c.string_type {
                c.string_or_number_type
            } else {
                prop_name_type
            });
        };
        // Calling getApparentType on the `T` of a `keyof T` in the constraint type of a generic mapped type can
        // trigger a circularity. For example, `T extends { [P in keyof T & string as Captitalize<P>]: any }` is
        // a circular definition. For this reason, we only eagerly manifest the keys if the constraint is non-generic.
        if self.is_generic_index_type(constraint_type) {
            if self.is_mapped_type_with_keyof_constraint_declaration(t) {
                // We have a generic index and a homomorphic mapping and a key remapping - we need to defer
                // the whole `keyof whatever` for later since it's not safe to resolve the shape of modifier type.
                return self.get_index_type_for_generic_type(t, index_flags);
            }
            // Include the generic component in the resulting type.
            self.for_each_type(constraint_type, &mut add_member_for_key_type);
        } else if self.is_mapped_type_with_keyof_constraint_declaration(t) {
            let modifiers_type = self.get_modifiers_type_from_mapped_type(t);
            let modifiers_type = self.get_apparent_type(modifiers_type);
            // The 'T' in 'keyof T'
            self.for_each_mapped_type_property_key_type_and_index_signature_key_type(
                modifiers_type,
                TypeFlags::STRING_OR_NUMBER_LITERAL_OR_UNIQUE,
                index_flags.intersects(IndexFlags::STRINGS_ONLY),
                &mut add_member_for_key_type,
            );
        } else {
            let lower_bound = self.get_lower_bound_of_key_type(constraint_type);
            self.for_each_type(lower_bound, &mut add_member_for_key_type);
        }
        // We had to pick apart the constraintType to potentially map/filter it - compare the final resulting list with the
        // original constraintType, so we can return the union that preserves aliases/origin data if possible.
        let result;
        if index_flags.intersects(IndexFlags::NO_INDEX_SIGNATURES) {
            let union = self.get_union_type(&key_types);
            result = self.filter_type(union, &mut |_c: &mut Checker, t: TypeId| {
                !t.flags().intersects(TypeFlags::ANY | TypeFlags::STRING)
            });
        } else {
            result = self.get_union_type(&key_types);
        }
        if result.flags().intersects(TypeFlags::UNION)
            && constraint_type.flags().intersects(TypeFlags::UNION)
            && get_type_list_key(&result.types()) == get_type_list_key(&constraint_type.types())
        {
            return constraint_type;
        }
        result
    }

    // Go: checker/checker.go:27974 getIndexedAccessType
    pub fn get_indexed_access_type(&mut self, object_type: TypeId, index_type: TypeId) -> TypeId {
        self.get_indexed_access_type_ex(
            object_type,
            index_type,
            AccessFlags::NONE,
            Node::NIL,
            TypeAliasId::NIL,
        )
    }

    // Go: checker/checker.go:27978 getIndexedAccessTypeEx
    pub fn get_indexed_access_type_ex(
        &mut self,
        object_type: TypeId,
        index_type: TypeId,
        access_flags: AccessFlags,
        access_node: Node,
        alias: TypeAliasId,
    ) -> TypeId {
        let mut result = self.get_indexed_access_type_or_undefined(
            object_type,
            index_type,
            access_flags,
            access_node,
            alias,
        );
        if result.is_nil() {
            result = if access_node.is_some() {
                self.error_type
            } else {
                self.unknown_type
            };
        }
        result
    }

    // Go: checker/checker.go:27986 getIndexedAccessTypeOrUndefined
    // Returns `TypeId::NIL` where Go returns nil.
    pub fn get_indexed_access_type_or_undefined(
        &mut self,
        object_type: TypeId,
        mut index_type: TypeId,
        mut access_flags: AccessFlags,
        access_node: Node,
        alias: TypeAliasId,
    ) -> TypeId {
        if object_type == self.wildcard_type || index_type == self.wildcard_type {
            return self.wildcard_type;
        }
        let object_type = self.get_reduced_type(object_type);
        // If the object type has a string index signature and no other members we know that the result will
        // always be the type of that index signature and we can simplify accordingly.
        if self.is_string_index_signature_only_type(object_type)
            && !index_type.flags().intersects(TypeFlags::NULLABLE)
            && self.is_type_assignable_to_kind(index_type, TypeFlags::STRING | TypeFlags::NUMBER)
        {
            index_type = self.string_type;
        }
        // In noUncheckedIndexedAccess mode, indexed access operations that occur in an expression in a read position and resolve to
        // an index signature have 'undefined' included in their type.
        if self.compiler_options.no_unchecked_indexed_access == Tristate::True
            && access_flags.intersects(AccessFlags::EXPRESSION_POSITION)
        {
            access_flags |= AccessFlags::INCLUDE_UNDEFINED;
        }
        // If the index type is generic, or if the object type is generic and doesn't originate in an expression and
        // the operation isn't exclusively indexing the fixed (non-variadic) portion of a tuple type, we are performing
        // a higher-order index access where we cannot meaningfully access the properties of the object type. Note that
        // for a generic T and a non-generic K, we eagerly resolve T[K] if it originates in an expression. This is to
        // preserve backwards compatibility. For example, an element access 'this["foo"]' has always been resolved
        // eagerly using the constraint type of 'this' at the given location.
        if self.should_defer_indexed_access_type(object_type, index_type, access_node) {
            if object_type.flags().intersects(TypeFlags::ANY_OR_UNKNOWN) {
                return object_type;
            }
            // Defer the operation by creating an indexed access type.
            let persistent_access_flags = access_flags & AccessFlags::PERSISTENT;
            let key =
                get_indexed_access_key(object_type, index_type, persistent_access_flags, alias);
            if let Some(t) = self.tables.indexed_access_types.get(key) {
                return t;
            }
            let t = self.new_indexed_access_type(object_type, index_type, persistent_access_flags);
            t.set_alias(alias);
            return self.tables.indexed_access_types.insert(&self.heap, key, t);
        }
        // In the following we resolve T[K] to the type of the property in T selected by K.
        // We treat boolean as different from other unions to improve errors;
        // skipping straight to getPropertyTypeForIndexType gives errors with 'boolean' instead of 'true'.
        let apparent_object_type = self.get_reduced_apparent_type(object_type);
        if index_type.flags().intersects(TypeFlags::UNION)
            && !index_type.flags().intersects(TypeFlags::BOOLEAN)
        {
            let mut prop_types: Vec<TypeId> = Vec::new();
            let mut was_missing_prop = false;
            for t in index_type.types() {
                let extra = if was_missing_prop {
                    AccessFlags::SUPPRESS_NO_IMPLICIT_ANY_ERROR
                } else {
                    AccessFlags::NONE
                };
                let prop_type = self.get_property_type_for_index_type(
                    object_type,
                    apparent_object_type,
                    t,
                    index_type,
                    access_node,
                    access_flags | extra,
                );
                if prop_type.is_some() {
                    prop_types.push(prop_type);
                } else if access_node.is_nil() {
                    // If there's no error node, we can immediately stop, since error reporting is off
                    return TypeId::NIL;
                } else {
                    // Otherwise we set a flag and return at the end of the loop so we still mark all errors
                    was_missing_prop = true;
                }
            }
            if was_missing_prop {
                return TypeId::NIL;
            }
            if access_flags.intersects(AccessFlags::WRITING) {
                return self.get_intersection_type_ex(&prop_types, IntersectionFlags::NONE, alias);
            }
            return self.get_union_type_ex(
                &prop_types,
                UnionReduction::LITERAL,
                alias,
                TypeId::NIL,
            );
        }
        self.get_property_type_for_index_type(
            object_type,
            apparent_object_type,
            index_type,
            index_type,
            access_node,
            access_flags | AccessFlags::CACHE_SYMBOL | AccessFlags::REPORT_DEPRECATED,
        )
    }
}
