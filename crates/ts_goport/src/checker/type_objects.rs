//! Port of the data structs of `checker/types.go`: `Type` and its kinds,
//! `Signature`, `TypePredicate`, `IndexInfo`, `TypeAlias`.
//!
//! Each is an object of the heap (`goport_cell::heap`), and `TypeId`,
//! `SignatureId`, ... are the Go pointers to them. `t.flags()` is Go
//! `t.flags`, and `t.set_symbol(s)` is `t.symbol = s`.
//!
//! PORT: Go has one struct for each kind of type, with embedded structs, and
//! a cast (`t.AsUnionType()`) that panics for a type of another kind. Here
//! all kinds share `TypeId`. A field name has one offset in every kind that
//! has the field, so a cast only checks the kind in a debug build, and
//! `t.as_union_type().origin()` and `t.origin()` are the same read. Do not
//! read a field that the kind of the type does not have: it gives the value
//! of another field. `KINDS` in the comments below lists the kinds of each
//! field.

use crate::jsnum::{Number, PseudoBigInt};
use crate::prelude::*;
use goport_cell::fact::{Fact, Write};
use goport_cell::heap::{Bump, raw};
use goport_cell::list::{List, Span};
use goport_cell::{heap_bits, heap_struct};
use smallvec::SmallVec;

/// Scratch list for the type set of a union or intersection under
/// construction. Most sets have at most 16 members, so they stay on the
/// stack. The created type has its own `List`.
pub type TypeSet = SmallVec<[TypeId; 16]>;

const OBJECT_FLAGS: usize = 4;
const SIGNATURES: usize = 48;

heap_struct! {
    /// Go `*checker.Type`. The size here is the common part. `TypeKind::bytes`
    /// gives the size of each kind.
    pub struct TypeId: (24) {
        // Go: checker/types.go:786 Type
        flags, set_flags: TypeFlags = 0;
        object_flags, set_object_flags: ObjectFlags = OBJECT_FLAGS;
        /// The number of this type in its checker, from 1 in creation order
        /// (`id`). With `SharedRules::heights` the height of this type and
        /// `IS_HEIGHT`, or 0 before the first question for it
        /// (`Checker::type_height`).
        number, set_number: u32 = 8;
        symbol, set_symbol: SymbolId = 12;
        alias, set_alias: TypeAliasId = 16;
        /// The Go struct of the data (`TypeKind`).
        kind, set_kind: TypeKind = 20;
        /// `LiteralType`: which field holds Go `value` (`literal_value`).
        literal_kind, set_literal_kind: LiteralKind = 21;
        // 22: the bits below.
    }
}

heap_struct! {
    /// PORT: no Go type. From what the checker made an object type.
    pub struct MadeFrom: (16) {
        /// The left type of a spread, or the type before it was widened,
        /// made regular or lost some members.
        left, set_left: TypeId = 0;
        /// The right type of a spread, or nil.
        right, set_right: TypeId = 4;
        /// The number of the type among those that one call of
        /// `getSpreadType` or `getRestType` made from unions, or 0.
        place, set_place: u32 = 8;
        /// The binding pattern whose type this is, or nil. Such a type has no
        /// symbol.
        pattern, set_pattern: Node = 12;
    }
}

