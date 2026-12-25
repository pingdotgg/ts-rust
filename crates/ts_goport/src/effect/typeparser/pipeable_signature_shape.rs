//! Port of Effect-TS/tsgo `internal/typeparser/pipeable_signature_shape.go` at
//! `@effect/tsgo@0.76.2` (`5902600c`): has a signature that takes the subject
//! last, as `(f) => (self) => R`, the same types as `(self, f) => R`?

use crate::effect::typeparser::checker_integration as known;
use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::small::SmallVec;

/// Go `pipeableShapeMaxDepth`, `pipeableShapeMaxWork` and
/// `pipeableShapeMaxUnionSearch`.
const MAX_DEPTH: i32 = 64;
const MAX_WORK: i32 = 4096;
const MAX_UNION_SEARCH: i32 = 128;

// Go: typeparser/pipeable_signature_shape.go rawSignature
pub fn raw_signature(mut signature: SignatureId) -> SignatureId {
    while signature.target().is_some() {
        signature = signature.target();
    }
    signature
}

// Go: typeparser/pipeable_signature_shape.go comparePipeableSignatureTypesWith
/// `subject` is the place of the parameter of `data_first` that `candidate`
/// takes last. `of_self`: `candidate` has one more type parameter, for the type
/// of the subject, as `<S>(f) => (self: S) => ..` for `<A>(self: Box<A>, f) => ..`.
pub(super) fn compare_pipeable_signatures(
    c: &mut Checker,
    data_first: SignatureId,
    candidate: SignatureId,
    subject: usize,
    of_self: bool,
) -> bool {
    let (left, right) = (data_first.parameters(), candidate.parameters());
    if subject >= left.len()
        || of_self && !is_likely_self_parameter(left[subject])
        || right.len() != left.len() - 1
    {
        return false;
    }
    let candidate_return = c.get_return_type_of_signature_exported(candidate);
    if candidate_return.is_nil() {
        return false;
    }
    let returned = c.get_signatures_of_type(candidate_return, SignatureKind::CALL);
    let &[returned] = &returned[..] else {
        return false;
    };
    if returned.target().is_some()
        || returned.parameters().len() != 1
        || returned.has_rest_parameter()
    {
        return false;
    }
    let returned_subject = returned.parameters()[0];
    if of_self && !is_likely_self_parameter(returned_subject) {
        return false;
    }
    let mut matcher = Matcher {
        of_self,
        ..Matcher::default()
    };
    bind(&mut matcher.left, &data_first.type_parameters());
    bind(&mut matcher.right, &candidate.type_parameters());
    bind(&mut matcher.right, &returned.type_parameters());
    if matcher.right.len() != matcher.left.len() + usize::from(of_self) {
        return false;
    }
    let others = (0..left.len()).filter(|&i| i != subject);
    for (right_index, left_index) in others.enumerate() {
        let left_rest = left_index == left.len() - 1 && data_first.has_rest_parameter();
        let right_rest = right_index == right.len() - 1 && candidate.has_rest_parameter();
        if left_rest != right_rest
            || !matcher.compare_parameter(c, left[left_index], right[right_index], 0)
        {
            return false;
        }
    }
    if !matcher.compare_subject(c, left[subject], returned_subject) {
        return false;
    }
    let same_result = if matcher.is_constrained_self(c, returned_subject) {
        // `Array.sort` gives `ReadonlyArray.With<S, ReadonlyArray.Infer<S>>` in
        // the one form and `Array<A>` in the other. Nothing compares these two:
        // it is enough that the result has the type of the subject in it.
        let result = c.get_return_type_of_signature_exported(returned);
        mentions_type(result, matcher.extra, 0)
    } else {
        matcher.compare_returned(c, data_first, returned, 0)
    };
    same_result && matcher.compare_type_parameters(c)
}

/// The type of a subject without a check around it, as `S extends string ?
/// never : S`.
// Go: typeparser/pipeable_signature_shape.go selfTypeIgnoringGuard
fn without_guard(c: &mut Checker, t: TypeId) -> TypeId {
    if t.flags().intersects(TypeFlags::CONDITIONAL) && t.alias().is_nil() {
        return c.get_false_type_of_conditional_type(t);
    }
    t
}

