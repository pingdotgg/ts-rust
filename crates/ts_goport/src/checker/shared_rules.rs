//! The rules that make the answer for a file independent of the files that
//! other checkers have, and of time. Not in Go.
//!
//! A checker of Go gets its files before the check starts, so it always makes
//! the same types in the same order. In fast mode the checkers share out the
//! files while they check (`program/fast_check.rs`), and they share their
//! types. So in each run other types are older, and other values are there
//! already. Go has answers that depend on this: which of two types is newer,
//! whether a value is computed yet, whether a limit is reached, where a cycle
//! starts.
//!
//! A rule gives no other answer than Go. It gives the answer of a check of
//! only this file, or of this file after its imports:
//! - What the job of this file has made itself is as in that check, when no
//!   import can have made it before (`checker/job_order.rs`). In Go a checker
//!   checks an import before its importer, when it has both.
//! - Where something of another file decides, both answers are possible. When
//!   both end in the same result, that is the result
//!   (`Checker::settle_doubt`). Else it is a sign (`Checker::first_decides`,
//!   `Checker::reach_silent_limit`), and a new checker checks the file as Go
//!   does (`fast_check::Pass::check_alone`).
//! - A result that needed the order of this job, or that comes with a sign, is
//!   only for this job (`Checker::never_final`). So is a cycle
//!   (`Checker::cycle_decides`).
//!
//! `CompareTypes` must be one order for all types, so there the rule
//! `type_order` gives an order that depends only on the types.

use crate::checker::costs::{INSTANTIATION_LIMIT, is_time_to_count};
use crate::checker::failed_parts::FailedPart;
use crate::checker::relater_p2::{OrderQuestion, OrderTest};
use crate::checker::store_stats::Stats;
use crate::diagnostics::Message;
use crate::prelude::*;
use goport_cell::list::Word;
use goport_cell::shared::pair;
use goport_cell::store_only::HAS_STORE;
use std::fmt::Display;
use std::panic::Location;
use std::sync::atomic::Ordering;

