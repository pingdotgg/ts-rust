//! `InferenceState::visited`: the calls of `invoke_once` in one walk.
//!
//! Go keeps a map of the calls to their priorities. Here they are also in the
//! order of the walk, with the calls that each action made. So the next walk
//! can use the last one (`SecondWalk`): for each contextual return type Go
//! walks the same two types two times (inferTypeArguments, checker.go:9653),
//! and the walk from a union of 257 types to a conditional type for each of
//! them has 300,000 calls.
//!
//! A call is `Visit::SAME` when it and all calls in it left the checker as it
//! was, read only values that are final and found no type parameter of the
//! inferences (`infer_memo.rs`). It also did not repeat a call that is not
//! `SAME`, because the answer of that one can be another one. While the second
//! walk makes the calls of the first one, it has the same stacks and the same
//! `visited` at each of them, so such a call has the same answer, also when the
//! stacks cut it. It says what it has asked for (`asks.rs`), and the second walk
//! asks for the same. All other calls run again. When one of them makes another
//! call than the first time, the rest of the walk runs as in Go: `visited` has
//! the calls of the first walk up to there.
//!
//! In a store a sign of order is a read of unfinished state, so a call that
//! left one is not `SAME`. The answer of a call keeps its questions
//! (`InferencePriority::UNSURE`): who reads it leaves the sign. A walk that did
//! work for its job only (`Checker::work_for_job`) is the last walk of that job
//! only (`LastWalk::job`), and a guess has none.

use crate::prelude::*;

/// Walks with at most this number of calls look through all of them.
const FEW: usize = 8;

/// A walk with more calls is not kept for the next one, and saves memory. One
/// walk of elysia has 3 million calls.
const MANY: usize = 1 << 20;

// Go: checker/inference.go:11 InferenceKey
// ts#64553 (Go N' inference.go:11 InferenceKey): the key also holds the
// priority and the variance of the inference state, so a cached inference
// from type arguments is reused only in the same state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InferenceKey {
    pub source: TypeId,
    pub target: TypeId,
    /// Go `priority`, `contravariant` and `bivariant`.
    state: u32,
}

impl InferenceKey {
    #[inline]
    #[must_use]
    pub fn new(
        source: TypeId,
        target: TypeId,
        priority: InferencePriority,
        contravariant: bool,
        bivariant: bool,
    ) -> Self {
        let variance = u32::from(contravariant) << 1 | u32::from(bivariant);
        Self {
            source,
            target,
            state: (priority.bits() as u32) << 2 | variance,
        }
    }

    #[inline]
    #[must_use]
    pub fn priority(self) -> InferencePriority {
        InferencePriority((self.state >> 2) as i32)
    }

    #[inline]
    #[must_use]
    pub fn without_return_type(self) -> Self {
        let state = self.state & !((InferencePriority::RETURN_TYPE.bits() as u32) << 2);
        Self { state, ..self }
    }

    #[inline]
    #[must_use]
    pub fn contravariant(self) -> bool {
        self.state & 2 != 0
    }

    #[inline]
    #[must_use]
    pub fn bivariant(self) -> bool {
        self.state & 1 != 0
    }
}

// PORT: perf. Not `FxHasher`: on wasm32 only the low 15 bits of its hash are
// good, so all keys of a larger table would go to one part of it.
impl FlatKey for InferenceKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        let ids = u64::from(self.source.bits()) << 32 | u64::from(self.target.bits());
        mix(mix(ids) ^ u64::from(self.state))
    }
}

/// The action of `invoke_once`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum InferenceAction {
    #[default]
    AliasArguments,
    ReferenceArguments,
    ConditionalType,
    MappedTypes,
    ObjectTypes,
}

#[derive(Clone, Copy)]
struct Visit {
    key: InferenceKey,
    action: InferenceAction,
    /// `CIRCULARITY` until the end of the call.
    priority: InferencePriority,
    /// `Visits::list.len()` at the end of the call.
    end: u32,
    /// Its calls: the place of their number in `Visits::calls`. Or `SAME`, and
    /// what it has asked for.
    calls: u32,
}

impl Visit {
    /// A bit of `calls`: the call has the same answer in the next walk.
    const SAME: u32 = 1 << 31;

    fn is_same(&self) -> bool {
        self.calls & Self::SAME != 0
    }
}