/// `t` is `parameter`, or has it in an argument of its alias or in a member.
// Go: typeparser/pipeable_signature_shape.go typeMentionsBinder
fn mentions_type(t: TypeId, parameter: TypeId, depth: i32) -> bool {
    if t.is_nil() || parameter.is_nil() || depth > MAX_DEPTH {
        return false;
    }
    let mentioned = |types: List<TypeId>| {
        let mut types = types.into_iter();
        types.any(|t| mentions_type(t, parameter, depth + 1))
    };
    let is_list = t
        .flags()
        .intersects(TypeFlags::UNION | TypeFlags::INTERSECTION);
    t == parameter || mentioned(t.alias().type_arguments()) || is_list && mentioned(t.types())
}

/// Go `signatureTypeMatcher`: the type parameters of the two signatures, and
/// which of them are the same.
#[derive(Default)]
struct Matcher {
    left: Vec<TypeId>,
    right: Vec<TypeId>,
    pairs: Vec<(TypeId, TypeId)>,
    /// `right` has one more type parameter, for the type of the subject.
    of_self: bool,
    /// That type parameter, and what it stands for on the left. Nil before it
    /// is found.
    extra: TypeId,
    extra_target: TypeId,
    /// The extra type parameter has the type of the subject as its constraint.
    has_constrained_extra: bool,
    /// In the constraints and defaults, `extra` can stand for each type.
    is_extra_any: bool,
    /// The types that are compared now.
    active: Vec<(TypeId, TypeId)>,
    work: i32,
    union_search: i32,
}

fn bind(bound: &mut Vec<TypeId>, types: &[TypeId]) {
    for &t in types {
        if t.flags().intersects(TypeFlags::TYPE_PARAMETER) && !bound.contains(&t) {
            bound.push(t);
        }
    }
}

fn is_optional(symbol: SymbolId) -> bool {
    symbol.flags().intersects(SymbolFlags::OPTIONAL)
}

impl Matcher {
    /// Runs `compare`. When it says no, what it found is forgotten.
    ///
    /// PORT: Go compares with a copy of the matcher, and keeps the copy when the
    /// answer is yes.
    fn attempt(&mut self, compare: &mut dyn FnMut(&mut Self) -> bool) -> bool {
        let (left, right, pairs) = (self.left.len(), self.right.len(), self.pairs.len());
        let extra = (self.extra, self.extra_target);
        let is_same = compare(self);
        if !is_same {
            self.left.truncate(left);
            self.right.truncate(right);
            self.pairs.truncate(pairs);
            (self.extra, self.extra_target) = extra;
        }
        is_same
    }

    // Go: typeparser/pipeable_signature_shape.go compareSubjectParameter
    fn compare_subject(&mut self, c: &mut Checker, left: SymbolId, right: SymbolId) -> bool {
        if !self.of_self || is_optional(left) != is_optional(right) {
            return self.compare_parameter(c, left, right, 0);
        }
        let right = c.get_type_of_symbol_exported(right);
        let right = without_guard(c, right);
        let left = c.get_type_of_symbol_exported(left);
        self.compare_type(c, left, right, 1)
    }

    /// The subject `returned` is of the extra type parameter itself, and the
    /// constraint of that is the type that it stands for.
    // Go: typeparser/pipeable_signature_shape.go matchConstrainedSelfBinder
    fn is_constrained_self(&mut self, c: &mut Checker, returned: SymbolId) -> bool {
        if self.extra.is_nil() {
            return false;
        }
        let t = c.get_type_of_symbol_exported(returned);
        let t = without_guard(c, t);
        if known::non_distributed(c, t) != self.extra {
            return false;
        }
        let constraint = c.get_constraint_of_type_parameter_exported(self.extra);
        if constraint.is_nil()
            || c.get_default_from_type_parameter_exported(self.extra)
                .is_some()
        {
            return false;
        }
        let target = self.extra_target;
        self.has_constrained_extra =
            self.attempt(&mut |matcher| matcher.compare_type(c, target, constraint, 1));
        self.has_constrained_extra
    }

    // Go: typeparser/pipeable_signature_shape.go compareParameter
    fn compare_parameter(
        &mut self,
        c: &mut Checker,
        left: SymbolId,
        right: SymbolId,
        depth: i32,
    ) -> bool {
        if is_optional(left) != is_optional(right) {
            return false;
        }
        let left = c.get_type_of_symbol_exported(left);
        let right = c.get_type_of_symbol_exported(right);
        self.compare_type(c, left, right, depth + 1)
    }