/// Fields that only some kinds have. They are separate from `heap_struct!`
/// above because the size of the object depends on the kind.
macro_rules! kind_fields {
    ($($(#[$meta:meta])* $get:ident, $set:ident: $ty:ty = $offset:expr $(, $lazy:ident)?;)*) => {
        impl TypeId {
            $(
                $(#[$meta])*
                #[inline(always)]
                pub fn $get(self) -> $ty {
                    const { goport_cell::list::check_field::<$ty>($offset, MAX_TYPE_BYTES) };
                    goport_cell::load_field!($ty, self.bits(), $offset $(, $lazy)?)
                }
                #[inline(always)]
                pub fn $set(self, value: $ty) {
                    debug_assert!($offset < self.kind().bytes(), "{:?} has no {}", self.kind(), stringify!($get));
                    goport_cell::store_field!($ty, self.bits(), $offset, value $(, $lazy)?);
                }
            )*
        }
    };
}

// PERF: a type reference is the most common type, then the anonymous object
// type and the union. The fields that the relation and the instantiation
// read are in the first 64 bytes.
kind_fields! {
    // Go: checker/types.go:1065 IntrinsicType, 1099 UniqueESSymbolType
    /// Go `intrinsicName` or `name`. KINDS: Intrinsic, UniqueESSymbol.
    name, set_name: Name = 24;

    // Go: checker/types.go:1106 ConstrainedType
    /// Not in Go. Shared rule `depth`: how many levels of constraints are
    /// below this type (`base_constraint_in_chain`). The offset of
    /// `literal_kind`. KINDS: as `resolved_base_constraint`.
    base_constraint_depth, set_base_constraint_depth: u8 = 21;

    // Go: checker/types.go:1074 LiteralType
    /// The value of a string literal, or the digits of a bigint literal.
    literal_text, set_literal_text: Name = 24;
    /// Regular version of type.
    regular_type, set_regular_type: TypeId = 32;
    /// The value of a number literal. No other literal has this field.
    literal_number, set_literal_number: Number = 40;

    // Go: checker/types.go:1204 ObjectType, 1397 TypeParameter, 1423
    // IndexType, 1452 StringMappingType
    /// Target of an instantiated type. KINDS: Object and the kinds that
    /// embed it, TypeParameter, Index, StringMapping.
    target, set_target: TypeId = 24;
    /// Type mapper for an instantiated type. KINDS: Object and the kinds
    /// that embed it, TypeParameter, Conditional.
    mapper, set_mapper: MapperId = 32;

    // Go: checker/types.go:1115 StructuredType. KINDS: Object and the kinds
    // that embed it, Union, Intersection.
    // 40 to 59: the members, see `ResolvedMembers`.

    // Go: checker/types.go:1215 TypeReference
    /// `TypeReferenceNode | ArrayTypeNode | TupleTypeNode` of a deferred
    /// reference, else nil. KINDS: TypeReference, Interface, Tuple,
    /// InstantiationExpression.
    node, set_node: Node = 60;
    /// PORT: no Go field. From what the checker made this type and its
    /// members (`compare_made_types`), or nil. KINDS: Object.
    made_from, set_made_from: MadeFrom = 60;
    // Go: checker/types.go:1225 InterfaceType. KINDS: Interface, Tuple.
    /// Type parameters (outer + local + thisType).
    all_type_parameters, set_all_type_parameters: List<TypeId> = 64;
    /// Count of outer type parameters.
    outer_type_parameter_count, set_outer_type_parameter_count: i32 = 68;
    /// The "this" type (nil if none).
    this_type, set_this_type: TypeId = 72;

    // Go: checker/types.go:1291 TupleType
    element_infos, set_element_infos: List<TupleElementInfo> = 88;
    /// Number of required or variadic elements.
    min_length, set_min_length: i32 = 92;
    /// Number of initial required or optional elements.
    fixed_length, set_fixed_length: i32 = 96;
    combined_flags, set_combined_flags: ElementFlags = 100;

    // Go: checker/types.go:1320 MappedType
    /// `*ast.MappedTypeNode`. The offset of `node`.
    declaration, set_declaration: Node = 60;
    /// KINDS: ReverseMapped.
    constraint_type, set_constraint_type: TypeId = 68;

    // Go: checker/types.go:1345 ReverseMappedType
    source, set_source: TypeId = 64;
    mapped_type, set_mapped_type: TypeId = 72;

    // Go: checker/types.go:1354 EvolvingArrayType
    element_type, set_element_type: TypeId = 64;

    // Go: checker/types.go:1362 UnionOrIntersectionType
    /// KINDS: Union, Intersection, TemplateLiteral.
    types, set_types: List<TypeId> = 36;
    /// PERF: no Go field. The OR of the flags of all members and of the
    /// members of nested unions and intersections. Set with the types.
    member_mask, set_member_mask: TypeFlags = 60;
    /// Augmented entries, except complete ones already in the non-augmented cache.
    property_cache, set_property_cache: SymbolTable = 64;
    property_cache_without_function_property_augment,
    set_property_cache_without_function_property_augment: SymbolTable = 68;

    // Go: checker/types.go:1378 UnionType
    /// Denormalized union, intersection, or index type in which union originates.
    origin, set_origin: TypeId = 24;
    /// PERF: no Go field. What the members add to `includes` in Go
    /// `addTypesToUnion` (`includes_of_union_members`), or none before it is
    /// known.
    member_includes, set_member_includes: TypeFlags = 84;

    // Go: checker/types.go:1389 IntersectionType

    // Go: checker/types.go:1397 TypeParameter
    /// The constraint that the target type is known to satisfy. KINDS:
    /// Substitution.
    constraint, set_constraint: TypeId = 36;

    // Go: checker/types.go:1423 IndexType
    index_flags, set_index_flags: IndexFlags = 32;

    // Go: checker/types.go:1433 IndexedAccessType
    object_type, set_object_type: TypeId = 24;
    index_type, set_index_type: TypeId = 32;
    /// Only includes AccessFlags.Persistent.
    access_flags, set_access_flags: AccessFlags = 36;

    // Go: checker/types.go:1443 TemplateLiteralType
    /// Always one element longer than types.
    texts, set_texts: List<Name> = 32;
    /// PERF: no Go field. `text_ends` of the first and the last text, and a
    /// mask of its bytes that are in the texts.
    text_ends, set_text_ends: u64 = 40;
    text_ends_mask, set_text_ends_mask: u64 = 48;

    // Go: checker/types.go:1459 SubstitutionType
    base_type, set_base_type: TypeId = 24;

    // Go: checker/types.go:1479 ConditionalType
    root, set_root: ConditionalRootId = 24;
    combined_mapper, set_combined_mapper: MapperId = 36;
    check_type, set_check_type: TypeId = 40;
    extends_type, set_extends_type: TypeId = 44;
}

heap_struct! {
    /// What an interface, class or tuple declares itself.
    // Go: checker/types.go:1225 InterfaceType
    pub struct DeclaredMembers: (16) {
        members, set_members: SymbolTable = 0;
        call_signatures, set_call_signatures: List<SignatureId> = 4;
        construct_signatures, set_construct_signatures: List<SignatureId> = 8;
        index_infos, set_index_infos: List<IndexInfoId> = 12;
    }

    /// The property with a unique unit type that exists in every object and
    /// intersection of a union.
    // Go: checker/types.go:1378 UnionType
    pub struct KeyProperty: (8) {
        name, set_name: Name = 0;
        /// Go `constituentMap`: a type of the property and the constituent
        /// with it, in one number. In the order of these numbers.
        constituents, set_constituents: List<u64> = 4;
    }
}

impl KeyProperty {
    /// The union has none. Its name is empty.
    pub const NONE: Self = Self::of(goport_cell::heap::EMPTY);
}

/// The lazy fields of some kinds: facts (`frames.rs`).
macro_rules! kind_facts {
    ($($(#[$meta:meta])* $get:ident: $ty:ty = $offset:expr;)*) => {
        impl TypeId {
            $(
                $(#[$meta])*
                #[inline(always)]
                pub fn $get(self) -> Fact<$ty> {
                    const { goport_cell::list::check_field::<$ty>($offset, MAX_TYPE_BYTES) };
                    debug_assert!($offset < self.kind().bytes(), "{:?} has no {}", self.kind(), stringify!($get));
                    Fact::at(self.bits(), $offset)
                }
            )*
        }
    };
}

// Set on first use, in no group: each thread finds the same value, or can use
// the one of another thread. So these are read with `plain`.
kind_facts! {
    /// Fresh version of type. KINDS: Literal.
    fresh_type: TypeId = 28;
    /// Go `UnionType.regularType`. KINDS: Union.
    regular_union_type: TypeId = 32;
    /// PORT: no Go field. The property name of a number literal
    /// (`get_property_name_from_type_as_name`), or empty.
    property_name: Name = 36;
    /// PERF: no Go field. Go `typeNodeLinks.outerTypeParameters` of the
    /// declaration, from the first instantiation of the type on
    /// (`get_object_type_instantiation`). KINDS: Object,
    /// InstantiationExpression, Mapped, ReverseMapped.
    instantiation_parameters: List<TypeId> = 36;
}

kind_facts! {
    /// KINDS: all but Intrinsic, Literal and UniqueESSymbol.
    resolved_base_constraint: TypeId = 28;
    distributed_type: TypeId = 44;
    /// Go `TypeParameter.constraint`.
    type_parameter_constraint: TypeId = 36;
    resolved_default_type: TypeId = 40;
    resolved_true_type: TypeId = 48;
    resolved_false_type: TypeId = 52;
    /// The `trueType` instantiated with the `combinedMapper`, if present.
    resolved_inferred_true_type: TypeId = 56;
    resolved_default_constraint: TypeId = 60;
    resolved_constraint_of_distributive: TypeId = 64;
    /// Go `MappedType.typeParameter`.
    mapped_type_parameter: TypeId = 64;
    /// Go `MappedType.constraintType`.
    mapped_constraint_type: TypeId = 68;
    /// Go `MappedType.nameType`.
    mapped_name_type: TypeId = 72;
    template_type: TypeId = 76;
    modifiers_type: TypeId = 80;
    /// KINDS: Mapped, Intersection.
    resolved_apparent_type: TypeId = 84;
    resolved_type_arguments: List<TypeId> = 36;
    /// KINDS: EvolvingArray.
    final_array_type: TypeId = 68;
    /// Go `keyPropertyName` and `constituentMap`. KINDS: Union.
    key_property: KeyProperty = 80;
    /// `List::EMPTY` when there are none. KINDS: Interface, Tuple.
    resolved_base_types: List<TypeId> = 80;
    /// Go `declaredMembers`, ... KINDS: Interface, Tuple.
    resolved_declared_members: DeclaredMembers = 84;
    resolved_base_constructor_type: TypeId = 76;
    resolved_reduced_type: TypeId = 76;
    resolved_properties: List<SymbolId> = 72;
    /// Instantiation with type parameters mapped to never type.
    unique_literal_filled_instantiation: TypeId = 76;
}

heap_bits! {
    TypeId at 22:
    // TypeParameter
    is_this_type, set_is_this_type = 0;
    is_distributed, set_is_distributed = 1;
    /// PORT: no Go field. `getRestrictiveTypeParameter` made it. The bit of
    /// `contains_error`, which only a mapped type has.
    is_restrictive, set_is_restrictive = 2;
    // Object
    /// PORT: no Go field. The constructor of the type set its members, so they
    /// are not lazy (`Checker::for_each_part`). The bit of `is_distributed`.
    has_given_members, set_has_given_members = 1;
    // Mapped
    contains_error, set_contains_error, put_contains_error = 2;
    // Tuple
    readonly, set_readonly = 3;
    // 6 and 7: see `ResolvedMembers`.
    /// PERF: no Go field. `has_generic_arguments` holds the answer of
    /// `is_type_reference_with_generic_arguments`.
    generic_arguments_known, set_generic_arguments_known, put_generic_arguments_known = 8;
    has_generic_arguments, set_has_generic_arguments, put_has_generic_arguments = 9;
    /// PERF: no Go field. `go_plain` is true when the text of a string
    /// literal, or each text of a template literal, has no
    /// `scanner_util::GO_STRING_MARKER`: its port form is its Go bytes.
    go_plain_known, set_go_plain_known, put_go_plain_known = 10;
    go_plain, set_go_plain, put_go_plain = 11;
    // 13: see `ResolvedMembers`.
    /// PERF: no Go field. An inference walk to this type was long
    /// (`infer_memo.rs`).
    long_inference, set_long_inference, put_long_inference = 14;
    /// Mapped: `is_generic_mapped_type` is known to be false (fast mode).
    known_not_generic, set_known_not_generic, put_known_not_generic = 15;
}

heap_struct! {
    /// The members of a structured type: the type itself, or an object of one
    /// thread that has the same fields at the same places
    /// (`Checker::new_members`). So two threads can resolve one type.
    ///
    /// Readers get it from `Checker::resolve_structured_type_members`, never
    /// from the type.
    // Go: checker/types.go:1115 StructuredType
    pub struct ResolvedMembers: (64) {
        /// Go `t.symbol`.
        symbol, set_symbol: SymbolId = 12;
        // 40 and 44: the members and the properties (`member_layout.rs`).
        /// Signatures (call + construct).
        signatures, set_signatures_list: List<SignatureId> = SIGNATURES;
        index_infos, set_index_infos: List<IndexInfoId> = 52;
        /// Count of call signatures.
        call_signature_count, set_call_signature_count: i32 = 56;
    }
}

heap_bits! {
    ResolvedMembers at 22:
    /// PERF: no Go field. `is_weak` holds the answer of `is_weak_type` for an
    /// object type. `set_signatures` and each other write of the members
    /// clears it.
    weak_known, set_weak_known, put_weak_known = 6;
    is_weak, set_is_weak, put_is_weak = 7;
    /// PORT: there are `LazyMembers` (`member_layout.rs`).
    has_lazy_members, set_has_lazy_members, put_has_lazy_members = 13;
}

impl TypeId {
    /// Adds flags to a type that is complete. `shared`: other threads can add
    /// other flags at this time.
    #[inline]
    pub(super) fn add_object_flags(self, flags: ObjectFlags, shared: bool) {
        if shared {
            raw::or32(self.bits(), OBJECT_FLAGS, flags.0);
        } else {
            self.set_object_flags(self.object_flags() | flags);
        }
    }

    /// The members when they are complete for all threads, else nil. With one
    /// checker also when it resolves them now, as Go
    /// `ObjectFlagsMembersResolved`.
    // PERF: a fast path reads them here. Every other reader calls
    // `resolve_structured_type_members`.
    #[inline(always)]
    #[must_use]
    pub fn known_members(self) -> ResolvedMembers {
        let flags = raw::load32_acquire(self.bits(), OBJECT_FLAGS);
        if ObjectFlags(flags).intersects(ObjectFlags::MEMBERS_RESOLVED) {
            ResolvedMembers::of(self.bits())
        } else {
            ResolvedMembers::NIL
        }
    }

    /// True when `known_members` has them, or when another thread is before
    /// the last step (`ResolvedMembers::complete`).
    pub(super) fn has_claimed_members(self) -> bool {
        let signatures: Fact<List<SignatureId>> = Fact::at(self.bits(), SIGNATURES);
        signatures.published().is_some()
    }
}

impl ResolvedMembers {
    /// The first step to give type `t`, which other threads see, the members
    /// of `self`: the thread whose commit has this write is the one.
    pub(super) fn claim(self, t: TypeId) -> Write<'static> {
        let signatures = self.signatures();
        let to: Fact<List<SignatureId>> = Fact::at(t.bits(), SIGNATURES);
        to.with_first(if signatures.is_nil() {
            List::EMPTY
        } else {
            signatures
        })
    }

    /// The second step: the other words. It only stores (`fact::commit`).
    pub(super) fn fill(self, t: TypeId) {
        let to = Self::of(t.bits());
        to.set_call_signature_count(self.call_signature_count());
        to.set_index_infos(self.index_infos());
        to.put_has_lazy_members(self.has_lazy_members(), true);
        to.copy_tables(self);
    }

    /// The last step: other threads see them.
    pub(super) fn complete(t: TypeId) {
        raw::or32(t.bits(), OBJECT_FLAGS, ObjectFlags::MEMBERS_RESOLVED.0);
    }

    /// Clears the answer of `is_weak_type`. Call it after each write of the
    /// properties, signatures or index infos of a structured type, with no
    /// code between the write and the clear.
    #[inline]
    pub fn clear_weak_bits(self) {
        self.set_weak_known(false);
        // `put_is_weak` does not clear it.
        self.set_is_weak(false);
    }

    /// Sets the signatures and index infos.
    #[inline]
    pub fn set_signatures(
        self,
        signatures: List<SignatureId>,
        call_signature_count: i32,
        index_infos: List<IndexInfoId>,
    ) {
        self.set_signatures_list(signatures);
        self.set_call_signature_count(call_signature_count);
        self.set_index_infos(index_infos);
    }

    // Go: checker/types.go:1132 StructuredType.CallSignatures
    #[inline]
    #[must_use]
    pub fn call_signatures(self) -> Span<SignatureId> {
        self.signatures()
            .span(0, self.call_signature_count() as usize)
    }

    // Go: checker/types.go:1139 StructuredType.ConstructSignatures
    #[inline]
    #[must_use]
    pub fn construct_signatures(self) -> Span<SignatureId> {
        let all = self.signatures();
        all.span(self.call_signature_count() as usize, all.len())
    }
}

/// The Go struct that a type's data is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum TypeKind {
    #[default]
    Nil,
    Intrinsic,
    Literal,
    UniqueESSymbol,
    TypeParameter,
    Index,
    IndexedAccess,
    TemplateLiteral,
    StringMapping,
    Substitution,
    Conditional,
    Union,
    Intersection,
    // The kinds from here on embed Go `ObjectType`.
    Object,
    InstantiationExpression,
    Mapped,
    ReverseMapped,
    EvolvingArray,
    // The kinds from here on embed Go `TypeReference`.
    TypeReference,
    // The kinds from here on embed Go `InterfaceType`.
    Interface,
    Tuple,
}

const MAX_TYPE_BYTES: usize = 104;

impl TypeKind {
    const ALL: [(Self, usize, &'static str); 21] = [
        (Self::Nil, 24, "nil"),
        (Self::Intrinsic, 32, "IntrinsicType"),
        // A number literal has 8 bytes more (`new_number_literal`).
        (Self::Literal, 40, "LiteralType"),
        (Self::UniqueESSymbol, 32, "UniqueESSymbolType"),
        (Self::TypeParameter, 48, "TypeParameter"),
        (Self::Index, 40, "IndexType"),
        (Self::IndexedAccess, 40, "IndexedAccessType"),
        (Self::TemplateLiteral, 56, "TemplateLiteralType"),
        (Self::StringMapping, 32, "StringMappingType"),
        (Self::Substitution, 40, "SubstitutionType"),
        (Self::Conditional, 72, "ConditionalType"),
        (Self::Union, 88, "UnionType"),
        (Self::Intersection, 88, "IntersectionType"),
        (Self::Object, 64, "ObjectType"),
        (
            Self::InstantiationExpression,
            64,
            "InstantiationExpressionType",
        ),
        (Self::Mapped, 88, "MappedType"),
        (Self::ReverseMapped, 80, "ReverseMappedType"),
        (Self::EvolvingArray, 72, "EvolvingArrayType"),
        (Self::TypeReference, 64, "TypeReference"),
        (Self::Interface, 88, "InterfaceType"),
        (Self::Tuple, MAX_TYPE_BYTES, "TupleType"),
    ];

    /// The size of a type of this kind.
    #[inline]
    #[must_use]
    pub const fn bytes(self) -> usize {
        Self::ALL[self as usize].1
    }

    /// The name of the Go struct (`*checker.<name>`).
    #[must_use]
    pub fn go_struct_name(self) -> &'static str {
        Self::ALL[self as usize].2
    }

    /// The kind embeds Go `ObjectType`.
    #[inline]
    #[must_use]
    pub const fn is_object(self) -> bool {
        self as u8 >= Self::Object as u8
    }
    /// The kind embeds Go `TypeReference`.
    #[inline]
    #[must_use]
    pub const fn is_reference(self) -> bool {
        self as u8 >= Self::TypeReference as u8
    }
    /// The kind embeds Go `InterfaceType`.
    #[inline]
    #[must_use]
    pub const fn is_interface(self) -> bool {
        self as u8 >= Self::Interface as u8
    }
    #[inline]
    #[must_use]
    pub const fn is_union_or_intersection(self) -> bool {
        matches!(self, Self::Union | Self::Intersection)
    }
    /// The kind embeds Go `StructuredType`.
    #[inline]
    #[must_use]
    pub const fn is_structured(self) -> bool {
        self as u8 >= Self::Union as u8
    }
}

const _: () = {
    let mut i = 0;
    while i < TypeKind::ALL.len() {
        assert!(
            TypeKind::ALL[i].0 as usize == i,
            "TypeKind::ALL is not in order"
        );
        i += 1;
    }
};

/// A `u8` enum as a heap field: its number, and the first variant for a
/// number that no variant has.
macro_rules! scalar_enum {
    ($ty:ty, $all:expr) => {
        impl goport_cell::list::Scalar for $ty {
            const SIZE: usize = 1;
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                let n = goport_cell::heap::raw::load8(h, offset) as usize;
                const ALL: &[$ty] = &$all;
                if n < ALL.len() { ALL[n] } else { ALL[0] }
            }
            #[inline(always)]
            fn store(h: u32, offset: usize, value: Self) {
                goport_cell::heap::raw::store8(h, offset, value as u8);
            }
        }
    };
}
pub(crate) use scalar_enum;

scalar_enum!(TypeKind, {
    let mut all = [TypeKind::Nil; TypeKind::ALL.len()];
    let mut i = 0;
    while i < all.len() {
        all[i] = TypeKind::ALL[i].0;
        i += 1;
    }
    all
});

/// The Go type of `LiteralType.value`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum LiteralKind {
    /// Go nil (a computed enum).
    #[default]
    None,
    String,
    Number,
    False,
    True,
    BigInt,
    NegativeBigInt,
}
scalar_enum!(
    LiteralKind,
    [
        LiteralKind::None,
        LiteralKind::String,
        LiteralKind::Number,
        LiteralKind::False,
        LiteralKind::True,
        LiteralKind::BigInt,
        LiteralKind::NegativeBigInt,
    ]
);

/// Go `LiteralType.value`: string | jsnum.Number | bool | PseudoBigInt.
// PORT: Go has nil for a computed enum; here that is `Option::None`.
#[derive(Clone, Debug, PartialEq)]
pub enum LiteralValue {
    String(Name),
    Number(Number),
    Bool(bool),
    PseudoBigInt(PseudoBigInt),
}

// PORT: Go passes a literal type's raw `value` (an `any`) as a diagnostic
// argument, and diagnostics format arguments with `%v`. This `Display` impl
// gives the same text: a string prints raw (no quotes), a number uses its
// `String()`, a bool prints true/false and a bigint prints with no `n`.
// Go: diagnostics/diagnostics.go:158 fmt.Sprintf("%v", arg)
impl std::fmt::Display for LiteralValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LiteralValue::String(value) => f.write_str(value.as_str()),
            LiteralValue::Number(value) => write!(f, "{value}"),
            LiteralValue::Bool(value) => write!(f, "{value}"),
            LiteralValue::PseudoBigInt(value) => write!(f, "{value}"),
        }
    }
}

