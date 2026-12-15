//! A memo of whole inference walks (`infer_types`).
//!
//! Not in Go. Go walks the same source and target again and again: each use
//! of `Schema.optional(..)` in the same contextual type infers from the same
//! contextual return type, from inferences without candidates.
//!
//! A walk is a function of its source, its target, the start priority, the
//! inferences of its context (this is the key) and the state of the checker.
//! It is kept only when it left the checker as it was and read only values
//! that are final, so Go's next walk with the same key takes the same path:
//! - It allocated nothing in the heap. All types, symbols, signatures,
//!   mappers and their lists live there. So it made no type, and filled no
//!   lazy field with a new object.
//! - It instantiated nothing, reported nothing and set no reliability flag.
//! - It read no value that can still change (`unsettled`): the circular
//!   answer of `push_type_resolution`, `get_actual_type_variable` of a type
//!   that is not resolved and the instantiation limits
//!   (`ConstTypeVariableMemo::mark`), a return type or a signature in
//!   resolution, the empty variance list of an open computation, the answer
//!   "not empty" for an anonymous type without members, an inference of
//!   another context, a checked expression.
//! - No call was open that shows a part of its result before its end
//!   (`partial`): base types, members, late-bound members, and the flag of a
//!   reduced intersection.
//! - No later write changed a last-writer-wins field that it can have read
//!   (`ConstTypeVariableMemo::overwrites`, a part of the key).
//!
//! The other lazy fields get one value, once. The walk itself changes only
//! the priority, the top level flag and the candidates of the inferences
//! (Go inferFromTypes, inference.go:154), and Go clears the cached inferences
//! exactly when one of these changes (clearCachedInferences). So a kept walk
//! is the record of the inferences after it.

use crate::prelude::*;

/// Walks with fewer steps (calls of `infer_from_types`) are not kept: the
/// key costs about as much as the walk.
const MIN_STEPS: u32 = 16;
/// Calls with more inferences are not kept.
const MAX_INFERENCES: usize = 8;

/// `Checker::infer_memo`.
#[derive(Default)]
pub struct InferMemo {
    /// The key of a walk to the inferences after it (`push_inferences`). An
    /// empty list: it changed nothing.
    walks: FxHashMap<Box<[u32]>, Box<[u32]>>,
    /// Calls of `infer_from_types`.
    pub steps: u32,
    /// Moves when a value is read that can still change.
    pub unsettled: u32,
    /// The open calls that show a part of their result before their end.
    pub partial: u32,
    /// The buffer of the last key.
    key: Vec<u32>,
}

/// What a walk must leave as it was to be kept.
#[derive(PartialEq, Eq)]
struct Mark {
    heap: u64,
    instantiations: u32,
    total_instantiations: u32,
    diagnostics: i32,
    unsettled: (u32, u64),
}

impl Checker {
    fn infer_memo_mark(&self) -> Mark {
        Mark {
            heap: self.heap.mark(),
            instantiations: self.instantiation_count,
            total_instantiations: self.total_instantiation_count,
            diagnostics: self.diagnostics.count as i32 + self.suggestion_diagnostics.count as i32,
            unsettled: (
                self.infer_memo.unsettled,
                self.const_type_variable_memo.mark,
            ),
        }
    }

    /// Appends all that a walk reads and writes of the inferences of `n`.
    fn push_inferences(&self, n: InferenceContextId, out: &mut Vec<u32>) {
        for info in &self.inference_context(n).inferences {
            out.extend([
                info.type_parameter.bits(),
                info.priority.bits() as u32,
                info.implied_arity as u32,
                u32::from(info.top_level) | u32::from(info.is_fixed) << 1,
            ]);
            for list in [info.candidates(), info.contra_candidates()] {
                out.push(list.len() as u32);
                out.extend(list.iter().map(|t| t.bits()));
            }
        }
    }

    /// `infer_from_types` of the source and target of `infer_types`.
    pub fn infer_from_types_memo(
        &mut self,
        s: &mut InferenceState,
        source: TypeId,
        target: TypeId,
    ) {
        if !target.long_inference() {
            let steps = self.infer_memo.steps;
            self.infer_from_types(s, source, target);
            if self.infer_memo.steps.wrapping_sub(steps) >= MIN_STEPS {
                target.set_long_inference(true);
            }
            return;
        }
        let n = s.inferences;
        if self.inference_context(n).inferences.len() > MAX_INFERENCES {
            return self.infer_from_types(s, source, target);
        }
        let mut key = std::mem::take(&mut self.infer_memo.key);
        key.clear();
        key.extend([
            source.bits(),
            target.bits(),
            s.priority.bits() as u32,
            u32::from(s.contravariant),
            self.const_type_variable_memo.overwrites,
        ]);
        let inferences = key.len();
        self.push_inferences(n, &mut key);
        if let Some(after) = self.infer_memo.walks.get(&key[..]) {
            if !after.is_empty() {
                let infos = &mut self.inference_contexts[n.index()].inferences;
                let mut words = after.iter().copied();
                for info in infos.iter_mut() {
                    let mut next = || words.next().unwrap();
                    let (_, priority, _, bits) = (next(), next(), next(), next());
                    info.priority = InferencePriority(priority as i32);
                    info.top_level = bits & 1 != 0;
                    info.clear_candidates();
                    for contra in [false, true] {
                        for _ in 0..next() {
                            info.push_candidate(TypeId::of(next()), contra);
                        }
                    }
                }
                self.clear_cached_inferences(n);
            }
            self.infer_memo.key = key;
            return;
        }
        let mark = self.infer_memo_mark();
        let steps = self.infer_memo.steps;
        let flags = std::mem::take(&mut self.reliability_flags);
        self.infer_from_types(s, source, target);
        if self.infer_memo.steps.wrapping_sub(steps) >= MIN_STEPS
            && mark == self.infer_memo_mark()
            && self.infer_memo.partial == 0
            && self.reliability_flags == RelationComparisonResult::NONE
        {
            let mut after = Vec::new();
            self.push_inferences(n, &mut after);
            if after[..] == key[inferences..] {
                after.clear();
            }
            self.infer_memo.walks.insert(key[..].into(), after.into());
        }
        self.reliability_flags |= flags;
        self.infer_memo.key = key;
    }
}
