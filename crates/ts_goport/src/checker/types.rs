//! Port of Go `checker/types.go`: every `*Links` struct and the small types.
//! `Type` and its kinds, `Signature`, `IndexInfo`, `TypePredicate`,
//! `TypeAlias`, `ConditionalRoot` and `TupleElementInfo` are in
//! `type_objects.rs`.
//!
//! PORT: the Go flag and enum types declared in `types.go` (`ParseFlags`,
//! `SignatureKind`, `ContextFlags`, `TypeFormatFlags`, `SymbolFormatFlags`,
//! `ExternalEmitHelpers`, `VarianceFlags`, `AccessFlags`, `NodeCheckFlags`,
//! `TypeFlags`, `ObjectFlags`, `ElementFlags`, `IndexFlags`,
//! `SignatureFlags`, `TypePredicateKind`, `Ternary`,
//! `MembersOrExportsResolutionKind`) are generated in `crate::flags`. This
//! file only adds the Go constants the generator did not emit.
//!
//! PORT: all Go struct fields are `pub` so other port files can read and
//! write them like Go code in the same package does.

use crate::checker::costs::ForMemo;
use crate::checker::type_objects::LiteralKind;
use crate::jsnum::Number;
use crate::prelude::*;
use goport_cell::heap_struct;
use goport_cell::list::{List, Word};
use goport_cell::table::NameMap;

// Go: checker/types.go:44 IndexKind
// PORT: `flags.rs` was generated at an older pin, so this enum (ts#64264) is
// declared here.
crate::flags_macros::go_enum!(IndexKind, i32 {
    STRING = 0; // IndexKindString
    NUMBER = 1; // IndexKindNumber
});

// PORT: Go `TypeFormatFlagsNodeBuilderFlagsMask` is the last constant of the
// `TypeFormatFlags` block (ts#63911). `flags.rs` has only the single-bit
// values, so the mask stays here.
impl TypeFormatFlags {
    pub const NODE_BUILDER_FLAGS_MASK: Self = Self(
        Self::NO_TRUNCATION.0
            | Self::WRITE_ARRAY_AS_GENERIC_TYPE.0
            | Self::GENERATE_NAMES_FOR_SHADOWED_TYPE_PARAMS.0
            | Self::USE_STRUCTURAL_FALLBACK.0
            | Self::WRITE_TYPE_ARGUMENTS_OF_SIGNATURE.0
            | Self::USE_FULLY_QUALIFIED_TYPE.0
            | Self::SUPPRESS_ANY_RETURN_TYPE.0
            | Self::MULTILINE_OBJECT_LITERALS.0
            | Self::WRITE_CLASS_EXPRESSION_AS_TYPE_LITERAL.0
            | Self::USE_TYPE_OF_FUNCTION.0
            | Self::OMIT_PARAMETER_MODIFIERS.0
            | Self::USE_ALIAS_DEFINED_OUTSIDE_CURRENT_SCOPE.0
            | Self::ALLOW_UNIQUE_ES_SYMBOL_TYPE.0
            | Self::IN_TYPE_ALIAS.0
            | Self::USE_INSTANTIATION_EXPRESSIONS.0
            | Self::USE_SINGLE_QUOTES_FOR_STRING_LITERAL_TYPE.0
            | Self::NO_TYPE_REDUCTION.0
            | Self::OMIT_THIS_PARAMETER.0,
    );
}

// Go: checker/types.go:173 externalHelpersModuleNameText
pub const EXTERNAL_HELPERS_MODULE_NAME_TEXT: &str = "tslib";

// Links for symbols

// PORT: Go `SymbolReferenceLinks` (types.go:184) is some bits of
// `ValueSymbolLinks::state` (`Checker::reference_kinds`).