    fn compare_returned(
        &mut self,
        c: &mut Checker,
        left: SignatureId,
        right: SignatureId,
        depth: i32,
    ) -> bool {
        let left = c.get_return_type_of_signature_exported(left);
        let right = c.get_return_type_of_signature_exported(right);
        self.compare_type(c, left, right, depth)
    }

    // Go: typeparser/pipeable_signature_shape.go compareType
    fn compare_type(&mut self, c: &mut Checker, left: TypeId, right: TypeId, depth: i32) -> bool {
        let left = known::non_distributed(c, left);
        let right = known::non_distributed(c, right);
        if left.is_nil() || right.is_nil() || left == right || depth > MAX_DEPTH {
            return left == right && left.is_some();
        }
        self.work += 1;
        if self.work > MAX_WORK {
            return false;
        }
        let base = no_infer_base_type(c, left);
        if base.is_some() {
            return self.compare_type(c, base, right, depth + 1);
        }
        let base = no_infer_base_type(c, right);
        if base.is_some() {
            return self.compare_type(c, left, base, depth + 1);
        }
        if self.can_be_extra(left, right) {
            return self.compare_extra(left, right);
        }
        if self.active.contains(&(left, right)) {
            return true;
        }
        self.active.push((left, right));
        let is_same = self.compare_parts(c, left, right, depth);
        self.active.pop();
        is_same
    }

    fn compare_parts(&mut self, c: &mut Checker, left: TypeId, right: TypeId, depth: i32) -> bool {
        let (left_alias, right_alias) = (left.alias(), right.alias());
        if left_alias.is_some() || right_alias.is_some() {
            return same_symbol_reference(c, left_alias.symbol(), right_alias.symbol())
                && self.compare_types(
                    c,
                    &left_alias.type_arguments(),
                    &right_alias.type_arguments(),
                    depth + 1,
                );
        }
        let flags = left.flags();
        if flags.intersects(TypeFlags::TYPE_PARAMETER)
            && right.flags().intersects(TypeFlags::TYPE_PARAMETER)
        {
            return self.compare_type_parameter(c, left, right);
        }
        if flags != right.flags() {
            return false;
        }
        if flags.intersects(TypeFlags::UNION) {
            let (left, right) = (left.types(), right.types());
            return left.len() == right.len()
                && self.compare_union(c, &left, &right, &mut Vec::new(), depth + 2);
        }
        if flags.intersects(TypeFlags::OBJECT) {
            return self.compare_object(c, left, right, depth + 1);
        }
        let is_named = flags
            .intersects(TypeFlags::STRING_MAPPING | TypeFlags::UNIQUE_ES_SYMBOL | TypeFlags::ENUM);
        let is_literal = flags.intersects(TypeFlags::LITERAL);
        if is_named || is_literal && (left.symbol().is_some() || right.symbol().is_some()) {
            if !same_symbol_reference(c, left.symbol(), right.symbol()) {
                return false;
            }
        }
        if is_literal
            && left.as_literal_type().literal_value() != right.as_literal_type().literal_value()
        {
            return false;
        }
        let is_template = flags.intersects(TypeFlags::TEMPLATE_LITERAL);
        if is_template
            && *left.as_template_literal_type().texts() != *right.as_template_literal_type().texts()
        {
            return false;
        }
        let is_list = is_template || flags.intersects(TypeFlags::INTERSECTION);
        let depth_of_parts = depth + i32::from(is_list);
        if !self.compare_types(c, &parts_of(c, left), &parts_of(c, right), depth_of_parts) {
            return false;
        }
        if flags.intersects(TypeFlags::CONDITIONAL) {
            for branch in [
                Checker::get_true_type_of_conditional_type,
                Checker::get_false_type_of_conditional_type,
            ] {
                let (left, right) = (branch(c, left), branch(c, right));
                if !self.compare_type(c, left, right, depth + 1) {
                    return false;
                }
            }
        }
        true
    }

    /// `right` is a type parameter of the signature for `pipe` with no partner,
    /// and `left` is another type.
    // Go: typeparser/pipeable_signature_shape.go compareExtraBinder
    fn can_be_extra(&self, left: TypeId, right: TypeId) -> bool {
        let is_parameter = |t: TypeId| t.flags().intersects(TypeFlags::TYPE_PARAMETER);
        self.of_self
            && is_parameter(right)
            && !is_parameter(left)
            && self.right.contains(&right)
            && self.pairs.iter().all(|pair| pair.1 != right)
    }

