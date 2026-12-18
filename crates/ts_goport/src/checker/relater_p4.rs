use crate::checker::failed_parts::{FailedPart, FailedParts};
#[cfg(debug_assertions)]
use crate::checker::recheck::Call;
use crate::prelude::*;

// Port of typescript-go `internal/checker/relater.go` lines 2796-3902.
//
// PORT: Go `*Relater` methods hold `r.c *Checker`. A Rust `Relater` cannot
// hold `&mut Checker`, and Go passes `r.isRelatedToWorker` as a stored
// `TypeComparer` (for example to `newInferenceContext`) that is called again
// while this relater is in use. So every `(r *Relater)` method is ported as
// an `impl Checker` method that takes the relater handle
// `r: &Rc<RefCell<Relater>>` as its first parameter (same snake name; Go has
// no Checker method with any of these names). `r.c.X` becomes `self.X`.
// Relater fields are read and written through short `r.borrow()` /
// `r.borrow_mut()` calls that never live across another call, so re-entrant
// use of the same relater is safe.

/// `is_type_subset_of_union` keeps the answer for a union source when its
/// searches make about this many comparisons or more. Shorter calls cost
/// about as much as a lookup, and the table stays small.
const UNION_SUBSET_MEMO_MIN: usize = 64;

/// Go `r.relation == rel` (pointer equality of `*Relation`).
fn relation_is(r: &Rc<RefCell<Relater>>, kind: RelationKind) -> bool {
    r.borrow().kind == kind
}

