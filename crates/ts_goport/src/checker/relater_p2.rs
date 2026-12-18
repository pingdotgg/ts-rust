//! Port of Go `checker/relater.go` lines 916-1826: best-match helpers for
//! error elaboration, discriminants, variances and signature relations.

use crate::prelude::*;
use goport_cell::list::Word;
use goport_cell::map::HMap;
use goport_cell::small::{SmallVec, smallvec};

use super::checker_p21::{augment_filter_bits, augment_filter_has};
use super::member_layout::Properties;
use super::variances_in_work::CircleTests;

/// What the variances of a store need beside the stack of Go.
#[derive(Default)]
pub(crate) struct OpenVariances {
    /// The marker types that this checker has made for variances that are not
    /// final.
    pub(super) markers: Vec<OpenMarker>,
    /// The places in the variance stack of the types whose known variances
    /// are computed again (`Checker::marker_matters`).
    again: Vec<usize>,
    /// For whose variances this job has asked, and when: the first time for
    /// each computation of variances that ran (`Checker::note_ask`). Go makes the
    /// marker types then. Here another job can have made them.
    asked: FxHashMap<SymbolId, Vec<Time>>,
    test: VarianceTest,
    /// The answers to the questions about marker types that matter
    /// (`Checker::is_marker_in_store`).
    marker_answers: MarkerAnswers,
    /// The groups with a table that this job has asked for.
    pub(super) tables: Vec<AskedTable>,
    /// How often the running computation has read them.
    table_reads: u32,
    /// The rows that the running test has read (`Checker::test_columns`).
    read_rows: Vec<(AskedTable, u32)>,
    /// The ones that the running proof needs to know the column of.
    pub(super) needed: Vec<AskedTable>,
    /// For the next comparison: it is one of `compute_variances`.
    pub(super) order: Option<OrderTest>,
    /// The questions about the order of the types in these comparisons.
    pub(super) questions: Vec<OrderQuestion>,
    /// What open variances have answered, and when.
    pub(super) answers: Vec<(Time, OpenAnswer)>,
    /// What the comparisons of a test have found that depends on a question.
    pub(super) results: FxHashMap<RelationKey, RelationComparisonResult>,
    /// A comparison of a test has reached a limit, so the test has no result.
    pub(super) has_failed: bool,
    /// The last test has read unfinished state from before it.
    pub(super) reads_older: bool,
    /// The oldest state of this job that the tests of the running proof have needed
    /// (`Checker::tests_outside`), or `FINAL`.
    tests_low: Time,
    /// The ends of the order gave no proof: each comparison has to say itself if
    /// the order matters (`Checker::settle_doubt`).
    settles_each: bool,
    /// The types that have met themselves in the computation of their variances
    /// (`Checker::note_circles`).
    circles: Vec<SymbolId>,
    /// What the open circle has found when it began again in a trial for another order
    /// of the types (`Checker::guess`, `Checker::marker_matters`). In that order Go
    /// keeps it, and the trial is forgotten.
    restarts: Vec<(SymbolId, List<VarianceFlags>)>,
    /// For whose variances a comparison has settled its questions itself after it had
    /// computed other ones of the open circle (`Checker::note_settled`).
    settled: Vec<SymbolId>,
    /// All comparisons for variances take this end of the order.
    with_order: Option<OrderTest>,
    /// How many comparisons such a test makes at most (`Checker::size_of_order_test`).
    order_size: i32,
    /// The variances that the running test has computed, also in a run that is
    /// forgotten, each once (`Checker::begin_with`, `Checker::take_others`).
    tested: Others,
    /// How often a comparison has read something that Go does not find there later:
    /// variances that are open, or a result from such a read (`Checker::note_compared`).
    // PERF: without it a test compares each two types again (playwright: 0.4%).
    open_reads: u32,
    /// The results of the running test with such a read (`Checker::add_odd_results`).
    compared: Vec<(TypeId, TypeId, IntersectionState)>,
    /// Their keys.
    compared_keys: FxHashSet<RelationKey>,
    /// What the running proof of a circle has found for types outside of it
    /// (`Checker::note_others`).
    pub(super) others: Others,
    /// How many computations run after `Checker::begin_variances`.
    pub(super) in_work: u32,
    /// `Checker::is_right_variance` runs.
    is_round: bool,
}

/// How a comparison for variances answers a question about the order of the types
/// (`ExpandingFlags::has_question`).
///
/// PERF: a large comparison does not settle its questions
/// (`Checker::settle_doubt`). The comparisons of a circle of types are made in
/// some rounds (`Checker::settle_variances`), and it is enough when two of these
/// rounds take the two ends of the order (playwright: 190 to 150 ms). A small
/// one does it, because without a proof the rounds have to begin again (trpc:
/// 85 to 100 ms).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum OrderTest {
    /// As this job, and it is noted (`OpenVariances::questions`).
    OfJob,
    /// Each time so that more types are related.
    Most,
    /// Each time so that less types are related.
    Fewest,
}

/// A comparison with fewer instantiations is small.
pub(super) const SMALL: u32 = 4_000;

/// What `Checker::settle_variances` gives: a computation in place of the one
/// that has computed the variances.
enum Settled {
    /// It has them.
    Done(Frame),
    /// The same, but they are open until those of an outer circle are known.
    Inner(Frame),
    /// It has nothing: `Checker::settle_each_variance` has to compute them again.
    Again(Frame),
}

/// Types that a test has computed the variances of, with these.
pub(super) type Others = Vec<(SymbolId, List<VarianceFlags>)>;

/// The variances of `symbol` depend on the order of the types.
#[derive(Clone, Copy)]
pub(crate) struct OrderQuestion {
    pub(super) symbol: SymbolId,
    pub(super) time: Time,
    /// This job does not have the answer.
    pub(super) is_open: bool,
}

/// An answer of variances that are open. Go keeps what it makes with it, for
/// example the branch of a conditional type, also when the variances say
/// something else at the end.
#[derive(Clone, Copy)]
pub(super) enum OpenAnswer {
    /// `source` is related to `target` (`Ternary::UNKNOWN`).
    Related(TypeId, TypeId, RelationKind),
    /// An inference took the type parameters of this symbol as covariant.
    Covariant(SymbolId),
}

impl OpenVariances {
    /// The markers from `start` on stay for the rest of the job: Go never
    /// forgets one (`markerTypes`). So the check of a later variance annotation
    /// compares them by their structure. What reads one is only for this job.
    pub(super) fn keep_markers(&mut self, start: usize) {
        for marker in &mut self.markers[start..] {
            marker.time = 0;
        }
    }

    /// What was made since `start` is lost.
    #[inline]
    pub(super) fn lose(&mut self, start: Time) {
        self.markers.retain(|it| it.time < start);
        self.asked.retain(|_, times| {
            times.retain(|&time| time < start);
            !times.is_empty()
        });
        self.tables.retain(|it| it.time < start);
        self.questions.retain(|it| it.time < start);
        self.answers.retain(|&(time, _)| time < start);
    }
}

/// A marker type for the variances of `symbol`.
#[derive(Clone, Copy)]
pub(crate) struct OpenMarker {
    t: TypeId,
    symbol: SymbolId,
    /// The parameter that it has the marker for. NIL when the type has at most
    /// `MOST_PARAMETERS`.
    parameter: TypeId,
    time: Time,
}

/// PERF: Go compares the marker types of one parameter with each other. The ones of
/// two parameters it can only meet inside of another comparison, so
/// `Checker::compared_markers` looks at them only when there are few. All pairs of a
/// type with 60 parameters took 2 seconds.
const MOST_PARAMETERS: usize = 16;

/// This job has asked for a type of a group that has a table (`Checker::set_table`).
#[derive(Clone, Copy, PartialEq)]
pub(super) struct AskedTable {
    /// `VarianceLinks::table_at`.
    at: SymbolId,
    /// The one of the type that it has asked for first.
    column: u32,
    /// The types of the group that Go knows then (`VarianceLinks::same_as_first`).
    known: u32,
    time: Time,
}

/// The result for two marker types (`Checker::compared_markers`), or an odd one
/// (`Checker::add_odd_results`).
struct ComparedPair {
    source: TypeId,
    target: TypeId,
    state: IntersectionState,
    key: RelationKey,
    result: RelationComparisonResult,
    /// The variances say something else.
    is_odd: bool,
}

impl ComparedPair {
    /// The row that it has in a table, which is sorted (`Checker::set_table`).
    fn place_in_table(&self) -> [u32; IN_FRONT] {
        [self.source.bits(), self.target.bits(), self.state.0]
    }
}

/// How many numbers a row of a table has in front of its results.
const IN_FRONT: usize = 3;

/// How many comparisons `Checker::compare_again` makes at most for each result. Without an
/// answer the result counts as odd, and that is never wrong: it only stays in the table.
// PERF: nearly all need 1 or 2. Two types of trpc and sentry need 40.
const MOST_AGAIN: u32 = 8;

/// How long `Checker::variance_group` gets at most when it stays in this job. It has
/// a type once for each time that it was computed.
///
/// PERF: each job computes such a circle itself. For one of 220 classes that took
/// longer than the check of the whole program as Go does it (7.3 and 1.6 s). The
/// largest one of 11 real projects has 44 entries.
const LARGEST_PRIVATE_GROUP: usize = 300;

/// Go knows all types of a group (`VarianceLinks::same_as_first`).
const ALL_KNOWN: u32 = u32::MAX;

/// Are these the bits of all types of a group with `len` types?
fn knows_all(known: u32, len: usize) -> bool {
    known == ALL_KNOWN || known.count_ones() as usize >= len
}

/// Is this the bit of the type at `i` of its group? The types after the first 32 have
/// no bit.
fn knows(known: u32, i: usize) -> bool {
    known == ALL_KNOWN || i < u32::BITS as usize && known >> i & 1 != 0
}

/// Not how deep the failure is: a comparison in a doubt does not know that.
fn is_same_result(a: RelationComparisonResult, b: RelationComparisonResult) -> bool {
    let flags = RelationComparisonResult::FAILED | RelationComparisonResult::REPORTS_MASK;
    a & flags == b & flags
}

fn has_same_result(a: &ComparedPair, b: &ComparedPair) -> bool {
    a.key == b.key && is_same_result(a.result, b.result)
}

fn has_equal_pairs(a: &[ComparedPair], b: &[ComparedPair]) -> bool {
    let has = |it: &ComparedPair| b.iter().any(|other| has_same_result(it, other));
    a.len() == b.len() && a.iter().all(has)
}

/// How many of the numbers below `len` are `is_before`: these are the first ones.
fn partition(len: usize, is_before: impl Fn(usize) -> bool) -> usize {
    let (mut start, mut end) = (0, len);
    while start < end {
        let middle = usize::midpoint(start, end);
        if is_before(middle) {
            start = middle + 1;
        } else {
            end = middle;
        }
    }
    start
}

/// `a` and `b` are for two orders of the types. Has a later comparison the same
/// result with both? When Go knows none, it finds what the variances say.
fn say_the_same_later(a: &[ComparedPair], b: &[ComparedPair]) -> bool {
    let fits = |a: &[ComparedPair], b: &[ComparedPair]| {
        a.iter().all(|it| {
            let other = b.iter().find(|other| other.key == it.key);
            other.map_or(!it.is_odd, |other| has_same_result(it, other))
        })
    };
    fits(a, b) && fits(b, a)
}

/// What `Checker::settle_variances` tries.
#[derive(Clone, Copy, Default, PartialEq)]
enum VarianceTest {
    #[default]
    None,
    /// Another type is asked first.
    First,
    /// The checker has asked for all other variances before.
    Marked,
    /// It has asked for none.
    Unmarked,
}

/// For which generic types there was a question, and the answer.
type MarkerAnswers = Vec<(SymbolId, bool)>;

/// The tests that give the marker types the answers that they have not got.
fn other_answers(answers: &[(SymbolId, bool)]) -> impl Iterator<Item = VarianceTest> {
    let marked = answers.iter().any(|&(_, answer)| !answer);
    let unmarked = answers.iter().any(|&(_, answer)| answer);
    (marked.then_some(VarianceTest::Marked).into_iter())
        .chain(unmarked.then_some(VarianceTest::Unmarked))
}

/// True when it makes no difference which one of `a` and `b` a type has as its
/// variances. A parameter that is not used relates each type, so its other flags
/// say nothing for it. They only allow to look at the structure when another
/// parameter does not relate (`relate_variances`).
fn say_the_same(a: &[VarianceFlags], b: &[VarianceFlags]) -> bool {
    let is_used =
        |v: &VarianceFlags| *v & VarianceFlags::VARIANCE_MASK != VarianceFlags::INDEPENDENT;
    let looks_deeper = |variances: &[VarianceFlags]| {
        let mut flags = variances.iter();
        flags.any(|v| v.intersects(VarianceFlags::ALLOWS_STRUCTURAL_FALLBACK))
            && variances.iter().any(is_used)
    };
    let mut pairs = a.iter().zip(b);
    a.len() == b.len()
        && pairs.all(|(a, b)| a == b || !is_used(a) && !is_used(b))
        && looks_deeper(a) == looks_deeper(b)
}

/// A property list with this many properties or more is a long list.
const LONG_LIST: usize = 16;

/// What `Checker::pair_properties` keeps of a long property list.
// PERF: a JSX element has some attributes, and its props type can have
// hundreds of optional properties. The walk then goes from the attributes to
// the properties, and not over all properties for each element.
pub(crate) struct LongList {
    /// A bit for each property that needs a look for every source: it is
    /// required, or Object or Function can have its name.
    asked: Box<[u64]>,
    /// The places of the properties, from 1 on, in an open hash table by
    /// their names. 0 is an empty slot.
    by_name: Box<[u16]>,
}

impl LongList {
    fn new(properties: Properties, augment_filter: &[u64; 4]) -> Self {
        let n = properties.len();
        let mut asked = vec![0; n.div_ceil(64)];
        let mut by_name = vec![0; (n + n / 3).next_power_of_two()];
        for (i, property) in properties.declared().enumerate() {
            let name = property.name();
            if is_required_property(property)
                || augment_filter_has(augment_filter, augment_filter_bits(&name))
            {
                asked[i / 64] |= 1 << (i % 64);
            }
            let mut slot = Self::first_slot(name);
            while by_name[slot & (by_name.len() - 1)] != 0 {
                slot += 1;
            }
            let slot = slot & (by_name.len() - 1);
            by_name[slot] = i as u16 + 1;
        }
        Self {
            asked: asked.into(),
            by_name: by_name.into(),
        }
    }

    fn first_slot(name: Name) -> usize {
        (name.id().wrapping_mul(0x9E37_79B1) >> 16) as usize
    }

    fn find(&self, properties: Properties, name: Name) -> Option<usize> {
        let mut slot = Self::first_slot(name);
        loop {
            let i = usize::from(self.by_name[slot & (self.by_name.len() - 1)]).checked_sub(1)?;
            if properties.declared_at(i).name() == name {
                return Some(i);
            }
            slot += 1;
        }
    }
}

/// The last parameter of a signature with a rest parameter. The list of
/// `/** @overload @param {...any} this */` is empty, and there Go stops.
pub(super) fn last_parameter(signature: SignatureId) -> SymbolId {
    let Some(&last) = signature.parameters().last() else {
        crate::core::go_panic("runtime error: index out of range [-1]".to_string());
    };
    last
}

/// Go `!(prop.Flags&Optional != 0 || prop.CheckFlags&CheckFlagsPartial != 0)`.
fn is_required_property(property: SymbolId) -> bool {
    !property.flags().intersects(SymbolFlags::OPTIONAL)
        && !property.check_flags().intersects(CheckFlags::PARTIAL)
}

impl Checker {
    // Go: checker/relater.go:931 findBestTypeForInvokable
    pub fn find_best_type_for_invokable(
        &mut self,
        source: TypeId,
        union_target: TypeId,
        kind: SignatureKind,
    ) -> TypeId {
        if !self.get_signatures_of_type(source, kind).is_empty() {
            for t in union_target.types() {
                if !self.get_signatures_of_type(t, kind).is_empty() {
                    return t;
                }
            }
        }
        TypeId::NIL
    }

    // Go: checker/relater.go:938 findMostOverlappyType
    pub fn find_most_overlappy_type(&mut self, source: TypeId, union_target: TypeId) -> TypeId {
        let mut best_match = TypeId::NIL;
        if !source
            .flags()
            .intersects(TypeFlags::PRIMITIVE | TypeFlags::INSTANTIABLE_PRIMITIVE)
        {
            let mut matching_count: i32 = 0;
            for target in union_target.types() {
                if !target
                    .flags()
                    .intersects(TypeFlags::PRIMITIVE | TypeFlags::INSTANTIABLE_PRIMITIVE)
                {
                    let source_index = self.get_index_type(source);
                    let target_index = self.get_index_type(target);
                    let overlap = self.get_intersection_type(&[source_index, target_index]);
                    if overlap.flags().intersects(TypeFlags::INDEX) {
                        // perfect overlap of keys
                        return target;
                    } else if self.is_unit_type(overlap)
                        || overlap.flags().intersects(TypeFlags::UNION)
                    {
                        // We only want to account for literal types otherwise.
                        // If we have a union of index types, it seems likely that we
                        // needed to elaborate between two generic mapped types anyway.
                        let mut length: i32 = 1;
                        if overlap.flags().intersects(TypeFlags::UNION) {
                            length = overlap
                                .types()
                                .iter()
                                .filter(|&&t| self.is_unit_type(t))
                                .count() as i32;
                        }
                        if length >= matching_count {
                            best_match = target;
                            matching_count = length;
                        }
                    }
                }
            }
        }
        best_match
    }

    // Go: checker/relater.go:967 findBestTypeForObjectLiteral
    pub fn find_best_type_for_object_literal(
        &mut self,
        source: TypeId,
        union_target: TypeId,
    ) -> TypeId {
        if source
            .object_flags()
            .intersects(ObjectFlags::OBJECT_LITERAL)
            && self.some_type(union_target, &mut |c: &mut Checker, t: TypeId| {
                c.is_array_like_type(t)
            })
        {
            for t in union_target.types() {
                if !self.is_array_like_type(t) {
                    return t;
                }
            }
        }
        TypeId::NIL
    }

