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
//! 2. A read of unfinished state calls `depends_on`.
//! 3. A computation that stops at a limit calls `never_final`.
//!
//! `begin` and `end` go around the computation of a fact. They keep apart
//! what this fact depends on and what its caller has read before. A fact
//! without them is also right, but it depends on all that its caller read.
//!
//! How it works: each `begin` has a number, its time. Unfinished state keeps
//! the time at which it was made, so the computations with a higher number
//! are inside of it. `low` is the lowest time that the running computation
//! has read. When it is `FINAL`, `set` writes to the slot of the fact. Else
//! the value goes to a private list with the `low` of that moment, where only
//! this checker finds it. When a computation ends and depends on nothing that
//! was made before it began, all private values that were made in it are
//! final, and they go to their slots in one step.
//!
//! With frames off (`Frames::new`) all times are `FINAL`, so each fact goes
//! to its slot at once, as in Go.

use crate::checker::checker_p01::{
    AssignmentReducedKey, CachedSignatureKey, CachedTypeKey, DiscriminatedContextualTypeKey,
    EnumRelationKey, FlowLoopKey, InstantiationExpressionKey, IterationTypesKey, NarrowedTypeKey,
    PropertiesTypesKey, ReverseMappedTypeKey, UnionOfUnionKey,
};
use crate::checker::relater_p1::{CacheKeyMap, RelationKey, RelationKind, fold_mul};
use crate::checker::tables::Table;
use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::list::{List, Word};
use std::cell::Cell;

/// How many computations began before something was made. 0 is older than all.
pub type Time = u64;

/// Newer than all: nothing unfinished was read.
pub const FINAL: Time = Time::MAX;