#[derive(Clone, Copy, Default)]
struct Slot {
    visit: u32,
    /// `Visits::generation`, and 20 bits of the hash.
    tag: u32,
}

#[derive(Default)]
pub struct Visits {
    list: Vec<Visit>,
    /// One bit of 64 for each of the first calls: most calls are new.
    few: u64,
    /// The places in `list` by the key, with linear probing. A slot of
    /// another generation is empty. Not in use up to `FEW` calls, and a small
    /// walk uses only the first slots, so it stays in the cache.
    slots: Vec<Slot>,
    /// The slots in use, less one.
    mask: usize,
    /// The most calls for these slots.
    most: usize,
    /// In the high 12 bits of `Slot::tag`, never 0.
    generation: u32,
    /// The calls of the open actions.
    open: Vec<u32>,
    /// The number of calls and the calls of each action that is not `SAME`.
    calls: Vec<u32>,
}

impl Visits {
    const GENERATION: u32 = 1 << 20;

    pub fn clear(&mut self) {
        if self.list.capacity() > MANY {
            *self = Self::default();
            return;
        }
        self.list.clear();
        self.few = 0;
        self.open.clear();
        self.calls.clear();
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    #[must_use]
    pub fn are_too_many(&self) -> bool {
        self.list.len() > MANY
    }

    #[inline]
    fn tag(&self, hash: u64) -> u32 {
        self.generation | (hash >> 44) as u32
    }

    /// The place of `key` in `list`, or else the empty slot for it.
    #[inline]
    fn find(&self, key: &InferenceKey, hash: u64) -> Result<usize, usize> {
        if self.list.len() <= FEW {
            if self.few >> (hash >> 58) & 1 == 0 {
                return Err(0);
            }
            return self.list.iter().position(|v| v.key == *key).ok_or(0);
        }
        let (mask, tag) = (self.mask, self.tag(hash));
        let mut i = hash as usize & mask;
        loop {
            let slot = self.slots[i];
            if slot.tag == tag && self.list[slot.visit as usize].key == *key {
                return Ok(slot.visit as usize);
            }
            if (slot.tag ^ tag) >= Self::GENERATION {
                return Err(i);
            }
            i = (i + 1) & mask;
        }
    }

    /// The priority of the call `key`, or `None` after it is opened. `repeats`
    /// goes up when the call has ended and is not `SAME`.
    #[inline]
    pub fn open(
        &mut self,
        key: InferenceKey,
        action: InferenceAction,
        repeats: &std::cell::Cell<u32>,
    ) -> Option<InferencePriority> {
        let hash = key.flat_hash();
        let found = self.find(&key, hash);
        let visit = found.unwrap_or(self.list.len());
        self.open.push(visit as u32);
        let slot = match found {
            Ok(i) => {
                let v = &self.list[i];
                if !v.is_same() && v.end != 0 {
                    repeats.set(repeats.get().wrapping_add(1));
                }
                return Some(v.priority);
            }
            Err(slot) => slot,
        };
        self.list.push(Visit {
            key,
            action,
            priority: InferencePriority::CIRCULARITY,
            end: 0,
            calls: 0,
        });
        if self.list.len() <= FEW {
            self.few |= 1 << (hash >> 58);
        } else if self.list.len() == FEW + 1 || self.list.len() > self.most {
            self.fill_slots();
        } else {
            self.slots[slot] = Slot {
                visit: visit as u32,
                tag: self.tag(hash),
            };
        }
        None
    }

    /// Puts all calls in the slots of a new generation.
    #[cold]
    fn fill_slots(&mut self) {
        self.mask = (self.list.len() * 4).next_power_of_two() - 1;
        self.most = self.mask / 2;
        if self.most > MANY {
            // More full, and no copy of the list while it grows.
            self.most += self.mask / 4;
            self.list.reserve_exact(self.most + 1 - self.list.len());
        }
        if self.slots.len() <= self.mask {
            self.slots.resize(self.mask + 1, Slot::default());
        }
        self.generation = self.generation.wrapping_add(Self::GENERATION);
        if self.generation == 0 {
            self.slots.fill(Slot::default());
            self.generation = Self::GENERATION;
        }
        for (visit, v) in self.list.iter().enumerate() {
            let hash = v.key.flat_hash();
            let (mut i, tag) = (hash as usize & self.mask, self.tag(hash));
            while (self.slots[i].tag ^ tag) < Self::GENERATION {
                i = (i + 1) & self.mask;
            }
            self.slots[i] = Slot {
                visit: visit as u32,
                tag,
            };
        }
    }

    /// What `go_back` needs to take back all calls from now on.
    #[must_use]
    pub fn place(&self) -> [usize; 3] {
        [self.list.len(), self.open.len(), self.calls.len()]
    }

    /// Forgets the calls since `place`: they were only in a guess
    /// (`Checker::infer_in_doubt`).
    #[cold]
    pub fn go_back(&mut self, [list, open, calls]: [usize; 3]) {
        self.list.truncate(list);
        self.open.truncate(open);
        self.calls.truncate(calls);
        if list > FEW {
            self.fill_slots();
        }
    }

    /// The calls of the open action, which began when `open` had this length.
    pub fn open_calls(
        &self,
        first: usize,
    ) -> impl Iterator<Item = (InferenceKey, InferenceAction)> + '_ {
        self.open[first..].iter().map(|&i| {
            let v = &self.list[i as usize];
            (v.key, v.action)
        })
    }