heap_struct! {
    // Go: checker/types.go:190 ValueSymbolLinks
    /// Links for value symbols, for one checker: a part of the symbol object
    /// (`SymbolId::links`), or an object of its own (`links.rs`).
    pub struct ValueSymbolLinks: (24) [
        /// The number of the checker, and bits (`links.rs`). Not a fact.
        state: u32 = 4;
        resolved_type: TypeId = 8; // Type of value symbol
        /// The first record with more links of the symbol. Not a fact.
        extra: LinkChain = 20;
    ] {
        /// In the symbol object `SymbolId::go_id`, else the number of the
        /// checker that has the links in the symbol object.
        id, set_id: u32 = 0;
        target, set_target: SymbolId = 12;
        mapper, set_mapper: MapperId = 16;
    }

    // Go: checker/types.go:197 valueSymbolExtra
    // Go: checker/types.go:256 MappedSymbolLinks
    /// The rare fields of `ValueSymbolLinks`, and the additional links for
    /// mapped symbols, which have both.
    pub struct ValueSymbolExtra: (28) [
        write_type: TypeId = 8;
    ] {
        name_type, set_name_type: TypeId = 12;
        containing_type, set_containing_type: TypeId = 16; // Mapped type for mapped type property, containing union or intersection type for synthetic property
        key_type, set_key_type: TypeId = 20; // Key type for mapped type member
        synthetic_origin, set_synthetic_origin: SymbolId = 24; // For a property on a mapped or spread type, points back to the original property
    }

    // Additional links for deferred type symbols

    // Go: checker/types.go:263 DeferredSymbolLinks
    pub struct DeferredSymbolLinks: (20) {
        parent, set_parent: TypeId = 8; // Source union/intersection of a deferred type
        constituents, set_constituents: List<TypeId> = 12; // Calculated list of constituents for a deferred type
        write_constituents, set_write_constituents: List<TypeId> = 16; // Constituents of a deferred `writeType`
    }

    // Links for alias symbols

    // Go: checker/types.go:271 AliasSymbolLinks
    pub struct AliasSymbolLinks: (24) [
        immediate_target: SymbolId = 8; // Immediate target of an alias. May be another alias. Do not access directly, use `checker.getImmediateAliasedSymbol` instead.
        alias_target: SymbolId = 12; // Resolved (non-alias) target of an alias
        type_only_declaration: Node = 16; // First resolved alias declaration that makes the symbol only usable in type constructs
        kept_target: SymbolId = 20; // PERF (not in Go): see `checker.kept_alias_target`.
    ] {
        referenced, set_referenced: bool = 5, shared; // True if alias symbol has been referenced as a value that can be emitted
    }

    // Links for module symbols

    // Go: checker/types.go:280 ModuleSymbolLinks
    pub struct ModuleSymbolLinks: (16) [
        resolved_exports: SymbolTable = 8; // Resolved exports of module or combined early- and late-bound static members of a class.
        type_only_export_star_map: NameMap<StarExport> = 12; // Set on a module symbol when some of its exports were resolved through a 'export type * from "mod"' declaration
    ] {}

    /// PORT: a value of `typeOnlyExportStarMap`.
    pub struct StarExport: (4) {
        declaration, set_declaration: Node = 0;
    }

    // Go: checker/types.go:286 ReverseMappedSymbolLinks
    pub struct ReverseMappedSymbolLinks: (20) {
        property_type, set_property_type: TypeId = 8;
        mapped_type, set_mapped_type: TypeId = 12; // References a mapped type
        constraint_type, set_constraint_type: TypeId = 16; // References an index type
    }

    // Links for late-bound symbols

    // Go: checker/types.go:294 LateBoundLinks
    pub struct LateBoundLinks: (12) [
        late_symbol: SymbolId = 8;
    ] {}

    // Links for export type symbols

    // Go: checker/types.go:300 ExportTypeLinks
    pub struct ExportTypeLinks: (16) {
        target, set_target: SymbolId = 8; // Target symbol
        originating_import, set_originating_import: Node = 12; // Import declaration which produced the symbol, present if the symbol is marked as uncallable but had call signatures in `resolveESModuleSymbol`
    }

    // Links for type aliases

    // Go: checker/types.go:307 TypeAliasLinks
    // PORT: Go `instantiations` is in `Checker::instantiations`.
    pub struct TypeAliasLinks: (16) [
        declared_type: TypeId = 8;
        type_parameters: List<TypeId> = 12; // Type parameters of type alias (undefined if non-generic)
    ] {
        is_constructor_declared_property, set_is_constructor_declared_property: bool = 5;
    }

    // Links for declared types (type parameters, class types, interface types, enums)

    // Go: checker/types.go:316 DeclaredTypeLinks
    // PORT: the marks for checks that ran are in `FileJob`.
    pub struct DeclaredTypeLinks: (12) [
        declared_type: TypeId = 8;
    ] {}
}

