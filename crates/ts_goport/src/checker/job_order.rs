//! The order of the types in the check of one file. Not in Go.
//!
//! Go reads which of two types is newer, and whether a value is known yet. In
//! a store (`checker/worker.rs`) other threads make types and values at any
//! time. So such an answer has to be the one of a checker that has only the
//! file of this job, or the imports that decide and then this file
//! (`fast_check::Pass::check_alone`).
//!
//! What another thread does cannot change an answer here, because of this:
//! - **A type of this job** (`Checker::is_of_this_job`) is one that this thread
//!   has made since the job began. A computation that this job skips, because
//!   its value is known, has made all types that it needs. So nobody had needed
//!   the type before the step at which this job made it, and that is the step
//!   at which the check of only this file makes it. The order of two such
//!   types is the order of these steps.
//! - **A type of another job** has no order for this one, but it can contain
//!   the other type (`Checker::is_made_from`). Then it is newer in each check.
//! - **A slot that is empty** says that no job has asked, so this one has not
//!   asked, too. A slot that has a value can have it from another job, also the
//!   slot of a type of this job. Where that decides, it is a sign
//!   (`Checker::first_decides`).
//!
//! An answer that needed the order of this job is never final
//! (`Checker::never_final`): the next file has another order. And in Go it can
//! be another one here, too, when the same checker has checked other files
//! before. So the file can need a second check
//! (`Checker::own_order_decides`, `Checker::note_first`).

use std::cell::{Cell, OnceCell};
use std::hash::{BuildHasher, Hash};
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxBuildHasher;

use goport_cell::small::SmallVec;

use crate::checker::shared_rules::OtherCreator;
use crate::checker::store_stats::Stats;
use crate::prelude::*;
use crate::program::{goes_before, line_before};
use crate::switch::OfThreads;

/// What the rules know about the job that runs. A new job starts with nothing.
#[derive(Default)]
pub struct JobOrder {
    /// The file of the job.
    pub file: Node,
    /// Rule `known`: the conditional types that are the restrictive form of a
    /// type, when this job has asked for that form. True when it has asked for
    /// their distributive constraint before: Go keeps that one.
    restrictive: Notes<bool>,
    /// The restrictive forms that only a lost computation has asked for. The next
    /// one can find what it has made, and then it does not ask. Not the ones that
    /// keep their constraint (`distributive`).
    lost_forms: Vec<TypeId>,
    /// Rule `known`: the conditional types whose distributive constraint this
    /// job has asked for. The ones without a constraint are not here. True when
    /// nobody had asked for the type as a restrictive form then: so this job is
    /// the first, and no value of another one hides that Go asks for the form.
    distributive: Notes<bool>,
    /// Rule `known`: the types whose alias can be another one, if this job has
    /// asked for the type of a member before (`Checker::type_with_alias`).
    aliases: Notes<()>,
    /// Rule `depth`: the base constraints that this job has asked for
    /// (`Checker::base_constraint_in_chain`).
    pub constraints: Notes<ConstraintOfJob>,
    /// One of `constraints` has `needs_order`.
    pub has_own_constraints: bool,
    /// `Checker::try_constraint_of_start` runs.
    pub tries_constraint: bool,
    /// PERF: it has no answer, so what is left of it does not matter.
    pub trial_fails: bool,
    /// How many had no answer.
    pub vain_trials: u32,
    /// How much work the job has done (`Checker::count_work`).
    pub work: u32,
    /// When the job began the variances that it computes now, and how much work
    /// it had done then.
    pub variances_from: (Time, u32),
    /// The most comparisons in a part of the proof for them
    /// (`Checker::size_of_order_test`).
    pub test_size: i32,
    /// `Checker::guess` runs until the job has done so much work. 0: it has no
    /// answer.
    pub guess: Cell<Option<u32>>,
    /// A trial has found that a value needs itself which was in evaluation before
    /// it (`Checker::try_out`).
    pub closes_cycle: bool,
    /// Where the order of the types of other jobs decides an inference, this check
    /// takes them as nested (`Checker::order_is_open`).
    pub in_other_order: bool,
    /// The questions about that order whose answer has changed an inference
    /// (`Checker::order_is_open`). Two checks have both answers only when there is
    /// one.
    pub open_questions: RefCell<FxHashSet<u64>>,
    /// The questions that `Checker::nested` has left open since somebody took this.
    pub asked: Cell<u64>,
    /// The imports in whose values the order decides
    /// (`Checker::order_is_open`).
    pub open_imports: RefCell<FxHashSet<Node>>,
    /// The order of types decides, also without a question about who made one
    /// first.
    pub is_open_by_order: Cell<bool>,
    /// The check ends when it has made so many types, and this is not 0
    /// (`Checker::is_too_long`).
    pub most_types: u32,
    /// It has. All that is found from then on is wrong, and nobody reads it.
    pub has_ended: bool,
    /// Pays for this check (`Checker::is_over_budget`).
    pub budget: Option<OfThreads<Budget>>,
    /// The part of `Checker::all_work` that is paid.
    paid: Cell<u64>,
    /// The first and the last id of the types that each trial of this job has
    /// made (`Checker::try_out`), in their order.
    tried: Vec<(u32, u32)>,
    /// `Checker::own_order_decides`.
    pub own_order_decides: Cell<bool>,
    /// `Checker::has_files_before`.
    has_files_before: OnceCell<bool>,
    /// `Checker::note_first`.
    pub firsts: RefCell<Firsts>,
    /// `Checker::asks`.
    asks: Cell<u32>,
    /// How many times `Checker::nesting` did not know it.
    open_levels: Cell<u32>,
    /// PERF: what `Checker::last_import_of` has found.
    last_files: RefCell<FxHashMap<TypeId, Node>>,
    /// PERF: what `Checker::contains_part` has found.
    contained: RefCell<FxHashMap<(TypeId, TypeId), bool>>,
    /// PERF: what `Checker::size_of_type` has counted.
    sizes: RefCell<FxHashMap<TypeId, u32>>,
}