/// Go `a == b` on `*ErrorChain` values (pointer equality, nil == nil).
fn error_chain_eq(a: &Option<Rc<ErrorChain>>, b: &Option<Rc<ErrorChain>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

// relateVariances relates type arguments according to the given variances. The boolean result
// reports whether the returned Ternary is final; otherwise a structural comparison should follow.
// Go: checker/relater.go:3394 relateVariances
#[allow(clippy::too_many_arguments)]
fn relate_variances(
    c: &mut Checker,
    r: &Rc<RefCell<Relater>>,
    source_type_arguments: &[TypeId],
    target_type_arguments: &[TypeId],
    variances: &[VarianceFlags],
    intersection_state: IntersectionState,
    report_errors: bool,
    save_error_state: &ErrorState,
    variance_check_failed: &mut bool,
    original_error_chain: &mut Option<Rc<ErrorChain>>,
) -> (Ternary, bool) {
    let result = c.type_arguments_related_to(
        r,
        source_type_arguments,
        target_type_arguments,
        variances,
        report_errors,
        intersection_state,
    );
    if result != Ternary::FALSE {
        return (result, true);
    }
    if variances
        .iter()
        .any(|v| v.intersects(VarianceFlags::ALLOWS_STRUCTURAL_FALLBACK))
    {
        // If some type parameter was `Unmeasurable` or `Unreliable`, and we couldn't pass by assuming it was identical, then we
        // have to allow a structural fallback check
        // We elide the variance-based error elaborations, since those might not be too helpful, since we'll potentially
        // be assuming identity of the type parameter.
        *original_error_chain = None;
        c.restore_error_state(r, save_error_state.clone());
        return (Ternary::FALSE, false);
    }
    let allow_structural_fallback = c.has_covariant_void_argument(target_type_arguments, variances);
    *variance_check_failed = !allow_structural_fallback;
    // The type arguments did not relate appropriately, but it may be because we have no variance
    // information (in which case typeArgumentsRelatedTo defaulted to covariance for all type
    // arguments). It might also be the case that the target type has a 'void' type argument for
    // a covariant type parameter that is only used in return positions within the generic type
    // (in which case any type argument is permitted on the source side). In those cases we proceed
    // with a structural comparison. Otherwise, we know for certain the instantiations aren't
    // related and we can return here.
    if !variances.is_empty() && !allow_structural_fallback {
        // In some cases generic types that are covariant in regular type checking mode become
        // invariant in --strictFunctionTypes mode because one or more type parameters are used in
        // both co- and contravariant positions. In order to make it easier to diagnose *why* such
        // types are invariant, if any of the type parameters are invariant we reset the reported
        // errors and instead force a structural comparison (which will include elaborations that
        // reveal the reason).
        // We can switch on `reportErrors` here, since varianceCheckFailed guarantees we return `False`,
        // we can return `False` early here to skip calculating the structural error message we don't need.
        if *variance_check_failed
            && !(report_errors
                && variances
                    .iter()
                    .any(|v| (*v & VarianceFlags::VARIANCE_MASK) == VarianceFlags::INVARIANT))
        {
            return (Ternary::FALSE, true);
        }
        // We remember the original error information so we can restore it in case the structural
        // comparison unexpectedly succeeds. This can happen when the structural comparison result
        // is a Ternary.Maybe for example caused by the recursion depth limiter.
        *original_error_chain = r.borrow().error_chain.clone();
        c.restore_error_state(r, save_error_state.clone());
    }
    (Ternary::FALSE, false)
}

impl Checker {
    // Go: checker/relater.go:2909 getTypeOfPropertyInTypes
    // PERF (jsxname1): `name` is the property symbol's `Name`, so the
    // lookups compare name ids.
    pub fn get_type_of_property_in_types(&mut self, types: &[TypeId], name: Name) -> TypeId {
        let mut prop_types: Vec<TypeId> = Vec::new();
        for &t in types {
            prop_types.push(self.get_type_of_property_in_type(t, name));
        }
        self.get_union_type(&prop_types)
    }

    // Go: checker/relater.go:2917 getTypeOfPropertyInType
    pub fn get_type_of_property_in_type(&mut self, t: TypeId, name: Name) -> TypeId {
        let t = self.get_apparent_type(t);
        let prop = if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            self.get_property_of_union_or_intersection_type_key(t, TableKey::Name(name), false)
        } else {
            self.get_property_of_object_type_key(t, TableKey::Name(name))
        };
        if prop.is_some() {
            return self.get_type_of_symbol(prop);
        }
        let index_info = self.get_applicable_index_info_for_name(t, name.into());
        if index_info.is_some() {
            return index_info.value_type();
        }
        self.undefined_type
    }

    // Go: checker/relater.go:2935 shouldCheckAsExcessProperty
    pub fn should_check_as_excess_property(&self, prop: SymbolId, container: SymbolId) -> bool {
        let prop_decl = prop.value_declaration();
        let container_decl = container.value_declaration();
        prop_decl.is_some() && container_decl.is_some() && prop_decl.parent() == container_decl
    }

    // Go: checker/relater.go:2939 isIgnoredJsxProperty
    pub fn is_ignored_jsx_property(&self, source: TypeId, source_prop: SymbolId) -> bool {
        source
            .object_flags()
            .intersects(ObjectFlags::JSX_ATTRIBUTES)
            && is_hyphenated_jsx_name(&source_prop.name())
    }

    // Go: checker/relater.go:2943 isTypeSubsetOf
    pub fn is_type_subset_of(&mut self, source: TypeId, target: TypeId) -> bool {
        source == target
            || source.flags().intersects(TypeFlags::NEVER)
            || target.flags().intersects(TypeFlags::UNION)
                && self.is_type_subset_of_union(source, target)
    }

    // Go: checker/relater.go:2947 isTypeSubsetOfUnion
    // PERF (unionsub1): not in Go. When the searches of a union source are
    // long, the answer is kept in `union_subset_answers` and a repeat call
    // returns it. eslint-plugin-svelte makes 10,724 calls on 1,039 distinct
    // pairs, and the repeats made 16.2 M of the 19.7 M comparisons (sources
    // of 43,000 types searched in unions of 55,844). A repeat has Go's
    // answer and no effect: the member lists and the fields that
    // `compare_types` reads do not change after a type is made, so Go's
    // repeat makes the same comparisons with the same results, and the one
    // effect of a comparison (a lazy symbol id) came with the first call.
    // Go's only caller is `isTypeSubsetOf` (from flow.go and relater.go:2754);
    // `removeSubtypes` (checker.go:26937) does not call it.
    pub fn is_type_subset_of_union(&mut self, source: TypeId, target: TypeId) -> bool {
        if source.flags().intersects(TypeFlags::UNION) {
            let (sources, targets) = (source.types(), target.types());
            let (n, m) = (sources.len(), targets.len());
            // About the number of comparisons (n searches of log2(m) steps).
            let work = n * (usize::BITS - m.leading_zeros()) as usize;
            let keep = work >= UNION_SUBSET_MEMO_MIN;
            if keep && let Some(&answer) = self.union_subset_answers.get(&(source, target)) {
                return answer;
            }
            let answer = self.contains_types(&targets, &sources);
            if keep {
                self.union_subset_answers.insert((source, target), answer);
            }
            return answer;
        }
        if source.flags().intersects(TypeFlags::ENUM_LIKE)
            && self.get_base_type_of_enum_like_type(source) == target
        {
            return true;
        }
        self.contains_type(&target.types(), source)
    }

    // Go: checker/relater.go:2981 unionOrIntersectionRelatedTo
    pub fn union_or_intersection_related_to(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let mut source = source;
        // Note that these checks are specifically ordered to produce correct results. In particular,
        // we need to deconstruct unions before intersections (because unions are always at the top),
        // and we need to handle "each" relations before "some" relations for the same kind of type.
        if source.flags().intersects(TypeFlags::UNION) {
            if target.flags().intersects(TypeFlags::UNION) {
                // Intersections of union types are normalized into unions of intersection types, and such normalized
                // unions can get very large and expensive to relate. The following fast path checks if the source union
                // originated in an intersection. If so, and if that intersection contains the target type, then we know
                // the result to be true (for any two types A and B, A & B is related to both A and B).
                let source_origin = source.as_union_type().origin();
                if source_origin.is_some()
                    && source_origin.flags().intersects(TypeFlags::INTERSECTION)
                    && target.alias().is_some()
                    && source_origin.types().contains(&target)
                {
                    return Ternary::TRUE;
                }
                // Similarly, in unions of unions the we preserve the original list of unions. This original list is often
                // much shorter than the normalized result, so we scan it in the following fast path.
                let target_origin = target.as_union_type().origin();
                if target_origin.is_some()
                    && target_origin.flags().intersects(TypeFlags::UNION)
                    && source.alias().is_some()
                    && target_origin.types().contains(&source)
                {
                    return Ternary::TRUE;
                }
            }
            let source_is_primitive = source.flags().intersects(TypeFlags::PRIMITIVE);
            if relation_is(r, RelationKind::Comparable) {
                return self.some_type_related_to_type(
                    r,
                    source,
                    target,
                    report_errors && !source_is_primitive,
                    intersection_state,
                );
            }
            return self.each_type_related_to_type(
                r,
                source,
                target,
                report_errors && !source_is_primitive,
                intersection_state,
            );
        }
        if target.flags().intersects(TypeFlags::UNION) {
            let regular_source = self.get_regular_type_of_object_literal(source);
            let report = report_errors
                && !source.flags().intersects(TypeFlags::PRIMITIVE)
                && !target.flags().intersects(TypeFlags::PRIMITIVE);
            return self.type_related_to_some_type(
                r,
                regular_source,
                target,
                report,
                intersection_state,
            );
        }
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            return self.type_related_to_each_type(
                r,
                source,
                target,
                report_errors,
                IntersectionState::TARGET,
            );
        }
        // Source is an intersection. For the comparable relation, if the target is a primitive type we hoist the
        // constraints of all non-primitive types in the source into a new intersection. We do this because the
        // intersection may further constrain the constraints of the non-primitive types. For example, given a type
        // parameter 'T extends 1 | 2', the intersection 'T & 1' should be reduced to '1' such that it doesn't
        // appear to be comparable to '2'.
        if relation_is(r, RelationKind::Comparable)
            && target.flags().intersects(TypeFlags::PRIMITIVE)
        {
            // PORT: Go `core.SameMap` returns the original slice when no element
            // changes, and `core.Same` then compares slice identity. Element-wise
            // equality with the original list gives the same answer.
            let source_types = source.types();
            let mut constraints: Vec<TypeId> = Vec::with_capacity(source_types.len());
            for t in source_types {
                if t.flags().intersects(TypeFlags::INSTANTIABLE) {
                    let constraint = self.get_base_constraint_of_type(t);
                    if constraint.is_some() {
                        constraints.push(constraint);
                    } else {
                        constraints.push(self.unknown_type);
                    }
                } else {
                    constraints.push(t);
                }
            }
            if constraints[..] != source_types[..] {
                source = self.get_intersection_type(&constraints);
                if source.flags().intersects(TypeFlags::NEVER) {
                    return Ternary::FALSE;
                }
                if !source.flags().intersects(TypeFlags::INTERSECTION) {
                    let result = self.is_related_to(
                        r,
                        source,
                        target,
                        RecursionFlags::SOURCE,
                        false, /*reportErrors*/
                    );
                    if result != Ternary::FALSE {
                        return result;
                    }
                    return self.is_related_to(
                        r,
                        target,
                        source,
                        RecursionFlags::SOURCE,
                        false, /*reportErrors*/
                    );
                }
            }
        }
        // Check to see if any constituents of the intersection are immediately related to the target.
        // Don't report errors though. Elaborating on whether a source constituent is related to the target is
        // not actually useful and leads to some confusing error messages. Instead, we rely on the caller
        // checking whether the full intersection viewed as an object is related to the target.
        self.some_type_related_to_type(
            r,
            source,
            target,
            false, /*reportErrors*/
            IntersectionState::SOURCE,
        )
    }

    // Go: checker/relater.go:3050 someTypeRelatedToType
    pub fn some_type_related_to_type(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let source_types = source.types();
        if source.flags().intersects(TypeFlags::UNION) && self.contains_type(&source_types, target)
        {
            return Ternary::TRUE;
        }
        for (i, t) in source_types.into_iter().enumerate() {
            let related = self.is_related_to_ex(
                r,
                t,
                target,
                RecursionFlags::SOURCE,
                report_errors && i == source_types.len() - 1,
                None, /*headMessage*/
                intersection_state,
            );
            if related != Ternary::FALSE {
                return related;
            }
        }
        Ternary::FALSE
    }

    // Go: checker/relater.go:3064 eachTypeRelatedToType
    pub fn each_type_related_to_type(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let mut result = Ternary::TRUE;
        let source_types = source.types();
        // We strip `undefined` from the target if the `source` trivially doesn't contain it for our correspondence-checking fastpath
        // since `undefined` is frequently added by optionality and would otherwise spoil a potentially useful correspondence
        let stripped_target = self.get_undefined_stripped_target_if_needed(r, source, target);
        let mut stripped_types: List<TypeId> = List::NIL;
        if stripped_target.flags().intersects(TypeFlags::UNION) {
            stripped_types = stripped_target.types();
        }
        for (i, source_type) in source_types.into_iter().enumerate() {
            if stripped_target.flags().intersects(TypeFlags::UNION)
                && source_types.len() >= stripped_types.len()
                && source_types.len() % stripped_types.len() == 0
            {
                // many unions are mappings of one another; in such cases, simply comparing members at the same index can shortcut the comparison
                // such unions will have identical lengths, and their corresponding elements will match up. Another common scenario is where a large
                // union has a union of objects intersected with it. In such cases, if the input was, eg `("a" | "b" | "c") & (string | boolean | {} | {whatever})`,
                // the result will have the structure `"a" | "b" | "c" | "a" & {} | "b" & {} | "c" & {} | "a" & {whatever} | "b" & {whatever} | "c" & {whatever}`
                // - the resulting union has a length which is a multiple of the original union, and the elements correspond modulo the length of the original union
                let related = self.is_related_to_ex(
                    r,
                    source_type,
                    stripped_types[i % stripped_types.len()],
                    RecursionFlags::BOTH,
                    false, /*reportErrors*/
                    None,  /*headMessage*/
                    intersection_state,
                );
                if related != Ternary::FALSE {
                    result &= related;
                    continue;
                }
            }
            let related = self.is_related_to_ex(
                r,
                source_type,
                target,
                RecursionFlags::SOURCE,
                report_errors,
                None, /*headMessage*/
                intersection_state,
            );
            if related == Ternary::FALSE {
                return Ternary::FALSE;
            }
            result &= related;
        }
        result
    }

    // Go: checker/relater.go:3096 getUndefinedStrippedTargetIfNeeded
    pub fn get_undefined_stripped_target_if_needed(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
    ) -> TypeId {
        if source.flags().intersects(TypeFlags::UNION)
            && target.flags().intersects(TypeFlags::UNION)
            && !source.types()[0].flags().intersects(TypeFlags::UNDEFINED)
            && target.types()[0].flags().intersects(TypeFlags::UNDEFINED)
        {
            return self.extract_types_of_kind(target, !TypeFlags::UNDEFINED);
        }
        target
    }

    /// Is the distributive constraint of `source` related to `target`? This job
    /// takes `source` as having none (`is_restrictive_in_job`). None: that takes
    /// too long.
    fn is_constraint_related(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
    ) -> Option<bool> {
        let is_union = target.flags().intersects(TypeFlags::UNION);
        if is_union && self.job_order.unrelated.contains(&(source, target)) {
            return Some(false);
        }
        let most = match is_union {
            true => shared_rules::WORK_OF_UNION,
            false => shared_rules::WORK_OF_ONE,
        };
        let is_related = self.find_for_others(most, |c| {
            let constraint = c.get_distributive_constraint(source);
            let recursion = RecursionFlags::SOURCE;
            constraint.is_some()
                && c.is_related_to(r, constraint, target, recursion, false) != Ternary::FALSE
        });
        if is_union && is_related == Some(false) {
            self.job_order.unrelated.insert((source, target));
        }
        is_related
    }

    // Go: checker/relater.go:3103 typeRelatedToSomeType
    pub fn type_related_to_some_type(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let target_types = target.types();
        if target.flags().intersects(TypeFlags::UNION) {
            if self.contains_type(&target_types, source) {
                return Ternary::TRUE;
            }
            let source_flags = source.flags();
            if !relation_is(r, RelationKind::Comparable)
                && target
                    .object_flags()
                    .intersects(ObjectFlags::PRIMITIVE_UNION)
                && !source_flags.intersects(TypeFlags::ENUM_LITERAL)
                && (source_flags.intersects(
                    TypeFlags::STRING_LITERAL
                        | TypeFlags::BOOLEAN_LITERAL
                        | TypeFlags::BIG_INT_LITERAL,
                ) || (relation_is(r, RelationKind::Subtype)
                    || relation_is(r, RelationKind::StrictSubtype))
                    && source_flags.intersects(TypeFlags::NUMBER_LITERAL))
            {
                // When relating a literal type to a union of primitive types, we know the relation is false unless
                // the union contains the base primitive type or the literal type in one of its fresh/regular forms.
                // We exclude numeric literals for non-subtype relations because numeric literals are assignable to
                // numeric enum literals with the same value. Similarly, we exclude enum literal types because
                // identically named enum types are related (see isEnumTypeRelatedTo). We exclude the comparable
                // relation in entirety because it needs to be checked in both directions.
                let literal = source.as_literal_type();
                let alternate_form = if source == literal.regular_type() {
                    literal.fresh_type().plain()
                } else {
                    literal.regular_type()
                };
                let primitive = if source_flags.intersects(TypeFlags::STRING_LITERAL) {
                    self.string_type
                } else if source_flags.intersects(TypeFlags::NUMBER_LITERAL) {
                    self.number_type
                } else if source_flags.intersects(TypeFlags::BIG_INT_LITERAL) {
                    self.bigint_type
                } else {
                    TypeId::NIL
                };
                if primitive.is_some() && self.contains_type(&target_types, primitive)
                    || alternate_form.is_some() && self.contains_type(&target_types, alternate_form)
                {
                    return Ternary::TRUE;
                }
                return Ternary::FALSE;
            }
            let match_ = self.get_matching_union_constituent_for_type(target, source);
            if match_.is_some() {
                let related = self.is_related_to_ex(
                    r,
                    source,
                    match_,
                    RecursionFlags::TARGET,
                    false, /*reportErrors*/
                    None,  /*headMessage*/
                    intersection_state,
                );
                if related != Ternary::FALSE {
                    return related;
                }
            }
        }
        // PERF: one question for all members: the last 6 types of a chain of
        // conditional types against 261 nodes of babel took 1.3% of playwright.
        let asks_all = target_types.len() > 1
            && source.flags().intersects(TypeFlags::CONDITIONAL)
            && self.is_restrictive_in_job(source)
            && self.is_constraint_related(r, source, target) == Some(false);
        let outer = asks_all.then(|| {
            let mut rb = r.borrow_mut();
            let level = rb.target_stack.len();
            std::mem::replace(&mut rb.unrelated_source, (source, level))
        });
        let mut related = Ternary::FALSE;
        for t in target_types {
            related = self.is_related_to_ex(
                r,
                source,
                t,
                RecursionFlags::TARGET,
                false, /*reportErrors*/
                None,  /*headMessage*/
                intersection_state,
            );
            if related != Ternary::FALSE {
                break;
            }
        }
        if let Some(outer) = outer {
            r.borrow_mut().unrelated_source = outer;
        }
        if related != Ternary::FALSE {
            return related;
        }
        if report_errors {
            // Elaborate only if we can find a best matching type in the target union
            let best_matching_type = self.get_best_matching_type(
                source,
                target,
                &mut |c: &mut Checker, s: TypeId, t: TypeId| c.is_related_to_simple(r, s, t),
            );
            if best_matching_type.is_some() {
                self.is_related_to_ex(
                    r,
                    source,
                    best_matching_type,
                    RecursionFlags::TARGET,
                    true, /*reportErrors*/
                    None, /*headMessage*/
                    intersection_state,
                );
            }
        }
        Ternary::FALSE
    }

    // Go: checker/relater.go:3162 typeRelatedToEachType
    pub fn type_related_to_each_type(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let mut result = Ternary::TRUE;
        for target_type in target.types() {
            let related = self.is_related_to_ex(
                r,
                source,
                target_type,
                RecursionFlags::TARGET,
                report_errors,
                None, /*headMessage*/
                intersection_state,
            );
            if related == Ternary::FALSE {
                return Ternary::FALSE;
            }
            result &= related;
        }
        result
    }

    // Go: checker/relater.go:3175 eachTypeRelatedToSomeType
    pub fn each_type_related_to_some_type(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
    ) -> Ternary {
        let mut result = Ternary::TRUE;
        for source_type in source.types() {
            let related = self.type_related_to_some_type(
                r,
                source_type,
                target,
                false, /*reportErrors*/
                IntersectionState::NONE,
            );
            if related == Ternary::FALSE {
                return Ternary::FALSE;
            }
            result &= related;
        }
        result
    }

    // Determine if possibly recursive types are related. First, check if the result is already available in the global cache.
    // Second, check if we have already started a comparison of the given two types in which case we assume the result to be true.
    // Third, check if both types are part of deeply nested chains of generic type instantiations and if so assume the types are
    // equal and infinitely expanding. Fourth, if we have reached a depth of 100 nested comparisons, assume we have runaway recursion
    // and issue an error. Otherwise, actually compare the structure of the two types.
    // Go: checker/relater.go:3193 recursiveTypeRelatedTo
    pub fn recursive_type_related_to(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
        recursion_flags: RecursionFlags,
    ) -> Ternary {
        // PORT: perf. One borrow of `r` for `overflow` and the relation.
        let (overflow, kind) = {
            let rb = r.borrow();
            (rb.overflow, rb.kind)
        };
        if overflow {
            // Note that stack depth overflows can cause _any_ relation involving structured types to become false, so it is
            // important to have well-defined behavior even in cases that shouldn't normally occur.
            return Ternary::FALSE;
        }
        let is_identity = kind == RelationKind::Identity;
        let (id, constrained) = self.get_relation_key(
            source,
            target,
            intersection_state,
            is_identity,
            false, /*ignoreConstraints*/
        );
        let mut entry = self.related(kind, id);
        if entry != RelationComparisonResult::NONE
            && !self.variance_stack.is_empty()
            && self.has_frames()
            && self.is_too_early(kind, id, source, target)
        {
            entry = RelationComparisonResult::NONE;
        }
        let failed_part = |parts, is_by_others| {
            FailedPart::new(recursion_flags, source, target, parts, is_by_others)
        };
        let mut parts = FailedParts::NIL;
        let mut is_by_others = false;
        if entry == RelationComparisonResult::NONE && self.has_frames() {
            entry = self.related_in_run(&mut r.borrow_mut(), id);
            if entry == RelationComparisonResult::NONE && kind == RelationKind::Assignable {
                entry = self.result_in_table(source, target, intersection_state);
            }
        } else if entry.intersects(RelationComparisonResult::FAILED)
            && !report_errors
            && self.shared_rules.failures
        {
            let mut rb = r.borrow_mut();
            if rb.began_unknown(&id) && self.relation_of(kind).borrow().is_of_other(id) {
                // Another job was faster. Go still compares them, so they are related for
                // now. Else this job makes failures of the types around them that Go does
                // not have, and an error gets another reason.
                entry = RelationComparisonResult::NONE;
            } else if rb.has_levels() || rb.error_node.is_some() || rb.knows_deep_failure {
                let private = || self.get_private(Related(kind, id));
                is_by_others = (self.relation_of(kind).borrow()).is_by_others(id, private);
                parts = self.parts_of_failure(kind, id, entry);
                entry = self.known_failure(&mut rb, id, entry, failed_part(parts, is_by_others));
            }
        }
        let open_reads = self.reads_in_test();
        if entry != RelationComparisonResult::NONE {
            if open_reads.is_some() {
                self.note_known_in_test(id);
            }
            if report_errors
                && entry.intersects(RelationComparisonResult::FAILED)
                && !entry.intersects(RelationComparisonResult::OVERFLOW)
            {
                // We are elaborating errors and the cached result is a failure not due to a comparison overflow,
                // so we will do the comparison again to generate an error message.
                // The failure stays: Go answers with it when the comparison
                // asks for the same types without a report.
            } else {
                // Another thread can have compared them. Go counts what it
                // compares itself.
                if self.has_frames() {
                    let mut rb = r.borrow_mut();
                    if rb.relation_count <= 0 {
                        self.end_comparisons(&mut rb);
                    }
                    rb.relation_count -= 1;
                    if entry.intersects(RelationComparisonResult::FAILED) && rb.has_levels() {
                        let part = failed_part(parts, is_by_others);
                        self.failed_at(&mut rb, entry.failure_depth(), part);
                    }
                    drop(rb);
                    self.note_ask_of_known(source, target);
                }
                self.reliability_flags |= entry
                    & (RelationComparisonResult::REPORTS_UNMEASURABLE
                        | RelationComparisonResult::REPORTS_UNRELIABLE);
                if report_errors && entry.intersects(RelationComparisonResult::OVERFLOW) {
                    let source_string = self.type_to_string_exported(source);
                    let target_string = self.type_to_string_exported(target);
                    self.report_error(
                        r,
                        diag::Excessive_complexity_comparing_types_0_and_1,
                        args![source_string, target_string],
                    );
                }
                if entry.intersects(RelationComparisonResult::SUCCEEDED) {
                    return Ternary::TRUE;
                }
                return Ternary::FALSE;
            }
        }
        {
            // PORT: perf. One borrow of `r` for both tests.
            let mut rb = r.borrow_mut();
            if rb.relation_count <= 0 {
                rb.overflow = true;
                self.end_comparisons(&mut rb);
                return Ternary::FALSE;
            }
            // If source and target are already being compared, consider them related with assumptions
            // PORT: perf. A linear scan while the stack is small (see
            // `Relater::maybe_key_time`).
            if let Some(time) = rb.maybe_key_time(&id) {
                self.depends_on(time);
                return Ternary::MAYBE;
            }
        }
        // A constrained key indicates that we have type references that reference constrained
        // type parameters. For such keys we also check against the key we would have gotten if all type parameters
        // were unconstrained.
        if constrained {
            let (broadest_equivalent_id, _) = self.get_relation_key(
                source,
                target,
                intersection_state,
                is_identity,
                true, /*ignoreConstraints*/
            );
            if let Some(time) = r.borrow().maybe_key_time(&broadest_equivalent_id) {
                self.depends_on(time);
                return Ternary::MAYBE;
            }
        }
        if self.has_frames() && self.count_work(1) {
            return Ternary::FALSE;
        }
        #[cfg(debug_assertions)]
        if intersection_state == IntersectionState::NONE {
            self.note_call(Related(kind, id), Call::Related(source, target, kind));
        }
        // The variances of a type inside of it can compare the same types with
        // a new stack.
        let frame = self.begin_fact(Related(kind, id));
        if self.has_frames() {
            self.read_single_base(source);
            self.read_single_base(target);
        }
        // PORT: one borrow for the stack pushes. The borrow is held across
        // isDeeplyNestedType, which cannot reach `r` (it is not in the
        // relater pool while in use).
        let (
            maybe_start,
            save_expanding_flags,
            expanding_flags,
            questions,
            save_failures,
            open_end,
        ) = {
            let mut guard = r.borrow_mut();
            // Reborrow so the stack and its ids can be borrowed apart.
            let rb = &mut *guard;
            if rb.source_stack.len() == 100 || rb.target_stack.len() == 100 {
                // We stop relating if we reach 100 levels of nesting. This is a backstop to catch infinite recursion
                // that wasn't caught by isDeeplyNestedType. It will also stop relating types that truly are over 100
                // levels deep, but those are exceedingly rare.
                if !rb.fails_test() {
                    self.reach_silent_limit();
                }
                self.end(frame);
                return Ternary::MAYBE;
            }
            if let Some(low) = rb.low_of_target.take() {
                self.depends_on(low);
            }
            let maybe_start = rb.maybe_keys.len() as i32;
            rb.push_maybe_key(id, self.now(), entry == RelationComparisonResult::NONE);
            let save_expanding_flags = rb.expanding_flags;
            let mut new_flags = ExpandingFlags::NONE;
            let save_failures = (
                std::mem::take(&mut rb.deepest_failure),
                rb.failed_parts.len(),
            );
            if recursion_flags.intersects(RecursionFlags::SOURCE) {
                rb.source_stack.push(source);
                if !rb.expanding_flags.intersects(ExpandingFlags::SOURCE) {
                    let is_nested = self.is_deeply_nested_relater_type(
                        source,
                        &rb.source_stack,
                        &mut rb.source_ids,
                        3,
                    );
                    let nested = self.nested(
                        rb.expanding_flags,
                        ExpandingFlags::SOURCE,
                        &rb.source_stack,
                        3,
                        is_nested,
                    );
                    new_flags |= nested;
                    rb.expanding_flags |= nested.answer(&rb.doubt, true);
                }
            }
            if recursion_flags.intersects(RecursionFlags::TARGET) {
                rb.target_stack.push(target);
                if !rb.expanding_flags.intersects(ExpandingFlags::TARGET) {
                    let is_nested = self.is_deeply_nested_relater_type(
                        target,
                        &rb.target_stack,
                        &mut rb.target_ids,
                        3,
                    );
                    let nested = self.nested(
                        rb.expanding_flags,
                        ExpandingFlags::TARGET,
                        &rb.target_stack,
                        3,
                        is_nested,
                    );
                    new_flags |= nested;
                    rb.expanding_flags |= nested.answer(&rb.doubt, true);
                }
            }
            let open_end = rb.begin_open_end(new_flags);
            (
                maybe_start,
                save_expanding_flags,
                rb.expanding_flags,
                rb.questions,
                save_failures,
                open_end,
            )
        };
        let save_reliability_flags = self.reliability_flags;
        self.reliability_flags = RelationComparisonResult::NONE;
        // Go `defer tr.Push(...)()` in the else branch: the event ends when
        // the function returns.
        let mut _trace: Option<crate::tracing::Pop> = None;
        let mut result = if expanding_flags.contains(ExpandingFlags::BOTH) {
            if r.borrow_mut().is_cut_a_sign(expanding_flags) {
                self.first_decides();
            }
            if let Some(tr) = self.tracer {
                let (depth, target_depth) = {
                    let rb = r.borrow();
                    (rb.source_stack.len(), rb.target_stack.len())
                };
                tr.instant(
                    crate::tracing::Phase::CheckTypes,
                    "recursiveTypeRelatedTo_DepthLimit",
                    vec![
                        ("sourceId", source.into()),
                        ("targetId", target.into()),
                        ("depth", depth.into()),
                        ("targetDepth", target_depth.into()),
                    ],
                );
            }
            self.depends_on(r.borrow().maybe_keys[0].1);
            self.note_open_read();
            Ternary::MAYBE
        } else {
            _trace = self.tracer.map(|tr| {
                tr.push(
                    crate::tracing::Phase::CheckTypes,
                    "structuredTypeRelatedTo",
                    vec![("sourceId", source.into()), ("targetId", target.into())],
                    false,
                )
            });
            self.structured_type_related_to(r, source, target, report_errors, intersection_state)
        };
        let is_open_end = open_end.is_some();
        if let Some(end) = open_end {
            let mut rb = r.borrow_mut();
            result = rb.finish_open_end(end, result, maybe_start as usize);
            self.depends_on(rb.maybe_keys[0].1);
            if rb.relates_more() {
                self.reliability_flags = RelationComparisonResult::NONE;
            }
        }
        let propagating_variance_flags = self.reliability_flags;
        self.reliability_flags |= save_reliability_flags;
        let (at_depth_zero, deepest_failure) = {
            let mut guard = r.borrow_mut();
            let rb = &mut *guard;
            if recursion_flags.intersects(RecursionFlags::SOURCE) {
                rb.source_stack.pop();
                rb.source_ids.truncate(rb.source_stack.len());
            }
            if recursion_flags.intersects(RecursionFlags::TARGET) {
                rb.target_stack.pop();
                rb.target_ids.truncate(rb.target_stack.len());
            }
            rb.expanding_flags = save_expanding_flags;
            if result != Ternary::FALSE {
                rb.failed_parts.truncate(save_failures.1);
            }
            // Go does not look into types that are nested too deep: the result
            // is `Maybe` with no flags. Else it can be another one. It is also
            // open for all types below them, which Go does not compare then.
            // PERF: without a store a doubt can cost a second check of the
            // program, so there only `False` is one (vscode: 2.8 to 1.0 s).
            if expanding_flags.0 > ExpandingFlags::BOTH.0
                && (result == Ternary::FALSE
                    || is_open_end
                    || self.has_frames()
                        && (expanding_flags.contains(ExpandingFlags::BOTH)
                            || propagating_variance_flags != RelationComparisonResult::NONE))
                && expanding_flags.has_question()
            {
                self.open_question(rb, expanding_flags);
            }
            (
                rb.source_stack.is_empty() && rb.target_stack.is_empty(),
                std::mem::replace(&mut rb.deepest_failure, save_failures.0),
            )
        };
        if result != Ternary::FALSE {
            if result == Ternary::TRUE || at_depth_zero {
                if result == Ternary::TRUE || result == Ternary::MAYBE {
                    // If result is definitely true, record all maybe keys as having succeeded. Also, record Ternary.Maybe
                    // results as having succeeded once we reach depth 0, but never record Ternary.Unknown results.
                    let flags = propagating_variance_flags;
                    self.reset_maybe_stack(r, maybe_start, flags, Some(questions));
                } else {
                    self.reset_maybe_stack(r, maybe_start, propagating_variance_flags, None);
                }
            }
            // Note: it's intentional that we don't reset in the else case;
            // we leave them on the stack such that when we hit depth zero
            // above, we can report all of them as successful.
        } else {
            // A false result goes straight into global cache (when something is false under
            // assumptions it will also be false without assumptions)
            let mut failed = RelationComparisonResult::FAILED | propagating_variance_flags;
            let mut rb = r.borrow_mut();
            if self.has_frames() {
                let level = rb.source_stack.len().max(rb.target_stack.len());
                let depth = deepest_failure.saturating_sub(level).clamp(1, 100);
                let mut parts = FailedParts::NIL;
                if depth > 1 {
                    parts = self.pack_failed_parts(&rb.failed_parts[save_failures.1..]);
                }
                let below = &rb.failed_parts[save_failures.1..];
                is_by_others = below.iter().any(|part| part.is_by_others);
                rb.failed_parts.truncate(save_failures.1);
                if level > 0 {
                    self.failed_at(&mut rb, depth, failed_part(parts, is_by_others));
                }
                // The two runs of a doubt compare their results.
                if rb.doubt_since(questions).is_none() {
                    failed = failed.with_failure(depth, is_by_others);
                    if depth > 1 {
                        let relation = self.relation_of(kind).borrow();
                        relation.keep_failed_parts(&self.heap, id, parts);
                    }
                }
            }
            if !(report_errors && self.has_frames()) {
                let doubt = rb.doubt_since(questions);
                self.keep_relation(doubt, kind, id, failed);
            } else if entry == RelationComparisonResult::NONE {
                // A comparison that reports errors can look at more and get
                // more flags. In a store they must not depend on who was the
                // first, so only this job knows the failure.
                match rb.doubt_since(questions) {
                    Some(doubt) => doubt.keep_for_job(id, failed),
                    None => self.set_for_job(Related(kind, id), failed),
                }
            }
            rb.relation_count -= 1;
            drop(rb);
            self.reset_maybe_stack(r, maybe_start, propagating_variance_flags, None);
        }
        if let Some(open_reads) = open_reads
            && kind == RelationKind::Assignable
        {
            self.note_compared(source, target, intersection_state, id, open_reads);
        }
        self.end(frame);
        result
    }

    /// Go asks for the base types of both types before it compares them
    /// (`get_single_base_for_non_augmenting_subtype`), and not when it knows the
    /// result (`is_type_related_to`). So a circle in them is lost for who knows
    /// the result, and then the result is only for this job. See also
    /// `is_weak_target`.
    #[inline]
    fn read_single_base(&mut self, t: TypeId) {
        if t.object_flags().intersects(ObjectFlags::REFERENCE)
            && t.target()
                .object_flags()
                .intersects(ObjectFlags::CLASS_OR_INTERFACE)
            && self
                .get(t.target().as_interface_type().resolved_base_types())
                .is_nil()
        {
            // They are in work. A value that all can see says nothing.
            let _ = self.get(CachedType(CachedTypeKey {
                kind: CachedTypeKind::EQUIVALENT_BASE_TYPE,
                type_id: t,
            }));
        }
    }

    /// In a store: the types on top of the stacks of `rb` are not related, and
    /// the reason is `depth` levels below them. They are `part`.
    ///
    /// Go stops at level 100 and says "maybe". When it has compared the types
    /// before, it knows the failure and does not get there. So a limit decides
    /// also when only the levels of a known failure would go over it.
    #[inline]
    fn failed_at(&self, rb: &mut Relater, depth: usize, part: FailedPart) {
        rb.failed_parts.push(part);
        let level = rb.source_stack.len().max(rb.target_stack.len()) + depth.max(1);
        rb.deepest_failure = rb.deepest_failure.max(level);
        if level > 100 && !rb.fails_test() {
            self.reach_silent_limit();
        }
    }

    // Go: checker/relater.go:3300 resetMaybeStack
    #[inline(always)]
    pub fn reset_maybe_stack(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        maybe_start: i32,
        propagating_variance_flags: RelationComparisonResult,
        mark_all_as_succeeded: Option<u32>,
    ) {
        let mut guard = r.borrow_mut();
        // Reborrow so the fields can be borrowed apart.
        let rb = &mut *guard;
        let maybe_start = maybe_start as usize;
        if let Some(questions) = mark_all_as_succeeded {
            for i in maybe_start..rb.maybe_keys.len() {
                let key = rb.maybe_keys[i].0;
                let succeeded = RelationComparisonResult::SUCCEEDED | propagating_variance_flags;
                let kind = rb.kind;
                self.keep_relation(rb.doubt_since(questions), kind, key, succeeded);
                rb.relation_count -= 1;
            }
        } else if rb.maybe_keys.len() > maybe_start + 1 {
            // The relation gets no result for the pairs above the first one.
            self.managed_memo.note_other();
        }
        // PORT: perf. The set deletes happen here, in one step when the
        // stack becomes small (see `Relater::truncate_maybe_keys`).
        rb.truncate_maybe_keys(maybe_start);
    }

    // Go: checker/relater.go:3311 getErrorState
    // PERF: both fields are shared (`RelatedInfo`), so the state and each
    // copy of it copy two pointers, as Go copies a chain pointer and a slice
    // header. Before, each state copied and dropped a `Vec<Diagnostic>`.
    #[inline]
    pub fn get_error_state(&self, r: &Rc<RefCell<Relater>>) -> ErrorState {
        let rb = r.borrow();
        ErrorState {
            error_chain: rb.error_chain.clone(),
            related_info: rb.related_info.clone(),
        }
    }

    // Go: checker/relater.go:3318 restoreErrorState
    // PORT: Go passes `errorState` by value. Callers that reuse a saved state
    // pass a clone.
    pub fn restore_error_state(&mut self, r: &Rc<RefCell<Relater>>, e: ErrorState) {
        let mut rb = r.borrow_mut();
        rb.error_chain = e.error_chain;
        rb.related_info = e.related_info;
    }

    // Go: checker/relater.go:3323 structuredTypeRelatedTo
    pub fn structured_type_related_to(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let save_error_state = self.get_error_state(r);
        let mut result = self.structured_type_related_to_worker(
            r,
            source,
            target,
            report_errors,
            intersection_state,
        );
        if !relation_is(r, RelationKind::Identity) {
            // The combined constraint of an intersection type is the intersection of the constraints of
            // the constituents. When an intersection type contains instantiable types with union type
            // constraints, there are situations where we need to examine the combined constraint. One is
            // when the target is a union type. Another is when the intersection contains types belonging
            // to one of the disjoint domains. For example, given type variables T and U, each with the
            // constraint 'string | number', the combined constraint of 'T & U' is 'string | number' and
            // we need to check this constraint against a union on the target side. Also, given a type
            // variable V constrained to 'string | number', 'V & number' has a combined constraint of
            // 'string & number | number & number' which reduces to just 'number'.
            // This also handles type parameters, as a type parameter with a union constraint compared against a union
            // needs to have its constraint hoisted into an intersection with said type parameter, this way
            // the type param can be compared with itself in the target (with the influence of its constraint to match other parts)
            // For example, if `T extends 1 | 2` and `U extends 2 | 3` and we compare `T & U` to `T & U & (1 | 2 | 3)`
            let source_flags = source.flags();
            let target_flags = target.flags();
            if result == Ternary::FALSE
                && (source_flags.intersects(TypeFlags::INTERSECTION)
                    || source_flags.intersects(TypeFlags::TYPE_PARAMETER)
                        && target_flags.intersects(TypeFlags::UNION))
            {
                let source_types: &[TypeId] = if source_flags.intersects(TypeFlags::INTERSECTION) {
                    &source.types()
                } else {
                    &[source]
                };
                let constraint = self.get_effective_constraint_of_intersection(
                    source_types,
                    target_flags.intersects(TypeFlags::UNION),
                );
                if constraint.is_some()
                    && self.every_type(constraint, &mut |_c: &mut Checker, c: TypeId| c != source)
                {
                    // TODO: Stack errors so we get a pyramid for the "normal" comparison above, _and_ a second for this
                    result = self.is_related_to_ex(
                        r,
                        constraint,
                        target,
                        RecursionFlags::SOURCE,
                        false, /*reportErrors*/
                        None,  /*headMessage*/
                        intersection_state,
                    );
                }
            }
            // When the target is an intersection we need an extra property check in order to detect nested excess
            // properties and nested weak types. The following are motivating examples that all should be errors, but
            // aren't without this extra property check:
            //
            //   let obj: { a: { x: string } } & { c: number } = { a: { x: 'hello', y: 2 }, c: 5 };  // Nested excess property
            //
            //   declare let wrong: { a: { y: string } };
            //   let weak: { a?: { x?: number } } & { c?: string } = wrong;  // Nested weak object type
            //
            if result != Ternary::FALSE
                && !intersection_state.intersects(IntersectionState::TARGET)
                && target_flags.intersects(TypeFlags::INTERSECTION)
                && !self.is_generic_object_type(target)
                && source_flags.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
            {
                result &= self.properties_related_to(
                    r,
                    source,
                    target,
                    report_errors,
                    &FxHashSet::default(), /*excludedProperties*/
                    false,                 /*optionalsOnly*/
                    IntersectionState::NONE,
                );
                if result != Ternary::FALSE
                    && self.is_object_literal_type(source)
                    && source.object_flags().intersects(ObjectFlags::FRESH_LITERAL)
                {
                    result &= self.index_signatures_related_to(
                        r,
                        source,
                        target,
                        false, /*sourceIsPrimitive*/
                        report_errors,
                        IntersectionState::NONE,
                    );
                }
            // When the source is an intersection we need an extra check of any optional properties in the target to
            // detect possible mismatched property types. For example:
            //
            //   function foo<T extends object>(x: { a?: string }, y: T & { a: boolean }) {
            //     x = y;  // Mismatched property in source intersection
            //   }
            //
            } else if result != Ternary::FALSE
                && self.is_non_generic_object_type(target)
                && !self.is_array_or_tuple_type(target)
                && self.is_source_intersection_needing_extra_check(r, source, target)
            {
                result &= self.properties_related_to(
                    r,
                    source,
                    target,
                    report_errors,
                    &FxHashSet::default(), /*excludedProperties*/
                    true,                  /*optionalsOnly*/
                    intersection_state,
                );
            }
        }
        if result != Ternary::FALSE {
            self.restore_error_state(r, save_error_state);
        }
        result
    }

    // Go: checker/relater.go:3385 isSourceIntersectionNeedingExtraCheck
    pub fn is_source_intersection_needing_extra_check(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
    ) -> bool {
        if !source.flags().intersects(TypeFlags::INTERSECTION) {
            return false;
        }
        let apparent = self.get_apparent_type(source);
        apparent.flags().intersects(TypeFlags::STRUCTURED_TYPE)
            && !source.types().iter().any(|&t| {
                t == target
                    || t.object_flags()
                        .intersects(ObjectFlags::NON_INFERRABLE_TYPE)
            })
    }

    // Go: checker/relater.go:3437 structuredTypeRelatedToWorker
    pub fn structured_type_related_to_worker(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        report_errors: bool,
        intersection_state: IntersectionState,
    ) -> Ternary {
        let mut source = source;
        let mut result;
        let mut variance_check_failed = false;
        let mut original_error_chain: Option<Rc<ErrorChain>> = None;
        let save_error_state = self.get_error_state(r);
        let is_identity = relation_is(r, RelationKind::Identity);
        let source_flags = source.flags();
        let target_flags = target.flags();
        if is_identity {
            // We've already checked that source.flags and target.flags are identical
            if source_flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
                let mut result = self.each_type_related_to_some_type(r, source, target);
                if result != Ternary::FALSE {
                    result &= self.each_type_related_to_some_type(r, target, source);
                }
                return result;
            } else if source_flags.intersects(TypeFlags::INDEX) {
                return self.is_related_to(
                    r,
                    source.target(),
                    target.target(),
                    RecursionFlags::BOTH,
                    false, /*reportErrors*/
                );
            } else if source_flags.intersects(TypeFlags::INDEXED_ACCESS) {
                let (s, t) = (
                    source.as_indexed_access_type(),
                    target.as_indexed_access_type(),
                );
                result = self.is_related_to(
                    r,
                    s.object_type(),
                    t.object_type(),
                    RecursionFlags::BOTH,
                    false, /*reportErrors*/
                );
                if result != Ternary::FALSE {
                    result &= self.is_related_to(
                        r,
                        s.index_type(),
                        t.index_type(),
                        RecursionFlags::BOTH,
                        false, /*reportErrors*/
                    );
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            } else if source_flags.intersects(TypeFlags::CONDITIONAL) {
                let is_distributive = |t: TypeId| t.as_conditional_type().root().is_distributive();
                if is_distributive(source) == is_distributive(target) {
                    let source = self.get_non_distributed_conditional_type(source);
                    let target = self.get_non_distributed_conditional_type(target);
                    let (s, t) = (source.as_conditional_type(), target.as_conditional_type());
                    result = self.is_related_to(
                        r,
                        s.check_type(),
                        t.check_type(),
                        RecursionFlags::BOTH,
                        false, /*reportErrors*/
                    );
                    if result != Ternary::FALSE {
                        result &= self.is_related_to(
                            r,
                            s.extends_type(),
                            t.extends_type(),
                            RecursionFlags::BOTH,
                            false, /*reportErrors*/
                        );
                        if result != Ternary::FALSE {
                            let s_true = self.get_true_type_from_conditional_type(source);
                            let t_true = self.get_true_type_from_conditional_type(target);
                            result &= self.is_related_to(
                                r,
                                s_true,
                                t_true,
                                RecursionFlags::BOTH,
                                false, /*reportErrors*/
                            );
                            if result != Ternary::FALSE {
                                let s_false = self.get_false_type_from_conditional_type(source);
                                let t_false = self.get_false_type_from_conditional_type(target);
                                result &= self.is_related_to(
                                    r,
                                    s_false,
                                    t_false,
                                    RecursionFlags::BOTH,
                                    false, /*reportErrors*/
                                );
                                if result != Ternary::FALSE {
                                    return result;
                                }
                            }
                        }
                    }
                }
            } else if source_flags.intersects(TypeFlags::SUBSTITUTION) {
                let (s, t) = (source.as_substitution_type(), target.as_substitution_type());
                result = self.is_related_to(
                    r,
                    s.base_type(),
                    t.base_type(),
                    RecursionFlags::BOTH,
                    false, /*reportErrors*/
                );
                if result != Ternary::FALSE {
                    result &= self.is_related_to(
                        r,
                        s.constraint(),
                        t.constraint(),
                        RecursionFlags::BOTH,
                        false, /*reportErrors*/
                    );
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            } else if source_flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
                let (s, t) = (
                    source.as_template_literal_type(),
                    target.as_template_literal_type(),
                );
                if *s.texts() == *t.texts() {
                    result = Ternary::TRUE;
                    for (i, source_type) in s.types().into_iter().enumerate() {
                        let target_type = t.types()[i];
                        result &= self.is_related_to(
                            r,
                            source_type,
                            target_type,
                            RecursionFlags::BOTH,
                            false, /*reportErrors*/
                        );
                        if result == Ternary::FALSE {
                            return result;
                        }
                    }
                    return result;
                }
            } else if source_flags.intersects(TypeFlags::STRING_MAPPING) {
                if source.symbol() == target.symbol() {
                    return self.is_related_to(
                        r,
                        source.as_string_mapping_type().target(),
                        target.as_string_mapping_type().target(),
                        RecursionFlags::BOTH,
                        false, /*reportErrors*/
                    );
                }
            }
            if !source_flags.intersects(TypeFlags::OBJECT) {
                return Ternary::FALSE;
            }
        } else if source_flags.intersects(TypeFlags::UNION_OR_INTERSECTION)
            || target_flags.intersects(TypeFlags::UNION_OR_INTERSECTION)
        {
            result = self.union_or_intersection_related_to(
                r,
                source,
                target,
                report_errors,
                intersection_state,
            );
            if result != Ternary::FALSE {
                return result;
            }
            // The ordered decomposition above doesn't handle all cases. Specifically, we also need to handle:
            // Source is instantiable (e.g. source has union or intersection constraint).
            // Source is an object, target is a union (e.g. { a, b: boolean } <=> { a, b: true } | { a, b: false }).
            // Source is an intersection, target is an object (e.g. { a } & { b } <=> { a, b }).
            // Source is an intersection, target is a union (e.g. { a } & { b: boolean } <=> { a, b: true } | { a, b: false }).
            // Source is an intersection, target instantiable (e.g. string & { tag } <=> T["a"] constrained to string & { tag }).
            if !(source_flags.intersects(TypeFlags::INSTANTIABLE)
                || source_flags.intersects(TypeFlags::OBJECT)
                    && target_flags.intersects(TypeFlags::UNION)
                || source_flags.intersects(TypeFlags::INTERSECTION)
                    && target_flags
                        .intersects(TypeFlags::OBJECT | TypeFlags::UNION | TypeFlags::INSTANTIABLE))
            {
                return Ternary::FALSE;
            }
        }
        // We limit alias variance probing to only object and conditional types since their alias behavior
        // is more predictable than other, interned types, which may or may not have an alias depending on
        // the order in which things were checked.
        let source_alias = source.alias();
        let target_alias = target.alias();
        if source_flags.intersects(TypeFlags::OBJECT | TypeFlags::CONDITIONAL)
            && source_alias.is_some()
            && !source_alias.type_arguments().is_empty()
            && target_alias.is_some()
            && source_alias.symbol() == target_alias.symbol()
            && !self.is_marker_pair(source, target, true)
        {
            self.read_alias(source);
            self.read_alias(target);
            let variances = self.get_alias_variances(source_alias.symbol());
            if variances.is_empty() {
                return Ternary::UNKNOWN;
            }
            let links = self.find_type_alias_links(source_alias.symbol());
            let params = self.get(links.type_parameters());
            let min_params = self.get_min_type_argument_count(&params);
            let node_is_in_js_file = is_in_js_file(source_alias.symbol().value_declaration());
            let source_types = self.fill_missing_type_arguments(
                &source_alias.type_arguments(),
                &params,
                min_params,
                node_is_in_js_file,
            );
            let target_types = self.fill_missing_type_arguments(
                &target_alias.type_arguments(),
                &params,
                min_params,
                node_is_in_js_file,
            );
            let (variance_result, ok) = relate_variances(
                self,
                r,
                &source_types,
                &target_types,
                &variances,
                intersection_state,
                report_errors,
                &save_error_state,
                &mut variance_check_failed,
                &mut original_error_chain,
            );
            if ok {
                return variance_result;
            }
        }
        // For a generic type T and a type U that is assignable to T, [...U] is assignable to T, U is assignable to readonly [...T],
        // and U is assignable to [...T] when U is constrained to a mutable array or tuple type.
        if self.is_single_element_generic_tuple_type(source)
            && !source.target_tuple_type().readonly()
        {
            let first = self.get_type_arguments(source)[0];
            result = self.is_related_to(
                r,
                first,
                target,
                RecursionFlags::SOURCE,
                false, /*reportErrors*/
            );
            if result != Ternary::FALSE {
                return result;
            }
        }
        if self.is_single_element_generic_tuple_type(target) && {
            let readonly = target.target_tuple_type().readonly();
            readonly || {
                let base = self.get_base_constraint_or_type(source);
                self.is_mutable_array_or_tuple(base)
            }
        } {
            let first = self.get_type_arguments(target)[0];
            result = self.is_related_to(
                r,
                source,
                first,
                RecursionFlags::TARGET,
                false, /*reportErrors*/
            );
            if result != Ternary::FALSE {
                return result;
            }
        }
        if target_flags.intersects(TypeFlags::TYPE_PARAMETER) {
            // A source type { [P in Q]: X } is related to a target type T if keyof T is related to Q and X is related to T[Q].
            if source.object_flags().intersects(ObjectFlags::MAPPED)
                && source.as_mapped_type().declaration().name_type().is_nil()
                && {
                    let index_type = self.get_index_type(target);
                    let constraint_type = self.get_constraint_type_from_mapped_type(source);
                    self.is_related_to(r, index_type, constraint_type, RecursionFlags::BOTH, false)
                        != Ternary::FALSE
                }
            {
                if !self
                    .get_mapped_type_modifiers(source)
                    .intersects(MappedTypeModifiers::INCLUDE_OPTIONAL)
                {
                    let template_type = self.get_template_type_from_mapped_type(source);
                    let type_parameter = self.get_type_parameter_from_mapped_type(source);
                    let indexed_access_type = self.get_indexed_access_type(target, type_parameter);
                    result = self.is_related_to(
                        r,
                        template_type,
                        indexed_access_type,
                        RecursionFlags::BOTH,
                        report_errors,
                    );
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            }
            if relation_is(r, RelationKind::Comparable)
                && source_flags.intersects(TypeFlags::TYPE_PARAMETER)
            {
                // This is a carve-out in comparability to essentially forbid comparing a type parameter with another type parameter
                // unless one extends the other. (Remember: comparability is mostly bidirectional!)
                let constraint = self.get_constraint_of_type_parameter(source);
                if constraint.is_some()
                    && self.some_type(constraint, &mut |_c: &mut Checker, t: TypeId| {
                        t.flags().intersects(TypeFlags::TYPE_PARAMETER)
                    })
                {
                    return self.is_related_to(
                        r,
                        constraint,
                        target,
                        RecursionFlags::SOURCE,
                        false, /*reportErrors*/
                    );
                }
                return Ternary::FALSE;
            }
        } else if target_flags.intersects(TypeFlags::INDEXED_ACCESS) {
            if source_flags.intersects(TypeFlags::INDEXED_ACCESS) {
                // Relate components directly before falling back to constraint relationships
                // A type S[K] is related to a type T[J] if S is related to T and K is related to J.
                let (s, t) = (
                    source.as_indexed_access_type(),
                    target.as_indexed_access_type(),
                );
                result = self.is_related_to(
                    r,
                    s.object_type(),
                    t.object_type(),
                    RecursionFlags::BOTH,
                    report_errors,
                );
                if result != Ternary::FALSE {
                    result &= self.is_related_to(
                        r,
                        s.index_type(),
                        t.index_type(),
                        RecursionFlags::BOTH,
                        report_errors,
                    );
                }
                if result != Ternary::FALSE {
                    return result;
                }
                if report_errors {
                    original_error_chain = r.borrow().error_chain.clone();
                }
            }
            // A type S is related to a type T[K] if S is related to C, where C is the base
            // constraint of T[K] for writing.
            if relation_is(r, RelationKind::Assignable) || relation_is(r, RelationKind::Comparable)
            {
                let object_type = target.as_indexed_access_type().object_type();
                let index_type = target.as_indexed_access_type().index_type();
                let base_object_type = self.get_base_constraint_or_type(object_type);
                let base_index_type = self.get_base_constraint_or_type(index_type);
                if !self.is_generic_object_type(base_object_type)
                    && !self.is_generic_index_type(base_index_type)
                {
                    let access_flags = AccessFlags::WRITING
                        | if base_object_type != object_type {
                            AccessFlags::NO_INDEX_SIGNATURES
                        } else {
                            AccessFlags::NONE
                        };
                    let constraint = self.get_indexed_access_type_or_undefined(
                        base_object_type,
                        base_index_type,
                        access_flags,
                        Node::NIL,
                        TypeAliasId::NIL,
                    );
                    if constraint.is_some() {
                        if report_errors && original_error_chain.is_some() {
                            // create a new chain for the constraint error
                            self.restore_error_state(r, save_error_state.clone());
                        }
                        result = self.is_related_to_ex(
                            r,
                            source,
                            constraint,
                            RecursionFlags::TARGET,
                            report_errors,
                            None, /*headMessage*/
                            intersection_state,
                        );
                        if result != Ternary::FALSE {
                            return result;
                        }
                        // prefer the shorter chain of the constraint comparison chain, and the direct comparison chain
                        let current_chain = r.borrow().error_chain.clone();
                        if report_errors
                            && original_error_chain.is_some()
                            && current_chain.is_some()
                        {
                            if chain_depth(&original_error_chain) <= chain_depth(&current_chain) {
                                r.borrow_mut().error_chain = original_error_chain.clone();
                            }
                        }
                    }
                }
            }
            if report_errors {
                original_error_chain = None;
            }
        } else if target_flags.intersects(TypeFlags::INDEX) {
            let target_type = target.as_index_type().target();
            // A keyof S is related to a keyof T if T is related to S.
            if source_flags.intersects(TypeFlags::INDEX) {
                result = self.is_related_to(
                    r,
                    target_type,
                    source.as_index_type().target(),
                    RecursionFlags::BOTH,
                    false, /*reportErrors*/
                );
                if result != Ternary::FALSE {
                    return result;
                }
            }
            if self.is_tuple_type(target_type) {
                // An index type can have a tuple type target when the tuple type contains variadic elements.
                // Check if the source is related to the known keys of the tuple type.
                let known_keys = self.get_known_keys_of_tuple_type(target_type);
                result = self.is_related_to(
                    r,
                    source,
                    known_keys,
                    RecursionFlags::TARGET,
                    report_errors,
                );
                if result != Ternary::FALSE {
                    return result;
                }
            } else {
                // A type S is assignable to keyof T if S is assignable to keyof C, where C is the
                // simplified form of T or, if T doesn't simplify, the constraint of T.
                let constraint = self.get_simplified_type_or_constraint(target_type);
                if constraint.is_some() {
                    // We require Ternary.True here such that circular constraints don't cause
                    // false positives. For example, given 'T extends { [K in keyof T]: string }',
                    // 'keyof T' has itself as its constraint and produces a Ternary.Maybe when
                    // related to other types.
                    let index_type = self.get_index_type_ex(
                        constraint,
                        target.as_index_type().index_flags() | IndexFlags::NO_REDUCIBLE_CHECK,
                    );
                    if self.is_related_to(
                        r,
                        source,
                        index_type,
                        RecursionFlags::TARGET,
                        report_errors,
                    ) == Ternary::TRUE
                    {
                        return Ternary::TRUE;
                    }
                } else if self.is_generic_mapped_type(target_type) {
                    // generic mapped types that don't simplify or have a constraint still have a very simple set of keys we can compare against
                    // - their nameType or constraintType.
                    // In many ways, this comparison is a deferred version of what `getIndexTypeForMappedType` does to actually resolve the keys for _non_-generic types
                    let name_type = self.get_name_type_from_mapped_type(target_type);
                    let constraint_type = self.get_constraint_type_from_mapped_type(target_type);
                    let target_keys;
                    if name_type.is_some()
                        && self.is_mapped_type_with_keyof_constraint_declaration(target_type)
                    {
                        // we need to get the apparent mappings and union them with the generic mappings, since some properties may be
                        // missing from the `constraintType` which will otherwise be mapped in the object
                        let mapped_keys =
                            self.get_apparent_mapped_type_keys(name_type, target_type);
                        // We still need to include the non-apparent (and thus still generic) keys in the target side of the comparison (in case they're in the source side)
                        target_keys = self.get_union_type(&[mapped_keys, name_type]);
                    } else if name_type.is_some() {
                        target_keys = name_type;
                    } else {
                        target_keys = constraint_type;
                    }
                    if self.is_related_to(
                        r,
                        source,
                        target_keys,
                        RecursionFlags::TARGET,
                        report_errors,
                    ) == Ternary::TRUE
                    {
                        return Ternary::TRUE;
                    }
                }
            }
        } else if target_flags.intersects(TypeFlags::CONDITIONAL) {
            // If we reach 10 levels of nesting for the same conditional type, assume it is an infinitely expanding recursive
            // conditional type and bail out with a Ternary.Maybe result.
            // PORT: read under a borrow of `r`; nothing reached from
            // isDeeplyNestedType can use `r`. The borrow is mutable because
            // the check can fill the stack's recursion ids.
            let nested = {
                let mut guard = r.borrow_mut();
                let rb = &mut *guard;
                self.is_deeply_nested_relater_type(target, &rb.target_stack, &mut rb.target_ids, 10)
                    && {
                        let flags = self.nested_conditional(&rb.target_stack);
                        self.ends_expansion(rb, flags)
                    }
            };
            if nested {
                self.depends_on(r.borrow().maybe_keys[0].1);
                return Ternary::MAYBE;
            }
            let c = target.as_conditional_type();
            // We check for a relationship to a conditional type target only when the conditional type has no
            // 'infer' positions, is not distributive or is distributive but doesn't reference the check type
            // parameter in either of the result types, and the source isn't an instantiation of the same
            // conditional type (as happens when computing variance).
            // PORT: Go `inferTypeParameters == nil`; an empty list stands for nil.
            if c.root().infer_type_parameters().is_empty()
                && !self.is_distribution_dependent(c.root())
                && !(source_flags.intersects(TypeFlags::CONDITIONAL)
                    && source.as_conditional_type().root() == c.root())
            {
                // Check if the conditional is always true or always false but still deferred for distribution purposes.
                let permissive_check = self.get_permissive_instantiation(c.check_type());
                let permissive_extends = self.get_permissive_instantiation(c.extends_type());
                let skip_true = !self.is_type_assignable_to(permissive_check, permissive_extends);
                let skip_false = !skip_true && {
                    let restrictive_check = self.get_restrictive_instantiation(c.check_type());
                    let restrictive_extends = self.get_restrictive_instantiation(c.extends_type());
                    self.is_type_assignable_to(restrictive_check, restrictive_extends)
                };
                // TODO: Find a nice way to include potential conditional type breakdowns in error output, if they seem good (they usually don't)
                if skip_true {
                    result = Ternary::TRUE;
                } else {
                    let true_type = self.get_true_type_from_conditional_type(target);
                    result = self.is_related_to_ex(
                        r,
                        source,
                        true_type,
                        RecursionFlags::TARGET,
                        false, /*reportErrors*/
                        None,  /*headMessage*/
                        intersection_state,
                    );
                }
                if result != Ternary::FALSE {
                    if skip_false {
                        result &= Ternary::TRUE;
                    } else {
                        let false_type = self.get_false_type_from_conditional_type(target);
                        result &= self.is_related_to_ex(
                            r,
                            source,
                            false_type,
                            RecursionFlags::TARGET,
                            false, /*reportErrors*/
                            None,  /*headMessage*/
                            intersection_state,
                        );
                    }
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            }
        } else if target_flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
            if source_flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
                if relation_is(r, RelationKind::Comparable) {
                    if self.template_literal_types_definitely_unrelated(source, target) {
                        return Ternary::FALSE;
                    }
                    return Ternary::TRUE;
                }
                // Report unreliable variance for type variables referenced in template literal type placeholders.
                // For example, `foo-${number}` is related to `foo-${string}` even though number isn't related to string.
                let report_unreliable_mapper = self.report_unreliable_mapper;
                self.instantiate_type(source, report_unreliable_mapper);
            }
            // PERF (perffu1): most pairs fail Go's first test, which makes no
            // type, so it comes first.
            let compare_types = r.borrow().comparer(IntersectionState::NONE);
            if !self.template_literal_match_fails_early(source, target)
                && self.is_type_matched_by_template_literal_type(source, target, compare_types)
            {
                return Ternary::TRUE;
            }
        } else if target_flags.intersects(TypeFlags::STRING_MAPPING) {
            if !source_flags.intersects(TypeFlags::STRING_MAPPING) {
                if self.is_member_of_string_mapping(source, target) {
                    return Ternary::TRUE;
                }
            }
        } else if self.is_generic_mapped_type(target) && !relation_is(r, RelationKind::Identity) {
            // Check if source type `S` is related to target type `{ [P in Q]: T }` or `{ [P in Q as R]: T}`.
            let keys_remapped = target.as_mapped_type().declaration().name_type().is_some();
            let template_type = self.get_template_type_from_mapped_type(target);
            let modifiers = self.get_mapped_type_modifiers(target);
            if !modifiers.intersects(MappedTypeModifiers::EXCLUDE_OPTIONAL) {
                // If the mapped type has shape `{ [P in Q]: T[P] }`,
                // source `S` is related to target if `T` = `S`, i.e. `S` is related to `{ [P in Q]: S[P] }`.
                if !keys_remapped
                    && template_type.flags().intersects(TypeFlags::INDEXED_ACCESS)
                    && template_type.as_indexed_access_type().object_type() == source
                    && template_type.as_indexed_access_type().index_type()
                        == self.get_type_parameter_from_mapped_type(target)
                {
                    return Ternary::TRUE;
                }
                if !self.is_generic_mapped_type(source) {
                    // If target has shape `{ [P in Q as R]: T}`, then its keys have type `R`.
                    // If target has shape `{ [P in Q]: T }`, then its keys have type `Q`.
                    let target_keys = if keys_remapped {
                        self.get_name_type_from_mapped_type(target)
                    } else {
                        self.get_constraint_type_from_mapped_type(target)
                    };
                    // Type of the keys of source type `S`, i.e. `keyof S`.
                    let source_keys =
                        self.get_index_type_ex(source, IndexFlags::NO_INDEX_SIGNATURES);
                    let include_optional =
                        modifiers.intersects(MappedTypeModifiers::INCLUDE_OPTIONAL);
                    let filtered_by_applicability = if include_optional {
                        self.intersect_types(target_keys, source_keys)
                    } else {
                        TypeId::NIL
                    };
                    // A source type `S` is related to a target type `{ [P in Q]: T }` if `Q` is related to `keyof S` and `S[Q]` is related to `T`.
                    // A source type `S` is related to a target type `{ [P in Q as R]: T }` if `R` is related to `keyof S` and `S[R]` is related to `T.
                    // A source type `S` is related to a target type `{ [P in Q]?: T }` if some constituent `Q'` of `Q` is related to `keyof S` and `S[Q']` is related to `T`.
                    // A source type `S` is related to a target type `{ [P in Q as R]?: T }` if some constituent `R'` of `R` is related to `keyof S` and `S[R']` is related to `T`.
                    if include_optional
                        && !filtered_by_applicability
                            .flags()
                            .intersects(TypeFlags::NEVER)
                        || !include_optional
                            && self.is_related_to(
                                r,
                                target_keys,
                                source_keys,
                                RecursionFlags::BOTH,
                                false,
                            ) != Ternary::FALSE
                    {
                        let template_type = self.get_template_type_from_mapped_type(target);
                        let type_parameter = self.get_type_parameter_from_mapped_type(target);
                        // Fastpath: When the template type has the form `Obj[P]` where `P` is the mapped type parameter, directly compare source `S` with `Obj`
                        // to avoid creating the (potentially very large) number of new intermediate types made by manufacturing `S[P]`.
                        let non_null_component =
                            self.extract_types_of_kind(template_type, !TypeFlags::NULLABLE);
                        if !keys_remapped
                            && non_null_component
                                .flags()
                                .intersects(TypeFlags::INDEXED_ACCESS)
                            && non_null_component.as_indexed_access_type().index_type()
                                == type_parameter
                        {
                            result = self.is_related_to(
                                r,
                                source,
                                non_null_component.as_indexed_access_type().object_type(),
                                RecursionFlags::TARGET,
                                report_errors,
                            );
                            if result != Ternary::FALSE {
                                return result;
                            }
                        } else {
                            // We need to compare the type of a property on the source type `S` to the type of the same property on the target type,
                            // so we need to construct an indexing type representing a property, and then use indexing type to index the source type for comparison.
                            // If the target type has shape `{ [P in Q]: T }`, then a property of the target has type `P`.
                            // If the target type has shape `{ [P in Q]?: T }`, then a property of the target has type `P`,
                            // but the property is optional, so we only want to compare properties `P` that are common between `keyof S` and `Q`.
                            // If the target type has shape `{ [P in Q as R]: T }`, then a property of the target has type `R`.
                            // If the target type has shape `{ [P in Q as R]?: T }`, then a property of the target has type `R`,
                            // but the property is optional, so we only want to compare properties `R` that are common between `keyof S` and `R`.
                            let mut indexing_type = type_parameter;
                            if keys_remapped {
                                indexing_type = if filtered_by_applicability.is_some() {
                                    filtered_by_applicability
                                } else {
                                    target_keys
                                };
                            } else if filtered_by_applicability.is_some() {
                                indexing_type = self.get_intersection_type(&[
                                    filtered_by_applicability,
                                    type_parameter,
                                ]);
                            }
                            let indexed_access_type =
                                self.get_indexed_access_type(source, indexing_type);
                            // Compare `S[indexingType]` to `T`, where `T` is the type of a property of the target type.
                            result = self.is_related_to(
                                r,
                                indexed_access_type,
                                template_type,
                                RecursionFlags::BOTH,
                                report_errors,
                            );
                            if result != Ternary::FALSE {
                                return result;
                            }
                        }
                    }
                    original_error_chain = r.borrow().error_chain.clone();
                    self.restore_error_state(r, save_error_state.clone());
                }
            }
        }
        if source_flags.intersects(TypeFlags::TYPE_VARIABLE) {
            // IndexedAccess comparisons are handled above in the `target.flags&TypeFlagsIndexedAccess` branch
            if !source_flags.intersects(TypeFlags::INDEXED_ACCESS)
                || !target_flags.intersects(TypeFlags::INDEXED_ACCESS)
            {
                let mut constraint = self.get_constraint_of_type(source);
                if constraint.is_nil() {
                    constraint = self.unknown_type;
                }
                // hi-speed no-this-instantiation check (less accurate, but avoids costly `this`-instantiation when the constraint will suffice), see #28231 for report on why this is needed
                result = self.is_related_to_ex(
                    r,
                    constraint,
                    target,
                    RecursionFlags::SOURCE,
                    false, /*reportErrors*/
                    None,  /*headMessage*/
                    intersection_state,
                );
                if result != Ternary::FALSE {
                    return result;
                }
                let constraint_with_this = self.get_type_with_this_argument(
                    constraint, source, false, /*needApparentType*/
                );
                result = self.is_related_to_ex(
                    r,
                    constraint_with_this,
                    target,
                    RecursionFlags::SOURCE,
                    report_errors
                        && constraint != self.unknown_type
                        && !(target_flags & source_flags).intersects(TypeFlags::TYPE_PARAMETER),
                    None, /*headMessage*/
                    intersection_state,
                );
                if result != Ternary::FALSE {
                    return result;
                }
                if self.is_mapped_type_generic_indexed_access(source) {
                    // For an indexed access type { [P in K]: E}[X], above we have already explored an instantiation of E with X
                    // substituted for P. We also want to explore type { [P in K]: E }[C], where C is the constraint of X.
                    let index_constraint =
                        self.get_constraint_of_type(source.as_indexed_access_type().index_type());
                    if index_constraint.is_some() {
                        let indexed = self.get_indexed_access_type(
                            source.as_indexed_access_type().object_type(),
                            index_constraint,
                        );
                        result = self.is_related_to(
                            r,
                            indexed,
                            target,
                            RecursionFlags::SOURCE,
                            report_errors,
                        );
                        if result != Ternary::FALSE {
                            return result;
                        }
                    }
                }
            }
        } else if source_flags.intersects(TypeFlags::INDEX) {
            let mapped_type = source.as_index_type().target();
            let is_deferred_mapped_index = self
                .should_defer_index_type(mapped_type, source.as_index_type().index_flags())
                && mapped_type.object_flags().intersects(ObjectFlags::MAPPED);
            let string_number_symbol_type = self.string_number_symbol_type;
            result = self.is_related_to(
                r,
                string_number_symbol_type,
                target,
                RecursionFlags::SOURCE,
                report_errors && !is_deferred_mapped_index,
            );
            if result != Ternary::FALSE {
                return result;
            }
            if is_deferred_mapped_index {
                let name_type = self.get_name_type_from_mapped_type(mapped_type);
                // Unlike on the target side, on the source side we do *not* include the generic part of the `nameType`, since that comes from a
                // (potentially anonymous) mapped type local type parameter, so that'd never assign outside the mapped type body, but we still want to
                // allow assignments of index types of identical (or similar enough) mapped types.
                // eg, `keyof {[X in keyof A]: Obj[X]}` should be assignable to `keyof {[Y in keyof A]: Tup[Y]}` because both map over the same set of keys (`keyof A`).
                // Without this source-side breakdown, a `keyof {[X in keyof A]: Obj[X]}` style type won't be assignable to anything except itself, which is much too strict.
                let source_mapped_keys = if name_type.is_some()
                    && self.is_mapped_type_with_keyof_constraint_declaration(mapped_type)
                {
                    self.get_apparent_mapped_type_keys(name_type, mapped_type)
                } else if name_type.is_some() {
                    name_type
                } else {
                    self.get_constraint_type_from_mapped_type(mapped_type)
                };
                result = self.is_related_to(
                    r,
                    source_mapped_keys,
                    target,
                    RecursionFlags::SOURCE,
                    report_errors,
                );
                if result != Ternary::FALSE {
                    return result;
                }
            }
        } else if source_flags.intersects(TypeFlags::CONDITIONAL) {
            // If we reach 10 levels of nesting for the same conditional type, assume it is an infinitely expanding recursive
            // conditional type and bail out with a Ternary.Maybe result.
            // PORT: read under a borrow of `r`; nothing reached from
            // isDeeplyNestedType can use `r`. The borrow is mutable because
            // the check can fill the stack's recursion ids.
            let nested = {
                let mut guard = r.borrow_mut();
                let rb = &mut *guard;
                self.is_deeply_nested_relater_type(source, &rb.source_stack, &mut rb.source_ids, 10)
                    && {
                        let flags = self.nested_conditional(&rb.source_stack);
                        self.ends_expansion(rb, flags)
                    }
            };
            if nested {
                self.depends_on(r.borrow().maybe_keys[0].1);
                return Ternary::MAYBE;
            }
            if target_flags.intersects(TypeFlags::CONDITIONAL) {
                // The constituent types of an uninstantiated distributive conditional type reference the distributed
                // form of the check type parameter. Normalize both sides to their non-distributed form such that the
                // comparison doesn't depend on whether either side has been instantiated.
                let source = self.get_non_distributed_conditional_type(source);
                let target = self.get_non_distributed_conditional_type(target);
                // Two conditional types 'T1 extends U1 ? X1 : Y1' and 'T2 extends U2 ? X2 : Y2' are related if
                // one of T1 and T2 is related to the other, U1 and U2 are identical types, X1 is related to X2,
                // and Y1 is related to Y2.
                let source_params = source.as_conditional_type().root().infer_type_parameters();
                let mut source_extends = source.as_conditional_type().extends_type();
                let target_extends = target.as_conditional_type().extends_type();
                let source_check = source.as_conditional_type().check_type();
                let target_check = target.as_conditional_type().check_type();
                let mut mapper = MapperId::NIL;
                if !source_params.is_empty() {
                    // If the source has infer type parameters, we instantiate them in the context of the target
                    let compare_types = r.borrow().comparer(IntersectionState::NONE);
                    let ctx = self.new_inference_context(
                        &source_params,
                        SignatureId::NIL, /*signature*/
                        InferenceFlags::NONE,
                        compare_types,
                    );
                    self.infer_types(
                        ctx.inferences(),
                        target_extends,
                        source_extends,
                        InferencePriority::NO_CONSTRAINTS | InferencePriority::ALWAYS_STRICT,
                        false,
                    );
                    mapper = ctx.mapper();
                    source_extends = self.instantiate_type(source_extends, mapper);
                }
                if self.is_type_identical_to(source_extends, target_extends)
                    && (self.is_related_to(
                        r,
                        source_check,
                        target_check,
                        RecursionFlags::BOTH,
                        false,
                    ) != Ternary::FALSE
                        || self.is_related_to(
                            r,
                            target_check,
                            source_check,
                            RecursionFlags::BOTH,
                            false,
                        ) != Ternary::FALSE)
                {
                    let s_true = self.get_true_type_from_conditional_type(source);
                    let s_true = self.instantiate_type(s_true, mapper);
                    let t_true = self.get_true_type_from_conditional_type(target);
                    result =
                        self.is_related_to(r, s_true, t_true, RecursionFlags::BOTH, report_errors);
                    if result != Ternary::FALSE {
                        let s_false = self.get_false_type_from_conditional_type(source);
                        let t_false = self.get_false_type_from_conditional_type(target);
                        result &= self.is_related_to(
                            r,
                            s_false,
                            t_false,
                            RecursionFlags::BOTH,
                            report_errors,
                        );
                    }
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            }
            // conditionals can be related to one another via normal constraint, as, eg, `A extends B ? O : never` should be assignable to `O`
            // when `O` is a conditional (`never` is trivially assignable to `O`, as is `O`!).
            let default_constraint = self.get_default_constraint_of_conditional_type(source);
            if default_constraint.is_some() {
                result = self.is_related_to(
                    r,
                    default_constraint,
                    target,
                    RecursionFlags::SOURCE,
                    report_errors,
                );
                if result != Ternary::FALSE {
                    return result;
                }
            }
            // conditionals aren't related to one another via distributive constraint as it is much too inaccurate and allows way
            // more assignments than are desirable (since it maps the source check type to its constraint, it loses information).
            if !target_flags.intersects(TypeFlags::CONDITIONAL)
                && self.has_non_circular_base_constraint(source)
            {
                let is_restrictive = self.is_restrictive_in_job(source);
                if is_restrictive {
                    self.ask_distributive_constraint(source);
                    // Go has no constraint here. A checker of other files can
                    // have one.
                    let level = r.borrow().target_stack.len();
                    let is_known = r.borrow().unrelated_source == (source, level.wrapping_sub(1));
                    if !is_known && self.is_constraint_related(r, source, target) != Some(false) {
                        self.never_final();
                        self.note_who_asks_first(source);
                    }
                }
                let distributive_constraint = match is_restrictive {
                    true => TypeId::NIL,
                    false => self.get_distributive_constraint(source),
                };
                if distributive_constraint.is_some() {
                    self.restore_error_state(r, save_error_state.clone());
                    result = self.is_related_to(
                        r,
                        distributive_constraint,
                        target,
                        RecursionFlags::SOURCE,
                        report_errors,
                    );
                    if result != Ternary::FALSE {
                        self.need_distributive_constraint(source, false);
                        self.note_who_asks_first(source);
                        return result;
                    }
                }
            }
        } else if source_flags.intersects(TypeFlags::TEMPLATE_LITERAL)
            && !target_flags.intersects(TypeFlags::OBJECT)
        {
            if !target_flags.intersects(TypeFlags::TEMPLATE_LITERAL) {
                let constraint = self.get_base_constraint_of_type(source);
                if constraint.is_some() && constraint != source {
                    result = self.is_related_to(
                        r,
                        constraint,
                        target,
                        RecursionFlags::SOURCE,
                        report_errors,
                    );
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            }
        } else if source_flags.intersects(TypeFlags::STRING_MAPPING) {
            if target_flags.intersects(TypeFlags::STRING_MAPPING) {
                if source.symbol() != target.symbol() {
                    return Ternary::FALSE;
                }
                result = self.is_related_to(
                    r,
                    source.as_string_mapping_type().target(),
                    target.as_string_mapping_type().target(),
                    RecursionFlags::BOTH,
                    report_errors,
                );
                if result != Ternary::FALSE {
                    return result;
                }
            } else {
                let constraint = self.get_base_constraint_of_type(source);
                if constraint.is_some() {
                    result = self.is_related_to(
                        r,
                        constraint,
                        target,
                        RecursionFlags::SOURCE,
                        report_errors,
                    );
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            }
        } else {
            // An empty object type is related to any mapped type that includes a '?' modifier.
            if !relation_is(r, RelationKind::Subtype)
                && !relation_is(r, RelationKind::StrictSubtype)
                && self.is_partial_mapped_type(target)
                && self.is_empty_object_type(source)
            {
                return Ternary::TRUE;
            }
            if self.is_generic_mapped_type(target) {
                if self.is_generic_mapped_type(source) {
                    result = self.mapped_type_related_to(r, source, target, report_errors);
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
                return Ternary::FALSE;
            }
            let source_is_primitive = source_flags.intersects(TypeFlags::PRIMITIVE);
            if !relation_is(r, RelationKind::Identity) {
                source = self.get_apparent_type_read(source, 0x4);
            } else if self.is_generic_mapped_type(source) {
                return Ternary::FALSE;
            }
            // PORT: `source` may have changed above, so its flags are read again.
            let source_flags = source.flags();
            let source_object_flags = source.object_flags();
            let target_object_flags = target.object_flags();
            if source_object_flags.intersects(ObjectFlags::REFERENCE)
                && target_object_flags.intersects(ObjectFlags::REFERENCE)
                && source.target() == target.target()
                && !self.is_tuple_type(source)
                && !self.is_marker_pair(source, target, false)
            {
                // Rule `known`: an identity has one result for both directions
                // (`get_relation_key`), but only `source` is asked here.
                if self.shared_rules.known
                    && relation_is(r, RelationKind::Identity)
                    && (self.is_empty_array_literal_type(source)
                        || self.is_empty_array_literal_type(target))
                {
                    self.asks_one_direction(source, target);
                }
                // When strictNullChecks is disabled, the element type of the empty array literal is undefinedWideningType,
                // and an empty array literal wouldn't be assignable to a `never[]` without this check.
                if self.is_empty_array_literal_type(source) {
                    return Ternary::TRUE;
                }
                // We have type references to the same generic type, and the type references are not marker
                // type references (which are intended by be compared structurally). Obtain the variance
                // information for the type parameters and relate the type arguments accordingly.
                let variances = self.get_variances(source.target());
                // We return Ternary.Maybe for a recursive invocation of getVariances (signaled by emptyArray). This
                // effectively means we measure variance only from type parameter occurrences that aren't nested in
                // recursive instantiations of the generic type.
                if variances.is_empty() {
                    return Ternary::UNKNOWN;
                }
                let source_type_arguments = self.get_type_arguments(source);
                let target_type_arguments = self.get_type_arguments(target);
                let (variance_result, ok) = relate_variances(
                    self,
                    r,
                    &source_type_arguments,
                    &target_type_arguments,
                    &variances,
                    intersection_state,
                    report_errors,
                    &save_error_state,
                    &mut variance_check_failed,
                    &mut original_error_chain,
                );
                if ok {
                    return variance_result;
                }
            } else if self.is_array_type(target)
                && (self.is_readonly_array_type(target)
                    && self.every_type(source, &mut |c: &mut Checker, t: TypeId| {
                        c.is_array_or_tuple_type(t)
                    })
                    || self.every_type(source, &mut |c: &mut Checker, t: TypeId| {
                        c.is_mutable_tuple_type(t)
                    }))
            {
                if !relation_is(r, RelationKind::Identity) {
                    let number_type = self.number_type;
                    let any_type = self.any_type;
                    let s = self.get_index_type_of_type_ex(source, number_type, any_type);
                    let t = self.get_index_type_of_type_ex(target, number_type, any_type);
                    return self.is_related_to(r, s, t, RecursionFlags::BOTH, report_errors);
                }
                // By flags alone, we know that the `target` is a readonly array while the source is a normal array or tuple
                // or `target` is an array and source is a tuple - in both cases the types cannot be identical, by construction
                return Ternary::FALSE;
            } else if self.is_generic_tuple_type(source)
                && self.is_tuple_type(target)
                && !self.is_generic_tuple_type(target)
            {
                let constraint = self.get_base_constraint_or_type(source);
                if constraint != source {
                    return self.is_related_to(
                        r,
                        constraint,
                        target,
                        RecursionFlags::SOURCE,
                        report_errors,
                    );
                }
            } else if (relation_is(r, RelationKind::Subtype)
                || relation_is(r, RelationKind::StrictSubtype))
                && self.is_empty_object_type(target)
                && target_object_flags.intersects(ObjectFlags::FRESH_LITERAL)
                && !self.is_empty_object_type(source)
            {
                return Ternary::FALSE;
            }
            // Even if relationship doesn't hold for unions, intersections, or generic type references,
            // it may hold in a structural comparison.
            // In a check of the form X = A & B, we will have previously checked if A relates to X or B relates
            // to X. Failing both of those we want to check if the aggregation of A and B's members structurally
            // relates to X. Thus, we include intersection types on the source side here.
            if source_flags.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
                && target_flags.intersects(TypeFlags::OBJECT)
            {
                // Report structural errors only if we haven't reported any errors yet
                let report_structural_errors = report_errors
                    && error_chain_eq(&r.borrow().error_chain, &save_error_state.error_chain)
                    && !source_is_primitive;
                result = self.properties_related_to(
                    r,
                    source,
                    target,
                    report_structural_errors,
                    &FxHashSet::default(), /*excludedProperties*/
                    false,                 /*optionalsOnly*/
                    intersection_state,
                );
                if result != Ternary::FALSE {
                    result &= self.signatures_related_to(
                        r,
                        source,
                        target,
                        SignatureKind::CALL,
                        report_structural_errors,
                        intersection_state,
                    );
                    if result != Ternary::FALSE {
                        result &= self.signatures_related_to(
                            r,
                            source,
                            target,
                            SignatureKind::CONSTRUCT,
                            report_structural_errors,
                            intersection_state,
                        );
                        if result != Ternary::FALSE {
                            result &= self.index_signatures_related_to(
                                r,
                                source,
                                target,
                                source_is_primitive,
                                report_structural_errors,
                                intersection_state,
                            );
                        }
                    }
                }
                if result != Ternary::FALSE {
                    if !variance_check_failed {
                        return result;
                    }
                    if original_error_chain.is_some() {
                        r.borrow_mut().error_chain = original_error_chain.clone();
                    } else if r.borrow().error_chain.is_none() {
                        r.borrow_mut().error_chain = save_error_state.error_chain.clone();
                    }
                    // Use variance error (there is no structural one) and return false
                }
            }
            // If S is an object type and T is a discriminated union, S may be related to T if
            // there exists a constituent of T for every combination of the discriminants of S
            // with respect to T. We do not report errors here, as we will use the existing
            // error result from checking each constituent of the union.
            if source_flags.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
                && target_flags.intersects(TypeFlags::UNION)
            {
                let object_only_target = self.extract_types_of_kind(
                    target,
                    TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::SUBSTITUTION,
                );
                if object_only_target.flags().intersects(TypeFlags::UNION) {
                    let result =
                        self.type_related_to_discriminated_type(r, source, object_only_target);
                    if result != Ternary::FALSE {
                        return result;
                    }
                }
            }
        }
        Ternary::FALSE
    }
}

#[cfg(test)]
mod union_subset_tests {
    use super::*;
    use crate::checker::utilities_p1::union_sort_tests::with_alias_types;

    /// `is_type_subset_of_union` gives Go's answer (each source member
    /// searched in the target) on first and repeat calls, and keeps only
    /// the answers of long searches.
    #[test]
    fn kept_subset_answers_are_go_answers() {
        let literals = |r: std::ops::Range<usize>| {
            r.map(|i| format!("\"a{i}\""))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let numbers =
            |r: std::ops::Range<usize>| r.map(|i| i.to_string()).collect::<Vec<_>>().join(" | ");
        let source = format!(
            "type Big = {};\ntype Half = {};\ntype Other = {} | \"zz\";\ntype Few = \"a1\" | \"a2\";\n\
             type Obj = {{ x: 1 }} | {{ y: 2 }} | {};\ntype Huge = {} | {};\ntype Most = {} | {};\n",
            literals(0..40),
            literals(0..20),
            literals(5..25),
            literals(0..12),
            literals(0..240),
            numbers(0..60),
            literals(0..200),
            numbers(0..60),
        );
        with_alias_types(&source, |c, types| {
            let unions: Vec<TypeId> = types
                .iter()
                .copied()
                .filter(|&t| t.flags().intersects(TypeFlags::UNION))
                .collect();
            let [big, half, other, few, obj, huge, most] = unions[..] else {
                panic!("{} unions", unions.len());
            };
            for round in 0..2 {
                for &s in &unions {
                    for &t in &unions {
                        let targets = t.types();
                        let go = s
                            .types()
                            .iter()
                            .all(|&m| c.search_union_types(&targets, m).1);
                        assert_eq!(c.is_type_subset_of_union(s, t), go, "round {round}");
                    }
                }
            }
            let kept = |s, t| c.union_subset_answers.get(&(s, t)).copied();
            assert_eq!(kept(half, big), Some(true));
            assert_eq!(kept(other, big), Some(false));
            assert_eq!(kept(big, obj), Some(false));
            assert_eq!(kept(obj, big), Some(false));
            assert_eq!(kept(most, huge), Some(true));
            assert_eq!(kept(huge, most), Some(false));
            assert_eq!(kept(most, half), Some(false));
            // 2 searches of 6 steps: not kept.
            assert_eq!(kept(few, big), None);
            assert!(c.is_type_subset_of_union(few, big));
        });
    }
}
