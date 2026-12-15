//! Port of Effect-TS/tsgo `internal/typeparser/pipeable_signature_shape.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): has a signature that takes the subject
//! last, as `(f) => (self) => R`, the same types as `(self, f) => R`?

use crate::effect::typeparser::checker_integration as known;
use crate::effect::typeparser::*;
use crate::prelude::*;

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

// Go: typeparser/pipeable_signature_shape.go comparePipeableSignatureTypes
/// `subject` is the place of the parameter of `data_first` that `candidate`
/// takes last.
pub(super) fn compare_pipeable_signatures(
    c: &mut Checker,
    data_first: SignatureId,
    candidate: SignatureId,
    subject: usize,
) -> bool {
    let left = data_first.parameters();
    let candidate_return = c.get_return_type_of_signature_exported(candidate);
    if subject >= left.len() || candidate_return.is_nil() {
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
    let mut matcher = Matcher::default();
    bind(&mut matcher.left, &data_first.type_parameters());
    bind(&mut matcher.right, &candidate.type_parameters());
    bind(&mut matcher.right, &returned.type_parameters());
    let right = candidate.parameters();
    if matcher.left.len() != matcher.right.len() || right.len() != left.len() - 1 {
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
    matcher.compare_parameter(c, left[subject], returned.parameters()[0], 0)
        && matcher.compare_returned(c, data_first, returned, 0)
        && matcher.compare_type_parameters(c)
}

/// Go `signatureTypeMatcher`: the type parameters of the two signatures, and
/// which of them are the same.
#[derive(Default)]
struct Matcher {
    left: Vec<TypeId>,
    right: Vec<TypeId>,
    pairs: Vec<(TypeId, TypeId)>,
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
    fn compare_type(
        &mut self,
        c: &mut Checker,
        left: TypeId,
        right: TypeId,
        depth: i32,
    ) -> bool {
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
        if self.active.contains(&(left, right)) {
            return true;
        }
        self.active.push((left, right));
        let is_same = self.compare_parts(c, left, right, depth);
        self.active.pop();
        is_same
    }

    fn compare_parts(
        &mut self,
        c: &mut Checker,
        left: TypeId,
        right: TypeId,
        depth: i32,
    ) -> bool {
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
        let is_named = flags.intersects(
            TypeFlags::STRING_MAPPING | TypeFlags::UNIQUE_ES_SYMBOL | TypeFlags::ENUM,
        );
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
            && *left.as_template_literal_type().texts()
                != *right.as_template_literal_type().texts()
        {
            return false;
        }
        let is_list = is_template || flags.intersects(TypeFlags::INTERSECTION);
        let depth_of_parts = depth + i32::from(is_list);
        if !self.compare_types(c, &parts_of(left), &parts_of(right), depth_of_parts) {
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

    // Go: typeparser/pipeable_signature_shape.go compareTypeParameter
    fn compare_type_parameter(&mut self, c: &mut Checker, left: TypeId, right: TypeId) -> bool {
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
    fn compare_object(
        &mut self,
        c: &mut Checker,
        left: TypeId,
        right: TypeId,
        depth: i32,
    ) -> bool {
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
            && left_calls.into_iter().zip(right_calls).all(|(left, right)| {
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
    ///
    /// PORT: Go compares with a copy of the matcher, and keeps the copy when all
    /// members match. Here the new type parameters are taken off again.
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
            let (bound_left, bound_right, pairs) =
                (self.left.len(), self.right.len(), self.pairs.len());
            if self.compare_type(c, member, other, depth + 1) {
                used.push(i);
                if self.compare_union(c, left, right, used, depth + 1) {
                    return true;
                }
                used.pop();
            }
            self.left.truncate(bound_left);
            self.right.truncate(bound_right);
            self.pairs.truncate(pairs);
        }
        false
    }

    // Go: typeparser/pipeable_signature_shape.go validateBinders
    /// Is each type parameter found, with the same constraint and default?
    fn compare_type_parameters(&mut self, c: &mut Checker) -> bool {
        let n = self.pairs.len();
        if self.left.len() != self.right.len() || self.left.len() != n {
            return false;
        }
        for i in 0..n {
            let (left, right) = self.pairs[i];
            if c.get_type_parameter_modifiers(left) != c.get_type_parameter_modifiers(right) {
                return false;
            }
            for part in [
                Checker::get_constraint_of_type_parameter_exported
                    as fn(&mut Checker, TypeId) -> TypeId,
                Checker::get_default_from_type_parameter_exported,
            ] {
                let (left, right) = (part(c, left), part(c, right));
                if !self.compare_optional(c, left, right, 0) {
                    return false;
                }
            }
        }
        true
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
fn parts_of(t: TypeId) -> Vec<TypeId> {
    let mut parts = Vec::new();
    any_type_part(t, &mut |part| {
        parts.extend(Some(part).filter(|part| part.is_some()));
        false
    });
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