/// The questions that a job was the first to ask, and what it got as the first
/// (`Checker::note_first`). Both are hashes.
pub type Firsts = FxHashMap<u64, First>;

#[derive(Clone, Copy)]
pub struct First {
    pub answer: u64,
    /// The answer can be in a public value. Who reads that one does not ask.
    pub is_public: bool,
}

/// What the checks that follow a sign cost together (`Checker::all_work`).
pub struct Budget {
    spent: AtomicU64,
    most: u64,
}

impl Budget {
    #[must_use]
    pub fn new(most: u64) -> Budget {
        Budget {
            spent: AtomicU64::new(0),
            most,
        }
    }

    #[must_use]
    pub fn is_over(&self) -> bool {
        self.spent.load(Ordering::Relaxed) >= self.most
    }
}

/// What a check of only the file of this job has as base constraint of a type.
#[derive(Clone, Copy, Default)]
pub struct ConstraintOfJob {
    pub constraint: TypeId,
    /// How many levels are below it.
    pub depth: u8,
    /// Where the chains of this job began decides it.
    pub needs_order: bool,
}

impl JobOrder {
    fn goes_on_too_often(&self) -> bool {
        self.open_levels.update(|count| count + 1);
        self.open_levels.get() > MOST_OPEN_LEVELS
    }

    /// The job of `other` is also this one, and comes first
    /// (`ObjectIds::join_job`).
    pub fn join_trials(&mut self, other: &Self) {
        self.tried.clone_from(&other.tried);
    }

    /// All computations since `start` are lost, and what they have noted, too.
    /// True when that was something.
    pub fn lose(&mut self, start: Time) -> bool {
        let lost = self.restrictive.since(start);
        let changes = lost.filter(|&form| self.distributive.get(form) != Some(true));
        self.lost_forms.extend(changes);
        self.restrictive.lose(start)
            | self.distributive.lose(start)
            | self.aliases.lose(start)
            | self.constraints.lose(start)
    }
}

/// What the job knows about types, in the order in which it noted them.
#[derive(Default)]
pub struct Notes<T>(FxIndexMap<TypeId, (T, Time)>);

impl<T: Copy> Notes<T> {
    #[inline]
    pub fn get(&self, t: TypeId) -> Option<T> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&t).map(|&(value, _)| value)
    }

    /// The note of `t`, and how many notes are older than it.
    #[inline]
    pub fn find(&self, t: TypeId) -> Option<(usize, T)> {
        if self.0.is_empty() {
            return None;
        }
        let index = self.0.get_index_of(&t)?;
        let (_, &(value, _)) = self.0.get_index(index)?;
        Some((index, value))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `now`: `Checker::now`. False when `t` had a note.
    pub fn insert(&mut self, t: TypeId, value: T, now: Time) -> bool {
        self.0.insert(t, (value, now)).is_none()
    }

    /// The types that were noted since `start`.
    fn since(&self, start: Time) -> impl Iterator<Item = TypeId> {
        let notes = self.0.iter().rev();
        let lost = notes.take_while(move |(_, (_, made))| *made >= start);
        lost.map(|(&t, _)| t)
    }

    fn lose(&mut self, start: Time) -> bool {
        let lost = self.since(start).count();
        self.0.truncate(self.0.len() - lost);
        lost != 0
    }
}

/// How deep the types of a stack are nested (`Checker::nesting`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Nesting {
    No,
    /// `No` in the order of this job.
    NoHere,
    /// The files that were checked before decide.
    Unsure,
    /// `Unsure` for so many levels that this ends here.
    Cut,
    /// `Yes` in the order of this job.
    YesHere,
    Yes,
}

impl Nesting {
    fn is_open(self) -> bool {
        matches!(self, Nesting::Unsure | Nesting::Cut)
    }
}

/// How many levels `Checker::nesting` goes on when it is not known, before it
/// looks if the types are growing.
const MORE_LEVELS: usize = 6;

/// The most levels for which an inference goes on. It looks at each pair of types
/// one time.
const MORE_LEVELS_OF_INFERENCE: usize = 40;

/// PERF: how many times a job can go on when it is not known. Each level can
/// have many comparisons: a file of ten lines took 49 seconds. The files of the
/// benchmark projects have less than 5,000.
const MOST_OPEN_LEVELS: u32 = 8_000;