    #[inline]
    #[must_use]
    pub fn open_len(&self) -> usize {
        self.open.len()
    }

    /// The end of the call `visit`, whose action began when `open` had the
    /// length `first`. `same`: what it has asked for, when it is `SAME`.
    #[inline]
    pub fn close(
        &mut self,
        visit: usize,
        first: usize,
        priority: InferencePriority,
        same: Option<u32>,
    ) {
        let calls = if let Some(asks) = same.filter(|asks| asks & Visit::SAME == 0) {
            Visit::SAME | asks
        } else if self.are_too_many() {
            0
        } else {
            self.keep_calls(first)
        };
        self.open.truncate(first);
        let end = self.list.len() as u32;
        let v = &mut self.list[visit];
        (v.priority, v.end, v.calls) = (priority, end, calls);
    }

    fn keep_calls(&mut self, first: usize) -> u32 {
        let place = self.calls.len() as u32;
        self.calls.push((self.open.len() - first) as u32);
        self.calls.extend_from_slice(&self.open[first..]);
        place
    }
}

/// A walk that is not in `InferMemo::walks`, for the next walk.
#[derive(Default)]
pub struct LastWalk {
    /// `Checker::set_blind_key`.
    pub key: Vec<u32>,
    /// The buffer for the key of the next walk.
    pub first_key: Vec<u32>,
    /// `lazy::changes` at its end.
    pub changes: u64,
    /// `InferMemo::is_for`.
    pub job: u32,
    /// The state at its start.
    pub priority: InferencePriority,
    pub contravariant: bool,
    pub visits: Visits,
    /// `InferenceState::questions` at its end.
    pub questions: Vec<u64>,
    /// The calls outside of all actions, as `Visit::calls`.
    calls: u32,
}

impl LastWalk {
    /// Takes the calls of a walk. `visits` gets the buffers.
    pub fn set(&mut self, visits: &mut Visits) {
        std::mem::swap(&mut self.visits, visits);
        self.calls = self.visits.keep_calls(0);
        self.visits.open.clear();
    }
}

/// `InferenceState::second`: a walk of the same types as `first`.
pub struct SecondWalk {
    pub first: Box<LastWalk>,
    /// The bits of the start priority that are not those of `first`.
    shift: u32,
    /// The calls of the first walk that began before this place of the walk.
    passed: u32,
    /// The next calls of the open action: a range of `first.visits.calls`.
    next: std::ops::Range<u32>,
    /// All calls so far are those of the first walk.
    is_same: bool,
}

