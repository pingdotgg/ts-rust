//! Two memos of inference walks (`infer_types`).
//!
//! Not in Go. Go walks the same pairs of types again and again: each use of
//! `Schema.optional(..)` in the same contextual type infers from the same
//! contextual return type, from inferences without candidates, and most
//! walks go through the members of the same few interfaces.
//! - `InferMemo::walks` has the inferences after a whole walk. Its key is
//!   the source, the target, the start priority and the inferences before
//!   the walk.
//! - `InferMemo::actions` has the calls of `invoke_once` that the action of
//!   such a call made. Two actions can have the same `InferenceKey`: an alias
//!   compares its type arguments, but when it is the constraint of the source,
//!   its members.
//!
//! Work is kept only when it left the checker as it was and read only values
//! that are final. Then Go takes the same path the next time:
//! - It allocated nothing in the heap. All types, symbols, signatures,
//!   mappers and their lists live there. So it made no type, and filled no
//!   lazy field with a new object. It took no type id either: a kept union
//!   call takes one for the origin type that Go makes (`UnionCalls`).
//! - It instantiated nothing, reported nothing and set no reliability flag of
//!   Go. With `READS_ORDER` it is kept for the check of this file.
//! - It read no value that can still change (`unsettled`): the circular
//!   answer of `push_type_resolution`, `get_actual_type_variable` of a type
//!   that is not resolved and the instantiation limits
//!   (`ConstTypeVariableMemo::mark`), a return type or a signature in
//!   resolution, the empty variance list of an open computation, the answer
//!   "not empty" for an anonymous type without members, an inference of
//!   another context, the cache of an active mapper, a checked expression.
//! - No call was open that shows a part of its result before its end
//!   (`partial`): base types, members, late-bound members, and the flag of a
//!   reduced intersection.
//! - No later write changed a last-writer-wins field that it can have read
//!   (`ConstTypeVariableMemo::overwrites`).
//!
//! The other lazy fields get one value, once.
//!
//! A walk itself changes only the priority, the top level flag and the
//! candidates of the inferences (Go inferFromTypes, inference.go:154), and Go
//! clears the cached inferences exactly when one of these changes
//! (clearCachedInferences). So the inferences after it are all of its result.
//!
//! An action that is kept also read nothing of the `InferenceState` that is
//! not in its key (`ask`), outside of its calls of `invoke_once`. So these
//! calls are all of its result. They run as in Go: `visited`, the stacks and
//! the priorities are those of the current walk.

use crate::checker::inference_p1::InferenceKey;
use crate::prelude::*;

/// Walks with fewer steps (calls of `infer_from_types`) are not kept: the
/// key costs about as much as the walk.
const MIN_STEPS: u32 = 16;
/// Calls with more inferences are not kept.
const MAX_INFERENCES: usize = 8;

/// The action of `invoke_once`.
pub type InferenceAction = fn(&mut Checker, &mut InferenceState, TypeId, TypeId);
/// A call of `invoke_once`. The state of the walk is that of the key.
pub type InferenceCall = (InferenceKey, InferenceAction);

/// `Checker::infer_memo`.
#[derive(Default)]
pub struct InferMemo {
    /// The key of a walk to the inferences after it (`push_inferences`). An
    /// empty list: it changed nothing.
    walks: FxHashMap<Box<[u32]>, Walk>,
    /// The buffer of the last key of `walks`.
    key: Vec<u32>,
    /// A call to the calls that its action made: a range of `calls`, and
    /// `READS_ORDER` or nothing.
    actions: FxHashMap<InferenceCall, (u32, u32, RelationComparisonResult)>,
    calls: Vec<InferenceCall>,
    /// The keys of `walks` and `actions` that are only for this file
    /// (`RelationComparisonResult::READS_ORDER`).
    walks_of_file: Vec<Box<[u32]>>,
    actions_of_file: Vec<InferenceCall>,
    /// The `ConstTypeVariableMemo::overwrites` of `actions`.
    overwrites: u32,
    /// Calls of `infer_from_types`.
    pub steps: u32,
    /// Moves when a value is read that can still change.
    pub unsettled: u32,
    /// A checked expression can read and write any state.
    pub checked_expressions: u32,
    /// The open calls that show a part of their result before their end.
    pub partial: u32,
    asked: std::cell::Cell<u32>,
}