/// How many types a walk through the parts of a type looks at.
const BUDGET: u32 = 200;
/// The same for `Checker::can_infer_in`.
const MOST_SEEN: usize = 1_000;

/// Which orders of two types `Checker::is_newer` knows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// What is the same in each order of the files.
    Any,
    /// Also that of the types that this job has made.
    OfJob,
}

/// `max_depth` of `isDeeplyNestedType` in an inference. A comparison has more.
pub const DEPTH_OF_INFERENCE: usize = 2;

/// Is `t` the type of a conditional type node? Its instantiations are made
/// from it, so it is older than all of them.
fn is_declared_conditional(t: TypeId) -> bool {
    t.flags().intersects(TypeFlags::CONDITIONAL) && t.mapper().is_nil()
}

impl Checker {
    /// The job of `file` begins.
    pub fn begin_order(&mut self, file: Node) {
        let before = std::mem::take(&mut self.job_order);
        // Else a lost check of this file begins again.
        let is_new = before.file != file;
        self.job_order = JobOrder {
            file,
            lost_forms: before.lost_forms,
            ..JobOrder::default()
        };
        if is_new {
            self.job_order.lost_forms.clear();
        }
        self.type_ids.start_job(self.type_count);
        for kind in RelationKind::ALL {
            let mut relation = self.relation_of(kind).borrow_mut();
            relation.start_job(file.file_index());
        }
    }

    /// Did this job make `t`? See the head of this file. Not when a trial has
    /// made it: Go makes it later or not at all, so it is as one of another job.
    #[inline]
    pub fn is_of_this_job(&self, t: TypeId) -> bool {
        let id = t.number();
        self.type_ids.is_of_job(id) && {
            let tried = &self.job_order.tried;
            let after = tried.partition_point(|&(first, _)| first <= id);
            after == 0 || id > tried[after - 1].1
        }
    }

    /// The last id of a type that this checker has made.
    pub fn last_type_id(&mut self) -> u32 {
        self.type_ids.id(self.type_count)
    }

    /// A trial ends. It has begun when `last_type_id` was `before`.
    pub fn note_tried(&mut self, before: u32) {
        let last = self.last_type_id();
        if last != before {
            let tried = &mut self.job_order.tried;
            // The trials inside of this one.
            while tried.pop_if(|&mut (first, _)| first > before).is_some() {}
            tried.push((before + 1, last));
        }
    }

    #[inline]
    fn is_of_start(&self, t: TypeId) -> bool {
        t.number() <= self.start_type_count
    }

    // ── The imports ───────────────────────────────────────────────────

    /// True when one checker of Go checks `file` before the file of this job.
    pub fn is_checked_before(&self, file: Node) -> bool {
        let own = self.job_order.file;
        // PERF: the first test needs no split of Go.
        own.is_some()
            && self.compare_nodes(file, own) < 0
            && !skip_type_checking(file, false)
            && goes_before(file, own)
    }

    /// Is `symbol` of a file that Go checks?
    pub fn is_of_checked_file(symbol: SymbolId) -> bool {
        let declarations = symbol.declarations();
        let file = declarations.first().map(|&it| get_source_file_of_node(it));
        file.is_some_and(|file| !skip_type_checking(file, false))
    }

    /// The import that can have made `t` first, or nil. When one checker of Go
    /// has both files, it checks the import before the importer, so `t` has
    /// the order of the import.
    pub fn import_with(&self, t: TypeId) -> Node {
        let import = self.last_import_of(t);
        if import.is_some() && goes_before(import, self.job_order.file) {
            import
        } else {
            Node::NIL
        }
    }

    /// The last import with a declaration of a name in `t`, or with its type
    /// node, or nil. Only a file that comes after all of these can make `t`. So
    /// there is none when this file has one of them.
    fn last_import_of(&self, t: TypeId) -> Node {
        if !self.shared_rules.imports || self.is_of_start(t) {
            return Node::NIL;
        }
        if let Some(&import) = self.job_order.last_files.borrow().get(&t) {
            return import;
        }
        let mut last = Node::NIL;
        self.last_file_of(t, &mut last, &mut BUDGET.clone());
        let own = self.job_order.file;
        let is_before = last.is_some() && own.is_some() && self.compare_nodes(last, own) < 0;
        let import = if is_before { last } else { Node::NIL };
        self.job_order.last_files.borrow_mut().insert(t, import);
        import
    }

    /// Sets `last` to the last checked file that `t` needs (`last_import_of`).
    fn last_file_of(&self, t: TypeId, last: &mut Node, budget: &mut u32) {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let mut add = |declaration: Node| {
            let file = get_source_file_of_node(declaration);
            if file != *last
                && (last.is_nil() || self.compare_nodes(*last, file) < 0)
                && !skip_type_checking(file, false)
            {
                *last = file;
            }
        };
        for symbol in [t.symbol(), t.alias().symbol()] {
            if symbol.is_some()
                && let Some(&declaration) = symbol.declarations().first()
            {
                add(declaration);
            }
        }
        // Some types are found by their type node, not only by names.
        if t.object_flags().intersects(ObjectFlags::REFERENCE) {
            let node = t.as_type_reference().node();
            if node.is_some() {
                add(node);
            }
        } else if t.flags().intersects(TypeFlags::CONDITIONAL) {
            add(t.as_conditional_type().root().node());
        }
        self.for_each_part(t, &mut |part| self.last_file_of(part, last, budget));
    }

