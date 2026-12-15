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
use goport_cell::list::List;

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

// Links for referenced symbols

// Go: checker/types.go:177 SymbolReferenceLinks
#[derive(Clone, Debug, Default)]
pub struct SymbolReferenceLinks {
    pub reference_kinds: SymbolFlags, // Flags for the meanings of the symbol that were referenced
}

// Links for value symbols

// Go: checker/types.go:183 ValueSymbolLinks
// PORT: Go's write, name and containing types sit in a cold record
// (`valueSymbolExtra`, ts#64797); here they stay in the record.
#[derive(Clone, Debug, Default)]
pub struct ValueSymbolLinks {
    pub resolved_type: TypeId, // Type of value symbol
    pub write_type: TypeId,
    pub target: SymbolId,
    pub mapper: MapperId,
    pub name_type: TypeId,
    pub containing_type: TypeId, // Mapped type for mapped type property, containing union or intersection type for synthetic property
    /// PORT: memo, no Go counterpart. The declaration test of Go
    /// `getTypeOfParameter` (initializer or question token on
    /// `value_declaration`), set on the first call for this symbol. It fits
    /// in the padding after the type ids.
    pub optional_parameter: Tristate,
    /// PORT: no Go counterpart. The symbol has its id: a read of
    /// `ValueSymbolLinkStore` gave it (Go keys the store by the symbol's
    /// id), so later reads skip the id call. It fits in the padding too.
    pub has_id: bool,
}

// The memo bytes must not grow the record.
const _: () = assert!(std::mem::size_of::<ValueSymbolLinks>() == 28);

// Additional links for mapped symbols

// Go: checker/types.go:249 MappedSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct MappedSymbolLinks {
    pub key_type: TypeId,           // Key type for mapped type member
    pub synthetic_origin: SymbolId, // For a property on a mapped or spread type, points back to the original property
}

// Additional links for deferred type symbols

// Go: checker/types.go:256 DeferredSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct DeferredSymbolLinks {
    pub parent: TypeId,            // Source union/intersection of a deferred type
    pub constituents: Vec<TypeId>, // Calculated list of constituents for a deferred type
    pub write_constituents: Vec<TypeId>, // Constituents of a deferred `writeType`
}

// Links for alias symbols

// Go: checker/types.go:264 AliasSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct AliasSymbolLinks {
    pub immediate_target: SymbolId, // Immediate target of an alias. May be another alias. Do not access directly, use `checker.getImmediateAliasedSymbol` instead.
    pub alias_target: SymbolId,     // Resolved (non-alias) target of an alias
    pub referenced: bool, // True if alias symbol has been referenced as a value that can be emitted
    pub type_only_declaration: Node, // First resolved alias declaration that makes the symbol only usable in type constructs
}

// Links for module symbols

// Go: checker/types.go:273 ModuleSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct ModuleSymbolLinks {
    pub resolved_exports: SymbolTable, // Resolved exports of module or combined early- and late-bound static members of a class.
    // PORT: Go nil map is an empty map here. Go only reads it with lookups.
    pub type_only_export_star_map: FxHashMap<String, Node>, // Set on a module symbol when some of its exports were resolved through a 'export type * from "mod"' declaration
    pub exports_checked: bool,
}

// Go: checker/types.go:279 ReverseMappedSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct ReverseMappedSymbolLinks {
    pub property_type: TypeId,
    pub mapped_type: TypeId,     // References a mapped type
    pub constraint_type: TypeId, // References an index type
}

// Links for late-bound symbols

// Go: checker/types.go:287 LateBoundLinks
#[derive(Clone, Debug, Default)]
pub struct LateBoundLinks {
    pub late_symbol: SymbolId,
}

// Links for export type symbols

// Go: checker/types.go:293 ExportTypeLinks
#[derive(Clone, Debug, Default)]
pub struct ExportTypeLinks {
    pub target: SymbolId,         // Target symbol
    pub originating_import: Node, // Import declaration which produced the symbol, present if the symbol is marked as uncallable but had call signatures in `resolveESModuleSymbol`
}

