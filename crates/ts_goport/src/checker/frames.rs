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
//! `begin` and `end` go around the computation of a fact. They keep apart
//! what this fact depends on and what its caller has read before. A fact
//! without them is also right, but it depends on all that its caller read.
//!
//! How it works, and what a lost group is: `goport_cell::frames`.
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

use crate::checker::checker_p01::{
    AssignmentReducedKey, CachedSignatureKey, CachedTypeKey, DiscriminatedContextualTypeKey,
    EnumRelationKey, FlowLoopKey, InstantiationExpressionKey, IterationTypesKey, NarrowedTypeKey,
    PropertiesTypesKey, ReverseMappedTypeKey, UnionOfUnionKey,
};
use crate::checker::checker_p21::SHOWS_PART;
use crate::checker::relater_p1::{CacheKeyMap, RelationKey, RelationKind, fold_mul};
use crate::checker::tables::{Instantiations, Table};
use crate::prelude::*;
use goport_cell::fact::{Fact, Write, commit, wait_for};
use goport_cell::frames::{Ended, Group, Private, Statement};
pub use goport_cell::frames::{FINAL, Time};
use goport_cell::list::{List, Word};

/// The slot of a fact: a field of an object, or a key of a map. Nil means
/// that the fact is not computed.
pub trait Slot: Copy {
    type Value: Word;
    /// A read of the slot without a value counts (`Checker::touches`).
    const COUNTS_NIL: bool = false;
    /// The value that all threads see. A nil value is the same as none.
    fn load(self, c: &Checker) -> Option<Self::Value>;
    /// Writes the value into a slot that no other thread sees. A write of a
    /// value that Go keeps for later counts (`goport_cell::lazy`).
    fn store(self, c: &mut Checker, value: Self::Value);

