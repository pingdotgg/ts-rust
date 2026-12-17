//! The memos of inference walks (`infer_types`).
//!
//! Not in Go. Go walks the same pairs of types again and again: each use of
//! `Schema.optional(..)` in the same contextual type infers from the same
//! contextual return type, from inferences without candidates, and most
//! walks go through the members of the same few interfaces.
//! - `InferMemo::walks` has the inferences after a whole walk. Its key is
//!   the source, the target, the start priority and the inferences before
//!   the walk. A walk that found no type parameter of its inferences has a
//!   shorter key (`set_blind_key`).
//! - `InferMemo::last` has the calls of `invoke_once` in the last long walk
//!   that is not in `walks`, for the next walk (`infer_visits.rs`).
//! - `InferMemo::actions` has the calls of `invoke_once` that the action of
//!   such a call made. Two actions can have the same `InferenceKey`: an alias
//!   compares its type arguments, but when it is the constraint of the source,
//!   its members.
//!
//! Work is kept only when it left the checker as it was and read only values
//! that are final. Then Go takes the same path the next time:
//! - It read no lazy field without a value and wrote none (`lazy::touches`).
//!   This is also the note of code that reads another value that can still
//!   change: the type of an inference that is not fixed, the cache of an
//!   active mapper, a circular answer, an empty variance list. A reported
//!   error counts too (`Checker::keeps_error`).
//! - No computation was open that shows a part of its result before its end
//!   (`open`): the members of an anonymous or mapped type, a flag before its
//!   answer, a field with a first value that is replaced. When such a
//!   computation does much other work, only the work that reads the part is
//!   not kept (`open_record`, `read`).
//! - It made nothing in the heap, instantiated nothing, checked no
//!   expression and set no reliability flag. All types, symbols, signatures,
//!   mappers and their lists live in the heap. It took no type id either: a
//!   kept union call takes one for the origin type that Go makes
//!   (`UnionCalls`).
//! - Since then no value was replaced (`lazy::changes`). Go writes many
//!   lazy fields again when the computation of the value asked for the same
//!   field, and the last write stays.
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
//!
//! In a store the work stays for the next file, but not when it read a value
//! with a cost (`costs`): each file must pay for that. And not when it asked
//! for something that a job notes (`Checker::job_asks`): who takes the work asks
//! for nothing. The job that did the work has the notes until it loses them.
//! What a value says that it has asked for (`asks.rs`) stays with the work: who
//! takes the work asks for the same.

use crate::checker::infer_visits::{InferenceAction, InferenceKey, LastWalk, SecondWalk};
use crate::prelude::*;
use rustc_hash::FxBuildHasher;
use std::hash::BuildHasher;

/// Walks with fewer steps (calls of `infer_from_types`) are not kept: the
/// key costs about as much as the walk.
const MIN_STEPS: u32 = 16;
/// Calls with more inferences are not kept.
const MAX_INFERENCES: usize = 8;
/// Shorter walks are not kept for the next walk of the same types.
const MIN_LAST_STEPS: u32 = 64;
/// The length of `InferMemo::seen`, a power of two.
const SEEN: usize = 1 << 14;

/// A call of `invoke_once` without the priority `RETURN_TYPE`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ActionKey(InferenceKey, InferenceAction);

impl FlatKey for ActionKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        self.0.flat_hash() ^ self.1 as u64
    }
}

/// What a walk did up to now. The difference of two is the work between them.
#[derive(Clone, Copy, Default)]
pub struct WalkCounts {
    /// `Checker::infer_memo_mark`.
    effects: u64,
    /// `Checker::work_for_job`.
    for_job: u64,
    /// The counts of `InferMemo` with these names.
    asked: u32,
    found: u32,
    steps: u32,
}

impl WalkCounts {
    #[inline]
    fn minus(&self, other: &Self) -> Self {
        Self {
            effects: self.effects.wrapping_sub(other.effects),
            for_job: self.for_job.wrapping_sub(other.for_job),
            asked: self.asked.wrapping_sub(other.asked),
            found: self.found.wrapping_sub(other.found),
            steps: self.steps.wrapping_sub(other.steps),
        }
    }
}