    // Go: checker/relater.go:974 shouldReportUnmatchedPropertyError
    pub fn should_report_unmatched_property_error(
        &mut self,
        source: TypeId,
        target: TypeId,
    ) -> bool {
        let type_call_signatures =
            self.get_signatures_of_structured_type(source, SignatureKind::CALL);
        let type_construct_signatures =
            self.get_signatures_of_structured_type(source, SignatureKind::CONSTRUCT);
        let type_properties = self.get_properties_of_object_type(source);
        if (!type_call_signatures.is_empty() || !type_construct_signatures.is_empty())
            && type_properties.is_empty()
        {
            if (!self
                .get_signatures_of_type(target, SignatureKind::CALL)
                .is_empty()
                && !type_call_signatures.is_empty())
                || !self
                    .get_signatures_of_type(target, SignatureKind::CONSTRUCT)
                    .is_empty()
                    && !type_construct_signatures.is_empty()
            {
                // target has similar signature kinds to source, still focus on the unmatched property
                return true;
            }
            return false;
        }
        true
    }

    // Go: checker/relater.go:989 getUnmatchedProperty
    pub fn get_unmatched_property(
        &mut self,
        source: TypeId,
        target: TypeId,
        require_optional_properties: bool,
        match_discriminant_properties: bool,
    ) -> SymbolId {
        let unmatched = self.get_unmatched_properties_worker(
            source,
            target,
            require_optional_properties,
            match_discriminant_properties,
            None,
        );
        if unmatched.is_some() && self.is_type_only_star_export(target, unmatched) {
            return SymbolId::NIL;
        }
        unmatched
    }

    /// Go `getUnmatchedPropertiesWorker` ends its walk at the first property
    /// that `source` does not have, and returns what `target` finds for its
    /// name. A module finds nothing for a name of an `export type *`. So the
    /// result is nil there: no property is unmatched.
    pub fn is_type_only_star_export(&mut self, target: TypeId, property: SymbolId) -> bool {
        let module = target.symbol();
        module.is_some()
            && module.flags().intersects(SymbolFlags::VALUE_MODULE)
            && self.is_seen_as_type_only(module, property.name().into())
    }

    // Go: checker/relater.go:993 getUnmatchedProperties
    pub fn get_unmatched_properties(
        &mut self,
        source: TypeId,
        target: TypeId,
        require_optional_properties: bool,
        match_discriminant_properties: bool,
    ) -> Vec<SymbolId> {
        let mut props: Vec<SymbolId> = Vec::new();
        self.get_unmatched_properties_worker(
            source,
            target,
            require_optional_properties,
            match_discriminant_properties,
            Some(&mut props),
        );
        props
    }

    // PORT: Go `propsOut *[]*ast.Symbol` (nil or not) is `Option<&mut Vec<SymbolId>>`.
    // Go: checker/relater.go:999 getUnmatchedPropertiesWorker
    pub fn get_unmatched_properties_worker(
        &mut self,
        source: TypeId,
        target: TypeId,
        require_optional_properties: bool,
        match_discriminant_properties: bool,
        mut props_out: Option<&mut Vec<SymbolId>>,
    ) -> SymbolId {
        let seen = self.changes();
        let (target_props, is_same) = self.walked_properties(target);
        let mut next = 0;
        for (i, declared) in target_props.declared().enumerate() {
            if require_optional_properties || is_required_property(declared) {
                // TODO: remove this when we support static private identifier fields and find other solutions to get privateNamesAndStaticFields test to pass
                // PORT: Go tests this before the flags. Neither test has an
                // effect, and most properties of a JSX target are optional.
                if self.is_static_private_identifier_property(declared) {
                    continue;
                }
                let source_prop =
                    self.get_property_of_type_in_order(source, declared.name(), &mut next);
                if source_prop.is_some() && !match_discriminant_properties {
                    continue;
                }
                let target_prop = if is_same && self.changes() == seen {
                    self.property_at(target_props, i, declared)
                } else {
                    self.get_property_of_type(target, declared.name())
                };
                if source_prop.is_nil() {
                    match props_out.as_deref_mut() {
                        None => return target_prop,
                        Some(out) => out.push(target_prop),
                    }
                } else {
                    let target_type = self.get_type_of_symbol(target_prop);
                    if target_type.flags().intersects(TypeFlags::UNIT) {
                        let source_type = self.get_type_of_symbol(source_prop);
                        if !(source_type.flags().intersects(TypeFlags::ANY) || {
                            let a = self.get_regular_type_of_literal_type(source_type);
                            let b = self.get_regular_type_of_literal_type(target_type);
                            a == b
                        }) {
                            match props_out.as_deref_mut() {
                                None => return target_prop,
                                Some(out) => out.push(target_prop),
                            }
                        }
                    }
                }
            }
        }
        SymbolId::NIL
    }

