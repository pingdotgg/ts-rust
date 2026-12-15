//! A memo for a conditional type that looks for one member of a union by its
//! tag. Not in Go.
//!
//! An RPC group of Effect is a union of n types `Rpc<"name", Payload, ..>`.
//! `R extends Rpc<Tag, infer Payload, ..> ? Payload : never` is asked for each
//! of the n names, so Go makes n * n pairs: it infers the payload from a
//! member, puts it into `Rpc<Tag, Payload, ..>`, and compares the two. But for n
//! pairs the tags differ, and the result is `never`.
//!
//! The memo knows this result (`decides`), and it does what else Go does. The
//! inference reads only the member, so what it gave for one tag is right for
//! each other one: two pairs of the same member that did the same work show how
//! many instantiations Go counts for it.

use crate::prelude::*;
use smallvec::SmallVec;

// PERF: a small union is done before the memo pays.
const MIN_MEMBERS: usize = 8;

type Types = SmallVec<[TypeId; 8]>;

/// A conditional type `T extends I<Tag, infer A, ..> ? X : never` whose extends
/// type depends on no other outer type parameter than `Tag`.
#[derive(Clone, Copy)]
struct TagTest {
    /// The generic class or interface `I`.
    target: TypeId,
    /// The place of `Tag` in the type arguments of `I`.
    argument: usize,
    /// The place of `Tag` in the outer type parameters.
    parameter: usize,
}

/// What Go did for a member of the union and another tag.
#[derive(Clone, Copy)]
struct Pair {
    /// `I<Tag, A, ..>` with the types that were inferred from the member.
    extends_type: TypeId,
    /// The tag of the member, as a regular type.
    tag: TypeId,
    /// The instantiations before the comparison, and their greatest depth.
    count: u32,
    depth: usize,
    /// The instantiations of the comparison when `extends_type` is new.
    count_of_new: Option<u32>,
    /// `lazy::changes`. Not in a store: there it has read final values only.
    changes: u64,
    /// The pair before it did the same.
    repeats: bool,
}

/// The last comparison of `get_conditional_type`, when the answer was no.
#[derive(Clone, Copy, Default)]
pub struct Compared {
    pub extends_type: TypeId,
    /// What the comparison and the permissive form of `extends_type` did.
    pub work: Work,
}

/// The effects of some code: instantiations, new symbols and signatures, and
/// `lazy::touches`.
#[derive(Clone, Copy, Default)]
pub struct Work {
    instantiations: u32,
    members: u32,
    touches: u64,
}

impl std::ops::Sub for Work {
    type Output = Work;
    fn sub(self, before: Work) -> Work {
        Work {
            instantiations: self.instantiations - before.instantiations,
            members: self.members - before.members,
            touches: self.touches - before.touches,
        }
    }
}

#[derive(Default)]
pub struct TagMemo {
    tests: FxHashMap<ConditionalRootId, Option<TagTest>>,
    pairs: FxHashMap<(ConditionalRootId, TypeId), Pair>,
    pub compared: Compared,
}

/// A conditional type that goes over a union.
pub struct TagLoop {
    root: ConditionalRootId,
    type_arguments: Types,
    /// None before the first comparison with this root.
    test: Option<TagTest>,
    /// The extends type is made for the tag of this loop.
    has_extends_type: bool,
}

impl ObjectFlags {
    /// Not in Go, only in fast mode. The instantiations of a comparison with
    /// this type reference are counted. Who compares it again adds none.
    const IS_COUNTED: ObjectFlags = ObjectFlags(1 << 31);
}

/// `T extends I<..> ? X : never`. PERF: most conditional types end here.
fn has_tag_shape(node: Node) -> bool {
    skip_type_parentheses(node.false_type()).kind() == SyntaxKind::NeverKeyword
        && is_type_reference_node(node.extends_type())
        && !node.extends_type().type_arguments().is_empty()
}

