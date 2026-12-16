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
//! - It read no lazy field without a value and wrote none (`lazy::touches`).
//!   This is also the note of code that reads another value that can still
//!   change: the type of an inference that is not fixed, the cache of an
//!   active mapper, a circular answer, an empty variance list. A reported
//!   error counts too (`Checker::keeps_errors`).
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
//! for something that a job notes (`Checker::asks`): who takes the work asks
//! for nothing. The job that did the work has the notes until it loses them.

use crate::checker::inference_p1::InferenceKey;
use crate::prelude::*;

/// Walks with fewer steps (calls of `infer_from_types`) are not kept: the
/// key costs about as much as the walk.
const MIN_STEPS: u32 = 16;
/// Calls with more inferences are not kept.
const MAX_INFERENCES: usize = 8;
/// After this number of actions, a walk that repeats few of them does not keep
/// more of them.
// PERF: a walk of 1.4 M actions of elysia filled 100 MB and repeated none.
const MANY_ACTIONS: u32 = 1 << 15;

/// The action of `invoke_once`.
pub type InferenceAction = fn(&mut Checker, &mut InferenceState, TypeId, TypeId);
/// A call of `invoke_once`. The state of the walk is that of the key.
pub type InferenceCall = (InferenceKey, InferenceAction);

/// An `InferenceCall` with the address of its action.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ActionKey(InferenceKey, usize);

impl FlatKey for ActionKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        self.0.flat_hash() ^ self.1 as u64
    }
}

/// `Checker::infer_memo`.
#[derive(Default)]
pub struct InferMemo {
    /// The key of a walk to its job and the inferences after it
    /// (`push_inferences`). An empty list: it changed nothing.
    walks: FxHashMap<Box<[u32]>, (u32, Box<[u32]>)>,
    /// The buffer of the last key of `walks`.
    key: Vec<u32>,
    /// A call to its job and the calls that its action made: a range of
    /// `calls`.
    actions: ClearMap<ActionKey, (u32, u32, u32)>,
    calls: Vec<InferenceCall>,
    /// How many jobs this checker had before, and how many times a job has lost
    /// some of its notes.
    jobs: u32,
    /// The runs of `calls` that are open.
    replays: u32,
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
}

/// The number of a job for work that each job can use. The first job has 1.
const ALL_JOBS: u32 = 0;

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
    /// `effects`, with all that is made in the heap and the checked expressions.
    #[inline]
    fn infer_memo_mark(&self) -> u64 {
        self.heap.place()
            + self.lasting_effects()
            + u64::from(self.infer_memo.checked_expressions)
            + lazy::changes()
    }

    /// Moves when work is only for this job.
    #[inline]
    fn work_for_job(&self) -> u64 {
        self.cost_reads() + self.asks()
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

    /// Work of `job` runs again.
    #[inline]
    fn repeat_work(&self, job: u32) {
        if job != ALL_JOBS {
            self.repeat_cost_read();
            self.count_ask();
        }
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
        if !target.long_inference() {
            let steps = self.infer_memo.steps;
            self.infer_from_types(s, source, target);
            if self.infer_memo.steps.wrapping_sub(steps) >= MIN_STEPS {
                target.put_long_inference(true, self.has_frames());
            }
            return;
        }
        if s.inferences.len() > MAX_INFERENCES {
            return self.infer_from_types(s, source, target);
        }
        self.infer_memo.forget_changed();
        let mut key = std::mem::take(&mut self.infer_memo.key);
        key.clear();
        key.extend([
            source.bits(),
            target.bits(),
            s.priority.bits() as u32,
            u32::from(s.contravariant),
        ]);
        let inferences = key.len();
        Self::push_inferences(s.inferences, &mut key);
        if let Some((job, after)) = self.infer_memo.walks.get(&key[..])
            && self.infer_memo.is_for(*job)
        {
            self.repeat_work(*job);
            if !after.is_empty() {
                self.set_inferences(s.inferences, &mut after.iter().copied());
                self.clear_cached_inferences(s.inferences);
            }
            self.infer_memo.key = key;
            return;
        }
        let (mark, for_job) = (self.infer_memo_mark(), self.work_for_job());
        let steps = self.infer_memo.steps;
        let flags = std::mem::take(&mut self.reliability_flags);
        self.infer_from_types(s, source, target);
        if self.infer_memo.steps.wrapping_sub(steps) >= MIN_STEPS
            && mark == self.infer_memo_mark()
            && self.reliability_flags == RelationComparisonResult::NONE
        {
            let mut after = Vec::new();
            Self::push_inferences(s.inferences, &mut after);
            if after[..] == key[inferences..] {
                after.clear();
            }
            let job = self.job_of_work(for_job);
            (self.infer_memo.walks).insert(key[..].into(), (job, after.into()));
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
        n.actions += 1;
        if n.actions >= MANY_ACTIONS && n.known_actions < n.actions / 64 {
            action(self, n, key.source, key.target);
            n.open_action = caller.map(|_| self.action_mark());
            return;
        }
        self.infer_memo.forget_changed();
        let action_key = ActionKey(key, action as usize);
        if let Some((job, start, end)) = self.infer_memo.actions.get(&action_key)
            && self.infer_memo.is_for(job)
        {
            self.repeat_work(job);
            n.known_actions += 1;
            self.infer_memo.replays += 1;
            // What the kept action read does not change before the last call:
            // only a computation that was open then can replace it, and that
            // one goes on after these calls.
            for i in start..end {
                let (call, action) = self.infer_memo.calls[i as usize];
                (n.priority, n.contravariant, n.bivariant) = call.state();
                self.invoke_once(n, call.source, call.target, action);
            }
            self.infer_memo.replays -= 1;
            (n.priority, n.contravariant, n.bivariant) = key.state();
        } else {
            let start = n.calls.len();
            n.open_action = Some(self.action_mark());
            let for_job = self.work_for_job();
            action(self, n, key.source, key.target);
            if n.open_action == Some(self.action_mark())
                && self.reliability_flags == RelationComparisonResult::NONE
            {
                let job = self.job_of_work(for_job);
                let memo = &mut self.infer_memo;
                let first = memo.calls.len() as u32;
                memo.calls.extend_from_slice(&n.calls[start..]);
                let calls = (job, first, memo.calls.len() as u32);
                memo.actions.insert(action_key, calls);
            }
            n.calls.truncate(start);
        }
        // The work of the calls is not work of the caller.
        n.open_action = caller.map(|_| self.action_mark());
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
}
