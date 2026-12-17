//! Port of typescript-go `checker/inference.go` lines 947-1627.

use super::mapper::{init_composite_type_mapper, init_inference_type_mapper};
use crate::prelude::*;
use goport_cell::small::SmallVec;
use goport_cell::store_only::HAS_STORE;

/// PERF (identmatch1, not in Go): the slot of one member in
/// `infer_from_identical_types` (`normalize_for_matching`). `normalized` is
/// the kept normalized type, NIL until one is kept. `resolves` is the
/// `Checker::empty_anonymous_resolves` count when it was kept: the type is
/// used only while that count is the same. As with `DefinitelyUnrelatedCache`,
/// only the computation that has kept it finds it.
#[derive(Clone, Copy)]
pub(crate) struct NormalizedSlot {
    normalized: TypeId,
    resolves: u32,
}

impl NormalizedSlot {
    pub(crate) const EMPTY: NormalizedSlot = NormalizedSlot {
        normalized: TypeId::NIL,
        resolves: 0,
    };
}

impl Checker {
    // Infer a suitable input type for a homomorphic mapped type { [P in keyof T]: X }. We construct
    // an object type with the same set of properties as the source type, where the type of each
    // property is computed by inferring from the source property type to X for the type
    // variable T[P] (i.e. we treat the type T[P] as the type variable we're inferring for).
    // Go: checker/inference.go:1016 inferTypeForHomomorphicMappedType
    pub fn infer_type_for_homomorphic_mapped_type(
        &mut self,
        source: TypeId,
        target: TypeId,
        constraint: TypeId,
    ) -> TypeId {
        let slot = ReverseHomomorphicMapped(ReverseMappedTypeKey {
            source_id: source,
            target_id: target,
            constraint_id: constraint,
        });
        let mut t = self.get(slot);
        if t.is_nil() {
            let frame = self.begin_fact(slot);
            t = self.create_reverse_mapped_type(source, target, constraint);
            t = self.finish(frame, slot, t);
        }
        t
    }

    // Go: checker/inference.go:1026 createReverseMappedType
    pub fn create_reverse_mapped_type(
        &mut self,
        source: TypeId,
        target: TypeId,
        constraint: TypeId,
    ) -> TypeId {
        // We consider a source type reverse mappable if it has a string index signature or if
        // it has one or more properties and is of a partially inferable type.
        let string_type = self.string_type;
        if !(self.get_index_info_of_type(source, string_type).is_some()
            || !self.get_properties_of_type(source).is_empty()
                && self.is_partially_inferable_type(source))
        {
            return TypeId::NIL;
        }
        // For arrays and tuples we infer new arrays and tuples where the reverse mapping has been
        // applied to the element type(s).
        if self.is_array_type(source) {
            let element = self.get_type_arguments(source)[0];
            let element_type = self.infer_reverse_mapped_type(element, target, constraint);
            if element_type.is_nil() {
                return TypeId::NIL;
            }
            let readonly = self.is_readonly_array_type(source);
            return self.create_array_type_ex(element_type, readonly);
        }
        if self.is_tuple_type(source) {
            let source_element_types = self.get_element_types(source);
            let mut element_types = Vec::with_capacity(source_element_types.len());
            for t in source_element_types {
                element_types.push(self.infer_reverse_mapped_type(t, target, constraint));
            }
            if !element_types.iter().all(|t| t.is_some()) {
                return TypeId::NIL;
            }
            let mut element_infos = source.target_tuple_type().element_infos();
            if self
                .get_mapped_type_modifiers(target)
                .intersects(MappedTypeModifiers::INCLUDE_OPTIONAL)
            {
                element_infos = List::build(&self.heap, element_infos.len(), |i| {
                    let info = element_infos[i];
                    if info.flags().intersects(ElementFlags::OPTIONAL) {
                        return TupleElementInfo::new(
                            &self.heap,
                            ElementFlags::REQUIRED,
                            info.labeled_declaration(),
                        );
                    }
                    info
                });
            }
            return self.create_tuple_type_ex(
                &element_types,
                &element_infos,
                source.target_tuple_type().readonly(),
            );
        }
        // For all other object types we infer a new object type where the reverse mapping has been
        // applied to the type of each property.
        let reversed = self.new_object_type(
            ObjectFlags::REVERSE_MAPPED | ObjectFlags::ANONYMOUS,
            SymbolId::NIL, /*symbol*/
        );
        reversed.set_source(source);
        reversed.set_mapped_type(target);
        reversed.set_constraint_type(constraint);
        reversed
    }

    // We consider a type to be partially inferable if it isn't marked non-inferable or if it is
    // an object literal type with at least one property of an inferable type. For example, an object
    // literal { a: 123, b: x => true } is marked non-inferable because it contains a context sensitive
    // arrow function, but is considered partially inferable because property 'a' has an inferable type.
    // Go: checker/inference.go:1072 isPartiallyInferableType
    pub fn is_partially_inferable_type(&mut self, t: TypeId) -> bool {
        if !t
            .object_flags()
            .intersects(ObjectFlags::NON_INFERRABLE_TYPE)
        {
            return true;
        }
        if self.is_object_literal_type(t) {
            for prop in self.get_properties_of_type(t) {
                let prop_type = self.get_type_of_symbol(prop);
                if self.is_partially_inferable_type(prop_type) {
                    return true;
                }
            }
        }
        if self.is_tuple_type(t) {
            for e in self.get_element_types(t) {
                if self.is_partially_inferable_type(e) {
                    return true;
                }
            }
        }
        false
    }

    // Go: checker/inference.go:1078 inferReverseMappedType
    pub fn infer_reverse_mapped_type(
        &mut self,
        source: TypeId,
        target: TypeId,
        constraint: TypeId,
    ) -> TypeId {
        if source.is_nil() || target.is_nil() || constraint.is_nil() {
            // Go reads `source.id`, `target.id` and `constraint.id`: a
            // reverse mapped symbol of another checker has no links here.
            // Go loads `id` (offset 8) of each: addr=0x8 (inference.go:1078).
            crate::core::go_nil_dereference_at(0x8);
        }
        let slot = ReverseMapped(ReverseMappedTypeKey {
            source_id: source,
            target_id: target,
            constraint_id: constraint,
        });
        let cached = self.get(slot);
        if cached.is_some() {
            return cached;
        }
        let frame = self.begin_fact(slot);
        if self.reverse_mapped_source_stack.is_empty() {
            self.reverse_mapped_start = self.now();
        }
        self.reverse_mapped_source_stack.push(source);
        self.reverse_mapped_target_stack.push(target);
        let save_expanding_flags = self.reverse_expanding_flags;
        let source_stack = self.reverse_mapped_source_stack.clone();
        let is_nested = self.is_deeply_nested_type(source, &source_stack, 2);
        let flags = self.reverse_expanding_flags;
        let flags = flags | self.nested(flags, ExpandingFlags::SOURCE, &source_stack, 2, is_nested);
        let target_stack = self.reverse_mapped_target_stack.clone();
        let is_nested = self.is_deeply_nested_type(target, &target_stack, 2);
        let flags = flags | self.nested(flags, ExpandingFlags::TARGET, &target_stack, 2, is_nested);
        self.reverse_expanding_flags = flags;
        let mut t = TypeId::NIL;
        // The result stays in the cache, but the types around the first
        // question decide if it is cut.
        let expanding = self.reverse_expanding_flags.contains(ExpandingFlags::BOTH);
        if expanding || self.reverse_expanding_flags.is_unsure() {
            self.first_decides();
        } else if self.reverse_expanding_flags.is_only_here() {
            self.own_order_decides();
        }
        if !expanding {
            t = self.infer_reverse_mapped_type_worker(source, target, constraint);
        } else {
            self.depends_on(self.reverse_mapped_start);
        }
        self.reverse_mapped_source_stack.pop();
        self.reverse_mapped_target_stack.pop();
        self.reverse_expanding_flags = save_expanding_flags;
        // Go stores nil, and a later call returns the unknown type for it.
        let kept = if t.is_nil() { self.unknown_type } else { t };
        let kept = self.finish(frame, slot, kept);
        if t.is_nil() { t } else { kept }
    }