    /// The import with a declaration that is in evaluation now, such as the
    /// initializer of a variable without a type, or nil. Go has its type from
    /// the check of the import. So the order of this job does not count.
    pub fn import_in_evaluation(&self) -> Node {
        let imports = self.type_resolutions.iter().map(|resolution| {
            let declaration = match resolution.target {
                TypeSystemEntity::Node(node) => node,
                TypeSystemEntity::Symbol(symbol) => symbol.value_declaration(),
                TypeSystemEntity::Signature(signature) => signature.declaration(),
                TypeSystemEntity::Type(_) => Node::NIL,
            };
            if declaration.is_some() {
                get_source_file_of_node(declaration)
            } else {
                Node::NIL
            }
        });
        let mut last = self.job_order.file;
        for file in imports {
            // PERF: most entries are of one file.
            if file.is_some() && file != last {
                if self.is_checked_before(file) {
                    return file;
                }
                last = file;
            }
        }
        Node::NIL
    }

    /// An import can have given `t` another value than this job. So this one is
    /// only for this job. Both are of an order of Go.
    pub fn import_decides(&self, t: TypeId) {
        if self.import_with(t).is_some() {
            self.never_final();
        }
    }

    /// Ends a check that has made `JobOrder::most_types`, or that nobody can pay.
    /// The instantiations ask for it.
    pub fn is_too_long(&mut self) -> bool {
        let most = self.job_order.most_types;
        let is_long = most > 0 && self.type_count >= most;
        if !is_long && !self.is_over_budget() {
            return false;
        }
        if let Some(is_stopped) = &self.is_stopped {
            is_stopped.store(true, Ordering::Relaxed);
        }
        self.job_order.has_ended = true;
        // Each instantiation from now on asks for the limit.
        self.deepest_instantiation = 0;
        true
    }

    /// The types, symbols and instantiations that this checker has made. It
    /// shares nothing, so the number is the same in each run.
    pub fn all_work(&self) -> u64 {
        u64::from(self.type_count)
            + u64::from(self.symbol_count)
            + u64::from(self.total_instantiation_count)
    }

    /// Pays for the work since the last time. True when `JobOrder::budget` is
    /// empty then.
    pub fn is_over_budget(&self) -> bool {
        let Some(budget) = &self.job_order.budget else {
            return false;
        };
        let work = self.all_work();
        let new = work - self.job_order.paid.replace(work);
        budget.spent.fetch_add(new, Ordering::Relaxed) + new >= budget.most
    }

    /// Moves when the running computation asks for something that the job notes
    /// (`JobOrder`), also when it has the note already. Who takes a kept answer
    /// asks for nothing. So an answer that other jobs can take is kept only when
    /// this did not move.
    #[inline]
    pub(crate) fn asks(&self) -> u64 {
        self.job_order.asks.get().into()
    }

    #[inline]
    pub(super) fn count_ask(&self) {
        self.job_order.asks.update(|asks| asks.wrapping_add(1));
    }

    // ── The files before this one ─────────────────────────────────────

    /// The order of this job decides a result. Another file can have made the
    /// types in another order. So when a checker of Go has files before this
    /// one, a new checker checks them and then this file
    /// (`fast_check::Pass::check_alone`).
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn own_order_decides(&self) {
        if self.has_files_before() && !self.fails_guess() {
            self.job_order.own_order_decides.set(true);
            Stats::add_sign_place(|| self.checked_file_index(), Location::caller());
        }
        self.never_final();
    }

    /// Does the checker of Go that checks this file have others before it?
    pub fn has_files_before(&self) -> bool {
        let file = self.job_order.file;
        let has_files = || file.is_some() && !line_before(file).is_empty();
        *self.job_order.has_files_before.get_or_init(has_files)
    }

    /// In Go the first file that asks for `question` decides it for all later
    /// files of its checker. This job asks as the first of its order, and gets
    /// `answer`. When the jobs get two answers, the files that asked are checked
    /// again in the order of Go (`fast_check::Pass::ask_who_is_first`).
    pub fn note_first(&self, question: impl Hash, answer: impl Hash) {
        self.note_first_of(question, answer, false);
    }

    /// `note_first`, also for an answer that can be in a public value. When there
    /// are two answers then, nobody knows all files that need them, and the
    /// program is checked as Go does. True when this job had another one before.
    #[cold]
    #[inline(never)]
    pub fn note_first_of(&self, question: impl Hash, answer: impl Hash, is_public: bool) -> bool {
        // A guess leaves nothing.
        if !self.has_frames() || self.job_order.guess.get().is_some() {
            return false;
        }
        self.count_ask();
        let [question, answer] = [
            FxBuildHasher.hash_one(question),
            FxBuildHasher.hash_one(answer),
        ];
        let mut firsts = self.job_order.firsts.borrow_mut();
        let new = First { answer, is_public };
        let first = firsts.entry(question).or_insert(new);
        first.is_public |= is_public;
        first.answer != answer
    }