// ── Casts ─────────────────────────────────────────────────────────────

/// Go's casts to the struct of a kind. They return the same type.
macro_rules! casts {
    ($($(#[$meta:meta])* $name:ident: $test:expr;)*) => {
        impl TypeId {
            $(
                $(#[$meta])*
                #[inline(always)]
                #[must_use]
                pub fn $name(self) -> TypeId {
                    debug_assert!(
                        ($test)(self.kind()),
                        "interface conversion: checker.TypeData is *checker.{}, for {}",
                        self.kind().go_struct_name(),
                        stringify!($name)
                    );
                    self
                }
            )*
        }
    };
}
casts! {
    // Go: checker/types.go:841-934
    as_intrinsic_type: |k| k == TypeKind::Intrinsic;
    as_literal_type: |k| k == TypeKind::Literal;
    as_unique_es_symbol_type: |k| k == TypeKind::UniqueESSymbol;
    as_tuple_type: |k| k == TypeKind::Tuple;
    as_instantiation_expression_type: |k| k == TypeKind::InstantiationExpression;
    as_mapped_type: |k| k == TypeKind::Mapped;
    as_reverse_mapped_type: |k| k == TypeKind::ReverseMapped;
    as_evolving_array_type: |k| k == TypeKind::EvolvingArray;
    as_type_parameter: |k| k == TypeKind::TypeParameter;
    as_union_type: |k| k == TypeKind::Union;
    as_intersection_type: |k| k == TypeKind::Intersection;
    as_index_type: |k| k == TypeKind::Index;
    as_indexed_access_type: |k| k == TypeKind::IndexedAccess;
    as_template_literal_type: |k| k == TypeKind::TemplateLiteral;
    as_string_mapping_type: |k| k == TypeKind::StringMapping;
    as_substitution_type: |k| k == TypeKind::Substitution;
    as_conditional_type: |k| k == TypeKind::Conditional;
    as_constrained_type: |k: TypeKind| !matches!(k, TypeKind::Nil | TypeKind::Intrinsic | TypeKind::Literal | TypeKind::UniqueESSymbol);
    as_structured_type: TypeKind::is_structured;
    as_object_type: TypeKind::is_object;
    as_type_reference: TypeKind::is_reference;
    as_interface_type: TypeKind::is_interface;
    as_union_or_intersection_type: TypeKind::is_union_or_intersection;
}

// ── Methods of the Go structs ─────────────────────────────────────────

impl TypeId {
    /// The bit of `number` that says: a height, not an id.
    pub const IS_HEIGHT: u32 = 1 << 31;

    // Go: checker/types.go:827 (*Type).Id
    /// The name of this type in trace files and in the API. Two types never
    /// have the same one. With heights it is the handle, which has no order.
    pub fn id(self) -> u32 {
        let number = self.number();
        if number.wrapping_sub(1) < Self::IS_HEIGHT - 1 {
            number
        } else {
            self.bits()
        }
    }

    /// A new type of `kind`, all fields but the kind zero. Only the checker
    /// makes types (`Checker::new_type`): it gives each one its id.
    #[inline]
    #[must_use]
    pub(crate) fn alloc_kind(heap: &Bump, kind: TypeKind) -> Self {
        let t = Self::of(heap.alloc_bytes(kind.bytes()));
        t.set_kind(kind);
        t
    }

    /// A new number literal type (`alloc_kind`), which has room for its value.
    #[must_use]
    pub(crate) fn alloc_number_literal(heap: &Bump, value: Number) -> Self {
        let t = Self::of(heap.alloc_bytes(TypeKind::Literal.bytes() + 8));
        t.set_kind(TypeKind::Literal);
        t.set_literal_kind(LiteralKind::Number);
        <Number as goport_cell::list::Scalar>::store(t.bits(), 40, value);
        t
    }

    /// Go `d.value` of a literal type.
    // Go: checker/types.go:1081 LiteralType.Value
    #[must_use]
    pub fn literal_value(self) -> Option<LiteralValue> {
        Some(match self.literal_kind() {
            LiteralKind::None => return None,
            LiteralKind::String => LiteralValue::String(self.literal_text()),
            LiteralKind::Number => LiteralValue::Number(self.literal_number()),
            kind @ (LiteralKind::False | LiteralKind::True) => {
                LiteralValue::Bool(kind == LiteralKind::True)
            }
            kind @ (LiteralKind::BigInt | LiteralKind::NegativeBigInt) => {
                LiteralValue::PseudoBigInt(PseudoBigInt {
                    negative: kind == LiteralKind::NegativeBigInt,
                    base10_value: self.literal_text().as_str().to_string(),
                })
            }
        })
    }

    // Go: checker/types.go:1242 InterfaceType.OuterTypeParameters
    #[must_use]
    pub fn outer_type_parameters(self) -> Span<TypeId> {
        self.all_type_parameters()
            .span(0, self.outer_type_parameter_count() as usize)
    }

    // Go: checker/types.go:1249 InterfaceType.LocalTypeParameters
    #[must_use]
    pub fn local_type_parameters(self) -> Span<TypeId> {
        let all = self.all_type_parameters();
        let to = all.len().saturating_sub(1);
        all.span((self.outer_type_parameter_count() as usize).min(to), to)
    }

    /// All but the "this" type.
    // Go: checker/types.go:1256 InterfaceType.TypeParameters
    // PORT: not `type_parameters`, the name of the field of a signature.
    #[must_use]
    pub fn type_parameters(self) -> Span<TypeId> {
        let all = self.all_type_parameters();
        all.span(0, all.len().saturating_sub(1))
    }

    // Go: checker/types.go:1302 TupleType.ElementFlags
    #[must_use]
    pub fn element_flags(self) -> SmallVec<[ElementFlags; 8]> {
        self.element_infos()
            .into_iter()
            .map(TupleElementInfo::flags)
            .collect()
    }

    // Go: checker/types.go:931 Type.Distributed
    // PORT: a `Vec` of handles that stays on the stack for the default case.
    #[must_use]
    pub fn distributed(self) -> TypeSet {
        let flags = self.flags();
        if flags.intersects(TypeFlags::UNION) {
            return self.types().into_iter().collect();
        }
        if flags.intersects(TypeFlags::NEVER) {
            return TypeSet::new();
        }
        smallvec::smallvec![self]
    }

    // Go: checker/types.go:1301 TupleType.IsReadonly
    #[inline]
    #[must_use]
    pub fn is_readonly(self) -> bool {
        self.as_tuple_type().readonly()
    }

    // Go: checker/checker.go:27741 indexType.AsLiteralType().value
    /// Formats the raw value like Go `%v` on `LiteralType.value`. A nil value
    /// (computed enum) prints as Go's `<nil>`.
    #[must_use]
    pub fn value_arg(self) -> String {
        match self.literal_value() {
            Some(value) => value.to_string(),
            None => "<nil>".to_string(),
        }
    }

    // PORT: Go `ValueToString(nil)` panics; unwrapping here panics the same way.
    // Go: checker/types.go:1093 LiteralType.String
    #[must_use]
    pub fn literal_string(self) -> String {
        value_to_string(
            &self
                .literal_value()
                .expect("unhandled value type in valueToString"),
        )
    }

    // Go: checker/types.go:981 Type.TargetInterfaceType
    #[inline]
    #[must_use]
    pub fn target_interface_type(self) -> TypeId {
        self.as_type_reference().target().as_interface_type()
    }

    // Go: checker/types.go:985 Type.TargetTupleType
    #[inline]
    #[must_use]
    pub fn target_tuple_type(self) -> TypeId {
        self.as_type_reference().target().as_tuple_type()
    }

    // Go: checker/types.go:997-1043
    #[inline]
    #[must_use]
    pub fn is_union(self) -> bool {
        self.flags().intersects(TypeFlags::UNION)
    }
    #[inline]
    #[must_use]
    pub fn is_string(self) -> bool {
        self.flags().intersects(TypeFlags::STRING)
    }
    #[inline]
    #[must_use]
    pub fn is_intersection(self) -> bool {
        self.flags().intersects(TypeFlags::INTERSECTION)
    }
    #[inline]
    #[must_use]
    pub fn is_string_literal(self) -> bool {
        self.flags().intersects(TypeFlags::STRING_LITERAL)
    }
    #[inline]
    #[must_use]
    pub fn is_number_literal(self) -> bool {
        self.flags().intersects(TypeFlags::NUMBER_LITERAL)
    }
    #[inline]
    #[must_use]
    pub fn is_big_int_literal(self) -> bool {
        self.flags().intersects(TypeFlags::BIG_INT_LITERAL)
    }
    #[inline]
    #[must_use]
    pub fn is_enum_literal(self) -> bool {
        self.flags().intersects(TypeFlags::ENUM_LITERAL)
    }
    #[inline]
    #[must_use]
    pub fn is_boolean_like(self) -> bool {
        self.flags().intersects(TypeFlags::BOOLEAN_LIKE)
    }
    #[inline]
    #[must_use]
    pub fn is_string_like(self) -> bool {
        self.flags().intersects(TypeFlags::STRING_LIKE)
    }
    #[inline]
    #[must_use]
    pub fn is_class(self) -> bool {
        self.object_flags().intersects(ObjectFlags::CLASS)
    }
    #[inline]
    #[must_use]
    pub fn is_type_parameter(self) -> bool {
        self.flags().intersects(TypeFlags::TYPE_PARAMETER)
    }
    #[inline]
    #[must_use]
    pub fn is_index(self) -> bool {
        self.flags().intersects(TypeFlags::INDEX)
    }
}

// ── The other objects ─────────────────────────────────────────────────

heap_struct! {
    // Go: checker/types.go:737 TypeAlias
    /// Go `*TypeAlias`. The getters of nil give nil, as Go's methods do.
    pub struct TypeAliasId: (8) {
        symbol, set_symbol: SymbolId = 0;
        type_arguments, set_type_arguments: List<TypeId> = 4;
    }

    // Go: checker/types.go:1283 TupleElementInfo
    /// PORT: Go stores the struct in the slice. Here the slice holds handles.
    /// Do not change one after it is made: lists share it.
    pub struct TupleElementInfo: (8) {
        flags, set_flags: ElementFlags = 0;
        /// `NamedTupleMember | ParameterDeclaration | nil`.
        labeled_declaration, set_labeled_declaration: Node = 4;
    }

    // Go: checker/types.go:1468 ConditionalRoot
    /// Go `*ConditionalRoot`: a conditional type and all its instantiations
    /// share it.
    pub struct ConditionalRootId: (28) {
        /// `*ast.ConditionalTypeNode`.
        node, set_node: Node = 0;
        check_type, set_check_type: TypeId = 4;
        extends_type, set_extends_type: TypeId = 8;
        infer_type_parameters, set_infer_type_parameters: List<TypeId> = 12;
        outer_type_parameters, set_outer_type_parameters: List<TypeId> = 16;
        alias, set_alias: TypeAliasId = 20;
        // 24: the bits below.
    }

    // Go: checker/types.go:1523 Signature
    /// Go `*Signature`.
    pub struct SignatureId: (56) [
        resolved_return_type: TypeId = 28;
        resolved_type_predicate: TypePredicateId = 32;
        /// PORT: the count plus 1. Go has -1 for a count that is not known.
        resolved_min_argument_count: u32 = 12;
        isolated_signature_type: TypeId = 44;
    ] {
        flags, set_flags: SignatureFlags = 0;
        /// The number of this signature in its checker, from 1.
        id, set_id: u32 = 4;
        min_argument_count, set_min_argument_count: i32 = 8;
        /// PORT: Go compares this list by slice identity (`core.Same`):
        /// compare the handles.
        type_parameters, set_type_parameters: List<TypeId> = 16;
        parameters, set_parameters: List<SymbolId> = 20;
        this_parameter, set_this_parameter: SymbolId = 24;
        target, set_target: SignatureId = 36;
        mapper, set_mapper: MapperId = 40;
        composite, set_composite: CompositeSignature = 48;
        declaration, set_declaration: Node = 52;
    }

    // Go: checker/types.go:1646 CompositeSignature
    pub struct CompositeSignature: (8) {
        /// True for union, false for intersection.
        is_union, set_is_union: bool = 0;
        /// Individual signatures.
        signatures, set_signatures: List<SignatureId> = 4;
    }

    // Go: checker/types.go:1660 TypePredicate
    pub struct TypePredicateId: (16) {
        kind, set_kind: TypePredicateKind = 0;
        parameter_index, set_parameter_index: i32 = 4;
        parameter_name, set_parameter_name: Name = 8;
        /// Go field `t`.
        type_, set_type: TypeId = 12;
    }

    // Go: checker/types.go:1685 IndexInfo
    pub struct IndexInfoId: (24) [
        /// Synthetic property symbol for this index signature.
        index_symbol: SymbolId = 12;
    ] {
        key_type, set_key_type: TypeId = 0;
        value_type, set_value_type: TypeId = 4;
        is_readonly, set_is_readonly: bool = 8;
        /// `ElementWithComputedPropertyName`.
        components, set_components: List<Node> = 16;
        /// `IndexSignatureDeclaration`.
        declaration, set_declaration: Node = 20;
    }
}

heap_bits! {
    ConditionalRootId at 24:
    is_distributive, set_is_distributive = 0;
    /// PERF: no Go field. `distribution_dependent` holds the answer of
    /// `is_distribution_dependent`.
    distribution_dependent_known, set_distribution_dependent_known,
        put_distribution_dependent_known = 1;
    distribution_dependent, set_distribution_dependent, put_distribution_dependent = 2;
}

impl SignatureId {
    // Go: checker/types.go:1638 Signature.HasRestParameter
    #[inline]
    #[must_use]
    pub fn has_rest_parameter(self) -> bool {
        self.flags().intersects(SignatureFlags::HAS_REST_PARAMETER)
    }
}

impl TypeAliasId {
    #[must_use]
    pub fn new(heap: &Bump, symbol: SymbolId, type_arguments: List<TypeId>) -> Self {
        let a = Self::alloc(heap);
        a.set_symbol(symbol);
        a.set_type_arguments(type_arguments);
        a
    }
}

impl TypePredicateId {
    /// Go `&TypePredicate{..}`.
    #[must_use]
    pub fn new(
        heap: &Bump,
        kind: TypePredicateKind,
        parameter_index: i32,
        parameter_name: impl Into<Name>,
        t: TypeId,
    ) -> Self {
        let predicate = Self::alloc(heap);
        predicate.set_kind(kind);
        predicate.set_parameter_index(parameter_index);
        predicate.set_parameter_name(parameter_name.into());
        predicate.set_type(t);
        predicate
    }
}

impl CompositeSignature {
    /// Go `&CompositeSignature{..}`.
    #[must_use]
    pub fn new(heap: &Bump, is_union: bool, signatures: &[SignatureId]) -> Self {
        let composite = Self::alloc(heap);
        composite.set_is_union(is_union);
        composite.set_signatures(List::new(heap, signatures));
        composite
    }
}

impl TupleElementInfo {
    #[must_use]
    pub fn new(heap: &Bump, flags: ElementFlags, labeled_declaration: Node) -> Self {
        let info = Self::alloc(heap);
        info.set_flags(flags);
        info.set_labeled_declaration(labeled_declaration);
        info
    }
}