    // Go: checker/inference.go:1103 inferReverseMappedTypeWorker
    pub fn infer_reverse_mapped_type_worker(
        &mut self,
        source: TypeId,
        target: TypeId,
        constraint: TypeId,
    ) -> TypeId {
        let type_parameter_from_mapped = self.get_type_parameter_from_mapped_type(target);
        let type_parameter =
            self.get_indexed_access_type(constraint.target(), type_parameter_from_mapped);
        let template_type = self.get_template_type_from_mapped_type(target);
        // `[]*InferenceInfo{inference}`
        let inferences = self.new_inferences(&[type_parameter]);
        self.infer_types(
            inferences,
            source,
            template_type,
            InferencePriority::NONE,
            false,
        );
        let inferred = self.get_type_from_inference(inferences.get(0));
        let t = if inferred.is_some() {
            inferred
        } else {
            self.unknown_type
        };
        self.get_widened_type(t)
    }

    // Go: checker/inference.go:1111 resolveReverseMappedTypeMembers
    pub fn resolve_reverse_mapped_type_members(&mut self, t: TypeId, resolved: ResolvedMembers) {
        let r = t.as_reverse_mapped_type();
        let string_type = self.string_type;
        let index_info = self.get_index_info_of_type(r.source(), string_type);
        let modifiers = self.get_mapped_type_modifiers(r.mapped_type());
        let readonly_mask = !modifiers.intersects(MappedTypeModifiers::INCLUDE_READONLY);
        let optional_mask = if modifiers.intersects(MappedTypeModifiers::INCLUDE_OPTIONAL) {
            SymbolFlags::NONE
        } else {
            SymbolFlags::OPTIONAL
        };
        let mut index_infos: Vec<IndexInfoId> = Vec::new();
        if index_info.is_some() {
            let inferred = self.infer_reverse_mapped_type(
                index_info.value_type(),
                r.mapped_type(),
                r.constraint_type(),
            );
            let inferred = if inferred.is_some() {
                inferred
            } else {
                self.unknown_type
            };
            index_infos = vec![self.new_index_info(
                string_type,
                inferred,
                readonly_mask && index_info.is_readonly(),
                Node::NIL,
                &[],
            )];
        }
        let members = SymbolTable::new(&self.heap);
        let limited_constraint = self.get_limited_constraint(t);
        for prop in self.get_properties_of_type(r.source()) {
            // Private and protected properties are never produced by keyof, so they have no counterpart in a
            // reverse mapped type. Copying them would surface them as public properties of the inferred type.
            if self
                .get_accessibility_from_symbol(prop)
                .intersects(ModifierFlags::NON_PUBLIC_ACCESSIBILITY_MODIFIER)
            {
                continue;
            }
            // In case of a reverse mapped type with an intersection constraint, if we were able to
            // extract the filtering type literals we skip those properties that are not assignable to them,
            // because the extra properties wouldn't get through the application of the mapped type anyway
            if limited_constraint.is_some() {
                let property_name_type = self.get_literal_type_from_property(
                    prop,
                    TypeFlags::STRING_OR_NUMBER_LITERAL_OR_UNIQUE,
                    false,
                );
                if !self.is_type_assignable_to(property_name_type, limited_constraint) {
                    continue;
                }
            }
            let check_flags = CheckFlags::REVERSE_MAPPED
                | if readonly_mask && self.is_readonly_symbol(prop) {
                    CheckFlags::READONLY
                } else {
                    CheckFlags::NONE
                };
            let inferred_prop = self.new_symbol_ex(
                SymbolFlags::PROPERTY | (prop.flags() & optional_mask),
                prop.name(),
                check_flags,
            );
            inferred_prop.set_declarations(prop.declarations());
            // Go reads the links of `inferredProp` (the left side) first.
            let value_links = self.new_value_symbol_links(inferred_prop);
            let name_type = self.value_symbol_links(prop).name_type();
            value_links.set_name_type(&self.heap, name_type);
            let links = self.reverse_mapped_symbol_links(inferred_prop);
            links.set_property_type(self.get_type_of_symbol(prop));
            let constraint_target = r.constraint_type().target();
            if constraint_target
                .flags()
                .intersects(TypeFlags::INDEXED_ACCESS)
                && constraint_target
                    .object_type()
                    .flags()
                    .intersects(TypeFlags::TYPE_PARAMETER)
                && constraint_target
                    .index_type()
                    .flags()
                    .intersects(TypeFlags::TYPE_PARAMETER)
            {
                // A reverse mapping of `{[K in keyof T[K_1]]: T[K_1]}` is the same as that of `{[K in keyof T]: T}`, since all we care about is
                // inferring to the "type parameter" (or indexed access) shared by the constraint and template. So, to reduce the number of
                // type identities produced, we simplify such indexed access occurrences
                let new_type_param = constraint_target.object_type();
                let new_mapped_type =
                    self.replace_indexed_access(r.mapped_type(), constraint_target, new_type_param);
                links.set_mapped_type(new_mapped_type);
                links.set_constraint_type(self.get_index_type(new_type_param));
            } else {
                links.set_mapped_type(r.mapped_type());
                links.set_constraint_type(r.constraint_type());
            }
            members.set(&self.heap, prop.name(), inferred_prop);
        }
        self.write_type_members(resolved, members, &[], &[], &index_infos);
    }

    // Go: checker/inference.go:1162 getTypeOfReverseMappedSymbol
    pub fn get_type_of_reverse_mapped_symbol(&mut self, symbol: SymbolId) -> TypeId {
        let links = self.value_symbol_links(symbol);
        let mut resolved_type = self.get(links.resolved_type());
        if resolved_type.is_nil() {
            let frame = self.begin_fact(links.resolved_type());
            let reverse_links = self.find_reverse_mapped_symbol_links(symbol);
            let inferred = self.infer_reverse_mapped_type(
                reverse_links.property_type(),
                reverse_links.mapped_type(),
                reverse_links.constraint_type(),
            );
            resolved_type = if inferred.is_some() {
                inferred
            } else {
                self.unknown_type
            };
            resolved_type = self.finish(frame, links.resolved_type(), resolved_type);
        }
        resolved_type
    }

    // If the original mapped type had an intersection constraint we extract its components,
    // and we make an attempt to do so even if the intersection has been reduced to a union.
    // This entire process allows us to possibly retrieve the filtering type literals.
    // e.g. { [K in keyof U & ("a" | "b") ] } -> "a" | "b"
    // Go: checker/inference.go:1175 getLimitedConstraint
    pub fn get_limited_constraint(&mut self, t: TypeId) -> TypeId {
        let r = t.as_reverse_mapped_type();
        let constraint = self.get_constraint_type_from_mapped_type(r.mapped_type());
        let constraint_flags = constraint.flags();
        if !(constraint_flags.intersects(TypeFlags::UNION)
            || constraint_flags.intersects(TypeFlags::INTERSECTION))
        {
            return TypeId::NIL;
        }
        let mut origin = constraint;
        if constraint_flags.intersects(TypeFlags::UNION) {
            origin = constraint.origin();
        }
        if origin.is_nil() || !origin.flags().intersects(TypeFlags::INTERSECTION) {
            return TypeId::NIL;
        }
        let filtered: Vec<TypeId> = origin
            .types()
            .into_iter()
            .filter(|&t| t != r.constraint_type())
            .collect();
        let limited_constraint = self.get_intersection_type(&filtered);
        if limited_constraint != self.never_type {
            return limited_constraint;
        }
        TypeId::NIL
    }

    // Go: checker/inference.go:1195 replaceIndexedAccess
    pub fn replace_indexed_access(
        &mut self,
        instantiable: TypeId,
        t: TypeId,
        replacement: TypeId,
    ) -> TypeId {
        // map type.indexType to 0
        // map type.objectType to `[TReplacement]`
        // thus making the indexed access `[TReplacement][0]` or `TReplacement`
        let zero = self.get_number_literal_type(crate::jsnum::Number::new(0.0));
        let tuple = self.create_tuple_type(&[replacement]);
        let mapper = self.new_type_mapper(&[t.index_type(), t.object_type()], &[zero, tuple]);
        self.instantiate_type(instantiable, mapper)
    }

    // Go: checker/inference.go:1202 typesDefinitelyUnrelated
    pub fn types_definitely_unrelated(&mut self, source: TypeId, target: TypeId) -> bool {
        // Two tuple types with incompatible arities are definitely unrelated.
        // Two object types that each have a property that is unmatched in the other are definitely unrelated.
        if self.is_tuple_type(source) && self.is_tuple_type(target) {
            return self.tuple_types_definitely_unrelated(source, target);
        }
        self.get_unmatched_property(
            source, target, false, /*requireOptionalProperties*/
            true,  /*matchDiscriminantProperties*/
        )
        .is_some()
            && self
                .get_unmatched_property(
                    target, source, false, /*requireOptionalProperties*/
                    false, /*matchDiscriminantProperties*/
                )
                .is_some()
    }

