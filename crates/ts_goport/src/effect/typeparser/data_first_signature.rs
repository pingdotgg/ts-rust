//! Port of Effect-TS/tsgo `internal/typeparser/data_first_signature.go` at
//! `@effect/tsgo@0.76.2` (`5902600c`): the calls `f(self, x)` and `f(x, self)`
//! of a function that also has the form `f(x)(self)`.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::small::SmallVec;

/// What `piped_form` says of two overloads: the types are the same, or the form
/// for `pipe` has one more type parameter, for the type of the subject. Then
/// only the types of a call can say that the two fit.
// Go: typeparser/pipeable_signature_shape.go pipeableShapeMatch
const EXACT: u32 = 1;
const OF_SELF: u32 = 2;

impl TypeParser<'_> {
    // Go: typeparser/data_first_signature.go parseDataFirstOrLastCall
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
        let count = parameters.len().checked_sub(1)?;
        if !self.has_overload_with(node.expression(), count) {
            return None;
        }
        let declaration = raw_signature(resolved).declaration();
        let symbol = self.symbol_of_signature(resolved);
        let callee_type = self.get_type_at_location(node.expression());
        if declaration.is_some() && symbol.is_nil() || callee_type.is_nil() {
            return None;
        }
        // The signatures of the function that is called.
        let mut overloads: SmallVec<[SignatureId; 4]> = SmallVec::new();
        let kind = SignatureKind::CALL;
        for overload in self.checker.get_signatures_of_type(callee_type, kind) {
            let is_same_function = symbol.is_nil() || {
                let other = self.symbol_of_signature(overload);
                same_symbol_reference(self.checker, symbol, other)
                    || are_in_one_intersection(declaration, raw_signature(overload).declaration())
            };
            if is_same_function {
                overloads.push(overload);
            }
        }
        let has_self = |signature: SignatureId, at: usize| {
            let parameter = signature.parameters().get(at).copied();
            parameter.is_some_and(is_likely_self_parameter)
        };
        let places: &[usize] = match arguments.len() {
            2 if has_self(resolved, 0) => &[0, 1],
            2 => &[1, 0],
            _ => &[0],
        };
        // The resolved overload is not always the one that has a form for `pipe`:
        // `Array.sort` has one more for a list that is not empty. So for a `self`
        // the other overloads with as many parameters are asked too.
        let is_other_form = |&&overload: &&SignatureId| {
            has_self(resolved, 0)
                && raw_signature(overload) != raw_signature(resolved)
                && overload.parameters().len() == parameters.len()
                && overload.has_rest_parameter() == resolved.has_rest_parameter()
                && has_self(overload, 0)
        };
        let others = overloads.iter().filter(is_other_form).copied();
        for form in std::iter::once(resolved).chain(others) {
            let found = self.places_of_subject(&arguments, form, &overloads, places);
            let Some(&place) = found.first() else {
                continue;
            };
            if found.len() > 1 && !has_self(form, place) {
                return None;
            }
            let kind = if place == 0 {
                TransformationKind::DataFirst
            } else {
                TransformationKind::DataLast
            };
            let mut args = arguments.to_vec();
            let subject = args.remove(place);
            return Some(self.applied(node, kind, node, subject, &args));
        }
        None
    }

    /// The function `callee` has a signature with this number of parameters.
    // PERF, not in Go: the form for `pipe` has one parameter less than the other
    // form (`compare_pipeable_signatures`). Nearly no function has two such forms.
    pub(super) fn has_overload_with(&mut self, callee: Node, count: usize) -> bool {
        let callee = self.get_type_at_location(callee);
        let signatures = self
            .checker
            .get_signatures_of_type(callee, SignatureKind::CALL);
        let mut signatures = signatures.iter();
        signatures.any(|signature| signature.parameters().len() == count)
    }

    /// The `places` in the arguments of a call of `form` whose argument can come
    /// last, in the call of one of the `overloads`.
    fn places_of_subject(
        &mut self,
        arguments: &[Node],
        form: SignatureId,
        overloads: &[SignatureId],
        places: &[usize],
    ) -> SmallVec<[usize; 2]> {
        let mut found = SmallVec::new();
        for &place in places {
            let mut types = None;
            let has_form = overloads.iter().any(|&overload| {
                self.piped_form(form, overload, place) != 0 && {
                    let (subject, others) = types.get_or_insert_with(|| {
                        let mut others = arguments.to_vec();
                        let subject = self.get_type_at_location(others.remove(place));
                        let others = others.iter().map(|&node| self.get_type_at_location(node));
                        (subject, others.collect::<Vec<_>>())
                    });
                    self.fits_call(overload, others, *subject)
                }
            });
            if has_form {
                found.push(place);
            }
        }
        found
    }

    pub(super) fn symbol_of_signature(&mut self, signature: SignatureId) -> SymbolId {
        let declaration = raw_signature(signature).declaration();
        self.checker.get_symbol_of_declaration(declaration)
    }

    // Go: typeparser/data_first_signature.go matchesPipeableSignatureByDeclaration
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
        subject_index < signature.parameters().len()
            && self.fits_call(piped, types, subject)
            && self.piped_form(signature, piped, subject_index) == EXACT
    }

    // Go: typeparser/data_first_signature.go matchesPipeableSignatureAtCall
    /// `piped`, which is called with these types, is the form for `pipe` of one
    /// of the other overloads.
    pub(super) fn is_piped_call(
        &mut self,
        piped: SignatureId,
        overloads: &[SignatureId],
        types: &[TypeId],
        subject: TypeId,
    ) -> bool {
        !overloads.is_empty()
            && self.fits_call(piped, types, subject)
            && overloads.iter().any(|&overload| {
                let last = overload.parameters().len().saturating_sub(1);
                [0, last]
                    .into_iter()
                    .any(|at| self.piped_form(overload, piped, at) != 0)
            })
    }

    /// Can `piped` take the `types`, and what it returns the `subject`?
    fn fits_call(&mut self, piped: SignatureId, types: &[TypeId], subject: TypeId) -> bool {
        accepts_arguments(self.checker, piped, types)
            && accepts_subject(self.checker, piped, subject)
    }

    // Go: typeparser/pipeable_signature_shape.go pipeableSignatureShape
    /// `EXACT`, `OF_SELF`, or 0 when `piped` is no form of `signature` that takes
    /// the parameter at `subject_index` last.
    fn piped_form(
        &mut self,
        signature: SignatureId,
        piped: SignatureId,
        subject_index: usize,
    ) -> u32 {
        // An index from 2 is the one of the last parameter.
        let topic = match subject_index {
            0 => Topic::PipesFirst,
            1 => Topic::PipesSecond,
            _ => Topic::PipesLast,
        };
        let (signature, piped) = (raw_signature(signature), raw_signature(piped));
        self.kept(LinkKey::new(topic, signature, piped), &mut |tp| {
            let mut has_form = |of_self| {
                compare_pipeable_signatures(tp.checker, signature, piped, subject_index, of_self)
            };
            if has_form(false) {
                EXACT
            } else if has_form(true) {
                OF_SELF
            } else {
                0
            }
        })
    }
}

/// Both are function types in the same intersection, as in the type
/// `((f) => (self) => R) & ((self, f) => R)` of a function.
// Go: typeparser/data_first_signature.go isSiblingIntersectionConstituent
fn are_in_one_intersection(left: Node, right: Node) -> bool {
    let intersection_of = |declaration: Node| {
        if declaration.kind() != SyntaxKind::FunctionType {
            return Node::NIL;
        }
        let mut parent = declaration.parent();
        while parent.kind() == SyntaxKind::ParenthesizedType {
            parent = parent.parent();
        }
        if parent.kind() == SyntaxKind::IntersectionType {
            parent
        } else {
            Node::NIL
        }
    };
    let left = intersection_of(left);
    left.is_some() && left == intersection_of(right)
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
pub(super) fn is_likely_self_parameter(parameter: SymbolId) -> bool {
    let name = crate::gostd::strings::to_lower(parameter.name().as_str());
    name.starts_with("self") || name == "this"
}