// Links for switch clauses

// Go: checker/types.go:326 ExhaustiveState
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExhaustiveState(pub u32);
goport_cell::word!(ExhaustiveState);

#[allow(non_upper_case_globals)]
impl ExhaustiveState {
    pub const UNKNOWN: Self = Self(0); // Exhaustive state not computed
    pub const COMPUTING: Self = Self(1); // Exhaustive state computation in progress
    pub const FALSE: Self = Self(2); // Switch statement is not exhaustive
    pub const TRUE: Self = Self(3); // Switch statement is exhaustive
}

heap_struct! {
    // Go: checker/types.go:335 SwitchStatementLinks
    pub struct SwitchStatementLinks: (20) [
        /// PORT: nil until computed, as `witnesses`. Go has a bool for each.
        switch_types: List<TypeId> = 8;
        witnesses: List<Name> = 12;
        exhaustive_state: ExhaustiveState = 16; // Switch statement exhaustiveness
    ] {}

    // Go: checker/types.go:343 ArrayLiteralLinks
    pub struct ArrayLiteralLinks: (16) {
        first_spread, set_first_spread: i32 = 8, shared; // Index of first spread expression (or -1 if none) + 2
        last_spread, set_last_spread: i32 = 12, shared; // Index of last spread expression (or -1 if none) + 2
    }

    // Links for late-binding containers

    // Go: checker/types.go:358 MembersAndExportsLinks
    /// Go has an array by `MembersOrExportsResolutionKind` (`table`).
    pub struct MembersAndExportsLinks: (16) [
        exports: SymbolTable = 8;
        members: SymbolTable = 12;
    ] {}

    // Links for synthetic spread properties

    // Go: checker/types.go:362 SpreadLinks
    pub struct SpreadLinks: (16) {
        left_spread, set_left_spread: SymbolId = 8; // Left source for synthetic spread property
        right_spread, set_right_spread: SymbolId = 12; // Right source for synthetic spread property
    }

    // Links for variances of type aliases and interface types

    // Go: checker/types.go:369 VarianceLinks
    pub struct VarianceLinks: (48) [
        variances: List<VarianceFlags> = 8;
        /// Not in Go. The variances depend on which type of a group is asked
        /// first. These are right after this one (`Checker::settle_variances`).
        first: SymbolId = 12;
        /// Not in Go. 1 or 2: `Checker::marker_matters` says no or yes.
        marker: u32 = 16;
        /// Not in Go. The types of `group` that Go knows after it was asked for this
        /// one first, a bit for each. 0: then the group has other variances than
        /// after `first`.
        same_as_first: u32 = 20;
        /// Not in Go. For whose variances this computation has asked, beside its
        /// own (`Checker::last_ask`).
        asks: List<SymbolId> = 24;
        /// Not in Go. The comparisons of marker types give other results when
        /// another type of the group is asked first. This type has the results of
        /// all of them (`pairs`).
        table_at: SymbolId = 28;
        /// The column of `pairs` that is right when this type was asked first.
        column: u32 = 32;
        /// The number of columns. Then for each pair of marker types: the two types
        /// and the result in each column (`Checker::set_table`).
        pairs: List<u32> = 36;
        /// Not in Go. The types of the group, when there is a `first` or a table.
        group: List<SymbolId> = 40;
        /// Not in Go. This type is in no group. But when another type of a circle is
        /// asked first, the computation of the circle computes this one, too, and Go
        /// keeps what it finds: these variances, one after the other
        /// (`Checker::note_others`).
        in_circles: List<VarianceFlags> = 44;
    ] {}

    // Go: checker/types.go:387 MarkedAssignmentSymbolLinks
    pub struct MarkedAssignmentSymbolLinks: (12) [
        /// Not a fact (`Links::mark_last_assignment`).
        last_pos: u32 = 8;
    ] {
        has_definite_assignment, set_has_definite_assignment: bool = 5, shared; // Symbol is definitely assigned somewhere
    }
}

