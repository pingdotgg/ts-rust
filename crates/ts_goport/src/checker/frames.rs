//! Frames: they tell which lazy facts are final. Not in Go.
//!
//! A fact is a value that the checker computes when it is read for the first
//! time, and then keeps: the type of a symbol, the members of a type, the
//! result of a comparison. The code that computes one can read *unfinished
//! state*: a type that is being resolved, the contextual type of an outer
//! expression, a comparison that is assumed to be true. Its result is then
//! right for the computation that it is a part of, but nobody else may have
//! it before that one ends.
//!
//! The rules for all code:
//! 1. A fact is read with `get` and written with `set`.
//! 2. A read of unfinished state calls `depends_on`, or `sees_unfinished` when
//!    a memo of exact mode can have its result.
//! 3. A computation that stops at a limit calls `never_final`.
//!
//! `begin` and `finish` go around the computation of a fact. They keep apart
//! what this fact depends on and what its caller has read before. A fact
//! without them is also right, but it depends on all that its caller read.
//!
//! How it works, and what a lost computation is: `goport_cell::frames`.
//!
//! With frames off (exact mode, `Frames::new`) the checker shares nothing.
//! Each fact goes to its slot at once, as in Go. Then two counters
//! (`goport_cell::lazy`) tell a memo whether it can keep a result. The slots
//! move them, so the code that computes a fact is the same in both modes.
//! What a memo asks: `Checker::touches`.
//!
//! With frames on, other threads see the slots. A final value goes out with a
//! compare-and-swap. The first value wins, and `set` and `finish` give back
//! the winner. The values that wait for the end of an outer computation go
//! out in one step (`Checker::publish`).
//!
//! A computation whose slot has another value at its end is lost. It leaves
//! nothing: no private value, no error and no other change of the job
//! (`FileJob::undo`). Its caller goes on as if the value had been there before.
//! But the facts inside of it that are public stay, and so do their errors.
//! An error is one more value of the computation that has found it (`Report`).
//!
//! To find a wrong fact (`store_stats.rs` has the counts):
//! - `GOPORT_STORE_PRIVATE=<kind>,<kind>`: each thread keeps its own values of
//!   these kinds, for one file. The names are those of `Place`, and `Field44`
//!   is the facts in an object at offset 44.
//! - `GOPORT_STORE_PAUSE=<seed>[:<level>]`, in a build with the feature
//!   `stress`: the threads stop at random places (`goport_cell::stress`).
//!   Level 6 to 10 is for a small program.
//! - `GOPORT_STORE_LOSE=<count>`, in the same build: one of `count` statements
//!   is lost for no reason. It runs again and must find the same errors.

use crate::checker::asks::Asks;
use crate::checker::checker_p01::{
    AssignmentReducedKey, CachedSignatureKey, CachedTypeKey, DiscriminatedContextualTypeKey,
    EnumRelationKey, FlowLoopKey, InstantiationExpressionKey, IterationTypesKey, NarrowedTypeKey,
    PropertiesTypesKey, ResolutionMark, ReverseMappedTypeKey, UnionOfUnionKey,
};
use crate::checker::checker_p21::SHOWS_PART;
use crate::checker::costs::Costs;
use crate::checker::file_job::Visible;
use crate::checker::job_order::Loops;
use crate::checker::nodebuilder_impl_p1::CompositeTypeCacheIdentity;
use crate::checker::relater_p1::{CacheKeyMap, RelationKey, RelationKind, fold_mul, without_maker};
use crate::checker::store_stats::Stats;
use crate::checker::tables::{Instantiations, Table};
use crate::modulespecifiers::host::{forget_lookups, lookup_count};
use crate::prelude::*;
use crate::switch::OfThreads;
use goport_cell::cost::{CostId, value_of};
use goport_cell::fact::{Fact, Write, commit, wait_for};
pub use goport_cell::frames::{ASKED, FINAL, Time};
use goport_cell::frames::{Ended, Group, Private, Statement};
use goport_cell::list::{Grow, List, Word};
use goport_cell::store_only::HAS_STORE;
use goport_cell::stress::{Place as Pause, pause_at};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

/// The slot of a fact: a field of an object, or a key of a map. Nil means
/// that the fact is not computed.
pub trait Slot: Copy {
    type Value: Word;
    /// A read of the slot without a value counts (`Checker::touches`).
    const COUNTS_NIL: bool = false;
    /// The value that all threads see. A nil value is the same as none. `read`
    /// gets the cost of the value (`costs.rs`).
    fn look(self, c: &Checker, read: impl FnOnce(CostId)) -> Option<Self::Value>;
    /// `look`. The running computation reads the value.
    #[inline(always)]
    fn load(self, c: &Checker) -> Option<Self::Value> {
        self.look(c, |id| c.read_cost(self.code(), id))
    }
    /// Writes the value into a slot that no other thread sees. A write of a
    /// value that Go keeps for later counts (`goport_cell::lazy`).
    fn store(self, c: &mut Checker, value: Self::Value);

    // For a slot that other threads see.
    /// True when `look` has found nothing because another thread commits a
    /// group with this slot now, or did it a moment ago. Who has seen another
    /// value of that group must see this one, too. Or the value has a cost.
    /// Never when `look` does what `wait` does.
    #[inline(always)]
    fn is_held(self, _: &Checker) -> bool {
        false
    }
    /// As `look`, after that commit.
    fn wait(self, _: &Checker, _: impl FnOnce(CostId)) -> Self::Value {
        Self::Value::from_bits(0)
    }
    /// The commit of a group, step 1: the part of the value that decides which
    /// thread is the first. `None` when all threads write equal values. It
    /// makes the objects that `fill` needs.
    fn write(self, _: &Checker, _: Self::Value) -> Option<Write<'static>> {
        None
    }
    /// Step 2: what other threads can read before the values of step 1 are
    /// there. It only stores (`fact::commit`): a panic here stops all threads.
    fn fill(self, _: &Checker, _: Self::Value) {}
    /// Step 3, after all values of the group.
    fn complete(self, _: &mut Checker, _: Self::Value) {}
    /// All steps for one value. Gives back the value that the slot has then.
    /// `Err`: it is another one, of a thread that was faster.
    fn publish(self, c: &mut Checker, value: Self::Value) -> Result<Self::Value, Self::Value>;

    /// True when the slot can have a cost with its value (`costs.rs`).
    fn keeps_cost(self, _: &Checker) -> bool {
        false
    }
    /// Who reads the value must know what its computation has asked for
    /// (`asks.rs`).
    const HAS_READERS: bool = true;
    /// False when the slot has no word for the value, and so none for a cost.
    const HAS_ROOM: bool = true;
    /// The value as its cost has it.
    #[inline(always)]
    fn word_in_cost(self, _: &Checker, value: Self::Value) -> u32 {
        value.to_bits()
    }
    /// `publish`, for a value with a cost and a slot without room for it.
    fn publish_apart(
        self,
        c: &mut Checker,
        value: Self::Value,
        cost: CostId,
    ) -> Result<Self::Value, Self::Value> {
        c.keep_apart(self.code(), cost);
        Ok(value)
    }

    /// The slot, as a value for the private list.
    fn place(self) -> Place;
    /// A number that no other slot has. It is exact for a slot in an object,
    /// and 64 bits of a hash for the key of a map.
    fn code(self) -> u64;
}

/// The result of `Slot::publish`, when the slot has `winner` now.
#[inline(always)]
fn first<T: Word>(winner: T, value: T) -> Result<T, T> {
    if winner.to_bits() == value.to_bits() {
        Ok(winner)
    } else {
        Err(winner)
    }
}

/// The value in both cases.
#[inline(always)]
fn either<T>(result: Result<T, T>) -> T {
    match result {
        Ok(value) | Err(value) => value,
    }
}

/// The code of the slot of this kind in `object`.
#[inline(always)]
fn object_code(kind: Kind, object: u32) -> u64 {
    // A field has its address, which is less than 2^56.
    (kind as u64 + 1) << 56 | u64::from(object)
}

/// The code of a key of two objects and up to 32 bits more.
#[inline(always)]
fn pair_code(kind: Kind, a: u32, b: u32, more: u32) -> u64 {
    fold_mul(u64::from(a) | u64::from(b) << 32, object_code(kind, more))
}

/// The code of a key that is a hash.
#[inline(always)]
fn hash_code(kind: Kind, key: CacheHashKey) -> u64 {
    key.lo.wrapping_add(object_code(kind, 0))
}

impl<T: Word> Slot for Fact<T> {
    type Value = T;
    const COUNTS_NIL: bool = true;
    #[inline(always)]
    fn look(self, _: &Checker, _: impl FnOnce(CostId)) -> Option<T> {
        self.ready()
    }
    #[inline(always)]
    fn store(self, _: &mut Checker, value: T) {
        lazy::replaces(self.plain(), value);
        self.init(value);
    }
    #[inline(always)]
    fn is_held(self, _: &Checker) -> bool {
        Fact::is_held(self)
    }
    fn wait(self, _: &Checker, read: impl FnOnce(CostId)) -> T {
        let word = self.published_word();
        CostId::of(word).map(read);
        T::from_bits(value_of(word))
    }
    fn keeps_cost(self, _: &Checker) -> bool {
        true
    }
    #[inline(always)]
    fn write(self, _: &Checker, value: T) -> Option<Write<'static>> {
        Some(self.with(value))
    }
    #[inline(always)]
    fn publish(self, _: &mut Checker, value: T) -> Result<T, T> {
        first(Fact::publish(self, value), value)
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::Field(self.untyped())
    }
    #[inline(always)]
    fn code(self) -> u64 {
        self.key()
    }
}

/// The kinds of slots that are no field of an object: each is a type with this
/// name.
macro_rules! slot_kinds {
    ($($kind:ident)*) => {
        /// The kinds of `Place`, for `Slot::code`.
        #[derive(Clone, Copy)]
        #[repr(u8)]
        enum Kind {
            $($kind,)*
        }

        /// Any slot.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Place {
            Field(Fact),
            $($kind($kind),)*
        }

        /// The names of `Kind`.
        const KIND_NAMES: &[&str] = &[$(stringify!($kind),)*];

        impl Place {
            /// `Kind` + 1, or 0 for a field.
            fn kind(self) -> u8 {
                match self {
                    Self::Field(_) => 0,
                    $(Self::$kind(_) => Kind::$kind as u8 + 1,)*
                }
            }

            pub(super) fn kind_name(self) -> &'static str {
                match self {
                    Self::Field(_) => "Field",
                    $(Self::$kind(_) => stringify!($kind),)*
                }
            }

            /// `Slot::store`, for `recheck_facts`.
            #[cfg(debug_assertions)]
            pub(super) fn store(self, c: &mut Checker, value: u32) {
                match self {
                    Self::Field(fact) => fact.init(value),
                    $(Self::$kind(slot) => slot.store(c, Word::from_bits(value)),)*
                }
            }

            /// `Checker::look`.
            pub(super) fn look(self, c: &Checker, read: &mut dyn FnMut(CostId)) -> u32 {
                match self {
                    Self::Field(fact) => c.look(fact, read),
                    $(Self::$kind(slot) => c.look(slot, read).to_bits(),)*
                }
            }

            /// `Checker::settled`.
            fn settled(self, c: &Checker) -> u32 {
                match self {
                    Self::Field(fact) => c.settled(fact),
                    $(Self::$kind(slot) => c.settled(slot).to_bits(),)*
                }
            }

            /// `Slot::HAS_ROOM`.
            fn has_room(self) -> bool {
                match self {
                    Self::Field(_) => true,
                    $(Self::$kind(_) => $kind::HAS_ROOM,)*
                }
            }

            /// `Slot::write`.
            fn write(self, c: &Checker, value: u32) -> Option<Write<'static>> {
                match self {
                    Self::Field(fact) => Some(fact.with(value)),
                    $(Self::$kind(slot) => slot.write(c, Word::from_bits(value)),)*
                }
            }

            /// `Slot::fill`.
            fn fill(self, c: &Checker, value: u32) {
                match self {
                    Self::Field(_) => {}
                    $(Self::$kind(slot) => slot.fill(c, Word::from_bits(value)),)*
                }
            }

            /// `Slot::complete`.
            fn complete(self, c: &mut Checker, value: u32) {
                match self {
                    Self::Field(_) => {}
                    $(Self::$kind(slot) => slot.complete(c, Word::from_bits(value)),)*
                }
            }
        }
    };
}

slot_kinds! {
    // Maps.
    Instantiation CachedType CachedSignature Intersection SubtypeReduction UnionOfUnion
    NarrowedType AssignmentReduced ReverseMapped ReverseHomomorphicMapped PropertiesType
    IterationTypesOf FlowLoopType FlowLoopTrail ContextFreeType AssertedType
    DiscriminatedContextualType
    InstantiationExpressionType ModuleImportAttributes EnumRelation Merged Related UnionProperty
    // Flags of a type.
    Members ReducedIntersection GenericKind UnknownLikeUnion
    // Of a symbol.
    Discriminant
    // Of a node.
    NodeType NodeSignature NodeSymbol ContextChecked InitializerIsUndefined EnumValues
    AssignmentsMarked Reported
    // Of the job of a file.
    Report
}

