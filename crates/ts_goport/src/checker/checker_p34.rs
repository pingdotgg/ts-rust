use crate::prelude::*;
use goport_cell::atom::Known;

use crate::diagnostics::Message;

/// The flags of the arms of Go `getTypeFactsWorker` up to its intersection
/// arm. A type takes that arm when these flags give `INTERSECTION`.
pub(crate) const BIND: Known = Known::new("bind");
pub(crate) const THEN: Known = Known::new("then");

const INTERSECTION_ARM: TypeFlags = TypeFlags::STRING
    .union(TypeFlags::STRING_MAPPING)
    .union(TypeFlags::STRING_LITERAL)
    .union(TypeFlags::TEMPLATE_LITERAL)
    .union(TypeFlags::NUMBER)
    .union(TypeFlags::ENUM)
    .union(TypeFlags::NUMBER_LITERAL)
    .union(TypeFlags::BIG_INT)
    .union(TypeFlags::BIG_INT_LITERAL)
    .union(TypeFlags::BOOLEAN)
    .union(TypeFlags::BOOLEAN_LIKE)
    .union(TypeFlags::OBJECT)
    .union(TypeFlags::VOID)
    .union(TypeFlags::UNDEFINED)
    .union(TypeFlags::NULL)
    .union(TypeFlags::ES_SYMBOL_LIKE)
    .union(TypeFlags::NON_PRIMITIVE)
    .union(TypeFlags::NEVER)
    .union(TypeFlags::UNION)
    .union(TypeFlags::INTERSECTION);