// Go: checker/types.go:392 accessibleChainCacheKey
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct AccessibleChainCacheKey {
    pub use_only_external_aliasing: bool,
    /// The `Node::id` of Go `location`: it can be a node of a to-string call
    /// or of an emit, which is freed before the cache.
    pub location: u32,
    pub meaning: SymbolFlags,
}

// Go: checker/types.go:398 ContainingSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct ContainingSymbolLinks {
    // PORT: each with a `ForMemo`, and Go keys by `ast.NodeId` of the file node; the
    // `Node` handle of the file is the same identity here.
    pub extended_containers_by_file: FxHashMap<Node, (Vec<SymbolId>, ForMemo)>, // Symbols of nodes which which logically contain this one, cached by file the request is made within
    // PORT: Go `*[]*ast.Symbol`; nil pointer is `None`.
    pub extended_containers: Option<(Vec<SymbolId>, ForMemo)>, // Containers (other than the parent) which this symbol is aliased in
    pub accessible_chain_cache: FxHashMap<AccessibleChainCacheKey, (Vec<SymbolId>, ForMemo)>,
}

heap_struct! {
    // Common links

    // Go: checker/types.go:437 NodeLinks
    pub struct NodeLinks: (12) [
        /// Go `flags`: set of flags specific to Node. Not a fact.
        flag_bits: NodeCheckFlags = 8;
    ] {
        declaration_requires_scope_change, set_declaration_requires_scope_change: Tristate = 5, shared; // Set by `useOuterVariableScopeInParameter` in checker when downlevel emit would change the name resolution scope inside of a parameter.
        // Go: checker/emitresolver.go:25 DeclarationLinks
        /// PORT: Go has a store of its own for this one.
        is_visible, set_is_visible: Tristate = 7; // if declaration is depended upon by exported declarations
    }

    // PORT: Go `SymbolNodeLinks` (types.go:443) is `Checker::linked_symbol`.

    // Go: checker/types.go:447 TypeNodeLinks
    // PORT: Go `resolvedType` is `Checker::linked_type`.
    pub struct TypeNodeLinks: (12) [
        outer_type_parameters: List<TypeId> = 8; // Outer type parameters of anonymous object type. Nil until computed.
    ] {}

    // Go: checker/types.go:470 ComputedNameNodeLinks
    pub struct ComputedNameNodeLinks: (12) [
        /// PORT: `INTERNAL_SYMBOL_NAME_MISSING` for Go `hasName == TSFalse`,
        /// and `INTERNAL_SYMBOL_NAME_COMPUTED` for the name "".
        name: Name = 8; // Resolved name associated with the type of the node
    ] {}

    // Signature specific links

    // Go: checker/types.go:505 SignatureLinks
    // PORT: Go `resolvedSignature` is `Checker::linked_signature`.
    pub struct SignatureLinks: (16) [
        effects_signature: SignatureId = 8; // Signature with possible control flow effects
        decorator_signature: SignatureId = 12; // Signature for decorator as if invoked by the runtime
    ] {}

    // Go: checker/types.go:477 EnumMemberLinks
    pub struct EnumMemberLinks: (12) [
        value: EnumMemberValue = 8; // Constant value of enum member
    ] {}

    /// The `EvaluatorResult` of an enum member. It does not change.
    pub struct EnumMemberValue: (16) {
        text, set_text: Name = 0;
        kind, set_kind: LiteralKind = 4;
        is_syntactically_string, set_is_syntactically_string: bool = 5;
        resolved_other_files, set_resolved_other_files: bool = 6;
        has_external_references, set_has_external_references: bool = 7;
        number, set_number: Number = 8;
    }
}

// SourceFile links