fn is_tag(t: TypeId) -> bool {
    t.flags() & (TypeFlags::STRING_LITERAL | TypeFlags::ENUM_LITERAL) == TypeFlags::STRING_LITERAL
}

fn is_plain_reference(t: TypeId) -> bool {
    t.object_flags().intersects(ObjectFlags::REFERENCE)
        && t.as_type_reference().node().is_nil()
        && t.target()
            .object_flags()
            .intersects(ObjectFlags::CLASS_OR_INTERFACE)
}

impl Checker {
    /// The memo for the members of `union`, or None when it has no use for the
    /// conditional type `root` with these type arguments.
    pub fn tag_loop(
        &mut self,
        root: ConditionalRootId,
        type_arguments: &[TypeId],
        union: TypeId,
        for_constraint: bool,
    ) -> Option<TagLoop> {
        if for_constraint
            || !union.flags().intersects(TypeFlags::UNION)
            || union.types().len() < MIN_MEMBERS
            || !has_tag_shape(root.node())
        {
            return None;
        }
        let test = self.tag_memo.tests.get(&root).copied();
        let has_use =
            test.is_none_or(|test| test.is_some_and(|test| is_tag(type_arguments[test.parameter])));
        if !has_use
            || self.tracer.is_some()
            || !self.skip_direct_inference_nodes.is_empty()
            || self.conditional_constraint_depth != 0
            || self.find_active_mapper(self.permissive_mapper) != -1
        {
            return None;
        }
        Some(TagLoop {
            root,
            type_arguments: Types::from_slice(type_arguments),
            test: test.flatten(),
            has_extends_type: false,
        })
    }

    /// `evaluate`, which gives the conditional type for the member `t`.
    pub fn map_tagged_member(
        &mut self,
        tags: &mut TagLoop,
        t: TypeId,
        evaluate: impl FnOnce(&mut Self) -> TypeId,
    ) -> TypeId {
        let key = (tags.root, t);
        let last = self.tag_memo.pairs.get(&key).copied();
        if let Some(last) = last
            && last.repeats
            && self.repeat_pair(tags, t, &last)
        {
            return self.never_type;
        }
        let stack = self.instantiation_stack.len();
        let outer = std::mem::replace(&mut self.deepest_instantiation, stack);
        let flags = std::mem::take(&mut self.reliability_flags);
        self.tag_memo.compared = Compared::default();
        let (count, types) = (self.instantiation_count, self.type_count);
        let (work, others) = (self.tag_work(), self.other_effects());
        let changes = lazy::changes();
        let frame = self.begin();
        let result = evaluate(self);
        // The end notes a read when the frame depends on an older one, or when
        // another thread was the first with one of its values.
        let reads = self.unfinished_reads();
        self.end(frame);
        let is_final = reads == self.unfinished_reads();
        let deepest = self.deepest_instantiation;
        self.deepest_instantiation = deepest.max(outer);
        let is_reliable = self.reliability_flags == RelationComparisonResult::NONE;
        self.reliability_flags |= flags;
        let Compared {
            extends_type,
            work: comparison,
        } = self.tag_memo.compared;
        if extends_type.is_nil() {
            return result;
        }
        let is_new = self.count_comparison(extends_type);
        let whole = self.tag_work() - work;
        let work = whole - comparison;
        if result != self.never_type
            || !is_reliable
            || !is_final
            || deepest >= 100
            || others != self.other_effects()
            // An expression that is checked starts the count again.
            || self.instantiation_count.wrapping_sub(count) != whole.instantiations
            || !self.has_frames() && {
                // Nothing was read without a value but the slots of the new
                // inference context, and the only new type is `extends_type`.
                // So no value that somebody computes now decides something.
                let new_types = self.type_count - types;
                let slots = 2 * tags.root.infer_type_parameters().len() as u64;
                work.members != 0
                    || work.touches != slots + u64::from(new_types)
                    || lazy::changes() != changes
                    || !crate::fast_mode::enabled()
                        && new_types != 0
                        && (new_types != 1
                            || extends_type.number() != self.type_ids.id(self.type_count))
            }
        {
            return result;
        }
        let Some(tag) = self.decides(tags, t, extends_type) else {
            return result;
        };
        let count_of_new = last.and_then(|last| last.count_of_new);
        let mut pair = Pair {
            extends_type,
            tag,
            count: work.instantiations,
            depth: deepest - stack,
            count_of_new: if is_new {
                count_of_new.max(Some(comparison.instantiations))
            } else {
                count_of_new
            },
            changes: if self.has_frames() { 0 } else { changes },
            repeats: false,
        };
        pair.repeats = last.is_some_and(|last| {
            (last.count, last.depth, last.changes) == (pair.count, pair.depth, pair.changes)
        });
        self.tag_memo.pairs.insert(key, pair);
        result
    }