    fn compare_extra(&mut self, left: TypeId, right: TypeId) -> bool {
        if self.extra.is_nil() && !self.is_extra_any {
            (self.extra, self.extra_target) = (right, left);
        }
        right == self.extra && (self.is_extra_any || left == self.extra_target)
    }

    // Go: typeparser/pipeable_signature_shape.go compareTypeParameter
    fn compare_type_parameter(&mut self, c: &mut Checker, left: TypeId, right: TypeId) -> bool {
        if right == self.extra {
            return false;
        }
        let is_bound = self.left.contains(&left);
        if is_bound != self.right.contains(&right) {
            return false;
        }
        if !is_bound {
            return same_symbol_reference(c, left.symbol(), right.symbol());
        }
        for &pair in &self.pairs {
            if pair.0 == left || pair.1 == right {
                return pair == (left, right);
            }
        }
        self.pairs.push((left, right));
        true
    }

    // Go: typeparser/pipeable_signature_shape.go compareObject
    fn compare_object(&mut self, c: &mut Checker, left: TypeId, right: TypeId, depth: i32) -> bool {
        let (left_flags, right_flags) = (left.object_flags(), right.object_flags());
        // One of these flags on one type only makes the types different.
        for (flag, is_known) in [
            (ObjectFlags::MAPPED, true),
            (ObjectFlags::REVERSE_MAPPED, false),
            (ObjectFlags::EVOLVING_ARRAY, false),
            (ObjectFlags::INSTANTIATION_EXPRESSION_TYPE, false),
            (ObjectFlags::REFERENCE, true),
            (ObjectFlags::ANONYMOUS, true),
        ] {
            let (left_has, right_has) = (left_flags.intersects(flag), right_flags.intersects(flag));
            if left_has != right_has || left_has && !is_known {
                return false;
            }
            if !left_has {
                continue;
            }
            if flag == ObjectFlags::MAPPED {
                return self.compare_mapped_type(c, left, right, depth + 1);
            }
            if flag == ObjectFlags::ANONYMOUS {
                return self.compare_anonymous_object(c, left, right, depth + 1);
            }
            let (left_target, right_target) = (left.target(), right.target());
            if left_target != right_target
                && !same_symbol_reference(c, left_target.symbol(), right_target.symbol())
            {
                return false;
            }
            let left = c.get_type_arguments(left);
            let right = c.get_type_arguments(right);
            return self.compare_types(c, &left, &right, depth + 1);
        }
        same_symbol_reference(c, left.symbol(), right.symbol())
    }

    // Go: typeparser/pipeable_signature_shape.go compareMappedType
    fn compare_mapped_type(
        &mut self,
        c: &mut Checker,
        left: TypeId,
        right: TypeId,
        depth: i32,
    ) -> bool {
        let left_parameter = c.get_type_parameter_from_mapped_type(left);
        let right_parameter = c.get_type_parameter_from_mapped_type(right);
        if c.get_mapped_type_modifiers(left) != c.get_mapped_type_modifiers(right) {
            return false;
        }
        bind(&mut self.left, &[left_parameter]);
        bind(&mut self.right, &[right_parameter]);
        if !self.compare_type(c, left_parameter, right_parameter, depth + 1) {
            return false;
        }
        for (part, depth) in [
            (
                Checker::get_constraint_type_from_mapped_type as fn(&mut Checker, TypeId) -> TypeId,
                depth,
            ),
            (Checker::get_name_type_from_mapped_type, depth + 1),
            (Checker::get_template_type_from_mapped_type, depth),
        ] {
            let (left, right) = (part(c, left), part(c, right));
            if !self.compare_optional(c, left, right, depth) {
                return false;
            }
        }
        true
    }