/// `Checker::infer_memo`.
#[derive(Default)]
pub struct InferMemo {
    /// The key of a walk to its owner and the inferences after it
    /// (`push_inferences`). An empty list: it changed nothing.
    walks: FxHashMap<Box<[u32]>, (Owner, Box<[u32]>)>,
    /// The buffer of the last key of `walks`.
    key: Vec<u32>,
    /// A call to its owner and the calls that its action made: a range of
    /// `calls`.
    actions: ClearMap<ActionKey, (Owner, u32, u32)>,
    calls: Vec<ActionKey>,
    /// How many jobs this checker had before, and how many times a job has lost
    /// some of its notes.
    jobs: u32,
    /// The runs of `calls` that are open.
    replays: u32,
    /// The last long walk that is not in `walks`.
    last: Option<Box<LastWalk>>,
    /// An intersection to the intersection of its types, and `lazy::changes`.
    intersections: FlatMap<TypeId, (TypeId, u32)>,
    /// Parts of the hashes of the last actions that are not in `actions`: one
    /// that has little work of its own is kept only when it runs again.
    seen: Vec<u32>,
    /// The `lazy::changes` of `walks` and `actions`.
    changes: u64,
    /// Calls of `infer_from_types`.
    pub steps: u32,
    /// A checked expression can read and write any state.
    pub checked_expressions: u32,
    /// The computations that are open (`open`).
    pub partial: u32,
    /// The types and signatures that show only a part now, but whose
    /// computation does much other work (`open_record`).
    open_records: Vec<u32>,
    asked: std::cell::Cell<u32>,
    /// The answers of `get_inference_info_for_type` that are not `None`, and
    /// the repeats of calls whose answers can depend on them (`Visits::open`).
    pub found: std::cell::Cell<u32>,
}

/// The number of a job for work that each job can use. The first job has 1.
const ALL_JOBS: u32 = 0;

/// Who can use some work.
#[derive(Clone, Copy, Default)]
struct Owner {
    job: u32,
    /// What it has asked for (`asks.rs`), but for the calls of an action.
    asks: u32,
}

/// The most calls of kept actions (8 MB). One walk of elysia has 3 million.
const MANY_CALLS: usize = 1 << 19;

impl InferMemo {
    /// The check of a file ends, or it has lost some notes.
    pub fn end_job(&mut self) {
        self.jobs += 1;
    }

    /// True when the job that runs now can use the work of `job`.
    #[inline]
    fn is_for(&self, job: u32) -> bool {
        job == ALL_JOBS || job == self.jobs + 1
    }

    /// Notes that an action reads the inferences or changes the state of the
    /// walk.
    #[inline]
    pub fn ask(&self) {
        self.asked.set(self.asked.get().wrapping_add(1));
    }

    /// The start of a computation that shows a part of its result before its
    /// end.
    pub fn open(&mut self) {
        self.partial += 1;
    }

    /// The end of the computation.
    pub fn close(&mut self) {
        self.partial -= 1;
        lazy::touch();
    }

    /// `open` for one type or signature: only the work that reads it (`read`)
    /// is not kept.
    pub fn open_record(&mut self, record: u32) {
        self.open_records.push(record);
    }

    pub fn close_record(&mut self) {
        self.open_records.pop();
    }

    /// Notes a read of `record`. True when it is open.
    #[inline]
    pub fn read(&self, record: u32) -> bool {
        let is_open = self.open_records.contains(&record);
        if is_open {
            lazy::touch();
        }
        is_open
    }

    /// Notes a run of an action. True when it ran before, not long ago.
    fn is_seen(&mut self, key: &ActionKey) -> bool {
        self.seen.resize(SEEN, 0);
        let hash = key.flat_hash();
        let (i, tag) = (hash as usize % SEEN, (hash >> 32) as u32);
        std::mem::replace(&mut self.seen[i], tag) == tag
    }

    /// Drops all when a value was replaced.
    #[inline]
    fn forget_changed(&mut self) {
        let changes = lazy::changes();
        if self.changes != changes {
            self.changes = changes;
            self.walks.clear();
            self.actions.clear();
            if self.replays == 0 {
                self.calls.clear();
            }
        }
    }
}

impl Checker {
    /// `lasting_effects`, with all that is made in the heap. It does not move for
    /// `Owner::asks`.
    #[inline]
    fn infer_memo_mark(&self) -> u64 {
        self.heap.place() + self.effects() + self.open_reads() + lazy::changes()
    }