#[derive(Debug)]
struct Walk {
    after: Box<[u32]>,
    /// `READS_ORDER` or nothing.
    reads_order: RelationComparisonResult,
}

impl InferMemo {
    /// The check of a new file begins.
    pub fn start_file(&mut self) {
        for key in self.walks_of_file.drain(..) {
            self.walks.remove(&key);
        }
        for call in self.actions_of_file.drain(..) {
            self.actions.remove(&call);
        }
    }

    /// Notes that an action reads the inferences or changes the state of the
    /// walk.
    #[inline]
    pub fn ask(&self) {
        self.asked.set(self.asked.get().wrapping_add(1));
    }
}

impl Checker {
    /// `effects`, with all that is made in the heap and the checked expressions.
    #[inline]
    fn infer_memo_mark(&self) -> u64 {
        self.heap.place() + self.effects() + u64::from(self.infer_memo.checked_expressions)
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
        // With a blocked source (`is_from_inference_blocked_source`, only in
        // the language service) a walk infers less.
        if !self.skip_direct_inference_nodes.is_empty() {
            return self.infer_from_types(s, source, target);
        }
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
        if let Some(Walk { after, reads_order }) = self.infer_memo.walks.get(&key[..]) {
            self.reliability_flags |= *reads_order;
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
            && !self
                .reliability_flags
                .intersects(RelationComparisonResult::REPORTS_MASK)
        {
            let mut after = Vec::new();
            self.push_inferences(n, &mut after);
            if after[..] == key[inferences..] {
                after.clear();
            }
            let walk = Walk {
                after: after.into(),
                reads_order: self.reliability_flags,
            };
            if walk.reads_order != RelationComparisonResult::NONE {
                self.infer_memo.walks_of_file.push(key[..].into());
            }
            self.infer_memo.walks.insert(key[..].into(), walk);
        }
        self.reliability_flags |= flags;
        self.infer_memo.key = key;
    }

    /// `infer_memo_mark` with the reads of the inference state.
    #[inline]
    fn action_mark(&self) -> u64 {
        self.infer_memo_mark() + u64::from(self.infer_memo.asked.get())
    }

    /// Notes a call of `invoke_once` for the open action.
    #[inline]
    pub fn log_call(&mut self, n: &mut InferenceState, call: InferenceCall) {
        if n.open_action.is_some() {
            if n.open_action == Some(self.action_mark()) {
                n.calls.push(call);
            } else {
                n.open_action = None;
            }
        }
    }

    /// Runs the action of `invoke_once`, or makes the calls that it made the
    /// last time.
    pub fn infer_action(&mut self, n: &mut InferenceState, call: InferenceCall) {
        let (key, action) = call;
        let caller = n.open_action.take();
        let overwrites = self.const_type_variable_memo.overwrites;
        if self.infer_memo.overwrites != overwrites {
            self.infer_memo.overwrites = overwrites;
            self.infer_memo.actions.clear();
        }
        if let Some(&(start, end, reads_order)) = self.infer_memo.actions.get(&call) {
            self.reliability_flags |= reads_order;
            for i in start..end {
                let (call, action) = self.infer_memo.calls[i as usize];
                (n.priority, n.contravariant, n.bivariant) =
                    (call.priority, call.contravariant, call.bivariant);
                self.invoke_once(n, call.source, call.target, action);
            }
            (n.priority, n.contravariant, n.bivariant) =
                (key.priority, key.contravariant, key.bivariant);
        } else {
            let start = n.calls.len();
            n.open_action = Some(self.action_mark());
            action(self, n, key.source, key.target);
            if n.open_action == Some(self.action_mark())
                && self.infer_memo.partial == 0
                && !self
                    .reliability_flags
                    .intersects(RelationComparisonResult::REPORTS_MASK)
            {
                let memo = &mut self.infer_memo;
                let reads_order = self.reliability_flags;
                if reads_order != RelationComparisonResult::NONE {
                    memo.actions_of_file.push(call);
                }
                let first = memo.calls.len() as u32;
                memo.calls.extend_from_slice(&n.calls[start..]);
                let end = memo.calls.len() as u32;
                memo.actions.insert(call, (first, end, reads_order));
            }
            n.calls.truncate(start);
        }
        // The work of the calls is not work of the caller.
        n.open_action = caller.map(|_| self.action_mark());
    }
}