    // Go: typeparser/pipeable_signature_shape.go compareAnonymousObject
    fn compare_anonymous_object(
        &mut self,
        c: &mut Checker,
        left: TypeId,
        right: TypeId,
        depth: i32,
    ) -> bool {
        let left_properties = c.get_properties_of_type(left);
        let right_properties = c.get_properties_of_type(right);
        if left_properties.len() != right_properties.len() {
            return false;
        }
        for (i, property) in left_properties.into_iter().enumerate() {
            // The same property is mostly at the same place.
            let mut others = right_properties[i..].iter().chain(&right_properties[..i]);
            let Some(&other) = others.find(|other| other.name() == property.name()) else {
                return false;
            };
            if c.is_readonly_symbol(property) != c.is_readonly_symbol(other)
                || !self.compare_parameter(c, property, other, depth)
            {
                return false;
            }
        }
        let left_infos = c.get_index_infos_of_type(left);
        let right_infos = c.get_index_infos_of_type(right);
        if left_infos.len() != right_infos.len() {
            return false;
        }
        for (left, right) in left_infos.into_iter().zip(right_infos) {
            if left.is_readonly() != right.is_readonly()
                || !self.compare_type(c, left.key_type(), right.key_type(), depth + 1)
                || !self.compare_type(c, left.value_type(), right.value_type(), depth + 1)
            {
                return false;
            }
        }
        for t in [left, right] {
            let constructors = c.get_signatures_of_type(t, SignatureKind::CONSTRUCT);
            if !constructors.is_empty() {
                return false;
            }
        }
        let left_calls = c.get_signatures_of_type(left, SignatureKind::CALL);
        let right_calls = c.get_signatures_of_type(right, SignatureKind::CALL);
        left_calls.len() == right_calls.len()
            && left_calls
                .into_iter()
                .zip(right_calls)
                .all(|(left, right)| {
                    left.target().is_nil()
                        && right.target().is_nil()
                        && self.compare_signature(c, left, right, depth + 1)
                })
    }

    // Go: typeparser/pipeable_signature_shape.go compareSignature
    fn compare_signature(
        &mut self,
        c: &mut Checker,
        left: SignatureId,
        right: SignatureId,
        depth: i32,
    ) -> bool {
        if left.has_rest_parameter() != right.has_rest_parameter()
            || left.min_argument_count() != right.min_argument_count()
            || c.get_type_predicate_of_signature_exported(left).is_some()
            || c.get_type_predicate_of_signature_exported(right).is_some()
        {
            return false;
        }
        bind(&mut self.left, &left.type_parameters());
        bind(&mut self.right, &right.type_parameters());
        let (left_parameters, right_parameters) = (left.parameters(), right.parameters());
        let (left_this, right_this) = (left.this_parameter(), right.this_parameter());
        if left_parameters.len() != right_parameters.len()
            || left_this.is_nil() != right_this.is_nil()
            || left_this.is_some() && !self.compare_parameter(c, left_this, right_this, depth + 1)
        {
            return false;
        }
        let mut parameters = left_parameters.into_iter().zip(right_parameters);
        parameters.all(|(left, right)| self.compare_parameter(c, left, right, depth + 1))
            && self.compare_returned(c, left, right, depth + 1)
    }

    // Go: typeparser/pipeable_signature_shape.go compareTypeList
    fn compare_types(
        &mut self,
        c: &mut Checker,
        left: &[TypeId],
        right: &[TypeId],
        depth: i32,
    ) -> bool {
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(&left, &right)| self.compare_type(c, left, right, depth + 1))
    }

    // Go: typeparser/pipeable_signature_shape.go compareUnionAt
    /// Finds another member of `right` for each member of `left`. `used` has the
    /// places of the ones that are found.
    fn compare_union(
        &mut self,
        c: &mut Checker,
        left: &[TypeId],
        right: &[TypeId],
        used: &mut Vec<usize>,
        depth: i32,
    ) -> bool {
        let Some(&member) = left.get(used.len()) else {
            return true;
        };
        for (i, &other) in right.iter().enumerate() {
            if used.contains(&i) {
                continue;
            }
            self.union_search += 1;
            if self.union_search > MAX_UNION_SEARCH {
                return false;
            }
            let is_same = self.attempt(&mut |matcher| {
                if !matcher.compare_type(c, member, other, depth + 1) {
                    return false;
                }
                used.push(i);
                let is_same = matcher.compare_union(c, left, right, used, depth + 1);
                if !is_same {
                    used.pop();
                }
                is_same
            });
            if is_same {
                return true;
            }
        }
        false
    }

    // Go: typeparser/pipeable_signature_shape.go validateBinders
    /// Is each type parameter found, with the same constraint and default?
    fn compare_type_parameters(&mut self, c: &mut Checker) -> bool {
        let n = self.pairs.len();
        let extra = usize::from(self.extra.is_some());
        if self.left.len() + extra != self.right.len() || self.left.len() != n {
            return false;
        }
        if self.of_self && !self.has_constrained_extra && !self.is_extra_free(c) {
            return false;
        }
        self.is_extra_any = true;
        for i in 0..n {
            let (left, right) = self.pairs[i];
            if c.get_type_parameter_modifiers(left) != c.get_type_parameter_modifiers(right) {
                return false;
            }
            let constraints = [left, right].map(|t| c.get_constraint_of_type_parameter_exported(t));
            if !self.compare_optional(c, constraints[0], constraints[1], 0) {
                return false;
            }
            let mut defaults = [left, right].map(|t| c.get_default_from_type_parameter_exported(t));
            // `S = {}` is as good as `S extends {}`.
            if self.of_self && defaults[0].is_nil() != defaults[1].is_nil() {
                for (default, constraint) in defaults.iter_mut().zip(constraints) {
                    if default.is_nil() {
                        *default = constraint;
                    }
                }
            }
            if !self.compare_optional(c, defaults[0], defaults[1], 0) {
                return false;
            }
        }
        true
    }

    /// The extra type parameter is found, and has no constraint and no default.
    // Go: typeparser/pipeable_signature_shape.go hasUnconstrainedExtraBinder
    fn is_extra_free(&self, c: &mut Checker) -> bool {
        self.extra.is_some()
            && c.get_constraint_of_type_parameter_exported(self.extra)
                .is_nil()
            && c.get_default_from_type_parameter_exported(self.extra)
                .is_nil()
    }

    // Go: typeparser/pipeable_signature_shape.go compareOptionalTypeAt
    fn compare_optional(
        &mut self,
        c: &mut Checker,
        left: TypeId,
        right: TypeId,
        depth: i32,
    ) -> bool {
        left.is_nil() && right.is_nil() || self.compare_type(c, left, right, depth + 1)
    }
}

