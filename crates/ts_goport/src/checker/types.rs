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

use crate::prelude::*;
use goport_cell::heap_struct;
use goport_cell::list::List;
use goport_cell::table::NameMap;

// Go: checker/types.go:37 IndexKind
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

// Go: checker/types.go:166 externalHelpersModuleNameText
pub const EXTERNAL_HELPERS_MODULE_NAME_TEXT: &str = "tslib";

// Links for symbols

// PORT: Go `SymbolReferenceLinks` (types.go:177) is some bits of
// `ValueSymbolLinks::state` (`Checker::reference_kinds`).

heap_struct! {
    // Go: checker/types.go:183 ValueSymbolLinks
    /// Links for value symbols, for one checker: a part of the symbol object
    /// (`SymbolId::links`), or an object of its own (`links.rs`).
    pub struct ValueSymbolLinks: (24) {
        /// In the symbol object `SymbolId::go_id`, else the number of the
        /// checker that has the links in the symbol object.
        id, set_id: u32 = 0;
        /// The number of the checker, and bits (`links.rs`).
        state, set_state: u32 = 4;
        resolved_type, set_resolved_type: TypeId = 8; // Type of value symbol
        target, set_target: SymbolId = 12;
        mapper, set_mapper: MapperId = 16;
        /// The first record with more links of the symbol.
        extra, set_extra: LinkChain = 20;
    }

    // Go: checker/types.go:190 valueSymbolExtra
    // Go: checker/types.go:249 MappedSymbolLinks
    /// The rare fields of `ValueSymbolLinks`, and the additional links for
    /// mapped symbols, which have both.
    pub struct ValueSymbolExtra: (28) {
        write_type, set_write_type: TypeId = 8;
        name_type, set_name_type: TypeId = 12;
        containing_type, set_containing_type: TypeId = 16; // Mapped type for mapped type property, containing union or intersection type for synthetic property
        key_type, set_key_type: TypeId = 20; // Key type for mapped type member
        synthetic_origin, set_synthetic_origin: SymbolId = 24; // For a property on a mapped or spread type, points back to the original property
    }

    // Additional links for deferred type symbols

    // Go: checker/types.go:256 DeferredSymbolLinks
    pub struct DeferredSymbolLinks: (20) {
        parent, set_parent: TypeId = 8; // Source union/intersection of a deferred type
        constituents, set_constituents: List<TypeId> = 12; // Calculated list of constituents for a deferred type
        write_constituents, set_write_constituents: List<TypeId> = 16; // Constituents of a deferred `writeType`
    }

    // Links for alias symbols

    // Go: checker/types.go:264 AliasSymbolLinks
    pub struct AliasSymbolLinks: (16 + size_of::<Node>()) {
        referenced, set_referenced: bool = 5; // True if alias symbol has been referenced as a value that can be emitted
        immediate_target, set_immediate_target: SymbolId = 8; // Immediate target of an alias. May be another alias. Do not access directly, use `checker.getImmediateAliasedSymbol` instead.
        alias_target, set_alias_target: SymbolId = 12; // Resolved (non-alias) target of an alias
        type_only_declaration, set_type_only_declaration: Node = 16; // First resolved alias declaration that makes the symbol only usable in type constructs
    }

    // Links for module symbols

    // Go: checker/types.go:273 ModuleSymbolLinks
    pub struct ModuleSymbolLinks: (16) {
        exports_checked, set_exports_checked: bool = 5;
        resolved_exports, set_resolved_exports: SymbolTable = 8; // Resolved exports of module or combined early- and late-bound static members of a class.
        type_only_export_star_map, set_type_only_export_star_map: NameMap<StarExport> = 12; // Set on a module symbol when some of its exports were resolved through a 'export type * from "mod"' declaration
    }

    /// PORT: a value of `typeOnlyExportStarMap`.
    pub struct StarExport: (size_of::<Node>()) {
        declaration, set_declaration: Node = 0;
    }

    // Go: checker/types.go:279 ReverseMappedSymbolLinks
    pub struct ReverseMappedSymbolLinks: (20) {
        property_type, set_property_type: TypeId = 8;
        mapped_type, set_mapped_type: TypeId = 12; // References a mapped type
        constraint_type, set_constraint_type: TypeId = 16; // References an index type
    }

    // Links for late-bound symbols

    // Go: checker/types.go:287 LateBoundLinks
    pub struct LateBoundLinks: (12) {
        late_symbol, set_late_symbol: SymbolId = 8;
    }

    // Links for export type symbols

    // Go: checker/types.go:293 ExportTypeLinks
    pub struct ExportTypeLinks: (16 + size_of::<Node>()) {
        target, set_target: SymbolId = 8; // Target symbol
        originating_import, set_originating_import: Node = 16; // Import declaration which produced the symbol, present if the symbol is marked as uncallable but had call signatures in `resolveESModuleSymbol`
    }

    // Links for type aliases

    // Go: checker/types.go:300 TypeAliasLinks
    // PORT: Go `instantiations` is in `Checker::instantiations`.
    pub struct TypeAliasLinks: (16) {
        is_constructor_declared_property, set_is_constructor_declared_property: bool = 5;
        declared_type, set_declared_type: TypeId = 8;
        type_parameters, set_type_parameters: List<TypeId> = 12; // Type parameters of type alias (undefined if non-generic)
    }

    // Links for declared types (type parameters, class types, interface types, enums)

    // Go: checker/types.go:309 DeclaredTypeLinks
    pub struct DeclaredTypeLinks: (16) {
        interface_checked, set_interface_checked: bool = 5;
        index_signatures_checked, set_index_signatures_checked: bool = 6;
        type_parameters_checked, set_type_parameters_checked: bool = 7;
        declared_type, set_declared_type: TypeId = 8;
        enum_checked, set_enum_checked: bool = 12;
    }
}