impl SecondWalk {
    /// Whether it made all calls of the first walk.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.is_same && self.next.is_empty()
    }

    #[must_use]
    pub fn new(first: Box<LastWalk>, priority: InferencePriority) -> Self {
        let shift = ((first.priority.bits() ^ priority.bits()) as u32) << 2;
        let mut second = Self {
            shift,
            passed: 0,
            next: 0..0,
            is_same: true,
            first,
        };
        second.next = second.calls_at(second.first.calls);
        second
    }

    fn calls_at(&self, place: u32) -> std::ops::Range<u32> {
        let first = place + 1;
        first..first + self.first.visits.calls[place as usize]
    }

    /// What `go_back` needs to be at this place of the walk again.
    #[must_use]
    pub fn place(&self) -> (u32, std::ops::Range<u32>, bool) {
        (self.passed, self.next.clone(), self.is_same)
    }

    pub fn go_back(&mut self, place: (u32, std::ops::Range<u32>, bool)) {
        (self.passed, self.next, self.is_same) = place;
    }

    /// The answer of the next call and what it has asked for, or `None` when it
    /// must run.
    #[inline]
    pub fn answer(
        &mut self,
        mut key: InferenceKey,
        action: InferenceAction,
    ) -> Option<(InferencePriority, u32)> {
        let answer = |v: &Visit| (v.priority, v.calls & !Visit::SAME);
        key.state ^= self.shift;
        let visits = &self.first.visits;
        if self.is_same {
            if !self.next.is_empty() {
                let visit = visits.calls[self.next.start as usize];
                let v = &visits.list[visit as usize];
                if v.key == key && v.action == action {
                    self.next.start += 1;
                    if !v.is_same() {
                        return None;
                    }
                    self.passed = self.passed.max(v.end);
                    return Some(answer(v));
                }
            }
            self.is_same = false;
        }
        let visit = visits.find(&key, key.flat_hash()).ok()?;
        let v = &visits.list[visit];
        ((visit as u32) < self.passed && v.is_same()).then(|| answer(v))
    }

    /// The call that had no answer runs its action. The calls of the caller,
    /// for `end_action`.
    pub fn start_action(&mut self) -> std::ops::Range<u32> {
        if !self.is_same {
            return 0..0;
        }
        let visit = self.first.visits.calls[self.next.start as usize - 1];
        self.passed = self.passed.max(visit + 1);
        let calls = self.calls_at(self.first.visits.list[visit as usize].calls);
        std::mem::replace(&mut self.next, calls)
    }

    pub fn end_action(&mut self, caller: std::ops::Range<u32>) {
        self.is_same &= self.next.is_empty();
        self.next = caller;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Visits` against a `HashMap` over many walks, with growth and a
    /// generation wrap: a clear must hide every call of the walk before.
    #[test]
    fn visits_match_a_hash_map() {
        let key = |n: u32| {
            let priority = InferencePriority((n % 3) as i32);
            let (source, target) = (TypeId::of(n % 37), TypeId::of(n % 11));
            InferenceKey::new(source, target, priority, n % 2 == 0, n % 5 == 0)
        };
        let repeats = std::cell::Cell::new(0);
        let mut visits = Visits::default();
        let mut map = std::collections::HashMap::new();
        let mut rng: u32 = 0x9e37_79b9;
        for round in 0..300u32 {
            if round % 100 == 99 {
                visits.generation = 0u32.wrapping_sub(Visits::GENERATION);
            }
            for _ in 0..(round % 50) * 4 {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let n = rng % 4000;
                let k = (n % 37, n % 11, n % 3, n % 2, n % 5 == 0);
                let priority = InferencePriority((rng >> 20) as i32);
                let visit = visits.len();
                assert_eq!(
                    visits.open(key(n), InferenceAction::ObjectTypes, &repeats),
                    map.get(&k).copied()
                );
                if visits.len() > visit {
                    visits.close(visit, visits.open_len(), priority, Some(0));
                    map.insert(k, priority);
                }
                assert_eq!(visits.len(), map.len());
            }
            visits.clear();
            map.clear();
        }
    }

    /// The wrap of the generation empties the old slots. A slot of the first
    /// generation would read as a call of the new first generation.
    #[test]
    fn a_generation_wrap_empties_old_slots() {
        let repeats = std::cell::Cell::new(0);
        let mut visits = Visits::default();
        let last = 0u32.wrapping_sub(Visits::GENERATION);
        for (calls, generation) in [(20, 0), (FEW as u32 + 1, last)] {
            visits.clear();
            visits.generation = generation;
            for t in (0..calls).map(|i| TypeId::of(1 + i + 100 * calls)) {
                let key = InferenceKey::new(t, t, InferencePriority(0), false, false);
                let found = visits.open(key, InferenceAction::ObjectTypes, &repeats);
                assert_eq!(found, None);
            }
            assert_eq!(visits.generation, Visits::GENERATION);
            let used = |slot: &&Slot| (slot.tag ^ visits.generation) < Visits::GENERATION;
            assert_eq!(visits.slots.iter().filter(used).count(), visits.len());
        }
    }
}