// Go: checker/types.go:489 SourceFileLinks
#[derive(Clone, Debug, Default)]
pub struct SourceFileLinks {
    pub type_checked: bool,
    pub unused_checked: bool,
    /// Effect-TS/tsgo: the Effect rules ran on this file (see `check_source_file`).
    pub effect_checked: bool,
    // Go: checker/emitresolver.go:29 DeclarationFileLinks
    /// PORT: Go has a store of its own for this one.
    pub aliases_marked: bool, // if file has had alias visibility marked
    pub external_helpers_module: SymbolId,
    pub requested_external_emit_helpers: ExternalEmitHelpers,
    /// PORT: not in Go. The ones that gave an error (`Checker::add_error`).
    pub missing_external_emit_helpers: ExternalEmitHelpers,
    pub deferred_nodes: crate::core::FxIndexSet<Node>,
    pub identifier_check_nodes: Vec<Node>,
    pub local_jsx_namespace: Name,
    pub local_jsx_fragment_namespace: Name,
    pub local_jsx_factory: Node,
    pub local_jsx_fragment_factory: Node,
}

// Go: checker/types.go:600 typeFlagNames
static TYPE_FLAG_NAMES: [(TypeFlags, &str); 29] = [
    (TypeFlags::ANY, "Any"),
    (TypeFlags::UNKNOWN, "Unknown"),
    (TypeFlags::UNDEFINED, "Undefined"),
    (TypeFlags::NULL, "Null"),
    (TypeFlags::VOID, "Void"),
    (TypeFlags::STRING, "String"),
    (TypeFlags::NUMBER, "Number"),
    (TypeFlags::BIG_INT, "BigInt"),
    (TypeFlags::BOOLEAN, "Boolean"),
    (TypeFlags::ES_SYMBOL, "ESSymbol"),
    (TypeFlags::STRING_LITERAL, "StringLiteral"),
    (TypeFlags::NUMBER_LITERAL, "NumberLiteral"),
    (TypeFlags::BIG_INT_LITERAL, "BigIntLiteral"),
    (TypeFlags::BOOLEAN_LITERAL, "BooleanLiteral"),
    (TypeFlags::UNIQUE_ES_SYMBOL, "UniqueESSymbol"),
    (TypeFlags::ENUM_LITERAL, "EnumLiteral"),
    (TypeFlags::ENUM, "Enum"),
    (TypeFlags::NON_PRIMITIVE, "NonPrimitive"),
    (TypeFlags::NEVER, "Never"),
    (TypeFlags::TYPE_PARAMETER, "TypeParameter"),
    (TypeFlags::OBJECT, "Object"),
    (TypeFlags::INDEX, "Index"),
    (TypeFlags::TEMPLATE_LITERAL, "TemplateLiteral"),
    (TypeFlags::STRING_MAPPING, "StringMapping"),
    (TypeFlags::SUBSTITUTION, "Substitution"),
    (TypeFlags::INDEXED_ACCESS, "IndexedAccess"),
    (TypeFlags::CONDITIONAL, "Conditional"),
    (TypeFlags::UNION, "Union"),
    (TypeFlags::INTERSECTION, "Intersection"),
];

// FormatTypeFlags returns the individual flag names as a slice of strings.
// Go: checker/types.go:636 FormatTypeFlags
pub fn format_type_flags(flags: TypeFlags) -> Vec<String> {
    let mut result: Vec<String> = Vec::with_capacity(flags.0.count_ones() as usize);
    for (flag, name) in TYPE_FLAG_NAMES.iter() {
        if flags.intersects(*flag) {
            result.push((*name).to_string());
        }
    }
    if result.is_empty() {
        result.push("None".to_string());
    }
    result
}

// String returns a pipe-separated string of flag names.
// PORT: Go `String()` methods on flag types become `Display` impls so Go
// `%v` formatting ports to `{}`.
// Go: checker/types.go:650 TypeFlags.String
impl std::fmt::Display for TypeFlags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_type_flags(*self).join("|"))
    }
}

// Go: checker/types.go:654 VarianceFlags.String
impl std::fmt::Display for VarianceFlags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let variance = *self & VarianceFlags::VARIANCE_MASK;
        let mut result = match variance {
            VarianceFlags::INVARIANT => "in out".to_string(),
            VarianceFlags::BIVARIANT => "[bivariant]".to_string(),
            VarianceFlags::CONTRAVARIANT => "in".to_string(),
            VarianceFlags::COVARIANT => "out".to_string(),
            VarianceFlags::INDEPENDENT => "[independent]".to_string(),
            _ => String::new(),
        };
        if self.intersects(VarianceFlags::UNMEASURABLE) {
            result += " (unmeasurable)";
        } else if self.intersects(VarianceFlags::UNRELIABLE) {
            result += " (unreliable)";
        }
        f.write_str(&result)
    }
}