// Links for switch clauses

// Go: checker/types.go:319 ExhaustiveState
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExhaustiveState(pub u8);
goport_cell::scalar_newtype!(ExhaustiveState: u8;);

#[allow(non_upper_case_globals)]
impl ExhaustiveState {
    pub const UNKNOWN: Self = Self(0); // Exhaustive state not computed
    pub const COMPUTING: Self = Self(1); // Exhaustive state computation in progress
    pub const FALSE: Self = Self(2); // Switch statement is not exhaustive
    pub const TRUE: Self = Self(3); // Switch statement is exhaustive
}

heap_struct! {
    // Go: checker/types.go:328 SwitchStatementLinks
    pub struct SwitchStatementLinks: (16) {
        exhaustive_state, set_exhaustive_state: ExhaustiveState = 5; // Switch statement exhaustiveness
        /// PORT: nil until computed, as `witnesses`. Go has a bool for each.
        switch_types, set_switch_types: List<TypeId> = 8;
        witnesses, set_witnesses: List<Name> = 12;
    }

    // Go: checker/types.go:336 ArrayLiteralLinks
    pub struct ArrayLiteralLinks: (16) {
        indices_computed, set_indices_computed: bool = 5;
        first_spread_index, set_first_spread_index: i32 = 8; // Index of first spread expression (or -1 if none)
        last_spread_index, set_last_spread_index: i32 = 12; // Index of last spread expression (or -1 if none)
    }

    // Links for late-binding containers

    // Go: checker/types.go:351 MembersAndExportsLinks
    /// Go has an array by `MembersOrExportsResolutionKind` (`table`).
    pub struct MembersAndExportsLinks: (16) {
        exports, set_exports: SymbolTable = 8;
        members, set_members: SymbolTable = 12;
    }

    // Links for synthetic spread properties

    // Go: checker/types.go:355 SpreadLinks
    pub struct SpreadLinks: (16) {
        left_spread, set_left_spread: SymbolId = 8; // Left source for synthetic spread property
        right_spread, set_right_spread: SymbolId = 12; // Right source for synthetic spread property
    }

    // Links for variances of type aliases and interface types

    // Go: checker/types.go:362 VarianceLinks
    pub struct VarianceLinks: (12) {
        variances, set_variances: List<VarianceFlags> = 8;
    }

    // Go: checker/types.go:380 MarkedAssignmentSymbolLinks
    pub struct MarkedAssignmentSymbolLinks: (12) {
        has_definite_assignment, set_has_definite_assignment: bool = 5; // Symbol is definitely assigned somewhere
        last_assignment_pos, set_last_assignment_pos: i32 = 8;
    }

    /// The place of `ContainingSymbolLinks` in its list (`links.rs`).
    pub struct ContainingSymbolPlace: (12) {
        place, set_place: u32 = 8;
    }
}

