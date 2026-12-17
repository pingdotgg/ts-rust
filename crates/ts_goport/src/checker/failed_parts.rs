//! In a store: which parts of two types are the reason why they are not related.
//!
//! A checker of Go that knows such a failure answers with it. One that does not
//! know it compares the types. On its way to the reason it can meet a type that is
//! nested too deep (`isDeeplyNestedType`), and it takes that one as related. So it
//! can find that the types are related: the files that were checked before decide
//! (`Checker::known_failure`).
//!
//! That needs three types with one recursion identity, on both sides, and each of
//! them newer than the one before. Nearly no failure has them, so the parts of each
//! one are kept, and `Checker::can_be_cut` looks at them.
//!
//! PERF: when each failure that is deep enough was a question, the answers cost 8%
//! of sentry. When only the identities counted, there were 6,400 questions in
//! Excalidraw, and there are 10.

use super::relater_p1::{RecursionId, RelationKey, RelationKind};
use super::relater_p3::Relater;
use super::shared_rules::origin_of_reference;
use crate::prelude::*;
use goport_cell::list::Word;
use goport_cell::small::SmallVec;

/// Two types that are not related, in a comparison of two others.
#[derive(Clone, Copy)]
pub struct FailedPart {
    /// Nil when the relater does not put it on its stack.
    source: TypeId,
    target: TypeId,
    /// The parts of them that are the reason.
    parts: FailedParts,
    /// `Relation::is_by_others`.
    pub is_by_others: bool,
}

/// The `FailedPart`s of a failure, each in three words. `NIL`: the two types
/// themselves are the reason. `EMPTY`: not known.
pub type FailedParts = List<u32>;

const WORDS: usize = 3;

/// The types of a stack of the relater, and the recursion identities that each one
/// can have.
pub type Levels = Vec<(TypeId, Kinds)>;
type Kinds = SmallVec<[RecursionId; 2]>;

/// A mapped type of which nobody has asked for the target: it can be of each kind.
const ANY_KIND: RecursionId = RecursionId::Type(TypeId::NIL);

/// See `Checker::count_kinds`.
pub type KindCounts = Vec<(RecursionId, usize)>;

fn add_kind(counts: &mut KindCounts, kind: RecursionId, change: impl Fn(usize) -> usize) {
    match counts.iter_mut().find(|(it, _)| *it == kind) {
        Some((_, n)) => *n = change(*n),
        None => counts.push((kind, change(0))),
    }
}

/// How many `Relater::counts` are kept.
const MOST_COUNTS: usize = 1_000;

/// More parts than this are not worth a look: they can be cut.
const MOST_PARTS: u32 = 300;
/// With more parts `Checker::can_be_cut` counts the identities first.
const FEW_PARTS: u32 = 16;

impl FailedPart {
    pub fn new(
        flags: RecursionFlags,
        source: TypeId,
        target: TypeId,
        parts: FailedParts,
        is_by_others: bool,
    ) -> Self {
        let side = |side, t| {
            if flags.intersects(side) {
                t
            } else {
                TypeId::NIL
            }
        };
        Self {
            source: side(RecursionFlags::SOURCE, source),
            target: side(RecursionFlags::TARGET, target),
            parts,
            is_by_others,
        }
    }

    fn unpack(parts: FailedParts) -> impl Iterator<Item = Self> {
        (0..parts.len() / WORDS).map(move |i| {
            let word = |at| parts[i * WORDS + at];
            Self {
                source: TypeId::from_bits(word(0)),
                target: TypeId::from_bits(word(1)),
                parts: List::from_bits(word(2)),
                is_by_others: false,
            }
        })
    }
}

impl Checker {
    /// `parts` in the heap.
    pub(super) fn pack_failed_parts(&self, parts: &[FailedPart]) -> FailedParts {
        List::build(&self.heap, parts.len() * WORDS, |i| {
            let part = parts[i / WORDS];
            [
                part.source.to_bits(),
                part.target.to_bits(),
                part.parts.bits(),
            ][i % WORDS]
        })
    }