    // ── The order of two types ────────────────────────────────────────

    /// Is `t` newer than `last` or the same (relater.go:783)? `None` when that
    /// depends on the files that were checked before.
    fn is_newer(&self, t: TypeId, last: TypeId, order: Order) -> Option<bool> {
        if t == last {
            return Some(true);
        }
        let is_later = t.number() > last.number();
        match (self.is_of_start(t), self.is_of_start(last)) {
            (false, false) => {}
            // The start makes its types in one order, and before all others.
            (true, true) => return Some(is_later),
            (is_start, _) => return Some(!is_start),
        }
        // An import that made the older one first does not change the order.
        if order != Order::Any
            && self.is_of_this_job(t)
            && self.is_of_this_job(last)
            && self.import_with(if is_later { t } else { last }).is_nil()
        {
            Some(is_later)
        } else if is_declared_conditional(last) || self.contains_part(t, last) {
            Some(true)
        } else if self.contains_part(last, t) {
            Some(false)
        } else {
            None
        }
    }

    /// Rule `type_order`: is `source` the older one of two forms of `T[K]`? The
    /// form of an expression has `AccessFlags::INCLUDE_UNDEFINED` with
    /// `noUncheckedIndexedAccess`, the one of a type node does not. Each is a
    /// subtype of the other, so a union keeps the one that Go made first.
    pub fn is_older_form(&self, source: TypeId, target: TypeId) -> bool {
        if !self.shared_rules.type_order
            || source.kind() != TypeKind::IndexedAccess
            || target.kind() != TypeKind::IndexedAccess
            || source.object_type() != target.object_type()
            || source.index_type() != target.index_type()
        {
            return false;
        }
        let is_newer = self.is_newer(source, target, Order::OfJob);
        if is_newer.is_none() {
            self.first_decides();
        }
        self.never_final();
        is_newer == Some(false)
    }

    /// False when `t` is older than `last` in each order.
    pub fn can_be_newer(&self, t: TypeId, last: TypeId) -> bool {
        // PERF: `is_newer` can look into both types.
        if t != last && !self.is_of_start(t) && !self.is_of_start(last) {
            return !self.contains_part(last, t) || is_declared_conditional(last);
        }
        self.is_newer(t, last, Order::Any) != Some(false)
    }

    /// `is_made_from` for a pair of types on a stack.
    fn contains_part(&self, t: TypeId, part: TypeId) -> bool {
        if let Some(&found) = self.job_order.contained.borrow().get(&(t, part)) {
            return found;
        }
        let found = self.is_made_from(t, part, &mut BUDGET.clone());
        let mut contained = self.job_order.contained.borrow_mut();
        contained.insert((t, part), found);
        found
    }

    /// Is `part` in `t` (`for_each_part`)? Then it is older in each order.
    /// `budget` is how many types this looks at.
    fn is_made_from(&self, t: TypeId, part: TypeId, budget: &mut u32) -> bool {
        // A type of the start has only such parts, and an older type of this
        // thread cannot have a newer part.
        if self.is_of_start(t)
            || *budget == 0
            || t.number() <= part.number() && self.is_of_this_job(t) && self.is_of_this_job(part)
        {
            return false;
        }
        *budget -= 1;
        let mut found = false;
        self.for_each_part(t, &mut |p| {
            found = found || p == part || self.is_made_from(p, part, budget);
        });
        found
    }

    /// Can an inference that goes into `t` find one of the type parameters of
    /// `inferences`? When not, it changes nothing at any depth. `seen`: the types
    /// that this has looked at.
    pub fn can_infer_in(
        &mut self,
        t: TypeId,
        inferences: Inferences,
        seen: &mut FxHashSet<TypeId>,
    ) -> bool {
        if !self.could_contain_type_variables(t) || seen.contains(&t) {
            return false;
        }
        if seen.len() >= MOST_SEEN || inferences.iter().any(|it| it.type_parameter() == t) {
            return true;
        }
        seen.insert(t);
        let mut parts: SmallVec<[TypeId; 8]> = SmallVec::new();
        let mut add = |part| parts.push(part);
        let is_instance = t.object_flags().intersects(ObjectFlags::INSTANTIATED);
        match t.kind() {
            TypeKind::TypeReference => {
                let arguments = self.get(t.resolved_type_arguments());
                if arguments.is_nil() {
                    // Its node can name them.
                    return true;
                }
                arguments.into_iter().for_each(add);
            }
            TypeKind::Object if t.has_given_members() => self.for_each_part(t, &mut add),
            TypeKind::Object | TypeKind::Mapped | TypeKind::InstantiationExpression
                if is_instance =>
            {
                Self::for_each_mapper_target(t.mapper(), &mut add);
            }
            // Its declaration can name them.
            TypeKind::InstantiationExpression => return true,
            TypeKind::Conditional if t.mapper().is_nil() => return true,
            TypeKind::Object | TypeKind::Mapped => {
                let parameters = t.instantiation_parameters().plain();
                if parameters.is_nil() {
                    return true;
                }
                parameters.iter().copied().for_each(add);
            }
            _ => self.for_each_part(t, &mut add),
        }
        (parts.into_iter()).any(|part| self.can_infer_in(part, inferences, seen))
    }