/// `Kind(key) -> value` for each map, and `Slot::code` of a key.
macro_rules! fact_maps {
    ($($(#[$doc:meta])* $kind:ident($key:ty) -> $value:ty, $map:ident: $type:ty,
        |$k:ident| $code:expr;)*) => {
        /// The maps whose values are facts. Only their slots reach them.
        struct Maps {
            $($map: Table<$type>,)*
        }

        impl Maps {
            /// `shared`: for all checkers of a store.
            fn new(shared: bool) -> Self {
                Self {
                    $($map: Table::new(shared),)*
                }
            }

            /// For another checker of the store.
            fn share(&self) -> Self {
                Self {
                    $($map: self.$map.share(),)*
                }
            }
        }

        $(
            $(#[$doc])*
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub struct $kind(pub $key);

            impl Slot for $kind {
                type Value = $value;
                #[inline(always)]
                fn look(self, c: &Checker, read: impl FnOnce(CostId)) -> Option<$value> {
                    c.frames.maps.$map.get_with_cost(self.0, read)
                }
                fn keeps_cost(self, c: &Checker) -> bool {
                    c.frames.maps.$map.is_shared()
                }
                #[inline(always)]
                fn store(self, c: &mut Checker, value: $value) {
                    c.frames.maps.$map.put_lazy(&c.heap, self.0, value);
                }
                fn write(self, c: &Checker, value: $value) -> Option<Write<'static>> {
                    let fact = c.frames.maps.$map.fact(&c.heap, self.0)?;
                    Some(fact.with(value.to_bits()))
                }
                fn complete(self, c: &mut Checker, value: $value) {
                    c.frames.maps.$map.insert_own(self.0, value);
                }
                fn publish(self, c: &mut Checker, value: $value) -> Result<$value, $value> {
                    first(c.frames.maps.$map.insert(&c.heap, self.0, value), value)
                }
                #[inline(always)]
                fn place(self) -> Place {
                    Place::$kind(self)
                }
                #[inline(always)]
                fn code(self) -> u64 {
                    let $k = self.0;
                    $code
                }
            }
        )*
    };
}

fact_maps! {
    /// Go `cachedTypes`.
    CachedType(CachedTypeKey) -> TypeId, cached_types: FlatMap<CachedTypeKey, TypeId>,
        |key| object_code(Kind::CachedType, key.type_id.bits()) | (key.kind.0 as u64) << 32;
    /// Go `cachedSignatures`.
    CachedSignature(CachedSignatureKey) -> SignatureId,
        cached_signatures: FlatMap<CachedSignatureKey, SignatureId>,
        |key| fold_mul(key.key.lo, object_code(Kind::CachedSignature, key.sig.bits()));
    /// Go `intersectionTypes`.
    Intersection(CacheHashKey) -> TypeId, intersection_types: CacheKeyMap<TypeId>,
        |key| hash_code(Kind::Intersection, key);
    /// Go `subtypeReductionCache`.
    SubtypeReduction(CacheHashKey) -> List<TypeId>,
        subtype_reductions: CacheKeyMap<List<TypeId>>,
        |key| hash_code(Kind::SubtypeReduction, key);
    /// Go `unionOfUnionTypes`.
    UnionOfUnion(UnionOfUnionKey) -> TypeId,
        union_of_union_types: FxHashMap<UnionOfUnionKey, TypeId>,
        |key| fold_mul(
            key.a.lo,
            pair_code(Kind::UnionOfUnion, key.id1.bits(), key.id2.bits(), key.r.0 as u32),
        );
    /// Go `narrowedTypes`.
    NarrowedType(NarrowedTypeKey) -> TypeId, narrowed_types: FxHashMap<NarrowedTypeKey, TypeId>,
        |key| pair_code(
            Kind::NarrowedType,
            key.t.bits(),
            key.candidate.bits(),
            u32::from(key.assume_true) | u32::from(key.check_derived) << 1,
        );
    /// Go `assignmentReducedTypes`.
    AssignmentReduced(AssignmentReducedKey) -> TypeId,
        assignment_reduced_types: FxHashMap<AssignmentReducedKey, TypeId>,
        |key| pair_code(Kind::AssignmentReduced, key.id1.bits(), key.id2.bits(), 0);
    /// Go `reverseMappedCache`.
    ReverseMapped(ReverseMappedTypeKey) -> TypeId,
        reverse_mapped_types: FxHashMap<ReverseMappedTypeKey, TypeId>,
        |key| reverse_mapped_code(Kind::ReverseMapped, key);
    /// Go `reverseHomomorphicMappedCache`.
    ReverseHomomorphicMapped(ReverseMappedTypeKey) -> TypeId,
        reverse_homomorphic_mapped_types: FxHashMap<ReverseMappedTypeKey, TypeId>,
        |key| reverse_mapped_code(Kind::ReverseHomomorphicMapped, key);
    /// Go `propertiesTypes`.
    PropertiesType(PropertiesTypesKey) -> TypeId,
        properties_types: FxHashMap<PropertiesTypesKey, TypeId>,
        |key| pair_code(
            Kind::PropertiesType,
            key.type_id.bits(),
            key.include.0,
            u32::from(key.include_origin),
        );
    /// Go `iterationTypesCache`: the yield, return and next type.
    IterationTypesOf(IterationTypesKey) -> List<TypeId>,
        iteration_types: FxHashMap<IterationTypesKey, List<TypeId>>,
        |key| object_code(Kind::IterationTypesOf, key.type_id.bits()) | (key.use_.0 as u64) << 32;
    /// Go `flowLoopCache`.
    FlowLoopType(FlowLoopKey) -> TypeId, flow_loop_types: FxHashMap<FlowLoopKey, TypeId>,
        |key| fold_mul(key.ref_key.lo, object_code(Kind::FlowLoopType, key.flow_node.bits()));
    /// Only in a store: see `flow_order.rs`. If the loop has grown, the type
    /// that the first walk has found, and if that was incomplete. The number
    /// of values that only the first walk needs, and two words for each. Then
    /// three words for each step of that walk: the flow node, its type, and if
    /// that was incomplete.
    FlowLoopTrail(FlowLoopKey) -> List<u32>, flow_loop_trails: FxHashMap<FlowLoopKey, List<u32>>,
        |key| fold_mul(key.ref_key.lo, object_code(Kind::FlowLoopTrail, key.flow_node.bits()));
    /// Go `contextFreeTypes`.
    ContextFreeType(Node) -> TypeId, context_free_types: FxHashMap<Node, TypeId>,
        |node| object_code(Kind::ContextFreeType, node.bits());
    /// Go `AssertionLinks.exprType` of an assertion in the file of another job,
    /// which checks it later (`FileJob::assertion_types`).
    AssertedType(Node) -> TypeId, asserted_types: FxHashMap<Node, TypeId>,
        |node| object_code(Kind::AssertedType, node.bits());
    /// Go `discriminatedContextualTypes`.
    DiscriminatedContextualType(DiscriminatedContextualTypeKey) -> TypeId,
        discriminated_contextual_types: FxHashMap<DiscriminatedContextualTypeKey, TypeId>,
        |key| pair_code(
            Kind::DiscriminatedContextualType,
            key.node_id.bits(),
            key.type_id.bits(),
            0,
        );
    /// Go `instantiationExpressionTypes`.
    InstantiationExpressionType(InstantiationExpressionKey) -> TypeId,
        instantiation_expression_types: FxHashMap<InstantiationExpressionKey, TypeId>,
        |key| pair_code(
            Kind::InstantiationExpressionType,
            key.node_id.bits(),
            key.type_id.bits(),
            0,
        );
    /// Go `moduleImportAttributesTypes`.
    ModuleImportAttributes(SymbolId) -> TypeId,
        module_import_attributes_types: FxHashMap<SymbolId, TypeId>,
        |symbol| object_code(Kind::ModuleImportAttributes, symbol.bits());
    /// Go `enumRelation`.
    EnumRelation(EnumRelationKey) -> RelationComparisonResult,
        enum_relation: FxHashMap<EnumRelationKey, RelationComparisonResult>,
        |key| pair_code(Kind::EnumRelation, key.source_id.bits(), key.target_id.bits(), 0);
    /// Go `mergedSymbols`.
    Merged(SymbolId) -> SymbolId, merged_symbols: FxHashMap<SymbolId, SymbolId>,
        |symbol| object_code(Kind::Merged, symbol.bits());
}

#[inline]
fn reverse_mapped_code(kind: Kind, key: ReverseMappedTypeKey) -> u64 {
    let ReverseMappedTypeKey {
        source_id,
        target_id,
        constraint_id,
    } = key;
    pair_code(
        kind,
        source_id.bits(),
        target_id.bits(),
        constraint_id.bits(),
    )
}

/// Go `ObjectFlagsMembersResolved`: the members, properties, signatures and
/// index infos of a structured type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Members(pub TypeId);

impl Members {
    /// False when another thread was faster. Else the others wait for the end.
    fn commit(self, value: ResolvedMembers) -> bool {
        let is_first = commit(&mut [value.claim(self.0)], || value.fill(self.0));
        pause_at(Pause::Values);
        is_first
    }
}

impl Slot for Members {
    type Value = ResolvedMembers;
    const HAS_ROOM: bool = false;
    #[inline(always)]
    fn look(self, _: &Checker, _: impl FnOnce(CostId)) -> Option<ResolvedMembers> {
        // None, and not a nil value: then `Checker::look` asks `is_held`.
        Some(self.0.known_members()).filter(|members| members.is_some())
    }
    #[inline(always)]
    fn store(self, _: &mut Checker, value: ResolvedMembers) {
        let flags = self.0.object_flags();
        if flags.intersects(ObjectFlags::MEMBERS_RESOLVED)
            && (value.is_nil() || !flags.intersects(SHOWS_PART))
        {
            // The computation of the members asked for them, or Go drops them.
            lazy::change();
        }
        self.0.set_object_flags(if value.is_some() {
            flags | ObjectFlags::MEMBERS_RESOLVED
        } else {
            flags.without(ObjectFlags::MEMBERS_RESOLVED)
        });
    }
    // The other thread is before its last step, or it was a moment ago.
    #[inline(always)]
    fn is_held(self, _: &Checker) -> bool {
        self.0.has_claimed_members()
    }
    fn wait(self, c: &Checker, read: impl FnOnce(CostId)) -> ResolvedMembers {
        let cost = wait_for(|| match self.0.known_members() {
            ResolvedMembers::NIL => c.cost_apart(self.code()).map(Some),
            _ => Some(None),
        });
        cost.map(read);
        ResolvedMembers::of(self.0.bits())
    }
    fn write(self, _: &Checker, value: ResolvedMembers) -> Option<Write<'static>> {
        Some(value.claim(self.0))
    }
    fn fill(self, _: &Checker, value: ResolvedMembers) {
        value.fill(self.0);
    }
    fn complete(self, _: &mut Checker, _: ResolvedMembers) {
        ResolvedMembers::complete(self.0);
    }
    /// The members are then a part of the type.
    fn publish(
        self,
        c: &mut Checker,
        value: ResolvedMembers,
    ) -> Result<ResolvedMembers, ResolvedMembers> {
        if !self.commit(value) {
            return Err(self.wait(c, |_| ()));
        }
        self.complete(c, value);
        Ok(self.0.known_members())
    }
    fn publish_apart(
        self,
        c: &mut Checker,
        value: ResolvedMembers,
        cost: CostId,
    ) -> Result<ResolvedMembers, ResolvedMembers> {
        if !self.commit(value) {
            return Err(self.wait(c, |_| ()));
        }
        c.keep_apart(self.code(), cost);
        Ok(ResolvedMembers::of(self.0.bits()))
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::Members(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        object_code(Kind::Members, self.0.bits())
    }
}

/// Go `ObjectType.instantiations`, `TypeAliasLinks.instantiations` and
/// `ConditionalRoot.instantiations` of each target, by `instantiation_key`.
/// A write needs the depth of the evaluation too, with the bit that says that
/// it has reported flags (`Checker::end_instantiation`).
#[derive(Clone, Copy, Debug)]
pub struct Instantiation(pub CacheHashKey, pub u8);

/// The place is the key alone: two evaluations can have two depths.
impl PartialEq for Instantiation {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Instantiation {}

impl Slot for Instantiation {
    type Value = TypeId;
    #[inline(always)]
    fn look(self, c: &Checker, read: impl FnOnce(CostId)) -> Option<TypeId> {
        Some(c.frames.instantiations.get(self.0, read)?.0)
    }
    fn keeps_cost(self, _: &Checker) -> bool {
        true
    }
    #[inline(always)]
    fn store(self, c: &mut Checker, value: TypeId) {
        let _ = (c.frames.instantiations).insert(&c.heap, self.0, self.1, value);
    }
    fn write(self, c: &Checker, value: TypeId) -> Option<Write<'static>> {
        let fact = (c.frames.instantiations).fact(&c.heap, self.0, self.1)?;
        Some(fact.with(value.to_bits()))
    }
    fn complete(self, c: &mut Checker, value: TypeId) {
        (c.frames.instantiations).insert_own(self.0, self.1, value);
    }
    fn publish(self, c: &mut Checker, value: TypeId) -> Result<TypeId, TypeId> {
        let winner = (c.frames.instantiations).insert(&c.heap, self.0, self.1, value);
        first(winner, value)
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::Instantiation(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        hash_code(Kind::Instantiation, self.0)
    }
}

/// Go `ObjectFlagsIsNeverIntersection`: the never type, or the intersection
/// itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReducedIntersection(pub TypeId);

impl Slot for ReducedIntersection {
    type Value = TypeId;
    const HAS_ROOM: bool = false;
    #[inline(always)]
    fn look(self, c: &Checker, _: impl FnOnce(CostId)) -> Option<TypeId> {
        let flags = self.0.object_flags();
        if !flags.intersects(ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED) {
            None
        } else if flags.intersects(ObjectFlags::IS_NEVER_INTERSECTION) {
            Some(c.never_type)
        } else {
            Some(self.0)
        }
    }
    fn is_held(self, c: &Checker) -> bool {
        c.cost_apart(self.code()).is_some()
    }
    fn wait(self, c: &Checker, read: impl FnOnce(CostId)) -> TypeId {
        c.look_apart(self, read)
    }
    fn store(self, c: &mut Checker, value: TypeId) {
        self.fill(c, value);
    }
    fn fill(self, c: &Checker, value: TypeId) {
        let mut flags = ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED;
        if value == c.never_type {
            flags |= ObjectFlags::IS_NEVER_INTERSECTION;
        }
        self.0.add_object_flags(flags, c.has_frames());
    }
    fn publish(self, c: &mut Checker, value: TypeId) -> Result<TypeId, TypeId> {
        self.fill(c, value);
        Ok(value)
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::ReducedIntersection(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        object_code(Kind::ReducedIntersection, self.0.bits())
    }
}

/// Go `propertyCache` and `propertyCacheWithoutFunctionPropertyAugment` of a
/// union or intersection. In a store they are not in the union: one table has
/// the properties of all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnionProperty {
    pub t: TypeId,
    pub name: Name,
    pub without_augment: bool,
}

impl Slot for UnionProperty {
    type Value = SymbolId;
    fn look(self, c: &Checker, read: impl FnOnce(CostId)) -> Option<SymbolId> {
        let shared = &c.tables.union_properties;
        if shared.is_shared() {
            return shared.get_with_cost(self, read);
        }
        let cache = c.property_cache_table(self.t, self.without_augment);
        Some(cache.get(self.name))
    }
    fn store(self, c: &mut Checker, value: SymbolId) {
        let cache = c.property_cache_table(self.t, self.without_augment);
        lazy::replaces(cache.get(self.name), value);
        cache.set(&c.heap, self.name, value);
    }
    fn keeps_cost(self, c: &Checker) -> bool {
        c.tables.union_properties.is_shared()
    }
    fn write(self, c: &Checker, value: SymbolId) -> Option<Write<'static>> {
        let fact = c.tables.union_properties.fact(&c.heap, self)?;
        Some(fact.with(value.to_bits()))
    }
    fn publish(self, c: &mut Checker, value: SymbolId) -> Result<SymbolId, SymbolId> {
        first(
            c.tables.union_properties.insert(&c.heap, self, value),
            value,
        )
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::UnionProperty(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        pair_code(
            Kind::UnionProperty,
            self.t.bits(),
            self.name.to_bits(),
            u32::from(self.without_augment),
        )
    }
}

/// Values that are words of flags.
macro_rules! flag_words {
    ($($flags:ident)*) => {$(
        impl Word for $flags {
            #[inline(always)]
            fn to_bits(self) -> u32 {
                self.0
            }
            #[inline(always)]
            fn from_bits(bits: u32) -> Self {
                Self(bits)
            }
        }
    )*};
}

flag_words! { ObjectFlags CheckFlags NodeCheckFlags RelationComparisonResult }

/// An object with a word of flags.
trait Flagged: Copy {
    type Flags;
    /// `Slot::HAS_READERS`.
    const HAS_READERS: bool = true;
    fn load_flags(self, c: &Checker) -> Self::Flags;
    /// It only stores, after `make_flags`.
    fn or_flags(self, c: &Checker, flags: Self::Flags);
    /// Makes the object with the flags.
    #[inline(always)]
    fn make_flags(self, _: &Checker) {}
}

impl Flagged for TypeId {
    type Flags = ObjectFlags;
    #[inline(always)]
    fn load_flags(self, _: &Checker) -> ObjectFlags {
        self.object_flags()
    }
    #[inline(always)]
    fn or_flags(self, c: &Checker, flags: ObjectFlags) {
        self.add_object_flags(flags, c.has_frames());
    }
}

impl Flagged for SymbolId {
    type Flags = CheckFlags;
    #[inline(always)]
    fn load_flags(self, _: &Checker) -> CheckFlags {
        self.check_flags()
    }
    #[inline(always)]
    fn or_flags(self, c: &Checker, flags: CheckFlags) {
        if c.has_frames() {
            self.mark(flags);
        } else {
            self.set_check_flags(self.check_flags() | flags);
        }
    }
}

impl Flagged for Node {
    type Flags = NodeCheckFlags;
    // They say what the check has done there.
    const HAS_READERS: bool = false;
    #[inline(always)]
    fn load_flags(self, c: &Checker) -> NodeCheckFlags {
        c.find_node_links(self).flags()
    }
    #[inline(always)]
    fn or_flags(self, c: &Checker, flags: NodeCheckFlags) {
        c.add_node_check_flags(self, flags);
    }
    fn make_flags(self, c: &Checker) {
        c.node_links(self);
    }
}

/// Facts that are some bits of a word of flags. The value is these bits. The
/// first of them says that the fact is known.
macro_rules! bit_slots {
    ($($(#[$doc:meta])* $kind:ident($key:ty) = $flags:ident $known:ident $(| $more:ident)*;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $kind(pub $key);

        impl $kind {
            const BITS: $flags = $flags($flags::$known.0 $(| $flags::$more.0)*);
        }

        impl Slot for $kind {
            type Value = $flags;
            const HAS_READERS: bool = <$key as Flagged>::HAS_READERS;
            const HAS_ROOM: bool = false;
            #[inline(always)]
            fn look(self, c: &Checker, _: impl FnOnce(CostId)) -> Option<$flags> {
                Some(self.0.load_flags(c) & Self::BITS).filter(|&value| value != $flags::NONE)
            }
            fn is_held(self, c: &Checker) -> bool {
                Self::HAS_READERS && c.cost_apart(self.code()).is_some()
            }
            fn wait(self, c: &Checker, read: impl FnOnce(CostId)) -> $flags {
                c.look_apart(self, read)
            }
            #[inline(always)]
            fn store(self, c: &mut Checker, value: $flags) {
                debug_assert!(value.intersects($flags::$known) && Self::BITS.contains(value));
                self.fill(c, value);
            }
            fn write(self, c: &Checker, value: $flags) -> Option<Write<'static>> {
                debug_assert!(value.intersects($flags::$known) && Self::BITS.contains(value));
                self.0.make_flags(c);
                None
            }
            #[inline(always)]
            fn fill(self, c: &Checker, value: $flags) {
                lazy::replaces(self.0.load_flags(c) & Self::BITS, value);
                self.0.or_flags(c, value);
            }
            fn publish(self, c: &mut Checker, value: $flags) -> Result<$flags, $flags> {
                self.store(c, value);
                Ok(value)
            }
            #[inline(always)]
            fn place(self) -> Place {
                Place::$kind(self)
            }
            #[inline(always)]
            fn code(self) -> u64 {
                object_code(Kind::$kind, self.0.bits())
            }
        }
    )*};
}

bit_slots! {
    /// Go `ObjectFlagsIsGenericType`.
    GenericKind(TypeId) = ObjectFlags IS_GENERIC_TYPE_COMPUTED | IS_GENERIC_TYPE;
    /// Go `ObjectFlagsIsUnknownLikeUnion`.
    UnknownLikeUnion(TypeId) =
        ObjectFlags IS_UNKNOWN_LIKE_UNION_COMPUTED | IS_UNKNOWN_LIKE_UNION;
    /// Go `CheckFlagsIsDiscriminant`.
    Discriminant(SymbolId) = CheckFlags IS_DISCRIMINANT_COMPUTED | IS_DISCRIMINANT;
    /// The parameters of a function expression have their contextual types.
    ContextChecked(Node) = NodeCheckFlags CONTEXT_CHECKED;
    /// Go `NodeCheckFlagsInitializerIsUndefined`.
    InitializerIsUndefined(Node) =
        NodeCheckFlags INITIALIZER_IS_UNDEFINED_COMPUTED | INITIALIZER_IS_UNDEFINED;
    /// The members of an enum declaration have their values.
    EnumValues(Node) = NodeCheckFlags ENUM_VALUES_COMPUTED;
    /// The assignments in a function or a file are in the links of their
    /// symbols.
    AssignmentsMarked(Node) = NodeCheckFlags ASSIGNMENTS_MARKED;
    /// The name of a missing property has its error (`Checker::report_once`), or
    /// the callee of a call the one that it can be null. Or the type of the
    /// expression is a fact that has found something.
    Reported(Node) = NodeCheckFlags TYPE_CHECKED;
}

/// Facts of nodes with a table of their own.
macro_rules! node_slots {
    ($($(#[$doc:meta])* $kind:ident -> $value:ident, $table:ident,
        COUNTS_NIL = $counts_nil:literal, |$c:ident, $old:ident, $new:ident| $count:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $kind(pub Node);

        impl Slot for $kind {
            type Value = $value;
            const COUNTS_NIL: bool = $counts_nil;
            #[inline(always)]
            fn look(self, c: &Checker, _: impl FnOnce(CostId)) -> Option<$value> {
                c.links.$table.find(self.0.known_id()).ready()
            }
            #[inline(always)]
            fn store(self, c: &mut Checker, value: $value) {
                let entry = c.links.$table.make(&c.heap, self.0.id());
                let ($c, $old, $new) = (&*c, entry.plain(), value);
                $count;
                entry.init(value);
            }
            fn write(self, c: &Checker, value: $value) -> Option<Write<'static>> {
                Some(c.links.$table.make(&c.heap, self.0.id()).with(value))
            }
            fn publish(self, c: &mut Checker, value: $value) -> Result<$value, $value> {
                first(c.links.$table.make(&c.heap, self.0.id()).publish(value), value)
            }
            #[inline(always)]
            fn is_held(self, c: &Checker) -> bool {
                c.links.$table.find(self.0.known_id()).is_held()
            }
            fn wait(self, c: &Checker, read: impl FnOnce(CostId)) -> $value {
                let word = c.links.$table.find(self.0.known_id()).published_word();
                CostId::of(word).map(read);
                <$value>::from_bits(value_of(word))
            }
            fn keeps_cost(self, _: &Checker) -> bool {
                true
            }
            #[inline(always)]
            fn place(self) -> Place {
                Place::$kind(self)
            }
            #[inline(always)]
            fn code(self) -> u64 {
                object_code(Kind::$kind, self.0.bits())
            }
        }
    )*};
}

node_slots! {
    /// Go `typeNodeLinks.Get(node).resolvedType`.
    NodeType -> TypeId, node_types, COUNTS_NIL = true,
        |_c, old, new| lazy::replaces(old, new);
    /// Go `signatureLinks.Get(node).resolvedSignature`. The marker of a
    /// resolution that runs now is no value (`linked_signature`).
    NodeSignature -> SignatureId, node_signatures, COUNTS_NIL = true,
        |c, old, new| if old == c.resolving_signature {
            lazy::touch();
        } else {
            lazy::replaces(old, new);
        };
    /// Go `symbolNodeLinks.Get(node).resolvedSymbol`. Who finds no symbol gets
    /// it and links it, or reports an error. So a missing symbol does not
    /// count. Each check of a name links one.
    NodeSymbol -> SymbolId, node_symbols, COUNTS_NIL = false,
        |_c, old, new| lazy::overwrites(old, new);
}

/// Go `relation.get(key)`: the result of a comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Related(pub RelationKind, pub RelationKey);

impl Slot for Related {
    type Value = RelationComparisonResult;
    #[inline(always)]
    fn look(self, c: &Checker, read: impl FnOnce(CostId)) -> Option<RelationComparisonResult> {
        Some((c.relation_of(self.0).borrow()).get_with_cost(self.1, read))
    }
    fn word_in_cost(self, c: &Checker, value: RelationComparisonResult) -> u32 {
        c.relation_of(self.0).borrow().with_maker(value).to_bits()
    }
    #[inline(always)]
    fn store(self, c: &mut Checker, value: RelationComparisonResult) {
        let _ = self.publish(c, value);
    }
    fn complete(self, c: &mut Checker, value: RelationComparisonResult) {
        self.store(c, value);
    }
    /// The first result stays, but the thread that comes second has lost
    /// nothing: a result refers to no object.
    fn publish(
        self,
        c: &mut Checker,
        value: RelationComparisonResult,
    ) -> Result<RelationComparisonResult, RelationComparisonResult> {
        let mut relation = c.relation_of(self.0).borrow_mut();
        first(relation.set(&c.heap, self.1, value), value)
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::Related(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        let hash = self.1.flat_hash();
        hash.wrapping_add(object_code(Kind::Related, self.0 as u32))
    }
}

/// The place of what a fact has found, by its number in the job: an error or a
/// callback (`file_job.rs`). It goes out with the values of the fact. Nobody
/// reads it here: the job gives it to the files that need it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report(pub u32);

/// The value of a `Report`: the index of an error or of a callback of the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Error(usize),
    Callback(usize),
}

impl Word for Found {
    // `from_bits(0)`, no value, is an index that no job has. It wraps to 0.
    fn to_bits(self) -> u32 {
        match self {
            Self::Error(at) => (at as u32).wrapping_mul(2).wrapping_add(1),
            Self::Callback(at) => (at as u32).wrapping_mul(2).wrapping_add(2),
        }
    }
    fn from_bits(bits: u32) -> Self {
        let at = (bits as usize).wrapping_sub(1) / 2;
        if bits % 2 == 1 {
            Self::Error(at)
        } else {
            Self::Callback(at)
        }
    }
}

impl Slot for Report {
    type Value = Found;
    const HAS_READERS: bool = false;
    fn look(self, _: &Checker, _: impl FnOnce(CostId)) -> Option<Found> {
        None
    }
    fn store(self, _: &mut Checker, _: Found) {}
    fn complete(self, c: &mut Checker, found: Found) {
        c.job.make_public(found);
    }
    fn publish(self, c: &mut Checker, found: Found) -> Result<Found, Found> {
        c.job.make_public(found);
        Ok(found)
    }
    fn place(self) -> Place {
        Place::Report(self)
    }
    fn code(self) -> u64 {
        object_code(Kind::Report, self.0)
    }
}

/// The state of the frames of one checker, and the maps of facts.
pub struct Frames {
    pub(super) values: goport_cell::frames::Frames<Place>,
    pub(super) costs: RefCell<Costs>,
    pub(super) asks: RefCell<Asks>,
    /// The time of the last `begin_count`.
    pub(super) count_start: Time,
    /// How many times a lost statement has begun again.
    rounds: u32,
    /// The last comparison with two answers, and `rounds` then (`Checker::lose_to`).
    other_answer: Option<(Related, u32)>,
    /// This job has a value that is only for it (`Checker::set_for_job`).
    has_job_values: bool,
    /// The inference contexts of the running computations and their starts.
    contexts: Vec<(Time, InferenceContextId)>,
    /// The newest loop that was read (`Checker::reads_loop`).
    read_loop: Cell<Time>,
    /// The accesses that ask for the type of their property
    /// (`Checker::link_before_type`).
    open_links: Vec<(Node, SymbolId)>,
    /// The texts of types that the builder of the job keeps, and that have read
    /// something that was not final (`Checker::keep_text`).
    texts: TimedCache<TextKey, ()>,
    /// `own_kinds` is not empty.
    has_own_kinds: bool,
    maps: Maps,
    instantiations: Instantiations,
}

/// The kinds of slots of which each thread keeps its own values, for the job
/// of one file. Who reads them depends on nothing. Only for a value that is a
/// number, or an object that all threads find by its content: else two threads
/// have two objects for one thing.
const PRIVATE_KINDS: &[&str] = &[];

/// Some kinds of slots: a bit for each `Place::kind`, and one for each offset
/// of a field.
#[derive(Default)]
struct Kinds {
    kinds: u64,
    fields: u64,
}

impl Kinds {
    fn has(&self, place: Place) -> bool {
        match place {
            Place::Field(fact) => self.fields >> (fact.offset() / 4) & 1 != 0,
            _ => self.kinds >> place.kind() & 1 != 0,
        }
    }

    fn add(&mut self, name: &str) {
        if let Some(offset) = name.strip_prefix("Field") {
            let offset: u32 = offset.parse().expect("the offset of a field");
            self.fields |= 1 << (offset / 4);
        } else {
            let kind = KIND_NAMES.iter().position(|&kind| kind == name);
            let kind = kind.unwrap_or_else(|| panic!("no kind of slots: {name}"));
            self.kinds |= 2 << kind;
        }
    }
}

/// `PRIVATE_KINDS`, and those of `GOPORT_STORE_PRIVATE`.
fn own_kinds() -> &'static Kinds {
    static KINDS: std::sync::LazyLock<Kinds> = std::sync::LazyLock::new(|| {
        let mut kinds = Kinds::default();
        let more = crate::switch::var("GOPORT_STORE_PRIVATE").unwrap_or_default();
        let more = more.split(',').filter(|name| !name.is_empty());
        PRIVATE_KINDS
            .iter()
            .copied()
            .chain(more)
            .for_each(|name| kinds.add(name));
        kinds
    });
    &KINDS
}

/// Values that a job keeps, for a cache that is not a fact. Each is with its
/// `low_for_cache` and its `asks_until`.
pub struct TimedCache<K, V> {
    values: FxHashMap<K, (V, Time, Time)>,
    /// The keys with a value that is not final (`insert_made`: of each value),
    /// and when each was made. Empty when no computation runs.
    unfinished: Vec<(K, Time)>,
}

/// The place of a text and its type (`NodeBuilderLinks::serialized_types`).
pub(super) type TextKey = (Node, CompositeTypeCacheIdentity);

/// Go `flowTypeCache`: the types of expressions that need a flow analysis.
///
/// The type of an expression can be another one when it is computed again: the
/// first one came from a cycle, or from a loop with a part of its types. Go
/// takes the first one. So this cache drops nothing but what is lost.
pub type FlowTypeCache = TimedCache<Node, TypeId>;

impl<K, V> Default for TimedCache<K, V> {
    fn default() -> Self {
        TimedCache {
            values: FxHashMap::default(),
            unfinished: Vec::new(),
        }
    }
}

impl<K: Copy + Eq + std::hash::Hash, V: Copy> TimedCache<K, V> {
    /// The value, its `low` and its `asked`.
    pub(crate) fn get(&self, key: K) -> Option<(V, Time, Time)> {
        self.values.get(&key).copied()
    }

    fn insert(&mut self, key: K, value: V, low: Time, asked: Time, now: Time) {
        self.values.insert(key, (value, low, asked));
        if low != FINAL {
            self.unfinished.push((key, now));
        }
    }

    /// `insert` for a value that goes away with the computation that has made
    /// it, also when it is final (`take_since`).
    fn insert_made(&mut self, key: K, value: V, low: Time, asked: Time, now: Time) {
        self.values.insert(key, (value, low, asked));
        self.unfinished.push((key, now));
    }

    /// The keys of the values that were made since `start`. They go away.
    fn take_since(&mut self, start: Time) -> Vec<K> {
        let from = self.unfinished.partition_point(|&(_, made)| made < start);
        let keys: Vec<K> = self.unfinished.drain(from..).map(|(key, _)| key).collect();
        for key in &keys {
            self.values.remove(key);
        }
        keys
    }

    pub(crate) fn clear(&mut self) {
        self.values.clear();
        self.unfinished.clear();
    }

    fn drop_unfinished(&mut self, start: Time) {
        while let Some(&(key, made)) = self.unfinished.last()
            && made >= start
        {
            self.unfinished.pop();
            if self
                .values
                .get(&key)
                .is_some_and(|&(_, low, _)| low != FINAL)
            {
                self.values.remove(&key);
            }
        }
    }

    fn lower(&mut self, start: Time, low: Time) {
        for (key, made) in self.unfinished.iter().rev() {
            if *made < start {
                break;
            }
            if let Some((_, old, _)) = self.values.get_mut(key)
                && *old < ASKED
            {
                *old = low.min(*old);
            }
        }
    }

    /// No computation runs any more. What is not `never_final` is final.
    fn settle(&mut self) {
        for (key, _) in self.unfinished.drain(..) {
            if let Some((_, low, asked)) = self.values.get_mut(&key)
                && *low != 0
            {
                *low = if *asked == FINAL { FINAL } else { ASKED };
            }
        }
    }
}

/// See `Checker::try_out`.
struct OlderState {
    mark: ResolutionMark,
    /// The result of each entry of `type_resolutions`.
    resolutions: Vec<bool>,
    /// The contexts of the running computations.
    inferences: Vec<u32>,
    instantiations: (u32, u32),
}

/// A computation between `begin` and `end`.
#[must_use]
pub struct Frame(());

/// The panic of `Checker::leave_job`.
pub(crate) struct JobEnds;

/// What the computation around a light one has read (`begin_light`).
#[must_use = "`end_light` gives it back"]
pub(crate) struct Light((Time, Time));

/// Finds a forgotten `end`.
#[cfg(debug_assertions)]
impl Drop for Frame {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "a frame has no end");
    }
}