macro_rules! rules {
    ($($(#[$meta:meta])* $name:ident,)*) => {
        /// The rules that a checker follows. All are on in fast mode, but for
        /// `alone`. None is on without it: then the checker does what Go
        /// does, also with ids.
        #[derive(Clone, Copy, Debug, Default)]
        pub struct SharedRules {
            $($(#[$meta])* pub $name: bool,)*
            /// For a second check (`Checker::of_one_file`): all types are of
            /// this checker, so it knows their order.
            pub alone: bool,
            /// For tests, 0 is off: `place` is random.
            pub scramble: u32,
        }

        impl SharedRules {
            const NONE: SharedRules = SharedRules {
                $($name: false,)*
                alone: false,
                scramble: 0,
            };

            /// The rules in `names`, with commas between them, or `all`.
            fn named(names: &str) -> SharedRules {
                let on = |name: &str| names.split(',').any(|n| n == name || n == "all");
                let seed = names.split(',').find_map(|n| n.strip_prefix("scramble="));
                SharedRules {
                    $($name: on(stringify!($name)),)*
                    alone: false,
                    scramble: seed.map_or(0, |seed| seed.parse().unwrap_or(0)),
                }
            }
        }
    };
}

rules! {
    /// A limit counts what a known value needed, and a result that a limit
    /// can change is a sign (`Checker::reach_limit`).
    limits,
    /// An object that is found by its content has no attribute that only its
    /// first creator decides. Where such an attribute changes a result, that
    /// is a sign (`Checker::first_decides`).
    creators,
    /// Go asks if a value is computed yet: the name type of a mapped type
    /// (checker.go:8228), the restrictive form of a conditional type (17707),
    /// the type of a parameter (18130), the type of a member (21205), the
    /// members of a type (27078). Where an answer that another file can have
    /// made changes the result, that is a sign.
    known,
    /// `isDeeplyNestedType` reads the order of two types only when this job has
    /// made both, and no import can have made them. Where another order
    /// decides a result, that is a sign (`Checker::nested`).
    nesting,
    /// The type of a declaration of an import has the order of the check of the
    /// import, when one checker of Go has both files. A part of `nesting`.
    values,
    /// The types of an import can have the order of its own check
    /// (`Checker::import_with`). A part of `nesting` and `depth`.
    imports,
    /// `CompareTypes` ends with the parts that the constructors of the types
    /// got, not with their ids (`Checker::compare_type_structure`).
    type_order,
    /// `compareSymbols` reads no symbol id. Where the id in the name of a
    /// unique symbol of another file decides, that is a sign
    /// (`Checker::compare_symbols_of`).
    symbol_order,
    /// A job uses no base constraint of another job where a cut could decide it
    /// (`Checker::base_constraint_in_chain`).
    depth,
    /// The text of an error names the first part of a comparison that fails. A
    /// part that is still compared counts as related when nobody knows that it
    /// failed (relater.go:3105 to 3131). Where a failed result of another file
    /// can decide that, it is a sign (`Checker::known_failure`).
    failures,
}

impl SharedRules {
    const ALONE: SharedRules = SharedRules {
        nesting: true,
        values: true,
        imports: true,
        symbol_order: true,
        depth: true,
        alone: true,
        ..SharedRules::NONE
    };
    /// For the second check of a program: the first one has given ids to the
    /// symbols, in another order in each run.
    const AGAIN: SharedRules = SharedRules {
        symbol_order: true,
        alone: true,
        ..SharedRules::NONE
    };
}

impl SharedRules {
    /// The rules of a checker that is made now.
    ///
    /// `GOPORT_SHARED_RULES` is for tests: names of rules, or `all`, with
    /// commas between them. With an empty value no rule is on.
    /// `scramble=<seed>` makes each order random that a rule calls arbitrary.
    pub fn of_mode(program: &crate::core::GoProgram, is_fast: bool) -> RulesOfMode {
        if !HAS_STORE {
            return RulesOfMode(SharedRules::NONE);
        }
        if program.checks_again.load(Ordering::Relaxed) {
            return RulesOfMode(SharedRules::AGAIN);
        }
        let names = crate::switch::var("GOPORT_SHARED_RULES");
        let mode = if is_fast { "all" } else { "" };
        RulesOfMode(SharedRules::named(names.as_deref().unwrap_or(mode)))
    }

    /// The rules of `Checker::again`.
    pub fn again() -> RulesOfMode {
        RulesOfMode(SharedRules::AGAIN)
    }

    /// The rules of `Checker::of_one_file`.
    pub fn alone() -> RulesOfMode {
        RulesOfMode(SharedRules::ALONE)
    }

    /// The place of an object in an order that nothing else decides. The
    /// output must not depend on it.
    pub fn place(self, handle: u32) -> u32 {
        if self.scramble == 0 {
            return handle;
        }
        // One to one, so two objects never have one place.
        let mut x = handle ^ self.scramble.wrapping_mul(0x9E37_79B9);
        for _ in 0..2 {
            x = (x ^ (x >> 15)).wrapping_mul(0x2C1B_3C6D);
        }
        x ^ (x >> 16)
    }
}

/// The rules of a checker. On wasm, which has no fast mode, they are a
/// constant: the code of the rules is not in the module.
#[derive(Clone, Copy, Debug)]
pub struct RulesOfMode(SharedRules);

impl std::ops::Deref for RulesOfMode {
    type Target = SharedRules;
    #[inline(always)]
    fn deref(&self) -> &SharedRules {
        if !HAS_STORE {
            return &SharedRules::NONE;
        }
        &self.0
    }
}

#[cfg(test)]
impl std::ops::DerefMut for RulesOfMode {
    fn deref_mut(&mut self) -> &mut SharedRules {
        &mut self.0
    }
}

impl ObjectFlags {
    /// Not in Go. Something else than a type node asked for this type
    /// reference (`SharedRules::creators`). `FROM_TYPE_NODE` can be set too.
    pub const NOT_FROM_TYPE_NODE: ObjectFlags = ObjectFlags(1 << 30);
    /// Not in Go. The type has no type variables, but it is an array that a
    /// mapped type with type variables became, or it has such an array. In Go
    /// the first question decides if it has `COULD_CONTAIN_TYPE_VARIABLES`.
    pub const OF_GENERIC_MAPPED: ObjectFlags = ObjectFlags(1 << 31);
}

impl ExpandingFlags {
    /// Not in Go. `SOURCE` or `TARGET` is not set, but would be if the types
    /// had another order (`SharedRules::nesting`) or if the type references
    /// had other first creators (`SharedRules::creators`).
    pub fn unsure(self) -> ExpandingFlags {
        ExpandingFlags(self.0 << 2)
    }

    /// Not in Go. `SOURCE` or `TARGET` is set only because it was unsure for
    /// too many levels (`Nesting::Cut`).
    pub const CUT: ExpandingFlags = ExpandingFlags(16);

    /// Not in Go. A side is unsure because of the first creator of a type.
    pub const BY_CREATOR: ExpandingFlags = ExpandingFlags(128);

    /// Not in Go. The order of this job says if `SOURCE` or `TARGET` is set
    /// (`Nesting::YesHere`, `Nesting::NoHere`). Another job can have another
    /// order.
    pub fn only_here(self) -> ExpandingFlags {
        ExpandingFlags(self.0 << 5)
    }

    /// True when only the files that were checked before decide if this is
    /// `BOTH`.
    #[inline]
    #[must_use]
    pub fn is_unsure(self) -> bool {
        // Without the answers that `answer` gave.
        let sure = self.0 & !(self.0 >> 2) & 3;
        HAS_STORE && self.0 > 3 && sure != 3 && (sure | self.0 >> 2) & 3 == 3
    }

    /// True when the order of this job decides if this is `BOTH`.
    #[inline]
    #[must_use]
    pub fn is_only_here(self) -> bool {
        self.asks_own_order() && self.has_question() && !self.is_unsure()
    }

    /// True when the order of this job answers a question here.
    #[inline]
    #[must_use]
    fn asks_own_order(self) -> bool {
        HAS_STORE && self.0 >> 5 & 3 != 0
    }

    /// True when an answer to an open question makes this `BOTH`.
    #[inline]
    #[must_use]
    pub fn has_question(self) -> bool {
        HAS_STORE && self.0 > 3 && (self.0 | self.0 >> 2 | self.0 >> 5) & 3 == 3
    }

    /// The flag that this one of `Checker::nested` is in this run of a
    /// comparison. It keeps its question. `looks_below`: a run with other answers
    /// looks also into the types that are nested then (`OpenEnd`).
    #[inline]
    #[must_use]
    pub fn answer(self, doubt: &Option<Box<Doubt>>, looks_below: bool) -> ExpandingFlags {
        if !HAS_STORE || self.0 <= 3 {
            return self;
        }
        let (mut asks, mut relates_more) = (self.0 >> 2 & 3, true);
        if let Some(doubt) = doubt
            && doubt.is_guess
        {
            relates_more = doubt.relates_more && !(looks_below && doubt.looks_below);
            asks |= if doubt.has_own { self.0 >> 5 & 3 } else { 0 };
        }
        if asks == 0 {
            return self;
        }
        ExpandingFlags(self.0 & !3 | if relates_more { asks } else { 0 })
    }
}

impl InferencePriority {
    /// Not in Go. A bit beside the priority: in another order of the files
    /// this is `CIRCULARITY` (`ExpandingFlags::is_unsure`).
    pub const UNSURE: InferencePriority = InferencePriority(1 << 12);

    /// Not in Go. As `UNSURE`, but the order of this job says that it is no
    /// circularity (`ExpandingFlags::is_only_here`).
    pub const ONLY_HERE: InferencePriority = InferencePriority(1 << 13);

    /// Not in Go. `UNSURE` also because of `ExpandingFlags::BY_CREATOR`.
    pub const BY_CREATOR: InferencePriority = InferencePriority(1 << 14);

    const QUESTIONS: i32 = Self::UNSURE.0 | Self::ONLY_HERE.0 | Self::BY_CREATOR.0;

    /// The lower one, with the questions of both. A circularity that is sure
    /// is one in each order.
    #[inline]
    #[must_use]
    pub fn lower(self, other: InferencePriority) -> InferencePriority {
        let both = self.0 | other.0;
        if both < Self::UNSURE.0 {
            return std::cmp::min(self, other);
        }
        let lower = std::cmp::min(self.0 & !Self::QUESTIONS, other.0 & !Self::QUESTIONS);
        InferencePriority(lower | both & Self::QUESTIONS)
    }

    /// The priority of Go in the order of this job.
    #[inline]
    #[must_use]
    pub fn without_questions(self) -> InferencePriority {
        InferencePriority(self.0 & !Self::QUESTIONS)
    }
}

/// The results that a comparison found in its two runs, when they are not the
/// same (`Checker::settle_doubt`): first the one of the run with which fewer types
/// are related. `NONE`: this run did not compare them.
pub type Unsettled = FxHashMap<(RelationKind, RelationKey), [RelationComparisonResult; 2]>;

/// The comparison of a relater depends on an open question
/// (`Checker::settle_doubt`).
#[derive(Default)]
pub struct Doubt {
    /// This run takes one answer for all questions.
    is_guess: bool,
    /// It is the one with which more types are related.
    relates_more: bool,
    /// It uses `OpenEnd`.
    looks_below: bool,
    /// The order of this job answers a question (`ExpandingFlags::only_here`).
    has_own: bool,
    /// The answer to one of these is yes: the types are nested.
    has_own_yes: bool,
    /// The same for a question that only this run has met, when it is a guess.
    meets_own: bool,
    /// It does not answer one (`ExpandingFlags::unsure`).
    has_unsure: bool,
    /// A question is if a failure is known (`Relater::knows_deep_failure`).
    has_failure: bool,
    /// This is a test of variances with one answer for all questions
    /// (`Checker::begin_order_test`). A limit ends it.
    is_test: bool,
    /// The results of this run since the first open question. They are no
    /// facts yet.
    results: FxHashMap<RelationKey, RelationComparisonResult>,
    /// The ones of `results` that only this job can know.
    for_job: FxHashSet<RelationKey>,
    /// Go does not look into some types here, in each order.
    has_cut: bool,
    /// How many of `OpenEnd` run, and which of `results` they have found.
    open_ends: u32,
    below_ends: Vec<RelationKey>,
}

/// A level of a run with other answers: Go does not look into its types when they
/// have another order, and takes them as related.
///
/// The run looks into them, because the order can also be so that Go does it here
/// and stops at a deeper level. All that is related down to there is known then,
/// also when Go asks for it again at another place. So the run with which more
/// types are related keeps that, and forgets what is not related there. The other
/// run does the opposite.
pub struct OpenEnd {
    from: usize,
    error: ErrorState,
}

/// The end of a run of a comparison.
pub struct Run {
    answer: Ternary,
    flags: RelationComparisonResult,
    error: ErrorState,
    /// The place of the error. A run can move it (`has_excess_properties`).
    error_node: Node,
    doubt: Doubt,
}

impl Run {
    fn is_same(&self, other: &Run) -> bool {
        (self.answer == Ternary::FALSE) == (other.answer == Ternary::FALSE)
            && self.flags == other.flags
            && is_same_error(&self.error, &other.error)
            && (self.error.error_chain.is_none() || self.error_node == other.error_node)
    }
}

/// The most work of a run with other answers (`Checker::guess`): so many times
/// the work of the first run, but only so much more, or so much in all. All
/// files need the variances of an alias, so they are worth more. And a file has
/// some more for the few comparisons that need it (`MORE_OF_JOB`): to check it a
/// second time takes much longer.
///
/// PERF: 1,000 units take 4 ms. In 455 configs of real projects all but 18 of 20,346
/// answers came with less. With 20,000 for a variance the runs without an answer
/// took up to half a second (jest).
const MOST_TIMES: u32 = 4;
pub(super) const WORK_OF_ONE: u32 = 2_000;
/// The same for a question about all members of a union.
pub(super) const WORK_OF_UNION: u32 = 4 * WORK_OF_ONE;
const MORE_FOR_ONE: u32 = 25_000;
const MORE_OF_JOB: u32 = 8_000;
const WORK_OF_VARIANCE: u32 = 5_500;
/// The most work of all guesses of a file. Then it is checked a second time.
// PERF: `nodes.ts` of @types/three made 100,486 units in 0.23 s, and its check takes
// 0.01 s. The file of the 11 benchmark projects with the most work has 13,149.
const MOST_GUESSED: u32 = 40_000;
/// The most work of the run that looks below (`OpenEnd`). PERF: with as much as
/// the first run typeorm took 1.7% more. Only small types need it so far.
const WORK_BELOW: u32 = 100;
/// The same for an inference.
pub const WORK_OF_INFERENCE: u32 = 500;

/// In `Fixed::doubts`: a guess had no answer.
const IN_VAIN: u32 = 1;

impl Relater {
    /// The doubt of a part of this comparison that began with `questions`.
    #[inline]
    pub fn doubt_since(&mut self, questions: u32) -> Option<&mut Doubt> {
        self.doubt
            .as_deref_mut()
            .filter(|_| HAS_STORE && self.questions != questions)
    }

    fn end_run(&mut self, answer: Ternary, flags: RelationComparisonResult) -> Run {
        Run {
            answer,
            flags,
            error: ErrorState {
                error_chain: self.error_chain.take(),
                related_info: std::mem::take(&mut self.related_info),
            },
            error_node: self.error_node,
            doubt: *self.doubt.take().unwrap_or_default(),
        }
    }

    /// A level begins, and it has added `new` to the flags.
    #[inline]
    pub fn begin_open_end(&mut self, new: ExpandingFlags) -> Option<Box<OpenEnd>> {
        if !HAS_STORE || self.expanding_flags.0 <= 3 || new == ExpandingFlags::NONE {
            return None;
        }
        let doubt = self.doubt.as_deref_mut().filter(|it| it.looks_below)?;
        let flags = self.expanding_flags.0;
        let asks = flags >> 2 | if doubt.has_own { flags >> 5 } else { 0 };
        if flags & 3 == 3 || (flags | asks) & 3 != 3 {
            return None;
        }
        doubt.open_ends += 1;
        Some(Box::new(OpenEnd {
            from: doubt.below_ends.len(),
            error: ErrorState {
                error_chain: self.error_chain.clone(),
                related_info: self.related_info.clone(),
            },
        }))
    }

    /// The level ends with `result`. Its own key is the one at `at` of
    /// `maybe_keys`. Gives back its result in this run.
    pub fn finish_open_end(&mut self, end: Box<OpenEnd>, result: Ternary, at: usize) -> Ternary {
        let Some(doubt) = self.doubt.as_deref_mut() else {
            return result;
        };
        doubt.open_ends -= 1;
        let relates_more = doubt.relates_more;
        if !relates_more && !doubt.has_cut {
            // All is related without a cut, so it is in each order.
            return result;
        }
        for key in doubt.below_ends.drain(end.from..) {
            let result = doubt.results.get(&key).copied().unwrap_or_default();
            if result.intersects(RelationComparisonResult::FAILED) == relates_more {
                doubt.results.remove(&key);
            }
        }
        if !relates_more {
            self.truncate_maybe_keys(at + 1);
            return result;
        }
        if result != Ternary::FALSE {
            return result;
        }
        (self.error_chain, self.related_info) = (end.error.error_chain, end.error.related_info);
        Ternary::MAYBE
    }

    /// Go does not look into the types with these `flags`. Is that a sign?
    pub fn is_cut_a_sign(&mut self, flags: ExpandingFlags) -> bool {
        if !HAS_STORE {
            return false;
        }
        if let Some(doubt) = &mut self.doubt {
            doubt.has_cut = true;
            if doubt.looks_below && doubt.relates_more {
                return false;
            }
        }
        flags.intersects(ExpandingFlags::CUT) && !self.fails_test()
    }

    /// Does this run relate more types than another one?
    pub fn relates_more(&self) -> bool {
        HAS_STORE && self.doubt.as_ref().is_some_and(|doubt| doubt.relates_more)
    }

    /// The comparison has reached a limit. True when it is a test, which has no
    /// result then. Else the caller has to say what the limit decides.
    pub fn fails_test(&mut self) -> bool {
        let is_test = HAS_STORE && self.doubt.as_ref().is_some_and(|doubt| doubt.is_test);
        self.overflow |= is_test;
        is_test
    }
}

/// How many comparisons a test of variances makes at most, and how many more than
/// the variances themselves have taken.
const TEST_SIZE: i32 = 20_000;
/// PERF: how many comparisons follow the first open question of a comparison, and
/// how many a run in another order makes. The benchmark projects have less than 7,000.
const MOST_IN_DOUBT: i32 = 20_000;
const MORE_THAN_VARIANCES: u32 = 1_000;

impl Doubt {
    #[cold]
    #[inline(never)]
    fn keep(&mut self, key: RelationKey, result: RelationComparisonResult) {
        self.results.insert(key, result);
        if self.open_ends > 0 {
            self.below_ends.push(key);
        }
    }

    /// `keep` for a comparison that reports errors.
    pub fn keep_for_job(&mut self, key: RelationKey, result: RelationComparisonResult) {
        self.keep(key, result);
        self.for_job.insert(key);
    }
}

/// True when `a` and `b` print the same.
fn is_same_error(a: &ErrorState, b: &ErrorState) -> bool {
    let (infos, other_infos) = (a.related_info.as_slice(), b.related_info.as_slice());
    let (mut a, mut b) = (a.error_chain.as_deref(), b.error_chain.as_deref());
    while let (Some(link), Some(other)) = (a, b) {
        if link.message.code() != other.message.code() || link.args != other.args {
            return false;
        }
        (a, b) = (link.next.as_deref(), other.next.as_deref());
    }
    a.is_none()
        && b.is_none()
        && infos.len() == other_infos.len()
        && infos
            .iter()
            .zip(other_infos)
            .all(|(a, b)| equal_diagnostics(a, b))
}

/// Who has asked for a type reference that is no type node, or for enough of
/// them (`Checker::nested_with_other_creators`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum OtherCreator {
    /// Nobody, but a later job can.
    Later,
    Known,
}

/// The recursion identity of a type reference when something else than a type
/// node made it (relater.go:849 and 856): what it refers to. `None` when each
/// creator gives the same one: a deferred reference has its node (843).
#[inline]
pub(super) fn origin_of_reference(t: TypeId) -> Option<(RecursionId, OtherCreator)> {
    let flags = t.object_flags();
    if !flags.intersects(ObjectFlags::REFERENCE)
        || flags.intersects(ObjectFlags::OBJECT_LITERAL | ObjectFlags::ARRAY_LITERAL)
        || t.as_type_reference().node().is_some()
    {
        return None;
    }
    let from_type_node = flags.intersects(ObjectFlags::FROM_TYPE_NODE)
        && !flags.intersects(ObjectFlags::NOT_FROM_TYPE_NODE);
    let creator = if from_type_node {
        OtherCreator::Later
    } else {
        OtherCreator::Known
    };
    let symbol = t.symbol();
    let origin = if symbol.is_some() {
        as_recursion_id(symbol)
    } else {
        as_recursion_id(t.target())
    };
    Some((origin, creator))
}

/// Next to the depth of an instantiation, which is at most 100: its evaluation
/// has reported `reliability_flags`.
const REPORTS: u8 = 0x80;

impl Checker {
    /// The start of an evaluation whose result is kept as `Instantiation`.
    /// `end_instantiation` needs what it gives.
    #[inline]
    pub fn begin_instantiation(&mut self) -> (usize, RelationComparisonResult) {
        if !self.shared_rules.limits {
            return (100, RelationComparisonResult::NONE);
        }
        let start = self.instantiation_stack.len();
        (
            std::mem::replace(&mut self.deepest_instantiation, start),
            std::mem::take(&mut self.reliability_flags),
        )
    }

    /// The instantiation that starts is nested deeper than all others in the
    /// evaluation that runs, or it is time to count. False at a limit of Go
    /// (checker.go:22608).
    #[cold]
    #[inline(never)]
    pub fn instantiate_deeper(&mut self) -> bool {
        if self.has_frames() && is_time_to_count(self.instantiation_count) {
            self.note_instantiations();
        }
        self.end_long_check();
        let depth = self.instantiation_stack.len();
        if depth == 100 || self.instantiation_count >= INSTANTIATION_LIMIT {
            return false;
        }
        if depth >= self.deepest_instantiation {
            self.deepest_instantiation = depth + 1;
        }
        true
    }

    /// The end of the evaluation for `key`: the slot with the depth that it
    /// needed.
    #[inline]
    pub fn end_instantiation(
        &mut self,
        (deepest, flags): (usize, RelationComparisonResult),
        key: CacheHashKey,
    ) -> Instantiation {
        if !self.shared_rules.limits {
            return Instantiation(key, 0);
        }
        let mut depth = (self.deepest_instantiation - self.instantiation_stack.len()) as u8;
        self.deepest_instantiation = self.deepest_instantiation.max(deepest);
        if self.has_frames() && self.reliability_flags != RelationComparisonResult::NONE {
            depth |= REPORTS;
        }
        self.reliability_flags |= flags;
        Instantiation(key, depth)
    }

    /// The type of the instantiation with this key when it is known, or nil.
    /// Go does not evaluate it again, so it adds no depth (checker.go:22608).
    /// But when another file made it, a checker of Go would evaluate it here.
    /// So its depth counts.
    #[inline]
    pub fn known_instantiation(&mut self, key: CacheHashKey) -> TypeId {
        let (t, depth) = self.get_with_depth(key);
        if HAS_STORE && depth > 0 {
            self.count_known_depth(depth);
        }
        t
    }

    #[inline(never)]
    fn count_known_depth(&mut self, mut depth: u8) {
        if depth >= REPORTS {
            // `type F<A> = ((...args: A) => void) extends G ? X : Y` with a
            // marker for `A`: Go gives the flags only to the variances that
            // need the type first.
            depth -= REPORTS;
            self.first_decides();
        }
        // A kept answer (`Checker::effects`) would not count it again.
        lazy::touch();
        let depth = self.instantiation_stack.len() + usize::from(depth);
        self.deepest_instantiation = self.deepest_instantiation.max(depth).min(100);
        if depth > 100 {
            self.reach_silent_limit();
        }
    }

    pub(super) fn checked_file_index(&self) -> usize {
        let file = self.checking_file;
        file.is_some()
            .then(|| file.file_index())
            .unwrap_or_default()
    }

    /// The check of a file starts, and it has no sign yet.
    pub(crate) fn forget_signs(&mut self) {
        self.limit_decides.set(false);
        self.first_file_decides.set(false);
        self.has_open_order.set(false);
        self.cycle_decides = false;
        self.job.hides_errors = false;
        self.unsettled = None;
    }

    /// Does something else than the checked file decide a result?
    pub(crate) fn has_sign(&self) -> bool {
        self.limit_decides.get()
            || self.first_file_decides.get()
            || self.has_open_order.get()
            || !self.job_order.open_imports.borrow().is_empty()
    }

    /// A limit decides a result here. A checker that knows more or less than
    /// this one can miss the limit, or reach it at another place. So the
    /// program is checked again as Go does.
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn reach_limit(&self) {
        if self.fails_guess() {
            return;
        }
        // A lost check begins again, and what it finds now does not count. It
        // even puts its count to the limit, to end soon (`note_instantiations`).
        if self.shared_rules.limits && !self.job.is_lost {
            self.limit_decides.set(true);
            self.stop_workers(format_args!("a limit, {}", Location::caller()));
        }
    }

    /// `reach_limit` where Go reports no error. A new checker that checks this
    /// file alone says if it shows (`fast_check::Pass::check_alone`). What the
    /// running computations find is only for this file: each other file that
    /// asks needs its own sign.
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn reach_silent_limit(&self) {
        if self.fails_guess() {
            return;
        }
        if self.shared_rules.limits {
            self.limit_decides.set(true);
            self.tell_sign();
            Stats::add_sign_place(|| self.checked_file_index(), Location::caller());
        }
        self.never_final();
    }

    /// The types that are related only for this job. When it has reached a limit,
    /// that can be the reason: Go says "maybe" there. Then they are also related for
    /// the later files of its checker.
    pub(crate) fn related_in_job(&self) -> Vec<Related> {
        let is_success = |value| {
            RelationComparisonResult::from_bits(value)
                .intersects(RelationComparisonResult::SUCCEEDED)
        };
        let ready = self.frames.values.ready();
        let related = ready.filter_map(|(place, value)| match place {
            Place::Related(pair) if is_success(value) => Some(pair),
            _ => None,
        });
        related.collect()
    }

    /// The program is checked again as Go does, because of `cause`. So all
    /// workers of a store end at their next statement.
    pub(crate) fn stop_workers(&self, cause: impl Display) {
        if let Some(is_stopped) = &self.is_stopped
            && !is_stopped.load(Ordering::Relaxed)
        {
            let file = self.checking_file;
            let name = file.is_some().then(|| source_file_file_name(file));
            Stats::add_redo(|| format!("{}: {cause}", name.unwrap_or_default()));
            is_stopped.store(true, Ordering::Relaxed);
        }
    }

    /// The first file that asked for a value, or made an object, decides a
    /// result here. In Go that is a file of the same checker. As
    /// `reach_silent_limit`.
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn first_decides(&self) {
        if self.fails_guess() {
            return;
        }
        if self.shared_rules.creators {
            self.first_file_decides.set(true);
            self.tell_sign();
            Stats::add_sign_place(|| self.checked_file_index(), Location::caller());
        }
        self.never_final();
    }

    /// The order of the types of other jobs decides a result here. It is now the
    /// one for types that are not nested. When the check of the file ends in the
    /// same way with nested types, that is no sign
    /// (`fast_check::check_in_other_order`). When the value of an import has the
    /// question, too, the check of the import answers it. `by_creator`: as
    /// `ExpandingFlags::BY_CREATOR`. `question`: which types it is about.
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn order_is_open(&self, by_creator: bool, question: u64) {
        if self.fails_guess() {
            return;
        }
        if !self.has_frames() {
            self.first_decides();
        }
        let import = self.import_in_evaluation();
        if import.is_some() {
            (self.job_order.open_imports.borrow_mut()).insert(lasting(import));
        } else {
            self.has_open_order.set(true);
            let mut questions = self.job_order.open_questions.borrow_mut();
            questions.insert(question);
        }
        if !by_creator {
            self.job_order.is_open_by_order.set(true);
        }
        Stats::add_sign_place(|| self.checked_file_index(), Location::caller());
        self.never_final();
    }

    /// A value needs itself. It gets another type or an error where the cycle
    /// started, so the first file that asks for one of its values decides
    /// all of them. In a store each job starts the cycle itself.
    #[cold]
    #[inline(never)]
    pub fn cycle_decides(&mut self) {
        self.cycle_decides = true;
        self.job.has_silent_cycle = true;
        self.never_final();
    }

    // ── The other orders ──────────────────────────────────────────────

    /// Counts the work of the job: the pairs of types that it compares, and its
    /// instantiations. True when the guess that runs has no answer, so nobody
    /// looks at what it finds from now on.
    #[inline]
    pub fn count_work(&mut self, work: u32) -> bool {
        self.job_order.work = self.job_order.work.saturating_add(work);
        match self.job_order.guess.get() {
            None => false,
            Some(most)
                if self.job_order.work <= most
                    && (self.job_order.guess_types == 0
                        || self.type_count <= self.job_order.guess_types) =>
            {
                false
            }
            Some(_) => {
                self.job_order.guess.set(Some(0));
                // Also what begins only now: it would go out as a fact.
                self.never_final();
                true
            }
        }
    }

    /// Runs `run` as a check with another order of types would. That is only a
    /// guess, so it leaves nothing. None when it takes more than `most` units of
    /// work, or would leave a sign, or the error of a cycle.
    pub fn guess<T>(&mut self, most: u32, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if !self.has_frames() {
            return Some(run(self));
        }
        if self.is_checked_again() {
            return None;
        }
        let is_outer = !self.is_guess();
        if is_outer && self.job_order.guessed >= MOST_GUESSED {
            self.first_decides();
            return None;
        }
        let before = self.job_order.work;
        let has_cycle = self.cycle_decides;
        let outer_closes_cycle = std::mem::take(&mut self.job_order.closes_cycle);
        let result = self.with_most_work(most, |c| c.try_out(run).0);
        self.cycle_decides = has_cycle;
        let closes_cycle = std::mem::replace(&mut self.job_order.closes_cycle, outer_closes_cycle);
        if is_outer {
            self.job_order.guessed += self.job_order.work - before;
        }
        result.filter(|_| !closes_cycle)
    }

    /// None when `run` takes more than `most` units of work, or would leave a sign.
    pub(super) fn with_most_work<T>(
        &mut self,
        most: u32,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let most = self.job_order.work.saturating_add(most);
        let outer = self.job_order.guess.get();
        let most = outer.map_or(most, |outer| most.min(outer));
        self.job_order.guess.set(Some(most));
        let result = run(self);
        let has_answer = self.job_order.guess.replace(outer) != Some(0);
        has_answer.then_some(result)
    }

    /// The answer to a question that Go does not ask here: how is it in a checker
    /// of other files? So it leaves nothing: else it could fix a type parameter
    /// of a call that is inferred now. None when that takes too long.
    pub fn ask_more<T>(&mut self, question: impl FnOnce(&mut Self) -> T) -> Option<T> {
        // With a question in a guess each level of a chain costs twice. So the
        // number of questions has a limit, too.
        if self.is_guess() && self.count_work(1) {
            return None;
        }
        self.guess(WORK_OF_ONE, question)
    }

    /// `guess` runs.
    #[inline]
    pub(super) fn is_guess(&self) -> bool {
        HAS_STORE && self.job_order.guess.get().is_some()
    }

    /// PERF: this file has a sign, so it needs no more answers.
    pub(super) fn is_checked_again(&self) -> bool {
        self.first_file_decides.get() || self.limit_decides.get()
    }

    /// PERF: is it useful to compare `source` and `target` with other orders?
    /// When the order of this job answers all questions (`is_own`), and it is the
    /// one of Go, only others need it. Mostly there are none, so the second job
    /// that has the doubt does it. Nobody does it when another job has had no
    /// answer. A comparison that decides if there is an error (`decides`) always
    /// needs it when a check of only this file does not tell what Go says
    /// (`Checker::order_shows`).
    fn is_guess_useful(&self, source: TypeId, target: TypeId, is_own: bool, decides: bool) -> bool {
        let shows = decides && !self.is_like_go();
        if self.is_checked_again() && !shows {
            return false;
        }
        let job = (self.checked_file_index() as u32 + 1) << 1;
        let first = self.doubts.insert(pair(source, target), job);
        first & IN_VAIN == 0 && (!is_own || first != job || shows || self.has_files_before())
    }

    /// Something in a guess needs a sign: then the guess has no answer, and the
    /// file needs no sign.
    pub(super) fn fails_guess(&self) -> bool {
        let is_guess = self.is_guess();
        if is_guess {
            self.job_order.guess.set(Some(0));
            self.never_final();
        }
        is_guess
    }

    /// The end of the outermost comparison with the relater `r`. When it has a
    /// doubt it has met an open question: is a type nested too deep
    /// (`Checker::nested`), or is a failure known (`Checker::known_failure`)?
    ///
    /// Go takes types that are nested too deep as related and does not look at
    /// them. So the more of them there are, the more types are related. The
    /// comparison runs again with the answers with which more types are related,
    /// or less, when that can change its answer. When it ends with the same
    /// answer, flags and error, it does so in each order. When it does not, or
    /// takes too long (`Checker::guess`), the first file decides. Each run begins
    /// at `error_node`.
    ///
    /// The first run takes types as nested when only other files decide that:
    /// it is short then, and types that are not related so are not related in
    /// each order.
    ///
    /// A result inside of them that is not known for each order stays open
    /// (`Checker::unsettled`): who asks for it has an open question, too.
    ///
    /// When the order of this job answers all questions, the first run has its
    /// answers. Then no result stays open: this job has its own one, and others
    /// can have it when it is the same in each order.
    #[cold]
    #[inline(never)]
    pub fn settle_doubt(
        &mut self,
        r: &Rc<RefCell<Relater>>,
        source: TypeId,
        target: TypeId,
        error_node: Node,
        head_message: Option<&'static Message>,
        answer: Ternary,
    ) {
        let (first, kind, knows_failure, work) = {
            let rb = &mut *r.borrow_mut();
            if rb.overflow {
                // The program is checked again.
                rb.doubt = None;
                return;
            }
            let work = self.job_order.work - rb.work_before;
            (
                rb.end_run(answer, self.reliability_flags),
                rb.kind,
                rb.knows_failure,
                work,
            )
        };
        // Without a doubt all results of the first run are known already.
        let Doubt {
            has_own,
            has_own_yes,
            has_unsure,
            has_failure,
            ..
        } = first.doubt;
        let is_own = has_own && !has_unsure && !has_failure;
        let fails = answer == Ternary::FALSE;
        let decides =
            error_node.is_some() || self.job_order.decides_error.get() == (source, target);
        let is_useful = self.is_guess_useful(source, target, is_own, decides);
        let (least, more) = match self.variance_stack.is_empty() {
            true => {
                let more_of_job = MORE_OF_JOB.saturating_sub(self.job_order.more_work);
                (WORK_OF_ONE + more_of_job, MORE_FOR_ONE)
            }
            false => (WORK_OF_VARIANCE, WORK_OF_VARIANCE),
        };
        let most = work.saturating_mul(MOST_TIMES);
        let most = most.min(work.saturating_add(more)).max(least);
        let run_with = |c: &mut Self, relates_more, has_own, looks_below| {
            let most = match looks_below {
                true => WORK_BELOW,
                false => most,
            };
            c.guess(most, |c| {
                {
                    let rb = &mut *r.borrow_mut();
                    c.reliability_flags = rb.flags_before;
                    let size = c.relation_of(kind).borrow().size();
                    rb.relation_count = ((16_000_000 - size) / 8).min(MOST_IN_DOUBT);
                    rb.overflow = false;
                    rb.doubt = Some(Box::new(Doubt {
                        is_guess: true,
                        relates_more,
                        looks_below,
                        has_own,
                        ..Doubt::default()
                    }));
                    rb.error_node = error_node;
                }
                // PERF: without an error in the first run nobody reads the texts.
                // They can double at each level of a type.
                let reports = error_node.is_some() && fails;
                let (recursion, state) = (RecursionFlags::BOTH, IntersectionState::NONE);
                let answer =
                    c.is_related_to_ex(r, source, target, recursion, reports, head_message, state);
                r.borrow_mut().end_run(answer, c.reliability_flags)
            })
        };
        let mut guess = |relates_more, has_own| {
            if !is_useful {
                return None;
            }
            let before = self.job_order.work;
            let run = run_with(self, relates_more, has_own, false);
            let work = self.job_order.work - before;
            self.job_order.more_work += work.saturating_sub(WORK_OF_ONE);
            if run.is_none() && self.job_order.guess.get().is_none() {
                self.doubts.or(pair(source, target), IN_VAIN);
            }
            run
        };
        let mut run = |relates_more| {
            let run = guess(relates_more, has_own);
            if run.as_ref().is_some_and(|run| run.doubt.meets_own) {
                // It is right for this job. Is it for each order?
                let other = guess(relates_more, true);
                return other.filter(|it| it.is_same(&first)).or(run);
            }
            run
        };
        // When nested types are not related, the run looks into them. Types that
        // are not related stay so, but the text of the error or the flags of a
        // variance can change, or the run finds an error (TS2589) or asks for
        // a member that is computed around it. Without a yes of this job the
        // first run has related as less as a run can.
        let less = (has_unsure || has_own_yes && !fails).then(|| run(false));
        let more = (fails && (has_own || knows_failure)).then(|| run(true));
        let mut runs = less.iter().chain(&more);
        let mut is_settled = runs.all(|run| run.as_ref().is_some_and(|run| run.is_same(&first)));
        // The order of this job answers a question of these runs.
        let meets_own = (less.iter().chain(&more).flatten()).any(|run| run.doubt.meets_own);
        if is_settled && is_useful && (has_own || has_unsure) {
            // The last look. It costs an outer guess nothing.
            let work = self.job_order.work;
            let outer = std::mem::replace(&mut self.job_order.guess_types, self.type_count);
            let below = run_with(self, fails, has_own, true);
            self.job_order.guess_types = outer;
            self.job_order.work = work;
            is_settled = below.is_none_or(|run| run.is_same(&first));
        }
        let mut others = less.iter().chain(&more).flatten();
        if decides && others.any(|it| (it.answer == Ternary::FALSE) != fails) {
            self.order_shows();
        }
        if is_settled {
            let variances_before = r.borrow().variances_before;
            self.note_settled(variances_before);
        }
        {
            let rb = &mut *r.borrow_mut();
            (rb.overflow, rb.doubt) = (false, None);
            (rb.error_chain, rb.related_info) = (first.error.error_chain, first.error.related_info);
            rb.error_node = first.error_node;
        }
        self.reliability_flags = first.flags;
        if is_settled && meets_own || !is_settled && is_own {
            self.own_order_decides();
        } else if !is_settled {
            self.first_decides();
        }
        if !has_own && !has_unsure && !has_failure {
            return;
        }
        let has_answer = !matches!(less, Some(None)) && !matches!(more, Some(None));
        let (less, more) = (less.flatten(), more.flatten());
        let find = |run: &Option<Run>, key: &RelationKey| {
            let results = run.as_ref().map(|run| &run.doubt.results);
            results.and_then(|results| results.get(key)).copied()
        };
        let mut unsettled = self.unsettled.take().unwrap_or_default();
        let Doubt {
            results, for_job, ..
        } = first.doubt;
        for (key, result) in results {
            let slot = Related(kind, key);
            let has_failed = result.intersects(RelationComparisonResult::FAILED);
            if !has_failed && (self.related(kind, key)).intersects(RelationComparisonResult::FAILED)
            {
                // The comparison ran again for the text of its error, and found
                // none. Go knows that they are related from now on, but the store
                // keeps the first result.
                self.first_decides();
                continue;
            }
            let (less, more) = (find(&less, &key), find(&more, &key));
            // The guess that could end in another way.
            let (guess, is_known) = match has_failed {
                true => (more, !has_own && !knows_failure),
                false => (less, !has_unsure && !has_own_yes),
            };
            let is_same = [less, more].iter().flatten().all(|it| *it == result);
            let is_fact = has_answer && is_same && (is_known || guess.is_some());
            if is_fact && !meets_own && !for_job.contains(&key) {
                let _ = self.set(slot, result);
            } else if is_fact || is_own {
                // Another job can know a failure that needs no order: it has
                // compared other types before.
                if self.related(kind, key) == RelationComparisonResult::NONE {
                    self.set_for_job(slot, result);
                }
            } else {
                // Go can know a failure from here on, too. A later comparison of the
                // same types would find another answer where they are nested too deep.
                let other = guess.unwrap_or_default();
                let results = match has_failed {
                    true => [result, other],
                    false => [other, result],
                };
                unsettled.insert((kind, key), results);
            }
        }
        self.unsettled = Some(unsettled);
    }

    /// How many comparisons a test of the variances that this job has just
    /// computed makes at most.
    ///
    /// PERF: a test goes deeper into nested types than the job does. A proof that
    /// is right takes less than the variances themselves in all real projects.
    /// Without this one type of vitest took 6 ms, and 400 ms to see that there is
    /// no proof.
    pub(super) fn size_of_order_test(&self) -> i32 {
        let work = self.job_order.work - self.job_order.variances_from.1;
        let most = work.saturating_add(MORE_THAN_VARIANCES);
        most.min(TEST_SIZE as u32) as i32
    }

    /// A comparison for variances begins (`OrderTest`).
    pub(super) fn begin_order_test(&mut self, r: &mut Relater, order: OrderTest) {
        if order == OrderTest::OfJob {
            let from = self.variance_stack.first().map_or(0, |it| it.time);
            if self.job_order.variances_from.0 != from {
                self.job_order.variances_from = (from, self.job_order.work);
            }
        } else {
            // One part that fails ends the proof.
            r.relation_count = match self.open_variances.has_failed {
                true => 0,
                false => self.job_order.test_size,
            };
            r.doubt = Some(Box::new(Doubt {
                is_guess: true,
                relates_more: order == OrderTest::Most,
                has_own: true,
                is_test: true,
                results: std::mem::take(&mut self.open_variances.results),
                ..Doubt::default()
            }));
        }
    }

    /// The comparison `r` for variances has ended, and it has a doubt.
    pub(super) fn end_order_test(&mut self, r: &mut Relater, order: OrderTest) {
        let Some(doubt) = r.doubt.take() else {
            return;
        };
        if order != OrderTest::OfJob {
            self.open_variances.results = doubt.results;
            self.open_variances.has_failed |= std::mem::take(&mut r.overflow);
            if self.open_variances.has_failed {
                // From here on each comparison of the test fails at once. The
                // variances that it computes now would go out as a fact.
                self.never_final();
            }
        } else if let Some(open) = self.variance_stack.last() {
            // The variances are not known before `settle_variances`.
            self.depends_on(open.time);
            self.open_variances.questions.push(OrderQuestion {
                symbol: open.symbol,
                time: open.time,
                is_open: doubt.has_unsure || doubt.has_failure,
            });
        }
    }

    /// Only the files that were checked before decide the comparison that the
    /// relater `r` has just made. In a store the outermost one then runs twice.
    /// Without a store a new checker checks the file again.
    #[cold]
    #[inline(never)]
    pub fn open_doubt(&mut self, r: &mut Relater) {
        if self.has_frames() {
            r.questions += 1;
            self.limit_doubt(r);
            r.doubt.get_or_insert_default().has_unsure = true;
            self.unsettled.get_or_insert_default();
        } else {
            self.first_decides();
        }
    }

    /// A comparison that runs has an open question (`open_doubt`). It ends at the
    /// first member that is not related, and with another answer that can be one
    /// before the member that it looks at now. Then Go does not ask for the type of
    /// this member here. When the type needs itself, the place where somebody asks
    /// first decides who has the error, and which method has the return type `any`.
    pub(super) fn compares_in_doubt(&self) -> bool {
        let is_in_doubt = |r: &Relater| r.doubt.as_ref().is_some_and(|doubt| !doubt.is_guess);
        let running = &self.relaters[..self.used_relaters];
        (running.iter()).any(|r| r.try_borrow().is_ok_and(|r| is_in_doubt(&r)))
    }

    /// The relater `r` has its first question. In another order than the one of Go
    /// the comparison can look at many more types: two generic types with a member
    /// of their own type took 20 seconds. So it ends after some of them, and the file
    /// is checked again.
    fn limit_doubt(&self, r: &mut Relater) {
        if r.doubt.is_none() {
            let most = if self.is_checked_again() {
                MOST_IN_DOUBT / 10
            } else {
                MOST_IN_DOUBT
            };
            r.relation_count = r.relation_count.min(most);
        }
    }

    /// `r` may compare no more types. A guess has no answer then. In doubt another
    /// order can need less, so the program is checked again (`limit_doubt`).
    // PERF: a sign for the file is no help. Such files are large, and with 4 threads
    // they took longer than all files of the program (prettier, nest).
    #[cold]
    #[inline(never)]
    pub fn end_comparisons(&self, r: &mut Relater) {
        if !r.fails_test() {
            self.reach_limit();
        }
    }

    /// `open_doubt` or `open_own_doubt` for a comparison with `flags`. The second
    /// run has answers, but a result of it is still only for this run.
    #[cold]
    #[inline(never)]
    pub fn open_question(&mut self, r: &mut Relater, flags: ExpandingFlags) {
        if let Some(doubt) = r.doubt.as_mut().filter(|doubt| doubt.is_guess) {
            doubt.meets_own |= flags.asks_own_order() && !doubt.has_own;
            r.questions += 1;
        } else if flags.is_only_here() {
            self.open_own_doubt(r, flags.contains(ExpandingFlags::BOTH));
        } else {
            self.open_doubt(r);
        }
    }

    /// `flags` say if a conditional type is nested too deep
    /// (`Checker::nested_conditional`). Is it, in this run?
    pub fn ends_expansion(&mut self, r: &mut Relater, flags: ExpandingFlags) -> bool {
        let flags = flags.answer(&r.doubt, false);
        if flags.intersects(ExpandingFlags::CUT) {
            self.first_decides();
        } else if flags.has_question() {
            self.open_question(r, flags);
        }
        flags.contains(ExpandingFlags::BOTH)
    }

    /// As `open_doubt`, when the order of this job decides.
    #[cold]
    #[inline(never)]
    fn open_own_doubt(&mut self, r: &mut Relater, is_nested: bool) {
        if self.has_frames() {
            r.questions += 1;
            self.limit_doubt(r);
            let doubt = r.doubt.get_or_insert_default();
            doubt.has_own = true;
            doubt.has_own_yes |= is_nested;
        } else {
            self.never_final();
        }
    }

    /// The result for `key` in this run of the relater `r`, when
    /// `Checker::related` has none.
    #[inline]
    pub fn related_in_run(
        &mut self,
        r: &mut Relater,
        key: RelationKey,
    ) -> RelationComparisonResult {
        if !HAS_STORE || self.unsettled.is_none() && r.doubt.is_none() {
            return RelationComparisonResult::NONE;
        }
        self.related_in_doubt(r, key)
    }

    #[cold]
    #[inline(never)]
    fn related_in_doubt(&mut self, r: &mut Relater, key: RelationKey) -> RelationComparisonResult {
        let own = r.doubt.as_ref().and_then(|doubt| doubt.results.get(&key));
        if let Some(&result) = own {
            r.questions += 1;
            return result;
        }
        let unsettled = self.unsettled.as_ref();
        let Some(&[fewest, most]) = unsettled.and_then(|results| results.get(&(r.kind, key)))
        else {
            return RelationComparisonResult::NONE;
        };
        let is_guess = |doubt: &Doubt| doubt.is_guess && !doubt.relates_more;
        r.questions += 1;
        self.limit_doubt(r);
        let doubt = r.doubt.get_or_insert_default();
        doubt.has_unsure = true;
        match is_guess(doubt) {
            true => fewest,
            false => most,
        }
    }

    /// Somebody asks for the type of `import()` of a module with the type `t`.
    /// Whether it gets a synthetic default depends on the module and on the
    /// module kind of the file with the import, but in Go each type `t` has the
    /// one answer that the first asker gets (checker.go:16057). When both kinds
    /// import the module and have two answers, no answer is public. So each file
    /// that needs one asks itself. `modules` has the module, and the one that it
    /// has its type from when it is `export = other`.
    pub fn ask_import_default(&mut self, t: TypeId, has_default: bool, modules: [SymbolId; 2]) {
        if !self.has_frames() {
            return;
        }
        let is_open = modules.into_iter().any(|module| {
            let files = module.declarations();
            let mut files = files.iter().copied().filter(|&file| is_source_file(file));
            let Some(file) = files.find(|&file| has_rare_import(file)) else {
                return false;
            };
            let mut answer = |kind| self.can_have_synthetic_default_in(kind, file, module, false);
            answer(ModuleKind::ES_NEXT) != answer(ModuleKind::COMMON_JS)
        });
        if is_open {
            self.never_final();
        }
        // In Go the first import of a file decides for its others, too.
        if self.note_first_of((t, "default"), has_default, !is_open) {
            self.first_decides();
        }
    }

    /// Go's `isDeeplyNestedType` (relater.go:788) for type references. Another
    /// type has the same recursion identity for each creator. `None` when `t` is
    /// not nested with other creators.
    #[inline(never)]
    pub(super) fn nested_with_other_creators(
        &mut self,
        t: TypeId,
        stack: &[TypeId],
        max_depth: usize,
    ) -> Option<OtherCreator> {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            let parts = target.types().into_iter();
            let nested = parts.map(|t| self.nested_with_other_creators(t, stack, max_depth));
            return nested.max().flatten();
        }
        let (origin, creator) = origin_of_reference(target)?;
        // The types with a known creator, and all of them: how many levels
        // there are, and the last type.
        let mut known = (0, None);
        let mut all = (0, None);
        for &t in stack {
            let Some(creator) = self.creator_of(t, origin) else {
                continue;
            };
            let mut count = |levels: &mut (usize, Option<TypeId>)| {
                let is_newer = levels.1.is_none_or(|last| self.can_be_newer(t, last));
                *levels = (levels.0 + usize::from(is_newer), Some(t));
            };
            count(&mut all);
            if creator == OtherCreator::Known {
                count(&mut known);
            }
        }
        if creator == OtherCreator::Known && known.0 >= max_depth {
            Some(OtherCreator::Known)
        } else {
            (all.0 >= max_depth).then_some(OtherCreator::Later)
        }
    }

    /// Who has asked for `t`, when a creator can give it the identity `origin`.
    fn creator_of(&mut self, t: TypeId, origin: RecursionId) -> Option<OtherCreator> {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            let parts = target.types().into_iter();
            return parts.map(|t| self.creator_of(t, origin)).max().flatten();
        }
        let (own_origin, creator) = origin_of_reference(target)?;
        (own_origin == origin).then_some(creator)
    }

    /// Go `relation.set(key, result)` for a result of a comparison. In a doubt
    /// only this run knows it. When another thread has found the other answer,
    /// the caller has read values that do not fit to it, or the order decides:
    /// the statement runs again and finds that answer, and this is a sign.
    #[inline]
    pub fn keep_relation(
        &mut self,
        doubt: Option<&mut Doubt>,
        kind: RelationKind,
        key: RelationKey,
        result: RelationComparisonResult,
    ) {
        if self.has_frames() {
            if let Some(doubt) = doubt {
                return doubt.keep(key, result);
            }
            let known = self.set(Related(kind, key), result);
            let answer = |it: RelationComparisonResult| it & RelationComparisonResult::SUCCEEDED;
            if answer(known) != answer(result) {
                self.first_decides();
                self.lose_to(Related(kind, key), known);
            }
        } else {
            let _ = self.set(Related(kind, key), result);
        }
    }

    /// The comparison `key` in the comparison `r` has the known `result`: it
    /// failed. The text of an error depends on what is known: Go takes a
    /// comparison that is not done yet as related (`Maybe`) if it does not know
    /// that it failed.
    ///
    /// So when another job has made the failure, or one from which this job has made it
    /// (`Relation::is_by_others`), there are two answers: this job knows it, or it
    /// compares the types here. The second run of `settle_doubt` takes the other answer.
    ///
    /// Go also takes types that are nested too deep as related, but it does not
    /// look at the types below a failure that it knows (`Checker::can_be_cut`).
    /// Then the second run knows no failure at all: this job can have made some
    /// from that one.
    #[cold]
    #[inline(never)]
    pub fn known_failure(
        &mut self,
        r: &mut Relater,
        key: RelationKey,
        result: RelationComparisonResult,
        part: FailedPart,
    ) -> RelationComparisonResult {
        let kind = r.kind;
        // The first run of this comparison can have made it. For the run with which
        // more types are related it is not known.
        let forgets = |doubt: &Box<Doubt>| doubt.looks_below && doubt.relates_more;
        let forgets = r.doubt.as_ref().is_some_and(forgets);
        let is_of_other = || forgets || self.relation_of(kind).borrow().is_of_other(key);
        // How many levels there are at least above the reason. 0: not known.
        let levels = r.source_stack.len().min(r.target_stack.len());
        let is_deep = r.knows_deep_failure
            || levels > 0
                && (levels + result.failure_depth() >= 3 || result.failure_depth() == 0)
                && is_of_other()
                && (forgets && result.failure_depth() > 1 || self.can_be_cut(r, part));
        if !is_deep && (r.error_node.is_nil() || !forgets && !part.is_by_others) {
            return result;
        }
        match &r.doubt {
            // The other answer relates more types.
            Some(doubt) if doubt.is_guess && doubt.relates_more => {
                r.questions += 1;
                doubt.results.get(&key).copied().unwrap_or_default()
            }
            _ => {
                r.knows_failure = true;
                if is_deep {
                    r.knows_deep_failure = true;
                    r.questions += 1;
                    self.limit_doubt(r);
                    r.doubt.get_or_insert_default().has_failure = true;
                }
                result
            }
        }
    }

    /// An error at Go's `c.currentNode`: what is checked now, not what is
    /// wrong. The first file that asks for a type gets its errors.
    #[track_caller]
    pub fn error_at_current_node(&mut self, message: &'static Message, args: Vec<String>) {
        self.reach_limit();
        self.only_for_job();
        self.error(self.current_node, message, args);
    }
}