// Links for type aliases

// Go: checker/types.go:300 TypeAliasLinks
#[derive(Clone, Default)]
pub struct TypeAliasLinks {
    pub declared_type: TypeId,
    pub type_parameters: Vec<TypeId>, // Type parameters of type alias (undefined if non-generic)
    // PORT: Go nil map (non-generic alias) is `None`.
    pub instantiations: Option<InstantiationMap>, // Instantiations of generic type alias (undefined if non-generic)
    pub is_constructor_declared_property: bool,
}

// Links for declared types (type parameters, class types, interface types, enums)

// Go: checker/types.go:309 DeclaredTypeLinks
#[derive(Clone, Debug, Default)]
pub struct DeclaredTypeLinks {
    pub declared_type: TypeId,
    pub interface_checked: bool,
    pub index_signatures_checked: bool,
    pub type_parameters_checked: bool,
    pub enum_checked: bool,
}

// Links for switch clauses

// Go: checker/types.go:319 ExhaustiveState
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExhaustiveState(pub u8);

#[allow(non_upper_case_globals)]
impl ExhaustiveState {
    pub const UNKNOWN: Self = Self(0); // Exhaustive state not computed
    pub const COMPUTING: Self = Self(1); // Exhaustive state computation in progress
    pub const FALSE: Self = Self(2); // Switch statement is not exhaustive
    pub const TRUE: Self = Self(3); // Switch statement is exhaustive
}

// Go: checker/types.go:328 SwitchStatementLinks
#[derive(Clone, Debug, Default)]
pub struct SwitchStatementLinks {
    pub exhaustive_state: ExhaustiveState, // Switch statement exhaustiveness
    pub switch_types_computed: bool,
    pub witnesses_computed: bool,
    pub switch_types: Vec<TypeId>,
    pub witnesses: Vec<String>,
}

// Go: checker/types.go:336 ArrayLiteralLinks
#[derive(Clone, Debug, Default)]
pub struct ArrayLiteralLinks {
    pub indices_computed: bool,
    pub first_spread_index: i32, // Index of first spread expression (or -1 if none)
    pub last_spread_index: i32,  // Index of last spread expression (or -1 if none)
}

// Links for late-binding containers

// Go: checker/types.go:351 MembersAndExportsLinks
/// Indexed by `MembersOrExportsResolutionKind` (`links[kind.0 as usize]`).
pub type MembersAndExportsLinks = [SymbolTable; 2];

// Links for synthetic spread properties

// Go: checker/types.go:355 SpreadLinks
#[derive(Clone, Debug, Default)]
pub struct SpreadLinks {
    pub left_spread: SymbolId,  // Left source for synthetic spread property
    pub right_spread: SymbolId, // Right source for synthetic spread property
}

// Links for variances of type aliases and interface types

// Go: checker/types.go:362 VarianceLinks
#[derive(Clone, Debug, Default)]
pub struct VarianceLinks {
    pub variances: List<VarianceFlags>,
}