    /// The parts of the known failure `result`.
    pub(super) fn parts_of_failure(
        &self,
        kind: RelationKind,
        key: RelationKey,
        result: RelationComparisonResult,
    ) -> FailedParts {
        match result.failure_depth() {
            1 => List::NIL,
            _ => self.relation_of(kind).borrow().parts_of_failure(key),
        }
    }

    /// Can a checker that does not know the failure of `part`, inside of the
    /// comparison `r`, meet a type that is nested too deep?
    pub(super) fn can_be_cut(&self, r: &mut Relater, part: FailedPart) -> bool {
        let is_nested = [ExpandingFlags::SOURCE, ExpandingFlags::TARGET]
            .map(|side| r.expanding_flags.intersects(side | side.unsure()));
        let mut has_many = false;
        // PERF: one side alone nearly always says no.
        for (i, stack) in [&r.source_stack, &r.target_stack].into_iter().enumerate() {
            let levels = &mut r.levels[i];
            let known = levels.iter().zip(stack).take_while(|((t, _), it)| t == *it);
            levels.truncate(known.count());
            levels.extend(stack[levels.len()..].iter().map(|&t| (t, self.kinds_of(t))));
            let mut few = FEW_PARTS;
            if !is_nested[i] && !self.is_side_nested(part, i, levels, &mut few) {
                return false;
            }
            has_many |= few == 0;
        }
        if has_many {
            // PERF: the same parts are asked for with many types above them.
            if r.counts.len() > MOST_COUNTS {
                r.counts.clear();
            }
            let counts = self.count_kinds(part.parts, &mut r.counts);
            let has_three = |i: usize| {
                let own = self.kinds_of([part.source, part.target][i]);
                let levels = r.levels[i].iter().map(|(_, kinds)| kinds).chain([&own]);
                let count = |kind| {
                    let is_same = |&&it: &&RecursionId| it == kind || it == ANY_KIND;
                    levels.clone().flatten().filter(is_same).count()
                };
                let below = counts[i].iter().copied();
                let own = own.iter().map(|&kind| (kind, 0));
                below
                    .chain(own)
                    .any(|(kind, most)| kind == ANY_KIND || most + count(kind) >= 3)
            };
            if (0..2).any(|i| !is_nested[i] && !has_three(i)) {
                return false;
            }
        }
        self.is_cut_below(part, &mut r.levels, is_nested, &mut MOST_PARTS.clone())
    }

    /// Can `part` or a type on a way down from it be nested too deep on the side `i`?
    /// `levels` are the types above it.
    fn is_side_nested(
        &self,
        part: FailedPart,
        i: usize,
        levels: &mut Levels,
        budget: &mut u32,
    ) -> bool {
        if *budget == 0 || part.parts.is_some() && part.parts.is_empty() {
            return true;
        }
        *budget -= 1;
        let t = [part.source, part.target][i];
        if t.is_some() {
            levels.push((t, self.kinds_of(t)));
        }
        let is_nested = t.is_some() && self.can_be_nested(levels)
            || FailedPart::unpack(part.parts)
                .any(|part| self.is_side_nested(part, i, levels, budget));
        if t.is_some() {
            levels.pop();
        }
        is_nested
    }

    /// For each recursion identity below a failure with `parts`, on each side: how
    /// many types on one way down to a reason can have it. `known`: the ones that
    /// this has counted.
    fn count_kinds(
        &self,
        parts: FailedParts,
        known: &mut FxHashMap<u32, Rc<[KindCounts; 2]>>,
    ) -> Rc<[KindCounts; 2]> {
        if let Some(counts) = known.get(&parts.bits()) {
            return Rc::clone(counts);
        }
        let mut counts: [KindCounts; 2] = Default::default();
        if parts.is_some() && parts.is_empty() {
            counts = [(); 2].map(|()| vec![(ANY_KIND, 1)]);
        }
        for part in FailedPart::unpack(parts) {
            let below = self.count_kinds(part.parts, known);
            for (i, t) in [part.source, part.target].into_iter().enumerate() {
                let mut own = below[i].clone();
                for kind in self.kinds_of(t) {
                    add_kind(&mut own, kind, |n| n + 1);
                }
                for (kind, most) in own {
                    add_kind(&mut counts[i], kind, |n| n.max(most));
                }
            }
        }
        let counts = Rc::new(counts);
        known.insert(parts.bits(), Rc::clone(&counts));
        counts
    }