/// The types that a type is written with.
fn parts_of(c: &Checker, t: TypeId) -> SmallVec<[TypeId; 4]> {
    let mut parts = parts_of_type(c, t);
    parts.retain(|part| part.is_some());
    parts
}

// Go: typeparser/pipeable_signature_shape.go noInferBaseType
/// The type in `NoInfer<T>`; nil for another type.
fn no_infer_base_type(c: &mut Checker, t: TypeId) -> TypeId {
    if c.is_no_infer_type(t) {
        return t.as_substitution_type().base_type();
    }
    let alias = t.alias();
    if let &[argument] = &alias.type_arguments()[..] {
        for declaration in alias.symbol().declarations() {
            if is_no_infer_alias(c, declaration) {
                return argument;
            }
        }
    }
    TypeId::NIL
}

// Go: typeparser/pipeable_signature_shape.go isNoInferAliasDeclaration
/// `type NoInfer<A> = intrinsic`, or the one of Effect:
/// `type NoInfer<A> = [A][A extends any ? 0 : never]`.
fn is_no_infer_alias(c: &mut Checker, declaration: Node) -> bool {
    if declaration.kind() != SyntaxKind::TypeAliasDeclaration
        || declaration.type_parameters().len() != 1
    {
        return false;
    }
    let body = declaration.type_();
    if body.kind() != SyntaxKind::IndexedAccessType {
        return body.kind() == SyntaxKind::IntrinsicKeyword;
    }
    let (tuple, index) = (body.object_type(), body.index_type());
    if tuple.kind() != SyntaxKind::TupleType
        || tuple.elements().len() != 1
        || index.kind() != SyntaxKind::ConditionalType
    {
        return false;
    }
    let type_parameter = declaration.type_parameters().at(0);
    let mut symbol = type_parameter.symbol();
    if symbol.is_nil() {
        symbol = c.get_symbol_at_location_exported(type_parameter.name());
    }
    let is_zero = |node: Node| {
        node.kind() == SyntaxKind::LiteralType
            && node.literal().kind() == SyntaxKind::NumericLiteral
            && node.literal().text() == "0"
    };
    [tuple.elements().at(0), index.check_type()]
        .into_iter()
        .all(|node| {
            node.kind() == SyntaxKind::TypeReference && node.type_argument_list().is_nil() && {
                let named = c.get_symbol_at_location_exported(node.type_name());
                same_symbol_reference(c, named, symbol)
            }
        })
        && index.extends_type().kind() == SyntaxKind::AnyKeyword
        && is_zero(index.true_type())
        && index.false_type().kind() == SyntaxKind::NeverKeyword
}