    /// Do the last of the types in `same` get larger and larger? That is a
    /// recursion that does not end: `F<T>` that has an `F<G<T>>`, or an
    /// `F<[...T, K]>`. Some generic types can take turns in it.
    fn is_growing(&self, same: &[TypeId]) -> bool {
        let known = &mut *self.job_order.sizes.borrow_mut();
        let sizes: Vec<u32> = (same.iter().rev().take(MORE_LEVELS + 3))
            .map(|&t| self.size_of_type(t, 0, known))
            .collect();
        (1..=3).any(|turns| {
            sizes.len() >= MORE_LEVELS + turns
                && (0..MORE_LEVELS).all(|i| sizes[i] > sizes[i + turns])
        })
    }

    /// How many levels of parts `t` has (`for_each_part`), and elements of the
    /// tuples in them. `known`: the types that have been counted.
    fn size_of_type(&self, t: TypeId, above: u32, known: &mut FxHashMap<TypeId, u32>) -> u32 {
        if let Some(&size) = known.get(&t) {
            return size;
        }
        if self.is_of_start(t) || above > 200 || known.len() > 100_000 {
            return 0;
        }
        let (mut size, mut parts) = (0, 0);
        self.for_each_part(t, &mut |part| {
            parts += 1;
            size = size.max(1 + self.size_of_type(part, above + 1, known));
        });
        if self.is_tuple_type(t) {
            size += parts;
        }
        known.insert(t, size);
        size
    }

    // ── Go `isDeeplyNestedType` ───────────────────────────────────────

    /// The types up to this number count in `isDeeplyNestedType` also when they
    /// are older than the one before them. With the rule `nesting` all do, and
    /// `nesting` looks at the order.
    #[inline(always)]
    pub fn counted_number(&self) -> u32 {
        if self.shared_rules.nesting {
            u32::MAX
        } else {
            0
        }
    }

    /// What the last type of `stack` adds to `flags`, for `side`: `SOURCE` or
    /// `TARGET`. `is_nested` is what Go `isDeeplyNestedType` says. With the
    /// rule `nesting` it is what Go says when each type is newer than the one
    /// before it (`counted_number`).
    #[inline(always)]
    pub fn nested(
        &mut self,
        flags: ExpandingFlags,
        side: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
        is_nested: bool,
    ) -> ExpandingFlags {
        if is_nested || self.shared_rules.creators {
            return self.nested_in_each_order(flags, side, stack, max_depth, is_nested);
        }
        ExpandingFlags::NONE
    }

    #[inline(never)]
    fn nested_in_each_order(
        &mut self,
        flags: ExpandingFlags,
        side: ExpandingFlags,
        stack: &[TypeId],
        max_depth: usize,
        is_nested: bool,
    ) -> ExpandingFlags {
        if stack.len() < max_depth || flags.intersects(side) {
            return ExpandingFlags::NONE;
        }
        let t = stack[stack.len() - 1];
        let nesting = match is_nested {
            true if !self.shared_rules.nesting => Nesting::Yes,
            true => self.nesting(t, stack, max_depth),
            false => Nesting::No,
        };
        if nesting != Nesting::No || !self.shared_rules.creators || flags.intersects(side.unsure())
        {
            return self.flags_of(nesting, side, max_depth);
        }
        // Go keeps only what the first creator of a type reference was
        // (`FROM_TYPE_NODE`, relater.go:849 and 856).
        match self.nested_with_other_creators(t, stack, max_depth) {
            None => ExpandingFlags::NONE,
            Some(OtherCreator::Later) => side.only_here(),
            Some(OtherCreator::Known) => {
                self.leave_question(stack);
                self.flags_of(Nesting::Unsure, side, max_depth) | ExpandingFlags::BY_CREATOR
            }
        }
    }

    /// The end of the test for 10 levels of one conditional type
    /// (relater.go:3576 and 3757), the last one of `stack`: `BOTH` when it is
    /// nested too deep.
    pub fn nested_conditional(&mut self, stack: &[TypeId]) -> ExpandingFlags {
        if !self.shared_rules.nesting {
            return ExpandingFlags::BOTH;
        }
        let nesting = self.nesting(stack[stack.len() - 1], stack, 10);
        self.flags_of(nesting, ExpandingFlags::BOTH, 10)
    }

    /// `types` have an open question about their order.
    fn leave_question(&self, types: &[TypeId]) {
        let asked = &self.job_order.asked;
        asked.set(FxBuildHasher.hash_one((asked.get(), types)));
    }

    fn flags_of(&self, nesting: Nesting, side: ExpandingFlags, max_depth: usize) -> ExpandingFlags {
        // A comparison settles its questions itself (`Checker::settle_doubt`).
        let in_other_order = self.job_order.in_other_order && max_depth == DEPTH_OF_INFERENCE;
        match nesting {
            Nesting::Yes => side,
            Nesting::YesHere => side | side.only_here(),
            Nesting::NoHere => side.only_here(),
            Nesting::Cut => side | ExpandingFlags::CUT,
            Nesting::Unsure if in_other_order => side | side.only_here(),
            Nesting::Unsure => side.unsure(),
            Nesting::No => ExpandingFlags::NONE,
        }
    }