    /// The tag of the member `t`, when it is not the one of the loop, and each
    /// other tag makes the answer of the comparison with `extends_type` no.
    ///
    /// Go compares two references to `I` by their type arguments
    /// (relater.go:3854), in this order: it goes to a base type when `I` has no
    /// members (checker.go:28712), it needs the variances, a variance that is
    /// not reliable or a `void` lets it compare the members, and then one
    /// argument that is not related decides.
    fn decides(&mut self, tags: &mut TagLoop, t: TypeId, extends_type: TypeId) -> Option<TypeId> {
        if tags.test.is_none() {
            tags.test = self.tag_test(tags.root);
        }
        let test = tags.test?;
        if !t.object_flags().intersects(ObjectFlags::REFERENCE)
            || t.target() != test.target
            || !is_plain_reference(extends_type)
            || extends_type.target() != test.target
        {
            return None;
        }
        let symbol = test.target.symbol();
        let variances = self.get_final(self.variance_links(symbol).variances());
        let extends_arguments = self.get_type_arguments(extends_type);
        let tag = self.get_type_arguments(t)[test.argument];
        let tag = self.get_regular_type_of_literal_type(tag);
        let loop_tag = tags.type_arguments[test.parameter];
        let is_measured = variances.len() > test.argument
            && variances
                .iter()
                .all(|v| !v.intersects(VarianceFlags::ALLOWS_STRUCTURAL_FALLBACK))
            && matches!(
                variances[test.argument] & VarianceFlags::VARIANCE_MASK,
                VarianceFlags::COVARIANT | VarianceFlags::CONTRAVARIANT | VarianceFlags::INVARIANT
            );
        (is_measured
            && is_tag(tag)
            && is_tag(loop_tag)
            && tag != self.get_regular_type_of_literal_type(loop_tag)
            && extends_arguments[test.argument] == loop_tag
            && !extends_arguments
                .iter()
                .any(|t| t.flags().intersects(TypeFlags::VOID))
            && self.get_permissive_instantiation(t) == t
            && self.get_permissive_instantiation(extends_type) == extends_type
            && !self.get_members_of_symbol(symbol).is_empty())
        .then_some(tag)
    }