    /// `lazy_properties_of_type(t)`. True when `get_property_of_type(t, ..)` finds
    /// the same properties by their names, as long as `changes` does not move.
    // PERF: Go looks each name up in `t` again. For a type parameter each lookup
    // begins with its base constraint. This finds the apparent type once.
    fn walked_properties(&mut self, t: TypeId) -> (Properties, bool) {
        let apparent = self.get_reduced_apparent_type(t);
        let has_layout = apparent
            .object_flags()
            .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE);
        let properties = if has_layout {
            self.lazy_properties_of_type(apparent)
        } else {
            // Go asks for the apparent type once more here. For a mapped type it
            // can be an array, and for `string & T` its `String` gets a `this` type.
            self.get_properties_of_type(apparent).into()
        };
        if t.flags().intersects(TypeFlags::OBJECT) {
            return (properties, true);
        }
        // A module finds nothing for a name of an `export type *`, and
        // `is_type_only_star_export` knows only `t`.
        let symbol = apparent.symbol();
        let is_same = !symbol.flags().intersects(SymbolFlags::VALUE_MODULE)
            && self.get_reduced_apparent_type(apparent) == apparent;
        (properties, is_same)
    }

    /// The walk of Go `getUnmatchedProperty` for `properties_related_to`.
    /// Returns the unmatched property, or puts into `pairs` the properties of
    /// `target` that the last loop there reads (the arguments of
    /// `property_at`), each with the property of `source`. A nil property of
    /// `source` is one that Go looks up only in the last loop.
    // PERF: Go looks a required property up in both loops.
    pub fn pair_properties(
        &mut self,
        source: TypeId,
        target: TypeId,
        target_props: Properties,
        require_optional_properties: bool,
        pairs: &mut SmallVec<[(u32, SymbolId, SymbolId); 16]>,
    ) -> SymbolId {
        let mut next = 0;
        let mut pair = |c: &mut Checker, i: usize, target_prop: SymbolId| {
            let mut source_prop = SymbolId::NIL;
            // TODO: remove the last test when we support static private identifier fields and find other solutions to get privateNamesAndStaticFields test to pass
            if (require_optional_properties || is_required_property(target_prop))
                && !c.is_static_private_identifier_property(target_prop)
            {
                source_prop =
                    c.get_property_of_type_in_order(source, target_prop.name(), &mut next);
                if source_prop.is_nil() {
                    // The walk ends here, so it makes one lookup by name at most.
                    return if target.flags().intersects(TypeFlags::OBJECT) {
                        c.property_at(target_props, i, target_prop)
                    } else {
                        c.get_property_of_type(target, target_prop.name())
                    };
                }
            }
            pairs.push((i as u32, target_prop, source_prop));
            SymbolId::NIL
        };
        let places = if require_optional_properties || target_props.len() < LONG_LIST {
            None
        } else {
            self.places_to_pair(source, target_props)
        };
        if let Some(places) = places {
            for i in places {
                let unmatched = pair(self, i as usize, target_props.declared_at(i as usize));
                if unmatched.is_some() {
                    return unmatched;
                }
            }
        } else {
            for (i, target_prop) in target_props.declared().enumerate() {
                let unmatched = pair(self, i, target_prop);
                if unmatched.is_some() {
                    return unmatched;
                }
            }
        }
        SymbolId::NIL
    }

    /// The properties of a long list that are required or that
    /// `get_property_of_type` can find in `source`. None when a lookup that
    /// finds nothing can change the state of the checker.
    fn places_to_pair(
        &mut self,
        source: TypeId,
        target_props: Properties,
    ) -> Option<SmallVec<[u32; 32]>> {
        let members = source.known_members();
        if !source.flags().intersects(TypeFlags::OBJECT)
            || members.is_nil()
            || source.object_flags().intersects(ObjectFlags::MAPPED)
            || self.members_in_progress != 0
            || target_props.len() >= usize::from(u16::MAX)
            || members.layout_members().len() >= target_props.len()
        {
            return None;
        }
        let filter = self.augment_filters.all?;
        let list = self
            .long_lists
            .entry(target_props.id())
            .or_insert_with(|| LongList::new(target_props, &filter));
        let mut asked: SmallVec<[u64; 8]> = SmallVec::from_slice(&list.asked);
        for (name, _) in members.layout_members() {
            if let Some(i) = list.find(target_props, name) {
                asked[i / 64] |= 1 << (i % 64);
            }
        }
        let mut places = SmallVec::new();
        for (word, mut bits) in asked.into_iter().enumerate() {
            while bits != 0 {
                places.push(word as u32 * 64 + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
        Some(places)
    }

    // PORT: Go package function; it makes a list, so it is a `Checker` method.
    // Go `collections.Set[string]` is `FxHashSet<Name>`.
    // Go: checker/relater.go:1032 excludeProperties
    pub fn exclude_properties(
        &self,
        properties: List<SymbolId>,
        excluded_properties: &FxHashSet<Name>,
    ) -> List<SymbolId> {
        if excluded_properties.is_empty() || properties.is_empty() {
            return properties;
        }
        let mut reduced: Vec<SymbolId> = Vec::new();
        let mut excluded = false;
        for (i, &prop) in properties.iter().enumerate() {
            if !excluded_properties.contains(&prop.name()) {
                if excluded {
                    reduced.push(prop);
                }
            } else if !excluded {
                reduced = properties[..i].to_vec();
                excluded = true;
            }
        }
        if excluded {
            return self.list(&reduced);
        }
        properties
    }
}

// PORT: Go interface `Discriminator`. The Go implementations hold a
// `*Checker`; here the checker is passed to `matches` instead. Go `int`
// indexes are `i32`.
// Go: checker/relater.go:1223 Discriminator
pub trait Discriminator {
    /// Number of discriminant properties
    fn len(&self) -> i32;
    /// Property name of index-th discriminator
    // PERF (jsxname1): a `Name`, not a `String` copy of its text, so the
    // property lookups compare name ids.
    fn name(&self, c: &Checker, index: i32) -> Name;
    /// True if index-th discriminator matches the given type
    fn matches(&mut self, c: &mut Checker, index: i32, t: TypeId) -> bool;
    /// Called when index-th discriminator matched each object constituent
    /// that has the property.
    fn set_matches_all(&mut self, _index: i32) {}
}

// PORT: Go `TypeDiscriminator{c, props, isRelatedTo}`. The `c` field is
// dropped (the checker is passed to each method). `isRelatedTo` is the
// borrowed Go func param.
// Go: checker/relater.go:1054 TypeDiscriminator
pub struct TypeDiscriminator<'a> {
    pub props: Vec<SymbolId>,
    pub is_related_to: &'a mut dyn FnMut(&mut Checker, TypeId, TypeId) -> Ternary,
}

impl<'a> Discriminator for TypeDiscriminator<'a> {
    // Go: checker/relater.go:1060 TypeDiscriminator.len
    fn len(&self) -> i32 {
        self.props.len() as i32
    }

    // Go: checker/relater.go:1064 TypeDiscriminator.name
    fn name(&self, c: &Checker, index: i32) -> Name {
        self.props[index as usize].name()
    }

    // Go: checker/relater.go:1068 TypeDiscriminator.matches
    fn matches(&mut self, c: &mut Checker, index: i32, t: TypeId) -> bool {
        let prop_type = c.get_type_of_symbol(self.props[index as usize]);
        for s in prop_type.distributed() {
            if (self.is_related_to)(c, s, t) != Ternary::FALSE {
                return true;
            }
        }
        false
    }
}

impl Checker {
    // Keep this up-to-date with the same logic within `getApparentTypeOfContextualType`, since they should behave similarly
    // Go: checker/relater.go:1079 findMatchingDiscriminantType
    pub fn find_matching_discriminant_type(
        &mut self,
        source: TypeId,
        target: TypeId,
        is_related_to: &mut dyn FnMut(&mut Checker, TypeId, TypeId) -> Ternary,
    ) -> TypeId {
        if target.flags().intersects(TypeFlags::UNION)
            && source
                .flags()
                .intersects(TypeFlags::INTERSECTION | TypeFlags::OBJECT)
        {
            let m = self.get_matching_union_constituent_for_type(target, source);
            if m.is_some() {
                return m;
            }
            let source_properties = self.get_properties_of_type(source);
            let discriminant_properties =
                self.find_discriminant_properties(&source_properties, target);
            if !discriminant_properties.is_empty() {
                let mut discriminator = TypeDiscriminator {
                    props: discriminant_properties,
                    is_related_to,
                };
                let discriminated =
                    self.discriminate_type_by_discriminable_items(target, &mut discriminator);
                if discriminated != target {
                    return discriminated;
                }
            }
        }
        TypeId::NIL
    }

    // Go: checker/relater.go:1094 findDiscriminantProperties
    pub fn find_discriminant_properties(
        &mut self,
        source_properties: &[SymbolId],
        target: TypeId,
    ) -> Vec<SymbolId> {
        let mut result: Vec<SymbolId> = Vec::new();
        for &source_property in source_properties {
            if self.is_discriminant_property(target, source_property.name()) {
                result.push(source_property);
            }
        }
        result
    }

    // Go: checker/relater.go:1104 isDiscriminantProperty
    // PORT: `name` is a `&str` or a `&Name` (`TableKey`).
    pub fn is_discriminant_property<'a>(
        &mut self,
        t: TypeId,
        name: impl Into<TableKey<'a>>,
    ) -> bool {
        self.is_discriminant_property_key(t, name.into())
    }

    /// `is_discriminant_property` by `TableKey`.
    // PERF: a caller that holds the `Name` passes it, so the union property
    // lookups in each constituent compare name ids, not texts.
    pub fn is_discriminant_property_key(&mut self, t: TypeId, name: TableKey<'_>) -> bool {
        if t.is_some() && t.flags().intersects(TypeFlags::UNION) {
            let prop = self.get_union_or_intersection_property_key(
                t, name, false, /*skipObjectFunctionPropertyAugment*/
            );
            if prop.is_some()
                && prop
                    .check_flags()
                    .intersects(CheckFlags::SYNTHETIC_PROPERTY)
            {
                let slot = Discriminant(prop);
                let mut known = self.get(slot);
                if known == CheckFlags::NONE {
                    known = CheckFlags::IS_DISCRIMINANT_COMPUTED;
                    if prop
                        .check_flags()
                        .contains(CheckFlags::NON_UNIFORM_AND_LITERAL)
                    {
                        let frame = self.begin();
                        self.set_unfinished_cycle(slot, known);
                        self.open_part();
                        let prop_type = self.get_type_of_symbol(prop);
                        if !self.is_generic_type(prop_type) {
                            known |= CheckFlags::IS_DISCRIMINANT;
                        }
                        known = self.settle_part(frame, slot, known);
                    } else {
                        known = self.set_final(slot, known);
                    }
                }
                return known.intersects(CheckFlags::IS_DISCRIMINANT);
            }
        }
        false
    }

    /// The `discriminantMembers` of an object literal or JSX attributes with
    /// the contextual type `t`, a union: its optional discriminant properties,
    /// without those for which `skip` is true and those that would exclude no
    /// constituent. `properties` are those of `t`: Go makes all of them for
    /// JSX attributes, and none for an object literal.
    // PERF: a JSX element type has hundreds of optional properties, and Go
    // looks up each name in `t` again. In a union that is its own reduced
    // type the answer is the property itself, and its flags mostly say that
    // it is no discriminant, or that each constituent accepts `undefined`:
    // then its absence excludes no constituent.
    pub fn get_optional_discriminants(
        &mut self,
        t: TypeId,
        properties: Properties,
        skip: impl Fn(Name) -> bool,
    ) -> Vec<SymbolId> {
        let is_reduced = self.get_reduced_type(t) == t;
        let mut result = Vec::new();
        for s in properties.declared() {
            let flags = s.check_flags();
            let has_no_effect = !flags.intersects(CheckFlags::SYNTHETIC_PROPERTY)
                || flags.intersects(CheckFlags::ACCEPTS_UNDEFINED)
                || flags & (CheckFlags::IS_DISCRIMINANT_COMPUTED | CheckFlags::IS_DISCRIMINANT)
                    == CheckFlags::IS_DISCRIMINANT_COMPUTED;
            if s.flags().intersects(SymbolFlags::OPTIONAL)
                && !(is_reduced && has_no_effect)
                && !skip(s.name())
                && self.is_discriminant_property_key(t, TableKey::Name(s.name()))
            {
                result.push(s);
            }
        }
        result
    }

    // Go: checker/relater.go:1120 getMatchingUnionConstituentForType
    pub fn get_matching_union_constituent_for_type(
        &mut self,
        union_type: TypeId,
        t: TypeId,
    ) -> TypeId {
        let key_property_name = self.get_key_property_name(union_type);
        if key_property_name.is_empty() {
            return TypeId::NIL;
        }
        let prop_type = self.get_type_of_property_of_type(t, &key_property_name);
        if prop_type.is_nil() {
            return TypeId::NIL;
        }
        self.get_constituent_type_for_key_type(union_type, prop_type)
    }

    // Return the name of a discriminant property for which it was possible and feasible to construct a map of
    // constituent types keyed by the literal types of the property by that name in each constituent type. Return
    // an empty string if no such discriminant property exists.
    // Go: checker/relater.go:1135 getKeyPropertyName
    pub fn get_key_property_name(&mut self, t: TypeId) -> Name {
        let slot = t.as_union_type().key_property();
        let known = self.get(slot);
        if known.is_some() {
            return known.name();
        }
        if !self.can_have_key_property(t) {
            return self.set_final(slot, KeyProperty::NONE).name();
        }
        let frame = self.begin_fact(slot);
        let property = self.compute_key_property_name_and_map(t);
        self.finish(frame, slot, property).name()
    }

    /// Has the union `t` enough objects for `get_key_property_name`? Most have
    /// not, and this needs no type of a property.
    fn can_have_key_property(&self, t: TypeId) -> bool {
        let types = t.types();
        let is_object = |&&t: &&TypeId| self.is_object_or_instantiable_non_primitive(t);
        types.len() >= 10
            && !t.object_flags().intersects(ObjectFlags::PRIMITIVE_UNION)
            && types.iter().filter(is_object).count() >= 10
    }

    // Given a union type for which getKeyPropertyName returned a non-empty string, return the constituent
    // that corresponds to the given key type for that property name.
    // Go: checker/relater.go:1148 getConstituentTypeForKeyType
    pub fn get_constituent_type_for_key_type(&mut self, t: TypeId, key_type: TypeId) -> TypeId {
        let key = self.get_regular_type_of_literal_type(key_type);
        let constituents = self.get(t.key_property()).constituents();
        let at = constituents.partition_point(|&pair| pair >> 32 < u64::from(key.bits()));
        match constituents.get(at) {
            Some(&pair) if pair >> 32 == u64::from(key.bits()) => {
                let result = TypeId::of(pair as u32);
                if result == self.unknown_type {
                    TypeId::NIL
                } else {
                    result
                }
            }
            _ => TypeId::NIL,
        }
    }

    // Go: checker/relater.go:1156 computeKeyPropertyNameAndMap
    pub fn compute_key_property_name_and_map(&mut self, t: TypeId) -> KeyProperty {
        let types = t.types();
        let name = self.get_key_property_candidate_name(&types);
        if name.is_empty() {
            return KeyProperty::NONE;
        }
        let Some(map) = self.map_types_by_key_property(&types, name) else {
            return KeyProperty::NONE;
        };
        let mut constituents: Vec<u64> = (map.iter())
            .map(|(key, t)| u64::from(key.bits()) << 32 | u64::from(t.bits()))
            .collect();
        constituents.sort_unstable();
        let property = KeyProperty::alloc(&self.heap);
        property.set_name(name);
        property.set_constituents(self.list(&constituents));
        property
    }

    // PORT: Go package function; reads type data, so it is a `Checker` method.
    // Go: checker/relater.go:1172 isObjectOrInstantiableNonPrimitive
    pub fn is_object_or_instantiable_non_primitive(&self, t: TypeId) -> bool {
        t.flags()
            .intersects(TypeFlags::OBJECT | TypeFlags::INSTANTIABLE_NON_PRIMITIVE)
    }

    // Go: checker/relater.go:1176 getKeyPropertyCandidateName
    pub fn get_key_property_candidate_name(&mut self, types: &[TypeId]) -> Name {
        for &t in types {
            if t.flags()
                .intersects(TypeFlags::OBJECT | TypeFlags::INSTANTIABLE_NON_PRIMITIVE)
            {
                for p in self.get_properties_of_type(t) {
                    let p_type = self.get_type_of_symbol(p);
                    if self.is_unit_type(p_type) {
                        return p.name();
                    }
                }
            }
        }
        Name::EMPTY
    }

    // Given a set of constituent types and a property name, create and return a map keyed by the literal
    // types of the property by that name in each constituent type. No map is returned if some key property
    // has a non-literal type or if less than 10 or less than 50% of the constituents have a unique key.
    // Entries with duplicate keys have unknownType as the value.
    // Go: checker/relater.go:1193 mapTypesByKeyProperty
    pub fn map_types_by_key_property(
        &mut self,
        types: &[TypeId],
        key_property_name: Name,
    ) -> Option<HMap<TypeId, TypeId>> {
        let mut types_by_key: HMap<TypeId, TypeId> = HMap::new();
        let mut count: usize = 0;
        for &t in types {
            if t.flags().intersects(
                TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE_NON_PRIMITIVE,
            ) {
                let discriminant = self.get_type_of_property_of_type(t, key_property_name);
                if discriminant.is_nil() || !self.is_literal_type(discriminant) {
                    return None;
                }
                let mut duplicate = false;
                for d in discriminant.distributed() {
                    let key = self.get_regular_type_of_literal_type(d);
                    let existing = types_by_key.at(key);
                    if existing.is_nil() {
                        types_by_key.insert(key, t);
                    } else if existing != self.unknown_type {
                        types_by_key.insert(key, self.unknown_type);
                        duplicate = true;
                    }
                }
                if !duplicate {
                    count += 1;
                }
            }
        }
        if count >= 10 && count * 2 >= types.len() {
            return Some(types_by_key);
        }
        None
    }

    // Go: checker/relater.go:1229 discriminateTypeByDiscriminableItems
    pub fn discriminate_type_by_discriminable_items(
        &mut self,
        target: TypeId,
        discriminator: &mut dyn Discriminator,
    ) -> TypeId {
        let types = target.types();
        let reads = self.unfinished_reads();
        let mut include: SmallVec<[Ternary; 16]> = smallvec![Ternary::FALSE; types.len()];
        for (i, &t) in types.iter().enumerate() {
            if !t.flags().intersects(TypeFlags::PRIMITIVE) && {
                let reduced = self.get_reduced_type(t);
                !reduced.flags().intersects(TypeFlags::NEVER)
            } {
                include[i] = Ternary::TRUE;
            }
        }
        let mut is_narrowed = false;
        for n in 0..discriminator.len() {
            // If the remaining target types include at least one with a matching discriminant, eliminate those that
            // have non-matching discriminants. This ensures that we ignore erroneous discriminators and gradually
            // refine the target set without eliminating every constituent (which would lead to `never`).
            let mut matched = false;
            let mut mismatched = false;
            // PERF (jsxname1): Go reads `discriminator.name(n)` for each
            // constituent. The name does not change in this loop, so it is
            // read once.
            let name = discriminator.name(self, n);
            for i in 0..types.len() {
                if include[i] != Ternary::FALSE {
                    let target_type =
                        self.get_type_of_property_or_index_signature_of_type(types[i], &name);
                    if target_type.is_some() {
                        if discriminator.matches(self, n, target_type) {
                            matched = true;
                        } else {
                            include[i] = Ternary::MAYBE;
                            mismatched = true;
                        }
                    }
                }
            }
            if !mismatched {
                // A type that is being resolved can be another type later.
                if !is_narrowed
                    && self.type_resolutions.is_empty()
                    && reads == self.unfinished_reads()
                {
                    discriminator.set_matches_all(n);
                }
                continue;
            }
            is_narrowed |= matched;
            // Turn each Ternary.Maybe into Ternary.False if there was a match. Otherwise, revert to Ternary.True.
            for i in 0..types.len() {
                if include[i] == Ternary::MAYBE {
                    if matched {
                        include[i] = Ternary::FALSE;
                    } else {
                        include[i] = Ternary::TRUE;
                    }
                }
            }
        }
        if include.contains(&Ternary::FALSE) {
            let mut filtered_types: Vec<TypeId> = Vec::new();
            for (i, &t) in types.iter().enumerate() {
                if include[i] == Ternary::TRUE {
                    filtered_types.push(t);
                }
            }
            let filtered = self.get_union_type_ex(
                &filtered_types,
                UnionReduction::NONE,
                TypeAliasId::NIL,
                TypeId::NIL,
            );
            if !filtered.flags().intersects(TypeFlags::NEVER) {
                return filtered;
            }
        }
        target
    }

    // Go: checker/relater.go:1280 filterPrimitivesIfContainsNonPrimitive
    pub fn filter_primitives_if_contains_non_primitive(&mut self, union_type: TypeId) -> TypeId {
        if self.maybe_type_of_kind(union_type, TypeFlags::NON_PRIMITIVE) {
            let result = self.filter_type(union_type, &mut |c: &mut Checker, t: TypeId| {
                c.is_non_primitive_type(t)
            });
            if !result.flags().intersects(TypeFlags::NEVER) {
                return result;
            }
        }
        union_type
    }

    // PORT: Go package function; reads type data, so it is a `Checker` method.
    // Go: checker/relater.go:1290 isNonPrimitiveType
    pub fn is_non_primitive_type(&self, t: TypeId) -> bool {
        !t.flags().intersects(TypeFlags::PRIMITIVE)
    }

    // Go: checker/relater.go:1294 getTypeNamesForErrorDisplay
    pub fn get_type_names_for_error_display(
        &mut self,
        left: TypeId,
        right: TypeId,
    ) -> (String, String) {
        let mut left_str: String;
        let left_symbol = left.symbol();
        if self.symbol_value_declaration_is_context_sensitive(left_symbol) {
            let decl = left_symbol.value_declaration();
            left_str = self.type_to_string_enclosing(left, decl);
        } else {
            left_str = self.type_to_string_exported(left);
        }
        let mut right_str: String;
        let right_symbol = right.symbol();
        if self.symbol_value_declaration_is_context_sensitive(right_symbol) {
            let decl = right_symbol.value_declaration();
            right_str = self.type_to_string_enclosing(right, decl);
        } else {
            right_str = self.type_to_string_exported(right);
        }
        if left_str == right_str {
            left_str = self.get_type_name_for_error_display(left);
            right_str = self.get_type_name_for_error_display(right);
        }
        (left_str, right_str)
    }

    // Go: checker/relater.go:1314 getTypeNameForErrorDisplay
    pub fn get_type_name_for_error_display(&mut self, t: TypeId) -> String {
        self.type_to_string_ex(
            t,
            Node::NIL, /*enclosingDeclaration*/
            TypeFormatFlags::USE_FULLY_QUALIFIED_TYPE,
            None,
        )
    }

    // Go: checker/relater.go:1318 symbolValueDeclarationIsContextSensitive
    pub fn symbol_value_declaration_is_context_sensitive(&mut self, symbol: SymbolId) -> bool {
        if symbol.is_nil() {
            return false;
        }
        let value_declaration = symbol.value_declaration();
        value_declaration.is_some()
            && is_expression(value_declaration)
            && !self.is_context_sensitive(value_declaration)
    }

    // Go: checker/relater.go:1322 typeCouldHaveTopLevelSingletonTypes
    pub fn type_could_have_top_level_singleton_types(&mut self, t: TypeId) -> bool {
        // Okay, yes, 'boolean' is a union of 'true | false', but that's not useful
        // in error reporting scenarios. If you need to use this function but that detail matters,
        // feel free to add a flag.
        if t.flags().intersects(TypeFlags::BOOLEAN) {
            return false;
        }
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            for s in t.types() {
                if self.type_could_have_top_level_singleton_types(s) {
                    return true;
                }
            }
            return false;
        }
        if t.flags().intersects(TypeFlags::INSTANTIABLE) {
            let constraint = self.get_constraint_of_type(t);
            if constraint.is_some() && constraint != t {
                return self.type_could_have_top_level_singleton_types(constraint);
            }
        }
        self.is_unit_type(t)
            || t.flags().intersects(TypeFlags::TEMPLATE_LITERAL)
            || t.flags().intersects(TypeFlags::STRING_MAPPING)
    }

    // Go: checker/relater.go:1341 getVariances
    pub fn get_variances(&mut self, t: TypeId) -> List<VarianceFlags> {
        // Arrays and tuples are known to be covariant, no need to spend time computing this.
        if t == self.global_array_type
            || t == self.global_readonly_array_type
            || t.object_flags().intersects(ObjectFlags::TUPLE)
        {
            return self.array_variances;
        }
        self.get_variances_worker(t.symbol(), &t.as_interface_type().type_parameters())
    }

    // Go: checker/relater.go:1349 getAliasVariances
    pub fn get_alias_variances(&mut self, symbol: SymbolId) -> List<VarianceFlags> {
        let type_parameters = self.get(self.find_type_alias_links(symbol).type_parameters());
        self.get_variances_worker(symbol, &type_parameters)
    }

    // Return an array containing the variance of each type parameter. The variance is effectively
    // a digest of the type comparisons that occur for each type argument when instantiations of the
    // generic type are structurally compared. We infer the variance information by comparing
    // instantiations of the generic type for type arguments with known relations. The function
    // returns an empty slice when invoked recursively for the given generic type.
    // Go: checker/relater.go:1358 getVariancesWorker
    pub fn get_variances_worker(
        &mut self,
        symbol: SymbolId,
        type_parameters: &[TypeId],
    ) -> List<VarianceFlags> {
        let slot = self.variance_links(symbol).variances();
        if self.get(slot).is_nil() && !self.begin_variances(symbol) {
            // No `begin_fact`: a circular computation that starts again is no
            // part of this one. Its value is the first one, and it stays.
            let mut frame = self.begin();
            let start = self.now();
            let mut computed = None;
            let mut closed = Vec::new();
            let group_start = self.variance_group.len();
            let answers_start = self.open_variances.answers.len();
            let marker_answers_start = self.open_variances.marker_answers.len();
            let table_reads = self.open_variances.table_reads;
            let markers = self.open_variances.markers.len();
            // Go defers the end of the event to the function return and adds
            // the final variances to its args first (see the end of this block).
            let mut trace = self.tracer.map(|tr| {
                let id = self.get_declared_type_of_symbol(symbol);
                tr.push(
                    crate::tracing::Phase::CheckTypes,
                    "getVariancesWorker",
                    vec![("arity", type_parameters.len().into()), ("id", id.into())],
                    true,
                )
            });
            if let Some(stack_index) = self.get_variance_stack_index(symbol) {
                self.sees_unfinished(self.variance_stack[stack_index].time);
                if self.has_frames() {
                    let circle = self.variance_stack[stack_index..].iter();
                    (self.open_variances.circles).extend(circle.map(|entry| entry.symbol));
                }
                // We've detected a circularity. Since we may compute different variances depending on where
                // we enter a circularity, we find the generic type with the "smallest" symbol in the circular
                // region of the variance stack and restart the computation from there if necessary. This
                // ensures stable results for circular generic types.
                let mut min_index = stack_index;
                for i in stack_index + 1..self.variance_stack.len() {
                    if self.open_variances.again.contains(&i) {
                        continue;
                    }
                    let (s, min) = (
                        self.variance_stack[i].symbol,
                        self.variance_stack[min_index].symbol,
                    );
                    if self.compare_symbols(s, min) < 0 {
                        min_index = i;
                    }
                }
                if min_index > stack_index {
                    let entry = self.variance_stack[min_index].clone();
                    let save_variance_start = self.variance_start;
                    self.variance_start = self.variance_stack.len();
                    let save_variance_group = std::mem::take(&mut self.variance_group);
                    self.get_variances_worker(entry.symbol, &entry.type_parameters);
                    self.variance_start = save_variance_start;
                    let group = std::mem::replace(&mut self.variance_group, save_variance_group);
                    if self.is_guess() || !self.open_variances.again.is_empty() {
                        for it in &group {
                            let slot = self.find_variance_links(it.symbol).variances();
                            self.open_variances
                                .restarts
                                .push((it.symbol, self.get(slot)));
                        }
                    }
                    self.variance_group.extend(group);
                }
                // Store an empty slice to mark that we can't compute variances for this type. We treat type
                // parameters as co-variant in this case.
                if self.get(slot).is_nil() {
                    let _ = self.set(slot, self.list_non_nil(&[]));
                }
            } else {
                let order = Some(OrderTest::OfJob).filter(|_| !self.open_variances.settles_each);
                let order = self.open_variances.with_order.or(order);
                let is_done = |c: &Self| !c.get(slot).is_empty();
                let variances = self.compute_variances(symbol, type_parameters, order, is_done);
                // Store the results unless a restarted computation has already stored them.
                if self.get(slot).is_empty() {
                    computed = Some(self.list_non_nil(&variances));
                }
            }
            if self.has_frames() {
                self.variance_group.push(VarianceStackEntry {
                    time: FINAL,
                    symbol,
                    type_parameters: type_parameters.to_vec(),
                });
                let low = self.low();
                if low == 0
                    && self.variance_group.len() > LARGEST_PRIVATE_GROUP
                    && self.open_variances.test == VarianceTest::None
                {
                    self.reach_limit();
                }
                let is_last = self.variance_stack.is_empty();
                if low == 0 && is_last && self.open_variances.questions.iter().any(|it| it.is_open)
                {
                    return self.settle_each_variance(frame, symbol, type_parameters);
                }
                // They depend on no variances outside of this computation.
                if low != 0
                    && low != FINAL
                    && self.variance_stack.last().is_none_or(|it| it.time < low)
                {
                    if let Some(variances) = computed {
                        let _ = self.set(slot, variances);
                    }
                    let group = self.variance_group.split_off(group_start);
                    closed.clone_from(&group);
                    let answers = self.open_variances.answers.split_off(answers_start);
                    let has_changed =
                        self.change_answers(&group, &answers) || self.restarts_differ(&group);
                    let about_markers =
                        (self.open_variances.marker_answers).split_off(marker_answers_start);
                    let reads_table =
                        std::mem::replace(&mut self.open_variances.table_reads, table_reads)
                            != table_reads;
                    let is_settled = !has_changed && about_markers.is_empty() && !reads_table;
                    if self.open_variances.test != VarianceTest::None {
                        self.never_final();
                    } else if let Some((group, has_question, is_mixed)) =
                        self.group_of_variances(symbol, group, is_settled)
                    {
                        let settled = self.settle_variances(
                            frame,
                            symbol,
                            &group,
                            is_mixed,
                            has_question,
                            has_changed,
                            about_markers,
                        );
                        frame = match settled {
                            Settled::Done(frame) => frame,
                            Settled::Inner(frame) => {
                                self.open_variances.answers.extend(answers);
                                frame
                            }
                            Settled::Again(frame) => {
                                return self.settle_each_variance(frame, symbol, type_parameters);
                            }
                        };
                        computed = Some(self.get(slot));
                        if low < start {
                            self.depends_on(low);
                        }
                    }
                }
                // A test takes its own back (`try_variances`).
                if is_last && self.open_variances.test == VarianceTest::None {
                    self.variance_group.clear();
                    self.open_variances.questions.clear();
                    self.open_variances.answers.clear();
                    self.open_variances.marker_answers.clear();
                    self.open_variances.read_rows.clear();
                }
            }
            if let Some(variances) = computed {
                if self.has_frames() {
                    let asked = self.asked_since(start);
                    self.set_asks(symbol, &asked);
                }
                let _ = self.finish(frame, slot, variances);
                if self.runs_proof() {
                    let mut tested = self.open_variances.tested.iter();
                    if !tested.any(|it| it.0 == symbol && say_the_same(&it.1, &variances)) {
                        self.open_variances.tested.push((symbol, variances));
                    }
                }
            } else {
                self.end(frame);
            }
            if self.variance_stack.is_empty() && self.open_variances.test == VarianceTest::None {
                self.note_circles();
            }
            if slot.ready().is_some() {
                self.open_variances.markers.truncate(markers);
            } else if !self.variance_stack.is_empty() {
                // They depend on a comparison that has asked for them. Go keeps
                // them, so they are a part of the circle outside.
                self.variance_group.extend(closed);
            }
            if let Some(args) = trace.as_mut().and_then(crate::tracing::Pop::args_mut) {
                let variances = self.get(slot);
                let formatted: Vec<String> = variances.iter().map(ToString::to_string).collect();
                args.push(("variances", formatted.into()));
            }
            drop(trace);
            self.end_variances(symbol);
        }
        let variances = self.get(slot);
        if variances.is_empty() {
            // The marker of an open computation.
            lazy::touch();
            if self.has_frames() {
                self.sees_open_variances(symbol);
            }
        } else if self.has_frames() {
            self.sees_variances(symbol);
        }
        variances
    }

    /// This job asks for the variances of `symbol`, and they are known.
    fn sees_variances(&mut self, symbol: SymbolId) {
        let links = self.find_variance_links(symbol);
        // One look for all, because another thread can publish the group now. Its
        // notes are public then (`published` waits for them), and before that the
        // ones of this job count.
        let is_public = !links.variances().published().is_nil();
        if is_public && self.has_begun_before(symbol) {
            self.lose_mixed_group();
            return;
        }
        if !is_public {
            self.tests_outside(symbol);
        }
        self.note_ask(symbol, self.now());
        let first = if is_public {
            self.note_table(symbol);
            links.first().published()
        } else {
            self.get_unshared(links.first())
        };
        if first.is_some() {
            let same_as_first = links.same_as_first();
            let known = if first == symbol {
                ALL_KNOWN
            } else if is_public {
                same_as_first.published()
            } else {
                self.get_unshared(same_as_first)
            };
            self.sees_variances_after(symbol, first, known);
        }
        let mut in_circles = links.in_circles().published();
        if in_circles.is_nil() && !is_public {
            in_circles = self.get_unshared(links.in_circles());
        }
        let variances = self.get(links.variances());
        if in_circles.is_some() && !variances.is_empty() {
            let mut others = in_circles.chunks(variances.len());
            let is_test = self.open_variances.test != VarianceTest::None;
            if !is_test && !others.all(|other| say_the_same(other, &variances)) {
                self.first_decides();
            }
        }
    }

    /// The variances of a circle of types can depend on the type of it that is
    /// asked first. When they go out, `settle_variances` has tested that. When
    /// they stay in this job, nobody has. So the job notes them, and when another
    /// job has other ones, the first file of each checker of Go decides.
    ///
    /// Go starts the circle again at its smallest type. When it had compared the
    /// marker types of that one before, it found the result and did not add what
    /// the comparison says about the variances (react-hook-form: a file that asks
    /// for `UseFormReturn` before `Control`). Since ts#65030 it adds that.
    fn note_circles(&mut self) {
        let mut seen = FxHashSet::default();
        for symbol in std::mem::take(&mut self.open_variances.circles) {
            let slot = self.find_variance_links(symbol).variances();
            if seen.insert(symbol) && slot.published().is_nil() && !self.get(slot).is_nil() {
                self.note_variances(symbol);
            }
        }
        for (symbol, variances) in std::mem::take(&mut self.open_variances.restarts) {
            let slot = self.find_variance_links(symbol).variances();
            let found = self.get(slot);
            if slot.published().is_nil() && !found.is_nil() && !say_the_same(&variances, &found) {
                self.first_decides();
            }
        }
        self.open_variances.settled.clear();
    }

    /// This job uses the variances of `symbol`, and they can depend on the order.
    fn note_variances(&self, symbol: SymbolId) {
        let variances = self.get(self.find_variance_links(symbol).variances());
        let bits: SmallVec<[_; 8]> = variances.iter().map(|it| it.bits()).collect();
        self.note_first((symbol, "variances"), bits);
    }

    /// `get_variances_worker` again, and each comparison says itself if the
    /// order of the types matters. `frame` has made the variances before. This is
    /// the end of the first computation.
    #[cold]
    fn settle_each_variance(
        &mut self,
        frame: Frame,
        symbol: SymbolId,
        type_parameters: &[TypeId],
    ) -> List<VarianceFlags> {
        self.forget(frame);
        let outer = std::mem::replace(&mut self.open_variances.settles_each, true);
        let variances = self.get_variances_worker(symbol, type_parameters);
        self.open_variances.settles_each = outer;
        self.end_variances(symbol);
        variances
    }

    /// The part of `get_variances_worker` that compares. It stops early when
    /// `is_done`.
    fn compute_variances(
        &mut self,
        symbol: SymbolId,
        type_parameters: &[TypeId],
        order: Option<OrderTest>,
        is_done: impl Fn(&Self) -> bool,
    ) -> Vec<VarianceFlags> {
        let save_resolution_start = self.resolution_start;
        if self.variance_stack.len() == self.variance_start {
            self.resolution_start = self.type_resolutions.len() as i32;
        }
        self.variance_stack.push(VarianceStackEntry {
            time: self.now(),
            symbol,
            type_parameters: type_parameters.to_vec(),
        });
        let mut variances: Vec<VarianceFlags> =
            vec![VarianceFlags::default(); type_parameters.len()];
        for (i, &tp) in type_parameters.iter().enumerate() {
            let modifiers = self.get_type_parameter_modifiers(tp);
            let mut variance: VarianceFlags;
            if modifiers.intersects(ModifierFlags::OUT) {
                if modifiers.intersects(ModifierFlags::IN) {
                    variance = VarianceFlags::INVARIANT;
                } else {
                    variance = VarianceFlags::COVARIANT;
                }
            } else if modifiers.intersects(ModifierFlags::IN) {
                variance = VarianceFlags::CONTRAVARIANT;
            } else {
                let save_reliability_flags = self.reliability_flags;
                self.reliability_flags = RelationComparisonResult::NONE;
                // We first compare instantiations where the type parameter is replaced with
                // marker types that have a known subtype relationship. From this we can infer
                // invariance, covariance, contravariance or bivariance.
                let marker_super_type = self.marker_super_type;
                let marker_sub_type = self.marker_sub_type;
                let type_with_super = self.create_marker_type(symbol, tp, marker_super_type);
                let type_with_sub = self.create_marker_type(symbol, tp, marker_sub_type);
                let mut is_assignable = |c: &mut Self, source, target| {
                    if c.tests_variances() {
                        c.forget_result(source, target);
                    }
                    c.open_variances.order = order.filter(|_| c.has_frames());
                    let is_assignable = c.is_type_assignable_to(source, target);
                    c.open_variances.order = None;
                    is_assignable
                };
                variance = (if is_assignable(self, type_with_sub, type_with_super) {
                    VarianceFlags::COVARIANT
                } else {
                    VarianceFlags::default()
                }) | (if is_assignable(self, type_with_super, type_with_sub) {
                    VarianceFlags::CONTRAVARIANT
                } else {
                    VarianceFlags::default()
                });
                // If the instantiations appear to be related bivariantly it may be because the
                // type parameter is independent (i.e. it isn't witnessed anywhere in the generic
                // type). To determine this we compare instantiations where the type parameter is
                // replaced with marker types that are known to be unrelated.
                if variance == VarianceFlags::BIVARIANT && {
                    let marker_other_type = self.marker_other_type;
                    let type_with_other = self.create_marker_type(symbol, tp, marker_other_type);
                    is_assignable(self, type_with_other, type_with_super)
                } {
                    variance = VarianceFlags::INDEPENDENT;
                }
                if self
                    .reliability_flags
                    .intersects(RelationComparisonResult::REPORTS_UNMEASURABLE)
                {
                    variance |= VarianceFlags::UNMEASURABLE;
                }
                if self
                    .reliability_flags
                    .intersects(RelationComparisonResult::REPORTS_UNRELIABLE)
                {
                    variance |= VarianceFlags::UNRELIABLE;
                }
                self.reliability_flags = save_reliability_flags;
            }
            // If variance computation was restarted due to a circularity we may have already
            // computed variances for this generic type. If so, we exit early.
            if is_done(self) {
                break;
            }
            variances[i] = variance;
        }
        self.variance_stack.pop();
        if self.variance_stack.len() == self.variance_start {
            self.resolution_start = save_resolution_start;
        }
        variances
    }

    /// A computation of a store reads the variances of `symbol` while they are
    /// open.
    ///
    /// Most facts that do so have the same value for each asker, so they go out
    /// with the variances. But when a type resolution began since, the asker
    /// decides: when the resolution is first, it meets itself in the
    /// variances, and that is an error (`classVarianceResolveCircularity2.ts`).
    /// So each file has to find out itself.
    fn sees_open_variances(&mut self, symbol: SymbolId) {
        self.tests_outside(symbol);
        self.note_open_read();
        let open = (self.variance_stack.iter()).rfind(|entry| entry.symbol == symbol);
        let resolution = self.type_resolutions.last();
        if let (Some(open), Some(resolution)) = (open, resolution)
            && resolution.time > open.time
        {
            self.close_cycle(open.time);
        }
    }

    /// A proof of `settle_variances` runs: this job asks as another one would.
    fn runs_proof(&self) -> bool {
        self.open_variances.test != VarianceTest::None || self.open_variances.is_round
    }

    /// The running test needs the variances of `symbol`, or knows a marker type for
    /// them, and no other job has them. When they are not from this test, a checker
    /// that asks for the circle first has no such ones: it computes them, too, and
    /// they can lead back to the circle (`OpenVariances::tests_low`).
    fn tests_outside(&mut self, symbol: SymbolId) {
        if !self.runs_proof() {
            return;
        }
        let open = (self.variance_stack.iter()).rfind(|entry| entry.symbol == symbol);
        let low = if let Some(open) = open {
            open.time
        } else {
            let slot = self.find_variance_links(symbol).variances();
            let mut tested = self.open_variances.tested.iter();
            if tested.any(|it| it.0 == symbol) || !slot.published().is_nil() {
                return;
            }
            let frame = self.begin();
            let _ = self.get(slot);
            let low = self.low();
            self.end(frame);
            low
        };
        let tests_low = &mut self.open_variances.tests_low;
        *tests_low = low.min(*tests_low);
    }

    /// True when another thread was faster: a computation of variances that runs
    /// has begun without its variances, and they are public now. So it would read
    /// old and new ones. `symbol`: for whose variances it asks.
    fn has_begun_before(&self, symbol: SymbolId) -> bool {
        // Waits, because another part of the group can be public already.
        let is_public = |symbol| {
            let variances = self.find_variance_links(symbol).variances();
            !variances.published().is_nil()
        };
        let mut open = self.variance_stack.iter().enumerate();
        !self.variance_stack.is_empty()
            && self.open_variances.test == VarianceTest::None
            && is_public(symbol)
            && open.any(|(i, it)| is_public(it.symbol) && !self.open_variances.again.contains(&i))
    }

    /// A computation of a store reads variances that are only right after
    /// `first`, or for no order (`settle_variances`). `known`: the types of the
    /// group that have them after `symbol`, too (`VarianceLinks::same_as_first`).
    #[cold]
    fn sees_variances_after(&mut self, symbol: SymbolId, first: SymbolId, known: u32) {
        if self.open_variances.test != VarianceTest::None {
            return;
        }
        let is_right = known != 0;
        // In Go the first file of a checker that asks decides. So each file has to
        // ask itself. A library type has too many users for that: there each file
        // has the variances of its own order.
        let asks_itself = Self::is_of_checked_file(first);
        if !is_right || asks_itself {
            self.never_final();
        }
        // The first type of the group that this file asks for decides about all that
        // Go computes with it. About the others the next one decides.
        if self.has_checked(Once::Variances, symbol) {
            return;
        }
        let group = self.get(self.find_variance_links(symbol).group());
        if asks_itself && (!is_right || knows_all(known, group.len())) {
            self.note_first(first, if is_right { first } else { symbol });
        }
        for (i, &member) in group.iter().enumerate() {
            if is_right && !knows(known, i) || self.has_checked(Once::Variances, member) {
                continue;
            }
            if asks_itself {
                if is_right {
                    self.note_variances(member);
                } else {
                    // This job has other ones, and nobody knows them.
                    self.note_first((member, "variances"), symbol);
                }
            } else if first == self.unknown_symbol && Self::is_of_checked_file(member) {
                // This file is checked again. But a later one of its line can have made
                // its own ones, and in Go it has those of this file.
                self.note_first_early((member, "variances"), symbol);
            }
            if is_right || asks_itself {
                let _ = self.first_check(Once::Variances, member);
            }
        }
        if !is_right {
            self.first_decides();
        }
    }

    /// True when the variances of `group` give another answer now than they gave
    /// while they were open. Then the order decides: in Go a file that asks for
    /// them first keeps the old answer in what it has made with it, and another
    /// file does not.
    fn change_answers(
        &mut self,
        group: &[VarianceStackEntry],
        answers: &[(Time, OpenAnswer)],
    ) -> bool {
        // PERF: nearly always empty (0 to 10 answers in a large project).
        if answers.is_empty() || self.open_variances.test != VarianceTest::None {
            return false;
        }
        let slot = |c: &Self, symbol: SymbolId| c.find_variance_links(symbol).variances();
        let found: Vec<_> = group
            .iter()
            .map(|it| self.get(slot(self, it.symbol)))
            .collect();
        self.try_variances(VarianceTest::None, |c| {
            for (it, &variances) in group.iter().zip(&found) {
                let _ = c.set(slot(c, it.symbol), variances);
            }
            answers.iter().any(|&(_, answer)| match answer {
                OpenAnswer::Related(source, target, kind) => {
                    !c.is_type_related_to_kind(source, target, kind)
                }
                OpenAnswer::Covariant(symbol) => {
                    let variances = c.get(slot(c, symbol));
                    let is_contravariant = |it: &VarianceFlags| {
                        *it & VarianceFlags::VARIANCE_MASK == VarianceFlags::CONTRAVARIANT
                    };
                    variances.iter().any(is_contravariant)
                }
            })
        })
    }

    /// Would the circle `group` have other variances in the order of a trial in which it
    /// began again (`OpenVariances::restarts`)?
    fn restarts_differ(&self, group: &[VarianceStackEntry]) -> bool {
        self.open_variances
            .restarts
            .iter()
            .any(|(symbol, variances)| {
                let slot = self.find_variance_links(*symbol).variances();
                group.iter().any(|it| it.symbol == *symbol)
                    && !say_the_same(variances, &self.get(slot))
            })
    }

    /// A comparison has the same result with other answers to its questions
    /// (`Checker::settle_doubt`). But it has computed variances of the open circle, when
    /// the group had `len` types. The run with the other answers finds them, so it does
    /// not say if they are the same, too.
    pub(super) fn note_settled(&mut self, len: usize) {
        if let Some(open) = self.variance_stack.last()
            && self.variance_group.len() > len
        {
            self.open_variances.settled.push(open.symbol);
        }
    }

    /// Is `test` right with both ends of the order of the types? A proof has tested that,
    /// too.
    #[cold]
    fn is_right_with_each_end(&mut self, mut test: impl FnMut(&mut Self) -> bool) -> bool {
        let size = self.open_variances.order_size;
        let outer_size = std::mem::replace(&mut self.job_order.test_size, size);
        let is_right = [OrderTest::Fewest, OrderTest::Most]
            .into_iter()
            .all(|order| {
                self.open_variances.with_order = Some(order);
                self.open_variances.results.clear();
                let is_right = test(self);
                self.open_variances.with_order = None;
                self.open_variances.results.clear();
                is_right && !std::mem::take(&mut self.open_variances.has_failed)
            });
        self.job_order.test_size = outer_size;
        is_right
    }

    /// The types of a computation of variances that go out together, when there
    /// is a question about them (`is_settled`: only one about the order of the
    /// types is possible). `first` was asked first, so it is the first. With them,
    /// if there is one about the order of the types.
    fn group_of_variances(
        &mut self,
        first: SymbolId,
        mut group: Vec<VarianceStackEntry>,
        is_settled: bool,
    ) -> Option<(Vec<VarianceStackEntry>, bool, bool)> {
        let questions = (self.open_variances.questions)
            .extract_if(.., |it| group.iter().any(|entry| entry.symbol == it.symbol));
        let has_question = questions.count() > 0;
        let mut seen = FxHashSet::default();
        let mut is_mixed = false;
        let mut is_other = false;
        group.retain(|it| {
            let slot = self.find_variance_links(it.symbol).variances();
            let public = slot.published();
            is_mixed |= !public.is_nil();
            is_other |= !public.is_nil() && !say_the_same(&self.get_own(slot), &public);
            public.is_nil() && seen.insert(it.symbol)
        });
        // Another thread can have been faster.
        let at = group.iter().position(|it| it.symbol == first)?;
        if is_other {
            self.lose_mixed_group();
            return None;
        }
        group.swap(0, at);
        let is_settled = is_settled && !has_question && !is_mixed;
        (group.len() > 1 || !is_settled).then_some((group, has_question, is_mixed))
    }

    /// Before the variances of a circle of types go out. `frame` has computed
    /// them, and `first` was asked first.
    ///
    /// Go gives a type whose variances are open the largest answer ("related").
    /// It starts a circle again from its smallest symbol, but only at the first
    /// read. So for a few circles the variances depend on which type is asked
    /// first (d3 `TransitionLike`, fastify, http2 of Node). They go out, too,
    /// but `VarianceLinks::first` says for whom they are right.
    ///
    /// `has_question`: the order of the types decides something in them. When
    /// they can be other ones in another order, they are computed again.
    /// `has_changed`: see `change_answers`. `about_markers`: what this computation
    /// has said about marker types.
    fn settle_variances(
        &mut self,
        frame: Frame,
        mut first: SymbolId,
        group: &[VarianceStackEntry],
        is_mixed: bool,
        has_question: bool,
        has_changed: bool,
        mut about_markers: MarkerAnswers,
    ) -> Settled {
        let asked_first = first;
        let mut seen = FxHashSet::default();
        let slot = |c: &Self, it: &VarianceStackEntry| c.find_variance_links(it.symbol).variances();
        let found: Vec<_> = group.iter().map(|it| self.get(slot(self, it))).collect();
        let mut markers = self.open_variances.markers.clone();
        let pairs = self.compared_markers(&markers);
        let asked = self.asked_since(self.frames.values.start());
        self.forget(frame);
        let program = self.program.id;
        let tests = |c: &Self| CircleTests::new(program, group, &found, &c.open_variances);
        let is_proved_with = |c: &mut Self| {
            [true, false].iter().all(|&all_open| {
                (0..group.len()).all(|i| c.is_right_variance(group, &found, i, all_open, None))
            })
        };
        let outer_rows = std::mem::take(&mut self.open_variances.read_rows);
        let outer_needed = std::mem::take(&mut self.open_variances.needed);
        let outer_low = std::mem::replace(&mut self.open_variances.tests_low, FINAL);
        self.open_variances.others.clear();
        // This circle needed nothing from outside. But a test did, so in another order
        // it is a part of the circle there.
        let start = self.now();
        let is_inner = |c: &Self| c.open_variances.tests_low <= start;
        self.open_variances.order_size = self.size_of_order_test();
        let mut is_proved = self.prove_variances(tests(self));
        if !is_proved && !is_inner(self) {
            if has_question {
                self.open_variances.read_rows = outer_rows;
                self.open_variances.needed = outer_needed;
                self.open_variances.tests_low = outer_low;
                return Settled::Again(self.begin());
            }
            is_proved = is_proved_with(self);
        }
        let mut right_after = vec![is_proved; group.len()];
        // Few groups need this. A large one takes too long: 20 ms for 17 types
        // of a table library, 200 ms for 27 of a server.
        let mut pairs_after = Vec::new();
        let mut known_after = vec![ALL_KNOWN; group.len()];
        if !is_proved && !has_changed && group.len() <= 20 && !is_inner(self) {
            // Only what the real orders give counts.
            self.open_variances.others.clear();
            for (i, it) in group.iter().enumerate() {
                let pairs;
                (right_after[i], pairs, known_after[i]) =
                    self.begin_with(it, group, &found, VarianceTest::First);
                pairs_after.push(pairs);
            }
            self.begin_with_others(group, &found);
        }
        let others = std::mem::take(&mut self.open_variances.others);
        let is_inner = is_inner(self);
        let tests_low = self.open_variances.tests_low;
        self.open_variances.tests_low = tests_low.min(outer_low);
        if let Some(open) = self.variance_stack.last().filter(|_| is_inner) {
            let low = tests_low.min(open.time);
            self.open_variances.read_rows = outer_rows;
            self.open_variances.needed = outer_needed;
            self.open_variances.markers = markers;
            self.open_variances.marker_answers.extend(about_markers);
            if has_question {
                self.open_variances.questions.push(OrderQuestion {
                    symbol: first,
                    time: self.now(),
                    is_open: false,
                });
            }
            let frame = self.begin();
            self.depends_on(low);
            for it in pairs {
                let _ = self.set(Related(RelationKind::Assignable, it.key), it.result);
            }
            for (it, &variances) in group.iter().zip(&found) {
                let _ = self.set(slot(self, it), variances);
            }
            return Settled::Inner(frame);
        }
        // Has somebody asked for one of the group before? The test that begins with it
        // has an answer to that, too. (When it is another one, a file has to know if
        // it has asked before, and a comparison of another file can hide that.)
        about_markers.retain(|&(symbol, has_asked)| {
            let mut members = group.iter().zip(&right_after);
            !members.any(|(it, &is_right)| (is_right || has_asked) && it.symbol == symbol)
        });
        let is_member = |it: &mut SymbolId| group.iter().any(|entry| entry.symbol == *it);
        let settled = self.open_variances.settled.extract_if(.., is_member);
        let has_settled = settled.count() > 0;
        // Without a circle outside, `is_inner` says that a test has used what only this
        // job knows.
        let is_right_first = !has_changed
            && !is_inner
            && (is_proved
                || match pairs_after.is_empty() {
                    // The first test repeats the computation.
                    false => right_after[0],
                    true => {
                        !has_settled
                            || self.is_right_with_each_end(|c| {
                                (c.begin_with(&group[0], group, &found, VarianceTest::First)).0
                            })
                    }
                } && other_answers(&about_markers)
                    .all(|kind| self.begin_with(&group[0], group, &found, kind).0));
        if !is_right_first {
            right_after.fill(false);
            // Nobody asks for its variances.
            first = self.unknown_symbol;
        }
        self.open_variances.read_rows = outer_rows;
        let needed = std::mem::replace(&mut self.open_variances.needed, outer_needed);
        let frame = self.begin();
        let time = self.now();
        self.depends_on(time);
        if first != self.unknown_symbol {
            for AskedTable { at, column, .. } in needed {
                self.note_first((at, "table"), column);
                self.never_final();
            }
        }
        // The checker knows these from now on.
        markers.drain(..self.open_variances.markers.len());
        let new = markers.into_iter().filter(|it| seen.insert(it.t));
        let new = new.map(|it| OpenMarker { time, ..it });
        self.open_variances.markers.extend(new);
        for &symbol in &asked {
            self.note_ask(symbol, time);
        }
        self.note_others(others);
        let is_right = right_after.iter().all(|&is_right| is_right);
        // The tests that begin with one type take the variances that another thread has
        // published meanwhile. Then they find the same ones, and that says nothing.
        let is_tested = first != self.unknown_symbol && (!is_proved || !about_markers.is_empty());
        if is_tested {
            let is_public = |it: &VarianceStackEntry| !slot(self, it).published().is_nil();
            if !is_right && is_mixed || group.iter().any(is_public) {
                self.lose_mixed_group();
            }
        }
        if !is_proved {
            if pairs_after.is_empty() {
                for it in pairs {
                    self.set_for_job(Related(RelationKind::Assignable, it.key), it.result);
                }
            } else {
                self.set_table(group, &pairs_after, asked_first);
            }
        }
        let is_same_after_all = is_right && pairs_after.is_empty();
        let symbols: SmallVec<[_; 8]> = if is_same_after_all {
            SmallVec::new()
        } else {
            group.iter().map(|it| it.symbol).collect()
        };
        let symbols = self.list(&symbols);
        let mut was_faster = false;
        for (i, (it, &variances)) in group.iter().zip(&found).enumerate() {
            self.set_asks(it.symbol, &asked);
            let known = self.set(slot(self, it), variances);
            was_faster |= known.to_bits() != variances.to_bits();
            let links = self.find_variance_links(it.symbol);
            if !is_right {
                let _ = self.set(links.first(), first);
            }
            if !is_same_after_all {
                let _ = self.set(links.group(), symbols);
                let known = if right_after[i] { known_after[i] } else { 0 };
                let _ = self.set(links.same_as_first(), known);
            }
        }
        if was_faster && is_tested {
            // Another thread has published some of them since the test above. A type
            // would have `first` of its circle and the rest of this one.
            self.lose_mixed_group();
        }
        Settled::Done(frame)
    }

    /// What the comparisons of `markers` with each other have given.
    ///
    /// Go keeps it, and finds it when it compares a type that refers to theirs.
    /// When the variances are known, the same comparison can say something else
    /// (`is_proved` in `settle_variances`).
    fn compared_markers(&mut self, markers: &[OpenMarker]) -> Vec<ComparedPair> {
        let mut pairs = Vec::new();
        for (i, source) in markers.iter().enumerate() {
            let group = (source.symbol, source.parameter);
            let others = markers.iter().enumerate();
            for (_, target) in
                others.filter(|&(j, it)| i != j && (it.symbol, it.parameter) == group)
            {
                let pair = self.known_pair(source.t, target.t, IntersectionState::NONE);
                if pair.result != RelationComparisonResult::NONE {
                    pairs.push(pair);
                }
            }
        }
        pairs
    }

    /// True when Go gives the variances `found` after it was asked for `first`. Also
    /// what the comparisons of marker types have given then, and which types of the
    /// group it knows then (`VarianceLinks::same_as_first`): `first` can be a part of
    /// the circle only when another one is first.
    fn begin_with(
        &mut self,
        first: &VarianceStackEntry,
        group: &[VarianceStackEntry],
        found: &[List<VarianceFlags>],
        kind: VarianceTest,
    ) -> (bool, Vec<ComparedPair>, u32) {
        let has_settled = std::cell::Cell::new(false);
        let begin = |c: &mut Self, kind| {
            let (mut pairs, mut known) = (Vec::new(), 0);
            let has_sign = c.first_file_decides.replace(false);
            let is_same = c.try_variances(kind, |c| {
                let outer = std::mem::replace(&mut c.open_variances.settles_each, true);
                let settled = c.open_variances.settled.len();
                let _ = c.get_variances_worker(first.symbol, &first.type_parameters);
                // Go keeps the first ones that it finds. Here a comparison with a question
                // forgets them (`Checker::settle_doubt`), and this job can find others when
                // it asks again.
                let mut tested = c.open_variances.tested.iter();
                let is_same = tested.all(|(symbol, new)| {
                    let mut members = group.iter().zip(found);
                    members
                        .all(|(it, variances)| it.symbol != *symbol || say_the_same(new, variances))
                });
                c.take_others(group);
                pairs = c.compared_markers(&c.open_variances.markers.clone());
                c.add_odd_results(first, &mut pairs);
                for (it, i) in group.iter().zip(0..u32::BITS) {
                    let slot = c.find_variance_links(it.symbol).variances();
                    known |= u32::from(!c.get(slot).is_nil()) << i;
                }
                let is_same = is_same
                    && group.iter().zip(found).all(|(it, variances)| {
                        let new = c.get_variances_worker(it.symbol, &it.type_parameters);
                        say_the_same(&new, variances)
                    });
                c.open_variances.settles_each = outer;
                has_settled.set(c.open_variances.settled.len() > settled);
                is_same
            });
            // With a sign the test can end in another way when the types have another order.
            let is_open = c.first_file_decides.get();
            c.first_file_decides.set(has_sign || is_open);
            (is_same && !is_open, pairs, known)
        };
        self.open_variances.read_rows.clear();
        let (is_same, pairs, mut known) = begin(self, kind);
        let has_question = has_settled.get() && self.open_variances.with_order.is_none();
        let is_right = is_same
            && (!has_question
                || self.is_right_with_each_end(|c| {
                    let new = begin(c, kind);
                    known &= new.2;
                    new.0 && say_the_same_later(&new.1, &pairs)
                }));
        self.test_columns(kind, |c, kind| {
            let new = begin(c, kind);
            new.0 == is_same && has_equal_pairs(&new.1, &pairs)
        });
        (is_right, pairs, known)
    }

    fn known_pair(
        &mut self,
        source: TypeId,
        target: TypeId,
        state: IntersectionState,
    ) -> ComparedPair {
        let (key, _) = self.get_relation_key(source, target, state, false, false);
        let result = self.related(RelationKind::Assignable, key);
        ComparedPair {
            source,
            target,
            state,
            key,
            result,
            is_odd: false,
        }
    }

    /// Finds the results in `pairs` that do not fit to the variances (`is_odd`), and adds
    /// the other results of the running test that do not. It has begun with `first`.
    ///
    /// Go keeps each result, also one from the time when a type of the circle had other
    /// variances: `readonly Panel<SUB>[]` is no `readonly Panel<SUPER>[]`, but `Panel` is
    /// covariant. It finds it when it computes other variances after that. The two types
    /// can be of any kind, as `Panel<SUB> | undefined` or a function with a `Panel`.
    fn add_odd_results(&mut self, first: &VarianceStackEntry, pairs: &mut Vec<ComparedPair>) {
        for it in &mut *pairs {
            let has_failed = it.result.intersects(RelationComparisonResult::FAILED);
            it.is_odd = has_failed == self.is_related_by_variances(it.source, it.target);
        }
        let mut seen: FxHashSet<_> = pairs.iter().map(|it| it.key).collect();
        let mut others = Vec::new();
        for (source, target, state) in std::mem::take(&mut self.open_variances.compared) {
            let pair = self.known_pair(source, target, state);
            // A public result is the same in each order.
            if pair.result != RelationComparisonResult::NONE
                && seen.insert(pair.key)
                && self.related_in_store(RelationKind::Assignable, pair.key)
                    == RelationComparisonResult::NONE
            {
                others.push(pair);
            }
        }
        // A comparison finds the odd results, so there can be more with these.
        while !others.is_empty() {
            let mut again = self.compare_again(first, &others).into_iter();
            let len = pairs.len();
            pairs.extend(others.extract_if(.., |it| {
                it.is_odd = again
                    .next()
                    .is_none_or(|new| !is_same_result(it.result, new));
                it.is_odd
            }));
            if pairs.len() == len {
                break;
            }
        }
    }

    /// What a comparison of the types in `pairs` gives now, when the variances are known
    /// and the results in `pairs` are not. Nothing when that takes too long.
    fn compare_again(
        &mut self,
        first: &VarianceStackEntry,
        pairs: &[ComparedPair],
    ) -> Vec<RelationComparisonResult> {
        let mut results = Vec::new();
        // The test itself has asked for all that these comparisons need.
        let tests_low = self.open_variances.tests_low;
        self.try_variances(self.open_variances.test, |c| {
            for it in pairs {
                let slot = Related(RelationKind::Assignable, it.key);
                c.set_unfinished(slot, RelationComparisonResult::NONE);
            }
            // As in a computation of other variances.
            c.variance_stack.push(VarianceStackEntry {
                time: c.now(),
                ..first.clone()
            });
            let flags = c.reliability_flags;
            let most = MOST_AGAIN * pairs.len() as u32;
            let new = c.with_most_work(most, |c| {
                let compare = |it: &ComparedPair| {
                    c.reliability_flags = RelationComparisonResult::NONE;
                    c.open_variances.order = c.open_variances.with_order;
                    let result = match c.is_type_assignable_to(it.source, it.target) {
                        true => RelationComparisonResult::SUCCEEDED,
                        false => RelationComparisonResult::FAILED,
                    };
                    c.open_variances.order = None;
                    result | c.reliability_flags
                };
                pairs.iter().map(compare).collect()
            });
            results = new.unwrap_or_default();
            c.reliability_flags = flags;
            c.variance_stack.pop();
            true
        });
        self.open_variances.tests_low = tests_low;
        results
    }

    /// Do the known variances and the known results for the type arguments say that
    /// these types of one generic type or alias are related?
    fn is_related_by_variances(&mut self, source: TypeId, target: TypeId) -> bool {
        let Some(symbol) = Self::generic_of(source, target) else {
            return false;
        };
        let mut variances = self.get(self.find_variance_links(symbol).variances());
        if variances.is_nil() && self.is_array_or_tuple_type(source) {
            variances = self.array_variances;
        }
        let arguments = |t: TypeId| match t.alias().is_some() && t.alias().symbol() == symbol {
            true => t.alias().type_arguments(),
            false => self.get(t.as_type_reference().resolved_type_arguments()),
        };
        let (sources, targets) = (arguments(source), arguments(target));
        let markers = (self.marker_sub_type, self.marker_super_type);
        let mut is_related = |source, target| {
            source == target || (source, target) == markers || {
                let pair = self.known_pair(source, target, IntersectionState::NONE);
                pair.result.intersects(RelationComparisonResult::SUCCEEDED)
            }
        };
        let mut arguments = sources.iter().zip(&targets).zip(&variances);
        !variances.is_empty()
            && arguments.all(|((&source, &target), variance)| {
                variance.contains(VarianceFlags::INDEPENDENT)
                    || (variance.contains(VarianceFlags::CONTRAVARIANT)
                        || is_related(source, target))
                        && (variance.contains(VarianceFlags::COVARIANT)
                            || is_related(target, source))
            })
    }

    /// The variances of types outside of `group` that the running test has computed.
    fn take_others(&mut self, group: &[VarianceStackEntry]) {
        for i in 0..self.open_variances.tested.len() {
            let (symbol, variances) = self.open_variances.tested[i];
            let slot = self.find_variance_links(symbol).variances();
            let is_member = group.iter().any(|it| it.symbol == symbol);
            if !is_member && slot.published().is_nil() {
                self.open_variances.others.push((symbol, variances));
            }
        }
    }

    /// A type outside of `group` that a test has computed is a part of the circle in
    /// some orders. So it can be the first, too, and then it can have other variances
    /// than in the circle (`note_others`).
    fn begin_with_others(&mut self, group: &[VarianceStackEntry], found: &[List<VarianceFlags>]) {
        let mut asked = FxHashSet::default();
        let mut i = 0;
        while let Some(&(symbol, _)) = self.open_variances.others.get(i) {
            i += 1;
            if group.len() + asked.len() >= 20 || !asked.insert(symbol) {
                continue;
            }
            let type_parameters = if symbol.flags().intersects(SymbolFlags::TYPE_ALIAS) {
                let links = self.find_type_alias_links(symbol);
                self.get(links.type_parameters()).to_vec()
            } else {
                let t = self.get_declared_type_of_symbol(symbol);
                t.as_interface_type().type_parameters().to_vec()
            };
            let none = vec![VarianceFlags::VARIANCE_MASK; type_parameters.len()];
            let first = VarianceStackEntry {
                time: FINAL,
                symbol,
                type_parameters,
            };
            let (is_same, ..) = self.begin_with(&first, group, found, VarianceTest::First);
            if !is_same {
                // The circle has other variances then. No variances of `symbol` are
                // the same as these.
                let none = self.list_non_nil(&none);
                self.open_variances.others.push((symbol, none));
            }
        }
    }

    /// The tests of a circle have computed these variances of types that are no part of
    /// it. In Go they stay, when a type is asked first that needs them. After another
    /// one they are computed later, when the variances of the circle are known, and they
    /// can be other ones.
    fn note_others(&mut self, mut others: Others) {
        while let Some((symbol, variances)) = others.pop() {
            let mut all = variances.to_vec();
            others.retain(|(other, variances)| {
                let is_known = || {
                    all.chunks(variances.len())
                        .any(|it| say_the_same(it, variances))
                };
                if *other == symbol && !is_known() {
                    all.extend_from_slice(variances);
                }
                *other != symbol
            });
            let _ = self.set(
                self.find_variance_links(symbol).in_circles(),
                self.list(&all),
            );
        }
    }

    /// The comparisons of marker types have given `pairs_after[i]` after `group[i]`
    /// was asked first, and they are not all the same. Go keeps the results, and
    /// finds them when it computes other variances. This job has asked for `first`.
    fn set_table(
        &mut self,
        group: &[VarianceStackEntry],
        pairs_after: &[Vec<ComparedPair>],
        first: SymbolId,
    ) {
        let at = group[0].symbol;
        let mut lists: Vec<&Vec<ComparedPair>> = Vec::new();
        for (it, pairs) in group.iter().zip(pairs_after) {
            let known = lists.iter().position(|it| has_equal_pairs(it, pairs));
            let column = known.unwrap_or(lists.len()) as u32;
            if known.is_none() {
                lists.push(pairs);
            }
            let links = self.find_variance_links(it.symbol);
            let _ = self.set(links.table_at(), at);
            let _ = self.set(links.column(), column);
            if it.symbol == first {
                let time = self.now();
                self.open_variances.tables.push(AskedTable {
                    at,
                    column,
                    known: ALL_KNOWN,
                    time,
                });
                self.note_first_early((at, "table"), column);
            }
        }
        let mut rows: Vec<_> = lists.iter().copied().flatten().collect();
        rows.sort_unstable_by_key(|it| it.place_in_table());
        rows.dedup_by_key(|it| it.place_in_table());
        let results: Vec<FxHashMap<_, _>> = lists
            .iter()
            .map(|list| list.iter().map(|it| (it.key, it.result.0)).collect())
            .collect();
        let mut table = vec![lists.len() as u32];
        for it in rows {
            table.extend(it.place_in_table());
            table.extend(results.iter().map(|list| list.get(&it.key).unwrap_or(&0)));
        }
        let _ = self.set(self.find_variance_links(at).pairs(), self.list(&table));
    }

    /// This job asks for the variances of `symbol`. If its group has a table, the
    /// first type of the group that it asks for decides about the column. If Go does
    /// not know the whole group then, the next one that it does not know has a column,
    /// too.
    fn note_table(&mut self, symbol: SymbolId) {
        let links = self.find_variance_links(symbol);
        let at = links.table_at().published();
        // PERF: nearly always.
        if at.is_nil() {
            return;
        }
        let mut place = None;
        for i in 0..self.open_variances.tables.len() {
            let asked = self.open_variances.tables[i];
            if asked.at != at {
                continue;
            }
            if asked.known == ALL_KNOWN {
                return;
            }
            let group = self.get(links.group());
            let find = || group.iter().position(|&it| it == symbol);
            let i = *place.get_or_insert_with(|| find().unwrap_or(0));
            if knows(asked.known, i) {
                return;
            }
        }
        let (column, time) = (links.column().published(), self.now());
        let known = match self.get(links.same_as_first()) {
            // The file is checked again (`sees_variances_after`), or it is `first`.
            0 => ALL_KNOWN,
            known if knows_all(known, self.get(links.group()).len()) => ALL_KNOWN,
            known => known,
        };
        self.open_variances.tables.push(AskedTable {
            at,
            column,
            known,
            time,
        });
        if known == ALL_KNOWN {
            self.note_first_early((at, "table"), column);
        }
    }

    /// How many open reads this job has made, when a test of a circle runs
    /// (`OpenVariances::open_reads`).
    #[inline]
    pub(super) fn reads_in_test(&self) -> Option<u32> {
        (self.open_variances.test != VarianceTest::None).then_some(self.open_variances.open_reads)
    }

    /// What the running comparison has found is not what it finds later in each order.
    #[inline]
    pub(super) fn note_open_read(&mut self) {
        self.open_variances.open_reads += 1;
    }

    /// A comparison of a test reads the known result for `key`.
    #[cold]
    pub(super) fn note_known_in_test(&mut self, key: RelationKey) {
        if self.open_variances.compared_keys.contains(&key) {
            self.note_open_read();
        }
    }

    /// A comparison of a test has ended, and before it there were `open_reads`. Without a
    /// new one it says what each later comparison says.
    #[cold]
    pub(super) fn note_compared(
        &mut self,
        source: TypeId,
        target: TypeId,
        state: IntersectionState,
        key: RelationKey,
        open_reads: u32,
    ) {
        if self.open_variances.open_reads != open_reads
            && self.open_variances.compared_keys.insert(key)
        {
            self.open_variances.compared.push((source, target, state));
        }
    }

    /// What Go knows of two marker types since it has computed the variances of
    /// their group (`set_table`).
    #[inline]
    pub(super) fn result_in_table(
        &mut self,
        source: TypeId,
        target: TypeId,
        state: IntersectionState,
    ) -> RelationComparisonResult {
        if self.open_variances.tables.is_empty() {
            return RelationComparisonResult::NONE;
        }
        self.find_in_tables(source, target, state)
    }

    #[inline(never)]
    fn find_in_tables(
        &mut self,
        source: TypeId,
        target: TypeId,
        state: IntersectionState,
    ) -> RelationComparisonResult {
        let Some(open) = self.variance_stack.last().map(|open| open.time) else {
            return RelationComparisonResult::NONE;
        };
        let pair = [source.bits(), target.bits(), state.0];
        for i_asked in 0..self.open_variances.tables.len() {
            let asked = self.open_variances.tables[i_asked];
            let table = self.table_at(asked.at);
            let Some((&columns, rows)) = table.split_first() else {
                continue;
            };
            let len = IN_FRONT + columns as usize;
            let row = |i: usize| &rows[i * len..(i + 1) * len];
            let i = partition(rows.len() / len, |i| row(i)[..IN_FRONT] < pair[..]);
            if i * len < rows.len() && row(i)[..IN_FRONT] == pair {
                let result = RelationComparisonResult(row(i)[IN_FRONT + asked.column as usize]);
                let i = i as u32;
                // This job has asked for a second type of this group (`note_table`).
                let mut later = self.open_variances.tables[i_asked + 1..].iter();
                if result == RelationComparisonResult::NONE && later.any(|it| it.at == asked.at) {
                    continue;
                }
                // The computation that runs has to know if it is the same with
                // the other columns (`test_columns`).
                self.depends_on(open);
                self.open_variances.table_reads += 1;
                self.note_open_read();
                let read = &mut self.open_variances.read_rows;
                if !read.contains(&(asked, i)) {
                    read.push((asked, i));
                }
                // Go asks for their variances here when it has no result. When this job does
                // not know them, the comparison computes them next, and until then the two
                // types are no markers (`is_marker_in_store`).
                if let Some(symbol) = Self::generic_of(source, target)
                    && (result != RelationComparisonResult::NONE
                        || !(self.get(self.find_variance_links(symbol).variances())).is_nil())
                {
                    self.sees_variances(symbol);
                }
                return result;
            }
        }
        RelationComparisonResult::NONE
    }

    fn table_at(&self, at: SymbolId) -> List<u32> {
        let slot = self.find_variance_links(at).pairs();
        let table = slot.published();
        if table.is_nil() {
            self.get(slot)
        } else {
            table
        }
    }

    /// Another job has published a part of the group, and that comes from another
    /// circle. So the rest does not go with it. No answer is wrong (`lose`): it
    /// happens with one thread, too.
    fn lose_mixed_group(&mut self) {
        self.never_final();
        self.frames.values.lose();
    }

    /// Makes `test` again with the other columns of the tables that it has read
    /// (`OpenVariances::read_rows`), and without the table, for a file that has
    /// not asked before. `OpenVariances::needed` gets the ones with which it
    /// fails. Columns with the same results in the rows that were read need only
    /// one test.
    fn test_columns(&mut self, kind: VarianceTest, test: impl Fn(&mut Self, VarianceTest) -> bool) {
        let mut seen = FxHashSet::default();
        let mut i = 0;
        while let Some(&(own, _)) = self.open_variances.read_rows.get(i) {
            i += 1;
            if !seen.insert(own.at) || self.open_variances.needed.contains(&own) {
                continue;
            }
            let older = self.open_variances.tables.clone();
            let others = older.iter().filter(|it| it.at != own.at).copied();
            let table = self.table_at(own.at);
            // A group that is not public has none: this computation has made it.
            let columns = table.first().copied().unwrap_or(0);
            let mut tried = vec![own.column];
            for column in (0..columns).map(Some).chain([None]) {
                if let Some(column) = column {
                    // The tests can read more rows.
                    let rows = self.open_variances.read_rows.iter();
                    let rows = rows.filter(|(it, _)| it.at == own.at).map(|&(_, row)| {
                        let in_front = IN_FRONT as u32;
                        let at = 1 + row * (in_front + columns) + in_front;
                        &table[at as usize..(at + columns) as usize]
                    });
                    let is_same =
                        |other: u32, row: &[u32]| row[column as usize] == row[other as usize];
                    if tried
                        .iter()
                        .any(|&other| rows.clone().all(|row| is_same(other, row)))
                    {
                        continue;
                    }
                    tried.push(column);
                }
                let other = column.map(|column| AskedTable {
                    column,
                    known: ALL_KNOWN,
                    ..own
                });
                self.open_variances.tables = others.clone().chain(other).collect();
                let kind = if column.is_some() {
                    kind
                } else {
                    VarianceTest::Unmarked
                };
                // The results of the comparisons are only right for one column.
                self.open_variances.results.clear();
                let is_right = test(self, kind);
                self.open_variances.results.clear();
                if !is_right {
                    self.open_variances.needed.push(own);
                    break;
                }
            }
            self.open_variances.tables = older;
        }
    }

    /// One part of the proof that no order gives other variances than `found`: the
    /// comparisons for `group[i]`, with the variances of all types open or known.
    ///
    /// With all types open, each gets the largest variances that it can have. When
    /// these are also right for the group itself, no order in which the types are
    /// asked gives others. The ends of the order of the types fit to these two
    /// rounds: in the first one more types are related than in all others.
    pub(super) fn is_right_variance(
        &mut self,
        group: &[VarianceStackEntry],
        found: &[List<VarianceFlags>],
        i: usize,
        all_open: bool,
        order: Option<OrderTest>,
    ) -> bool {
        let answers = std::cell::Cell::new(MarkerAnswers::new());
        let reads_older = std::cell::Cell::new(false);
        let is_right = |c: &mut Self, kind| {
            let is_right = c.try_variances(kind, |c| {
                for (it, &variances) in group.iter().zip(found) {
                    let slot = c.find_variance_links(it.symbol).variances();
                    if all_open {
                        c.set_unfinished(slot, c.list_non_nil(&[]));
                    } else {
                        let _ = c.set(slot, variances);
                    }
                }
                let entry = &group[i];
                let parameters = &entry.type_parameters;
                let outer = std::mem::replace(&mut c.open_variances.is_round, true);
                // A round goes deeper into nested types, and can make types without end.
                let most = c.job_order.test_size.cast_unsigned();
                let new = c.with_most_work(most, |c| {
                    c.compute_variances(entry.symbol, parameters, order, |_| false)
                });
                c.open_variances.is_round = outer;
                if all_open {
                    c.take_others(group);
                }
                answers.set(std::mem::take(&mut c.open_variances.marker_answers));
                new.is_some_and(|new| say_the_same(&new, &found[i]))
            });
            reads_older.set(reads_older.get() | c.open_variances.reads_older);
            is_right
        };
        let is_right_with_each = |c: &mut Self, kind| {
            answers.take();
            if !is_right(c, kind) {
                return false;
            }
            let answers = answers.take();
            kind != VarianceTest::None
                || other_answers(&answers).all(|kind| {
                    // The results of the comparisons are only right for one answer.
                    c.open_variances.results.clear();
                    let is_right = is_right(c, kind);
                    c.open_variances.results.clear();
                    is_right
                })
        };
        self.open_variances.read_rows.clear();
        let is_proved = is_right_with_each(self, VarianceTest::None);
        if is_proved {
            self.test_columns(VarianceTest::None, is_right_with_each);
        }
        self.open_variances.reads_older = reads_older.get();
        is_proved
    }

    /// Is this a round of a proof? It begins with what this job has found, but it
    /// is for a checker that has found nothing.
    pub(super) fn tests_variances(&self) -> bool {
        self.open_variances.is_round
    }

    /// A round of a proof compares two marker types. For `Repo<A, B>` they have the
    /// same key as `Repo<B, MARKER>`, and with the known variances of `Repo` another
    /// comparison can have its result. That is what the round has to prove.
    fn forget_result(&mut self, source: TypeId, target: TypeId) {
        let kind = RelationKind::Assignable;
        let state = IntersectionState::NONE;
        let (key, _) = self.get_relation_key(source, target, state, false, false);
        self.open_variances.results.remove(&key);
        let is_public = self.relation_of(kind).borrow().get(key) != RelationComparisonResult::NONE;
        if !is_public && self.related(kind, key) != RelationComparisonResult::NONE {
            self.set_unfinished(Related(kind, key), RelationComparisonResult::NONE);
        }
    }

    /// Runs a test and forgets all that it did. Go does not make it, so its
    /// instantiations do not count.
    fn try_variances(&mut self, kind: VarianceTest, test: impl FnOnce(&mut Self) -> bool) -> bool {
        let outer = std::mem::replace(&mut self.open_variances.test, kind);
        let answers_of_markers = std::mem::take(&mut self.open_variances.marker_answers);
        // They are of the computation that the test repeats.
        let unsettled = self.unsettled.take();
        let group_len = self.variance_group.len();
        let questions = self.open_variances.questions.len();
        let answers = self.open_variances.answers.len();
        let circles = self.open_variances.circles.len();
        let restarts = self.open_variances.restarts.len();
        let settled = self.open_variances.settled.len();
        let tested = std::mem::take(&mut self.open_variances.tested);
        let compared = std::mem::take(&mut self.open_variances.compared);
        let compared_keys = std::mem::take(&mut self.open_variances.compared_keys);
        let counts = (self.instantiation_count, self.total_instantiation_count);
        let last_type = self.last_type_id();
        let frame = self.begin();
        self.depends_on(self.now());
        let result = test(self);
        let reads_older = self.has_frames() && self.low() < self.frames.values.start();
        self.open_variances.reads_older = reads_older;
        self.forget(frame);
        self.note_tried(last_type);
        (self.instantiation_count, self.total_instantiation_count) = counts;
        self.variance_group.truncate(group_len);
        self.open_variances.questions.truncate(questions);
        self.open_variances.answers.truncate(answers);
        self.open_variances.circles.truncate(circles);
        self.open_variances.restarts.truncate(restarts);
        self.open_variances.settled.truncate(settled);
        self.open_variances.tested = tested;
        self.open_variances.compared = compared;
        self.open_variances.compared_keys = compared_keys;
        self.open_variances.marker_answers = answers_of_markers;
        self.open_variances.test = outer;
        self.unsettled = unsettled;
        result
    }

    // PORT: Go returns -1 when the symbol is not on the stack; that is `None`.
    // Go: checker/relater.go:1461 getVarianceStackIndex
    pub fn get_variance_stack_index(&self, symbol: SymbolId) -> Option<usize> {
        let start = self.variance_start;
        let mut entries = self.variance_stack[start..].iter();
        let index = entries.position(|entry| entry.symbol == symbol)?;
        Some(start + index)
    }

    // Go: checker/relater.go:1470 createMarkerType
    pub fn create_marker_type(
        &mut self,
        symbol: SymbolId,
        source: TypeId,
        target: TypeId,
    ) -> TypeId {
        let mapper = self.new_simple_type_mapper(source, target);
        let t = self.get_declared_type_of_symbol(symbol);
        if self.is_error_type(t) {
            return t;
        }
        let result: TypeId;
        let type_arguments: Vec<TypeId>;
        if symbol.flags().intersects(SymbolFlags::TYPE_ALIAS) {
            let type_parameters = self.get(self.find_type_alias_links(symbol).type_parameters());
            type_arguments = self.instantiate_types(&type_parameters, mapper);
            result = self.get_type_alias_instantiation(symbol, &type_arguments, TypeAliasId::NIL);
        } else {
            let type_parameters = t.as_interface_type().type_parameters();
            type_arguments = self.instantiate_types(&type_parameters, mapper);
            result = self.create_type_reference(t, &type_arguments);
        }
        let _ = self.tables.marker_types.insert(&self.heap, result, result);
        if self.has_frames() {
            // It is open as long as the variances.
            let time = self.variance_stack.last().map_or(self.now(), |it| it.time);
            let has_many = type_arguments.len() > MOST_PARAMETERS;
            let marker = OpenMarker {
                t: result,
                symbol,
                parameter: if has_many { source } else { TypeId::NIL },
                time,
            };
            self.open_variances.markers.push(marker);
            self.note_ask(symbol, time);
        }
        result
    }

    /// This job asks for the variances of `symbol` (`is_marker_in_store`).
    fn note_ask(&mut self, symbol: SymbolId, now: Time) {
        let start = self.variance_stack.last().map_or(0, |open| open.time);
        let times = self.open_variances.asked.entry(symbol).or_default();
        if times.last().is_none_or(|&last| last < start) {
            times.push(now);
        }
    }

    /// For whose variances this job has asked since `start`.
    fn asked_since(&self, start: Time) -> Vec<SymbolId> {
        let asked = self.open_variances.asked.iter();
        asked
            .filter(|(_, times)| times.last().is_some_and(|&last| last >= start))
            .map(|(&symbol, _)| symbol)
            .collect()
    }

    /// The computation of the variances of `symbol` has asked for those of `asked`.
    fn set_asks(&mut self, symbol: SymbolId, asked: &[SymbolId]) {
        let others: Vec<_> = asked.iter().copied().filter(|&it| it != symbol).collect();
        if !others.is_empty() {
            let slot = self.find_variance_links(symbol).asks();
            let _ = self.set(slot, self.list(&others));
        }
    }

    /// When this job has asked for the variances of `symbol` for the last time. When
    /// it takes variances that another job has made, it has asked as that job did.
    fn last_ask(&self, symbol: SymbolId) -> Option<Time> {
        let asked = self.open_variances.asked.iter();
        let mut asked: Vec<(Time, SymbolId)> = asked
            .filter_map(|(&symbol, times)| Some((*times.last()?, symbol)))
            .collect();
        asked.sort_unstable_by_key(|&(time, _)| std::cmp::Reverse(time));
        let mut seen = FxHashSet::default();
        let mut open = Vec::new();
        for (time, first) in asked {
            open.push(first);
            while let Some(it) = open.pop() {
                if it == symbol {
                    return Some(time);
                }
                if seen.insert(it) {
                    let links = self.find_variance_links(it);
                    // Else this job computes them itself, and has noted that.
                    if !links.variances().published().is_nil() {
                        open.extend(links.asks().published());
                    }
                }
            }
        }
        None
    }

    /// This job reads the result for two types, which another job can have made.
    /// Go compares them itself, and asks for the variances when they are of one
    /// generic type. It can also have another type of the same alias here, for which
    /// it knows no result (`read_alias`).
    #[inline]
    pub(super) fn note_ask_of_known(&mut self, source: TypeId, target: TypeId) {
        if let Some(symbol) = Self::generic_of(source, target) {
            self.note_ask(symbol, self.now());
            self.read_alias(source);
            self.read_alias(target);
        }
    }

    /// The generic type or alias when both types are of one.
    pub(super) fn generic_of(source: TypeId, target: TypeId) -> Option<SymbolId> {
        let (alias, other) = (source.alias(), target.alias());
        let is_reference = |t: TypeId| t.object_flags().intersects(ObjectFlags::REFERENCE);
        let symbol = if alias.is_some() && other.is_some() && alias.symbol() == other.symbol() {
            alias.symbol()
        } else if is_reference(source) && is_reference(target) && source.target() == target.target()
        {
            source.target().symbol()
        } else {
            return None;
        };
        symbol.is_some().then_some(symbol)
    }

    // Go: checker/relater.go:1486 isMarkerType
    /// Is `source` or `target` a marker type? They are of one generic type, or with
    /// `of_alias` of one alias.
    #[inline]
    pub fn is_marker_pair(&mut self, source: TypeId, target: TypeId, of_alias: bool) -> bool {
        self.has_marker(source, target, of_alias)
            && (!self.has_frames() || self.is_marker_in_store(source, target, of_alias))
    }

    #[inline]
    fn has_marker(&mut self, source: TypeId, target: TypeId, of_alias: bool) -> bool {
        let is_marker = |c: &Self, t| c.tables.marker_types.get(t).is_some();
        is_marker(self, source)
            || is_marker(self, target)
            || self.has_frames()
                && (self.can_be_marker(source, of_alias) || self.can_be_marker(target, of_alias))
    }

    /// The result for these two types is known, but Go would not know it here:
    /// another job has compared them for the variances of their generic type, and
    /// this job has not asked for these. So Go asks for them now and compares the two
    /// by them. The result is the same, but not always its flags
    /// (`marker_matters`).
    #[cold]
    pub(super) fn is_too_early(
        &mut self,
        kind: RelationKind,
        key: RelationKey,
        source: TypeId,
        target: TypeId,
    ) -> bool {
        let is_public = self.relation_of(kind).borrow().get(key) != RelationComparisonResult::NONE;
        let Some(symbol) = Self::generic_of(source, target).filter(|_| is_public) else {
            return false;
        };
        let of_alias = source.alias().is_some() && source.alias().symbol() == symbol;
        let mut markers = self.open_variances.markers.iter();
        !markers.any(|it| it.t == source || it.t == target)
            && self.has_marker(source, target, of_alias)
            && match self.open_variances.test {
                VarianceTest::Marked => false,
                VarianceTest::Unmarked => true,
                VarianceTest::None | VarianceTest::First => self.last_ask(symbol).is_none(),
            }
    }

    /// True for `S<T>` when `T` is a marker type. It becomes one itself when
    /// somebody asks for the variances of `S`, but not when they are written there
    /// (`interface S<out T>`).
    #[inline]
    fn can_be_marker(&mut self, t: TypeId, of_alias: bool) -> bool {
        if self.variance_stack.is_empty() {
            return false;
        }
        let arguments = if of_alias {
            t.alias().type_arguments()
        } else {
            self.get(t.as_type_reference().resolved_type_arguments())
        };
        let [argument] = arguments[..] else {
            return false;
        };
        let markers = [
            self.marker_super_type,
            self.marker_sub_type,
            self.marker_other_type,
        ];
        if !markers.contains(&argument) {
            return false;
        }
        let parameter = if of_alias {
            let links = self.find_type_alias_links(t.alias().symbol());
            self.get(links.type_parameters()).first().copied()
        } else {
            let parameters = t.target().as_interface_type().type_parameters();
            parameters.first().copied()
        };
        let written = ModifierFlags::IN | ModifierFlags::OUT;
        parameter.is_none_or(|it| !self.get_type_parameter_modifiers(it).intersects(written))
    }

    /// `is_marker_pair` in a store. There, another thread can have made the marker
    /// type, or nobody yet. Go asks if this checker has asked for the variances
    /// before.
    #[cold]
    fn is_marker_in_store(&mut self, source: TypeId, target: TypeId, of_alias: bool) -> bool {
        let mut markers = self.open_variances.markers.iter();
        let known = markers.rfind(|it| it.t == source || it.t == target);
        if let Some(&OpenMarker { symbol, time, .. }) = known {
            self.depends_on(time);
            self.tests_outside(symbol);
            let _ = self.get(self.find_variance_links(symbol).variances());
            return true;
        }
        let symbol = if of_alias {
            source.alias().symbol()
        } else {
            source.target().symbol()
        };
        let last = self.last_ask(symbol);
        let open = self.variance_stack.last().map(|open| open.time);
        let test = self.open_variances.test;
        if matches!(test, VarianceTest::Marked | VarianceTest::Unmarked) {
            // What follows from it is only right in the test.
            match open {
                Some(open) => self.depends_on(open),
                None => self.never_final(),
            }
            return test == VarianceTest::Marked;
        }
        if let (Some(last), Some(open)) = (last, open)
            && open <= last
        {
            // The computation that runs now has asked. Each job does it there. But
            // Go can have compared these two before, when they were no markers.
            self.depends_on(last);
            if self.marker_matters(symbol) {
                self.depends_on(open);
                self.open_variances.marker_answers.push((symbol, true));
            }
            return true;
        }
        if let (None, Some(open)) = (last, open) {
            // Go asks for them next.
            let frame = self.begin();
            if of_alias {
                self.get_alias_variances(symbol);
            } else {
                self.get_variances(source.target());
            }
            let low = self.low();
            self.end(frame);
            let is_private = {
                let variances = self.find_variance_links(symbol).variances();
                variances.published().is_nil()
            };
            if low <= open && is_private {
                // Both are in one circle, so nobody has asked for one alone.
                return false;
            }
        }
        if !self.marker_matters(symbol) {
            return false;
        }
        // Each answer can be right for Go. This job takes its own one, and the
        // computation tries the other one, too (`is_right_variance`).
        if let Some(open) = open {
            self.depends_on(open);
            self.open_variances
                .marker_answers
                .push((symbol, last.is_some()));
        } else {
            self.never_final();
            if last.is_none() {
                self.first_decides();
            }
        }
        last.is_some()
    }

    /// True when it can make a difference whether two marker types of `symbol`
    /// are compared by their structure or by the variances.
    ///
    /// The variances say `UNRELIABLE` also for a direction that is not, and so
    /// say the ones that are computed with them. And some types are other ones
    /// when their variances are known, as
    /// `interface Chain<T> { value: T; lift?: Chain<(x: T) => void> }`.
    ///
    /// Each type of a circle asks this for the other ones, so trials run inside of
    /// each other. Without a limit they try each order of the types.
    fn marker_matters(&mut self, symbol: SymbolId) -> bool {
        const NO: u32 = 1;
        const YES: u32 = 2;
        const MOST_TRIALS: usize = 2;
        let links = self.find_variance_links(symbol);
        let variances = self.get(links.variances());
        if variances.is_empty() {
            return false;
        }
        let has_fallback =
            |v: &VarianceFlags| v.intersects(VarianceFlags::ALLOWS_STRUCTURAL_FALLBACK);
        if variances.iter().any(has_fallback) {
            return true;
        }
        if let Some(known) = links.marker().ready() {
            return known == YES;
        }
        if self.open_variances.again.len() >= MOST_TRIALS {
            return true;
        }
        let type_parameters = if symbol.flags().intersects(SymbolFlags::TYPE_ALIAS) {
            self.get(self.find_type_alias_links(symbol).type_parameters())
                .to_vec()
        } else {
            let t = self.get_declared_type_of_symbol(symbol);
            t.as_interface_type().type_parameters().to_vec()
        };
        let (mut is_final, mut low) = (false, FINAL);
        let mut restarts = Vec::new();
        let known_restarts = self.open_variances.restarts.len();
        let table_reads = self.open_variances.table_reads;
        self.open_variances.again.push(self.variance_stack.len());
        let is_same = self.try_variances(VarianceTest::None, |c| {
            let start = c.now();
            let new = c.compute_variances(symbol, &type_parameters, None, |_| false);
            low = c.low();
            is_final = low == start;
            restarts = c.open_variances.restarts.split_off(known_restarts);
            let is_sure = c.open_variances.marker_answers.is_empty()
                && c.open_variances.table_reads == table_reads;
            new[..] == variances[..] && is_sure
        });
        self.open_variances.table_reads = table_reads;
        self.open_variances.again.pop();
        self.open_variances.restarts.extend(restarts);
        if is_final {
            let _ = self.set_final(links.marker(), if is_same { NO } else { YES });
        } else {
            // The structure leads to a type whose variances are open now. When they
            // are known, the answer can be another one.
            self.depends_on(low);
        }
        !is_same
    }

    // Go: checker/relater.go:1490 getTypeParameterModifiers
    pub fn get_type_parameter_modifiers(&mut self, tp: TypeId) -> ModifierFlags {
        let mut flags = ModifierFlags::default();
        // PERF: the binder looked at the declarations.
        if tp
            .symbol()
            .check_flags()
            .intersects(CheckFlags::NO_MODIFIERS)
        {
            return flags;
        }
        for d in tp.symbol().declarations() {
            flags |= d.modifier_flags();
        }
        flags & (ModifierFlags::IN | ModifierFlags::OUT | ModifierFlags::CONST)
    }

    // Return true if the given type reference has a 'void' type argument for a covariant type parameter.
    // See comment at call in recursiveTypeRelatedTo for when this case matters.
    // Go: checker/relater.go:1502 hasCovariantVoidArgument
    pub fn has_covariant_void_argument(
        &self,
        type_arguments: &[TypeId],
        variances: &[VarianceFlags],
    ) -> bool {
        for (i, &v) in variances.iter().enumerate() {
            if v & VarianceFlags::VARIANCE_MASK == VarianceFlags::COVARIANT
                && type_arguments[i].flags().intersects(TypeFlags::VOID)
            {
                return true;
            }
        }
        false
    }

    // Go: checker/relater.go:1511 isSignatureAssignableTo
    pub fn is_signature_assignable_to(
        &mut self,
        source: SignatureId,
        target: SignatureId,
        ignore_return_types: bool,
    ) -> bool {
        self.compare_signatures_related(
            source,
            target,
            if ignore_return_types {
                SignatureCheckMode::IGNORE_RETURN_TYPES
            } else {
                SignatureCheckMode::NONE
            },
            false, /*reportErrors*/
            None,  /*errorReporter*/
            TypeComparer::Assignable,
            MapperId::NIL, /*reportUnreliableMarkers*/
        ) != Ternary::FALSE
    }

    // PORT: a nil Go `ErrorReporter` is `None`. Go only calls it when
    // `reportErrors` is true, and then it is never nil.
    // Go: checker/relater.go:1515 compareSignaturesRelated
    pub fn compare_signatures_related(
        &mut self,
        source: SignatureId,
        target: SignatureId,
        check_mode: SignatureCheckMode,
        report_errors: bool,
        mut error_reporter: Option<ErrorReporter>,
        compare_types: TypeComparer,
        report_unreliable_markers: MapperId,
    ) -> Ternary {
        let mut source = source;
        if source == target {
            return Ternary::TRUE;
        }
        if !(check_mode.intersects(SignatureCheckMode::STRICT_TOP_SIGNATURE)
            && self.is_top_signature(source))
            && self.is_top_signature(target)
        {
            return Ternary::TRUE;
        }
        if check_mode.intersects(SignatureCheckMode::STRICT_TOP_SIGNATURE)
            && self.is_top_signature(source)
            && !self.is_top_signature(target)
        {
            return Ternary::FALSE;
        }
        let target_count = self.get_parameter_count(target);
        let mut source_has_more_parameters = false;
        if !self.has_effective_rest_parameter(target) {
            if check_mode.intersects(SignatureCheckMode::STRICT_ARITY) {
                source_has_more_parameters = self.has_effective_rest_parameter(source)
                    || self.get_parameter_count(source) > target_count;
            } else {
                source_has_more_parameters = self.get_min_argument_count(source) > target_count;
            }
        }
        if source_has_more_parameters {
            if report_errors && !check_mode.intersects(SignatureCheckMode::STRICT_ARITY) {
                // the second condition should be redundant, because there is no error reporting when comparing signatures by strict arity
                // since it is only done for subtype reduction
                let min_argument_count = self.get_min_argument_count(source);
                let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                reporter(
                    self,
                    diag::Target_signature_provides_too_few_arguments_Expected_0_or_more_but_got_1,
                    args![min_argument_count, target_count],
                );
            }
            return Ternary::FALSE;
        }
        // PORT: Go `core.Same` compares slice identity (same length and same
        // backing array), not the elements. See `same_signature_type_parameters`.
        if !source.type_parameters().is_empty()
            && !self.same_signature_type_parameters(source, target)
        {
            source = self.instantiate_signature_in_context_of(
                source,
                target,
                InferenceContextId::NIL, /*inferenceContext*/
                compare_types,
            );
        }
        let source_count = self.get_parameter_count(source);
        let source_rest_type = self.get_non_array_rest_type(source);
        let target_rest_type = self.get_non_array_rest_type(target);
        if source_rest_type.is_some() || target_rest_type.is_some() {
            self.instantiate_type(
                if source_rest_type.is_some() {
                    source_rest_type
                } else {
                    target_rest_type
                },
                report_unreliable_markers,
            );
        }
        let mut kind = SyntaxKind::Unknown;
        let target_declaration = target.declaration();
        if target_declaration.is_some() {
            kind = target_declaration.kind();
        }
        let strict_variance = !check_mode.intersects(SignatureCheckMode::CALLBACK)
            && self.strict_function_types
            && kind != SyntaxKind::MethodDeclaration
            && kind != SyntaxKind::MethodSignature
            && kind != SyntaxKind::Constructor;
        let mut result = Ternary::TRUE;
        let source_this_type = self.get_this_type_of_signature(source);
        if source_this_type.is_some() && source_this_type != self.void_type {
            let target_this_type = self.get_this_type_of_signature(target);
            if target_this_type.is_some() {
                // void sources are assignable to anything.
                let mut related = Ternary::FALSE;
                if !strict_variance {
                    related = self.compare_types_by(
                        compare_types,
                        source_this_type,
                        target_this_type,
                        false, /*reportErrors*/
                    );
                }
                if related == Ternary::FALSE {
                    related = self.compare_types_by(
                        compare_types,
                        target_this_type,
                        source_this_type,
                        report_errors,
                    );
                }
                if related == Ternary::FALSE {
                    if report_errors {
                        let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                        reporter(
                            self,
                            diag::The_this_types_of_each_signature_are_incompatible,
                            args![],
                        );
                    }
                    return Ternary::FALSE;
                }
                result &= related;
            }
        }
        let param_count: i32 = if source_rest_type.is_some() || target_rest_type.is_some() {
            source_count.min(target_count)
        } else {
            source_count.max(target_count)
        };
        let rest_index: i32 = if source_rest_type.is_some() || target_rest_type.is_some() {
            param_count - 1
        } else {
            -1
        };
        for i in 0..param_count {
            let source_type = if i == rest_index {
                self.get_rest_or_any_type_at_position(source, i)
            } else {
                self.try_get_type_at_position(source, i)
            };
            let target_type = if i == rest_index {
                self.get_rest_or_any_type_at_position(target, i)
            } else {
                self.try_get_type_at_position(target, i)
            };
            if source_type.is_some()
                && target_type.is_some()
                && (source_type != target_type
                    || check_mode.intersects(SignatureCheckMode::STRICT_ARITY))
            {
                // In order to ensure that any generic type Foo<T> is at least co-variant with respect to T no matter
                // how Foo uses T, we need to relate parameters bi-variantly (given that parameters are input positions,
                // they naturally relate only contra-variantly). However, if the source and target parameters both have
                // function types with a single call signature, we know we are relating two callback parameters. In
                // that case it is sufficient to only relate the parameters of the signatures co-variantly because,
                // similar to return values, callback parameters are output positions. This means that a Promise<T>,
                // where T is used only in callback parameter positions, will be co-variant (as opposed to bi-variant)
                // with respect to T.
                let mut source_sig = SignatureId::NIL;
                let mut target_sig = SignatureId::NIL;
                if !check_mode.intersects(SignatureCheckMode::CALLBACK)
                    && !self.is_instantiated_generic_parameter(source, i)
                {
                    let non_nullable = self.get_non_nullable_type(source_type);
                    source_sig = self.get_single_call_signature(non_nullable);
                }
                if !check_mode.intersects(SignatureCheckMode::CALLBACK)
                    && !self.is_instantiated_generic_parameter(target, i)
                {
                    let non_nullable = self.get_non_nullable_type(target_type);
                    target_sig = self.get_single_call_signature(non_nullable);
                }
                let callbacks = source_sig.is_some()
                    && target_sig.is_some()
                    && self.get_type_predicate_of_signature(source_sig).is_nil()
                    && self.get_type_predicate_of_signature(target_sig).is_nil()
                    && self.get_type_facts(source_type, TypeFacts::IS_UNDEFINED_OR_NULL)
                        == self.get_type_facts(target_type, TypeFacts::IS_UNDEFINED_OR_NULL);
                let mut related = Ternary::FALSE;
                if callbacks {
                    related = self.compare_signatures_related(
                        target_sig,
                        source_sig,
                        (check_mode & SignatureCheckMode::STRICT_ARITY)
                            | if strict_variance {
                                SignatureCheckMode::STRICT_CALLBACK
                            } else {
                                SignatureCheckMode::BIVARIANT_CALLBACK
                            },
                        report_errors,
                        error_reporter.as_deref_mut().map(|r| r as ErrorReporter),
                        compare_types,
                        report_unreliable_markers,
                    );
                } else {
                    if !check_mode.intersects(SignatureCheckMode::CALLBACK) && !strict_variance {
                        related = self.compare_types_by(
                            compare_types,
                            source_type,
                            target_type,
                            false, /*reportErrors*/
                        );
                    }
                    if related == Ternary::FALSE {
                        related = self.compare_types_by(
                            compare_types,
                            target_type,
                            source_type,
                            report_errors,
                        );
                    }
                }
                // With strict arity, (x: number | undefined) => void is a subtype of (x?: number | undefined) => void
                if related != Ternary::FALSE
                    && check_mode.intersects(SignatureCheckMode::STRICT_ARITY)
                    && i >= self.get_min_argument_count(source)
                    && i < self.get_min_argument_count(target)
                    && self.compare_types_by(
                        compare_types,
                        source_type,
                        target_type,
                        false, /*reportErrors*/
                    ) != Ternary::FALSE
                {
                    related = Ternary::FALSE;
                }
                if related == Ternary::FALSE {
                    if report_errors {
                        let source_name = self.get_parameter_name_at_position(source, i);
                        let target_name = self.get_parameter_name_at_position(target, i);
                        let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                        reporter(
                            self,
                            diag::Types_of_parameters_0_and_1_are_incompatible,
                            args![source_name, target_name],
                        );
                    }
                    return Ternary::FALSE;
                }
                result &= related;
            }
        }
        if !check_mode.intersects(SignatureCheckMode::IGNORE_RETURN_TYPES) {
            // If a signature resolution is already in-flight, skip issuing a circularity error
            // here and just use the `any` type directly
            let target_return_type = self.get_non_circular_return_type_of_signature(target);
            if target_return_type == self.void_type || target_return_type == self.any_type {
                return result;
            }
            let source_return_type = self.get_non_circular_return_type_of_signature(source);
            // The following block preserves behavior forbidding boolean returning functions from being assignable to type guard returning functions
            let target_type_predicate = self.get_type_predicate_of_signature(target);
            if target_type_predicate.is_some() {
                let source_type_predicate = self.get_type_predicate_of_signature(source);
                if source_type_predicate.is_some() {
                    result &= self.compare_type_predicate_related_to(
                        source_type_predicate,
                        target_type_predicate,
                        report_errors,
                        error_reporter.as_deref_mut().map(|r| r as ErrorReporter),
                        compare_types,
                    );
                } else if target_type_predicate.kind() == TypePredicateKind::IDENTIFIER
                    || target_type_predicate.kind() == TypePredicateKind::THIS
                {
                    if report_errors {
                        let source_str = self.signature_to_string(source);
                        let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                        reporter(
                            self,
                            diag::Signature_0_must_be_a_type_predicate,
                            args![source_str],
                        );
                    }
                    return Ternary::FALSE;
                }
            } else {
                // When relating callback signatures, we still need to relate return types bi-variantly as otherwise
                // the containing type wouldn't be co-variant. For example, interface Foo<T> { add(cb: () => T): void }
                // wouldn't be co-variant for T without this rule.
                let mut related = Ternary::FALSE;
                if check_mode.intersects(SignatureCheckMode::BIVARIANT_CALLBACK) {
                    related = self.compare_types_by(
                        compare_types,
                        target_return_type,
                        source_return_type,
                        false, /*reportErrors*/
                    );
                }
                if related == Ternary::FALSE {
                    related = self.compare_types_by(
                        compare_types,
                        source_return_type,
                        target_return_type,
                        report_errors,
                    );
                }
                result &= related;
                if result == Ternary::FALSE && report_errors {
                    // The errors reported here serve as markers that trigger error chain reduction in the (*Relater).reportError
                    // method. The markers are elided in the final diagnostic chain and never actually reported.
                    let message: &'static crate::diagnostics::Message;
                    let source_is_construct = source.flags().intersects(SignatureFlags::CONSTRUCT);
                    if source.parameters().is_empty() && target.parameters().is_empty() {
                        message = if source_is_construct {
                            diag::Construct_signatures_with_no_arguments_have_incompatible_return_types_0_and_1
                        } else {
                            diag::Call_signatures_with_no_arguments_have_incompatible_return_types_0_and_1
                        };
                    } else {
                        message = if source_is_construct {
                            diag::Construct_signature_return_types_0_and_1_are_incompatible
                        } else {
                            diag::Call_signature_return_types_0_and_1_are_incompatible
                        };
                    }
                    let source_str = self.type_to_string_exported(source_return_type);
                    let target_str = self.type_to_string_exported(target_return_type);
                    let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                    reporter(self, message, args![source_str, target_str]);
                }
            }
        }
        result
    }

    // Go: checker/relater.go:1698 compareTypePredicateRelatedTo
    pub fn compare_type_predicate_related_to(
        &mut self,
        source: TypePredicateId,
        target: TypePredicateId,
        report_errors: bool,
        mut error_reporter: Option<ErrorReporter>,
        compare_types: TypeComparer,
    ) -> Ternary {
        if source.kind() != target.kind() {
            if report_errors {
                let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                reporter(self, diag::A_this_based_type_guard_is_not_compatible_with_a_parameter_based_type_guard, args![]);
                let source_str = self.type_predicate_to_string(source);
                let target_str = self.type_predicate_to_string(target);
                reporter(
                    self,
                    diag::Type_predicate_0_is_not_assignable_to_1,
                    args![source_str, target_str],
                );
            }
            return Ternary::FALSE;
        }
        if source.kind() == TypePredicateKind::IDENTIFIER
            || source.kind() == TypePredicateKind::ASSERTS_IDENTIFIER
        {
            if source.parameter_index() != target.parameter_index() {
                if report_errors {
                    let reporter = error_reporter.as_deref_mut().expect("call of nil func");
                    reporter(
                        self,
                        diag::Parameter_0_is_not_in_the_same_position_as_parameter_1,
                        args![source.parameter_name(), target.parameter_name()],
                    );
                    let source_str = self.type_predicate_to_string(source);
                    let target_str = self.type_predicate_to_string(target);
                    reporter(
                        self,
                        diag::Type_predicate_0_is_not_assignable_to_1,
                        args![source_str, target_str],
                    );
                }
                return Ternary::FALSE;
            }
        }
        let related: Ternary = if source.type_() == target.type_() {
            Ternary::TRUE
        } else if source.type_().is_some() && target.type_().is_some() {
            self.compare_types_by(compare_types, source.type_(), target.type_(), report_errors)
        } else {
            Ternary::FALSE
        };
        if related == Ternary::FALSE && report_errors {
            let source_str = self.type_predicate_to_string(source);
            let target_str = self.type_predicate_to_string(target);
            let reporter = error_reporter.as_deref_mut().expect("call of nil func");
            reporter(
                self,
                diag::Type_predicate_0_is_not_assignable_to_1,
                args![source_str, target_str],
            );
        }
        related
    }

    // Returns true if `s` is `(...args: A) => R` where `A` is `any`, `any[]`, `never`, or `never[]`, and `R` is `any` or `unknown`.
    // Go: checker/relater.go:1731 isTopSignature
    pub fn is_top_signature(&mut self, s: SignatureId) -> bool {
        let this_parameter = s.this_parameter();
        if s.type_parameters().is_empty()
            && (this_parameter.is_nil() || {
                let this_type = self.get_type_of_parameter(this_parameter);
                self.is_type_any(this_type)
            })
            && s.parameters().len() == 1
            && self.signature_has_rest_parameter(s)
        {
            let first_parameter = s.parameters()[0];
            let param_type = self.get_type_of_parameter(first_parameter);
            let rest_type = if self.is_array_type(param_type) {
                self.get_type_arguments(param_type)[0]
            } else {
                param_type
            };
            return rest_type
                .flags()
                .intersects(TypeFlags::ANY | TypeFlags::NEVER)
                && {
                    let return_type = self.get_return_type_of_signature(s);
                    return_type.flags().intersects(TypeFlags::ANY_OR_UNKNOWN)
                };
        }
        false
    }

    // Return the number of parameters in a signature. The rest parameter, if present, counts as one
    // parameter. For example, the parameter count of (x: number, y: number, ...z: string[]) is 3 and
    // the parameter count of (x: number, ...args: [number, ...string[], boolean])) is also 3. In the
    // latter example, the effective rest type is [...string[], boolean].
    // Go: checker/relater.go:1749 getParameterCount
    pub fn get_parameter_count(&mut self, signature: SignatureId) -> i32 {
        let length = signature.parameters().len() as i32;
        if self.signature_has_rest_parameter(signature) {
            let last = last_parameter(signature);
            let rest_type = self.get_type_of_symbol(last);
            if self.is_tuple_type(rest_type) {
                let tuple = rest_type.target_tuple_type();
                return length + tuple.fixed_length()
                    - if tuple.combined_flags().intersects(ElementFlags::VARIABLE) {
                        0
                    } else {
                        1
                    };
            }
        }
        length
    }

    // Go: checker/relater.go:1760 getMinArgumentCount
    pub fn get_min_argument_count(&mut self, signature: SignatureId) -> i32 {
        self.get_min_argument_count_ex(signature, MinArgumentCountFlags::NONE)
    }

    // Go: checker/relater.go:1764 getMinArgumentCountEx
    pub fn get_min_argument_count_ex(
        &mut self,
        signature: SignatureId,
        flags: MinArgumentCountFlags,
    ) -> i32 {
        let slot = signature.resolved_min_argument_count();
        if (flags & MinArgumentCountFlags::VOID_IS_NON_OPTIONAL).0 == 0 {
            let resolved = self.get(slot);
            if resolved != 0 {
                return resolved as i32 - 1;
            }
        }
        let light = self.begin_light();
        let (mut count, is_resolved) = self.compute_min_argument_count(signature, flags);
        if is_resolved {
            count = self.set(slot, count as u32 + 1) as i32 - 1;
        }
        self.end_light(light);
        count
    }

    /// Go `getMinArgumentCountEx` without `resolvedMinArgumentCount`, and
    /// whether Go keeps the count there.
    fn compute_min_argument_count(
        &mut self,
        signature: SignatureId,
        flags: MinArgumentCountFlags,
    ) -> (i32, bool) {
        let strong_arity_for_untyped_js =
            flags & MinArgumentCountFlags::STRONG_ARITY_FOR_UNTYPED_JS;
        let void_is_non_optional = flags & MinArgumentCountFlags::VOID_IS_NON_OPTIONAL;
        let mut min_argument_count: i32 = -1;
        if self.signature_has_rest_parameter(signature) {
            let parameters_len = signature.parameters().len();
            let last = last_parameter(signature);
            let rest_type = self.get_type_of_symbol(last);
            if self.is_tuple_type(rest_type) {
                let tuple = rest_type.target_tuple_type();
                let first_optional_index: i32 = tuple
                    .element_infos()
                    .iter()
                    .position(|info| !info.flags().intersects(ElementFlags::REQUIRED))
                    .map_or(-1, |i| i as i32);
                let mut required_count = first_optional_index;
                if first_optional_index < 0 {
                    required_count = tuple.fixed_length();
                }
                if required_count > 0 {
                    min_argument_count = parameters_len as i32 - 1 + required_count;
                }
            }
        }
        if min_argument_count == -1 {
            if strong_arity_for_untyped_js.0 == 0
                && signature
                    .flags()
                    .intersects(SignatureFlags::IS_UNTYPED_SIGNATURE_IN_JS_FILE)
            {
                return (0, false);
            }
            min_argument_count = signature.min_argument_count();
        }
        if void_is_non_optional.0 != 0 {
            return (min_argument_count, false);
        }
        let mut i = min_argument_count - 1;
        while i >= 0 {
            let t = self.get_type_at_position(signature, i);
            if !self.some_type(t, &mut |c: &mut Checker, t: TypeId| {
                t.flags().intersects(TypeFlags::VOID)
            }) {
                break;
            }
            min_argument_count = i;
            i -= 1;
        }
        (min_argument_count, true)
    }

    // Go: checker/relater.go:1805 hasEffectiveRestParameter
    pub fn has_effective_rest_parameter(&mut self, signature: SignatureId) -> bool {
        if self.signature_has_rest_parameter(signature) {
            let last = last_parameter(signature);
            let rest_type = self.get_type_of_symbol(last);
            return !self.is_tuple_type(rest_type)
                || rest_type
                    .target()
                    .as_tuple_type()
                    .combined_flags()
                    .intersects(ElementFlags::VARIABLE);
        }
        false
    }

    // Go: checker/relater.go:1813 getTypeAtPosition
    pub fn get_type_at_position(&mut self, signature: SignatureId, pos: i32) -> TypeId {
        let t = self.try_get_type_at_position(signature, pos);
        if t.is_some() {
            return t;
        }
        self.any_type
    }

    // Go: checker/relater.go:1821 tryGetTypeAtPosition
    pub fn try_get_type_at_position(&mut self, signature: SignatureId, pos: i32) -> TypeId {
        let param_count = signature.parameters().len() as i32
            - if self.signature_has_rest_parameter(signature) {
                1
            } else {
                0
            };
        if pos < param_count {
            // PORT: Go indexes with the int `pos`, so a negative one (an API
            // argument index) panics with the runtime text.
            if pos < 0 {
                crate::core::go_panic(format!("runtime error: index out of range [{pos}]"));
            }
            let parameter = signature.parameters()[pos as usize];
            return self.get_type_of_parameter(parameter);
        }
        if self.signature_has_rest_parameter(signature) {
            // We want to return the value undefined for an out of bounds parameter position,
            // so we need to check bounds here before calling getIndexedAccessType (which
            // otherwise would return the type 'undefined').
            let rest_parameter = signature.parameters()[param_count as usize];
            let rest_type = self.get_type_of_symbol(rest_parameter);
            let index = pos - param_count;
            if !self.is_tuple_type(rest_type)
                || rest_type
                    .target()
                    .as_tuple_type()
                    .combined_flags()
                    .intersects(ElementFlags::VARIABLE)
                || index < rest_type.target().fixed_length()
            {
                let index_type = self.get_number_literal_type(crate::jsnum::Number(index as f64));
                return self.get_indexed_access_type(rest_type, index_type);
            }
        }
        TypeId::NIL
    }

    // Return the rest type at the given position, transforming `any[]` into just `any`. We do this because
    // in signatures we want `any[]` in a rest position to be compatible with anything, but `any[]` isn't
    // assignable to tuple types with required elements.
    // Go: checker/relater.go:1842 getRestOrAnyTypeAtPosition
    pub fn get_rest_or_any_type_at_position(&mut self, source: SignatureId, pos: i32) -> TypeId {
        let rest_type = self.get_rest_type_at_position(source, pos, false);
        if rest_type.is_some() {
            let element_type = self.get_element_type_of_array_type(rest_type);
            if element_type.is_some() && self.is_type_any(element_type) {
                return self.any_type;
            }
        }
        rest_type
    }

    // Go: checker/relater.go:1852 getRestTypeAtPosition
    pub fn get_rest_type_at_position(
        &mut self,
        source: SignatureId,
        pos: i32,
        readonly: bool,
    ) -> TypeId {
        let parameter_count = self.get_parameter_count(source);
        let min_argument_count = self.get_min_argument_count(source);
        let rest_type = self.get_effective_rest_type(source);
        if rest_type.is_some() && pos >= parameter_count - 1 {
            if pos == parameter_count - 1 {
                return rest_type;
            } else {
                let number_type = self.number_type;
                let element_type = self.get_indexed_access_type(rest_type, number_type);
                return self.create_array_type(element_type);
            }
        }
        let length = parameter_count - pos;
        if length <= 0 {
            return self.create_tuple_type_ex(&[], &[], readonly);
        }
        let length = length as usize;
        let mut types: Vec<TypeId> = vec![TypeId::NIL; length];
        let mut infos: Vec<TupleElementInfo> = vec![TupleElementInfo::default(); length];
        for i in 0..length {
            let flags: ElementFlags;
            let position = i as i32 + pos;
            if rest_type.is_nil() || i < length - 1 {
                types[i] = self.get_type_at_position(source, position);
                flags = if position < min_argument_count {
                    ElementFlags::REQUIRED
                } else {
                    ElementFlags::OPTIONAL
                };
            } else {
                types[i] = rest_type;
                flags = ElementFlags::VARIADIC;
            }
            let labeled_declaration = self.get_nameable_declaration_at_position(source, position);
            infos[i] = TupleElementInfo::new(&self.heap, flags, labeled_declaration);
        }
        self.create_tuple_type_ex(&types, &infos, readonly)
    }
}