    // For a slot that other threads see.
    /// The part of the value that decides which thread is the first, for the
    /// commit of a group. `None` when all threads write equal values.
    fn write(self, _: &Checker, _: Self::Value) -> Option<Write<'static>> {
        None
    }
    /// The rest of the value, after the commit.
    fn complete(self, c: &mut Checker, value: Self::Value) {
        self.store(c, value);
    }
    /// Gives the slot its value when it has none. Gives back the value that
    /// it has then.
    fn publish(self, c: &mut Checker, value: Self::Value) -> Self::Value {
        self.complete(c, value);
        value
    }
    /// As `load`, or nil. When another thread commits a value for the slot
    /// now, this waits for it.
    fn settled(self, c: &Checker) -> Self::Value {
        self.load(c).unwrap_or(Self::Value::from_bits(0))
    }

    /// The slot, as a value for the private list.
    fn place(self) -> Place;
    /// A number that no other slot has. It is exact for a slot in an object,
    /// and 64 bits of a hash for the key of a map.
    fn code(self) -> u64;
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
    fn load(self, _: &Checker) -> Option<T> {
        self.ready()
    }
    #[inline(always)]
    fn store(self, _: &mut Checker, value: T) {
        lazy::replaces(self.plain(), value);
        self.init(value);
    }
    #[inline(always)]
    fn write(self, _: &Checker, value: T) -> Option<Write<'static>> {
        Some(self.with(value))
    }
    #[inline(always)]
    fn complete(self, _: &mut Checker, _: T) {}
    #[inline(always)]
    fn publish(self, _: &mut Checker, value: T) -> T {
        Fact::publish(self, value)
    }
    fn settled(self, _: &Checker) -> T {
        self.published()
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

        impl Place {
            #[cfg(debug_assertions)]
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

            /// `Slot::load`, or 0.
            fn load(self, c: &Checker) -> u32 {
                fn from<S: Slot>(slot: S, c: &Checker) -> u32 {
                    slot.load(c).map_or(0, Word::to_bits)
                }
                match self {
                    Self::Field(fact) => from(fact, c),
                    $(Self::$kind(slot) => from(slot, c),)*
                }
            }

            /// `Slot::settled`.
            fn settled(self, c: &Checker) -> u32 {
                match self {
                    Self::Field(fact) => fact.settled(c),
                    $(Self::$kind(slot) => slot.settled(c).to_bits(),)*
                }
            }

            /// `Slot::write`.
            fn write(self, c: &Checker, value: u32) -> Option<Write<'static>> {
                match self {
                    Self::Field(fact) => Some(fact.with(value)),
                    $(Self::$kind(slot) => slot.write(c, Word::from_bits(value)),)*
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
    IterationTypesOf FlowLoopType ContextFreeType DiscriminatedContextualType
    InstantiationExpressionType ModuleImportAttributes EnumRelation Merged Related UnionProperty
    // Flags of a type.
    Members ReducedIntersection GenericKind UnknownLikeUnion NotGeneric
    // Of a symbol.
    Discriminant
    // Of a node.
    NodeType NodeSignature NodeSymbol ContextChecked InitializerIsUndefined EnumValues
    AssignmentsMarked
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
                let mut maps = Self {
                    $($map: Table::new(shared),)*
                };
                // It is for the loops that this checker walks now.
                maps.flow_loop_types = Table::default();
                maps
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
                fn load(self, c: &Checker) -> Option<$value> {
                    c.frames.maps.$map.get(self.0)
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
                fn publish(self, c: &mut Checker, value: $value) -> $value {
                    c.frames.maps.$map.insert(&c.heap, self.0, value)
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
    /// Go `contextFreeTypes`.
    ContextFreeType(Node) -> TypeId, context_free_types: FxHashMap<Node, TypeId>,
        |node| object_code(Kind::ContextFreeType, node.bits());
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

impl Slot for Members {
    type Value = ResolvedMembers;
    #[inline(always)]
    fn load(self, _: &Checker) -> Option<ResolvedMembers> {
        Some(self.0.known_members())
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
    fn write(self, _: &Checker, value: ResolvedMembers) -> Option<Write<'static>> {
        Some(value.claim(self.0))
    }
    fn complete(self, _: &mut Checker, value: ResolvedMembers) {
        value.publish(self.0);
    }
    fn publish(self, c: &mut Checker, value: ResolvedMembers) -> ResolvedMembers {
        if commit(&mut [value.claim(self.0)]) {
            self.complete(c, value);
        }
        self.settled(c)
    }
    fn settled(self, _: &Checker) -> ResolvedMembers {
        if !self.0.has_claimed_members() {
            return ResolvedMembers::NIL;
        }
        // The other thread can be between its two steps.
        wait_for(|| Some(self.0.known_members()).filter(|members| members.is_some()))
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
/// A write needs the depth of the evaluation too (`Checker::end_instantiation`).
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
    fn load(self, c: &Checker) -> Option<TypeId> {
        Some(c.frames.instantiations.get(self.0)?.0)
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
    fn publish(self, c: &mut Checker, value: TypeId) -> TypeId {
        (c.frames.instantiations).insert(&c.heap, self.0, self.1, value)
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

/// PERF: no Go field. `is_generic_mapped_type` is false (fast mode). The value
/// is the type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotGeneric(pub TypeId);

impl Slot for NotGeneric {
    type Value = TypeId;
    #[inline(always)]
    fn load(self, _: &Checker) -> Option<TypeId> {
        self.0.known_not_generic().then_some(self.0)
    }
    fn store(self, c: &mut Checker, value: TypeId) {
        self.0
            .put_known_not_generic(value.is_some(), c.has_frames());
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::NotGeneric(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        object_code(Kind::NotGeneric, self.0.bits())
    }
}

/// Go `ObjectFlagsIsNeverIntersection`: the never type, or the intersection
/// itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReducedIntersection(pub TypeId);

impl Slot for ReducedIntersection {
    type Value = TypeId;
    #[inline(always)]
    fn load(self, c: &Checker) -> Option<TypeId> {
        let flags = self.0.object_flags();
        if !flags.intersects(ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED) {
            None
        } else if flags.intersects(ObjectFlags::IS_NEVER_INTERSECTION) {
            Some(c.never_type)
        } else {
            Some(self.0)
        }
    }
    fn store(self, c: &mut Checker, value: TypeId) {
        let mut flags = ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED;
        if value == c.never_type {
            flags |= ObjectFlags::IS_NEVER_INTERSECTION;
        }
        self.0.add_object_flags(flags, c.has_frames());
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
    fn load(self, c: &Checker) -> Option<SymbolId> {
        if c.tables.union_properties.is_shared() {
            return c.tables.union_properties.get(self);
        }
        let cache = c.property_cache_table(self.t, self.without_augment);
        Some(cache.get(self.name))
    }
    fn store(self, c: &mut Checker, value: SymbolId) {
        let cache = c.property_cache_table(self.t, self.without_augment);
        lazy::replaces(cache.get(self.name), value);
        cache.set(&c.heap, self.name, value);
    }
    fn write(self, c: &Checker, value: SymbolId) -> Option<Write<'static>> {
        let fact = c.tables.union_properties.fact(&c.heap, self)?;
        Some(fact.with(value.to_bits()))
    }
    fn complete(self, _: &mut Checker, _: SymbolId) {}
    fn publish(self, c: &mut Checker, value: SymbolId) -> SymbolId {
        c.tables.union_properties.insert(&c.heap, self, value)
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
    fn load_flags(self, c: &Checker) -> Self::Flags;
    fn or_flags(self, c: &mut Checker, flags: Self::Flags);
}

impl Flagged for TypeId {
    type Flags = ObjectFlags;
    #[inline(always)]
    fn load_flags(self, _: &Checker) -> ObjectFlags {
        self.object_flags()
    }
    #[inline(always)]
    fn or_flags(self, c: &mut Checker, flags: ObjectFlags) {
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
    fn or_flags(self, c: &mut Checker, flags: CheckFlags) {
        if c.has_frames() {
            self.mark(flags);
        } else {
            self.set_check_flags(self.check_flags() | flags);
        }
    }
}

impl Flagged for Node {
    type Flags = NodeCheckFlags;
    #[inline(always)]
    fn load_flags(self, c: &Checker) -> NodeCheckFlags {
        c.find_node_links(self).flags()
    }
    #[inline(always)]
    fn or_flags(self, c: &mut Checker, flags: NodeCheckFlags) {
        c.add_node_check_flags(self, flags);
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
            #[inline(always)]
            fn load(self, c: &Checker) -> Option<$flags> {
                Some(self.0.load_flags(c) & Self::BITS)
            }
            #[inline(always)]
            fn store(self, c: &mut Checker, value: $flags) {
                debug_assert!(value.intersects($flags::$known) && Self::BITS.contains(value));
                lazy::replaces(self.0.load_flags(c) & Self::BITS, value);
                self.0.or_flags(c, value);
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
            fn load(self, c: &Checker) -> Option<$value> {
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
            fn complete(self, _: &mut Checker, _: $value) {}
            fn publish(self, c: &mut Checker, value: $value) -> $value {
                c.links.$table.make(&c.heap, self.0.id()).publish(value)
            }
            fn settled(self, c: &Checker) -> $value {
                c.links.$table.find(self.0.known_id()).published()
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
    fn load(self, c: &Checker) -> Option<RelationComparisonResult> {
        Some(c.relation_of(self.0).borrow().get(self.1))
    }
    #[inline(always)]
    fn store(self, c: &mut Checker, value: RelationComparisonResult) {
        self.publish(c, value);
    }
    fn publish(self, c: &mut Checker, value: RelationComparisonResult) -> RelationComparisonResult {
        let mut relation = c.relation_of(self.0).borrow_mut();
        relation.set(&c.heap, self.1, value)
    }
    #[inline(always)]
    fn place(self) -> Place {
        Place::Related(self)
    }
    #[inline(always)]
    fn code(self) -> u64 {
        let hash = match self.1 {
            RelationKey::Plain(key) => key.flat_hash(),
            RelationKey::Generic(key) => key.lo,
        };
        hash.wrapping_add(object_code(Kind::Related, self.0 as u32))
    }
}

/// The state of the frames of one checker, and the maps of facts.
pub struct Frames {
    values: goport_cell::frames::Frames<Place>,
    /// The inference contexts of the running computations and their starts.
    contexts: Vec<(Time, InferenceContextId)>,
    maps: Maps,
    instantiations: Instantiations,
}

/// A computation between `begin` and `end`.
#[must_use]
pub struct Frame(());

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
            contexts: Vec::new(),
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
            ..Self::new(self.values.is_on())
        }
    }

    /// Frames for a test that does not set `GOPORT_STORE`.
    #[cfg(test)]
    pub(super) fn turn_on(&mut self) {
        self.values = goport_cell::frames::Frames::new(true);
    }

    /// The check of a file has ended, and no other computation runs.
    pub(super) fn drop_private_values(&mut self) {
        let _ = self.values.take_all();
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

// PERF: in exact mode each call here is one test and at most one store. What
// frames need is in functions of its own, so the callers stay small.
impl Checker {
    /// The computation of a fact starts. Before it makes unfinished state.
    #[inline(always)]
    pub(crate) fn begin(&mut self) -> Frame {
        if self.has_frames() {
            self.frames.values.begin();
        }
        Frame(())
    }

    /// As `begin`, for a fact whose computation can ask for the same fact again
    /// and Go has no mark for that. Go computes it once more, and the value of
    /// the outer computation comes last and stays. So the inner one is a part
    /// of the outer one.
    #[inline(always)]
    pub(crate) fn begin_fact<S: Slot>(&mut self, slot: S) -> Frame {
        if self.has_frames() {
            self.frames.values.begin_place(slot.code());
        }
        Frame(())
    }

    /// The computation ends with the value of the fact. Gives back the value
    /// that the slot has now, as `set`.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn finish<S: Slot>(&mut self, frame: Frame, slot: S, value: S::Value) -> S::Value {
        std::mem::forget(frame);
        if self.has_frames() {
            self.finish_shared(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn finish_shared<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.low() != FINAL && value.to_bits() != 0 {
            self.close_inference_contexts(self.frames.values.start());
            if self.frames.values.end_alone(slot.code()) {
                let known = self.publish_one(slot, value);
                if known.to_bits() != value.to_bits() {
                    self.lose_memos();
                }
                return known;
            }
        }
        let value = self.set_shared(slot, value);
        if self.end_shared(Some(slot.place())) {
            self.get(slot)
        } else {
            value
        }
    }

    /// As `finish`, for an object that must be the only one of its slot: two
    /// declared types of one class are two types. So it goes out now, whatever
    /// the computation has read.
    pub(crate) fn finish_final<S: Slot>(
        &mut self,
        frame: Frame,
        slot: S,
        value: S::Value,
    ) -> S::Value {
        let winner = self.set_final(slot, value);
        if winner.to_bits() == value.to_bits() {
            self.end(frame);
        } else {
            std::mem::forget(frame);
            // What has read `value` goes away with it.
            if self.frames.values.end().is_some() {
                self.lose_memos();
            }
        }
        winner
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

    /// The end of `show_part`, as `finish`.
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
        if self.has_frames() {
            self.end_shared(None);
        }
    }

    /// `head`: the slot with the result. True when values went out of the
    /// private list.
    #[inline(never)]
    fn end_shared(&mut self, head: Option<Place>) -> bool {
        if self.low() != FINAL {
            self.close_inference_contexts(self.frames.values.start());
        }
        let Some(group) = self.frames.values.end() else {
            return false;
        };
        if !self.publish(&group.values) {
            self.lose(group, head);
        }
        true
    }

    /// The values go to their slots in one step, or none of them does because
    /// another thread was the first at one of the slots.
    fn publish(&mut self, values: &[Private<Place>]) -> bool {
        let mut group = Vec::with_capacity(values.len());
        group.extend((values.iter()).filter_map(|it| it.place.write(self, it.value)));
        if !commit(&mut group) {
            return false;
        }
        for private in values {
            private.place.complete(self, private.value);
            #[cfg(debug_assertions)]
            self.note_final(private.place, private.code, true);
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
            recheck.note_twice(code, first, second, in_group);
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
        let result = compute(self);
        let _ = self.end_statement(statement);
        self.frames.drop_private_values();
        self.lose_memos();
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

    #[cold]
    fn lose(&mut self, group: Group<Place>, head: Option<Place>) {
        #[cfg(debug_assertions)]
        for private in &group.values {
            let first = private.place.load(self);
            if first != 0 {
                self.note_twice(private.code, first, private.value, true);
            }
        }
        // Else the caller goes on with the value of the other thread.
        if head.is_none_or(|head| head.settled(self) == 0) {
            let known = (group.values.iter()).map(|private| private.place.load(self) != 0);
            let known: Vec<bool> = known.collect();
            self.frames.values.lose(group, &known);
        } else {
            self.frames.values.drop_lost(group);
        }
        self.lose_memos();
    }

    /// Another thread was faster. The caches that keep a value with its `low`
    /// can have values that refer to objects that nobody else has.
    #[cold]
    fn lose_memos(&mut self) {
        self.flow_type_cache.retain(|_, &mut (_, low)| low == FINAL);
        self.clear_active_mapper_caches();
        for shared in &mut self.shared_flows {
            if shared.low != FINAL {
                // No flow node has this handle.
                shared.flow = FlowNodeId::NIL;
            }
        }
        // The types on the stack stay: computations that still run made them.
        self.popped_contextual_info = Default::default();
        for info in &mut self.contextual_infos {
            info.is_const_context = None;
            info.apparent_type = TypeId::NIL;
        }
    }

    /// Runs a statement: code of which only its errors are used. What it has
    /// read says nothing about the code around it. When it is lost, its errors
    /// can be wrong. It then runs again, and finds the values of the other
    /// thread.
    #[inline]
    pub(crate) fn run_statement(&mut self, run: impl Fn(&mut Self)) {
        if !self.has_frames() {
            return run(self);
        }
        for round in 0.. {
            let mark = self.mark_job();
            let statement = self.frames.values.begin_statement(round == 10);
            run(self);
            if !self.end_statement(statement) {
                return;
            }
            self.undo_job(mark);
        }
    }

    /// True when the statement is lost.
    fn end_statement(&mut self, statement: Statement) -> bool {
        self.close_inference_contexts(self.frames.values.start());
        let mixed = self.frames.values.first_mixed(|place| place.settled(self));
        let lost = match self.frames.values.end_statement(statement, mixed) {
            Ended::Final => false,
            Ended::Group(group) => {
                let lost = !self.publish(&group.values);
                if lost {
                    self.frames.values.drop_lost(group);
                }
                lost
            }
            Ended::Lost => true,
        };
        if lost {
            self.lose_memos();
        }
        lost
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

    /// The oldest unfinished state that the running computation has read. A
    /// cache that is not a fact and ends with its computation keeps it with
    /// its values, for `depends_on`. It must be in `lose_memos`.
    #[inline(always)]
    pub(crate) fn low(&self) -> Time {
        self.frames.values.low()
    }

    /// Moves when unfinished state is read. A cache that is not a fact and
    /// lives longer than a computation keeps a value only when this did not
    /// move while the value was computed: a time says nothing later.
    #[inline(always)]
    pub(crate) fn unfinished_reads(&self) -> u64 {
        self.frames.values.reads()
    }

    /// The running computation has read unfinished state that was made at
    /// `time`.
    #[inline(always)]
    pub(crate) fn depends_on(&self, time: Time) {
        self.frames.values.depends_on(time);
    }

    /// As `depends_on`, for a read that the memos of exact mode must know too
    /// (`touches`).
    #[inline]
    pub(crate) fn sees_unfinished(&self, time: Time) {
        if self.has_frames() {
            self.depends_on(time);
        } else {
            lazy::touch();
        }
    }

    /// True when other threads see the slots, so `depends_on` has an effect.
    #[inline(always)]
    pub(crate) fn has_frames(&self) -> bool {
        self.frames.values.is_on()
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
            _ => {
                if S::COUNTS_NIL && !self.has_frames() {
                    lazy::touch();
                }
                self.get_private(slot)
            }
        }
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

    /// The value of a fact when it is final, or nil. For a cache that lives
    /// longer than the running computation.
    #[inline(always)]
    pub(crate) fn get_final<S: Slot>(&self, slot: S) -> S::Value {
        slot.load(self).unwrap_or(S::Value::from_bits(0))
    }

    /// As `get`, when the slot was nil a moment ago.
    #[inline(always)]
    pub(crate) fn get_private<S: Slot>(&self, slot: S) -> S::Value {
        let values = &self.frames.values;
        S::Value::from_bits(if values.is_on() && values.may_have(slot.code()) {
            values.get(slot.code())
        } else {
            0
        })
    }

    /// The type of an instantiation, or nil, and the depth of its evaluation.
    #[inline]
    pub(super) fn get_with_depth(&self, key: CacheHashKey) -> (TypeId, u8) {
        match self.frames.instantiations.get(key) {
            Some(known) if known.0.is_some() => known,
            _ => {
                let slot = Instantiation(key, 0);
                let t = self.get_private(slot);
                let depth = match self.frames.values.place(slot.code()) {
                    Some(Place::Instantiation(slot)) if t.is_some() => slot.1,
                    _ => 0,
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
        if self.has_frames() {
            self.set_shared(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn set_shared<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.low() == FINAL && value.to_bits() != 0 {
            return self.publish_one(slot, value);
        }
        // Another thread was faster, or a computation inside of this one. The
        // caller can take that value, because nobody has seen the own one.
        let known = self.get_final(slot);
        let values = &mut self.frames.values;
        if known.to_bits() != 0 && !values.has(slot.code()) {
            #[cfg(debug_assertions)]
            self.note_twice(slot.code(), known.to_bits(), value.to_bits(), true);
            if known.to_bits() != value.to_bits() {
                self.frames.values.drop_result();
            }
            return known;
        }
        values.put(slot.code(), slot.place(), value.to_bits());
        value
    }

    /// The computation of `slot` drops its own result, because the slot has a
    /// value now.
    pub(crate) fn drop_result(&mut self, slot: impl Slot) {
        // Else it is of a computation inside of this one.
        if self.has_frames() && self.get_final(slot).to_bits() != 0 {
            self.frames.values.drop_result();
        }
    }

    /// As `set`, for a value that does not depend on what the running
    /// computation has read, as a new object that is made from the key of the
    /// slot alone.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    pub(crate) fn set_final<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.has_frames() {
            self.publish_one(slot, value)
        } else {
            slot.store(self, value);
            value
        }
    }

    #[inline(never)]
    fn publish_one<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        #[cfg(debug_assertions)]
        if value.to_bits() != 0 {
            self.note_final(slot.place(), slot.code(), false);
        }
        // Go computes some facts each time (`check_property_access_...`), so
        // there can be a value for types that were not complete.
        if self.frames.values.may_have(slot.code()) {
            self.frames.values.drop_all(slot.code());
        }
        let winner = slot.publish(self, value);
        #[cfg(debug_assertions)]
        self.note_twice(slot.code(), winner.to_bits(), value.to_bits(), false);
        winner
    }

    /// The fact has no value again, as when Go sets the slot to nil.
    #[inline]
    pub(crate) fn clear<S: Slot>(&mut self, slot: S) {
        if self.has_frames() {
            self.frames.values.forget(slot.code(), slot.place());
        } else {
            slot.store(self, S::Value::from_bits(0));
        }
    }

    /// The fact is computed again.
    pub(crate) fn forget_private<S: Slot>(&mut self, slot: S) {
        if self.has_frames() {
            self.frames.values.forget(slot.code(), slot.place());
        }
    }

    /// Gives a fact a value that says "this is being computed", until `set`
    /// changes it. Who reads it depends on the running computation.
    #[inline]
    pub(crate) fn set_unfinished<S: Slot>(&mut self, slot: S, value: S::Value) {
        if self.has_frames() {
            let values = &mut self.frames.values;
            values.put_unfinished(slot.code(), slot.place(), value.to_bits());
        } else {
            slot.store(self, value);
        }
    }

    /// Go `relation.get(key)`, as `get(Related(kind, key))`.
    // PERF: the key has several words, and each function that takes the slot
    // by value writes it to the stack again. So only a private value has one.
    #[inline(always)]
    pub fn related(&self, kind: RelationKind, key: RelationKey) -> RelationComparisonResult {
        let result = self.relation_of(kind).borrow().get(key);
        if result == RelationComparisonResult::NONE && self.has_frames() {
            return self.get_private(Related(kind, key));
        }
        result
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
}