    /// Does what Go does for the member `t`, whose last pair is `pair`, when the
    /// tag of the loop is another one than its own. The result is `never`.
    fn repeat_pair(&mut self, tags: &mut TagLoop, t: TypeId, pair: &Pair) -> bool {
        let Some(test) = tags.test else {
            return false;
        };
        let tag = tags.type_arguments[test.parameter];
        let depth = self.instantiation_stack.len() + pair.depth;
        let count = self.instantiation_count + pair.count + pair.count_of_new.unwrap_or(0);
        if self.get_regular_type_of_literal_type(tag) == pair.tag
            || depth >= 100
            || count >= 5_000_000
            || !self.has_frames() && lazy::changes() != pair.changes
        {
            return false;
        }
        if !tags.has_extends_type {
            tags.has_extends_type = true;
            self.with_tag(tags.root.extends_type(), test, tag);
        }
        let extends_type = self.with_tag(pair.extends_type, test, tag);
        if crate::fast_mode::enabled() {
            if !extends_type
                .object_flags()
                .intersects(ObjectFlags::IS_COUNTED)
            {
                let Some(count) = pair.count_of_new else {
                    return false;
                };
                self.add_instantiations(count);
                self.count_comparison(extends_type);
            }
            self.relation_of(RelationKind::Assignable)
                .borrow_mut()
                .add_skipped(1);
            self.add_instantiations(pair.count);
        } else {
            self.add_instantiations(pair.count);
            let permissive_check = self.get_permissive_instantiation(t);
            let permissive_extends = self.get_permissive_instantiation(extends_type);
            let is_related = self.is_type_assignable_to(permissive_check, permissive_extends);
            debug_assert!(!is_related);
        }
        if !tags.root.infer_type_parameters().is_empty() {
            // `get_inferred_type`
            self.clear_active_mapper_caches();
        }
        // Nothing that keeps an answer (`Checker::effects`) counts this again.
        lazy::touch();
        self.deepest_instantiation = self.deepest_instantiation.max(depth);
        true
    }

    #[inline]
    pub fn tag_work(&self) -> Work {
        Work {
            instantiations: self.total_instantiation_count,
            members: self.symbol_count + self.signature_count,
            touches: lazy::touches(),
        }
    }

    /// The instantiations of a comparison with `extends_type` are counted now.
    /// True when they were not.
    fn count_comparison(&self, extends_type: TypeId) -> bool {
        let is_new = !extends_type
            .object_flags()
            .intersects(ObjectFlags::IS_COUNTED);
        if is_new && crate::fast_mode::enabled() {
            extends_type.add_object_flags(ObjectFlags::IS_COUNTED, self.has_frames());
        }
        is_new
    }

    /// The type reference `t` with another tag.
    fn with_tag(&mut self, t: TypeId, test: TagTest, tag: TypeId) -> TypeId {
        let mut type_arguments = Types::from_slice(&self.get_type_arguments(t));
        type_arguments[test.argument] = tag;
        self.create_type_reference(test.target, &type_arguments)
    }

    fn add_instantiations(&mut self, count: u32) {
        self.instantiation_count += count;
        self.total_instantiation_count += count;
    }

    fn tag_test(&mut self, root: ConditionalRootId) -> Option<TagTest> {
        if let Some(&test) = self.tag_memo.tests.get(&root) {
            return test;
        }
        let test = self.find_tag_test(root);
        self.tag_memo.tests.insert(root, test);
        test
    }

    /// After a comparison: then all that it reads is known.
    fn find_tag_test(&mut self, root: ConditionalRootId) -> Option<TagTest> {
        let extends_type = root.extends_type();
        if !is_plain_reference(extends_type) {
            return None;
        }
        let mut test = None;
        for (argument, &t) in self.get_type_arguments(extends_type).iter().enumerate() {
            if self.is_free_of_outer_types(root, t) {
                continue;
            }
            let parameter = root.outer_type_parameters().iter().position(|&p| p == t)?;
            if t == root.check_type() || test.is_some() {
                return None;
            }
            test = Some(TagTest {
                target: extends_type.target(),
                argument,
                parameter,
            });
        }
        for &p in root.infer_type_parameters().iter() {
            let constraint = self.get_constraint_of_type_parameter(p);
            if constraint.is_some() && self.could_contain_type_variables(constraint) {
                return None;
            }
        }
        test
    }

    /// True when `t`, a part of the extends type of `root`, has no type
    /// parameters but its own ones (`infer`).
    fn is_free_of_outer_types(&mut self, root: ConditionalRootId, t: TypeId) -> bool {
        !self.could_contain_type_variables(t)
            || root.infer_type_parameters().contains(&t)
            || is_plain_reference(t)
                && self
                    .get_type_arguments(t)
                    .into_iter()
                    .all(|t| self.is_free_of_outer_types(root, t))
    }
}
