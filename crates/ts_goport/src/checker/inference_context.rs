//! Go `InferenceContext` and `InferenceInfo` as objects of the heap.
//!
//! A type can keep the mapper of a context for as long as it lives, so a
//! context has nothing that only one checker can use. It is *open* while the
//! computation that made it runs: only its checker has it, and it changes as
//! in Go. After that it is *closed* (`Checker::is_closed`): its inferences
//! stay as they are, and each inferred type is a fact of its
//! `InferenceInfo`, which any thread can compute.

use crate::prelude::*;
use goport_cell::heap::{after, units};
use goport_cell::list::{Grow, Word};

goport_cell::heap_struct! {
    // Go: checker/checker.go:280 InferenceContext
    /// Go `*InferenceContext`. It starts with its two mappers (Go
    /// `mapperStorage`), and its inferences are behind its last field.
    // PERF: so a context is one allocation. A run of typebox makes about 3.9
    // million, almost all for conditional types with `infer`.
    pub struct InferenceContextId: (72) {
        /// Generic signature for which inferences are made (if any)
        signature, set_signature: SignatureId = 32;
        /// Inference flags
        flags, set_flags: InferenceFlags = 36;
        /// Type comparer function
        compare_types, set_compare_types: TypeComparer = 40;
        /// Mapper that doesn't fix inferences
        non_fixing_mapper, set_non_fixing_mapper: MapperId = 44;
        /// Type mapper for inferences from return types (if any)
        return_mapper, set_return_mapper: MapperId = 48;
        /// Type mapper for inferences from return types of outer function (if any)
        outer_return_mapper, set_outer_return_mapper: MapperId = 52;
        /// Inferred type parameters for function result
        inferred_type_parameters, set_inferred_type_parameters: List<TypeId> = 56;
        intra_expression_inference_sites, set_intra_expression_inference_sites:
            Grow<IntraExpressionInferenceSite> = 60;
        /// When the computation began that makes inferences in it. `FINAL`
        /// after its end. `shared`: a public type can have a mapper of this
        /// context.
        time, set_time: Time = 64, shared;
    }

    /// Go `[]*InferenceInfo`: the count, and behind it the infos.
    pub struct Inferences: (8) {
        count, set_count: u32 = 0;
        /// The context that they are a part of, or `NIL`.
        context, set_context: InferenceContextId = 4;
    }

    // Go: checker/checker.go:294 InferenceInfo
    /// Go `*InferenceInfo`.
    pub struct InferenceInfo: (24) [
        /// Cache for resolved inferred type
        inferred_type: TypeId = 12;
    ] {
        /// Type parameter for which inferences are being made
        type_parameter, set_type_parameter: TypeId = 0;
        /// Candidates in covariant positions in decreasing depth order
        candidates, set_candidates: Grow<TypeId> = 4;
        /// Candidates in contravariant positions
        contra_candidates, set_contra_candidates: Grow<TypeId> = 8;
        /// Implied arity (or -1)
        implied_arity, set_implied_arity: i32 = 16;
        priority_bits, set_priority_bits: i16 = 20;
        /// True if all inferences are to top level occurrences
        top_level, set_top_level: bool = 22;
        /// True if inferences are fixed
        is_fixed, set_is_fixed: bool = 23;
    }

    // Go: checker/checker.go:326 IntraExpressionInferenceSite
    pub struct IntraExpressionInferenceSite: (8) {
        node, set_node: Node = 0;
        t, set_t: TypeId = 4;
    }
}

/// `signature` is behind the two mappers.
const _: () = assert!(2 * MapperId::BYTES == 32);

impl InferenceContextId {
    /// The bytes of a context with `count` inferences.
    pub(super) const fn bytes(count: usize) -> usize {
        Self::BYTES + Inferences::bytes(count)
    }

    /// The bytes of the context of a conditional type.
    pub(super) const fn conditional_bytes(count: usize) -> usize {
        Self::bytes(count) + 2 * MapperId::BYTES
    }

    /// In the context of a conditional type, behind its inferences: the
    /// objects for its two mappers, combined with the mapper of the type.
    pub(super) fn combined_mappers(self) -> (MapperId, MapperId) {
        let first = after(self.bits(), Self::bytes(self.inferences().len()));
        (
            MapperId::of(first),
            MapperId::of(after(first, MapperId::BYTES)),
        )
    }

    /// Mapper that fixes inferences
    #[inline(always)]
    #[must_use]
    pub fn mapper(self) -> MapperId {
        MapperId::of(self.bits())
    }

    /// The object of the mapper that doesn't fix inferences.
    /// `non_fixing_mapper` can be another one that contains it.
    #[inline(always)]
    pub(super) fn second_mapper(self) -> MapperId {
        MapperId::of(after(self.bits(), MapperId::BYTES))
    }

    /// Inferences made for each type parameter
    #[inline(always)]
    #[must_use]
    pub fn inferences(self) -> Inferences {
        Inferences::of(after(self.bits(), Self::BYTES))
    }
}

impl Inferences {
    pub(super) const fn bytes(count: usize) -> usize {
        Self::BYTES + count * InferenceInfo::BYTES
    }

    #[inline(always)]
    #[must_use]
    pub fn len(self) -> usize {
        self.count() as usize
    }

    #[inline(always)]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.count() == 0
    }

    #[inline(always)]
    #[must_use]
    pub fn get(self, index: usize) -> InferenceInfo {
        debug_assert!(index < self.len(), "no inference {index} in {}", self.len());
        let first = after(self.bits(), Self::BYTES);
        InferenceInfo::of(first + index as u32 * units(InferenceInfo::BYTES))
    }

    #[inline(always)]
    pub fn iter(
        self,
    ) -> impl DoubleEndedIterator<Item = InferenceInfo> + ExactSizeIterator + Clone {
        (0..self.len()).map(move |index| self.get(index))
    }
}