    // PORT: Go package function; reads type data, so it is a `Checker` method.
    // Go: checker/inference.go:1212 tupleTypesDefinitelyUnrelated
    pub fn tuple_types_definitely_unrelated(&self, source: TypeId, target: TypeId) -> bool {
        let s = source.target_tuple_type();
        let t = target.target_tuple_type();
        !t.combined_flags().intersects(ElementFlags::VARIADIC) && t.min_length() > s.min_length()
            || !t.combined_flags().intersects(ElementFlags::VARIABLE)
                && (s.combined_flags().intersects(ElementFlags::VARIABLE)
                    || t.fixed_length() < s.fixed_length())
    }

    // Go: checker/inference.go:1219 isTupleTypeStructureMatching
    pub fn is_tuple_type_structure_matching(&self, t1: TypeId, t2: TypeId) -> bool {
        if self.get_type_reference_arity(t1) != self.get_type_reference_arity(t2) {
            return false;
        }
        let infos1 = t1.target_tuple_type().element_infos();
        let infos2 = t2.target_tuple_type().element_infos();
        for (i, e) in infos1.iter().enumerate() {
            if (e.flags() & ElementFlags::VARIABLE) != (infos2[i].flags() & ElementFlags::VARIABLE)
            {
                return false;
            }
        }
        true
    }

    // Go: checker/inference.go:1231 isTypeOrBaseIdenticalTo
    // PORT: perf (identmatch1). Called only by `infer_from_identical_types`, with the slots of the pair (see
    // `is_type_identical_in_matching`).
    pub(crate) fn is_type_or_base_identical_to(
        &mut self,
        s: TypeId,
        t: TypeId,
        slots: (&mut NormalizedSlot, &mut NormalizedSlot),
    ) -> bool {
        if t == self.missing_type {
            return s == t;
        }
        self.is_type_identical_in_matching(s, t, slots)
            || t.flags().intersects(TypeFlags::STRING)
                && s.flags().intersects(TypeFlags::STRING_LITERAL)
            || t.flags().intersects(TypeFlags::NUMBER)
                && s.flags().intersects(TypeFlags::NUMBER_LITERAL)
    }