// Go: checker/types.go:385 accessibleChainCacheKey
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct AccessibleChainCacheKey {
    pub use_only_external_aliasing: bool,
    pub location: Node,
    pub meaning: SymbolFlags,
}

// Go: checker/types.go:391 ContainingSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct ContainingSymbolLinks {
    // PORT: Go keys by `ast.NodeId` of the file node; the `Node` handle of
    // the file is the same identity here.
    pub extended_containers_by_file: FxHashMap<Node, Vec<SymbolId>>, // Symbols of nodes which which logically contain this one, cached by file the request is made within
    // PORT: Go `*[]*ast.Symbol`; nil pointer is `None`.
    pub extended_containers: Option<Vec<SymbolId>>, // Containers (other than the parent) which this symbol is aliased in
    pub accessible_chain_cache: FxHashMap<AccessibleChainCacheKey, Vec<SymbolId>>,
}

heap_struct! {
    // Common links

    // Go: checker/types.go:430 NodeLinks
    pub struct NodeLinks: (12) {
        declaration_requires_scope_change, set_declaration_requires_scope_change: Tristate = 5; // Set by `useOuterVariableScopeInParameter` in checker when downlevel emit would change the name resolution scope inside of a parameter.
        has_reported_statement_in_ambient_context, set_has_reported_statement_in_ambient_context: bool = 6; // Cache boolean if we report statements in ambient context
        // Go: checker/emitresolver.go:26 DeclarationLinks
        /// PORT: Go has a store of its own for this one.
        is_visible, set_is_visible: Tristate = 7; // if declaration is depended upon by exported declarations
        flags, set_flags: NodeCheckFlags = 8; // Set of flags specific to Node
    }

    // PORT: Go `SymbolNodeLinks` (types.go:436) is `Checker::linked_symbol`.

    // Go: checker/types.go:440 TypeNodeLinks
    // PORT: Go `resolvedType` is `Checker::linked_type`.
    pub struct TypeNodeLinks: (16) {
        outer_type_parameters, set_outer_type_parameters: List<TypeId> = 8; // Outer type parameters of anonymous object type. Nil until computed.
        /// PORT: not in Go. See `Checker::flow_steps`.
        flow_steps, set_flow_steps: List<Node> = 12;
    }

    // Go: checker/types.go:463 ComputedNameNodeLinks
    pub struct ComputedNameNodeLinks: (12) {
        has_name, set_has_name: Tristate = 5; // If the node has a computable name
        name, set_name: Name = 8; // Resolved name associated with the type of the node
    }

    // Links for assertion expressions

    // Go: checker/types.go:476 AssertionLinks
    pub struct AssertionLinks: (12) {
        expr_type, set_expr_type: TypeId = 8; // Assertion expression type
    }

    // Signature specific links

    // Go: checker/types.go:498 SignatureLinks
    // PORT: Go `resolvedSignature` is `Checker::linked_signature`.
    pub struct SignatureLinks: (16) {
        effects_signature, set_effects_signature: SignatureId = 8; // Signature with possible control flow effects
        decorator_signature, set_decorator_signature: SignatureId = 12; // Signature for decorator as if invoked by the runtime
    }

    /// The place of `EnumMemberLinks` in its list (`links.rs`).
    pub struct EnumMemberPlace: (12) {
        place, set_place: u32 = 8;
    }

    /// The place of `SourceFileLinks` in its list (`links.rs`).
    pub struct SourceFilePlace: (12) {
        place, set_place: u32 = 8;
    }
}