impl InferenceInfo {
    /// Priority of current inference set
    #[inline(always)]
    #[must_use]
    pub fn priority(self) -> InferencePriority {
        InferencePriority(self.priority_bits().into())
    }

    #[inline(always)]
    pub fn set_priority(self, priority: InferencePriority) {
        self.set_priority_bits(priority.0 as i16);
    }

    /// Go `info.candidates = append(info.candidates, t)`, or
    /// `info.contraCandidates` when `contra`.
    pub fn add_candidate(self, heap: &Bump, t: TypeId, contra: bool) {
        if contra {
            self.set_contra_candidates(self.contra_candidates().push(heap, t));
        } else {
            self.set_candidates(self.candidates().push(heap, t));
        }
    }

    /// Go `info.candidates = nil; info.contraCandidates = nil`.
    #[inline(always)]
    pub fn clear_candidates(self) {
        self.set_candidates(List::NIL);
        self.set_contra_candidates(List::NIL);
    }
}

/// All values of `InferencePriority` have room in `priority_bits`.
const _: () = assert!(InferencePriority::MAX_VALUE.0 <= i16::MAX as i32);

const RELATIONS: [RelationKind; 5] = [
    RelationKind::Identity,
    RelationKind::Subtype,
    RelationKind::StrictSubtype,
    RelationKind::Assignable,
    RelationKind::Comparable,
];

/// 0 is `Assignable`. The parts of `Related` are the bits after a 1.
impl Word for TypeComparer {
    #[inline]
    fn to_bits(self) -> u32 {
        match self {
            Self::Assignable => 0,
            Self::Related {
                relater,
                kind,
                intersection_state,
            } => 1 | (kind as u32) << 1 | intersection_state.0 << 4 | relater << 6,
        }
    }

    #[inline]
    fn from_bits(bits: u32) -> Self {
        if bits == 0 {
            return Self::Assignable;
        }
        Self::Related {
            relater: bits >> 6,
            kind: RELATIONS[(bits >> 1 & 7) as usize],
            intersection_state: IntersectionState(bits >> 4 & 3),
        }
    }
}
goport_cell::word_scalar!(TypeComparer);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::utilities_p1::union_sort_tests::with_alias_types;
    use std::sync::Barrier;

    /// Each thread has its own checker and maps with the two mappers of one
    /// closed context. All get the types that the checker of the context gets
    /// before the end, and the context stays as it is.
    #[test]
    fn threads_read_a_closed_context() {
        // Each type parameter gets its type in another way: from a candidate,
        // from a contra-candidate, from its constraint because the candidate
        // is not assignable to that, and from its default.
        const SOURCE: &str = "
            type F = <T, U, V extends B, W = T>(t: T, u: (u: U) => void, v: V) => W;
            type A = { a: string };
            type B = { b: string };
            type C = { c: string };";
        with_alias_types(SOURCE, |c, types| {
            let &[f, a, b, not_b, ..] = types else {
                panic!("the source has four types");
            };
            // With frames a failed comparison keeps how deep it failed, and only a
            // relation of a store has the place for it.
            let turn_on = |c: &mut Checker| {
                c.frames.turn_on();
                c.assignable_relation.replace(Relation::new(true));
            };
            turn_on(c);
            let signature = c.get_signatures_of_type(f, SignatureKind::CALL)[0];
            let parameters = signature.type_parameters();
            let new_context = |c: &mut Checker| {
                let context = c.new_inference_context(
                    &parameters,
                    signature,
                    InferenceFlags::NONE,
                    TypeComparer::Assignable,
                );
                for (i, source, contra) in [(0, a, false), (1, b, true), (2, not_b, false)] {
                    let priority = InferencePriority::NONE;
                    c.infer_types(
                        context.inferences(),
                        source,
                        parameters[i],
                        priority,
                        contra,
                    );
                }
                context
            };
            let read = |c: &mut Checker, context: InferenceContextId| -> Vec<TypeId> {
                [context.non_fixing_mapper(), context.mapper()]
                    .into_iter()
                    .flat_map(|mapper| parameters.into_iter().map(move |t| (mapper, t)))
                    .map(|(mapper, t)| c.mapper_map(mapper, t))
                    .collect()
            };

            let frame = c.begin();
            let (open, context) = (new_context(c), new_context(c));
            assert!(!c.is_closed(open) && !c.is_closed(context));
            assert_eq!(read(c, open), [a, b, b, a, a, b, b, a]);
            assert!(open.inferences().iter().all(InferenceInfo::is_fixed));
            c.end(frame);
            assert!(c.is_closed(open) && c.is_closed(context));

            const THREADS: usize = 8;
            let (program, barrier) = (c.program, Barrier::new(THREADS));
            std::thread::scope(|scope| {
                for index in 0..THREADS {
                    let (read, barrier) = (&read, &barrier);
                    scope.spawn(move || {
                        let _program = crate::core::enter_program(Some(program));
                        let mut c = Checker::new(index);
                        turn_on(&mut c);
                        barrier.wait();
                        assert_eq!(read(&mut c, context), [a, b, b, a, a, b, b, a]);
                    });
                }
            });
            let inferences = context.inferences();
            assert!(!inferences.iter().any(InferenceInfo::is_fixed));
            let candidates = inferences.iter().map(|info| info.candidates().to_vec());
            assert!(candidates.eq([vec![a], vec![], vec![not_b], vec![]]));
            let inferred = inferences.iter().map(|info| info.inferred_type().ready());
            assert!(inferred.eq([a, b, b, a].map(Some)));
        });
    }
}