    // Go: checker/relater.go:118 isTypeIdenticalTo for one pair of `inferFromMatchingTypes` (inference.go:381).
    // `slots` are the pair's source and target slots of `infer_from_identical_types`.
    // PORT: perf (identmatch1). This is Go's `isTypeRelatedTo` (relater.go:170) with identityRelation. A pair that
    // Go sends to the normalization of isRelatedToEx (relater.go:2654 getNormalizedType) runs that part in
    // `is_normalized_type_identical_in_matching`, without the relater, and with the slots in place of a repeat
    // normalization.
    // Second copy: this repeats Go's `isTypeRelatedTo` (relater.go:170), whose port is `is_type_related_to_kind`
    // (relater_p1.rs). A pin bump that changes isTypeRelatedTo changes both (UPSTREAM.md, "Pin bump checks").
    pub(crate) fn is_type_identical_in_matching(
        &mut self,
        source: TypeId,
        target: TypeId,
        slots: (&mut NormalizedSlot, &mut NormalizedSlot),
    ) -> bool {
        let mut source = source;
        let mut target = target;
        if self.is_fresh_literal_type(source) {
            source = source.as_literal_type().regular_type();
        }
        if self.is_fresh_literal_type(target) {
            target = target.as_literal_type().regular_type();
        }
        if source == target {
            return true;
        }
        const MAY_SIMPLIFY: TypeFlags = TypeFlags::UNION_OR_INTERSECTION
            .union(TypeFlags::INDEXED_ACCESS)
            .union(TypeFlags::CONDITIONAL)
            .union(TypeFlags::SUBSTITUTION);
        let source_flags = source.flags();
        let target_flags = target.flags();
        if (source_flags | target_flags).intersects(MAY_SIMPLIFY) {
            // One side has a MAY_SIMPLIFY flag. An object type has none of them, so the relation cache read below
            // does not apply, and that side is structured or instantiable. So Go calls checkTypeRelatedTo, and
            // isRelatedToEx normalizes both types unless its object to primitive test (relater.go:2640) applies.
            if !(source_flags.intersects(TypeFlags::OBJECT)
                && target_flags.intersects(TypeFlags::PRIMITIVE))
            {
                return self.is_normalized_type_identical_in_matching(source, target, slots);
            }
        } else {
            // We have excluded types that may simplify to other forms, so types must have identical flags
            if source_flags != target_flags {
                return false;
            }
            if source_flags.intersects(TypeFlags::SINGLETON) {
                return true;
            }
        }
        if source_flags.intersects(TypeFlags::OBJECT) && target_flags.intersects(TypeFlags::OBJECT)
        {
            let (id, _) = self.get_relation_key(
                source,
                target,
                IntersectionState::NONE,
                true,  /*isIdentity*/
                false, /*ignoreConstraints*/
            );
            let related = self.related(RelationKind::Identity, id);
            if related != RelationComparisonResult::NONE {
                self.reliability_flags |= related & RelationComparisonResult::REPORTS_MASK;
                return related.intersects(RelationComparisonResult::SUCCEEDED);
            }
        }
        if (source_flags | target_flags).intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
            let relation = self.identity_relation.clone();
            return self.check_type_related_to(
                source,
                target,
                &relation,
                Node::NIL, /*errorNode*/
            );
        }
        false
    }

    // Go: checker/relater.go:380 checkTypeRelatedToEx and :2634 isRelatedToEx with identityRelation and no error
    // node, for a pair of `is_type_identical_in_matching` that Go normalizes. `source` and `target` are the pair
    // after the fresh literal step.
    // PORT: perf (identmatch1). Not inlined, so the entry above stays small for the pairs that end before it.
    // Second copy: this repeats the start of Go's `isRelatedToEx` (relater.go:2634-2665, the object to primitive
    // test is in the entry above), whose port is `is_related_to_ex` (relater_p3.rs). A pin bump that changes that
    // part changes both (UPSTREAM.md, "Pin bump checks").
    #[inline(never)]
    fn is_normalized_type_identical_in_matching(
        &mut self,
        source: TypeId,
        target: TypeId,
        (source_slot, target_slot): (&mut NormalizedSlot, &mut NormalizedSlot),
    ) -> bool {
        // Go: relater.go:380 checkTypeRelatedToEx: it reads the relation size before isRelatedToEx normalizes.
        let relation_size = self.identity_relation.borrow().size();
        // Go: relater.go:2654-2655 getNormalizedType, the source before the target.
        let normalized_source =
            self.normalize_for_matching(source, false /*writing*/, source_slot);
        let normalized_target =
            self.normalize_for_matching(target, true /*writing*/, target_slot);
        // Go: relater.go:2656-2665 isRelatedToEx: these ends set no overflow and no error chain, so Go's
        // checkTypeRelatedToEx only takes and puts back a relater.
        if normalized_source == normalized_target {
            return true;
        }
        let flags = normalized_source.flags();
        if flags != normalized_target.flags() {
            return false;
        }
        if flags.intersects(TypeFlags::SINGLETON) {
            return true;
        }
        self.check_normalized_type_identical_to(
            source,
            target,
            normalized_source,
            normalized_target,
            relation_size,
        )
    }

    // Go: checker/relater.go:2654 getNormalizedType (checker.go:28938 getNormalizedType) of one member of an
    // identity pair of inferFromMatchingTypes, at Go's place in Go's order. `slot` is the member's slot in the
    // current call.
    // PORT: perf (identmatch1). Not in Go. Go normalizes a member again at each pair. A repeat gives the type of
    // the first normalization when each read in it gives the value that it gave the first time. A read of a
    // cached or computed-once value (the reduced type caches, the IsGenericType, CouldContainTypeVariables and
    // IsNeverIntersection flags, cachedTypes, the relation caches, the interned types) does: the first
    // normalization computed that value or read it, and a value is computed again only by a computation that
    // was in progress before this call started, which ends after the call. One read does not:
    // `IsEmptyAnonymousObjectType` (checker.go:27493; for example in getIntersectionType and
    // shouldNormalizeIntersection) reads MembersResolved and does not resolve. So its answer for an anonymous type
    // goes from false to true when the type's members are first resolved and are empty, in a normalization or
    // between two pairs (identity relation, inferFromTypes). `empty_anonymous_resolves` counts these resolves.
    // A resolve can also give a different answer for a short time, in a window that opens and closes in its own
    // frame. In resolveAnonymousTypeMembers: the placeholder members (checker.go:21089,21099 setStructuredTypeMembers),
    // and the module and class path from :21120 setStructuredTypeMembers until it sets the signatures. In
    // getResolvedMembersOrExportsOfSymbol: the early table (:16349 getResolvedMembersOrExportsOfSymbol: read by the
    // TypeLiteral test) before the late-bound members are added. A matching call cannot see a window open at one
    // read and closed at a later read. When the call is nested in the resolve, the window is outer to the call and
    // is open for the whole call. When the resolve starts in the call, the window is nested in one normalization or
    // in the work between two pairs, and is closed before the next read. After it, the answer is the answer before
    // the resolve, or true when the members are empty, and then the count moves.
    // Audit: target/continuation-r97-goport/int97/r230repair/identmatch1r3/audit.md. So:
    // - a result is kept only when its normalization changed no instantiation, type, symbol, signature,
    //   diagnostic or `empty_anonymous_resolves` count, and started under the instantiation limits
    //   (checker.go:22893 instantiateTypeWithAlias: 100 levels, 5,000,000 instantiations). A repeat can still
    //   instantiate (the Index branch: isGenericMappedType and getIndexTypeForMappedType on a mapped type with an
    //   `as` clause). An empty resolve in the first normalization changes the next ones (`X & T` before the resolve
    //   of an empty `X`, `T` after it).
    // - a kept type is used only while `empty_anonymous_resolves` has the count it was kept with, and under the
    //   count limit. The stack depth is the same at each pair of one call.
    // With `--generateTrace` on, nothing is kept: a repeat can emit a tracer event and change no count
    // (checker.go:27699 checkCrossProductUnion: the checkCrossProductUnion_DepthLimit event, after the intern miss
    // in getIntersectionTypeEx, which does not store the error type), and Go emits it at each repeat.
    fn normalize_for_matching(
        &mut self,
        t: TypeId,
        writing: bool,
        slot: &mut NormalizedSlot,
    ) -> TypeId {
        let under_count_limit = self.instantiation_count < 5_000_000;
        if slot.normalized.is_some()
            && slot.resolves == self.empty_anonymous_resolves
            && under_count_limit
        {
            return slot.normalized;
        }
        let counts = |c: &Checker| {
            (
                c.total_instantiation_count,
                c.type_count,
                c.symbol_count,
                c.signature_count,
                c.job.diagnostics.count,
                c.empty_anonymous_resolves,
            )
        };
        let can_keep =
            under_count_limit && self.instantiation_stack.len() < 100 && self.tracer.is_none();
        let before = counts(self);
        let normalized = self.get_normalized_type(t, writing);
        if can_keep && counts(self) == before {
            *slot = NormalizedSlot {
                normalized,
                resolves: self.empty_anonymous_resolves,
            };
        }
        normalized
    }

    // Go: checker/relater.go:380 checkTypeRelatedToEx with identityRelation and no error node, from the end of
    // isRelatedToEx's identity branch (relater.go:5139 traceUnionsOrIntersectionsTooLarge) on: `source` and
    // `target` are the pair after the fresh literal step, `normalized_*` its normalized types, `relation_size` the
    // size read before they were made.
    // PORT: perf (identmatch1). Not in Go as a function. It saves the second normalization of the pair.
    // Second copy: this repeats Go's `checkTypeRelatedToEx` (relater.go:380, whose port is
    // `check_type_related_to_ex` in relater_p1.rs) and the identity branch end of isRelatedToEx
    // (from relater.go:5139 traceUnionsOrIntersectionsTooLarge; its port is `is_related_to_ex`). A pin bump that
    // changes either changes both (UPSTREAM.md, "Pin bump checks").
    fn check_normalized_type_identical_to(
        &mut self,
        source: TypeId,
        target: TypeId,
        normalized_source: TypeId,
        normalized_target: TypeId,
        relation_size: i32,
    ) -> bool {
        let r = self.get_relater();
        {
            let mut rb = r.borrow_mut();
            rb.kind = RelationKind::Identity;
            rb.error_node = Node::NIL;
            rb.relation_count = (16_000_000 - relation_size) / 8;
            rb.flags_before = self.reliability_flags;
            rb.work_before = self.job_order.work;
            rb.variances_before = self.variance_group.len();
        }
        self.trace_unions_or_intersections_too_large(&r, normalized_source, normalized_target);
        let result = self.recursive_type_related_to(
            &r,
            normalized_source,
            normalized_target,
            false, /*reportErrors*/
            IntersectionState::NONE,
            RecursionFlags::BOTH,
        );
        let has_doubt = HAS_STORE && r.borrow().doubt.is_some();
        if has_doubt {
            self.settle_doubt(&r, source, target, Node::NIL, None, result);
        }
        let (overflow, has_error_chain) = {
            let rb = r.borrow();
            (rb.overflow, rb.error_chain.is_some())
        };
        if overflow {
            // Record this relation as having failed such that we don't attempt the overflowing operation again.
            let (id, _) = self.get_relation_key(
                source,
                target,
                IntersectionState::NONE,
                true,  /*isIdentity*/
                false, /*ignoreConstraints*/
            );
            let _ = self.set(
                Related(RelationKind::Identity, id),
                RelationComparisonResult::FAILED | RelationComparisonResult::COMPLEXITY_OVERFLOW,
            );
            if let Some(tr) = self.tracer {
                let (depth, target_depth) = {
                    let rb = r.borrow();
                    (rb.source_stack.len(), rb.target_stack.len())
                };
                tr.instant(
                    crate::tracing::Phase::CheckTypes,
                    "checkTypeRelatedTo_DepthLimit",
                    vec![
                        ("sourceId", source.into()),
                        ("targetId", target.into()),
                        ("depth", depth.into()),
                        ("targetDepth", target_depth.into()),
                    ],
                );
            }
            if !has_doubt {
                self.reach_limit();
            }
            let source_string = self.type_to_string(source);
            let target_string = self.type_to_string(target);
            let diagnostic = new_diagnostic_for_node(
                self.current_node,
                diag::Excessive_complexity_comparing_types_0_and_1,
                args![source_string, target_string],
            );
            self.report_diagnostic(diagnostic, None);
        } else if has_error_chain {
            // Go's import retry needs a head message and an error node; there are none here.
            let diagnostic = {
                let rb = r.borrow();
                create_diagnostic_chain_from_error_chain(
                    rb.error_chain.as_deref(),
                    rb.error_node,
                    rb.related_info.as_slice(),
                )
            };
            if let Some(diagnostic) = diagnostic {
                self.report_diagnostic(diagnostic, None);
            }
        }
        self.put_relater(r);
        result != Ternary::FALSE
    }

    // Go: checker/inference.go:1240 isTypeCloselyMatchedBy
    pub fn is_type_closely_matched_by(&self, s: TypeId, t: TypeId) -> bool {
        s.flags().intersects(TypeFlags::OBJECT)
            && t.flags().intersects(TypeFlags::OBJECT)
            && s.symbol().is_some()
            && s.symbol() == t.symbol()
            || s.alias().is_some()
                && t.alias().is_some()
                && !s.alias().type_arguments().is_empty()
                && s.alias().symbol() == t.alias().symbol()
    }

    // Create an object with properties named in the string literal type. Every property has type `any`.
    // Go: checker/inference.go:1246 createEmptyObjectTypeFromStringLiteral
    pub fn create_empty_object_type_from_string_literal(&mut self, t: TypeId) -> TypeId {
        let members = SymbolTable::new(&self.heap);
        for t in t.distributed() {
            if !t.flags().intersects(TypeFlags::STRING_LITERAL) {
                continue;
            }
            let name = self.property_name_of_text(t.literal_text());
            let literal_prop = self.new_symbol(SymbolFlags::PROPERTY, name);
            let any_type = self.any_type;
            self.value_symbol_links(literal_prop)
                .resolved_type()
                .init(any_type);
            if t.symbol().is_some() {
                literal_prop.set_declarations(t.symbol().declarations());
                literal_prop.set_value_declaration(&self.heap, t.symbol().value_declaration());
            }
            members.set(&self.heap, name, literal_prop);
        }
        let mut index_infos: Vec<IndexInfoId> = Vec::new();
        if t.flags().intersects(TypeFlags::STRING) {
            let (string_type, empty_object_type) = (self.string_type, self.empty_object_type);
            index_infos = vec![self.new_index_info(
                string_type,
                empty_object_type,
                false, /*isReadonly*/
                Node::NIL,
                &[],
            )];
        }
        self.new_anonymous_type(SymbolId::NIL, members, &[], &[], &index_infos)
    }

    // Go: checker/inference.go:1268 newInferenceContext
    pub fn new_inference_context(
        &mut self,
        type_parameters: &[TypeId],
        signature: SignatureId,
        flags: InferenceFlags,
        compare_types: TypeComparer,
    ) -> InferenceContextId {
        let count = type_parameters.len();
        let n = self.new_inference_context_worker(count, signature, flags, compare_types);
        for (inference, &tp) in n.inferences().iter().zip(type_parameters) {
            init_inference_info(inference, tp);
        }
        n
    }

    /// Go `newInferenceContext` for the `infer` types of a conditional type,
    /// whose mapper is `mapper`. Returns the context, the mapper for the
    /// branches, and `mapper_owners`.
    pub(super) fn new_conditional_context(
        &mut self,
        type_parameters: List<TypeId>,
        mapper: MapperId,
    ) -> (InferenceContextId, MapperId, u64) {
        let owners = self.mapper_owners();
        let count = type_parameters.len();
        let bytes = InferenceContextId::conditional_bytes(count);
        let free = self.free_contexts.iter().rposition(|it| it.1 == count);
        let n = InferenceContextId::of(match free {
            Some(i) => {
                let (n, _) = self.free_contexts.swap_remove(i);
                self.heap.reuse(n.bits(), bytes)
            }
            None => self.heap.alloc_bytes(bytes),
        });
        self.init_inference_context(
            n,
            count,
            SignatureId::NIL,
            InferenceFlags::NONE,
            TypeComparer::Assignable,
        );
        for (inference, tp) in n.inferences().iter().zip(type_parameters) {
            init_inference_info(inference, tp);
        }
        if mapper.is_nil() {
            return (n, n.mapper(), owners);
        }
        let (non_fixing, fixing) = n.combined_mappers();
        init_composite_type_mapper(non_fixing, n.non_fixing_mapper(), mapper);
        n.set_non_fixing_mapper(non_fixing);
        init_composite_type_mapper(fixing, n.mapper(), mapper);
        (n, fixing, owners)
    }

    /// Moves when something is made that can keep a mapper for longer than
    /// the call that has it.
    fn mapper_owners(&self) -> u64 {
        u64::from(self.type_count)
            + u64::from(self.symbol_count)
            + u64::from(self.signature_count)
            + self.job.deferred_diagnostic_callbacks.len() as u64
    }

    /// The conditional type with the context `n` is resolved. When nothing
    /// can have a mapper of `n`, the next context takes its place.
    // PERF: Go frees it. In typebox that is so for 92% of 3.7 million.
    pub(super) fn end_conditional_context(&mut self, n: InferenceContextId, owners: u64) {
        if n.is_nil() || owners != self.mapper_owners() || !self.forget_inference_context(n) {
            return;
        }
        let count = n.inferences().len();
        let bytes = InferenceContextId::conditional_bytes(count);
        if self.heap.free_bytes(n.bits(), bytes) {
            self.free_contexts.push((n, count));
        }
    }

    /// Go `[]*InferenceInfo` for `type_parameters`, without a context.
    pub fn new_inferences(&self, type_parameters: &[TypeId]) -> Inferences {
        let count = type_parameters.len();
        let inferences = Inferences::of(self.inference_heap.alloc_bytes(Inferences::bytes(count)));
        inferences.set_count(count as u32);
        for (inference, &tp) in inferences.iter().zip(type_parameters) {
            init_inference_info(inference, tp);
        }
        inferences
    }

    // Go: checker/inference.go:1275 cloneInferenceContext
    pub fn clone_inference_context(
        &mut self,
        n: InferenceContextId,
        extra_flags: InferenceFlags,
    ) -> InferenceContextId {
        if n.is_nil() {
            return InferenceContextId::NIL;
        }
        self.clone_inferences(n, n.inferences().iter(), n.flags() | extra_flags)
    }

    // Go: checker/inference.go:1282 cloneInferredPartOfContext
    pub fn clone_inferred_part_of_context(&mut self, n: InferenceContextId) -> InferenceContextId {
        let inferences = n.inferences().iter();
        let inferences = inferences.filter(|&info| has_inference_candidates(info));
        if inferences.clone().next().is_none() {
            return InferenceContextId::NIL;
        }
        self.clone_inferences(n, inferences, n.flags())
    }

    /// A context as `n`, with clones of `inferences`.
    fn clone_inferences(
        &mut self,
        n: InferenceContextId,
        inferences: impl Iterator<Item = InferenceInfo> + Clone,
        flags: InferenceFlags,
    ) -> InferenceContextId {
        self.depends_on(n.time());
        let count = inferences.clone().count();
        let clone =
            self.new_inference_context_worker(count, n.signature(), flags, n.compare_types());
        for (to, from) in clone.inferences().iter().zip(inferences) {
            clone_inference_info(&self.inference_heap, to, from);
        }
        clone
    }

    // Go: checker/inference.go:1290 newInferenceContextWorker
    /// PORT: the caller fills the `count` inferences.
    fn new_inference_context_worker(
        &mut self,
        count: usize,
        signature: SignatureId,
        flags: InferenceFlags,
        compare_types: TypeComparer,
    ) -> InferenceContextId {
        let n = InferenceContextId::of(self.heap.alloc_bytes(InferenceContextId::bytes(count)));
        self.init_inference_context(n, count, signature, flags, compare_types);
        n
    }

    fn init_inference_context(
        &mut self,
        n: InferenceContextId,
        count: usize,
        signature: SignatureId,
        flags: InferenceFlags,
        compare_types: TypeComparer,
    ) {
        n.inferences().set_count(count as u32);
        n.inferences().set_context(n);
        n.set_signature(signature);
        n.set_flags(flags);
        n.set_compare_types(compare_types);
        init_inference_type_mapper(n.mapper(), n, true /*fixing*/);
        init_inference_type_mapper(n.second_mapper(), n, false /*fixing*/);
        n.set_non_fixing_mapper(n.second_mapper());
        self.open_inference_context(n);
    }

    /// True when the computation that made `n` has ended. Then the candidates,
    /// the priorities and the fixed inferences do not change any more, and an
    /// inferred type that is still missing is a fact.
    ///
    /// Always false without frames: a late read changes `n` as in Go.
    #[inline]
    pub(super) fn is_closed(&self, n: InferenceContextId) -> bool {
        self.has_frames() && n.time() == FINAL
    }

    // Go: checker/inference.go:1302 addIntraExpressionInferenceSite
    pub fn add_intra_expression_inference_site(
        &mut self,
        n: InferenceContextId,
        node: Node,
        t: TypeId,
    ) {
        self.changes_older(n.time());
        let site = IntraExpressionInferenceSite::alloc(&self.heap);
        site.set_node(node);
        site.set_t(t);
        let sites = n.intra_expression_inference_sites();
        n.set_intra_expression_inference_sites(sites.push(&self.heap, site));
    }

    // We collect intra-expression inference sites within object and array literals to handle cases where
    // inferred types flow between context sensitive element expressions. For example:
    //
    //	declare function foo<T>(arg: [(n: number) => T, (x: T) => void]): void;
    //	foo([_a => 0, n => n.toFixed()]);
    //
    // Above, both arrow functions in the tuple argument are context sensitive, thus both are omitted from the
    // pass that collects inferences from the non-context sensitive parts of the arguments. In the subsequent
    // pass where nothing is omitted, we need to commit to an inference for T in order to contextually type the
    // parameter in the second arrow function, but we want to first infer from the return type of the first
    // arrow function. This happens automatically when the arrow functions are discrete arguments (because we
    // infer from each argument before processing the next), but when the arrow functions are elements of an
    // object or array literal, we need to perform intra-expression inferences early.
    // Go: checker/inference.go:1319 inferFromIntraExpressionSites
    pub fn infer_from_intra_expression_sites(&mut self, n: InferenceContextId) {
        if n.intra_expression_inference_sites().is_empty() {
            return;
        }
        self.changes_older(n.time());
        for site in n.intra_expression_inference_sites() {
            let node = site.node();
            let contextual_type = if is_method_declaration(node) {
                self.get_contextual_type_for_object_literal_method(
                    node,
                    ContextFlags::NO_CONSTRAINTS,
                )
            } else {
                self.get_contextual_type(node, ContextFlags::NO_CONSTRAINTS)
            };
            if contextual_type.is_some() {
                self.infer_types(
                    n.inferences(),
                    site.t(),
                    contextual_type,
                    InferencePriority::NONE,
                    false,
                );
            }
        }
        n.set_intra_expression_inference_sites(List::NIL);
    }

    // Go: checker/inference.go:1334 getInferredType
    #[inline]
    pub fn get_inferred_type(&mut self, n: InferenceContextId, index: usize) -> TypeId {
        let inferred_type = self.get(n.inferences().get(index).inferred_type());
        if inferred_type.is_some() {
            return inferred_type;
        }
        self.compute_inferred_type(n, index)
    }

    /// The rest of `get_inferred_type`.
    #[inline(never)]
    fn compute_inferred_type(&mut self, n: InferenceContextId, index: usize) -> TypeId {
        let inference = n.inferences().get(index);
        if inference.type_parameter() == self.error_type {
            return inference.type_parameter();
        }
        let slot = inference.inferred_type();
        if self.is_closed(n) {
            let frame = self.begin_fact(slot);
            self.infer_type(n, index);
            let inferred_type = self.get(slot);
            return self.finish(frame, slot, inferred_type);
        }
        self.infer_type(n, index);
        slot.published()
    }

    /// Go `inference.inferredType = t` in `getInferredType`. The constraint of
    /// the type parameter can refer to the type before it is final.
    fn set_inferred_type(&mut self, n: InferenceContextId, inference: InferenceInfo, t: TypeId) {
        if self.is_closed(n) {
            self.set_unfinished(inference.inferred_type(), t);
        } else {
            self.changes_older(n.time());
            inference.inferred_type().init(t);
        }
    }

    /// The body of Go `getInferredType`: sets the inferred type.
    fn infer_type(&mut self, n: InferenceContextId, index: usize) {
        let inference = n.inferences().get(index);
        let type_parameter = inference.type_parameter();
        let mut inferred_type = TypeId::NIL;
        let mut fallback_type = TypeId::NIL;
        let signature = n.signature();
        if signature.is_some() {
            let mut inferred_covariant_type = TypeId::NIL;
            if !inference.candidates().is_empty() {
                inferred_covariant_type = self.get_covariant_inference(inference, signature);
            }
            let mut inferred_contravariant_type = TypeId::NIL;
            if !inference.contra_candidates().is_empty() {
                inferred_contravariant_type = self.get_contravariant_inference(inference);
            }
            if inferred_covariant_type.is_some() || inferred_contravariant_type.is_some() {
                // If we have both co- and contra-variant inferences, we prefer the co-variant inference if it is not 'never',
                // all co-variant inferences are assignable to it (i.e. it isn't one of a conflicting set of candidates), it is
                // assignable to some contra-variant inference, and no other type parameter is constrained to this type parameter
                // and has inferences that would conflict. Otherwise, we prefer the contra-variant inference.
                // Similarly ignore co-variant `any` inference when both are available as almost everything is assignable to it
                // and it would spoil the overall inference.
                let prefer_covariant_type = inferred_covariant_type.is_some()
                    && (inferred_contravariant_type.is_nil()
                        || !inferred_covariant_type
                            .flags()
                            .intersects(TypeFlags::NEVER | TypeFlags::ANY)
                            && inference
                                .contra_candidates()
                                .into_iter()
                                .any(|t| self.is_type_assignable_to(inferred_covariant_type, t))
                            && n.inferences().iter().all(|other| {
                                other != inference
                                    && self.get_constraint_of_type_parameter(other.type_parameter())
                                        != type_parameter
                                    || other.candidates().into_iter().all(|t| {
                                        self.is_type_assignable_to(t, inferred_covariant_type)
                                    })
                            }));
                if prefer_covariant_type {
                    inferred_type = inferred_covariant_type;
                    fallback_type = inferred_contravariant_type;
                } else {
                    inferred_type = inferred_contravariant_type;
                    fallback_type = inferred_covariant_type;
                }
            } else if n.flags().intersects(InferenceFlags::NO_DEFAULT) {
                // We use silentNeverType as the wildcard that signals no inferences.
                inferred_type = self.silent_never_type;
            } else {
                // Infer either the default or the empty object type when no inferences were
                // made. It is important to remember that in this case, inference still
                // succeeds, meaning there is no error for not having inference candidates. An
                // inference error only occurs when there are *conflicting* candidates, i.e.
                // candidates with no common supertype.
                let default_type = self.get_default_from_type_parameter(type_parameter);
                if default_type.is_some() {
                    // Instantiate the default type. Any forward reference to a type
                    // parameter should be instantiated to the empty object type.
                    let backreference_mapper = self.new_backreference_mapper(n, index);
                    let mapper =
                        self.merge_type_mappers(backreference_mapper, n.non_fixing_mapper());
                    inferred_type = self.instantiate_type(default_type, mapper);
                }
            }
        } else {
            inferred_type = self.get_type_from_inference(inference);
        }
        let t = if inferred_type.is_some() {
            inferred_type
        } else if n.flags().intersects(InferenceFlags::ANY_DEFAULT) {
            self.any_type
        } else {
            self.unknown_type
        };
        self.set_inferred_type(n, inference, t);
        let constraint = self.get_constraint_of_type_parameter(type_parameter);
        if constraint.is_some() {
            let instantiated_constraint = self.instantiate_type(constraint, n.non_fixing_mapper());
            // A pure return type inference is still filtered in a recursive call resolution, whose result can become the type of the enclosing declaration.
            // (ts#64530, Go N' inference.go:1393)
            if inferred_type.is_some()
                && (!n.flags().intersects(InferenceFlags::NO_CONSTRAINT_CHECKS)
                    || inference.priority() == InferencePriority::RETURN_TYPE)
            {
                let constraint_with_this =
                    self.get_type_with_this_argument(instantiated_constraint, inferred_type, false);
                if self.compare_types_in(n, inferred_type, constraint_with_this) == Ternary::FALSE {
                    let mut filtered_by_constraint = TypeId::NIL;
                    if inference.priority() == InferencePriority::RETURN_TYPE {
                        // If we have a pure return type inference, we may succeed by removing constituents of the inferred type
                        // that aren't assignable to the constraint type (pure return type inferences are speculation anyway).
                        filtered_by_constraint = self.map_type(
                            inferred_type,
                            &mut |c: &mut Checker, t: TypeId| -> TypeId {
                                if c.compare_types_in(n, t, constraint_with_this) != Ternary::FALSE
                                {
                                    t
                                } else {
                                    c.never_type
                                }
                            },
                        );
                    }
                    inferred_type = if filtered_by_constraint.is_some()
                        && !filtered_by_constraint.flags().intersects(TypeFlags::NEVER)
                    {
                        filtered_by_constraint
                    } else {
                        TypeId::NIL
                    };
                }
            }
            if inferred_type.is_nil() {
                // If the fallback type satisfies the constraint, we pick it. Otherwise, we pick the constraint.
                let fallback_satisfies = fallback_type.is_some() && {
                    let fallback_with_this = self.get_type_with_this_argument(
                        instantiated_constraint,
                        fallback_type,
                        false,
                    );
                    self.compare_types_in(n, fallback_type, fallback_with_this) != Ternary::FALSE
                };
                inferred_type = if fallback_satisfies {
                    fallback_type
                } else {
                    instantiated_constraint
                };
            }
            self.set_inferred_type(n, inference, inferred_type);
        }
        self.clear_active_mapper_caches();
    }

    /// Go `n.compareTypes(source, target, false /*reportErrors*/)`.
    fn compare_types_in(
        &mut self,
        n: InferenceContextId,
        source: TypeId,
        target: TypeId,
    ) -> Ternary {
        match n.compare_types() {
            // The comparison that made `n` has ended, and its relater can be
            // in use for another one, or in another thread.
            TypeComparer::Related { kind, .. } if self.is_closed(n) => {
                if self.is_type_related_to_kind(source, target, kind) {
                    Ternary::TRUE
                } else {
                    Ternary::FALSE
                }
            }
            compare_types => self.compare_types_by(compare_types, source, target, false),
        }
    }

    // Go: checker/inference.go:1424 getInferredTypes
    pub fn get_inferred_types(&mut self, n: InferenceContextId) -> Vec<TypeId> {
        (0..n.inferences().len())
            .map(|i| self.get_inferred_type(n, i))
            .collect()
    }

    /// `get_inferred_types` in a list that lives on the stack up to 4 types.
    /// PERF: for callers that only read the list.
    pub fn get_inferred_type_list(&mut self, n: InferenceContextId) -> SmallVec<[TypeId; 4]> {
        (0..n.inferences().len())
            .map(|i| self.get_inferred_type(n, i))
            .collect()
    }

    // Go: checker/inference.go:1432 getMapperFromContext
    pub fn get_mapper_from_context(&self, n: InferenceContextId) -> MapperId {
        if n.is_nil() {
            return MapperId::NIL;
        }
        n.mapper()
    }

    // Return a type mapper that combines the context's return mapper with a mapper that erases any additional type parameters
    // to their inferences at the time of creation.
    // Go: checker/inference.go:1441 createOuterReturnMapper
    pub fn create_outer_return_mapper(&mut self, context: InferenceContextId) -> MapperId {
        if context.outer_return_mapper().is_nil() {
            let cloned = self.clone_inference_context(context, InferenceFlags::NONE);
            let mut mapper = cloned.mapper();
            if context.return_mapper().is_some() {
                mapper = self.new_merged_type_mapper(context.return_mapper(), mapper);
            }
            self.changes_older(context.time());
            context.set_outer_return_mapper(mapper);
        }
        context.outer_return_mapper()
    }

    // Go: checker/inference.go:1452 getCovariantInference
    pub fn get_covariant_inference(
        &mut self,
        inference: InferenceInfo,
        signature: SignatureId,
    ) -> TypeId {
        let type_parameter = inference.type_parameter();
        // Extract all object and array literal types and replace them with a single widened and normalized type.
        let candidates = self.union_object_and_array_literal_candidates(&inference.candidates());
        // We widen inferred literal types if
        // all inferences were made to top-level occurrences of the type parameter, and
        // the type parameter has no constraint or its constraint includes no primitive or literal types, and
        // the type parameter was fixed during inference or does not occur at top-level in the return type.
        let primitive_constraint = self.has_primitive_constraint(type_parameter)
            || self.is_const_type_variable(type_parameter, 0);
        let widen_literal_types = !primitive_constraint
            && inference.top_level()
            && (inference.is_fixed()
                || !self.is_type_parameter_at_top_level_in_return_type(signature, type_parameter));
        // PERF: the candidate lists are temporaries, so they live on the
        // stack up to 8 types.
        let base_candidates: SmallVec<[TypeId; 8]> = if primitive_constraint {
            candidates
                .iter()
                .map(|&t| self.get_regular_type_of_literal_type(t))
                .collect()
        } else if widen_literal_types {
            candidates
                .iter()
                .map(|&t| self.get_widened_literal_type(t))
                .collect()
        } else {
            candidates
        };
        // If all inferences were made from a position that implies a combined result, infer a union type.
        // Otherwise, infer a common supertype.
        let unwidened_type = if inference
            .priority()
            .intersects(InferencePriority::PRIORITY_IMPLIES_COMBINATION)
        {
            self.get_union_type_ex(
                &base_candidates,
                UnionReduction::SUBTYPE,
                TypeAliasId::NIL,
                TypeId::NIL,
            )
        } else {
            self.get_common_supertype(&base_candidates)
        };
        self.get_widened_type(unwidened_type)
    }

    // Go: checker/inference.go:1481 getContravariantInference
    pub fn get_contravariant_inference(&mut self, inference: InferenceInfo) -> TypeId {
        if inference
            .priority()
            .intersects(InferencePriority::PRIORITY_IMPLIES_COMBINATION)
        {
            return self.get_intersection_type(&inference.contra_candidates());
        }
        self.get_common_subtype(&inference.contra_candidates())
    }

    // Go: checker/inference.go:1488 unionObjectAndArrayLiteralCandidates
    pub fn union_object_and_array_literal_candidates(
        &mut self,
        candidates: &[TypeId],
    ) -> SmallVec<[TypeId; 8]> {
        if candidates.len() > 1 {
            let object_literals: SmallVec<[TypeId; 8]> = candidates
                .iter()
                .copied()
                .filter(|&t| self.is_object_or_array_literal_type(t))
                .collect();
            if !object_literals.is_empty() {
                let literals_type = self.get_union_type_ex(
                    &object_literals,
                    UnionReduction::SUBTYPE,
                    TypeAliasId::NIL,
                    TypeId::NIL,
                );
                let mut non_literal_types: SmallVec<[TypeId; 8]> = candidates
                    .iter()
                    .copied()
                    .filter(|&t| !self.is_object_or_array_literal_type(t))
                    .collect();
                non_literal_types.push(literals_type);
                return non_literal_types;
            }
        }
        SmallVec::from_slice(candidates)
    }

    // Go: checker/inference.go:1500 hasPrimitiveConstraint
    pub fn has_primitive_constraint(&mut self, t: TypeId) -> bool {
        let mut constraint = self.get_constraint_of_type_parameter(t);
        if constraint.is_some() {
            if constraint.flags().intersects(TypeFlags::CONDITIONAL) {
                constraint = self.get_default_constraint_of_conditional_type(constraint);
            }
            return self.maybe_type_of_kind(
                constraint,
                TypeFlags::PRIMITIVE
                    | TypeFlags::INDEX
                    | TypeFlags::TEMPLATE_LITERAL
                    | TypeFlags::STRING_MAPPING,
            );
        }
        false
    }

    // Go: checker/inference.go:1511 isTypeParameterAtTopLevel
    pub fn is_type_parameter_at_top_level(&mut self, t: TypeId, tp: TypeId, depth: i32) -> bool {
        if t == tp {
            return true;
        }
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            for u in t.types() {
                if self.is_type_parameter_at_top_level(u, tp, depth) {
                    return true;
                }
            }
        }
        if depth < 3 && t.flags().intersects(TypeFlags::CONDITIONAL) {
            let true_type = self.get_true_type_from_conditional_type(t);
            if self.is_type_parameter_at_top_level(true_type, tp, depth + 1) {
                return true;
            }
            let false_type = self.get_false_type_from_conditional_type(t);
            if self.is_type_parameter_at_top_level(false_type, tp, depth + 1) {
                return true;
            }
        }
        false
    }

    // Go: checker/inference.go:1519 isTypeParameterAtTopLevelInReturnType
    pub fn is_type_parameter_at_top_level_in_return_type(
        &mut self,
        signature: SignatureId,
        type_parameter: TypeId,
    ) -> bool {
        let type_predicate = self.get_type_predicate_of_signature(signature);
        if type_predicate.is_some() {
            let pt = type_predicate.type_();
            return pt.is_some() && self.is_type_parameter_at_top_level(pt, type_parameter, 0);
        }
        let return_type = self.get_return_type_of_signature(signature);
        self.is_type_parameter_at_top_level(return_type, type_parameter, 0)
    }

    // Go: checker/inference.go:1527 getTypeFromInference
    pub fn get_type_from_inference(&mut self, inference: InferenceInfo) -> TypeId {
        if !inference.candidates().is_empty() {
            return self.get_union_type_ex(
                &inference.candidates(),
                UnionReduction::SUBTYPE,
                TypeAliasId::NIL,
                TypeId::NIL,
            );
        }
        if !inference.contra_candidates().is_empty() {
            return self.get_intersection_type(&inference.contra_candidates());
        }
        TypeId::NIL
    }

    // Go: checker/inference.go:1537 getInferenceInfoForType
    pub fn get_inference_info_for_type(&self, n: &InferenceState, t: TypeId) -> InferenceInfo {
        if t.flags().intersects(TypeFlags::TYPE_VARIABLE) {
            self.infer_memo.ask();
            let t = self.get_non_distributed_type_parameter(t);
            for inference in n.inferences.iter() {
                if t == inference.type_parameter() {
                    self.infer_memo.found.update(|found| found.wrapping_add(1));
                    return inference;
                }
            }
        }
        InferenceInfo::NIL
    }

    // Go: checker/inference.go:1549 getCommonSupertype
    pub fn get_common_supertype(&mut self, types: &[TypeId]) -> TypeId {
        if types.len() == 1 {
            return types[0];
        }
        // Remove nullable types from each of the candidates.
        let mut primary_types = types.to_vec();
        if self.strict_null_checks {
            primary_types = types
                .iter()
                .map(|&t| {
                    self.filter_type(t, &mut |c: &mut Checker, u: TypeId| {
                        !u.flags().intersects(TypeFlags::NULLABLE)
                    })
                })
                .collect();
        }
        // When the candidate types are all literal types with the same base type, return a union
        // of those literal types. Otherwise, return the leftmost type for which no type to the
        // right is a supertype.
        let supertype = if self.literal_types_with_same_base_type(&primary_types) {
            self.get_union_type(&primary_types)
        } else {
            self.get_single_common_supertype(&primary_types)
        };
        // Add any nullable types that occurred in the candidates back to the result.
        // PORT: Go `core.Same(primaryTypes, types)` is true exactly when
        // `core.SameMap` changed no element, so compare elements.
        if primary_types.as_slice() == types {
            return supertype;
        }
        let flags = self.get_combined_type_flags(types) & TypeFlags::NULLABLE;
        self.get_nullable_type(supertype, flags)
    }

    // Go: checker/inference.go:1576 getSingleCommonSupertype
    pub fn get_single_common_supertype(&mut self, types: &[TypeId]) -> TypeId {
        // First, find the leftmost type for which no type to the right is a strict supertype, and if that
        // type is a strict supertype of all other candidates, return it. Otherwise, return the leftmost type
        // for which no type to the right is a (regular) supertype.
        let candidate = self.find_leftmost_type(types, Checker::is_type_strict_subtype_of);
        let mut every = true;
        for &t in types {
            if !(t == candidate || self.is_type_strict_subtype_of(t, candidate)) {
                every = false;
                break;
            }
        }
        if every {
            return candidate;
        }
        self.find_leftmost_type(types, Checker::is_type_subtype_of)
    }

    // Go: checker/inference.go:1587 findLeftmostType
    pub fn find_leftmost_type(
        &mut self,
        types: &[TypeId],
        f: fn(&mut Checker, TypeId, TypeId) -> bool,
    ) -> TypeId {
        let mut candidate = TypeId::NIL;
        for &t in types {
            if candidate.is_nil() || f(self, candidate, t) {
                candidate = t;
            }
        }
        candidate
    }

    // Return the leftmost type for which no type to the right is a subtype.
    // Go: checker/inference.go:1598 getCommonSubtype
    pub fn get_common_subtype(&mut self, types: &[TypeId]) -> TypeId {
        let mut subtype = TypeId::NIL;
        for &t in types {
            if subtype.is_nil() || self.is_type_subtype_of(t, subtype) {
                subtype = t;
            }
        }
        subtype
    }

    // Go: checker/inference.go:1608 getCombinedTypeFlags
    pub fn get_combined_type_flags(&self, types: &[TypeId]) -> TypeFlags {
        let mut flags = TypeFlags::NONE;
        for &t in types {
            if t.flags().intersects(TypeFlags::UNION) {
                flags |= self.get_combined_type_flags(&t.types());
            } else {
                flags |= t.flags();
            }
        }
        flags
    }

    // Go: checker/inference.go:1620 literalTypesWithSameBaseType
    pub fn literal_types_with_same_base_type(&mut self, types: &[TypeId]) -> bool {
        let mut common_base_type = TypeId::NIL;
        for &t in types {
            if !t.flags().intersects(TypeFlags::NEVER) {
                let base_type = self.get_base_type_of_literal_type(t);
                if common_base_type.is_nil() {
                    common_base_type = base_type;
                }
                if base_type == t || base_type != common_base_type {
                    return false;
                }
            }
        }
        true
    }

    // Go: checker/inference.go:1636 isFromInferenceBlockedSource
    pub fn is_from_inference_blocked_source(&self, t: TypeId) -> bool {
        // PERF: the skip set is empty outside the language service, and then
        // no declaration is in it. The reads below have no side effects.
        if self.skip_direct_inference_nodes.is_empty() {
            return false;
        }
        let symbol = t.symbol();
        symbol.is_some()
            && symbol
                .declarations()
                .iter()
                .any(|&d| self.is_skip_direct_inference_node(d))
    }

    // Go: checker/inference.go:1640 isSkipDirectInferenceNode
    // PERF: each checked expression asks, and the set is empty outside the
    // language service.
    #[inline(always)]
    pub fn is_skip_direct_inference_node(&self, node: Node) -> bool {
        !self.skip_direct_inference_nodes.is_empty()
            && self.skip_direct_inference_nodes.contains(&node)
    }
}