    /// `can_be_cut` with the types above `part` in `stacks`. `is_nested`: is one of
    /// them nested too deep, on each side?
    fn is_cut_below(
        &self,
        part: FailedPart,
        stacks: &mut [Levels; 2],
        mut is_nested: [bool; 2],
        budget: &mut u32,
    ) -> bool {
        if *budget == 0 || part.parts.is_some() && part.parts.is_empty() {
            return true;
        }
        *budget -= 1;
        let sides = [part.source, part.target].map(|t| t.is_some().then_some(t));
        for (stack, t) in stacks.iter_mut().zip(sides) {
            stack.extend(t.map(|t| (t, self.kinds_of(t))));
        }
        for (i, stack) in stacks.iter().enumerate() {
            is_nested[i] = is_nested[i] || sides[i].is_some() && self.can_be_nested(stack);
        }
        let is_cut = is_nested == [true; 2]
            || FailedPart::unpack(part.parts)
                .any(|part| self.is_cut_below(part, stacks, is_nested, budget));
        for (stack, _) in stacks.iter_mut().zip(sides).filter(|(_, t)| t.is_some()) {
            stack.pop();
        }
        is_cut
    }

    /// Go `isDeeplyNestedType` (relater.go:788) for the last type of `stack`, in some
    /// order of the files and for some creators.
    fn can_be_nested(&self, stack: &[(TypeId, Kinds)]) -> bool {
        let Some((_, kinds)) = stack.last().filter(|_| stack.len() >= 3) else {
            return false;
        };
        kinds.iter().any(|&kind| {
            let is_same = |&it: &RecursionId| it == kind || it == ANY_KIND || kind == ANY_KIND;
            let same = || stack.iter().filter(|(_, kinds)| kinds.iter().any(is_same));
            // PERF: the order looks into the types.
            same().count() >= 3 && {
                let mut last = TypeId::NIL;
                let newer = same().filter(|&&(t, _)| {
                    let last = std::mem::replace(&mut last, t);
                    last.is_nil() || self.can_be_newer(t, last)
                });
                newer.count() >= 3
            }
        })
    }

    /// The recursion identities that `t` can have, whoever has made it. As Go
    /// `getRecursionIdentity`, but this makes no type.
    fn kinds_of(&self, mut t: TypeId) -> Kinds {
        if t.is_nil() {
            return Kinds::new();
        }
        // A circle ends in Go, too.
        for _ in 0..100 {
            let target = if t.flags().intersects(TypeFlags::INDEXED_ACCESS) {
                t.as_indexed_access_type().object_type()
            } else if (t.object_flags()).contains(ObjectFlags::INSTANTIATED_MAPPED) {
                let target = self.get(t.as_mapped_type().modifiers_type());
                if target.is_nil() {
                    return SmallVec::from_iter([ANY_KIND]);
                }
                let has_symbol = |t: TypeId| t.symbol().is_some();
                let is_target = has_symbol(target)
                    || target.flags().intersects(TypeFlags::INTERSECTION)
                        && target.types().into_iter().any(has_symbol);
                if is_target { target } else { t }
            } else {
                t
            };
            if target == t {
                break;
            }
            t = target;
        }
        if t.flags().intersects(TypeFlags::INTERSECTION) {
            return (t.types().into_iter())
                .flat_map(|t| self.kinds_of(t))
                .collect();
        }
        let origin = origin_of_reference(t).map(|(origin, _)| origin);
        SmallVec::from_iter([origin.unwrap_or_else(|| self.get_recursion_identity_from_target(t))])
    }
}