/// One ancestor in the `getConditionalFlowTypeOfType` parent walk where a
/// branch of the loop body can add a constraint. Only the tests on the
/// type are left for each call.
#[derive(Clone, Copy, Debug)]
pub enum FlowStep {
    /// The walk comes up from the true type of this `ConditionalType` node.
    /// `covariant` is the walk variance at this step.
    Conditional { parent: Node, covariant: bool },
    /// The walk comes up from the type of this `MappedType` node, which has
    /// no name type.
    Mapped { parent: Node },
}

// Links for enum members

// Go: checker/types.go:470 EnumMemberLinks
#[derive(Clone, Default)]
pub struct EnumMemberLinks {
    pub value: EvaluatorResult, // Constant value of enum member
}

// SourceFile links

// Go: checker/types.go:482 SourceFileLinks
#[derive(Clone, Debug, Default)]
pub struct SourceFileLinks {
    pub type_checked: bool,
    pub unused_checked: bool,
    /// Effect-TS/tsgo: the Effect rules ran on this file (see `check_source_file`).
    pub effect_checked: bool,
    // Go: checker/emitresolver.go:30 DeclarationFileLinks
    /// PORT: Go has a store of its own for this one.
    pub aliases_marked: bool, // if file has had alias visibility marked
    pub external_helpers_module: SymbolId,
    pub requested_external_emit_helpers: ExternalEmitHelpers,
    pub deferred_nodes: IndexSet<Node>,
    pub identifier_check_nodes: Vec<Node>,
    pub local_jsx_namespace: String,
    pub local_jsx_fragment_namespace: String,
    pub local_jsx_factory: Node,
    pub local_jsx_fragment_factory: Node,
    pub jsx_fragment_type: TypeId,
}

// Go: checker/types.go:593 typeFlagNames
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
// Go: checker/types.go:629 FormatTypeFlags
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
// Go: checker/types.go:643 TypeFlags.String
impl std::fmt::Display for TypeFlags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_type_flags(*self).join("|"))
    }
}

// Go: checker/types.go:647 VarianceFlags.String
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

// PORT: Go `TypeComparer` is a func value stored in checker fields and
// inference contexts, so it is an `Rc<dyn Fn>` that gets the checker first.
// Go: checker/types.go:1727 TypeComparer
pub type TypeComparer = Rc<dyn Fn(&mut Checker, TypeId, TypeId, bool) -> Ternary>;

// Go: checker/types.go:1729 LanguageFeatureMinimumTargetMap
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
// Go: checker/types.go:1752 LanguageFeatureMinimumTarget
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

// PORT: no Go counterpart. Go allocates each `Type` and `TypeMapper` on its
// own; the port keeps them in index arenas. A plain `Vec` arena doubles and
// copies every entry when it grows, and keeps up to half its capacity unused.
// `ChunkedArena` stores entries in chunks of `ARENA_CHUNK_LEN`, so growing it
// never moves an entry of a later chunk. Index 0 is the nil dummy, like the
// other arenas.
//
// PERF (rss2): the first chunk starts at `ARENA_FIRST_CAPACITY` entries. It
// doubles up to `ARENA_CHUNK_STEP` entries, then grows in steps of as many
// until it is full. A first chunk made at full size was mostly allocated but
// never written in a small program (query: about 5,300 of 8,192 `Type` slots
// in each checker), and jemalloc gives the heap huge pages, which make such
// memory resident. Later chunks are made at full size: a program that fills
// the first chunk is large, and growing each chunk too cost about 1.5% of
// check time on hono, zod and effect (rss2 grid: copies and page faults).
pub struct ChunkedArena<T> {
    chunks: Vec<Vec<T>>,
    len: usize,
}