// Go: checker/inference.go:1644 newInferenceInfo
/// PORT: fills `info`, which is a part of a list.
fn init_inference_info(info: InferenceInfo, type_parameter: TypeId) {
    info.set_type_parameter(type_parameter);
    info.set_priority(InferencePriority::MAX_VALUE);
    info.set_top_level(true);
    info.set_implied_arity(-1);
}

// Go: checker/inference.go:1648 cloneInferenceInfo
/// PORT: makes `to`, which is a part of a list, a clone of `from`.
pub(super) fn clone_inference_info(heap: &Bump, to: InferenceInfo, from: InferenceInfo) {
    to.set_type_parameter(from.type_parameter());
    for t in from.candidates() {
        to.add_candidate(heap, t, false);
    }
    for t in from.contra_candidates() {
        to.add_candidate(heap, t, true);
    }
    to.inferred_type().init(from.inferred_type().published());
    to.set_priority(from.priority());
    to.set_top_level(from.top_level());
    to.set_is_fixed(from.is_fixed());
    to.set_implied_arity(from.implied_arity());
}

// Go: checker/inference.go:1669 hasInferenceCandidates
pub fn has_inference_candidates(info: InferenceInfo) -> bool {
    !info.candidates().is_empty() || !info.contra_candidates().is_empty()
}