    /// Moves when work is only for this job.
    #[inline]
    pub(super) fn work_for_job(&self) -> u64 {
        self.cost_reads() + self.job_asks()
    }

    /// The job of work that began with this `work_for_job`.
    #[inline]
    fn job_of_work(&self, for_job: u64) -> u32 {
        if for_job == self.work_for_job() {
            ALL_JOBS
        } else {
            self.infer_memo.jobs + 1
        }
    }

    /// Can this job use the work of `owner`?
    #[inline]
    fn can_repeat(&self, owner: Owner) -> bool {
        self.infer_memo.is_for(owner.job) && self.can_take_asks(owner.asks)
    }

    /// The work of `owner` runs again.
    #[inline]
    fn repeat_work(&self, owner: Owner) {
        if owner.job != ALL_JOBS {
            self.repeat_cost_read();
            self.count_ask();
        }
        self.take_asks(owner.asks);
    }

    /// Appends all that a walk reads and writes of `inferences`.
    pub(super) fn push_inferences(inferences: Inferences, out: &mut Vec<u32>) {
        for info in inferences.iter() {
            out.extend([
                info.type_parameter().bits(),
                info.priority().bits() as u32,
                info.implied_arity() as u32,
                u32::from(info.top_level()) | u32::from(info.is_fixed()) << 1,
            ]);
            for list in [info.candidates(), info.contra_candidates()] {
                out.push(list.len() as u32);
                out.extend(list.iter().map(|t| t.bits()));
            }
        }
    }