impl Frames {
    /// `on`: other threads see the slots.
    pub fn new(on: bool) -> Self {
        Self {
            values: goport_cell::frames::Frames::new(on),
            costs: RefCell::default(),
            asks: RefCell::default(),
            count_start: 0,
            rounds: 0,
            other_answer: None,
            has_job_values: false,
            contexts: Vec::new(),
            read_loop: Cell::new(0),
            open_links: Vec::new(),
            texts: TimedCache::default(),
            has_own_kinds: HAS_STORE && on && (own_kinds().kinds | own_kinds().fields) != 0,
            maps: Maps::new(on),
            instantiations: Instantiations::new(on),
        }
    }

    /// For another checker of the store: with its values, and with nothing
    /// that is not final.
    pub(super) fn share(&self) -> Self {
        Self {
            maps: self.maps.share(),
            instantiations: self.instantiations.share(),
            asks: RefCell::new(self.asks.borrow().share()),
            ..Self::new(self.values.is_on())
        }
    }

    /// Frames for a test without `--fast`.
    #[cfg(test)]
    pub(super) fn turn_on(&mut self) {
        self.values = goport_cell::frames::Frames::new(true);
    }

    /// True when no fact is computed now.
    pub(super) fn runs_only_statements(&self) -> bool {
        self.values.runs_only_statements()
    }

