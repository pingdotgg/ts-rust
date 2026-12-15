//! Port of Effect-TS/tsgo `internal/typeparser/data_first_signature.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): the calls `f(self, x)` and `f(x, self)`
//! of a function that also has the form `f(x)(self)`.

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    // Go: typeparser/data_first_signature.go DataFirstOrLastCall
    /// Which argument of a call is the subject? `None` when the call has no
    /// pipeable form, and when two arguments can be the subject.
    pub(super) fn data_first_or_last_call(&mut self, node: Node) -> Option<Applied> {
        let arguments = node.arguments();
        let is_spread = |argument: Node| argument.kind() == SyntaxKind::SpreadElement;
        if arguments.len() < 2 || arguments.iter().any(is_spread) {
            return None;
        }
        let resolved = self.checker.get_resolved_signature_exported(node);
        let parameters = resolved.parameters();
        if resolved.is_nil()
            || (arguments.len() as i32) < resolved.min_argument_count()
            || arguments.len() > parameters.len() && !resolved.has_rest_parameter()
        {
            return None;
        }
        let symbol = self.symbol_of_signature(resolved);
        let callee_type = self.get_type_at_location(node.expression());
        if raw_signature(resolved).declaration().is_some() && symbol.is_nil()
            || callee_type.is_nil()
        {
            return None;
        }
        let candidates = self
            .checker
            .get_signatures_of_type(callee_type, SignatureKind::CALL);
        let is_self = |i: usize| {
            let parameter = parameters.get(i);
            parameter.is_some_and(|&parameter| is_likely_self_parameter(parameter))
        };
        let places: &[usize] = match arguments.len() {
            2 if is_self(0) => &[0, 1],
            2 => &[1, 0],
            _ => &[0],
        };
        let mut found = None;
        for &subject_index in places {
            let subject = arguments.at(subject_index);
            let subject_type = self.get_type_at_location(subject);
            if subject_type.is_nil() {
                continue;
            }
            let args: Vec<Node> = arguments.iter().filter(|&node| node != subject).collect();
            let types: Vec<TypeId> = args
                .iter()
                .map(|&argument| self.get_type_at_location(argument))
                .collect();
            let is_match = candidates.into_iter().any(|candidate| {
                let is_same_function = symbol.is_nil() || {
                    let other = self.symbol_of_signature(candidate);
                    same_symbol_reference(self.checker, symbol, other)
                };
                is_same_function
                    && self.is_piped_form(resolved, candidate, subject_index, &types, subject_type)
            });
            if !is_match {
                continue;
            }
            if let Some((first, first_index)) = found {
                return is_self(first_index).then_some(first);
            }
            let kind = if subject_index == 0 {
                TransformationKind::DataFirst
            } else {
                TransformationKind::DataLast
            };
            found = Some((
                self.applied(node, kind, node, subject, &args),
                subject_index,
            ));
        }
        found.map(|(found, _)| found)
    }

    pub(super) fn symbol_of_signature(&mut self, signature: SignatureId) -> SymbolId {
        let declaration = raw_signature(signature).declaration();
        self.checker.get_symbol_of_declaration(declaration)
    }

    // Go: typeparser/data_first_signature.go matchesPipeableSignature
    /// `piped` is the form for `pipe` of `signature`: it takes its parameter at
    /// `subject_index` last. `types` and `subject` are the types that the two
    /// must take.
    pub fn is_piped_form(
        &mut self,
        signature: SignatureId,
        piped: SignatureId,
        subject_index: usize,
        types: &[TypeId],
        subject: TypeId,
    ) -> bool {
        if subject_index >= signature.parameters().len()
            || !accepts_arguments(self.checker, piped, types)
            || !accepts_subject(self.checker, piped, subject)
        {
            return false;
        }
        // An index from 2 is the one of the last parameter.
        let topic = match subject_index {
            0 => Topic::PipesFirst,
            1 => Topic::PipesSecond,
            _ => Topic::PipesLast,
        };
        let (signature, piped) = (raw_signature(signature), raw_signature(piped));
        let same_types = self.kept(LinkKey::new(topic, signature, piped), &mut |tp| {
            compare_pipeable_signatures(tp.checker, signature, piped, subject_index).into()
        });
        same_types != 0
    }
}