    /// Gives `inferences` what `push_inferences` has taken.
    pub(super) fn set_inferences(
        &self,
        inferences: Inferences,
        words: &mut impl Iterator<Item = u32>,
    ) {
        let mut next = || words.next().expect("`push_inferences` has made them");
        for info in inferences.iter() {
            let (_, priority, _, bits) = (next(), next(), next(), next());
            info.set_priority(InferencePriority(priority as i32));
            info.set_top_level(bits & 1 != 0);
            info.set_is_fixed(bits & 2 != 0);
            info.clear_candidates();
            for contra in [false, true] {
                for _ in 0..next() {
                    info.add_candidate(&self.inference_heap, TypeId::of(next()), contra);
                }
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
        let is_kept = target.long_inference();
        if is_kept && s.inferences.len() > MAX_INFERENCES {
            return self.infer_from_types(s, source, target);
        }
        let mut key = Vec::new();
        if is_kept {
            self.infer_memo.forget_changed();
            key = std::mem::take(&mut self.infer_memo.key);
            Self::set_blind_key(s, source, target, &mut key);
            if let Some(&(owner, _)) = self.infer_memo.walks.get(&key[..])
                && self.can_repeat(owner)
            {
                self.repeat_work(owner);
                self.infer_memo.key = key;
                return;
            }
            key.clear();
            key.extend([
                source.bits(),
                target.bits(),
                s.priority.bits() as u32,
                u32::from(s.contravariant),
            ]);
            Self::push_inferences(s.inferences, &mut key);
            if let Some((owner, after)) = self.infer_memo.walks.get(&key[..])
                && self.can_repeat(*owner)
            {
                self.repeat_work(*owner);
                if !after.is_empty() {
                    self.set_inferences(s.inferences, &mut after.iter().copied());
                    self.clear_cached_inferences(s.inferences);
                }
                self.infer_memo.key = key;
                return;
            }
        }
        let for_job = self.work_for_job();
        let part = self.begin_walk_asks(&mut s.asks);
        if is_kept && self.infer_memo.last.is_some() {
            self.start_second_walk(s, source, target);
        }
        let mark = self.infer_memo_mark();
        let (steps, found) = (self.infer_memo.steps, self.infer_memo.found.get());
        let flags = std::mem::take(&mut self.reliability_flags);
        self.infer_from_types(s, source, target);
        let second = s.second.take();
        let asks = self.end_walk_asks(&mut s.asks, part);
        let job = self.job_of_work(for_job);
        let steps = self.infer_memo.steps.wrapping_sub(steps);
        if steps >= MIN_STEPS || second.is_some() {
            target.put_long_inference(true, self.has_frames());
            let is_blind = self.infer_memo.found.get() == found;
            let is_clean = mark == self.infer_memo_mark()
                && self.reliability_flags == RelationComparisonResult::NONE;
            if is_clean && (is_blind || is_kept) && self.can_keep_asks(asks, 0) {
                self.infer_memo.forget_changed();
                let mut after = Vec::new();
                if is_blind {
                    Self::set_blind_key(s, source, target, &mut key);
                } else {
                    Self::push_inferences(s.inferences, &mut after);
                    if after[..] == key[4..] {
                        after.clear();
                    }
                }
                let owner = Owner { job, asks };
                (self.infer_memo.walks).insert(key[..].into(), (owner, after.into()));
            }
            if !(is_clean && is_blind) && !self.is_guess() {
                // Another job must ask by itself.
                let is_for_all = asks == 0 && job == ALL_JOBS;
                self.keep_last_walk(s, source, target, second, steps, is_for_all);
            }
        }
        self.reliability_flags |= flags;
        if is_kept {
            self.infer_memo.key = key;
        }
    }

    /// Go `getIntersectionType(t.Types())`: `t` without its alias, when no
    /// type goes away. Go asks it for each inference to `t` in which no types
    /// match. An answer that is only for a job is not kept.
    pub fn get_intersection_of_its_types(&mut self, t: TypeId) -> TypeId {
        let changes = lazy::changes() as u32;
        if let Some(&(result, at)) = self.infer_memo.intersections.get(&t)
            && at == changes
        {
            return result;
        }
        let mark = |c: &Self| c.infer_memo_mark() + c.cost_reads() + c.asks();
        let before = mark(self);
        let flags = std::mem::take(&mut self.reliability_flags);
        let result = self.get_intersection_type(&t.types());
        if before == mark(self)
            && self.reliability_flags == RelationComparisonResult::NONE
        {
            self.infer_memo.intersections.insert(t, (result, changes));
        }
        self.reliability_flags |= flags;
        result
    }

    /// Lets a walk use the last walk when both are the same.
    fn start_second_walk(&mut self, s: &mut InferenceState, source: TypeId, target: TypeId) {
        let mut last = self.infer_memo.last.take().unwrap();
        let mut key = std::mem::take(&mut last.first_key);
        Self::set_blind_key(s, source, target, &mut key);
        let is_same = last.key == key && last.changes == lazy::changes();
        last.first_key = key;
        if is_same
            && last.contravariant == s.contravariant
            && self.infer_memo.is_for(last.job)
            && !self.is_guess()
        {
            self.repeat_work(Owner {
                job: last.job,
                asks: 0,
            });
            s.questions.extend(&last.questions);
            s.second = Some(SecondWalk::new(last, s.priority));
        } else {
            self.infer_memo.last = Some(last);
        }
    }

    /// Keeps the calls of a walk for the next one.
    fn keep_last_walk(
        &mut self,
        s: &mut InferenceState,
        source: TypeId,
        target: TypeId,
        second: Option<SecondWalk>,
        steps: u32,
        is_for_all: bool,
    ) {
        let changes = lazy::changes();
        if let Some(second) = second {
            if second.is_whole() && second.first.changes == changes {
                self.infer_memo.last = Some(second.first);
            }
        } else if steps >= MIN_LAST_STEPS && !s.visited.are_too_many() {
            let mut last = self.infer_memo.last.take().unwrap_or_default();
            Self::set_blind_key(s, source, target, &mut last.key);
            last.set(&mut s.visited);
            last.questions.clone_from(&s.questions);
            (last.changes, last.priority) = (changes, s.priority);
            last.job = match is_for_all {
                true => ALL_JOBS,
                false => self.infer_memo.jobs + 1,
            };
            last.contravariant = s.contravariant;
            self.infer_memo.last = Some(last);
        }
    }

    /// The key of a walk that found no type parameter of its inferences
    /// (`InferMemo::found`). It read nothing else of them and changed nothing.
    /// It takes the same path when the inferences of the same type parameters
    /// have candidates, and with the priority `RETURN_TYPE`, which no walk adds
    /// or reads before it finds one: Go infers from each contextual return
    /// type with and without it (inferTypeArguments, checker.go:9612). The
    /// direction is in the key: `infer_to_conditional_type` adds a priority
    /// only in a contravariant walk, and then other calls are repeats.
    fn set_blind_key(s: &InferenceState, source: TypeId, target: TypeId, key: &mut Vec<u32>) {
        let priority = s.priority.bits() & !InferencePriority::RETURN_TYPE.bits();
        let state = (priority as u32) << 1 | u32::from(s.contravariant);
        key.clear();
        key.extend([source.bits(), target.bits(), !state]);
        key.extend((s.inferences.iter()).map(|info| info.type_parameter().bits()));
    }

    #[inline]
    fn walk_counts(&self) -> WalkCounts {
        WalkCounts {
            effects: self.infer_memo_mark(),
            for_job: self.work_for_job(),
            asked: self.infer_memo.asked.get(),
            found: self.infer_memo.found.get(),
            steps: self.infer_memo.steps,
        }
    }

    // Ensure an inference action is performed only once for the given source and target types.
    // This includes two things:
    // Avoiding inferring between the same pair of source and target types,
    // and avoiding circularly inferring between source and target types.
    // For an example of the last, consider if we are inferring between source type
    // `type Deep<T> = { next: Deep<Deep<T>> }` and target type `type Loop<U> = { next: Loop<U> }`.
    // We would then infer between the types of the `next` property: `Deep<Deep<T>>` = `{ next: Deep<Deep<Deep<T>>> }` and `Loop<U>` = `{ next: Loop<U> }`.
    // We will then infer again between the types of the `next` property:
    // `Deep<Deep<Deep<T>>>` and `Loop<U>`, and so on, such that we would be forever inferring
    // between instantiations of the same types `Deep` and `Loop`.
    // In particular, we would be inferring from increasingly deep instantiations of `Deep` to `Loop`,
    // such that we would go on inferring forever, even though we would never infer
    // between the same pair of types.
    // Go: checker/inference.go:346 invokeOnce
    pub fn invoke_once(
        &mut self,
        n: &mut InferenceState,
        source: TypeId,
        target: TypeId,
        action: InferenceAction,
    ) {
        if self.has_frames() && self.count_work(1) {
            return;
        }
        let key = InferenceKey::new(source, target, n.priority, n.contravariant, n.bivariant);
        if let Some(second) = &mut n.second
            && let Some((p, asks)) = second.answer(key, action)
        {
            self.take_asks(asks);
            n.inference_priority = n.inference_priority.lower(p);
            return;
        }
        let visit = n.visited.len();
        if let Some(p) = n.visited.open(key, action, &self.infer_memo.found) {
            n.inference_priority = n.inference_priority.lower(p);
            return;
        }
        let first = n.visited.open_len();
        let start = self.walk_counts();
        let caller = std::mem::take(&mut n.nested);
        let caller_asks = self.begin_call_asks(&mut n.asks);
        let save_inference_priority = n.inference_priority;
        n.inference_priority = InferencePriority::MAX_VALUE;
        // We stop inferring and report a circularity if we encounter duplicate recursion identities on both
        // the source side and the target side.
        let save_expanding_flags = n.expanding_flags;
        let save_question = n.question;
        // PORT: perf. Each stack entry keeps its recursion ids, so the
        // deeply nested checks below compare ids instead of reading
        // every entry's type again (see `inference_stack_ids`).
        self.push_inference_stack(&mut n.source_stack, source);
        self.push_inference_stack(&mut n.target_stack, target);
        self.job_order.asked.set(0);
        let is_nested = self.is_deeply_nested_inference_top(&n.source_stack, 2);
        n.expanding_flags |= self.nested(
            n.expanding_flags,
            ExpandingFlags::SOURCE,
            &n.source_stack.types,
            2,
            is_nested,
        );
        let is_nested = self.is_deeply_nested_inference_top(&n.target_stack, 2);
        n.expanding_flags |= self.nested(
            n.expanding_flags,
            ExpandingFlags::TARGET,
            &n.target_stack.types,
            2,
            is_nested,
        );
        let expanding_flags = n.expanding_flags;
        let is_unsure = expanding_flags.is_unsure();
        let asked = self.job_order.asked.get();
        if asked != 0 {
            n.question = FxBuildHasher.hash_one((n.question, asked));
        }
        let caller_calls = n.second.as_mut().map(SecondWalk::start_action);
        let end = if !expanding_flags.contains(ExpandingFlags::BOTH) {
            let end = if is_unsure && !save_expanding_flags.is_unsure() && self.has_frames() {
                self.infer_in_doubt(n, key, action, first, &start)
            } else {
                self.infer_action(n, key, action, first, &start)
            };
            if n.inference_priority != InferencePriority::CIRCULARITY {
                if is_unsure {
                    n.inference_priority |= InferencePriority::UNSURE;
                    if !n.questions.contains(&n.question) {
                        n.questions.push(n.question);
                    }
                    if expanding_flags.intersects(ExpandingFlags::BY_CREATOR) {
                        n.inference_priority |= InferencePriority::BY_CREATOR;
                    }
                } else if expanding_flags.is_only_here() {
                    n.inference_priority |= InferencePriority::ONLY_HERE;
                }
            }
            end
        } else {
            if expanding_flags.intersects(ExpandingFlags::CUT) {
                self.first_decides();
            } else if expanding_flags.is_only_here() {
                self.stops_only_here(n, source, target, action);
            }
            n.inference_priority = InferencePriority::CIRCULARITY;
            self.walk_counts()
        };
        if let (Some(second), Some(calls)) = (&mut n.second, caller_calls) {
            second.end_action(calls);
        }
        n.target_stack.pop();
        n.source_stack.pop();
        n.expanding_flags = save_expanding_flags;
        n.question = save_question;
        // The calls in a second walk are not all calls.
        let is_same = n.second.is_some()
            || start.effects == end.effects
                && start.found == end.found
                && self.reliability_flags == RelationComparisonResult::NONE;
        let asks = self.end_call_asks(&mut n.asks, caller_asks);
        let same = is_same.then_some(asks);
        n.visited.close(visit, first, n.inference_priority, same);
        n.inference_priority = n.inference_priority.lower(save_inference_priority);
        n.nested = end.minus(&start.minus(&caller));
    }

    /// Go stops at this level of `n` because of the order in which this job has made
    /// the types. When it goes on in another order and an argument of `source` gives
    /// a new candidate there, that order decides about the inference.
    ///
    /// A check in the other order stops where the first one went on. The two tell if
    /// that shows, so it is no sign.
    ///
    /// PERF: this does not look at the levels below. A walk through them took more
    /// than a minute for a config of Angular.
    #[cold]
    #[inline(never)]
    fn stops_only_here(
        &self,
        n: &InferenceState,
        source: TypeId,
        target: TypeId,
        action: InferenceAction,
    ) {
        let arguments = |t: TypeId| match action {
            InferenceAction::AliasArguments => t.alias().type_arguments(),
            InferenceAction::ReferenceArguments => self.get(t.resolved_type_arguments()),
            _ => List::default(),
        };
        let is_new = |(source, target): (TypeId, TypeId)| {
            n.inferences.iter().any(|it| {
                let candidates = match n.contravariant && !n.bivariant {
                    true => it.contra_candidates(),
                    false => it.candidates(),
                };
                let is_known = n.priority == it.priority() && candidates.contains(&source);
                it.type_parameter() == target
                    && !it.is_fixed()
                    && n.priority <= it.priority()
                    && !is_known
            })
        };
        let order = &self.job_order;
        let is_tried = order.in_other_order && order.went_on.contains(&n.question);
        let mut pairs = arguments(source).into_iter().zip(arguments(target));
        if !is_tried && pairs.any(is_new) {
            self.own_order_decides();
        }
        self.never_final();
    }

    /// Go stops at this level of `n` or goes on: only the files that were
    /// checked before decide that. So this looks first if the levels from here
    /// on infer something. Mostly they do not have the type parameters. When
    /// they infer, this goes on. When nobody knows it, this stops and leaves a
    /// sign. The parameters are those of `infer_action`.
    #[cold]
    #[inline(never)]
    fn infer_in_doubt(
        &mut self,
        n: &mut InferenceState,
        key: InferenceKey,
        action: InferenceAction,
        first: usize,
        start: &WalkCounts,
    ) -> WalkCounts {
        if !self.can_infer_in(key.target, n.inferences, &mut FxHashSet::default()) {
            return self.walk_counts();
        }
        let read = |n: &InferenceState| {
            let mut words = Vec::new();
            Self::push_inferences(n.inferences, &mut words);
            words
        };
        let (before, asks) = (read(n), n.asks);
        let visits = n.visited.place();
        let second = n.second.as_ref().map(SecondWalk::place);
        n.is_guess = true;
        let after = self.guess(shared_rules::WORK_OF_INFERENCE, |c| {
            c.infer_action(n, key, action, first, start);
            read(n)
        });
        (n.is_guess, n.asks) = (false, asks);
        self.set_inferences(n.inferences, &mut before.iter().copied());
        self.clear_cached_inferences(n.inferences);
        match after {
            Some(after) if after == before => self.walk_counts(),
            Some(_) => {
                if !self.is_guess() {
                    self.job_order.went_on.insert(n.question);
                }
                n.visited.go_back(visits);
                if let (Some(walk), Some(place)) = (&mut n.second, second) {
                    walk.go_back(place);
                }
                n.inference_priority = InferencePriority::MAX_VALUE;
                self.infer_action(n, key, action, first, start)
            }
            None => {
                self.first_decides();
                n.inference_priority = InferencePriority::CIRCULARITY;
                self.walk_counts()
            }
        }
    }

    /// Runs the action of `invoke_once`, or makes the calls that it made the
    /// last time. `first` is the place of its first call in `visited`. Gives
    /// the counts after it.
    fn infer_action(
        &mut self,
        n: &mut InferenceState,
        key: InferenceKey,
        action: InferenceAction,
        first: usize,
        start: &WalkCounts,
    ) -> WalkCounts {
        let action_key = ActionKey(key.without_return_type(), action);
        if key.target.kept_action() {
            self.infer_memo.forget_changed();
            if let Some((owner, start, end)) = self.infer_memo.actions.get(&action_key)
                && self.can_repeat(owner)
            {
                self.repeat_work(owner);
                self.infer_memo.replays += 1;
                let return_type = key.priority() & InferencePriority::RETURN_TYPE;
                // What the kept action read does not change before the last call:
                // only a computation that was open then can replace it, and that
                // one goes on after these calls.
                for i in start..end {
                    let ActionKey(call, action) = self.infer_memo.calls[i as usize];
                    n.priority = call.priority() | return_type;
                    (n.contravariant, n.bivariant) = (call.contravariant(), call.bivariant());
                    self.invoke_once(n, call.source, call.target, action);
                }
                self.infer_memo.replays -= 1;
                n.priority = key.priority();
                (n.contravariant, n.bivariant) = (key.contravariant(), key.bivariant());
                return self.walk_counts();
            }
        }
        let (source, target) = (key.source, key.target);
        match action {
            InferenceAction::AliasArguments => {
                self.infer_from_alias_type_arguments(n, source, target);
            }
            InferenceAction::ReferenceArguments => {
                self.infer_from_reference_type_arguments(n, source, target);
            }
            InferenceAction::ConditionalType => self.infer_to_conditional_type(n, source, target),
            InferenceAction::MappedTypes => self.infer_from_generic_mapped_types(n, source, target),
            InferenceAction::ObjectTypes => self.infer_from_object_types(n, source, target),
        }
        let end = self.walk_counts();
        // The work of the calls is not work of this action.
        let own = end.minus(start).minus(&n.nested);
        if own.effects == 0
            && own.asked == 0
            && self.reliability_flags == RelationComparisonResult::NONE
            && n.second.is_none()
            && (own.steps as usize > n.visited.open_len() - first
                || self.infer_memo.is_seen(&action_key))
            && self.can_keep_action(n)
        {
            self.infer_memo.forget_changed();
            let memo = &mut self.infer_memo;
            if memo.calls.len() > MANY_CALLS && memo.replays == 0 {
                memo.actions.clear();
                memo.calls.clear();
            }
            let job = if own.for_job == 0 {
                ALL_JOBS
            } else {
                memo.jobs + 1
            };
            let owner = Owner {
                job,
                asks: n.asks.own,
            };
            let start = memo.calls.len() as u32;
            let calls = n.visited.open_calls(first);
            memo.calls
                .extend(calls.map(|(key, action)| ActionKey(key.without_return_type(), action)));
            memo.actions
                .insert(action_key, (owner, start, memo.calls.len() as u32));
            target.put_kept_action(true, self.has_frames());
        }
        end
    }

    /// `can_keep_asks` for the action that has ended.
    #[inline]
    fn can_keep_action(&mut self, n: &mut InferenceState) -> bool {
        if !self.has_frames() {
            return true;
        }
        self.add_own_asks(&mut n.asks);
        self.can_keep_asks(n.asks.own, n.asks.calls)
    }
}

#[cfg(test)]
mod tests {
    use crate::checker::checker_p21::augment_filter_tests::with_diagnostics_of_a;

    /// Each program infers from a value while the checker computes it, and
    /// again when it is there: the type of a property, of a parameter, of a
    /// parameter with a pattern, a type predicate, and the members of a type.
    /// The errors are those of Go at the pin.
    #[test]
    fn no_memo_keeps_an_answer_from_an_open_computation() {
        let cases: [(&str, &[&str]); 5] = [
            (
                "class Signal<T> { constructor(public value: T) {} listeners: ((v: T) => void)[] = []; }
                declare function read<U>(x: { count: Signal<U> }): U;
                declare function signal<T>(v: T, equal?: (a: T, b: T) => boolean): Signal<T>;
                function watch(s: Store<string>) { s.count.value.toFixed(); }
                declare const store: Store<string>;
                class Store<K> { key!: K; count = signal(0, () => read(store) === read(store)); }
                const n: number = read(store).valueOf();
                read(store).toFixed();",
                &["TS7022: 'count'", "TS7024: Function"],
            ),
            (
                "interface Box<T> { v: T; set(v: T): void }
                declare function call<T>(v: T, f: (a: { x?: any }, b: Box<T>) => void): void;
                declare function probe<U>(f: (a: any, b: Box<U>) => void): U;
                call(1, function F({ x = [probe(F), probe(F), probe(F)] }, b) {
                    const y: never = probe(F);
                });",
                &["TS2322: Type 'number' is"],
            ),
            (
                "interface Box<T> { v: T; set(v: T): void }
                declare function probe<U>(f: (a: { x?: Box<U> }) => void): U;
                declare function make<T>(v: T): Box<T>;
                declare function call<T>(f: (a: T) => void): T;
                call(function F({ x = (probe(F), probe(F), probe(F), make(1)) }) {
                    const y: never = probe(F);
                });",
                &["TS2345: Argument", "TS2322: Type 'number' is"],
            ),
            (
                "declare function guard<S extends string | number>(f: (x: string | number, n: number) => x is S): S;
                declare function guard(f: Function): undefined;
                function isStr(x: string | number, n: number) {
                    return (guard(isStr), guard(isStr), guard(isStr), typeof x === 'string');
                }
                const r: never = guard(isStr);",
                &["TS2322: Type 'string' is"],
            ),
            (
                "declare let m: M;
                m.a;
                declare function f<T>(x: T): (n: number) => void;
                type M = { a: (n: number) => void; [x: string]: typeof other };
                const other = f({ a: (n) => { n.x; } } satisfies M);
                const r: M = { a: (n) => { n.x; } };",
                &["TS7006: Parameter 'n'", "TS2339: Property 'x'"],
            ),
        ];
        for (text, errors) in cases {
            assert_errors(text, errors);
        }
    }

    /// The return type of `g` is walked in both directions, and only the
    /// contravariant walk reaches `A`.
    #[test]
    fn a_walk_that_infers_nothing_is_kept_for_its_direction() {
        assert_errors(
            "interface S<X, D> { b: D extends number ? S<X, 0> : S<[X], 0>; d: () => S<X, X>; p: 0; q: 0; r: 0; s: 0 }
            interface T<X, D> { b: D extends number ? T<X, 0> : T<[X], 0>; d: () => T<X, X>; p: 0; q: 0; r: 0; s: 0 }
            declare const g: <P>(x: S<P, 0>) => S<P, 0>;
            declare function h<A>(f: (x: T<A, A>) => T<A, A>): (x: A) => A;
            const first = h(g);
            const second = h(g);
            first(1).toFixed();
            second(1).toFixed();",
            &[],
        );
    }

    fn assert_errors(text: &str, errors: &[&str]) {
        let options = r#""strict": true, "target": "esnext", "noEmit": true"#;
        let found =
            with_diagnostics_of_a(&[("a.ts", text.into())], options, |_, diagnostics, _| {
                let lines = diagnostics.iter().map(crate::program::format_diagnostic);
                lines.collect::<Vec<String>>()
            });
        let is_equal = found.len() == errors.len()
            && found
                .iter()
                .zip(errors)
                .all(|(line, error)| line.contains(error));
        assert!(is_equal, "{text}\n{found:#?}");
    }
}