    /// The check of a file has ended, and no other computation runs.
    pub(super) fn drop_private_values(&mut self) {
        let left = self.values.take_all();
        self.has_job_values = false;
        self.costs.get_mut().forget();
        self.asks.get_mut().forget();
        let left = left.iter().flat_map(|left| &left.values);
        Stats::add_left(left.map(|it| it.place.kind_name()));
        if self.has_own_kinds {
            self.values.drop_own();
        }
    }

    /// At least the length of Go `flowLoopCache` and `unionOfUnionTypes`, for
    /// a test whether they grew.
    #[cfg(test)]
    pub(super) fn facts(&self) -> usize {
        self.maps.flow_loop_types.own().len()
            + self.maps.union_of_union_types.own().len()
            + self.values.len()
    }
}

/// What `Checker::end_emit` needs of `begin_emit`.
pub(crate) struct EmitStatement {
    statement: Statement,
    /// `FileJob::changes` at the start.
    changes: u32,
    /// `lookup_count` at the start.
    lookups: usize,
    /// `Outputs::visible` at the start.
    visible: Visible,
    resolutions: ResolutionMark,
}

// PERF: in exact mode each call here is one test and at most one store. What
// frames need is in functions of its own, so the callers stay small. Such a
// function has a path without a call for a value that is final at once: it
// saves no registers. All else is a call at its end (`..._slowly`).
impl Checker {
    /// `has_frames`, for a branch with a call.
    // PERF: exact mode never takes it. So the caller keeps no registers for the
    // call: up to 0.2% of the instructions of exact mode.
    #[inline(always)]
    fn shares(&self) -> bool {
        if self.has_frames() {
            core::hint::cold_path();
            return true;
        }
        false
    }

    /// The computation of a fact starts. Before it makes unfinished state.
    #[inline(always)]
    pub(crate) fn begin(&mut self) -> Frame {
        if self.shares() {
            self.begin_shared();
        }
        Frame(())
    }

    #[inline(never)]
    fn begin_shared(&mut self) {
        let count = self.count();
        self.frames.values.begin(self.job.changes(), count);
        self.watch_job();
    }

    #[inline(never)]
    fn begin_fact_shared(&mut self, code: u64) {
        let count = self.count();
        (self.frames.values).begin_place(code, self.job.changes(), count);
        self.watch_job();
    }

    /// Each 64th computation of a worker asks if its job goes on. Most jobs end
    /// soon after a sign has stopped the workers. But one of them can compare
    /// types with thousands of members. And an answer that only says "it is
    /// over" can lead a job into a circle that has no end.
    #[inline(always)]
    fn watch_job(&self) {
        if self.frames.values.start().is_multiple_of(64) {
            self.end_deep_job();
            self.end_stopped_job();
        }
    }

    /// Ends the job of a worker when nobody needs it any more.
    #[inline]
    pub(super) fn end_stopped_job(&self) {
        let is_stopped = |stopped: &OfThreads<AtomicBool>| stopped.load(Ordering::Relaxed);
        if self.is_stopped.as_ref().is_some_and(is_stopped) {
            self.leave_job();
        }
    }

    /// Ends the job of a worker in a circle that uses up the stack. A checker of
    /// Go comes to this place with other types, or it ends like that, too.
    #[inline(never)]
    pub(crate) fn end_deep_job(&self) {
        if HAS_STORE && self.is_stopped.is_some() && crate::gostd::stack::is_deep() {
            self.stop_workers("the stack is deep");
            self.leave_job();
        }
    }

    /// Ends the job of a worker now. The program is checked again as Go does
    /// (`fast_check::Pass::run`).
    #[cold]
    pub(crate) fn leave_job(&self) -> ! {
        std::panic::resume_unwind(Box::new(JobEnds))
    }

    /// As `begin`, for a fact whose computation can ask for the same fact again
    /// and Go has no mark for that. Go computes it once more, and the value of
    /// the outer computation comes last and stays. So the inner one is a part
    /// of the outer one.
    #[inline(always)]
    pub(crate) fn begin_fact<S: Slot>(&mut self, slot: S) -> Frame {
        if self.shares() {
            self.begin_fact_shared(slot.code());
        }
        Frame(())
    }

    /// The last `begin_fact` was for a slot that is computed already, since the
    /// time that this gives.
    #[inline]
    pub(crate) fn in_itself_since(&self) -> Option<Time> {
        self.frames.values.in_itself_since()
    }

    /// As `begin_fact`, for a computation that makes no unfinished state and
    /// reports nothing itself. Only what it reads is kept apart from what the
    /// computation around it has read. `set` gives its value to the slot, and
    /// `end_light` comes after it. It costs a third of a frame.
    #[inline(always)]
    pub(crate) fn begin_light(&mut self) -> Light {
        Light(if self.shares() {
            self.frames.values.begin_light()
        } else {
            (FINAL, 0)
        })
    }

    #[inline(always)]
    pub(crate) fn end_light(&self, light: Light) {
        if self.shares() {
            self.frames.values.end_light(light.0);
        }
    }