// Go: typeparser/data_first_signature.go argumentTypesMatchParameters
fn accepts_arguments(c: &mut Checker, candidate: SignatureId, types: &[TypeId]) -> bool {
    let parameters = candidate.parameters();
    if (types.len() as i32) < candidate.min_argument_count() {
        return false;
    }
    let Some(&last) = parameters.last() else {
        return types.is_empty();
    };
    if types.len() > parameters.len() && !candidate.has_rest_parameter() {
        return false;
    }
    let is_generic = !candidate.type_parameters().is_empty();
    types.iter().enumerate().all(|(i, &t)| {
        let parameter = parameters.get(i).copied().unwrap_or(last);
        accepts(c, t, parameter, is_generic)
    })
}

// Go: typeparser/data_first_signature.go candidateAcceptsSubject
fn accepts_subject(c: &mut Checker, candidate: SignatureId, subject: TypeId) -> bool {
    let returned = c.get_return_type_of_signature_exported(candidate);
    if returned.is_nil() {
        return false;
    }
    let signatures = c.get_signatures_of_type(returned, SignatureKind::CALL);
    signatures.into_iter().any(|returned| {
        let is_generic =
            !candidate.type_parameters().is_empty() || !returned.type_parameters().is_empty();
        returned.parameters().len() == 1
            && !returned.has_rest_parameter()
            && accepts(c, subject, returned.parameters()[0], is_generic)
    })
}

/// Can a parameter take this type? For a generic signature it is enough that
/// both or none are functions.
fn accepts(c: &mut Checker, argument: TypeId, parameter: SymbolId, is_generic: bool) -> bool {
    let parameter = c.get_type_of_symbol_exported(parameter);
    if argument.is_nil() || parameter.is_nil() {
        return false;
    }
    type_accepts_argument(c, argument, parameter)
        || is_generic && is_callable_type(c, argument) == is_callable_type(c, parameter)
}

fn is_callable_type(c: &mut Checker, t: TypeId) -> bool {
    !c.get_signatures_of_type(t, SignatureKind::CALL).is_empty()
}

// Go: typeparser/data_first_signature.go typeAcceptsArgument
fn type_accepts_argument(c: &mut Checker, argument: TypeId, parameter: TypeId) -> bool {
    if parameter.flags().intersects(TypeFlags::TYPE_PARAMETER) {
        let constraint = c.get_constraint_of_type_parameter_exported(parameter);
        return constraint.is_nil() || type_accepts_argument(c, argument, constraint);
    }
    same_shallow_type_origin(c, argument, parameter) || c.is_type_assignable_to(argument, parameter)
}

// Go: typeparser/data_first_signature.go sameShallowTypeOrigin
/// Are both types made from the same declaration?
fn same_shallow_type_origin(c: &mut Checker, left: TypeId, right: TypeId) -> bool {
    if left == right {
        return true;
    }
    let is_reference = |t: TypeId| t.object_flags().intersects(ObjectFlags::REFERENCE);
    if is_reference(left) || is_reference(right) {
        return is_reference(left)
            && is_reference(right)
            && (left.target() == right.target()
                || same_symbol_reference(c, left.target().symbol(), right.target().symbol()));
    }
    if left.alias().is_some() || right.alias().is_some() {
        return same_symbol_reference(c, left.alias().symbol(), right.alias().symbol());
    }
    if left.symbol().is_some() || right.symbol().is_some() {
        return same_symbol_reference(c, left.symbol(), right.symbol());
    }
    left.flags() == right.flags() && left.flags().intersects(TypeFlags::SINGLETON)
}

pub fn same_symbol_reference(c: &mut Checker, left: SymbolId, right: SymbolId) -> bool {
    left.is_some() && right.is_some() && c.get_symbol_if_same_reference(left, right).is_some()
}

// Go: typeparser/data_first_signature.go isLikelySelfParameter
fn is_likely_self_parameter(parameter: SymbolId) -> bool {
    let name = crate::gostd::strings::to_lower(parameter.name().as_str());
    name.starts_with("self") || name == "this"
}
