//! A memo of `JSX.LibraryManagedAttributes` for the intrinsic elements.
//!
//! Not in Go. Go makes a new signature type for each `<div>`, so no cache of
//! the checker finds the alias for it again. With React each evaluation makes
//! about 26 types and 50 symbols, and ends at the attributes that it got.
//!
//! The first evaluations fill the lazy fields and the caches. When two in a
//! row gave the same type and did the same work, nothing was left to fill: what
//! the first one wrote is there for the second one, which then does less. So
//! each later one does this work again, for another new signature type, until
//! a value is replaced (`lazy::changes`). It is replaced by the addition of its
//! counts. The limits of Go read them, and `--extendedDiagnostics` prints them.
//! An evaluation is not kept when it did or read something else (`note_other`).
//!
//! In a store each checker has a memo of its own. An evaluation opens inference
//! contexts, so it always reads unfinished state. It is kept when all of that
//! was its own.

use crate::checker::relater_p1::RelationKind;
use crate::prelude::*;
use std::cell::Cell;

/// The namespace, the type of the tag in `JSX.IntrinsicElements`, the type of
/// the attributes, and "in a JavaScript file".
pub type ManagedKey = (SymbolId, TypeId, TypeId, bool);

/// What an evaluation did: the types, symbols, signatures and instantiations,
/// the results of each relation, and `lazy::touches`.
type Work = [u32; 10];

const RELATIONS: [RelationKind; 5] = [
    RelationKind::Identity,
    RelationKind::Subtype,
    RelationKind::StrictSubtype,
    RelationKind::Assignable,
    RelationKind::Comparable,
];

/// The last evaluation for a key.
#[derive(Clone, Copy)]
struct Evaluation {
    result: TypeId,
    work: Work,
    /// `Checker::asked` of it.
    asks: u32,
    /// The `lazy::changes` before it.
    changes: u64,
    /// The one before it was the same.
    repeats: bool,
}

#[derive(Default)]
pub struct ManagedMemo {
    evaluations: FxHashMap<ManagedKey, Evaluation>,
    others: Cell<u32>,
}

impl ManagedMemo {
    /// Notes what `Work` does not show: an error, because it can be at the
    /// current node, and an answer that no cache keeps now, but that other code
    /// can put there.
    pub fn note_other(&self) {
        self.others.set(self.others.get() + 1);
    }
}

impl Checker {
    fn work(&self) -> Work {
        let mut work = [0; 10];
        work[..4].copy_from_slice(&[
            self.type_count,
            self.symbol_count,
            self.signature_count,
            self.total_instantiation_count,
        ]);
        for (n, kind) in work[4..9].iter_mut().zip(RELATIONS) {
            *n = self.relation_of(kind).borrow().own_size();
        }
        work[9] = lazy::touches() as u32;
        work
    }

    /// What is not in `work`.
    pub(super) fn other_effects(&self) -> (usize, i32, u32, u32) {
        (
            self.job.deferred_diagnostic_callbacks.len(),
            self.flow_invocation_count,
            self.infer_memo.checked_expressions,
            self.managed_memo.others.get(),
        )
    }

    /// Adds the counts of `work`. False when Go could stop at a limit on the
    /// way: 5 M instantiations (checker.go:22608), or 2 M results of one
    /// comparison, fewer when the relation has results (relater.go:369).
    fn add_counts(&mut self, work: &Work) -> bool {
        let results = || RELATIONS.into_iter().zip(&work[4..9]);
        let size = |kind| self.relation_of(kind).borrow().size() as u32;
        if self.instantiation_count + work[3] >= 5_000_000
            || results().any(|(kind, n)| size(kind) + 8 * n >= 15_000_000)
        {
            return false;
        }
        self.type_count += work[0];
        self.symbol_count += work[1];
        self.signature_count += work[2];
        self.add_instantiations(work[3]);
        for (kind, &n) in results() {
            self.relation_of(kind).borrow_mut().add_skipped(n as usize);
        }
        true
    }

    /// The result of `evaluate`, which depends only on `key`.
    pub fn managed_attributes(
        &mut self,
        key: ManagedKey,
        evaluate: impl FnOnce(&mut Self) -> TypeId,
    ) -> TypeId {
        // The depth of an open instantiation or constraint counts too. The
        // language service can block inferences, and a trace shows each type.
        if !self.instantiation_stack.is_empty()
            || self.conditional_constraint_depth != 0
            || !self.skip_direct_inference_nodes.is_empty()
            || self.tracer.is_some()
        {
            return evaluate(self);
        }
        let changes = lazy::changes();
        let last = self.managed_memo.evaluations.get(&key).copied();
        let last = last.filter(|last| last.changes == changes);
        if let Some(last) = last
            && last.repeats
            && self.add_counts(&last.work)
        {
            self.take_asks(last.asks);
            return last.result;
        }
        // An evaluation in an open computation can see a circle or a part of
        // its result.
        if !self.type_resolutions.is_empty() || self.shows_part() {
            return evaluate(self);
        }
        let (mut work, others) = (self.work(), self.other_effects());
        let flags = std::mem::take(&mut self.reliability_flags);
        let frame = self.begin();
        let result = evaluate(self);
        let asks = self.asked();
        // The end notes a read when the frame depends on an older one, or when
        // another thread was the first with one of its values.
        let reads = self.unfinished_reads();
        self.end(frame);
        let is_final = reads == self.unfinished_reads();
        for (n, after) in work.iter_mut().zip(self.work()) {
            *n = after.wrapping_sub(*n);
        }
        if is_final
            && others == self.other_effects()
            && self.reliability_flags == RelationComparisonResult::NONE
        {
            let repeats = last.is_some_and(|last| last.result == result && last.work == work);
            let evaluation = Evaluation {
                result,
                work,
                asks,
                changes,
                repeats,
            };
            self.managed_memo.evaluations.insert(key, evaluation);
        }
        self.reliability_flags |= flags;
        result
    }
}