    /// The computation ends with the value of the fact. Gives back the value
    /// that the slot has now, as `set`.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn finish<S: Slot>(&mut self, frame: Frame, slot: S, value: S::Value) -> S::Value {
        std::mem::forget(frame);
        if self.shares() {
            self.finish_shared(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn finish_shared<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        self.end_count();
        let is_unread = self.frames.values.is_unread();
        if is_unread && value.to_bits() != 0 && self.is_only_for_slot(slot) {
            return match self.publish_to_slot(slot, value) {
                Ok(value) => {
                    self.frames.values.end_unread();
                    value
                }
                Err(winner) => self.lose_running(slot, value, winner),
            };
        }
        self.finish_slowly(slot, value)
    }

    #[inline(never)]
    fn finish_slowly<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        let has_value = value.to_bits() != 0;
        let cost = self.end_cost(slot, value);
        if self.low() == FINAL && has_value {
            return match self.publish_one(slot, value, cost) {
                Ok(value) => {
                    self.frames.values.end_noted();
                    self.note_cost(cost);
                    value
                }
                Err(winner) => self.lose_running(slot, value, winner),
            };
        }
        if self.frames.values.is_from_loop() {
            self.keep_from_loop();
        }
        self.close_inference_contexts(self.frames.values.start());
        // Another thread was faster. A computation of the same slot inside of
        // this one can not be the reason (`begin_fact`).
        let winner = self.settled(slot);
        if winner.to_bits() != 0 {
            // Also with an equal value. This computation can have read what
            // the other one has left, as the types of the parameters of a
            // lambda, and have errors that are none. And its private values
            // can refer to an object that it has dropped for the winner.
            return self.lose_running(slot, value, winner);
        }
        if has_value && self.frames.values.is_alone(slot.code()) && !self.frames.has_own_kinds {
            let result = self.publish_with_cost(slot, value, cost);
            if result.is_ok() {
                self.frames.values.end_alone();
                self.note_cost(cost);
            }
            // The value of a computation around this one.
            if self.frames.values.may_have(slot.code()) {
                self.frames.values.drop_all(slot.code());
            }
            return match result {
                Ok(value) => value,
                Err(winner) => self.lose_running(slot, value, winner),
            };
        }
        let word = cost.map_or(value.to_bits(), CostId::word);
        self.frames.values.put(slot.code(), slot.place(), word);
        let Some(group) = self.frames.values.end() else {
            self.note_cost(cost);
            return value;
        };
        if self.end_group(group, slot.place()) {
            return self.settled(slot);
        }
        self.get(slot)
    }

    /// The values of a group go out. True when another thread was faster with the
    /// one of `place`.
    #[inline(never)]
    fn end_group(&mut self, group: Group<Place>, place: Place) -> bool {
        if self.publish(&group.values) {
            return false;
        }
        let is_lost = place.settled(self) != 0;
        if is_lost {
            #[cfg(debug_assertions)]
            self.note_lost(&group);
            let mark = self.frames.values.lose_group(&group);
            self.undo_lost(group.start, mark, place);
        } else {
            self.lose_statement(group);
        }
        is_lost
    }