// Go: checker/inference.go:1673 hasInferenceCandidatesOrDefault
pub fn has_inference_candidates_or_default(info: InferenceInfo) -> bool {
    has_inference_candidates(info) || has_type_parameter_default(info.type_parameter())
}

// PORT: Go package function `hasTypeParameterDefault` in inference.go has the
// same name as the method `(*Checker).hasTypeParameterDefault`
// (checker.go:21847, `Checker::has_type_parameter_default`). It is a free
// function, so the two names do not collide.
// Go: checker/inference.go:1677 hasTypeParameterDefault
pub fn has_type_parameter_default(tp: TypeId) -> bool {
    tp.symbol()
        .declarations()
        .iter()
        .any(|&d| is_type_parameter_declaration(d) && d.default_type().is_some())
}

// Go: checker/inference.go:1688 hasOverlappingInferences
pub fn has_overlapping_inferences(a: Inferences, b: Inferences) -> bool {
    a.iter()
        .zip(b.iter())
        .any(|(a, b)| has_inference_candidates(a) && has_inference_candidates(b))
}

impl Checker {
    // Go: checker/inference.go:1661 clearCachedInferences
    /// Each change of a candidate, a priority or a fixed inference is here.
    #[inline]
    pub fn clear_cached_inferences(&mut self, inferences: Inferences) {
        self.changes_inferences(inferences);
        for inference in inferences.iter() {
            if !inference.is_fixed() {
                inference.inferred_type().init(TypeId::NIL);
            }
        }
    }

    /// See `changes_older`: another computation can have made `inferences`.
    #[inline]
    fn changes_inferences(&mut self, inferences: Inferences) {
        if self.has_frames() {
            self.changes_context(inferences.context());
        }
    }

    #[inline(never)]
    fn changes_context(&mut self, context: InferenceContextId) {
        if context.is_some() {
            self.changes_older(context.time());
        }
    }

    // Go: checker/inference.go:1697 mergeInferences
    // PORT: Go stores the same `*InferenceInfo` in both lists. The infos are
    // parts of their list, so this one gets a clone. The one caller of Go
    // drops the source list after the merge.
    pub fn merge_inferences(&mut self, target: Inferences, source: Inferences) {
        self.changes_inferences(target);
        for (target, source) in target.iter().zip(source.iter()) {
            if !has_inference_candidates(target) && has_inference_candidates(source) {
                clone_inference_info(&self.inference_heap, target, source);
            }
        }
    }
}