    /// Go `isDeeplyNestedType` (relater.go:766). It counts a type of `stack`
    /// with the recursion identity of `t` when it is not older than the one
    /// before it.
    #[inline(never)]
    fn nesting(&mut self, t: TypeId, stack: &[TypeId], max_depth: usize) -> Nesting {
        let target = self.get_recursion_identity_target(t);
        if target.flags().intersects(TypeFlags::INTERSECTION) {
            let parts = target.types().into_iter();
            let nestings = parts.map(|t| self.nesting(t, stack, max_depth));
            return nestings.max().unwrap_or(Nesting::No);
        }
        let identity = self.get_recursion_identity_from_target(target);
        let mut same: SmallVec<[TypeId; 16]> = SmallVec::new();
        for &t in stack {
            if self.has_matching_recursion_identity(t, identity) {
                same.push(t);
            }
        }
        if same.len() < max_depth {
            return Nesting::No;
        }
        let mut nesting = self.count_levels(&same, max_depth, Order::Any);
        if !nesting.is_open() {
            return nesting;
        }
        let own_counts = !self.shared_rules.values || self.import_in_evaluation().is_nil();
        if own_counts {
            nesting = match self.count_levels(&same, max_depth, Order::OfJob) {
                Nesting::No => return Nesting::NoHere,
                Nesting::Yes => return Nesting::YesHere,
                nesting => nesting,
            };
        }
        if self.shared_rules.alone {
            // All types are of this checker.
            let newer = same.windows(2).filter(|t| t[1].number() >= t[0].number());
            nesting = if 1 + newer.count() >= max_depth {
                Nesting::Yes
            } else {
                Nesting::No
            };
        } else if nesting == Nesting::Unsure && self.job_order.goes_on_too_often() {
            nesting = Nesting::Cut;
        }
        if nesting == Nesting::Unsure {
            self.leave_question(&same);
        }
        nesting
    }

    /// `nesting` for all orders of the types in `same` that other files can
    /// have made first.
    ///
    /// `lowest` is Go's count in the order with the fewest, `highest` in the
    /// order with the most.
    fn count_levels(&self, same: &[TypeId], max_depth: usize, order: Order) -> Nesting {
        let (mut lowest, mut highest) = (1, 1);
        // A type that is newer than one some steps before it: one of the steps
        // between them goes up.
        let mut counted = 0;
        for i in 1..same.len() {
            highest += usize::from(self.is_newer(same[i], same[i - 1], order) != Some(false));
            if (counted..i).any(|j| self.is_newer(same[i], same[j], order) == Some(true)) {
                lowest += 1;
                counted = i;
            }
        }
        if highest < max_depth {
            Nesting::No
        } else if lowest >= max_depth {
            Nesting::Yes
        } else if highest < max_depth + MORE_LEVELS {
            Nesting::Unsure
        } else if self.is_growing(same) {
            // Each order cuts this at some level, and nothing until here
            // depends on the level.
            Nesting::Yes
        } else if max_depth == DEPTH_OF_INFERENCE && highest < max_depth + MORE_LEVELS_OF_INFERENCE
        {
            Nesting::Unsure
        } else {
            Nesting::Cut
        }
    }

    // ── Is it known? ──────────────────────────────────────────────────

    /// Rule `known`: this job asks for the restrictive form of a type, which is
    /// `form` (checker.go:25064). From now on Go gives it no distributive
    /// constraint (17707), but it keeps one that this job has asked for before.
    #[inline]
    pub fn ask_restrictive_form(&mut self, form: TypeId) {
        if !self.shared_rules.known
            || !form.flags().intersects(TypeFlags::CONDITIONAL)
            || !form.as_conditional_type().root().is_distributive()
        {
            return;
        }
        self.count_ask();
        if self.job_order.restrictive.get(form).is_none() {
            let keeps_constraint = self.job_order.distributive.get(form).is_some();
            let now = self.now();
            (self.job_order.restrictive).insert(form, keeps_constraint, now);
            self.test_restrictive_form(form);
        }
    }

    /// This job asks for the constraint of the distributive conditional type `t`,
    /// and there is one (`JobOrder::restrictive`).
    #[inline]
    pub fn ask_distributive_constraint(&mut self, t: TypeId) {
        if !self.shared_rules.known {
            return;
        }
        self.count_ask();
        if self.job_order.restrictive.get(t).is_none()
            && self.job_order.distributive.get(t).is_none()
        {
            let form = self.get(CachedType(CachedTypeKey {
                kind: CachedTypeKind::RESTRICTIVE_INSTANTIATION,
                type_id: t,
            }));
            let now = self.now();
            self.job_order.distributive.insert(t, form != t, now);
        }
    }