    /// The computation ends with a value that makes an identity: a declared
    /// type, a type parameter, a type reference. All threads must have the same
    /// object for it. So the value goes out at once, whatever the computation
    /// has read, and who reads it depends on nothing. The object must be
    /// complete. Gives back the value that the slot has now.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn finish_final<S: Slot>(
        &mut self,
        frame: Frame,
        slot: S,
        value: S::Value,
    ) -> S::Value {
        std::mem::forget(frame);
        if self.shares() {
            self.finish_final_shared(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn finish_final_shared<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        self.end_count();
        let start = self.frames.values.start();
        if self.low() != FINAL {
            self.close_inference_contexts(start);
        }
        let cost = self.end_cost(slot, value);
        match self.publish_one(slot, value, cost) {
            Ok(value) => {
                self.lower_memos(start, self.low());
                if let Some(group) = self.frames.values.end_final()
                    && !self.publish(&group.values)
                {
                    // Nobody has these values: the result does not refer to
                    // them.
                    self.frames.values.drop_group(&group);
                    self.lose_memos(start);
                }
                self.note_cost(cost);
                value
            }
            Err(winner) => self.lose_running(slot, value, winner),
        }
    }

    /// As `finish`, for a slot that `set_unfinished` gave a value. No memo of
    /// exact mode keeps what comes from that one: its readers call
    /// `sees_unfinished`. So this write is no change for them.
    #[inline]
    #[must_use = "the slot can have another value"]
    pub(crate) fn settle<S: Slot>(&mut self, frame: Frame, slot: S, value: S::Value) -> S::Value {
        if self.has_frames() {
            return self.finish(frame, slot, value);
        }
        lazy::settle(|| self.finish(frame, slot, value))
    }

    /// A value can be seen now that looks like the last one: a table without
    /// its late members, a flag before its answer. In exact mode no memo keeps
    /// anything until `close_part`. In a store the slot of the value tells it
    /// (`set_unfinished`).
    #[inline]
    pub(crate) fn open_part(&mut self) {
        if !self.has_frames() {
            self.infer_memo.open();
        }
    }

    #[inline]
    pub(crate) fn close_part(&mut self) {
        if !self.has_frames() {
            self.infer_memo.close();
        }
    }

    /// `set_unfinished` and `open_part`.
    #[inline]
    pub(crate) fn show_part<S: Slot>(&mut self, slot: S, value: S::Value) {
        self.set_unfinished(slot, value);
        self.open_part();
    }

    /// As `show_part`, when who reads the value now gets another answer than
    /// who reads it later: a cycle (`set_unfinished_cycle`).
    #[inline]
    pub(crate) fn show_cycle<S: Slot>(&mut self, slot: S, value: S::Value) {
        self.set_unfinished_cycle(slot, value);
        self.open_part();
    }

    /// The end of `show_part` and `show_cycle`, as `finish`.
    #[inline]
    #[must_use = "the slot can have another value"]
    pub(crate) fn settle_part<S: Slot>(
        &mut self,
        frame: Frame,
        slot: S,
        value: S::Value,
    ) -> S::Value {
        self.close_part();
        self.settle(frame, slot, value)
    }

    /// As `show_part`, for a computation that does much other work. In exact
    /// mode only the work that reads `record` is not kept (`InferMemo::read`).
    #[inline]
    pub(crate) fn show_record<S: Slot>(&mut self, slot: S, value: S::Value, record: u32) {
        self.set_unfinished(slot, value);
        self.open_record(record);
    }

    /// As `open_part`, for `show_record`.
    #[inline]
    pub(crate) fn open_record(&mut self, record: u32) {
        if !self.has_frames() {
            self.infer_memo.open_record(record);
        }
    }

    /// The end of `show_record`, as `finish`.
    #[inline]
    #[must_use = "the slot can have another value"]
    pub(crate) fn settle_record<S: Slot>(
        &mut self,
        frame: Frame,
        slot: S,
        value: S::Value,
    ) -> S::Value {
        if !self.has_frames() {
            self.infer_memo.close_record();
        }
        self.settle(frame, slot, value)
    }

    /// The computation ends, and its result is in no slot, or `get` reads it
    /// after this.
    #[inline(always)]
    pub(crate) fn end(&mut self, frame: Frame) {
        std::mem::forget(frame);
        if self.shares() {
            self.end_shared();
        }
    }

    /// As `end`, for a computation that has no value for `slot`, because the
    /// slot has one now. When that is the one of another thread, the
    /// computation is lost, and this returns it. Else nil: a computation inside
    /// of this one has made the value.
    #[inline]
    pub(crate) fn end_known<S: Slot>(&mut self, frame: Frame, slot: S) -> S::Value {
        // With one thread a computation inside of this one has filled it.
        if self.has_frames() && !crate::fast_mode::is_one_thread() {
            let known = self.settled(slot);
            if known.to_bits() != 0 {
                return self.finish(frame, slot, known);
            }
        }
        self.end(frame);
        S::Value::from_bits(0)
    }

    /// As `finish`, where Go keeps the value that a computation inside of this
    /// one gave to the slot (`if links.x == nil { links.x = t }`).
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn finish_first<S: Slot>(
        &mut self,
        frame: Frame,
        slot: S,
        value: S::Value,
    ) -> S::Value {
        if self.get(slot).to_bits() == 0 {
            return self.finish(frame, slot, value);
        }
        self.end_known(frame, slot);
        self.get(slot)
    }

    #[inline(never)]
    fn end_shared(&mut self) {
        self.end_count();
        if self.frames.values.is_unread() {
            return self.frames.values.end_unread();
        }
        self.end_slowly();
    }

    #[inline(never)]
    fn end_slowly(&mut self) {
        self.end_marks();
        self.close_inference_contexts(self.frames.values.start());
        if let Some(group) = self.frames.values.end()
            && !self.publish(&group.values)
        {
            self.lose_statement(group);
        }
    }

    /// The computation ends without a result and leaves nothing: it was a test,
    /// or it must begin in another way.
    #[cold]
    pub(crate) fn forget(&mut self, frame: Frame) {
        std::mem::forget(frame);
        if self.shares() {
            self.end_count();
            let start = self.frames.values.start();
            let mark = self.frames.values.lose_running();
            let _ = self.undo_changes(mark);
            self.lose_memos(start);
        }
    }

    /// The running computation is lost: its slot has the value `winner` of
    /// another thread. It ends and leaves nothing.
    #[cold]
    fn lose_running<S: Slot>(&mut self, slot: S, value: S::Value, winner: S::Value) -> S::Value {
        #[cfg(debug_assertions)]
        self.note_twice(slot.code(), winner.to_bits(), value.to_bits(), true);
        let _ = value;
        let start = self.frames.values.start();
        let mark = self.frames.values.lose_running();
        self.undo_lost(start, mark, slot.place());
        winner
    }

    /// `start`: of the lost computation, and `mark`: the changes of the job at
    /// that time. `place` has the value of the winner.
    #[cold]
    fn undo_lost(&mut self, start: Time, mark: u32, place: Place) {
        debug_assert!(
            !crate::fast_mode::is_one_thread(),
            "a computation of {} is lost in one thread: its fact needs `begin_fact`",
            place.kind_name(),
        );
        Stats::add_lost(place.kind_name());
        let changes_stay = self.frames.values.has_changed_older(start);
        Stats::add(|stats| &stats.older_changes, usize::from(changes_stay));
        self.undo_job(mark);
        self.lose_memos(start);
        self.take_cost(place);
    }

    /// Takes back what a lost computation has changed in the job.
    fn undo_job(&mut self, mark: u32) {
        let errors = self.undo_changes(mark);
        Stats::add(|stats| &stats.undone_errors, errors);
    }

    /// The part of `undo_job` that a trial needs, too. Returns how many errors
    /// are gone.
    fn undo_changes(&mut self, mark: u32) -> usize {
        for (signature, type_parameters, this) in self.job.late_signatures(mark) {
            // All threads see the signature when its function is checked.
            let checked = ContextChecked(signature.declaration());
            if self.get(checked) == NodeCheckFlags::NONE {
                signature.set_type_parameters(type_parameters);
                signature.set_this_parameter(this);
            }
        }
        self.job.undo(mark)
    }

    /// The values go to their slots in one step, or none of them does because
    /// another thread was the first at one of the slots.
    fn publish(&mut self, values: &[Private<Place>]) -> bool {
        let is_own =
            |c: &Self, it: &Private<Place>| c.frames.has_own_kinds && own_kinds().has(it.place);
        // The cost of a value that must be in `keep_apart`.
        let cost_apart =
            |it: &Private<Place>| CostId::of(it.value).filter(|_| !it.place.has_room());
        let is_member = |it: &&Private<Place>| matches!(it.place, Place::Members(_));
        let mut group = Vec::with_capacity(values.len());
        for it in values {
            if !is_own(self, it) {
                let word = cost_apart(it).map_or(it.value, |cost| cost.get().value);
                group.extend(it.place.write(self, word));
            }
        }
        pause_at(Pause::Commit);
        let c = &*self;
        let fill = || {
            for it in values {
                if !is_own(c, it) && (cost_apart(it).is_none() || is_member(&it)) {
                    it.place.fill(c, value_of(it.value));
                }
            }
        };
        if !commit(&mut group, fill) {
            return false;
        }
        pause_at(Pause::Values);
        // The results of comparisons are the last: they say something about
        // types, which must have their members then.
        for is_first in [true, false] {
            for it in values.iter().filter(|it| is_member(it) == is_first) {
                if is_own(self, it) {
                    continue;
                }
                if let Some(cost) = cost_apart(it) {
                    self.keep_apart(it.code, cost);
                } else if let Place::Related(slot) = it.place {
                    // The other slots have their cost since `commit`.
                    slot.complete(self, RelationComparisonResult(it.value));
                } else {
                    it.place.complete(self, value_of(it.value));
                }
            }
        }
        for it in values {
            if is_own(self, it) {
                self.frames.values.keep_own(it.code, it.value);
            }
            #[cfg(debug_assertions)]
            self.note_final(it.place, it.code, true);
        }
        true
    }

    /// For `recheck_facts`.
    #[cfg(debug_assertions)]
    fn note_final(&mut self, place: Place, code: u64, in_group: bool) {
        if let Some(recheck) = &mut self.recheck {
            recheck.note_final(place, code, in_group);
        }
    }

    /// For `recheck_facts`: `second` is dropped, because the slot has `first`.
    #[cfg(debug_assertions)]
    fn note_twice(&mut self, code: u64, first: u32, second: u32, in_group: bool) {
        if let Some(recheck) = &mut self.recheck {
            recheck.note_twice(code, first, value_of(second), in_group);
        }
    }

    /// For `recheck_facts`: the arguments of the computation of a slot whose
    /// key is a hash.
    #[cfg(debug_assertions)]
    pub(crate) fn note_call<S: Slot>(&mut self, slot: S, call: super::recheck::Call) {
        if let Some(recheck) = &mut self.recheck {
            recheck.note_call(slot.code(), call);
        }
    }

    /// For `recheck_facts`: a statement whose private values nobody needs.
    /// No other computation runs.
    #[cfg(debug_assertions)]
    pub(super) fn alone<T>(&mut self, compute: impl FnOnce(&mut Self) -> T) -> T {
        let statement = self.frames.values.begin_statement(false);
        // As each expression does. Else all of them reach the limit together,
        // also with the costs that they pay.
        self.begin_count();
        let result = compute(self);
        let _ = self.end_statement(statement);
        self.frames.drop_private_values();
        result
    }

    /// The start of the first checker is over. Each checker of Go has these
    /// values then. So all are final, also those with an error.
    pub(super) fn publish_start(&mut self) {
        if let Some(group) = self.frames.values.take_all() {
            let is_first = self.publish(&group.values);
            debug_assert!(is_first, "no other thread runs");
        }
    }

    /// The commit of `group` has failed, and the caller has no value of the
    /// other thread to go on with.
    #[cold]
    fn lose_statement(&mut self, group: Group<Place>) {
        #[cfg(debug_assertions)]
        self.note_lost(&group);
        let known = (group.values.iter()).map(|private| private.place.settled(self) != 0);
        let known: Vec<bool> = known.collect();
        Stats::add_lost_group(|| {
            let first = known.iter().position(|&known| known);
            first.map_or("None", |first| group.values[first].place.kind_name())
        });
        let start = group.start;
        self.frames.values.lose_statement(group, &known);
        self.lose_memos(start);
    }

    /// For `recheck_facts`.
    #[cfg(debug_assertions)]
    fn note_lost(&mut self, group: &Group<Place>) {
        for private in &group.values {
            let first = private.place.settled(self);
            if first != 0 {
                self.note_twice(private.code, first, private.value, true);
            }
        }
    }

    /// `flow_type_cache` gets the type of `node`.
    pub(crate) fn keep_flow_type(&mut self, node: Node, t: TypeId) {
        let (low, now) = (self.low_for_cache(), self.now());
        let asked = self.asks_until(low);
        (self.flow_type_cache).insert(lasting(node), t, low, asked, now);
    }

    /// The running computation takes `t`, the type of `node`, from
    /// `flow_type_cache`. When it does not say what `t` has asked for, it computes
    /// the type again, for the questions alone: two types of one object literal
    /// are not the same.
    #[cold]
    #[inline(never)]
    pub(crate) fn take_flow_type(&mut self, node: Node, t: TypeId, low: Time, asked: Time) {
        self.depends_on(low);
        if asked != FINAL {
            self.frames.values.repeat_asks();
        }
        if self.is_unheard(asked) {
            let now = self.now();
            self.flow_type_cache.insert(node, t, low, now, now);
            self.check_expression_ex(node, CheckMode::TYPE_ONLY);
        }
    }

    /// The node builder keeps the text that the running print has made.
    pub(super) fn keep_text(&mut self, key: TextKey) {
        if self.has_frames() {
            let (low, now) = (self.low_for_cache(), self.now());
            let asked = self.asks_until(low);
            self.frames.texts.insert_made(key, (), low, asked, now);
        }
    }

    /// The running print takes a text that the node builder has kept.
    pub(super) fn take_text(&self, key: TextKey) {
        if self.has_frames()
            && let Some(((), low, _)) = self.frames.texts.get(key)
        {
            self.depends_on(low);
        }
    }

    /// The texts that were made since `start`. The node builder drops them, too.
    pub(super) fn take_texts(&mut self, start: Time) -> Vec<TextKey> {
        self.frames.texts.take_since(start)
    }

    /// Forgets all texts and the module specifiers in them. No print runs.
    pub(super) fn forget_node_builder(&mut self) {
        self.type_to_string_nodebuilder = None;
        self.frames.texts.clear();
    }

    /// The caches drop what is not final and was made since `start`: see
    /// `goport_cell::frames`.
    #[inline]
    fn lose_memos(&mut self, start: Time) {
        self.open_variances.lose(start);
        if self.job_order.lose(start) {
            self.infer_memo.end_job();
        }
        self.frames.asks.get_mut().lose(start);
        self.forget_printed_types(start);
        if self.frames.values.has_cached(start) {
            self.clear_unfinished_caches(start);
        }
    }

    /// The computation since `start` has read something of the time `low`, and
    /// its caller does not hear it. So the caches keep it with their values.
    #[inline]
    fn lower_memos(&mut self, start: Time, low: Time) {
        if low < start && self.frames.values.has_cached(start) {
            self.lower_unfinished_caches(start, low);
        }
    }

    // A cache must be here and in `clear_unfinished_caches` when it uses
    // `low_for_cache`. `shared_flows` does not: only a loop computes something
    // between two of them, and it takes back its own (`walk_loop_in_store`).
    #[inline(never)]
    fn lower_unfinished_caches(&mut self, start: Time, low: Time) {
        self.flow_type_cache.lower(start, low);
        self.frames.texts.lower(start, low);
        let active = self.active_mappers.len();
        for cache in &mut self.active_type_mappers_caches[..active] {
            if cache.low < ASKED {
                cache.low = low.min(cache.low);
            }
        }
        self.popped_contextual_info = Default::default();
        for info in &mut self.contextual_infos {
            if info.low < ASKED {
                info.low = low.min(info.low);
            }
        }
    }

    #[inline(never)]
    fn clear_unfinished_caches(&mut self, start: Time) {
        self.flow_type_cache.drop_unfinished(start);
        self.clear_active_mapper_caches();
        // The types on the stack stay: computations that still run made them.
        self.popped_contextual_info = Default::default();
        for info in &mut self.contextual_infos {
            info.is_const_context = None;
            info.apparent_type = TypeId::NIL;
        }
    }

    /// Runs `run` to see its result. It leaves nothing, as a lost computation.
    /// Also true when it has changed older state, as a cycle does.
    #[cold]
    pub(super) fn try_out<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> (R, bool) {
        let last_type = self.last_type_id();
        let older = self.older_state();
        let changes = self.frames.values.begin_trial(self.job.changes());
        let result = self.find_alone(run);
        let start = self.frames.values.start();
        self.close_inference_contexts(start);
        let (mark, has_changed) = self.frames.values.end_trial(changes);
        self.undo_changes(mark);
        // `note_tried` drops the ones with lost types.
        let ways = std::mem::take(&mut self.job_order.ways);
        self.lose_memos(start);
        self.job_order.ways = ways;
        self.set_back(older);
        self.note_tried(last_type);
        (result, has_changed)
    }

    /// All that `changes_older` is for, and the counts of the statement.
    fn older_state(&self) -> OlderState {
        let mut inferences = Vec::new();
        for (_, context) in &self.frames.contexts {
            // `push` writes in place, so the list itself does not tell it.
            let sites = context.intra_expression_inference_sites();
            inferences.push(sites.len() as u32);
            inferences.extend(sites.iter().map(|site| site.to_bits()));
            inferences.extend([
                context.inferred_type_parameters().to_bits(),
                context.outer_return_mapper().to_bits(),
            ]);
            Self::push_inferences(context.inferences(), &mut inferences);
        }
        OlderState {
            mark: self.resolution_mark(),
            resolutions: self.type_resolutions.iter().map(|it| it.result).collect(),
            inferences,
            instantiations: (self.instantiation_count, self.total_instantiation_count),
        }
    }

    fn set_back(&mut self, older: OlderState) {
        (self.instantiation_count, self.total_instantiation_count) = older.instantiations;
        self.drop_lost_resolutions(older.mark);
        let mut closes_cycle = false;
        for (resolution, result) in self.type_resolutions.iter_mut().zip(older.resolutions) {
            closes_cycle |= resolution.result != result;
            resolution.result = result;
        }
        self.job_order.closes_cycle |= closes_cycle;
        let mut words = older.inferences.into_iter();
        for (_, context) in &self.frames.contexts {
            let mut next = || words.next().expect("each context has it");
            let mut sites = Grow::NIL;
            for _ in 0..next() {
                let site = IntraExpressionInferenceSite::from_bits(next());
                sites = sites.push(&self.heap, site);
            }
            context.set_intra_expression_inference_sites(sites);
            context.set_inferred_type_parameters(List::from_bits(next()));
            context.set_outer_return_mapper(MapperId::from_bits(next()));
            self.set_inferences(context.inferences(), &mut words);
            for inference in context.inferences().iter() {
                if !inference.is_fixed() {
                    inference.inferred_type().init(TypeId::NIL);
                }
            }
        }
    }

    /// Moves when a computation is lost.
    pub(super) fn losses(&self) -> u32 {
        self.frames.values.losses()
    }

    /// Runs a statement: code of which only its errors are used. What it has
    /// read says nothing about the code around it, but for a fact: who reads the
    /// fact does not run the statement. So its errors belong to the fact, and
    /// also a value that is for this job only: when another job asks for that
    /// one, it can close a circle with what runs around the fact. The values
    /// that it has made belong to the fact, too. When one of them waits for an
    /// older computation, so does the fact: `typeof this` in a parameter of a
    /// method has another type while the object literal is checked than after
    /// it, and only the first check of the method asks for it there. When the
    /// statement is lost, its errors can be wrong. It then runs again, and finds
    /// the values of the other thread.
    #[inline(always)]
    pub(crate) fn run_statement(&mut self, run: impl Fn(&mut Self)) {
        if self.has_frames() {
            self.run_shared_statement(&run);
        } else {
            run(self);
        }
    }

    /// The running statement runs again, with the one around it or with the
    /// whole check. Private values can be gone.
    pub(super) fn is_lost(&self) -> bool {
        self.frames.values.is_lost() || self.job.is_lost
    }

    fn run_shared_statement(&mut self, run: &dyn Fn(&mut Self)) {
        // What a lost check finds is wrong (`note_instantiations`), and others
        // would get it.
        if self.is_lost() {
            // A fact around it does not have all errors. So nobody gets it.
            if !self.frames.values.is_idle() {
                self.never_final();
            }
            return;
        }
        if self.frames.values.is_idle() {
            self.job.keep_changes();
            // PERF: see `drop_ended_resolutions`. What other statements have
            // left says nothing here.
            self.type_resolutions.clear();
        }
        let mark = self.job.changes();
        let resolutions = self.resolution_mark();
        let lookups = lookup_count();
        let found = self.job.found();
        let older = self.private_values();
        let costs = self.frames.costs.get_mut().found();
        for round in 0.. {
            // A fault: the values of the other threads must fit together. It
            // ends with values that can be a mix.
            let is_last = round == 10;
            if is_last {
                self.reach_limit();
            }
            // After the check of a file only `begin_emit` can check it again.
            let is_late = self.checking_file.is_nil() && self.frames.values.is_idle();
            let statement = self.frames.values.begin_statement(is_last || is_late);
            self.begin_count();
            run(self);
            let low = self.low();
            #[cfg(feature = "stress")]
            if round == 0 && goport_cell::stress::loses_statement() {
                self.frames.values.lose();
            }
            if self.end_quiet_statement(&statement)
                || !self.end_statement(statement)
                // Nobody asks for its errors any more.
                || is_last
                || self.is_canceled()
            {
                let mut needs = self.frames.values.waits_since(older);
                if low == 0 || self.job.found() != found {
                    needs = needs.min(low);
                }
                if needs != FINAL && !self.frames.runs_only_statements() {
                    self.depends_on(needs);
                }
                Stats::add_rounds(round);
                self.tell_private_values();
                return;
            }
            self.undo_job(mark);
            self.drop_lost_resolutions(resolutions);
            self.forget_lookups(lookups);
            // The statement counts from 0 again, also what it has paid.
            self.frames.costs.get_mut().forget_since(costs);
            self.frames.rounds += 1;
        }
    }

    /// Forgets the lookups since `lookup_count` was `count`. The node builder
    /// has the module specifiers, and would find them without a lookup.
    pub(super) fn forget_lookups(&mut self, count: usize) {
        forget_lookups(count);
        self.forget_specifiers();
    }

    /// `run_statement` in two parts, for the transforms of an emit: they borrow
    /// the checker for each question. `round`: how many times they were lost.
    pub(crate) fn begin_emit(&mut self, round: usize) -> EmitStatement {
        if self.frames.values.is_idle() {
            if std::mem::take(&mut self.job.outputs().is_check_lost) {
                self.check_lost_file();
            }
            self.job.keep_changes();
            self.drop_ended_resolutions();
        }
        let outputs = self.job.outputs();
        outputs.is_emitting = true;
        let visible = outputs.visible.clone();
        EmitStatement {
            changes: self.job.changes(),
            lookups: lookup_count(),
            visible,
            resolutions: self.resolution_mark(),
            statement: self.frames.values.begin_statement(round == 10),
        }
    }

    /// False when the statement is lost: the transforms must run again.
    pub(crate) fn end_emit(&mut self, emit: EmitStatement) -> bool {
        self.job.outputs().is_emitting = false;
        let is_good =
            self.end_quiet_statement(&emit.statement) || !self.end_statement(emit.statement);
        if !is_good {
            self.undo_changes(emit.changes);
            self.drop_lost_resolutions(emit.resolutions);
            self.job.outputs().visible = emit.visible;
            self.forget_lookups(emit.lookups);
            self.frames.costs.get_mut().forget();
            self.frames.rounds += 1;
        }
        is_good
    }

    /// False when the statement has read or left something that is not final.
    /// Then nothing has changed, and `end_statement` ends it.
    #[inline(always)]
    fn end_quiet_statement(&mut self, statement: &Statement) -> bool {
        let start = self.frames.values.start();
        if !self.frames.values.end_quiet_statement(statement) {
            return false;
        }
        if self.frames.values.is_idle() && self.frames.values.has_cached(start) {
            self.settle_memos();
        }
        true
    }

    /// True when the statement is lost.
    #[inline(never)]
    fn end_statement(&mut self, statement: Statement) -> bool {
        let (start, low) = (self.frames.values.start(), self.low());
        self.close_inference_contexts(start);
        let values = &self.frames.values;
        let mixed = values.first_mixed(|place| match place {
            // `link_property`: the own one and the public one say the same.
            Place::NodeSymbol(NodeSymbol(node)) if !is_identifier(node) => 0,
            _ => place.settled(self),
        });
        let lost = match self.frames.values.end_statement(statement, mixed) {
            Ended::Final => false,
            Ended::Group(group) => {
                let lost = !self.publish(&group.values);
                if lost {
                    self.frames.values.lose_group(&group);
                }
                lost
            }
            Ended::Lost => true,
            Ended::LostAround => {
                // What still runs of the statement around it must not find them.
                self.lose_memos(start);
                return false;
            }
            Ended::AllLost => {
                self.lose_memos(0);
                self.job.is_lost = self.checking_file.is_some();
                self.job.outputs().is_check_lost = !self.job.is_lost;
                !self.job.is_lost
            }
        };
        if lost {
            self.lose_memos(start);
        } else {
            self.lower_memos(start, low);
            if self.frames.values.is_idle() {
                self.settle_memos();
            }
        }
        lost
    }

    /// The statements of a file begin or end. A private value that does not fit to
    /// the ones of other threads can be found later than by the next statement, but
    /// before the file ends: then its check begins again.
    pub(super) fn let_looks_wait(&mut self, can_wait: bool) {
        if self.has_frames() && self.frames.values.let_looks_wait(can_wait) && !can_wait {
            self.run_statement(|c| c.never_final());
        }
    }

    /// The outermost statement has ended: a time says nothing after it.
    fn settle_memos(&mut self) {
        self.flow_type_cache.settle();
        self.frames.texts.settle();
        self.popped_contextual_info = Default::default();
        debug_assert!(self.active_mappers.is_empty() && self.contextual_infos.is_empty());
    }

    /// The running computation makes inferences in `context`. When it has
    /// ended, the context does not change any more.
    pub(crate) fn open_inference_context(&mut self, context: InferenceContextId) {
        let now = self.now();
        context.set_time(now);
        if self.has_frames() {
            self.frames.contexts.push((now, context));
            // So `end` closes the context.
            self.depends_on(now);
        }
    }

    /// Takes the open context `n` away, for another use of its memory. False
    /// when a context after it is still open.
    pub(super) fn forget_inference_context(&mut self, n: InferenceContextId) -> bool {
        let is_last = self.frames.contexts.last().is_some_and(|it| it.1 == n);
        if is_last {
            self.frames.contexts.pop();
        }
        is_last || !self.has_frames()
    }

    fn close_inference_contexts(&mut self, start: Time) {
        while let Some(&(time, context)) = self.frames.contexts.last()
            && time >= start
        {
            self.frames.contexts.pop();
            context.set_time(FINAL);
        }
    }

    /// The time for unfinished state that is made now.
    #[inline(always)]
    pub(crate) fn now(&self) -> Time {
        self.frames.values.now()
    }

    /// The oldest unfinished state that the running computation has read.
    #[inline(always)]
    pub(crate) fn low(&self) -> Time {
        self.frames.values.low()
    }

    /// True when the running computation is not final, by what it has read so
    /// far.
    #[inline]
    pub(crate) fn has_read_unfinished(&self) -> bool {
        self.has_frames() && self.low() != FINAL
    }

    /// `low`, or `ASKED`, for a cache that is not a fact and ends with its
    /// computation. It keeps it with its values, for `depends_on`. It must be in
    /// `clear_unfinished_caches`.
    #[inline(always)]
    pub(crate) fn low_for_cache(&self) -> Time {
        self.frames.values.low_for_cache()
    }

    /// How many values only this job knows.
    pub(crate) fn private_values(&self) -> usize {
        self.frames.values.len()
    }

    /// Moves when unfinished state is read, and when the computation asks for
    /// something that its value must say (`asks.rs`). A cache that is not a fact
    /// and lives longer than a computation keeps a value only when this did not
    /// move while the value was computed: a time says nothing later.
    #[inline(always)]
    pub(crate) fn unfinished_reads(&self) -> u64 {
        self.frames.values.reads()
    }

    /// Moves only when unfinished state is read.
    pub(crate) fn open_reads(&self) -> u64 {
        self.frames.values.open_reads()
    }

    /// The running computation has read unfinished state that was made at
    /// `time`.
    #[inline(always)]
    pub(crate) fn depends_on(&self, time: Time) {
        self.frames.values.depends_on(time);
    }

    /// The running computation has read the type that a loop has so far. A
    /// fact that comes from it is never final: it has another value when it is
    /// asked for before the loop, or after it. `time`: see `ends_loop`.
    #[inline]
    pub(crate) fn reads_loop(&self, time: Time) {
        self.frames.values.read_loop(time);
        let newest = &self.frames.read_loop;
        newest.set(newest.get().max(time));
    }

    /// True when a type that the running computation has read can come from a
    /// loop that was not complete. The caches of a flow analysis keep it for
    /// longer than the loop, as in Go (`sharedFlows`).
    pub(super) fn can_know_loop(&self) -> bool {
        self.low() <= self.frames.read_loop.get()
    }

    /// The flow analysis has walked a path that leads back to a loop. It has
    /// begun at `time` (`now`).
    #[inline]
    pub(crate) fn ends_loop(&self, time: Time) {
        self.frames.values.end_loop(time);
    }

    /// As `depends_on`, for the read of something that is open: a mark, a
    /// stack or a context. When it is closed, the same question has another
    /// answer. So the memos must know it too (`touches`).
    #[inline]
    pub(crate) fn sees_unfinished(&self, time: Time) {
        lazy::touch();
        self.depends_on(time);
    }

    /// As `sees_unfinished`, for state that gives the running fact another value
    /// than a question from outside. The computation that has made the state at
    /// `time` gets the same answer each time. But a fact that has begun since
    /// then, as the type of `[b]` in `{ [b]: b }`, belongs to who asks first.
    pub(crate) fn sees_context(&self, time: Time) {
        self.sees_unfinished(time);
        if self.has_frames() && self.frames.values.start() > time {
            self.close_cycle(time);
        }
    }

    /// True when other threads see the slots, so `depends_on` has an effect.
    #[inline(always)]
    pub(crate) fn has_frames(&self) -> bool {
        self.frames.values.is_on()
    }

    /// Before the running computation changes unfinished state that was made at
    /// `time`, when `FileJob::undo` does not take it back: an inference in the
    /// context of a call around it, the result of an outer resolution. When the
    /// computation is lost, the change stays. So its statement runs again.
    #[inline]
    pub(crate) fn changes_older(&mut self, time: Time) {
        if self.shares() {
            self.frames.values.changes_older(time);
        }
    }

    /// A cycle that began at `time` is closed. No computation since then is
    /// final, also not one around a statement.
    #[cold]
    pub(crate) fn close_cycle(&self, time: Time) {
        if self.has_frames() {
            if self.compares_in_doubt() {
                self.first_decides();
            }
            self.frames.values.close_cycle(time);
        }
    }

    /// The running statement is lost, and it runs again: the comparison `pair` has
    /// found another answer than `known`, the one of another thread. So one of the
    /// two has read values that do not fit together.
    ///
    /// A comparison that has failed runs again for the text of its error, and then it
    /// can succeed. In Go the last answer counts. Here the statement finds both each
    /// time, so it does not run for a third time: the program is checked as Go does.
    #[cold]
    pub(super) fn lose_to(&mut self, pair: Related, known: RelationComparisonResult) {
        debug_assert!(
            !crate::fast_mode::is_one_thread()
                || self.limit_decides.get()
                || known.intersects(RelationComparisonResult::FAILED),
            "two answers in one thread"
        );
        Stats::add(|stats| &stats.other_answers, 1);
        self.frames.values.lose();
        let rounds = self.frames.rounds;
        let before = self.frames.other_answer.replace((pair, rounds));
        if before.is_some_and(|(last, round)| last == pair && round != rounds) {
            self.reach_limit();
        }
    }

    /// The caller keeps a value that has read an open loop. In Go it stays, too:
    /// the first file that walks the loops of a file decides what the later files
    /// of its checker find there. `current_node` is in the file of the loop: only
    /// an expression reads one.
    #[cold]
    #[inline(never)]
    fn keep_from_loop(&self) {
        if self.current_node.is_some() {
            let file = get_source_file_of_node(self.current_node);
            self.job_order.loops.borrow_mut().files.insert(file);
        }
        self.never_final();
    }

    /// What this job leaves of the loops that it has walked.
    pub(crate) fn take_loops(&self) -> Loops {
        let mut loops = self.job_order.loops.take();
        if !loops.files.is_empty() {
            // Each job makes its own lists.
            let is_list = |place| matches!(place, Place::FlowLoopTrail(_) | Place::Members(_));
            let values = self.frames.values.ready_with_codes();
            let values = values.filter(|&(_, place, _)| !is_list(place));
            loops.values = values
                .map(|(code, _, word)| (code, value_of(word)))
                .collect();
        }
        loops
    }

    /// The running computation has stopped at a limit, or its result is right
    /// for this checker only.
    #[inline]
    pub(crate) fn never_final(&self) {
        if self.has_frames() {
            self.depends_on(0);
        }
    }

    /// The value of a fact, or nil.
    #[inline(always)]
    pub fn get<S: Slot>(&self, slot: S) -> S::Value {
        match slot.load(self) {
            Some(value) if value.to_bits() != 0 => value,
            _ => self.get_not_public(slot),
        }
    }

    /// As `get`, where Go only looks if the value is there, and does not make it.
    /// So the file has not needed it yet: it does not pay for it, and does not
    /// meet what its computation has found (`costs.rs`).
    #[inline(always)]
    pub(crate) fn peek<S: Slot>(&self, slot: S) -> S::Value {
        let value = self.look(slot, |_| ());
        if value.to_bits() != 0 {
            return value;
        }
        self.get_not_public(slot)
    }

    #[inline(always)]
    fn get_not_public<S: Slot>(&self, slot: S) -> S::Value {
        if S::COUNTS_NIL && !self.has_frames() {
            lazy::touch();
        }
        self.get_private(slot)
    }

    /// As `get`, for a fact that most objects never get: no value does not
    /// count (`touches`).
    #[inline]
    pub(crate) fn get_optional<S: Slot>(&self, slot: S) -> S::Value {
        match slot.load(self) {
            Some(value) if value.to_bits() != 0 => value,
            _ => self.get_private(slot),
        }
    }

    /// True when the computation that began at `start` has read what an older
    /// one has put there for itself, and no cycle. So its value becomes final
    /// with the older one, and who starts here gets another answer.
    pub(crate) fn waits_for_older(&self, start: Time) -> bool {
        self.has_frames() && (1..start).contains(&self.low())
    }

    /// True when `get` finds the value that a running computation has put there
    /// for itself (`set_unfinished`, `show_part`). False in exact mode.
    pub(crate) fn is_unfinished<S: Slot>(&self, slot: S) -> bool {
        self.shares() && self.frames.values.is_unfinished(slot.code())
    }

    /// The value of a fact when it is final, or nil. For a cache that lives
    /// longer than the running computation.
    #[inline(always)]
    pub(crate) fn get_final<S: Slot>(&self, slot: S) -> S::Value {
        slot.load(self).unwrap_or(S::Value::from_bits(0))
    }

    /// `get_final`, and it waits when another thread commits the fact now. It
    /// is no read: the running computation asks if another thread was faster.
    #[inline]
    pub(super) fn settled<S: Slot>(&self, slot: S) -> S::Value {
        self.look(slot, |_| ())
    }

    /// The value that all threads see, and `read` gets its cost. It waits when
    /// another thread commits the fact now.
    #[inline]
    pub(super) fn look<S: Slot>(&self, slot: S, mut read: impl FnMut(CostId)) -> S::Value {
        match slot.look(self, &mut read) {
            Some(value) => value,
            None if slot.is_held(self) => slot.wait(self, read),
            None => S::Value::from_bits(0),
        }
    }

    /// The value of `keep_apart`, or nil.
    #[inline]
    fn look_apart<S: Slot>(&self, slot: S, read: impl FnOnce(CostId)) -> S::Value {
        let cost = self.cost_apart(slot.code());
        cost.map(read);
        S::Value::from_bits(value_of(cost.map_or(0, CostId::word)))
    }

    /// As `get`, but a value that this thread has made for itself comes first.
    /// With `get` the value of another thread hides it.
    #[inline(always)]
    pub(crate) fn get_own<S: Slot>(&self, slot: S) -> S::Value {
        if self.shares() && self.frames.values.may_have(slot.code()) {
            let own = self.frames.values.get(slot.code());
            if own != 0 {
                return S::Value::from_bits(self.read_word(own));
            }
        }
        self.get(slot)
    }

    /// The value that this thread has made for itself, or nil: not the one of
    /// another thread.
    #[inline]
    pub(super) fn get_unshared<S: Slot>(&self, slot: S) -> S::Value {
        S::Value::from_bits(self.read_word(self.frames.values.get(slot.code())))
    }

    /// What the running computation finds in its slot before it ends: its own
    /// mark (`set_unfinished`), or what a computation inside has written there.
    /// Not `get`: another thread can have the slot by now, and then `finish`
    /// must know that this result is another one.
    #[inline(always)]
    pub(crate) fn get_result<S: Slot>(&self, slot: S) -> S::Value {
        if self.shares() {
            let word = self.frames.values.get_result(slot.code());
            return S::Value::from_bits(self.read_word(word));
        }
        self.get(slot)
    }

    /// As `get`, when the slot was nil a moment ago.
    #[inline(always)]
    pub(crate) fn get_private<S: Slot>(&self, slot: S) -> S::Value {
        if self.shares() && (slot.is_held(self) || self.frames.values.may_have(slot.code())) {
            return self.get_shared(slot);
        }
        S::Value::from_bits(0)
    }

    #[inline(never)]
    fn get_shared<S: Slot>(&self, slot: S) -> S::Value {
        let value = self.look(slot, |id| self.read_cost(slot.code(), id));
        if value.to_bits() == 0 {
            let code = slot.code();
            let word = self.frames.values.get(code);
            if let Some(circle) = self.frames.values.take_circle(code) {
                self.note_first(code, code);
                circle.for_each(|member| self.note_first(member, code));
            }
            // A mark of a computation that asks for the newest type resolution.
            // When the resolution is first, it asks for that computation, meets
            // itself, and that is an error. So each job has to find out itself.
            // The same for the mark of a cycle. A check inside of a value can
            // read it, and who takes the value does not find the cycle.
            let resolution = self.type_resolutions.last();
            let time = resolution.map_or(0, |resolution| resolution.time);
            if let Some(mark) = self.frames.values.mark_before(code, time) {
                self.close_cycle(mark);
                self.note_first(code, code);
                if let Some(resolution) = resolution {
                    self.note_first((resolution.target, resolution.property_name), code);
                }
            }
            return S::Value::from_bits(self.read_word(word));
        }
        value
    }

    /// The type of an instantiation, or nil, and the depth of its evaluation.
    #[inline]
    pub(super) fn get_with_depth(&self, key: CacheHashKey) -> (TypeId, u8) {
        if self.has_frames() {
            self.get_shared_with_depth(key)
        } else {
            self.frames.instantiations.get_own(key)
        }
    }

    #[inline(never)]
    fn get_shared_with_depth(&self, key: CacheHashKey) -> (TypeId, u8) {
        let read = |id| self.read_cost(Instantiation(key, 0).code(), id);
        let known = self.frames.instantiations.get(key, read);
        match known {
            Some(known) if known.0.is_some() => known,
            _ => {
                let slot = Instantiation(key, 0);
                let t = self.get_private(slot);
                if t.is_nil() {
                    return (t, 0);
                }
                let depth = match self.frames.values.place(slot.code()) {
                    Some(Place::Instantiation(slot)) => slot.1,
                    // Another thread has published it since the first look.
                    _ => {
                        let known = self.frames.instantiations.get(key, |_| ());
                        known.map_or(0, |known| known.1)
                    }
                };
                (t, depth)
            }
        }
    }

    /// Gives a fact its value, and gives back the value that the slot has
    /// now. The caller goes on with that one: in a slot that threads share the
    /// first value stays, and all of them must use the same. With one checker
    /// it is `value`.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn set<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.shares() {
            self.set_shared(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn set_shared<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        let is_unread = self.frames.values.is_unread();
        if is_unread && value.to_bits() != 0 && self.is_only_for_slot(slot) {
            return either(self.publish_to_slot(slot, value));
        }
        self.set_slowly(slot, value)
    }

    #[inline(never)]
    fn set_slowly<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        let cost = self.cost_of_asks(slot, value);
        if self.low() == FINAL && value.to_bits() != 0 {
            return either(self.publish_one(slot, value, cost));
        }
        if self.frames.values.is_from_loop() {
            self.keep_from_loop();
        }
        // Another thread was faster, or a computation inside of this one. The
        // caller can take that value, because nobody has seen the own one.
        let known = self.settled(slot);
        let values = &mut self.frames.values;
        if known.to_bits() != 0 && !values.has(slot.code()) {
            #[cfg(debug_assertions)]
            self.note_twice(slot.code(), known.to_bits(), value.to_bits(), true);
            return known;
        }
        let word = cost.map_or(value.to_bits(), CostId::word);
        values.put(slot.code(), slot.place(), word);
        value
    }

    /// As `set`, for a value that does not depend on what the running
    /// computation has read, as a new object that is made from the key of the
    /// slot alone.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn set_final<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.shares() {
            self.set_final_shared(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn set_final_shared<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.is_only_for_slot(slot) {
            return either(self.publish_to_slot(slot, value));
        }
        either(self.publish_one(slot, value, None))
    }

    /// The value of the slot is in no other place: the private list has none
    /// and it is of no kind that each thread keeps.
    #[inline(always)]
    fn is_only_for_slot<S: Slot>(&self, slot: S) -> bool {
        !self.frames.values.may_have(slot.code()) && !self.frames.has_own_kinds
    }

    /// `Slot::publish`, when `is_only_for_slot`.
    #[inline(always)]
    fn publish_to_slot<S: Slot>(&mut self, slot: S, value: S::Value) -> Result<S::Value, S::Value> {
        #[cfg(debug_assertions)]
        if value.to_bits() != 0 {
            self.note_final(slot.place(), slot.code(), false);
        }
        let result = slot.publish(self, value);
        #[cfg(debug_assertions)]
        if let Err(winner) = result {
            self.note_twice(slot.code(), winner.to_bits(), value.to_bits(), false);
        }
        result
    }

    /// `publish_to_slot`, and the slot gets the cost with the value.
    #[inline]
    fn publish_with_cost<S: Slot>(
        &mut self,
        slot: S,
        value: S::Value,
        cost: Option<CostId>,
    ) -> Result<S::Value, S::Value> {
        let Some(id) = cost else {
            return self.publish_to_slot(slot, value);
        };
        if !S::HAS_ROOM {
            #[cfg(debug_assertions)]
            self.note_final(slot.place(), slot.code(), false);
            return slot.publish_apart(self, value, id);
        }
        // `value` is no value for another thread before it is in the slot.
        match self.publish_to_slot(slot, S::Value::from_bits(id.word())) {
            Err(winner) => first(winner, value),
            Ok(_) => Ok(value),
        }
    }

    /// `Slot::publish`. The private list has no value of the slot after it.
    #[inline(never)]
    fn publish_one<S: Slot>(
        &mut self,
        slot: S,
        value: S::Value,
        cost: Option<CostId>,
    ) -> Result<S::Value, S::Value> {
        // Go computes some facts each time (`check_property_access_...`), so
        // there can be a value for types that were not complete.
        if self.frames.values.may_have(slot.code()) {
            self.frames.values.drop_all(slot.code());
        }
        if self.frames.has_own_kinds && own_kinds().has(slot.place()) {
            self.frames.values.keep_own(slot.code(), value.to_bits());
            return Ok(value);
        }
        self.publish_with_cost(slot, value, cost)
    }

    /// The fact has no value again, as when Go sets the slot to nil.
    #[inline]
    pub(crate) fn clear<S: Slot>(&mut self, slot: S) {
        if self.shares() {
            self.frames.values.forget(slot.code(), slot.place());
        } else {
            slot.store(self, S::Value::from_bits(0));
        }
    }

    /// Gives a fact a value that says "this is being computed", until `set`
    /// changes it. Who reads it depends on the running computation.
    #[inline]
    pub(crate) fn set_unfinished<S: Slot>(&mut self, slot: S, value: S::Value) {
        self.set_mark(slot, value, false);
    }

    /// As `set`, for a value that is right for this job only. Others compute
    /// the fact again. Only for a store.
    pub(crate) fn set_for_job<S: Slot>(&mut self, slot: S, value: S::Value) {
        self.frames.has_job_values = true;
        let values = &mut self.frames.values;
        values.put_for_job(slot.code(), slot.place(), value.to_bits());
    }

    /// As `set_unfinished`, when Go gives another answer to who reads the
    /// value: a cycle. So what depends on this read is never final.
    #[inline]
    pub(crate) fn set_unfinished_cycle<S: Slot>(&mut self, slot: S, value: S::Value) {
        self.set_mark(slot, value, true);
    }

    #[inline(always)]
    fn set_mark<S: Slot>(&mut self, slot: S, value: S::Value, is_cycle: bool) {
        if self.shares() {
            let values = &mut self.frames.values;
            values.put_unfinished(slot.code(), slot.place(), value.to_bits(), is_cycle);
        } else {
            slot.store(self, value);
        }
    }

    /// `related`, without the private results of this thread.
    #[inline(always)]
    pub(super) fn related_in_store(
        &self,
        kind: RelationKind,
        key: RelationKey,
    ) -> RelationComparisonResult {
        let read = |id| self.read_cost_of_result(kind, key, id);
        (self.relation_of(kind).borrow()).get_with_cost(key, read)
    }

    #[cold]
    #[inline(never)]
    fn read_cost_of_result(&self, kind: RelationKind, key: RelationKey, id: CostId) {
        self.read_cost(Related(kind, key).code(), id);
    }

    /// Go `relation.get(key)`, as `get(Related(kind, key))`.
    // PERF: the key has several words, and each function that takes the slot
    // by value writes it to the stack again. So only a private value has one.
    #[inline(always)]
    pub fn related(&self, kind: RelationKind, key: RelationKey) -> RelationComparisonResult {
        let result = self.related_in_store(kind, key);
        if result == RelationComparisonResult::NONE && self.shares() {
            return without_maker(self.get_private(Related(kind, key)));
        }
        if self.frames.has_job_values {
            return self.own_answer(kind, key, result);
        }
        result
    }

    /// The order of this job can decide the result of a comparison (`set_for_job`).
    /// Another job can make another answer public after that. Go has only the one of
    /// this job then.
    #[cold]
    #[inline(never)]
    fn own_answer(
        &self,
        kind: RelationKind,
        key: RelationKey,
        public: RelationComparisonResult,
    ) -> RelationComparisonResult {
        let slot = Related(kind, key);
        let own = RelationComparisonResult(value_of(self.frames.values.peek(slot.code())));
        let succeeds = |it: RelationComparisonResult| it & RelationComparisonResult::SUCCEEDED;
        if own == RelationComparisonResult::NONE || succeeds(own) == succeeds(public) {
            return public;
        }
        without_maker(self.get_unshared(slot))
    }

    /// Go `typeNodeLinks.Get(node).resolvedType`.
    #[inline(always)]
    pub fn linked_type(&self, node: Node) -> TypeId {
        self.get(NodeType(node))
    }

    #[inline]
    #[must_use = "the slot can have another value"]
    pub fn link_type(&mut self, node: Node, t: TypeId) -> TypeId {
        self.set(NodeType(node), t)
    }

    /// Go `signatureLinks.Get(node).resolvedSignature`.
    #[inline(always)]
    pub fn linked_signature(&self, node: Node) -> SignatureId {
        let signature = self.get(NodeSignature(node));
        if signature == self.resolving_signature {
            // The marker of a resolution that runs now is no value.
            lazy::touch();
        }
        signature
    }

    /// As `linked_signature`, for a call: Go `resolvingSignature` while the call
    /// is resolved. In a store the running computation is that mark, so what
    /// is found inside of the call does not have to wait for its end. The mark
    /// hides a signature that another job has made public since then. Go does
    /// not know it here, and the type of `this` in an argument depends on it.
    #[inline(always)]
    pub(crate) fn linked_call(&self, node: Node) -> SignatureId {
        if self.shares()
            && let Some(start) = (self.frames.values).running_since(NodeSignature(node).code())
        {
            return self.running_call(node, start);
        }
        self.linked_signature(node)
    }

    /// `linked_call`, when this job has begun with the call at `start`.
    #[inline(never)]
    fn running_call(&self, node: Node, start: Time) -> SignatureId {
        let own = self.own_signature(node);
        if own.is_some() {
            return own;
        }
        self.sees_unfinished(start);
        self.resolving_signature
    }

    /// The signature that a computation of this job has found for a call that
    /// is still resolved, or nil.
    pub fn own_signature(&self, node: Node) -> SignatureId {
        let slot = NodeSignature(node);
        if self.frames.values.has(slot.code()) {
            return self.get_own(slot);
        }
        SignatureId::NIL
    }

    #[inline]
    #[must_use = "the slot can have another value"]
    pub fn link_signature(&mut self, node: Node, signature: SignatureId) -> SignatureId {
        self.set(NodeSignature(node), signature)
    }
    /// Go `symbolNodeLinks.Get(node).resolvedSymbol`: the symbol that the
    /// node refers to, or nil.
    #[inline(always)]
    pub fn linked_symbol(&self, node: Node) -> SymbolId {
        self.get(NodeSymbol(node))
    }

    #[inline]
    #[must_use = "the slot can have another value"]
    pub fn link_symbol(&mut self, node: Node, symbol: SymbolId) -> SymbolId {
        self.set(NodeSymbol(node), symbol)
    }

    /// As `link_symbol`, for the property that an access names. Each check of
    /// the node can find another one: a type that is made again for each
    /// inference has its own, and in a loop that is not complete it is one of
    /// fewer types than at the end. In Go the last one stays. Here only the
    /// running computation sees it, when another one is public.
    #[inline]
    pub(crate) fn link_property(&mut self, node: Node, property: SymbolId) {
        let slot = NodeSymbol(node);
        if self.shares() {
            let known = self.settled(slot);
            let is_other = known.is_some() && known != property;
            if is_other || self.frames.values.is_from_loop() {
                return self.set_unfinished(slot, property);
            }
        }
        let _ = self.set(slot, property);
    }

    /// `link_property` before the type of the property is asked. True when nobody
    /// knows that type: the link is only for the running access then, and the
    /// caller asks `link_after_type`. Who finds a link does not check the access,
    /// and so it would not meet a circle in the type.
    #[inline]
    pub(crate) fn link_before_type(&mut self, node: Node, property: SymbolId) -> bool {
        let is_open = self.shares() && {
            if property.flags().intersects(SymbolFlags::MODULE_EXPORTS) {
                self.ask_module_exports(property);
            }
            self.known_type_of_symbol(property).is_none()
        };
        if is_open {
            self.frames.open_links.push((node, property));
        } else {
            self.link_property(node, property);
        }
        is_open
    }

    /// The type of the newest open link is known, or nobody asks for it.
    #[inline]
    pub(crate) fn link_after_type(&mut self) {
        let (node, property) = self.frames.open_links.pop().expect("a link is open");
        self.link_property(node, property);
    }

    /// The property that the last check of the node has found.
    #[inline]
    pub(crate) fn linked_property(&self, node: Node) -> SymbolId {
        let mut open = self.frames.open_links.iter();
        if let Some(&(_, property)) = open.find(|link| link.0 == node) {
            // Who asks first checks the access.
            self.never_final();
            return property;
        }
        self.get_own(NodeSymbol(node))
    }
}