impl Checker {
    // Go: checker/checker.go:31982 instantiateInstantiableTypes
    pub fn instantiate_instantiable_types(&mut self, t: TypeId, mapper: MapperId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::INSTANTIABLE) {
            return self.instantiate_type(t, mapper);
        }
        if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let mapped: Vec<TypeId> = t
                .types()
                .into_iter()
                .map(|t| self.instantiate_instantiable_types(t, mapper))
                .collect();
            if flags.intersects(TypeFlags::UNION) {
                return self.get_union_type_ex(
                    &mapped,
                    UnionReduction::NONE,
                    TypeAliasId::NIL,
                    TypeId::NIL,
                );
            }
            return self.get_intersection_type(&mapped);
        }
        t
    }

    // Go: checker/checker.go:31999 pushCachedContextualType
    pub fn push_cached_contextual_type(&mut self, node: Node) {
        let (effects, changes) = (self.effects(), lazy::changes());
        let t = self.get_contextual_type(node, ContextFlags::NONE);
        self.push_contextual_type(node, t, true /*isCache*/);
        let is_settled = self.effects() == effects;
        let info = self.contextual_infos.last_mut().unwrap();
        (info.is_settled, info.changes) = (is_settled, changes);
    }

    // Go: checker/checker.go:32003 pushContextualType
    pub fn push_contextual_type(&mut self, node: Node, t: TypeId, is_cache: bool) {
        self.contextual_infos.push(ContextualInfo {
            time: self.now(),
            low: self.low_for_cache(),
            node,
            t,
            is_cache,
            ..Default::default()
        });
        self.popped_contextual_info = ContextualInfo::default();
    }

    // Go: checker/checker.go:32007 popContextualType
    pub fn pop_contextual_type(&mut self) {
        let info = self.contextual_infos.pop().unwrap_or_default();
        self.popped_contextual_info = if info.is_cache {
            info
        } else {
            ContextualInfo::default()
        };
    }

    /// PERF, not in Go: moves when the checker makes, instantiates or reports
    /// something, checks an expression (this sets `instantiation_count` to
    /// 0), starts a flow analysis, or reads a value that can still change. A
    /// sum: during an evaluation no part gets smaller (the callbacks
    /// are emptied only at the end of a file, and `make_lazy_member` takes back
    /// only what it counted just before). When it is equal before and after an
    /// evaluation, the next one gives the same answer and has no effect, if the
    /// contextual types and the inference contexts on the stacks are the same.
    /// So it does not have to run.
    ///
    /// In a store it does not move when the evaluation reads a value that is
    /// not final (`frames`): the kept answer needs its `low`. An answer that
    /// lives longer than the running computation needs `lasting_effects`.
    #[inline]
    pub(crate) fn effects(&self) -> u64 {
        u64::from(self.type_count)
            + u64::from(self.symbol_count)
            + u64::from(self.signature_count)
            + u64::from(self.total_instantiation_count)
            + self.job.deferred_diagnostic_callbacks.len() as u64
            + self.flow_invocation_count as u64
            + u64::from(self.infer_memo.checked_expressions)
            + self.lazy_touches()
    }

    /// `effects` for an answer that lives longer than the running computation.
    #[inline]
    pub(crate) fn lasting_effects(&self) -> u64 {
        self.effects() + self.unfinished_reads()
    }

    /// `lazy::touches`. It is another value each time while a part of a result
    /// can be seen (`InferMemo::open`).
    #[inline]
    fn lazy_touches(&self) -> u64 {
        if self.infer_memo.partial != 0 {
            lazy::touch();
        }
        lazy::touches()
    }

    /// Moves when the running computation reads a value that can still change
    /// or reports an error. A memo that lives longer than the computation
    /// keeps its result only when this did not move. Who knows such values:
    /// in exact mode the counters of `goport_cell::lazy`, which see each lazy
    /// value without a value, and in a store the frames (`unfinished_reads`).
    #[inline]
    pub(crate) fn touches(&self) -> u64 {
        self.lazy_touches() + self.unfinished_reads()
    }

    /// Moves when a value that the running computation has read can be another
    /// one now, for a result that is used again while other work runs. In exact
    /// mode a value was replaced (`lazy::changes`). In a store only an
    /// unfinished value can be replaced, so this moves when one is read. Only for a
    /// result that does not outlive the computation: it says nothing about
    /// questions (`asks.rs`).
    #[inline]
    pub(crate) fn changes(&self) -> u64 {
        lazy::changes() + self.open_reads()
    }

    /// True while a member table or another result can be seen that is not the
    /// last one.
    pub(crate) fn shows_part(&self) -> bool {
        self.members_in_progress != 0 || self.infer_memo.partial != 0
    }

    /// PERF, not in Go: the index of the cached entry of `node`, when the
    /// stacks are as they were at its push: nothing is above it but the cached
    /// entry of a child that is checked now.
    ///
    /// Its answers depend on its `low`.
    pub(crate) fn cached_contextual_info(&mut self, node: Node) -> Option<usize> {
        let infos = &mut self.contextual_infos;
        let index = (0..infos.len())
            .rev()
            .take(2)
            .take_while(|&i| infos[i].is_cache)
            .find(|&i| infos[i].node == node)?;
        let (info, changes) = (&mut infos[index], lazy::changes());
        if info.changes != changes {
            *info = ContextualInfo {
                time: info.time,
                low: info.low,
                node,
                t: info.t,
                is_cache: true,
                changes,
                ..Default::default()
            };
        }
        Some(index)
    }

    /// PERF, not in Go: the cached entry that was popped last, when it is of
    /// `node` and its type would be the same again.
    #[inline]
    pub(crate) fn popped_contextual_info(&self, node: Node) -> Option<&ContextualInfo> {
        let info = &self.popped_contextual_info;
        (info.node == node && info.is_settled && info.changes == lazy::changes()).then_some(info)
    }

    // Go: checker/checker.go:32013 findContextualNode
    pub fn find_contextual_node(&self, node: Node, include_caches: bool) -> i32 {
        for (i, info) in self.contextual_infos.iter().enumerate() {
            if node == info.node && (include_caches || !info.is_cache) {
                self.depends_on(info.time);
                return i as i32;
            }
        }
        -1
    }

    // Go: checker/checker.go:32024 isContextSensitive
    // Returns true if the given expression contains (at any level of nesting) a function or arrow expression
    // that is subject to contextual typing.
    pub fn is_context_sensitive(&mut self, node: Node) -> bool {
        match node.kind() {
            SyntaxKind::FunctionExpression
            | SyntaxKind::ArrowFunction
            | SyntaxKind::MethodDeclaration
            | SyntaxKind::FunctionDeclaration => {
                return self.is_context_sensitive_function_like_declaration(node);
            }
            SyntaxKind::ObjectLiteralExpression => {
                return node
                    .properties()
                    .iter()
                    .any(|p| self.is_context_sensitive(p));
            }
            SyntaxKind::ArrayLiteralExpression => {
                return node.elements().iter().any(|e| self.is_context_sensitive(e));
            }
            SyntaxKind::ConditionalExpression => {
                return self.is_context_sensitive(node.when_true())
                    || self.is_context_sensitive(node.when_false());
            }
            SyntaxKind::BinaryExpression => {
                return node_kind_is(
                    node.operator_token(),
                    &[SyntaxKind::BarBarToken, SyntaxKind::QuestionQuestionToken],
                ) && (self.is_context_sensitive(node.left())
                    || self.is_context_sensitive(node.right()));
            }
            SyntaxKind::PropertyAssignment => {
                return self.is_context_sensitive(node.initializer());
            }
            SyntaxKind::ParenthesizedExpression => {
                return self.is_context_sensitive(node.expression());
            }
            SyntaxKind::JsxAttributes => {
                return node
                    .properties()
                    .iter()
                    .any(|p| self.is_context_sensitive(p))
                    || is_jsx_opening_element(node.parent())
                        && node
                            .parent()
                            .parent()
                            .children()
                            .nodes()
                            .iter()
                            .any(|ch| self.is_context_sensitive(ch));
            }
            SyntaxKind::JsxAttribute => {
                // If there is no initializer, JSX attribute has a boolean value of true which is not context sensitive.
                let initializer = node.initializer();
                return initializer.is_some() && self.is_context_sensitive(initializer);
            }
            SyntaxKind::JsxExpression => {
                // It is possible to that node.expression is undefined (e.g <div x={} />)
                let expression = node.expression();
                return expression.is_some() && self.is_context_sensitive(expression);
            }
            SyntaxKind::YieldExpression => {
                let expression = node.expression();
                return expression.is_some() && self.is_context_sensitive(expression);
            }
            _ => {}
        }
        false
    }

    // Go: checker/checker.go:32058 isContextSensitiveFunctionLikeDeclaration
    pub fn is_context_sensitive_function_like_declaration(&mut self, node: Node) -> bool {
        has_context_sensitive_parameters(node)
            || self.has_context_sensitive_return_expression(node)
            || self.has_context_sensitive_yield_expression(node)
    }

    // Go: checker/checker.go:32062 hasContextSensitiveReturnExpression
    pub fn has_context_sensitive_return_expression(&mut self, node: Node) -> bool {
        if !node.type_parameters().is_empty() || node.type_().is_some() {
            // PORT: Go `node.TypeParameters() != nil`; NodeSlice is empty when nil.
            return false;
        }
        let body = node.body();
        if body.is_nil() {
            return false;
        }
        if !is_block(body) {
            return self.is_context_sensitive(body);
        }
        for_each_return_statement(body, |statement: Node| -> bool {
            statement.expression().is_some() && self.is_context_sensitive(statement.expression())
        })
    }

    // Go: checker/checker.go:32078 hasContextSensitiveYieldExpression
    pub fn has_context_sensitive_yield_expression(&mut self, node: Node) -> bool {
        get_function_flags(node).intersects(FunctionFlags::GENERATOR)
            && node.body().is_some()
            && for_each_yield_expression(node.body(), &mut |e: Node| -> bool {
                self.is_context_sensitive(e)
            })
    }

    // Go: checker/checker.go:32082 pushInferenceContext
    pub fn push_inference_context(&mut self, node: Node, context: InferenceContextId) {
        self.inference_context_infos.push(InferenceContextInfo {
            time: self.now(),
            node,
            context,
        });
    }

    // Go: checker/checker.go:32086 popInferenceContext
    pub fn pop_inference_context(&mut self) {
        self.inference_context_infos.pop();
    }

    // Go: checker/checker.go:32092 getInferenceContext
    pub fn get_inference_context(&self, node: Node) -> InferenceContextId {
        // Go: `slices.Backward` (ts#63902).
        for v in self.inference_context_infos.iter().rev() {
            if is_node_descendant_of(node, v.node) {
                self.depends_on(v.time);
                debug_assert!(
                    v.context.is_nil() || !self.is_closed(v.context),
                    "only the running computation changes a context"
                );
                return v.context;
            }
        }
        InferenceContextId::NIL
    }

    // Go: checker/checker.go:32101 getTypeFacts
    pub fn get_type_facts(&mut self, t: TypeId, mask: TypeFacts) -> TypeFacts {
        self.get_type_facts_worker(t, mask) & mask
    }

    // Go: checker/checker.go:32105 hasTypeFacts
    pub fn has_type_facts(&mut self, t: TypeId, mask: TypeFacts) -> bool {
        self.get_type_facts(t, mask).0 != 0
    }

    // Go: checker/checker.go:32109 getTypeFactsWorker
    // PERF: Go's switch is split in two, in Go's order. The arms
    // that read only the type (flags, literal values, the false types, an
    // object whose facts the caller does not need) are
    // `type_facts_of_flags`, which inlines into the constituent loops, so
    // most constituents need no call. The other arms (an object whose facts
    // the caller needs, a union, an intersection) are `type_facts_slow`.
    pub fn get_type_facts_worker(
        &mut self,
        mut t: TypeId,
        caller_only_needs: TypeFacts,
    ) -> TypeFacts {
        let mut flags = t.flags();
        if flags.intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE) {
            t = self.get_base_constraint_of_type(t);
            if t.is_nil() {
                t = self.unknown_type;
            }
            flags = t.flags();
            // PERF: An intersection (the base constraint of a
            // plain intersection is the intersection itself) goes to its arm
            // at once when it has none of the flags of an earlier arm.
            if flags & INTERSECTION_ARM == TypeFlags::INTERSECTION {
                return self.get_intersection_type_facts(t, caller_only_needs);
            }
        }
        match self.type_facts_of_flags(t, flags, caller_only_needs) {
            Some(facts) => facts,
            None => self.type_facts_slow(t, flags, caller_only_needs),
        }
    }

    /// `get_type_facts_worker` of constituent `t`, whose flags are `flags`.
    #[inline(always)]
    fn constituent_type_facts(
        &mut self,
        t: TypeId,
        flags: TypeFlags,
        caller_only_needs: TypeFacts,
    ) -> TypeFacts {
        if flags.intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE) {
            return self.get_type_facts_worker(t, caller_only_needs);
        }
        match self.type_facts_of_flags(t, flags, caller_only_needs) {
            Some(facts) => facts,
            None => self.type_facts_slow(t, flags, caller_only_needs),
        }
    }

    /// The arms of Go `getTypeFactsWorker` that read only `t` (after its base
    /// constraint step), in Go's order. `None` for the arms that
    /// `type_facts_slow` takes: an object whose facts the caller needs, a
    /// union and an intersection.
    #[inline(always)]
    fn type_facts_of_flags(
        &self,
        t: TypeId,
        flags: TypeFlags,
        caller_only_needs: TypeFacts,
    ) -> Option<TypeFacts> {
        let strict = self.strict_null_checks;
        let facts = if flags.intersects(TypeFlags::STRING | TypeFlags::STRING_MAPPING) {
            if strict {
                TypeFacts::STRING_STRICT_FACTS
            } else {
                TypeFacts::STRING_FACTS
            }
        } else if flags.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL) {
            // Without a name, the text is empty or a long one.
            let is_empty = flags.intersects(TypeFlags::STRING_LITERAL)
                && t.literal_name().plain().is_empty()
                && self.get_string_literal_value(t).is_empty();
            match (strict, is_empty) {
                (true, true) => TypeFacts::EMPTY_STRING_STRICT_FACTS,
                (true, false) => TypeFacts::NON_EMPTY_STRING_STRICT_FACTS,
                (false, true) => TypeFacts::EMPTY_STRING_FACTS,
                (false, false) => TypeFacts::NON_EMPTY_STRING_FACTS,
            }
        } else if flags.intersects(TypeFlags::NUMBER | TypeFlags::ENUM) {
            if strict {
                TypeFacts::NUMBER_STRICT_FACTS
            } else {
                TypeFacts::NUMBER_FACTS
            }
        } else if flags.intersects(TypeFlags::NUMBER_LITERAL) {
            let is_zero = self.get_number_literal_value(t).0 == 0.0;
            match (strict, is_zero) {
                (true, true) => TypeFacts::ZERO_NUMBER_STRICT_FACTS,
                (true, false) => TypeFacts::NON_ZERO_NUMBER_STRICT_FACTS,
                (false, true) => TypeFacts::ZERO_NUMBER_FACTS,
                (false, false) => TypeFacts::NON_ZERO_NUMBER_FACTS,
            }
        } else if flags.intersects(TypeFlags::BIG_INT) {
            if strict {
                TypeFacts::BIG_INT_STRICT_FACTS
            } else {
                TypeFacts::BIG_INT_FACTS
            }
        } else if flags.intersects(TypeFlags::BIG_INT_LITERAL) {
            let is_zero = self.is_zero_big_int(t);
            match (strict, is_zero) {
                (true, true) => TypeFacts::ZERO_BIG_INT_STRICT_FACTS,
                (true, false) => TypeFacts::NON_ZERO_BIG_INT_STRICT_FACTS,
                (false, true) => TypeFacts::ZERO_BIG_INT_FACTS,
                (false, false) => TypeFacts::NON_ZERO_BIG_INT_FACTS,
            }
        } else if flags.intersects(TypeFlags::BOOLEAN) {
            if strict {
                TypeFacts::BOOLEAN_STRICT_FACTS
            } else {
                TypeFacts::BOOLEAN_FACTS
            }
        } else if flags.intersects(TypeFlags::BOOLEAN_LIKE) {
            let is_false = t == self.false_type || t == self.regular_false_type;
            match (strict, is_false) {
                (true, true) => TypeFacts::FALSE_STRICT_FACTS,
                (true, false) => TypeFacts::TRUE_STRICT_FACTS,
                (false, true) => TypeFacts::FALSE_FACTS,
                (false, false) => TypeFacts::TRUE_FACTS,
            }
        } else if flags.intersects(TypeFlags::OBJECT) {
            let possible_facts = if strict {
                TypeFacts::EMPTY_OBJECT_STRICT_FACTS
                    | TypeFacts::FUNCTION_STRICT_FACTS
                    | TypeFacts::OBJECT_STRICT_FACTS
            } else {
                TypeFacts::EMPTY_OBJECT_FACTS | TypeFacts::FUNCTION_FACTS | TypeFacts::OBJECT_FACTS
            };
            if caller_only_needs.intersects(possible_facts) {
                return None;
            }
            // If the caller doesn't care about any of the facts that we could possibly produce,
            // return zero so we can skip resolving members.
            TypeFacts::NONE
        } else if flags.intersects(TypeFlags::VOID) {
            TypeFacts::VOID_FACTS
        } else if flags.intersects(TypeFlags::UNDEFINED) {
            TypeFacts::UNDEFINED_FACTS
        } else if flags.intersects(TypeFlags::NULL) {
            TypeFacts::NULL_FACTS
        } else if flags.intersects(TypeFlags::ES_SYMBOL_LIKE) {
            if strict {
                TypeFacts::SYMBOL_STRICT_FACTS
            } else {
                TypeFacts::SYMBOL_FACTS
            }
        } else if flags.intersects(TypeFlags::NON_PRIMITIVE) {
            if strict {
                TypeFacts::OBJECT_STRICT_FACTS
            } else {
                TypeFacts::OBJECT_FACTS
            }
        } else if flags.intersects(TypeFlags::NEVER) {
            TypeFacts::NONE
        } else if flags.intersects(TypeFlags::UNION | TypeFlags::INTERSECTION) {
            return None;
        } else {
            TypeFacts::UNKNOWN_FACTS
        };
        Some(facts)
    }

    /// The arms of Go `getTypeFactsWorker` that `type_facts_of_flags` leaves:
    /// an object whose facts the caller needs, a union, an intersection.
    #[inline(never)]
    fn type_facts_slow(
        &mut self,
        t: TypeId,
        flags: TypeFlags,
        caller_only_needs: TypeFacts,
    ) -> TypeFacts {
        let strict = self.strict_null_checks;
        if flags.intersects(TypeFlags::OBJECT) {
            let object_flags = t.object_flags();
            // PERF: Go `isEmptyObjectType` of an object that is
            // not a mapped type is its members and `isEmptyResolvedType`
            // (`isGenericMappedType` is false), without the two calls.
            if object_flags.intersects(ObjectFlags::ANONYMOUS)
                && if object_flags.intersects(ObjectFlags::MAPPED) {
                    self.is_empty_object_type(t)
                } else {
                    let resolved = self.resolve_structured_type_members(t);
                    self.is_empty_resolved_type(t, resolved)
                }
            {
                if strict {
                    return TypeFacts::EMPTY_OBJECT_STRICT_FACTS;
                }
                return TypeFacts::EMPTY_OBJECT_FACTS;
            } else if self.is_function_object_type(t) {
                if strict {
                    return TypeFacts::FUNCTION_STRICT_FACTS;
                }
                return TypeFacts::FUNCTION_FACTS;
            } else if strict {
                return TypeFacts::OBJECT_STRICT_FACTS;
            }
            return TypeFacts::OBJECT_FACTS;
        }
        if flags.intersects(TypeFlags::UNION) {
            let mut facts = TypeFacts::NONE;
            for m in t.types() {
                facts |= self.constituent_type_facts(m, m.flags(), caller_only_needs);
            }
            return facts;
        }
        self.get_intersection_type_facts(t, caller_only_needs)
    }

    // Go: checker/checker.go:32245 getIntersectionTypeFacts
    // PERF: Go walks the list twice: `maybeTypeOfKind(t,
    // Primitive)`, then `getTypeFactsWorker` of each member. Here the first
    // walk does the kind test and also takes the facts of each member that
    // `type_facts_of_flags` gives: they read only the member and have no
    // effects. A second walk, only when a member needs more (a constraint, an
    // object whose facts the caller needs, a union), takes those members in
    // Go's order, so their effects come in Go's order. `|` and `&` give the
    // same facts in any order.
    pub fn get_intersection_type_facts(
        &mut self,
        t: TypeId,
        caller_only_needs: TypeFacts,
    ) -> TypeFacts {
        let types = t.types();
        // When an intersection contains a primitive type we ignore object type constituents as they are
        // presumably type tags. For example, in string & { __kind__: "name" } we ignore the object type.
        let mut ignore_objects = false;
        // When computing the type facts of an intersection type, certain type facts are computed as `and`
        // and others are computed as `or`.
        let mut ored_facts = TypeFacts::NONE;
        let mut anded_facts = TypeFacts::ALL;
        // The flags-only facts of object members, which count only when
        // `ignore_objects` stays false.
        let mut ored_object_facts = TypeFacts::NONE;
        let mut anded_object_facts = TypeFacts::ALL;
        let mut second_walk = false;
        for m in types {
            let member_flags = m.flags();
            // Go `maybeTypeOfKind` of a member, as `maybe_type_of_kind`
            // tests it.
            if member_flags.intersects(TypeFlags::PRIMITIVE)
                || (member_flags.intersects(TypeFlags::UNION_OR_INTERSECTION)
                    && self.maybe_type_of_kind(m, TypeFlags::PRIMITIVE))
            {
                ignore_objects = true;
            }
            if member_flags.intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE) {
                second_walk = true;
                continue;
            }
            match self.type_facts_of_flags(m, member_flags, caller_only_needs) {
                Some(f) if member_flags.intersects(TypeFlags::OBJECT) => {
                    ored_object_facts |= f;
                    anded_object_facts &= f;
                }
                Some(f) => {
                    ored_facts |= f;
                    anded_facts &= f;
                }
                None => second_walk = true,
            }
        }
        if !ignore_objects {
            ored_facts |= ored_object_facts;
            anded_facts &= anded_object_facts;
        }
        if second_walk {
            for m in types {
                let member_flags = m.flags();
                if ignore_objects && member_flags.intersects(TypeFlags::OBJECT) {
                    continue;
                }
                let f =
                    if member_flags.intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE) {
                        self.get_type_facts_worker(m, caller_only_needs)
                    } else if self
                        .type_facts_of_flags(m, member_flags, caller_only_needs)
                        .is_none()
                    {
                        self.type_facts_slow(m, member_flags, caller_only_needs)
                    } else {
                        // Taken in the first walk.
                        continue;
                    };
                ored_facts |= f;
                anded_facts &= f;
            }
        }
        (ored_facts & TypeFacts::OR_FACTS_MASK) | (anded_facts & TypeFacts::AND_FACTS_MASK)
    }

    // Go: checker/checker.go:32263 isZeroBigInt
    pub fn is_zero_big_int(&self, t: TypeId) -> bool {
        // PORT: Go compares with `jsnum.PseudoBigInt{}` (the zero value).
        let v = self.get_big_int_literal_value(t);
        !v.negative && v.base10_value.is_empty()
    }

    // Go: checker/checker.go:32267 isFunctionObjectType
    pub fn is_function_object_type(&mut self, t: TypeId) -> bool {
        if t.object_flags().intersects(ObjectFlags::EVOLVING_ARRAY) {
            return false;
        }
        // We do a quick check for a "bind" property before performing the more expensive subtype
        // check. This gives us a quicker out in the common case where an object type is not a function.
        let resolved = self.resolve_structured_type_members(t);
        !resolved.signatures().is_empty()
            || self.get_member(resolved, BIND).is_some()
                && self.is_type_subtype_of(t, self.global_function_type.go_read(0x0))
    }

    // Go: checker/checker.go:32277 getTypeWithFacts
    pub fn get_type_with_facts(&mut self, t: TypeId, include: TypeFacts) -> TypeId {
        self.filter_type(t, &mut |c: &mut Checker, t: TypeId| {
            c.has_type_facts(t, include)
        })
    }

    // Go: checker/checker.go:32286 getAdjustedTypeWithFacts
    // This function is similar to getTypeWithFacts, except that in strictNullChecks mode it replaces type
    // unknown with the union {} | null | undefined (and reduces that accordingly), and it intersects remaining
    // instantiable types with {}, {} | null, or {} | undefined in order to remove null and/or undefined.
    pub fn get_adjusted_type_with_facts(&mut self, t: TypeId, facts: TypeFacts) -> TypeId {
        let source = if self.strict_null_checks && t.flags().intersects(TypeFlags::UNKNOWN) {
            self.unknown_union_type
        } else {
            t
        };
        let with_facts = self.get_type_with_facts(source, facts);
        let reduced = self.recombine_unknown_type(with_facts);
        if self.strict_null_checks {
            if facts == TypeFacts::NE_UNDEFINED {
                let null_type = self.null_type;
                return self.remove_nullable_by_intersection(
                    reduced,
                    TypeFacts::EQ_UNDEFINED,
                    TypeFacts::EQ_NULL,
                    TypeFacts::IS_NULL,
                    null_type,
                );
            } else if facts == TypeFacts::NE_NULL {
                let undefined_type = self.undefined_type;
                return self.remove_nullable_by_intersection(
                    reduced,
                    TypeFacts::EQ_NULL,
                    TypeFacts::EQ_UNDEFINED,
                    TypeFacts::IS_UNDEFINED,
                    undefined_type,
                );
            } else if facts == TypeFacts::NE_UNDEFINED_OR_NULL || facts == TypeFacts::TRUTHY {
                return self.map_type(reduced, &mut |c: &mut Checker, t: TypeId| {
                    if c.has_type_facts(t, TypeFacts::EQ_UNDEFINED_OR_NULL) {
                        return c.get_global_non_nullable_type_instantiation(t);
                    }
                    t
                });
            }
        }
        reduced
    }

    // Go: checker/checker.go:32306 removeNullableByIntersection
    pub fn remove_nullable_by_intersection(
        &mut self,
        t: TypeId,
        target_facts: TypeFacts,
        other_facts: TypeFacts,
        other_includes_facts: TypeFacts,
        other_type: TypeId,
    ) -> TypeId {
        let facts = self.get_type_facts(
            t,
            TypeFacts::EQ_UNDEFINED
                | TypeFacts::EQ_NULL
                | TypeFacts::IS_UNDEFINED
                | TypeFacts::IS_NULL,
        );
        // Simply return the type if it never compares equal to the target nullable.
        if !facts.intersects(target_facts) {
            return t;
        }
        // By default we intersect with a union of {} and the opposite nullable.
        let empty_object_type = self.empty_object_type;
        let empty_and_other_union = self.get_union_type(&[empty_object_type, other_type]);
        // For each constituent type that can compare equal to the target nullable, intersect with the above union
        // if the type doesn't already include the opposite nullable and the constituent can compare equal to the
        // opposite nullable; otherwise, just intersect with {}.
        self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
            if c.has_type_facts(t, target_facts) {
                if !facts.intersects(other_includes_facts) && c.has_type_facts(t, other_facts) {
                    return c.get_intersection_type(&[t, empty_and_other_union]);
                }
                let empty_object_type = c.empty_object_type;
                return c.get_intersection_type(&[t, empty_object_type]);
            }
            t
        })
    }

    // Go: checker/checker.go:32328 recombineUnknownType
    pub fn recombine_unknown_type(&self, t: TypeId) -> TypeId {
        if t == self.unknown_union_type {
            return self.unknown_type;
        }
        t
    }

    // Go: checker/checker.go:32335 getGlobalNonNullableTypeInstantiation
    pub fn get_global_non_nullable_type_instantiation(&mut self, t: TypeId) -> TypeId {
        let alias = self.get_global_non_nullable_type_alias_or_nil();
        if alias.is_some() {
            return self.get_type_alias_instantiation(alias, &[t], TypeAliasId::NIL);
        }
        let empty_object_type = self.empty_object_type;
        self.get_intersection_type(&[t, empty_object_type])
    }

    // Go: checker/checker.go:32343 convertAutoToAny
    pub fn convert_auto_to_any(&self, t: TypeId) -> TypeId {
        if t == self.auto_type {
            return self.any_type;
        } else if t == self.auto_array_type {
            return self.any_array_type;
        }
        t
    }

    // Go: checker/checker.go:32359 checkAwaitedType
    // Gets the "awaited type" of a type.
    // @param type The type to await.
    // @param withAlias When `true`, wraps the "awaited type" in `Awaited<T>` if needed.
    // @remarks The "awaited type" of an expression is its "promised type" if the expression is a
    // Promise-like type; otherwise, it is the type of the expression. This is used to reflect
    // The runtime behavior of the `await` keyword.
    pub fn check_awaited_type(
        &mut self,
        t: TypeId,
        with_alias: bool,
        error_node: Node,
        diagnostic_message: &'static Message,
    ) -> TypeId {
        let awaited_type = if with_alias {
            self.get_awaited_type_ex(t, error_node, Some(diagnostic_message), Vec::new())
        } else {
            self.get_awaited_type_no_alias_ex(t, error_node, Some(diagnostic_message), Vec::new())
        };
        if awaited_type.is_some() {
            return awaited_type;
        }
        self.error_type
    }

    // Go: checker/checker.go:32380 getAwaitedType
    // Gets the "awaited type" of a type.
    //
    // The "awaited type" of an expression is its "promised type" if the expression is a
    // Promise-like type; otherwise, it is the type of the expression. If the "promised
    // type" is itself a Promise-like, the "promised type" is recursively unwrapped until a
    // non-promise type is found.
    //
    // This is used to reflect the runtime behavior of the `await` keyword.
    pub fn get_awaited_type(&mut self, t: TypeId) -> TypeId {
        self.get_awaited_type_ex(t, Node::NIL, None, Vec::new())
    }

    // Go: checker/checker.go:32384 getAwaitedTypeEx
    pub fn get_awaited_type_ex(
        &mut self,
        t: TypeId,
        error_node: Node,
        diagnostic_message: Option<&'static Message>,
        args: Vec<String>,
    ) -> TypeId {
        let awaited_type =
            self.get_awaited_type_no_alias_ex(t, error_node, diagnostic_message, args);
        if awaited_type.is_some() {
            return self.create_awaited_type_if_needed(awaited_type);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:32393 getAwaitedTypeNoAlias
    // Gets the "awaited type" of a type without introducing an `Awaited<T>` wrapper.
    pub fn get_awaited_type_no_alias(&mut self, t: TypeId) -> TypeId {
        self.get_awaited_type_no_alias_ex(t, Node::NIL, None, Vec::new())
    }

    // Go: checker/checker.go:32397 getAwaitedTypeNoAliasEx
    pub fn get_awaited_type_no_alias_ex(
        &mut self,
        t: TypeId,
        error_node: Node,
        diagnostic_message: Option<&'static Message>,
        args: Vec<String>,
    ) -> TypeId {
        if self.is_type_any(t) {
            return t;
        }
        // If this is already an `Awaited<T>`, just return it. This avoids `Awaited<Awaited<T>>` in higher-order
        if self.is_awaited_type_instantiation(t) {
            return t;
        }
        // If we've already cached an awaited type, return a possible `Awaited<T>` for it.
        let slot = CachedType(CachedTypeKey {
            kind: CachedTypeKind::AWAITED_TYPE,
            type_id: t,
        });
        let mut awaited_type = self.get(slot);
        if awaited_type.is_nil() {
            let frame = self.begin_fact(slot);
            awaited_type =
                self.compute_awaited_type_no_alias(t, error_node, diagnostic_message, args);
            awaited_type = self.finish(frame, slot, awaited_type);
        }
        awaited_type
    }

    /// A nil result is an error, but only when the caller gives a node. So it is
    /// never final, and each file asks for itself. A union around it hides it:
    /// the awaited type of `T | Bad` is `T`, and who finds that one in its slot
    /// reports nothing. So there the first place that asks decides.
    fn has_no_awaited_type(&mut self) {
        let mut around = self.awaited_type_stack.iter();
        if around.any(|t| t.flags().intersects(TypeFlags::UNION)) {
            self.first_decides();
        } else {
            self.never_final();
        }
    }

    /// The part of Go `getAwaitedTypeNoAliasEx` after the cache.
    fn compute_awaited_type_no_alias(
        &mut self,
        t: TypeId,
        error_node: Node,
        diagnostic_message: Option<&'static Message>,
        args: Vec<String>,
    ) -> TypeId {
        // For a union, get a union of the awaited types of each constituent.
        if t.flags().intersects(TypeFlags::UNION) {
            if self.awaited_type_stack.contains(&t) {
                self.has_no_awaited_type();
                if error_node.is_some() {
                    self.error(
                        error_node,
                        diag::Type_is_referenced_directly_or_indirectly_in_the_fulfillment_callback_of_its_own_then_method,
                        args![],
                    );
                }
                return TypeId::NIL;
            }
            self.awaited_type_stack.push(t);
            let mapped = self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.get_awaited_type_no_alias_ex(t, error_node, diagnostic_message, args.clone())
            });
            self.awaited_type_stack.pop();
            return mapped;
        }
        // If `type` is generic and should be wrapped in `Awaited<T>`, return it.
        if self.is_awaited_type_needed(t) {
            return t;
        }
        let mut this_type_for_error = TypeId::NIL;
        let promised_type = self.get_promised_type_of_promise_ex(
            t,
            Node::NIL, /*errorNode*/
            Some(&mut this_type_for_error),
        );
        if promised_type.is_some() {
            if t == promised_type || self.awaited_type_stack.contains(&promised_type) {
                self.has_no_awaited_type();
                // Verify that we don't have a bad actor in the form of a promise whose
                // promised type is the same as the promise type, or a mutually recursive
                // promise. If so, we return undefined as we cannot guess the shape. If this
                // were the actual case in the JavaScript, this Promise would never resolve.
                //
                // An example of a bad actor with a singly-recursive promise type might
                // be:
                //
                //  interface BadPromise {
                //      then(
                //          onfulfilled: (value: BadPromise) => any,
                //          onrejected: (error: any) => any): BadPromise;
                //  }
                //
                // The above interface will pass the PromiseLike check, and return a
                // promised type of `BadPromise`. Since this is a self reference, we
                // don't want to keep recursing ad infinitum.
                //
                // An example of a bad actor in the form of a mutually-recursive
                // promise type might be:
                //
                //  interface BadPromiseA {
                //      then(
                //          onfulfilled: (value: BadPromiseB) => any,
                //          onrejected: (error: any) => any): BadPromiseB;
                //  }
                //
                //  interface BadPromiseB {
                //      then(
                //          onfulfilled: (value: BadPromiseA) => any,
                //          onrejected: (error: any) => any): BadPromiseA;
                //  }
                //
                if error_node.is_some() {
                    self.error(
                        error_node,
                        diag::Type_is_referenced_directly_or_indirectly_in_the_fulfillment_callback_of_its_own_then_method,
                        args![],
                    );
                }
                return TypeId::NIL;
            }
            // Keep track of the type we're about to unwrap to avoid bad recursive promise types.
            // See the comments above for more information.
            self.awaited_type_stack.push(t);
            let awaited_type = self.get_awaited_type_no_alias_ex(
                promised_type,
                error_node,
                diagnostic_message,
                args,
            );
            self.awaited_type_stack.pop();
            return awaited_type;
        }
        // The type was not a promise, so it could not be unwrapped any further.
        // As long as the type does not have a callable "then" property, it is
        // safe to return the type; otherwise, an error is reported and we return
        // undefined.
        //
        // An example of a non-promise "thenable" might be:
        //
        //  await { then(): void {} }
        //
        // The "thenable" does not match the minimal definition for a promise. When
        // a Promise/A+-compatible or ES6 promise tries to adopt this value, the promise
        // will never settle. We treat this as an error to help flag an early indicator
        // of a runtime problem. If the user wants to return this value from an async
        // function, they would need to wrap it in some other value. If they want it to
        // be treated as a promise, they can cast to <any>.
        if self.is_thenable_type(t) {
            self.has_no_awaited_type();
            if error_node.is_some() {
                let mut diagnostic: Option<Diagnostic> = None;
                if this_type_for_error.is_some() {
                    let type_string = self.type_to_string_exported(t);
                    let this_string = self.type_to_string_exported(this_type_for_error);
                    diagnostic = Some(new_diagnostic_for_node(
                        error_node,
                        diag::The_this_context_of_type_0_is_not_assignable_to_method_s_this_of_type_1,
                        args![type_string, this_string],
                    ));
                }
                // `yield*` of an array of thenables in an async generator has no
                // message (`get_async_from_sync_iteration_types`). Go ends there.
                let message =
                    diagnostic_message.unwrap_or_else(|| crate::core::go_nil_dereference_at(0x0));
                self.add_diagnostic(new_diagnostic_chain_for_node(
                    diagnostic, error_node, message, args,
                ));
            }
            return TypeId::NIL;
        }
        t
    }

    // Go: checker/checker.go:32511 isAwaitedTypeInstantiation
    pub fn is_awaited_type_instantiation(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::CONDITIONAL) {
            let awaited_symbol = self.get_global_awaited_symbol_or_nil();
            let alias = t.alias();
            return awaited_symbol.is_some()
                && alias.is_some()
                && alias.symbol() == awaited_symbol
                && alias.type_arguments().len() == 1;
        }
        false
    }

    // Go: checker/checker.go:32519 isAwaitedTypeNeeded
    pub fn is_awaited_type_needed(&mut self, t: TypeId) -> bool {
        // If this is already an `Awaited<T>`, we shouldn't wrap it. This helps to avoid `Awaited<Awaited<T>>` in higher-order.
        if self.is_type_any(t) || self.is_awaited_type_instantiation(t) {
            return false;
        }
        // We only need `Awaited<T>` if `T` contains possibly non-primitive types.
        if self.is_generic_object_type(t) {
            let base_constraint = self.get_base_constraint_of_type(t);
            // We only need `Awaited<T>` if `T` is a type variable that has no base constraint, or the base constraint of `T` is `any`, `unknown`, `{}`, `object`,
            // or is promise-like.
            if base_constraint.is_some() {
                return base_constraint
                    .flags()
                    .intersects(TypeFlags::ANY_OR_UNKNOWN)
                    || self.is_empty_object_type(base_constraint)
                    || self.some_type(base_constraint, &mut |c: &mut Checker, t: TypeId| {
                        c.is_thenable_type(t)
                    });
            }
            return self.maybe_type_of_kind(t, TypeFlags::TYPE_VARIABLE);
        }
        false
    }

    // Go: checker/checker.go:32537 createAwaitedTypeIfNeeded
    pub fn create_awaited_type_if_needed(&mut self, t: TypeId) -> TypeId {
        // We wrap type `T` in `Awaited<T>` based on the following conditions:
        // - `T` is not already an `Awaited<U>`, and
        // - `T` is generic, and
        // - One of the following applies:
        //   - `T` has no base constraint, or
        //   - The base constraint of `T` is `any`, `unknown`, `object`, or `{}`, or
        //   - The base constraint of `T` is an object type with a callable `then` method.
        if self.is_awaited_type_needed(t) {
            let awaited_type = self.try_create_awaited_type(t);
            if awaited_type.is_some() {
                return awaited_type;
            }
        }
        t
    }

    // Go: checker/checker.go:32554 tryCreateAwaitedType
    pub fn try_create_awaited_type(&mut self, t: TypeId) -> TypeId {
        // Nothing to do if `Awaited<T>` doesn't exist
        let awaited_symbol = self.get_global_awaited_symbol();
        if awaited_symbol.is_some() {
            // Unwrap unions that may contain `Awaited<T>`, otherwise its possible to manufacture an `Awaited<Awaited<T> | U>` where
            // an `Awaited<T | U>` would suffice.
            let unwrapped = self.unwrap_awaited_type(t);
            return self.get_type_alias_instantiation(
                awaited_symbol,
                &[unwrapped],
                TypeAliasId::NIL,
            );
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:32566 unwrapAwaitedType
    // For a generic `Awaited<T>`, gets `T`.
    pub fn unwrap_awaited_type(&mut self, t: TypeId) -> TypeId {
        if t.flags().intersects(TypeFlags::UNION) {
            return self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.unwrap_awaited_type(t)
            });
        } else if self.is_awaited_type_instantiation(t) {
            return t.alias().type_arguments()[0];
        }
        t
    }

    // Go: checker/checker.go:32576 isThenableType
    pub fn is_thenable_type(&mut self, t: TypeId) -> bool {
        let constraint = self.get_base_constraint_or_type(t);
        if self.all_types_assignable_to_kind(constraint, TypeFlags::PRIMITIVE | TypeFlags::NEVER) {
            // primitive types cannot be considered "thenable" since they are not objects.
            return false;
        }
        let then_function = self.get_type_of_property_of_type(t, THEN);
        if then_function.is_nil() {
            return false;
        }
        let then_type = self.get_type_with_facts(then_function, TypeFacts::NE_UNDEFINED_OR_NULL);
        self.get_signatures_of_type(then_type, SignatureKind::CALL)
            .len()
            != 0
    }

    // Go: checker/checker.go:32585 getAwaitedTypeOfPromise
    pub fn get_awaited_type_of_promise(&mut self, t: TypeId) -> TypeId {
        self.get_awaited_type_of_promise_ex(t, Node::NIL, None, Vec::new())
    }

    // Go: checker/checker.go:32589 getAwaitedTypeOfPromiseEx
    pub fn get_awaited_type_of_promise_ex(
        &mut self,
        t: TypeId,
        error_node: Node,
        diagnostic_message: Option<&'static Message>,
        args: Vec<String>,
    ) -> TypeId {
        let promised_type = self.get_promised_type_of_promise_ex(t, error_node, None);
        if promised_type.is_some() {
            return self.get_awaited_type_ex(promised_type, error_node, diagnostic_message, args);
        }
        TypeId::NIL
    }

    // Go: checker/checker.go:32598 isSomeSymbolAssigned
    // Check if a parameter or catch variable (or their bindings elements) is assigned anywhere
    pub fn is_some_symbol_assigned(&mut self, root_declaration: Node) -> bool {
        self.is_some_symbol_assigned_worker(root_declaration.name())
    }

    // Go: checker/checker.go:32602 isSomeSymbolAssignedWorker
    pub fn is_some_symbol_assigned_worker(&mut self, node: Node) -> bool {
        if node.kind() == SyntaxKind::Identifier {
            let symbol = self.get_symbol_of_declaration(node.parent());
            return self.is_symbol_assigned(symbol);
        }
        node.elements()
            .iter()
            .any(|e| e.name().is_some() && self.is_some_symbol_assigned_worker(e.name()))
    }

    // Go: checker/checker.go:32618 getNarrowableTypeForReference
    pub fn get_narrowable_type_for_reference(
        &mut self,
        mut t: TypeId,
        reference: Node,
        check_mode: CheckMode,
    ) -> TypeId {
        if self.is_no_infer_type(t) {
            t = t.as_substitution_type().base_type();
        }
        // When the type of a reference is or contains an instantiable type with a union type constraint, and
        // when the reference is in a constraint position (where it is known we'll obtain the apparent type) or
        // has a contextual type containing no top-level instantiables (meaning constraints will determine
        // assignability), we substitute constraints for all instantiables in the type of the reference to give
        // control flow analysis an opportunity to narrow it further. For example, for a reference of a type
        // parameter type 'T extends string | undefined' with a contextual type 'string', we substitute
        // 'string | undefined' to give control flow analysis the opportunity to narrow to type 'string'.
        let substitute_constraints = !check_mode.intersects(CheckMode::INFERENTIAL)
            && self.some_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.is_generic_type_with_union_constraint(t)
            })
            && (self.is_constraint_position(t, reference)
                || self.has_contextual_type_with_no_generic_types(reference, check_mode));
        if substitute_constraints {
            return self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.get_base_constraint_or_type(t)
            });
        }
        t
    }

    // Go: checker/checker.go:32636 isConstraintPosition
    pub fn is_constraint_position(&mut self, t: TypeId, node: Node) -> bool {
        let parent = node.parent();
        // In an element access obj[x], we consider obj to be in a constraint position, except when obj is of
        // a generic type without a nullable constraint and x is a generic type. This is because when both obj
        // and x are of generic types T and K, we want the resulting type to be T[K].
        if is_property_access_expression(parent) || is_qualified_name(parent) {
            return true;
        }
        if (is_call_expression(parent) || is_new_expression(parent)) && parent.expression() == node
        {
            return true;
        }
        is_element_access_expression(parent)
            && parent.expression() == node
            && !(self.some_type(t, &mut |c: &mut Checker, t: TypeId| {
                c.is_generic_type_without_nullable_constraint(t)
            }) && {
                let index_type = self.get_type_of_expression(parent.argument_expression());
                self.is_generic_index_type(index_type)
            })
    }

    // Go: checker/checker.go:32646 isGenericTypeWithUnionConstraint
    pub fn is_generic_type_with_union_constraint(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            return t
                .types()
                .into_iter()
                .any(|t| self.is_generic_type_with_union_constraint(t));
        }
        if !t.flags().intersects(TypeFlags::INSTANTIABLE) {
            return false;
        }
        let constraint = self.get_base_constraint_or_type(t);
        constraint
            .flags()
            .intersects(TypeFlags::NULLABLE | TypeFlags::UNION)
    }

    // Go: checker/checker.go:32653 isGenericTypeWithoutNullableConstraint
    pub fn is_generic_type_without_nullable_constraint(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            return t
                .types()
                .into_iter()
                .any(|t| self.is_generic_type_without_nullable_constraint(t));
        }
        if !t.flags().intersects(TypeFlags::INSTANTIABLE) {
            return false;
        }
        let constraint = self.get_base_constraint_or_type(t);
        !self.maybe_type_of_kind(constraint, TypeFlags::NULLABLE)
    }

    // Go: checker/checker.go:32660 hasContextualTypeWithNoGenericTypes
    pub fn has_contextual_type_with_no_generic_types(
        &mut self,
        node: Node,
        check_mode: CheckMode,
    ) -> bool {
        // Computing the contextual type for a child of a JSX element involves resolving the type of the
        // element's tag name, so we exclude that here to avoid circularities.
        // If check mode has `CheckMode.RestBindingElement`, we skip binding pattern contextual types,
        // as we want the type of a rest element to be generic when possible.
        if (is_identifier(node)
            || is_property_access_expression(node)
            || is_element_access_expression(node))
            && !((is_jsx_opening_element(node.parent())
                || is_jsx_self_closing_element(node.parent()))
                && node.parent().tag_name() == node)
        {
            let context_flags = if check_mode.intersects(CheckMode::REST_BINDING_ELEMENT) {
                ContextFlags::SKIP_BINDING_PATTERNS
            } else {
                ContextFlags::NONE
            };
            let contextual_type = self.get_contextual_type(node, context_flags);
            if contextual_type.is_some() {
                return !self.is_generic_type(contextual_type);
            }
        }
        false
    }

    // Go: checker/checker.go:32675 getNonUndefinedType
    pub fn get_non_undefined_type(&mut self, t: TypeId) -> TypeId {
        let mut type_or_constraint = t;
        if self.some_type(t, &mut |c: &mut Checker, t: TypeId| {
            c.is_generic_type_with_undefined_constraint(t)
        }) {
            type_or_constraint = self.map_type(t, &mut |c: &mut Checker, t: TypeId| {
                if t.flags().intersects(TypeFlags::INSTANTIABLE) {
                    return c.get_base_constraint_or_type(t);
                }
                t
            });
        }
        self.get_type_with_facts(type_or_constraint, TypeFacts::NE_UNDEFINED)
    }

    // Go: checker/checker.go:32688 isGenericTypeWithUndefinedConstraint
    pub fn is_generic_type_with_undefined_constraint(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::INSTANTIABLE) {
            let constraint = self.get_base_constraint_of_type(t);
            if constraint.is_some() {
                return self.maybe_type_of_kind(constraint, TypeFlags::UNDEFINED);
            }
        }
        false
    }

    // Go: checker/checker.go:32698 getActualTypeVariable
    pub fn get_actual_type_variable(&mut self, t: TypeId) -> TypeId {
        let flags = t.flags();
        if flags.intersects(TypeFlags::SUBSTITUTION) {
            return self.get_actual_type_variable(t.as_substitution_type().base_type());
        }
        if flags.intersects(TypeFlags::INDEXED_ACCESS) {
            let t_object_type = t.object_type();
            let t_index_type = t.index_type();
            let object_type = self.get_actual_type_variable(t_object_type);
            let index_type = self.get_actual_type_variable(t_index_type);
            if object_type != t_object_type || index_type != t_index_type {
                return self.get_indexed_access_type(object_type, index_type);
            }
        }
        self.get_non_distributed_type_parameter(t)
    }

    // Go: checker/checker.go:32712 GetSymbolAtLocation
    pub fn get_symbol_at_location_exported(&mut self, node: Node) -> SymbolId {
        // !!!
        // const node = getParseTreeNode(nodeIn);

        // set ignoreErrors: true because any lookups invoked by the API shouldn't cause any new errors
        self.get_symbol_at_location(get_reparsed_node_for_node(node), true /*ignoreErrors*/)
    }

    // Go: checker/checker.go:32725 getSymbolAtLocation
    // Returns the symbol associated with a given AST node. Do *not* use this function in the checker itself! It should
    // be used only by the language service and external tools. The semantics of the function are deliberately "fuzzy"
    // and aim to just return *some* symbol for the node. To obtain the symbol associated with a node for type checking
    // purposes, use appropriate function for the context, e.g. `getResolvedSymbol` for an expression identifier,
    // `getSymbolOfDeclaration` for a declaration, etc.
    // PERF: Never inline: in the int98 PGO builds, PGO put a copy
    // of this body (about 17 KB hot) into the Effect rule
    // `run_stability_api_usage`, and effect with the plugin ran +0.85% more
    // cycles at flat instructions. Every checker caller calls it out of line.
    #[inline(never)]
    pub fn get_symbol_at_location(&mut self, node: Node, ignore_errors: bool) -> SymbolId {
        let kind = node.kind();
        if kind == SyntaxKind::SourceFile {
            if is_external_or_common_js_module(node) {
                return self.get_merged_symbol(node.symbol());
            }
            return SymbolId::NIL;
        }
        let parent = node.parent();
        // A `@template` parameter of a `@callback` has no parent, also in Go.
        if parent.is_nil() {
            go_nil_dereference();
        }
        let grand_parent = parent.parent();

        if node.flags().intersects(NodeFlags::IN_WITH_STATEMENT) {
            // We cannot answer semantic questions within a with block, do not proceed any further
            return SymbolId::NIL;
        }

        if is_declaration_name_or_import_property_name(node) {
            // This is a declaration, call getSymbolOfNode
            let parent_symbol = self.get_symbol_of_declaration(parent);
            if matches!(
                parent.kind(),
                SyntaxKind::ImportSpecifier | SyntaxKind::ExportSpecifier
            ) && parent.property_name() == node
            {
                return self.get_immediate_aliased_symbol(parent_symbol);
            }
            return parent_symbol;
        } else if is_literal_computed_property_declaration_name(node) {
            return self.get_symbol_of_declaration(grand_parent);
        }

        if kind == SyntaxKind::Identifier {
            if is_in_right_side_of_import_or_export_assignment(node) {
                return self.get_symbol_of_name_or_property_access_expression(node);
            } else if parent.kind() == SyntaxKind::BindingElement
                && grand_parent.kind() == SyntaxKind::ObjectBindingPattern
                && node == parent.property_name()
            {
                let type_of_pattern = self.get_type_of_node(grand_parent);
                let property_declaration = self.get_property_of_type(type_of_pattern, node.text());
                if property_declaration.is_some() {
                    return property_declaration;
                }
            } else if parent.kind() == SyntaxKind::MetaProperty && parent.name() == node {
                let keyword_token = parent.keyword_token();
                if keyword_token == SyntaxKind::NewKeyword && node.text() == "target" {
                    // `target` in `new.target`
                    let t = self.check_new_target_meta_property(parent);
                    return t.symbol();
                }
                // The `meta` in `import.meta` could be given `getTypeOfNode(parent).symbol` (the `ImportMeta` interface symbol), but
                // we have a fake expression type made for other reasons already, whose transient `meta`
                // member should more exactly be the kind of (declarationless) symbol we want.
                // (See #44364 and #45031 for relevant implementation PRs)
                if keyword_token == SyntaxKind::ImportKeyword && node.text() == "meta" {
                    let t = self.get_global_import_meta_expression_type();
                    let resolved = self.resolve_structured_type_members(t);
                    return self.get_member(resolved, "meta");
                }
                // no other meta properties are valid syntax, thus no others should have symbols
                return SymbolId::NIL;
            } else if parent.kind() == SyntaxKind::JsDocParameterTag && parent.name() == node {
                let fn_ = get_node_at_position(get_source_file_of_node(node), node.pos(), false);
                if fn_.is_some() && is_function_like(fn_) {
                    for param in fn_.parameters() {
                        if is_identifier(param.name()) && param.name().text() == node.text() {
                            return self.get_symbol_of_node(param);
                        }
                    }
                }
            }
        }

        match kind {
            SyntaxKind::Identifier
            | SyntaxKind::PrivateIdentifier
            | SyntaxKind::PropertyAccessExpression
            | SyntaxKind::QualifiedName
            | SyntaxKind::ThisKeyword
            | SyntaxKind::ThisType => {
                // PORT: Go `fallthrough` from the name kinds into ThisKeyword, then into ThisType.
                if matches!(
                    kind,
                    SyntaxKind::Identifier
                        | SyntaxKind::PrivateIdentifier
                        | SyntaxKind::PropertyAccessExpression
                        | SyntaxKind::QualifiedName
                ) && !is_this_in_type_query(node)
                {
                    return self.get_symbol_of_name_or_property_access_expression(node);
                }
                if kind != SyntaxKind::ThisType {
                    let container = self.get_this_container(
                        node, false, /*includeArrowFunctions*/
                        false, /*includeClassComputedPropertyName*/
                    );
                    if is_function_like(container) {
                        let sig = self.get_signature_from_declaration(container);
                        let this_parameter = sig.this_parameter();
                        if this_parameter.is_some() {
                            return this_parameter;
                        }
                    }
                    if is_in_expression_context(node) {
                        let t = self.check_expression(node);
                        return t.symbol();
                    }
                }
                let t = self.get_type_from_this_type_node(node);
                t.symbol()
            }
            SyntaxKind::SuperKeyword => {
                let t = self.check_expression(node);
                t.symbol()
            }
            SyntaxKind::ConstructorKeyword => {
                // constructor keyword for an overload, should take us to the definition if it exist
                if parent.is_some() && parent.kind() == SyntaxKind::Constructor {
                    return parent.parent().symbol();
                }
                SymbolId::NIL
            }
            SyntaxKind::StringLiteral
            | SyntaxKind::NoSubstitutionTemplateLiteral
            | SyntaxKind::NumericLiteral => {
                // PORT: Go `fallthrough` from the string literal kinds into NumericLiteral.
                if kind != SyntaxKind::NumericLiteral {
                    // 1). import x = require("./mo/*gotToDefinitionHere*/d")
                    // 2). External module name in an import declaration
                    // 3). Require in Javascript
                    // 4). type A = import("./f/*gotToDefinitionHere*/oo")
                    if (is_external_module_import_equals_declaration(grand_parent)
                        && get_external_module_import_equals_declaration_expression(grand_parent)
                            == node)
                        || ((parent.kind() == SyntaxKind::ImportDeclaration
                            || parent.kind() == SyntaxKind::JsImportDeclaration
                            || parent.kind() == SyntaxKind::ExportDeclaration)
                            && get_external_module_name(parent) == node)
                        || is_variable_declaration_initialized_to_require(grand_parent)
                        || is_import_call(parent)
                        || (is_literal_type_node(parent)
                            && is_literal_import_type_node(grand_parent)
                            && grand_parent.argument() == parent)
                    {
                        let import_attributes_type =
                            self.get_import_attributes_type_for_module_specifier(node);
                        return self.resolve_external_module_name(
                            node,
                            node,
                            ignore_errors,
                            import_attributes_type,
                        );
                    }
                    if is_call_expression(parent)
                        && is_bindable_object_define_property_call(parent)
                        && parent.arguments().get(1) == node
                    {
                        return self.get_symbol_of_declaration(parent);
                    }
                }
                // index access
                let mut object_type = TypeId::NIL;
                if is_element_access_expression(parent) {
                    if parent.argument_expression() == node {
                        object_type = self.get_type_of_expression(parent.expression());
                    }
                } else if is_literal_type_node(parent) && is_indexed_access_type_node(grand_parent)
                {
                    object_type = self.get_type_from_type_node(grand_parent.object_type());
                }

                if object_type.is_some() {
                    return self.get_property_of_type(object_type, node.text());
                }
                SymbolId::NIL
            }
            SyntaxKind::DefaultKeyword
            | SyntaxKind::FunctionKeyword
            | SyntaxKind::EqualsGreaterThanToken
            | SyntaxKind::ClassKeyword => self.get_symbol_of_node(node.parent()),
            SyntaxKind::ImportType => {
                if is_literal_import_type_node(node) {
                    return self.get_symbol_at_location(node.argument().literal(), ignore_errors);
                }
                SymbolId::NIL
            }
            SyntaxKind::ExportKeyword => {
                if is_export_assignment(parent) {
                    if parent.symbol().is_nil() {
                        panic!("Symbol should be defined");
                    }
                    return parent.symbol();
                }
                SymbolId::NIL
            }
            SyntaxKind::ImportKeyword | SyntaxKind::NewKeyword => {
                // PORT: Go `fallthrough` from ImportKeyword into NewKeyword.
                // ts#63915, Go N' checker.go:32282
                if kind == SyntaxKind::ImportKeyword && is_import_phase_meta_property(node.parent())
                {
                    return SymbolId::NIL;
                }
                if is_meta_property(parent) {
                    let t = self.check_meta_property_keyword(parent);
                    return t.symbol();
                }
                SymbolId::NIL
            }
            SyntaxKind::InstanceOfKeyword => {
                if is_binary_expression(parent) {
                    let t = self.get_type_of_expression(parent.right());
                    let has_instance_method_type =
                        self.get_symbol_has_instance_method_of_object_type(t);
                    if has_instance_method_type.is_some()
                        && has_instance_method_type.symbol().is_some()
                    {
                        return has_instance_method_type.symbol();
                    }
                    return t.symbol();
                }
                SymbolId::NIL
            }
            SyntaxKind::MetaProperty => {
                let t = self.check_expression(node);
                t.symbol()
            }
            SyntaxKind::JsxNamespacedName => {
                // PORT: Go `fallthrough` into default, which returns nil.
                if is_jsx_tag_name(node) && is_jsx_intrinsic_tag_name(node) {
                    let symbol = self.get_intrinsic_tag_symbol(node.parent());
                    if symbol == self.unknown_symbol {
                        return SymbolId::NIL;
                    }
                    return symbol;
                }
                SymbolId::NIL
            }
            _ => SymbolId::NIL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `aliases` as `type T<i> = <alias>;` lines of `a.ts` in a new
    /// project (`type T<i><alias>;` for an alias that starts with `<`, so it
    /// can have type parameters), with `strictNullChecks` set to `strict`,
    /// and runs `f` on the checker of `a.ts` with the type of each alias, in
    /// order.
    fn with_alias_types<R: Send + 'static>(
        label: &str,
        aliases: &[&str],
        strict: bool,
        f: impl FnOnce(&mut Checker, &[TypeId]) -> R + Send + 'static,
    ) -> R {
        let dir =
            std::env::temp_dir().join(format!("ts_goport_{label}_{strict}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source: String = aliases
            .iter()
            .enumerate()
            .map(|(i, alias)| {
                if alias.starts_with('<') {
                    format!("type T{i}{alias};\n")
                } else {
                    format!("type T{i} = {alias};\n")
                }
            })
            .collect();
        std::fs::write(dir.join("a.ts"), source).unwrap();
        std::fs::write(
            dir.join("tsconfig.json"),
            format!(
                r#"{{ "compilerOptions": {{ "strictNullChecks": {strict}, "target": "es2020", "types": [] }}, "files": ["a.ts"] }}"#
            ),
        )
        .unwrap();
        let config = dir.join("tsconfig.json");
        let program = crate::program::try_load_version(&config.to_string_lossy(), |_| {})
            .unwrap_or_else(|e| panic!("cannot load {}: {e}", config.display()));
        let _ = std::fs::remove_dir_all(&dir);
        let scope = crate::core::enter_program(Some(program));
        let file = program
            .source_files()
            .find(|file| file.info.file_name().ends_with("/a.ts"))
            .expect("a.ts is not in the program")
            .root;
        let result = crate::program::with_type_checker_for_file(file, move |checker| {
            let types: Vec<TypeId> = file
                .statements()
                .iter()
                .map(|alias| checker.get_type_from_type_node(alias.type_()))
                .collect();
            f(checker, &types)
        });
        drop(scope);
        crate::program::release_program(program);
        result
    }

    /// Go `getStringLiteralType` (checker.go:25839) keys its map on the
    /// value. Here the key is the name (`goport_cell::atom`), and the table
    /// of the names finds a text by its hash. Two texts with one hash have
    /// types of their own. A long text has one type for its node and for its
    /// name.
    #[test]
    fn string_literal_types_compare_values_in_a_hash_bucket() {
        let mut texts = FxHashMap::default();
        let (a, b) = (0..)
            .find_map(|i| {
                let text = format!("text {i}");
                let hash = goport_cell::atom::hash_text(text.as_bytes());
                Some((texts.insert(hash, text.clone())?, text))
            })
            .expect("two texts with one hash");
        let texts = [a, b, "x".repeat(2000)];
        let aliases = texts.each_ref().map(|text| format!("\"{text}\""));
        let aliases = aliases.each_ref().map(String::as_str);
        let got = with_alias_types("strlit_bucket", &aliases, true, move |checker, types| {
            let values = types
                .iter()
                .map(|&t| checker.get_string_literal_value(t).to_string());
            assert_eq!(values.collect::<Vec<_>>(), texts);
            texts.map(|text| checker.get_string_literal_type(text.as_str())) == *types
        });
        assert!(got);
    }

    /// Go `maybeTypeOfKind` recurses into a union or intersection
    /// constituent (checker.go:28140). unionfn1 tests the flags of other
    /// constituents in its loop.
    #[test]
    fn maybe_type_of_kind_looks_into_nested_constituents() {
        let aliases = [
            "(string & { a: 1 }) | { b: 1 }",
            "{ a: 1 } | { b: 1 }",
            "number | { b: 1 }",
        ];
        let got = with_alias_types("maybe_kind", &aliases, true, |checker, types| {
            types
                .iter()
                .map(|&t| {
                    (
                        checker.maybe_type_of_kind(t, TypeFlags::STRING),
                        checker.maybe_type_of_kind(t, TypeFlags::NUMBER),
                    )
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(got, [(true, false), (false, false), (false, true)]);
    }

    /// Go `getTypeFactsWorker` (checker.go:31531) and
    /// `getIntersectionTypeFacts` (:31602) for each arm, with and without
    /// `strictNullChecks`. unionfn1 split the switch in two and reads
    /// union and intersection constituents in its own loops.
    #[test]
    fn type_facts_match_go_arms() {
        type F = TypeFacts;
        let object = |strict: bool| {
            if strict {
                F::OBJECT_STRICT_FACTS
            } else {
                F::OBJECT_FACTS
            }
        };
        let function = |strict: bool| {
            if strict {
                F::FUNCTION_STRICT_FACTS
            } else {
                F::FUNCTION_FACTS
            }
        };
        // (alias, facts with strictNullChecks, facts without).
        let cases = [
            ("string", F::STRING_STRICT_FACTS, F::STRING_FACTS),
            (
                r#""" | "a""#,
                F::EMPTY_STRING_STRICT_FACTS | F::NON_EMPTY_STRING_STRICT_FACTS,
                F::EMPTY_STRING_FACTS | F::NON_EMPTY_STRING_FACTS,
            ),
            (
                "`a${string}`",
                F::NON_EMPTY_STRING_STRICT_FACTS,
                F::NON_EMPTY_STRING_FACTS,
            ),
            ("number", F::NUMBER_STRICT_FACTS, F::NUMBER_FACTS),
            (
                "0 | 1",
                F::ZERO_NUMBER_STRICT_FACTS | F::NON_ZERO_NUMBER_STRICT_FACTS,
                F::ZERO_NUMBER_FACTS | F::NON_ZERO_NUMBER_FACTS,
            ),
            ("bigint", F::BIG_INT_STRICT_FACTS, F::BIG_INT_FACTS),
            (
                "0n | 1n",
                F::ZERO_BIG_INT_STRICT_FACTS | F::NON_ZERO_BIG_INT_STRICT_FACTS,
                F::ZERO_BIG_INT_FACTS | F::NON_ZERO_BIG_INT_FACTS,
            ),
            ("boolean", F::BOOLEAN_STRICT_FACTS, F::BOOLEAN_FACTS),
            ("false", F::FALSE_STRICT_FACTS, F::FALSE_FACTS),
            ("true", F::TRUE_STRICT_FACTS, F::TRUE_FACTS),
            (
                r#""" | 0 | 0n | false | "a""#,
                F::EMPTY_STRING_STRICT_FACTS
                    | F::ZERO_NUMBER_STRICT_FACTS
                    | F::ZERO_BIG_INT_STRICT_FACTS
                    | F::FALSE_STRICT_FACTS
                    | F::NON_EMPTY_STRING_STRICT_FACTS,
                F::EMPTY_STRING_FACTS
                    | F::ZERO_NUMBER_FACTS
                    | F::ZERO_BIG_INT_FACTS
                    | F::FALSE_FACTS
                    | F::NON_EMPTY_STRING_FACTS,
            ),
            ("void", F::VOID_FACTS, F::VOID_FACTS),
            ("undefined", F::UNDEFINED_FACTS, F::UNDEFINED_FACTS),
            ("null", F::NULL_FACTS, F::NULL_FACTS),
            ("symbol", F::SYMBOL_STRICT_FACTS, F::SYMBOL_FACTS),
            ("object", object(true), object(false)),
            ("never", F::NONE, F::NONE),
            ("unknown", F::UNKNOWN_FACTS, F::UNKNOWN_FACTS),
            ("{}", F::EMPTY_OBJECT_STRICT_FACTS, F::EMPTY_OBJECT_FACTS),
            ("{ a: 1 }", object(true), object(false)),
            ("() => void", function(true), function(false)),
            // A primitive in an intersection: the object constituent is ignored.
            (
                r#"string & { __kind: "name" }"#,
                F::STRING_STRICT_FACTS,
                F::STRING_FACTS,
            ),
            // No primitive: facts are or-ed and and-ed by the two masks.
            (
                "{ a: 1 } & (() => void)",
                ((object(true) | function(true)) & F::OR_FACTS_MASK)
                    | (object(true) & function(true) & F::AND_FACTS_MASK),
                ((object(false) | function(false)) & F::OR_FACTS_MASK)
                    | (object(false) & function(false) & F::AND_FACTS_MASK),
            ),
            // The base constraint step: a constraint, and none (unknown).
            (
                r#"<X extends "" | 0> = X"#,
                F::EMPTY_STRING_STRICT_FACTS | F::ZERO_NUMBER_STRICT_FACTS,
                F::EMPTY_STRING_FACTS | F::ZERO_NUMBER_FACTS,
            ),
            ("<X> = X", F::UNKNOWN_FACTS, F::UNKNOWN_FACTS),
            // An intersection constituent of a union.
            (
                "(string & { a: 1 }) | number",
                F::STRING_STRICT_FACTS | F::NUMBER_STRICT_FACTS,
                F::STRING_FACTS | F::NUMBER_FACTS,
            ),
        ];
        let aliases: Vec<&str> = cases.iter().map(|case| case.0).collect();
        for strict in [true, false] {
            let got = with_alias_types("type_facts", &aliases, strict, |checker, types| {
                types
                    .iter()
                    .map(|&t| checker.get_type_facts(t, TypeFacts::ALL))
                    .collect::<Vec<_>>()
            });
            assert_eq!(got.len(), cases.len());
            for (case, got) in cases.iter().zip(got) {
                let want = if strict { case.1 } else { case.2 };
                assert_eq!(
                    got.0, want.0,
                    "facts of {} (strictNullChecks {strict})",
                    case.0
                );
            }
        }
    }

    /// Go `getIntersectionTypeFacts` (checker.go:31667) where chkfacts1's
    /// first walk takes some members and its second walk the others: a
    /// primitive after an object, a member that needs its constraint, and a
    /// caller that needs no object facts.
    #[test]
    fn intersection_type_facts_match_go() {
        type F = TypeFacts;
        let aliases = [
            r#"{ __kind: "name" } & string"#,
            "<X extends string> = { a: 1 } & X",
            "{ a: 1 } & { b: 1 }",
        ];
        for strict in [true, false] {
            let (object, string) = if strict {
                (F::OBJECT_STRICT_FACTS, F::STRING_STRICT_FACTS)
            } else {
                (F::OBJECT_FACTS, F::STRING_FACTS)
            };
            let both =
                ((object | string) & F::OR_FACTS_MASK) | (object & string & F::AND_FACTS_MASK);
            // Go's object arm gives none when the caller needs none of the
            // object facts.
            let possible = if strict {
                F::EMPTY_OBJECT_STRICT_FACTS | F::FUNCTION_STRICT_FACTS | F::OBJECT_STRICT_FACTS
            } else {
                F::EMPTY_OBJECT_FACTS | F::FUNCTION_FACTS | F::OBJECT_FACTS
            };
            let needs = F::EQ_UNDEFINED;
            let object_for_needs = if needs.intersects(possible) {
                object
            } else {
                F::NONE
            };
            let objects = ((object_for_needs & F::OR_FACTS_MASK)
                | (object_for_needs & F::AND_FACTS_MASK))
                & needs;
            let got = with_alias_types("isect_facts", &aliases, strict, move |checker, types| {
                vec![
                    checker.get_type_facts(types[0], F::ALL),
                    checker.get_intersection_type_facts(types[1], F::ALL),
                    // The base constraint of the intersection is
                    // `{ a: 1 } & string`.
                    checker.get_type_facts(types[1], F::ALL),
                    checker.get_type_facts(types[2], F::ALL),
                    checker.get_type_facts(types[2], needs),
                ]
            });
            assert_eq!(
                got,
                [string, both, string, object, objects],
                "strictNullChecks {strict}"
            );
        }
    }

    /// Go `getBaseConstraintOfType` (checker.go:27970) gives the same
    /// constraint before and after it is resolved (chkfacts1 reads a
    /// resolved one inline): a constraint, none, a circular one and an
    /// intersection (its own constraint).
    #[test]
    fn base_constraint_of_type_when_resolved() {
        let aliases = [
            "<X extends string> = X",
            "<X> = X",
            "<X extends Y, Y extends X> = X",
            "{ a: 1 } & { b: 2 }",
        ];
        let got = with_alias_types("base_constraint", &aliases, true, |checker, types| {
            let string_type = checker.string_type;
            types
                .iter()
                .map(|&t| {
                    let first = checker.get_base_constraint_of_type(t);
                    let second = checker.get_base_constraint_of_type(t);
                    assert_eq!(first, second);
                    if first.is_nil() {
                        "none"
                    } else if first == string_type {
                        "string"
                    } else if first == t {
                        "itself"
                    } else {
                        "other"
                    }
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(got, ["string", "none", "none", "itself"]);
    }
}