    /// What others compared with the constraint of `form` is known here. That is
    /// a sign when it is another answer without the constraint, and this job can
    /// have none.
    fn test_restrictive_form(&mut self, form: TypeId) {
        if self.job_order.distributive.get(form) == Some(true) {
            return;
        }
        let conditional = form.as_conditional_type();
        let constraint = self.get(conditional.resolved_constraint_of_distributive());
        if constraint.is_nil() || constraint == self.no_constraint_type {
            return;
        }
        let known = self.get(form.resolved_base_constraint());
        if form.needs_constraint()
            || known.is_some()
                && self.ask_more(|c| {
                    let default = c.get_default_constraint_of_conditional_type(form);
                    c.try_base_constraint(default) == c.base_constraint_or_nil(known)
                }) != Some(true)
        {
            self.first_decides();
        }
    }

    /// The constraint of the distributive conditional type `t` decides a
    /// result. A job that asks for `t` as a restrictive form has another one
    /// (`test_restrictive_form`).
    #[inline(never)]
    pub fn need_distributive_constraint(&mut self, t: TypeId) {
        let form = CachedTypeKey {
            kind: CachedTypeKind::RESTRICTIVE_INSTANTIATION,
            type_id: t,
        };
        if self.job_order.restrictive.get(t).is_some()
            || self.shared_rules.known && self.get(CachedType(form)) == t
        {
            // Another job has asked for the form, or can have asked for it first.
            // PERF: with the mark all later jobs that ask would get a sign, and
            // each keeps what it finds for itself.
            self.never_final();
        } else if self.shared_rules.known
            && !t.needs_constraint()
            // A guess leaves nothing.
            && self.job_order.guess.get().is_none()
        {
            t.put_needs_constraint(true, self.has_frames());
        }
    }

    /// Has this job asked for the restrictive form of a type, and it was `t`,
    /// before it asked for the constraint of `t`?
    #[inline]
    pub fn is_restrictive_in_job(&self, t: TypeId) -> bool {
        self.job_order.restrictive.get(t) == Some(false)
    }

    /// Has this job asked for `t` as a restrictive form? Then a job that asked in
    /// another order can have `constraint_in_other_order`.
    pub fn has_other_constraint(&self, t: TypeId) -> bool {
        self.job_order.restrictive.get(t).is_some()
    }

    /// The constraint that the conditional type `t` has in a job that asked in
    /// the other order for it and for `t` as a restrictive form. Nil when this
    /// job has not asked for both.
    pub fn constraint_in_other_order(&mut self, t: TypeId) -> TypeId {
        match self.job_order.restrictive.get(t) {
            None => TypeId::NIL,
            Some(false) => self.get_distributive_constraint(t),
            Some(true) => self.get_default_constraint_of_conditional_type(t),
        }
    }

    /// The check of the file has ended. Another job can have made a constraint
    /// since `ask_restrictive_form`.
    pub fn end_restrictive_forms(&mut self) {
        let mut forms = std::mem::take(&mut self.job_order.lost_forms);
        forms.extend(self.job_order.restrictive.since(0));
        self.job_order.restrictive.0.clear();
        for form in forms {
            self.test_restrictive_form(form);
        }
    }

    /// The type of a member that Go gets from the member `declaration` of a
    /// generic type, which has the type `t`. Only the alias of `t` has a type
    /// variable, such as `A<T>` of `type A<T> = 1 | 2`.
    ///
    /// Go instantiates the type when it is not known yet, and else it keeps the
    /// member with its type (checker.go:21205). It is known when this checker has
    /// checked the file of the declaration before. In all other cases this file
    /// can have asked for it before or not. That shows only in a text
    /// (`read_alias`).
    #[cold]
    #[inline(never)]
    pub fn type_with_alias(&mut self, t: TypeId, mapper: MapperId, declaration: Node) -> TypeId {
        if self.shared_rules.known {
            self.never_final();
            // In this file nobody knows it here: Go makes the member when somebody
            // asks for it, before the check of its declaration or after it.
            let is_known = declaration.is_some() && {
                let file = get_source_file_of_node(declaration);
                file != self.job_order.file && self.is_checked_before(file)
            };
            if is_known {
                return t;
            }
        }
        let instantiated = self.instantiate_type(t, mapper);
        if self.shared_rules.known && instantiated != t {
            let now = self.now();
            self.job_order.aliases.insert(instantiated, (), now);
        }
        instantiated
    }

    /// A text has the alias of `t`.
    #[inline]
    pub fn read_alias(&self, t: TypeId) {
        if self.job_order.aliases.get(t).is_some() {
            self.first_decides();
        }
    }

    // ── The ids of symbols ────────────────────────────────────────────

    /// Go compares the ids of two symbols, with these types: in the names of
    /// unique symbols (utilities.go:385), and of two type names without a
    /// declaration (`A.B` and `B`, utilities.go:390). They are in the order in
    /// which the checkers asked for the symbols: Go counts the symbols of all
    /// checkers together. So are the numbers of the types. An import can have
    /// asked before this file. None when other files decide.
    pub fn compare_symbols_of(&self, t1: TypeId, t2: TypeId) -> Option<i32> {
        let is_own = |t| self.is_of_this_job(t) && self.last_import_of(t).is_nil();
        if !self.shared_rules.alone && !(is_own(t1) && is_own(t2)) {
            self.first_decides();
            return None;
        }
        self.own_order_decides();
        Some(t1.number().cmp(&t2.number()) as i32)
    }
}