/// The slot of a fact: a field of an object, or a key of a map. Nil means
/// that the fact is not computed.
pub trait Slot: Copy {
    type Value: Word;
    /// The value in the slot. A nil value is the same as none.
    fn load(self, c: &Checker) -> Option<Self::Value>;
    /// Gives back the value that the slot has now.
    #[must_use]
    fn store(self, c: &mut Checker, value: Self::Value) -> Self::Value;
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
    #[inline(always)]
    fn load(self, _: &Checker) -> Option<T> {
        self.ready()
    }
    #[inline(always)]
    fn store(self, _: &mut Checker, value: T) -> T {
        self.init(value);
        value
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
            /// The value goes to its slot. Gives back what the slot has now.
            fn store(self, c: &mut Checker, value: u32) -> u32 {
                fn to<S: Slot>(slot: S, c: &mut Checker, value: u32) -> u32 {
                    slot.store(c, Word::from_bits(value)).to_bits()
                }
                match self {
                    Self::Field(fact) => to(fact, c, value),
                    $(Self::$kind(slot) => to(slot, c, value),)*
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
    Members DeclaredMembers BaseTypes KeyProperty ReducedIntersection GenericKind
    UnknownLikeUnion NotGeneric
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
            /// Only in a store. Else each union has its own caches.
            union_properties: Table<FxHashMap<UnionProperty, SymbolId>>,
        }

        impl Maps {
            /// `shared`: for all checkers of a store.
            fn new(shared: bool) -> Self {
                let mut maps = Self {
                    $($map: Table::new(shared),)*
                    union_properties: Table::new(shared),
                };
                // It is for the loops that this checker walks now.
                maps.flow_loop_types = Table::default();
                maps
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
                fn store(self, c: &mut Checker, value: $value) -> $value {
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
    /// Go `ObjectType.instantiations`, `TypeAliasLinks.instantiations` and
    /// `ConditionalRoot.instantiations` of each target, by
    /// `instantiation_key`.
    Instantiation(CacheHashKey) -> TypeId, instantiations: CacheKeyMap<TypeId>,
        |key| hash_code(Kind::Instantiation, key);
    /// Go `cachedTypes`.
    CachedType(CachedTypeKey) -> TypeId, cached_types: FxHashMap<CachedTypeKey, TypeId>,
        |key| object_code(Kind::CachedType, key.type_id.bits()) | (key.kind.0 as u64) << 32;
    /// Go `cachedSignatures`.
    CachedSignature(CachedSignatureKey) -> SignatureId,
        cached_signatures: FxHashMap<CachedSignatureKey, SignatureId>,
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

/// Facts of several words. The words are fields of the type, and the slot is
/// the flag that says that they are complete. The value is the type itself.
macro_rules! flag_slots {
    ($($(#[$doc:meta])* $kind:ident: |$t:ident| $get:expr, |$set:pat_param| $write:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $kind(pub TypeId);

        impl Slot for $kind {
            type Value = TypeId;
            #[inline(always)]
            fn load(self, _: &Checker) -> Option<TypeId> {
                let $t = self.0;
                $get.then_some($t)
            }
            #[inline(always)]
            fn store(self, _: &mut Checker, value: TypeId) -> TypeId {
                let ($t, $set) = (self.0, value.is_some());
                $write;
                value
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

flag_slots! {
    /// Go `ObjectFlagsMembersResolved`: the members, properties, signatures
    /// and index infos.
    Members: |t| t.object_flags().intersects(ObjectFlags::MEMBERS_RESOLVED),
        |resolved| t.set_object_flags(if resolved {
            t.object_flags() | ObjectFlags::MEMBERS_RESOLVED
        } else {
            t.object_flags().without(ObjectFlags::MEMBERS_RESOLVED)
        });
    /// Go `InterfaceType.declaredMembersResolved`.
    DeclaredMembers: |t| t.declared_members_resolved(),
        |resolved| t.set_declared_members_resolved(resolved);
    /// Go `InterfaceType.baseTypesResolved`.
    BaseTypes: |t| t.base_types_resolved(), |resolved| t.set_base_types_resolved(resolved);
    /// `UnionType.keyPropertyName` and `constituentMap` are known.
    KeyProperty: |t| t.key_property_known(), |known| t.set_key_property_known(known);
    /// PERF: no Go field. `is_generic_mapped_type` is false (fast mode).
    NotGeneric: |t| t.known_not_generic(), |known| t.set_known_not_generic(known);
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
    fn store(self, c: &mut Checker, value: TypeId) -> TypeId {
        let mut flags = self.0.object_flags() | ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED;
        if value == c.never_type {
            flags |= ObjectFlags::IS_NEVER_INTERSECTION;
        }
        self.0.set_object_flags(flags);
        value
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
        if c.frames.maps.union_properties.is_shared() {
            return c.frames.maps.union_properties.get(self);
        }
        let cache = c.property_cache_table(self.t, self.without_augment);
        Some(cache.get(self.name))
    }
    fn store(self, c: &mut Checker, value: SymbolId) -> SymbolId {
        let shared = &mut c.frames.maps.union_properties;
        if shared.is_shared() {
            return shared.insert(&c.heap, self, value);
        }
        let cache = c.property_cache_table(self.t, self.without_augment);
        cache.set(&c.heap, self.name, value);
        value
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
    fn or_flags(self, _: &mut Checker, flags: ObjectFlags) {
        self.set_object_flags(self.object_flags() | flags);
    }
}

impl Flagged for SymbolId {
    type Flags = CheckFlags;
    #[inline(always)]
    fn load_flags(self, _: &Checker) -> CheckFlags {
        self.check_flags()
    }
    #[inline(always)]
    fn or_flags(self, _: &mut Checker, flags: CheckFlags) {
        self.set_check_flags(self.check_flags() | flags);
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
            fn store(self, c: &mut Checker, value: $flags) -> $flags {
                debug_assert!(value.intersects($flags::$known) && Self::BITS.contains(value));
                self.0.or_flags(c, value);
                value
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
    ($($(#[$doc:meta])* $kind:ident -> $value:ident, $table:ident;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $kind(pub Node);

        impl Slot for $kind {
            type Value = $value;
            #[inline(always)]
            fn load(self, c: &Checker) -> Option<$value> {
                c.links.$table.find(self.0.known_id()).ready()
            }
            #[inline(always)]
            fn store(self, c: &mut Checker, value: $value) -> $value {
                c.links.$table.make(&c.heap, self.0.id()).init(value);
                value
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
    NodeType -> TypeId, node_types;
    /// Go `signatureLinks.Get(node).resolvedSignature`.
    NodeSignature -> SignatureId, node_signatures;
    /// Go `symbolNodeLinks.Get(node).resolvedSymbol`.
    NodeSymbol -> SymbolId, node_symbols;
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
    fn store(self, c: &mut Checker, value: RelationComparisonResult) -> RelationComparisonResult {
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

/// The number of chains of private values.
const CHAINS: usize = 1 << 11;

/// The chain of the slot with this code.
#[inline(always)]
fn chain(code: u64) -> usize {
    (code.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - CHAINS.ilog2())) as usize
}

/// A value that is not final. A slot has at most one.
#[derive(Clone, Copy)]
struct Private {
    /// `Slot::code` of `place`.
    code: u64,
    place: Place,
    value: u32,
    /// The next older value of its chain (its number from 1), or 0.
    next: u32,
    /// The oldest unfinished state that it depends on.
    low: Time,
    /// It says "this is being computed".
    unfinished: bool,
}

impl Private {
    /// True when the slot can have the value.
    #[inline]
    fn is_finished(&self) -> bool {
        self.value != 0 && !self.unfinished
    }
}

/// The state of the frames of one checker, and the maps of facts.
pub struct Frames {
    on: bool,
    /// The start of the newest computation.
    time: Time,
    low: Cell<Time>,
    /// See `unfinished_reads`.
    reads: Cell<u64>,
    /// The private values, oldest first.
    privates: Vec<Private>,
    /// The newest private value of each chain: its number from 1, or 0.
    heads: Box<[u32; CHAINS]>,
    /// The inference contexts of the running computations and their starts.
    contexts: Vec<(Time, InferenceContextId)>,
    maps: Maps,
}

/// A computation between `begin` and `end`.
#[must_use]
pub struct Frame {
    start: Time,
    /// `low` of the caller.
    outer: Time,
}

/// A statement between `begin_statement` and `end_statement`.
#[must_use]
pub struct Statement {
    frame: Frame,
    /// The number of private values that are older.
    older: usize,
}

/// Finds a forgotten `end`.
#[cfg(debug_assertions)]
impl Drop for Frame {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "a frame has no end");
    }
}

impl Frames {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            time: if on { 0 } else { FINAL },
            low: Cell::new(FINAL),
            reads: Cell::new(0),
            privates: Vec::new(),
            heads: vec![0; CHAINS].try_into().expect("the length is right"),
            contexts: Vec::new(),
            maps: Maps::new(on),
        }
    }

    /// Frames for a test that does not set `GOPORT_STORE`.
    #[cfg(test)]
    pub(super) fn turn_on(&mut self) {
        self.on = true;
        self.time = 0;
    }

    /// The check of a file has ended, and no other computation runs.
    pub(super) fn drop_private_values(&mut self) {
        if !self.privates.is_empty() {
            self.privates.clear();
            self.heads.fill(0);
        }
    }

    /// At least the length of Go `flowLoopCache` and `unionOfUnionTypes`, for
    /// a test whether they grew.
    #[cfg(test)]
    pub(super) fn facts(&self) -> usize {
        self.maps.flow_loop_types.own().len()
            + self.maps.union_of_union_types.own().len()
            + self.privates.len()
    }

    /// The private value of the slot with this code.
    #[inline(always)]
    fn find(&self, code: u64) -> Option<usize> {
        let mut number = self.heads[chain(code)];
        while number != 0 {
            let at = number as usize - 1;
            let private = &self.privates[at];
            if private.code == code {
                return Some(at);
            }
            number = private.next;
        }
        None
    }

    /// Sets the private value of a slot. A nil value hides an older one.
    #[inline(always)]
    fn put<S: Slot>(&mut self, slot: S, value: S::Value, low: Time, unfinished: bool) {
        let (code, value) = (slot.code(), value.to_bits());
        if let Some(at) = self.find(code) {
            let private = &mut self.privates[at];
            debug_assert_eq!(private.place, slot.place(), "two slots have one code");
            private.value = value;
            private.low = low;
            private.unfinished = unfinished;
        } else if value != 0 {
            self.add(Private {
                code,
                place: slot.place(),
                value,
                next: 0,
                low,
                unfinished,
            });
        }
    }

    #[inline(always)]
    fn add(&mut self, mut private: Private) {
        let number = self.privates.len() as u32 + 1;
        private.next = std::mem::replace(&mut self.heads[chain(private.code)], number);
        self.privates.push(private);
    }

    /// Takes the newest private value out.
    #[inline(always)]
    fn pop(&mut self) -> Private {
        let private = self.privates.pop().expect("there is one");
        self.heads[chain(private.code)] = private.next;
        private
    }
}

impl Checker {
    /// The computation of a fact starts. Before it makes unfinished state.
    #[inline(always)]
    pub(crate) fn begin(&mut self) -> Frame {
        self.frames.time += Time::from(self.frames.on);
        Frame {
            start: self.frames.time,
            outer: self.frames.low.replace(FINAL),
        }
    }

    /// The computation ends with the value of the fact. Gives back the value
    /// that the slot has now, as `set`.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    #[cfg_attr(debug_assertions, track_caller)]
    pub(crate) fn finish<S: Slot>(&mut self, frame: Frame, slot: S, value: S::Value) -> S::Value {
        let value = self.set(slot, value);
        self.end(frame);
        value
    }

    /// The computation ends, after the fact was written. The slot can have
    /// another value than `set` gave back: `get` reads it.
    #[inline(always)]
    pub(crate) fn end(&mut self, frame: Frame) {
        let Frame { start, outer } = frame;
        std::mem::forget(frame);
        if self.frames.low.get() == FINAL {
            debug_assert!(
                (self.frames.privates.last()).is_none_or(|private| private.low < start),
                "a statement has left a final value"
            );
            self.frames.low.set(outer);
        } else {
            self.end_unfinished(start, outer);
        }
    }

    #[inline(never)]
    fn end_unfinished(&mut self, start: Time, outer: Time) {
        self.close_inference_contexts(start);
        let low = self.frames.low.get();
        if low < start {
            // It is a part of an outer computation, and so is its caller.
            self.frames.low.set(low.min(outer));
        } else {
            self.publish_since(start);
            self.frames.low.set(outer);
        }
    }

    /// The newest private values that depend on nothing before `start` go to
    /// their slots. These are all that were made since `start`, except in a
    /// statement: a value that was made before `start` depends on something
    /// older than itself.
    fn publish_since(&mut self, start: Time) {
        while let Some(private) = self.frames.privates.last()
            && private.low >= start
        {
            let private = self.frames.pop();
            if private.is_finished() {
                let _ = private.place.store(self, private.value);
            }
        }
    }

    /// A statement starts: code that has no result.
    #[inline]
    pub(crate) fn begin_statement(&mut self) -> Statement {
        Statement {
            older: self.frames.privates.len(),
            frame: self.begin(),
        }
    }

    /// The statement ends. What it has read says nothing about the code
    /// around it.
    #[inline]
    pub(crate) fn end_statement(&mut self, statement: Statement) {
        let Statement { frame, older } = statement;
        let Frame { start, outer } = frame;
        std::mem::forget(frame);
        // A statement inside can have read what this one made, and this one
        // does not know it.
        if self.frames.low.get() != FINAL || self.frames.privates.len() > older {
            self.end_unfinished_statement(start, older);
        }
        self.frames.low.set(outer);
    }

    #[inline(never)]
    fn end_unfinished_statement(&mut self, start: Time, older: usize) {
        self.close_inference_contexts(start);
        let low = self.frames.low.get();
        let made: Vec<Private> = (older..self.frames.privates.len())
            .map(|_| self.frames.pop())
            .collect();
        for mut private in made.into_iter().rev().filter(Private::is_finished) {
            // A computation that stopped at a limit is never final, and so
            // is each value that was made in it.
            private.low = private.low.min(low);
            if private.low < start {
                self.frames.add(private);
            } else {
                let _ = private.place.store(self, private.value);
            }
        }
    }

    /// The running computation makes inferences in `context`. When it has
    /// ended, the context does not change any more.
    pub(crate) fn open_inference_context(&mut self, context: InferenceContextId) {
        let now = self.now();
        context.set_time(now);
        if self.frames.on {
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
        self.frames.time
    }

    /// The oldest unfinished state that the running computation has read. A
    /// cache that is not a fact and ends with its computation keeps it with
    /// its values, for `depends_on`.
    #[inline(always)]
    pub(crate) fn low(&self) -> Time {
        self.frames.low.get()
    }

    /// Moves when unfinished state is read. A cache that is not a fact and
    /// lives longer than a computation keeps a value only when this did not
    /// move while the value was computed: a time says nothing later.
    #[inline(always)]
    pub(crate) fn unfinished_reads(&self) -> u64 {
        self.frames.reads.get()
    }

    /// The running computation has read unfinished state that was made at
    /// `time`.
    #[inline(always)]
    pub(crate) fn depends_on(&self, time: Time) {
        if time != FINAL {
            let Frames { low, reads, .. } = &self.frames;
            low.set(low.get().min(time));
            reads.set(reads.get() + 1);
        }
    }

    /// True when `depends_on` has an effect: for a search that only finds a
    /// dependency.
    #[inline(always)]
    pub(crate) fn has_frames(&self) -> bool {
        self.frames.on
    }

    /// The running computation has stopped at a limit, or its result is right
    /// for this checker only.
    #[inline]
    pub(crate) fn never_final(&self) {
        if self.frames.on {
            self.depends_on(0);
        }
    }

    /// The value of a fact, or nil.
    #[inline(always)]
    pub fn get<S: Slot>(&self, slot: S) -> S::Value {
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
    // PERF: almost all chains are empty, so the test for it is here.
    #[inline(always)]
    pub(crate) fn get_private<S: Slot>(&self, slot: S) -> S::Value {
        S::Value::from_bits(
            if self.frames.on && self.frames.heads[chain(slot.code())] != 0 {
                debug_assert!(
                    (self.frames.find(slot.code()))
                        .is_none_or(|at| self.frames.privates[at].place == slot.place()),
                    "two slots have one code"
                );
                self.find_private(slot.code())
            } else {
                0
            },
        )
    }

    #[inline(never)]
    fn find_private(&self, code: u64) -> u32 {
        let Some(at) = self.frames.find(code) else {
            return 0;
        };
        let private = &self.frames.privates[at];
        self.depends_on(private.low);
        private.value
    }

    /// Gives a fact its value, and gives back the value that the slot has
    /// now. The caller goes on with that one: in a slot that threads share the
    /// first value stays, and all of them must use the same. With one checker
    /// it is `value`.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    #[cfg_attr(debug_assertions, track_caller)]
    pub(crate) fn set<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        if self.frames.low.get() == FINAL {
            self.set_final(slot, value)
        } else {
            self.set_private(slot, value)
        }
    }

    /// As `set`, for a value that does not depend on what the running
    /// computation has read.
    #[inline(always)]
    #[must_use = "the slot can have another value"]
    #[cfg_attr(debug_assertions, track_caller)]
    pub(crate) fn set_final<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        debug_assert!(
            self.get_private(slot).to_bits() == 0,
            "a private value hides behind a final one: {:?}",
            slot.place()
        );
        slot.store(self, value)
    }

    #[inline(never)]
    fn set_private<S: Slot>(&mut self, slot: S, value: S::Value) -> S::Value {
        let low = self.frames.low.get();
        self.frames.put(slot, value, low, false);
        value
    }

    /// The fact has no value again, as when Go sets the slot to nil.
    #[inline]
    pub(crate) fn clear<S: Slot>(&mut self, slot: S) {
        let _ = self.set(slot, S::Value::from_bits(0));
    }

    /// The fact is computed again.
    pub(crate) fn forget_private<S: Slot>(&mut self, slot: S) {
        if self.frames.on {
            let nil = S::Value::from_bits(0);
            self.frames.put(slot, nil, FINAL, false);
        }
    }

    /// Gives a fact a value that says "this is being computed", until `set`
    /// changes it. Who reads it depends on the running computation.
    #[inline]
    pub(crate) fn set_unfinished<S: Slot>(&mut self, slot: S, value: S::Value) {
        if self.frames.on {
            let now = self.now();
            self.frames.put(slot, value, now, true);
            // So `set` changes the private value, and `end` takes it out. A
            // value that is still unfinished then is lost.
            self.depends_on(now);
        } else {
            let _ = slot.store(self, value);
        }
    }

    /// Go `relation.get(key)`, as `get(Related(kind, key))`.
    // PERF: the key has several words, and each function that takes the slot
    // by value writes it to the stack again. So only a private value has one.
    #[inline(always)]
    pub fn related(&self, kind: RelationKind, key: RelationKey) -> RelationComparisonResult {
        let result = self.relation_of(kind).borrow().get(key);
        if result == RelationComparisonResult::NONE && self.frames.on {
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
        self.get(NodeSignature(node))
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