// Go: checker/types.go:380 MarkedAssignmentSymbolLinks
#[derive(Clone, Debug, Default)]
pub struct MarkedAssignmentSymbolLinks {
    pub last_assignment_pos: i32,
    pub has_definite_assignment: bool, // Symbol is definitely assigned somewhere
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

// Common links

// Go: checker/types.go:430 NodeLinks
#[derive(Clone, Default)]
pub struct NodeLinks {
    pub flags: NodeCheckFlags, // Set of flags specific to Node
    pub declaration_requires_scope_change: Tristate, // Set by `useOuterVariableScopeInParameter` in checker when downlevel emit would change the name resolution scope inside of a parameter.
    pub has_reported_statement_in_ambient_context: bool, // Cache boolean if we report statements in ambient context
}

// Go: checker/types.go:436 SymbolNodeLinks
#[derive(Clone, Debug, Default)]
pub struct SymbolNodeLinks {
    pub resolved_symbol: SymbolId, // Resolved symbol associated with node
}

// Go: checker/types.go:440 TypeNodeLinks
#[derive(Clone, Debug, Default)]
pub struct TypeNodeLinks {
    pub resolved_type: TypeId, // Resolved type associated with node
    pub outer_type_parameters: Option<List<TypeId>>, // Outer type parameters of anonymous object type. None until computed, like Go nil.
    /// PERF: memo of the `getConditionalFlowTypeOfType` parent walk from this
    /// node (AST facts only, see `Checker::get_conditional_flow_type_of_type`).
    /// False until `flow_steps` is computed.
    pub flow_steps_known: bool,
    /// The flow steps of the walk, in walk order. None is no step, so the
    /// memo of most nodes does not allocate.
    pub flow_steps: Option<Rc<[FlowStep]>>,
}

// Go: checker/types.go:463 ComputedNameNodeLinks
#[derive(Clone, Debug, Default)]
pub struct ComputedNameNodeLinks {
    pub has_name: Option<bool>, // If the node has a computable name. Go `*bool`; nil is `None`.
    pub name: String,           // Resolved name associated with the type of the node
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

// Links for assertion expressions

// Go: checker/types.go:476 AssertionLinks
#[derive(Clone, Debug, Default)]
pub struct AssertionLinks {
    pub expr_type: TypeId, // Assertion expression type
}

// SourceFile links

// Go: checker/types.go:482 SourceFileLinks
#[derive(Clone, Debug, Default)]
pub struct SourceFileLinks {
    pub type_checked: bool,
    pub unused_checked: bool,
    /// Effect-TS/tsgo: the Effect rules ran on this file (see `check_source_file`).
    pub effect_checked: bool,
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

// Signature specific links

// Go: checker/types.go:498 SignatureLinks
#[derive(Clone, Debug, Default)]
pub struct SignatureLinks {
    pub resolved_signature: SignatureId, // Cached signature of signature node or call expression
    pub effects_signature: SignatureId,  // Signature with possible control flow effects
    pub decorator_signature: SignatureId, // Signature for decorator as if invoked by the runtime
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
const ARENA_CHUNK_MAX_BYTES: usize = 2 << 20;
/// Each step of the first chunk after it has this many entries adds as many.
const ARENA_CHUNK_STEP: usize = ARENA_CHUNK_LEN / 4;
/// The room of the first chunk when the arena is made.
const ARENA_FIRST_CAPACITY: usize = 64;
const _: () = assert!(std::mem::size_of::<Type>() * ARENA_CHUNK_LEN < ARENA_CHUNK_MAX_BYTES);
const _: () = assert!(std::mem::size_of::<TypeMapper>() * ARENA_CHUNK_LEN < ARENA_CHUNK_MAX_BYTES);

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

#[cfg(test)]
mod member_mask_tests {
    use super::*;

    /// memberflags1: the member mask of a union or intersection is on the
    /// first cache line of `Type`, with the flags, so `maybe_type_of_kind`
    /// reads one line.
    #[test]
    fn member_mask_is_on_the_first_line() {
        for data in [
            TypeData::Union(ArenaBox::new(UnionType::default()), TypeFlags::STRING),
            TypeData::Intersection(
                ArenaBox::new(IntersectionType::default()),
                TypeFlags::STRING,
            ),
        ] {
            let ty = Type {
                data,
                ..Type::default()
            };
            let base = &ty as *const Type as usize;
            let mask = match &ty.data {
                TypeData::Union(_, mask) | TypeData::Intersection(_, mask) => {
                    mask as *const TypeFlags as usize
                }
                _ => unreachable!(),
            };
            let offset = mask - base;
            assert!(
                offset + std::mem::size_of::<TypeFlags>() <= 64,
                "offset {offset}"
            );
            assert_eq!(ty.member_mask(), Some(TypeFlags::STRING));
        }
    }
}