/*
 * Ternary values are defined such that
 * x & y picks the lesser in the order False < Unknown < Maybe < True, and
 * x | y picks the greater in the order False < Unknown < Maybe < True.
 * Generally, Ternary.Maybe is used as the result of a relation that depends on itself, and
 * Ternary.Unknown is used as the result of a variance check that depends on itself. We make
 * a distinction because we don't want to cache circular variance check results.
 */
// PORT: `Ternary` itself is generated in `crate::flags` (a `go_enum!`).
// These operators give Go's `x & y` and `x | y` on the underlying int8.
impl std::ops::BitAnd for Ternary {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl std::ops::BitAndAssign for Ternary {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl std::ops::BitOr for Ternary {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for Ternary {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

// Go: checker/types.go:1856 TypeComparer
/// PORT: a func value in Go. Only these two are kept in an inference context.
/// `Checker::compare_types_by` calls it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeComparer {
    /// Go `c.compareTypesAssignable`.
    Assignable,
    /// Go `r.isRelatedToWorker`, and the closure of `signatureRelatedTo`.
    Related {
        /// `Relater::number`.
        relater: u32,
        kind: RelationKind,
        intersection_state: IntersectionState,
    },
}

// Go: checker/types.go:1858 LanguageFeatureMinimumTargetMap
#[derive(Clone, Copy, Debug)]
pub struct LanguageFeatureMinimumTargetMap {
    pub exponentiation: ScriptTarget,
    pub async_functions: ScriptTarget,
    pub for_await_of: ScriptTarget,
    pub async_generators: ScriptTarget,
    pub async_iteration: ScriptTarget,
    pub object_spread_rest: ScriptTarget,
    pub regular_expression_flags_dot_all: ScriptTarget,
    pub bindingless_catch: ScriptTarget,
    pub big_int: ScriptTarget,
    pub nullish_coalesce: ScriptTarget,
    pub optional_chaining: ScriptTarget,
    pub logical_assignment: ScriptTarget,
    pub top_level_await: ScriptTarget,
    pub class_fields: ScriptTarget,
    pub private_names_and_class_static_blocks: ScriptTarget,
    pub regular_expression_flags_has_indices: ScriptTarget,
    pub shebang_comments: ScriptTarget,
    pub using_and_await_using: ScriptTarget,
    pub class_and_class_element_decorators: ScriptTarget,
    pub regular_expression_flags_unicode_sets: ScriptTarget,
}

// PORT: Go package var `LanguageFeatureMinimumTarget` is never mutated, so
// it is a Rust const.
// Go: checker/types.go:1881 LanguageFeatureMinimumTarget
pub const LANGUAGE_FEATURE_MINIMUM_TARGET: LanguageFeatureMinimumTargetMap =
    LanguageFeatureMinimumTargetMap {
        exponentiation: ScriptTarget::ES2016,
        async_functions: ScriptTarget::ES2017,
        for_await_of: ScriptTarget::ES2018,
        async_generators: ScriptTarget::ES2018,
        async_iteration: ScriptTarget::ES2018,
        object_spread_rest: ScriptTarget::ES2018,
        regular_expression_flags_dot_all: ScriptTarget::ES2018,
        bindingless_catch: ScriptTarget::ES2019,
        big_int: ScriptTarget::ES2020,
        nullish_coalesce: ScriptTarget::ES2020,
        optional_chaining: ScriptTarget::ES2020,
        logical_assignment: ScriptTarget::ES2021,
        top_level_await: ScriptTarget::ES2022,
        class_fields: ScriptTarget::ES2022,
        private_names_and_class_static_blocks: ScriptTarget::ES2022,
        regular_expression_flags_has_indices: ScriptTarget::ES2022,
        shebang_comments: ScriptTarget::ES_NEXT,
        using_and_await_using: ScriptTarget::ES_NEXT,
        class_and_class_element_decorators: ScriptTarget::ES_NEXT,
        regular_expression_flags_unicode_sets: ScriptTarget::ES_NEXT,
    };
