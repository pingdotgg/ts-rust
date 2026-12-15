//! A memo of `JSX.LibraryManagedAttributes` for the intrinsic elements.
//!
//! Not in Go. Go makes a new signature type for each `<div>`, so no cache of
//! the checker finds the alias for it again. With React each evaluation makes
//! about 26 types and 50 symbols, and ends at the attributes that it got.
//!
//! The first evaluation fills the lazy fields and the caches. The second one
//! is measured. When it gave the same type, changed nothing but counts and
//! read only values that are final (`infer_memo.rs`), each later one does
//! the same again, for another new signature type. It is replaced by the
//! addition of its counts. The limits of Go read them, and
//! `--extendedDiagnostics` prints them.

use crate::checker::relater_p1::RelationKind;
use crate::prelude::*;

/// The namespace, the type of the tag in `JSX.IntrinsicElements`, the type of
/// the attributes, and "in a JavaScript file".
pub type ManagedKey = (SymbolId, TypeId, TypeId, bool);

/// The types, symbols, signatures and instantiations, and the results of each
/// relation.
type Counts = [u32; 9];

const RELATIONS: [RelationKind; 5] = [
    RelationKind::Identity,
    RelationKind::Subtype,
    RelationKind::StrictSubtype,
    RelationKind::Assignable,
    RelationKind::Comparable,
];

/// The result of the last evaluation, the version of the checker before it, and
/// the counts of the next one when they are known. A new version: a merge of
/// symbols or `ConstTypeVariableMemo::overwrites` can change the result.
#[derive(Default)]
pub struct ManagedMemo(FxHashMap<ManagedKey, (TypeId, u64, Option<Counts>)>);

impl Checker {
    fn counts(&self) -> Counts {
        let mut counts = [0; 9];
        counts[..4].copy_from_slice(&[
            self.type_count,
            self.symbol_count,
            self.signature_count,
            self.total_instantiation_count,
        ]);
        for (count, kind) in counts[4..].iter_mut().zip(RELATIONS) {
            *count = self.relation_of(kind).borrow().size() as u32;
        }
        counts
    }

    /// Adds `counts`. False when Go could stop at a limit on the way: 5 M
    /// instantiations (checker.go:22608), or 2 M results of one comparison,
    /// fewer when the relation has results (relater.go:369).
    fn add_counts(&mut self, counts: &Counts) -> bool {
        let sizes = &self.counts()[4..];
        if self.instantiation_count + counts[3] >= 5_000_000
            || sizes
                .iter()
                .zip(&counts[4..])
                .any(|(size, n)| size + 8 * n >= 15_000_000)
        {
            return false;
        }
        self.type_count += counts[0];
        self.symbol_count += counts[1];
        self.signature_count += counts[2];
        self.total_instantiation_count += counts[3];
        self.instantiation_count += counts[3];
        for (kind, &n) in RELATIONS.into_iter().zip(&counts[4..]) {
            self.relation_of(kind).borrow_mut().skipped += n as usize;
        }
        true
    }

    /// The result of `evaluate`, which depends only on `key`.
    pub fn managed_attributes(
        &mut self,
        key: ManagedKey,
        evaluate: impl FnOnce(&mut Self) -> TypeId,
    ) -> TypeId {
        // In an open instantiation or constraint, the caches of its mappers and
        // its depth count too. The language service can block inferences, and a
        // trace shows each type.
        if !self.instantiation_stack.is_empty()
            || self.conditional_constraint_depth != 0
            || !self.skip_direct_inference_nodes.is_empty()
            || self.tracer.is_some()
        {
            return evaluate(self);
        }
        let version = self.merge_version + u64::from(self.const_type_variable_memo.overwrites);
        let last = self.managed_memo.0.get(&key).copied();
        let last = last.filter(|last| last.1 == version);
        if let Some((result, _, Some(counts))) = last
            && self.add_counts(&counts)
        {
            return result;
        }
        let mut counts = self.counts();
        let mark = self.managed_mark();
        let flags = std::mem::take(&mut self.reliability_flags);
        let cut_constraint = std::mem::take(&mut self.order_signs.cut_constraint);
        let first = self.inference_contexts.len() as u32;
        let outer = std::mem::replace(&mut self.infer_memo.first_own_context, first);
        let result = evaluate(self);
        self.infer_memo.first_own_context = outer;
        for (count, after) in counts.iter_mut().zip(self.counts()) {
            *count = after - *count;
        }
        let is_settled = last.is_some_and(|last| last.0 == result)
            && self.managed_mark() == mark + counts[..4].iter().map(|&n| u64::from(n)).sum::<u64>()
            && self.infer_memo.partial == 0
            && self.reliability_flags == RelationComparisonResult::NONE
            && !self.order_signs.cut_constraint;
        self.reliability_flags |= flags;
        self.order_signs.cut_constraint |= cut_constraint;
        let counts = is_settled.then_some(counts);
        self.managed_memo.0.insert(key, (result, version, counts));
        result
    }

    /// `effects` and the checked expressions, without the reads of the mappers
    /// that the evaluation made itself.
    fn managed_mark(&self) -> u64 {
        self.effects() + u64::from(self.infer_memo.checked_expressions)
            - u64::from(self.infer_memo.own_reads)
    }
}