// PERF: 8,192 entries a chunk. Every `ty(t)` reads the chunk table before the
// entry, so a smaller table stays in L1 more (elysia: 720 chunks, 17 KB, was
// 1,440). One chunk of each element type stays under 2 MiB, so a small project
// does not get a 2 MiB huge page for each arena. `Type` is 128 bytes, so 13 is
// the largest shift under that limit.
const ARENA_CHUNK_SHIFT: usize = 13;
const ARENA_CHUNK_LEN: usize = 1 << ARENA_CHUNK_SHIFT;
const ARENA_CHUNK_MASK: usize = ARENA_CHUNK_LEN - 1;
/// Each step of the first chunk after it has this many entries adds as many.
const ARENA_CHUNK_STEP: usize = ARENA_CHUNK_LEN / 4;
/// The room of the first chunk when the arena is made.
const ARENA_FIRST_CAPACITY: usize = 64;

impl<T> ChunkedArena<T> {
    /// Creates an arena that holds only `nil`, the dummy entry at index 0.
    pub fn with_nil(nil: T) -> Self {
        let mut arena = ChunkedArena {
            chunks: vec![Vec::with_capacity(ARENA_FIRST_CAPACITY)],
            len: 1,
        };
        arena.chunks[0].push(nil);
        arena
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    // PERF: always inlined, so the caller builds `value` straight in its
    // chunk slot. Out of line, the caller wrote the value to the stack with
    // small stores and this function read it back at once with 16-byte
    // loads (a store forwarding stall), or copied a `Type` with `memmove`.
    // The rare new-chunk path stays out of line.
    #[inline(always)]
    pub fn push(&mut self, value: T) {
        self.push_with(move || value);
    }

    /// Pushes the value `make` returns. `make` runs after the chunk slot is
    /// ready, so a large value (a `Type`) is built straight in its slot.
    ///
    /// PERF: with `push(make())` the value is built first, and the grow
    /// branch of `Vec::push` then sits between building and storing, so the
    /// value goes to the stack and is copied with `memcpy`. Here the room
    /// tests come first. The second one never fails: a full first chunk gets
    /// its next step (`grow_chunk`), a later chunk is made with room for
    /// `ARENA_CHUNK_LEN` entries, and the entry after a full chunk gets a new
    /// chunk. When `make` makes no call, LLVM knows the chunk did not change
    /// after the second test and drops the grow branch of the `Vec::push`
    /// below. When the first test fails (no step), the second one is known to
    /// fail too, so the hot path makes one test, as before.
    #[inline(always)]
    pub fn push_with(&mut self, make: impl FnOnce() -> T) {
        if self.len & ARENA_CHUNK_MASK == 0 {
            self.add_chunk();
        }
        let chunk = self.chunks.last_mut().expect("arena chunk");
        if chunk.len() == chunk.capacity() {
            grow_chunk(chunk);
        }
        if chunk.len() == chunk.capacity() {
            arena_chunk_full();
        }
        chunk.push(make());
        self.len += 1;
    }

    /// Adds the empty chunk for the next `ARENA_CHUNK_LEN` entries.
    #[cold]
    #[inline(never)]
    fn add_chunk(&mut self) {
        self.chunks.push(Vec::with_capacity(ARENA_CHUNK_LEN));
    }
}

/// Gives the full first chunk room for its next `ARENA_CHUNK_STEP` entries,
/// or doubles it while it is smaller than that. Later chunks are made full
/// size and never get here.
#[cold]
#[inline(never)]
fn grow_chunk<T>(chunk: &mut Vec<T>) {
    chunk.reserve_exact(chunk.len().min(ARENA_CHUNK_STEP));
}

/// The last arena chunk has no room after `grow_chunk`. `push_with` never
/// gets here.
#[cold]
#[inline(never)]
fn arena_chunk_full() -> ! {
    panic!("arena chunk is full")
}

impl<T> std::ops::Index<usize> for ChunkedArena<T> {
    type Output = T;

    #[inline]
    fn index(&self, i: usize) -> &T {
        &self.chunks[i >> ARENA_CHUNK_SHIFT][i & ARENA_CHUNK_MASK]
    }
}

impl<T> std::ops::IndexMut<usize> for ChunkedArena<T> {
    #[inline]
    fn index_mut(&mut self, i: usize) -> &mut T {
        &mut self.chunks[i >> ARENA_CHUNK_SHIFT][i & ARENA_CHUNK_MASK]
    }
}
