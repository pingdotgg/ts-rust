//! Port of `checker/checker.go` lines 1-1115: checker-wide key and state
//! types, `Checker` itself, and `NewChecker` as `Checker::new`.
//!
//! PORT: Go consts in this range (`CheckMode`, `TypeSystemPropertyName`,
//! `WideningKind`, `CachedTypeKind`, `InferenceFlags`, `InferencePriority`,
//! `DeclarationMeaning`, `DeclarationSpaces`, `IntrinsicTypeKind`,
//! `MappedTypeModifiers`, `MappedTypeNameTypeKind`, `ReferenceHint`,
//! `TypeFacts`, `IterationUse`, `IterationTypeKind`) are generated in
//! `crate::flags` and are not repeated here.

use crate::checker::costs::ForMemo;
use crate::checker::job_order::JobOrder;
use crate::checker::member_layout::{MemberLayouts, ResolvingObjectType};
use crate::checker::shared_rules::{RulesOfMode, SharedRules, Unsettled};
use crate::checker::tables::ObjectIds;
use crate::checker::worker::{Start, Tables};
use crate::diagnostics::Message;
use crate::gostd::Context;
use crate::jsnum::{Number, PseudoBigInt};
use crate::prelude::*;
use crate::switch::OfThreads;
use goport_cell::heap::Bump;
use goport_cell::list::List;
use goport_cell::map::HMap;
use goport_cell::once::{LazyLock, OnceLock};
use goport_cell::shared::PairMap;
use goport_cell::store_only::StoreOnly;
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

// Go: checker/checker.go:54 TypeSystemEntity
// PORT: Go `TypeSystemEntity any`. The Go callers of `pushTypeResolution`
// pass a declaration node, a symbol, a type or a signature, so the Rust type
// is an enum over those four handles. Go compares targets with `==` on the
// interface value, which is handle equality here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TypeSystemEntity {
    Node(Node),
    Symbol(SymbolId),
    Type(TypeId),
    Signature(SignatureId),
}

impl From<Node> for TypeSystemEntity {
    fn from(node: Node) -> Self {
        TypeSystemEntity::Node(node)
    }
}

impl From<SymbolId> for TypeSystemEntity {
    fn from(symbol: SymbolId) -> Self {
        TypeSystemEntity::Symbol(symbol)
    }
}

impl From<TypeId> for TypeSystemEntity {
    fn from(t: TypeId) -> Self {
        TypeSystemEntity::Type(t)
    }
}

impl From<SignatureId> for TypeSystemEntity {
    fn from(sig: SignatureId) -> Self {
        TypeSystemEntity::Signature(sig)
    }
}

// Go: checker/checker.go:71 TypeResolution
#[derive(Clone, Copy, Debug)]
pub struct TypeResolution {
    pub time: Time,
    pub target: TypeSystemEntity,
    pub property_name: TypeSystemPropertyName,
    pub result: bool,
}

impl TypeResolution {
    pub(super) fn is_of_base_constraint(&self) -> bool {
        self.property_name == TypeSystemPropertyName::RESOLVED_BASE_CONSTRAINT
    }
}

/// `Checker::resolution_mark`: how many entries `type_resolutions` and
/// `FileJob::asked_exports` have.
#[derive(Clone, Copy)]
pub(super) struct ResolutionMark {
    pub entries: usize,
    pub exports: usize,
}

// ContextualInfo

// Go: checker/checker.go:79 ContextualInfo
#[derive(Clone, Copy, Debug, Default)]
pub struct ContextualInfo {
    pub time: Time,
    /// `Checker::low` of the answers that a cached entry has.
    pub low: Time,
    pub node: Node,
    pub t: TypeId,
    pub is_cache: bool,
    /// PERF, not in Go: the answers of a cached entry that can be given
    /// again (see `Checker::effects`) while `lazy::changes` is `changes`.
    /// `is_settled` is true when `t` is one.
    pub changes: u64,
    pub is_settled: bool,
    pub is_const_context: Option<bool>,
    pub apparent_type: TypeId,
}

// InferenceContextInfo

// Go: checker/checker.go:87 InferenceContextInfo
#[derive(Clone, Copy, Debug, Default)]
pub struct InferenceContextInfo {
    pub time: Time,
    pub node: Node,
    pub context: InferenceContextId,
}

// EnumLiteralKey

// Go: checker/checker.go:105 EnumLiteralKey
// PORT: Go `value any` holds a `LiteralValue`. `LiteralValue` is not `Hash`
// (it holds `f64`), so the key stores `LiteralValueKey`, which compares like
// Go interface `==` (numbers as floats, -0 == +0). Build it with
// `LiteralValueKey::from(&value)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EnumLiteralKey {
    pub enum_symbol: SymbolId,
    pub value: LiteralValueKey,
}

// PORT: hashable form of `LiteralValue` for Go map keys of type `any`.
// NaN cannot match in Go; Go callers keep NaN out of these keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LiteralValueKey {
    String(Name),
    Number(NumberKey),
    Bool(bool),
    PseudoBigInt(PseudoBigIntKey),
}

impl From<&LiteralValue> for LiteralValueKey {
    fn from(v: &LiteralValue) -> Self {
        match v {
            LiteralValue::String(s) => LiteralValueKey::String(*s),
            LiteralValue::Number(n) => LiteralValueKey::Number(NumberKey::from(Number(n.0))),
            LiteralValue::Bool(b) => LiteralValueKey::Bool(*b),
            LiteralValue::PseudoBigInt(p) => {
                LiteralValueKey::PseudoBigInt(PseudoBigIntKey::from(p))
            }
        }
    }
}

// EnumRelationKey

// Go: checker/checker.go:112 EnumRelationKey
// PORT: Go `ast.SymbolId` values are symbol handles here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EnumRelationKey {
    pub source_id: SymbolId,
    pub target_id: SymbolId,
}

// CachedTypeKey

// Go: checker/checker.go:151 CachedTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CachedTypeKey {
    pub kind: CachedTypeKind,
    pub type_id: TypeId,
}

impl FlatKey for CachedTypeKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        mix(u64::from(self.kind.0 as u32) << 32 | u64::from(self.type_id.bits()))
    }
}

// NarrowedTypeKey

// Go: checker/checker.go:158 NarrowedTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NarrowedTypeKey {
    pub t: TypeId,
    pub candidate: TypeId,
    pub assume_true: bool,
    pub check_derived: bool,
}

// UnionOfUnionKey

// Go: checker/checker.go:167 UnionOfUnionKey
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnionOfUnionKey {
    pub id1: TypeId,
    pub id2: TypeId,
    pub r: UnionReduction,
    pub a: CacheHashKey,
}

// CachedSignatureKey

// Go: checker/checker.go:176 CachedSignatureKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CachedSignatureKey {
    pub sig: SignatureId,
    /// Type list key or one of the special keys below
    pub key: CacheHashKey,
}

impl FlatKey for CachedSignatureKey {
    #[inline]
    fn flat_hash(&self) -> u64 {
        mix(self.key.lo ^ u64::from(self.sig.bits()))
    }
}

// Go: checker/checker.go:182 SignatureKeyErased
pub const SIGNATURE_KEY_ERASED: CacheHashKey = CacheHashKey::special(b'-');
// Go: checker/checker.go:183 SignatureKeyBase
pub const SIGNATURE_KEY_BASE: CacheHashKey = CacheHashKey::special(b'#');
// Go: checker/checker.go:184 SignatureKeyInner
pub const SIGNATURE_KEY_INNER: CacheHashKey = CacheHashKey::special(b'<');
// Go: checker/checker.go:185 SignatureKeyOuter
pub const SIGNATURE_KEY_OUTER: CacheHashKey = CacheHashKey::special(b'>');

// StringMappingKey

// Go: checker/checker.go:190 StringMappingKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StringMappingKey {
    pub s: SymbolId,
    pub t: TypeId,
}

// AssignmentReducedKey

// Go: checker/checker.go:197 AssignmentReducedKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AssignmentReducedKey {
    pub id1: TypeId,
    pub id2: TypeId,
}

// DiscriminatedContextualTypeKey

// Go: checker/checker.go:204 DiscriminatedContextualTypeKey
// PORT: Go `ast.NodeId` is the node handle here (a `Node` is unique per
// node, like a Go node id).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DiscriminatedContextualTypeKey {
    pub node_id: Node,
    pub type_id: TypeId,
}

// InstantiationExpressionKey

// Go: checker/checker.go:211 InstantiationExpressionKey
// PORT: Go `ast.NodeId` is the node handle here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InstantiationExpressionKey {
    pub node_id: Node,
    pub type_id: TypeId,
}

// SubstitutionTypeKey

// Go: checker/checker.go:218 SubstitutionTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SubstitutionTypeKey {
    pub base_id: TypeId,
    pub constraint_id: TypeId,
}

// ReverseMappedTypeKey

// Go: checker/checker.go:225 ReverseMappedTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReverseMappedTypeKey {
    pub source_id: TypeId,
    pub target_id: TypeId,
    pub constraint_id: TypeId,
}

// IterationTypesKey

// Go: checker/checker.go:233 IterationTypesKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IterationTypesKey {
    pub type_id: TypeId,
    pub use_: IterationUse,
}

// PropertiesTypesKey

// Go: checker/checker.go:240 PropertiesTypesKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PropertiesTypesKey {
    pub type_id: TypeId,
    pub include: TypeFlags,
    pub include_origin: bool,
}

// FlowLoopKey

// Go: checker/checker.go:256 FlowLoopKey
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FlowLoopKey {
    pub flow_node: FlowNodeId,
    pub ref_key: CacheHashKey,
}

// Go: checker/checker.go:261 FlowLoopInfo
#[derive(Clone)]
pub struct FlowLoopInfo {
    pub time: Time,
    pub key: FlowLoopKey,
    pub types: Vec<TypeId>,
    /// PORT: not in Go. A walk has read `types`.
    pub is_read: std::cell::Cell<bool>,
}

// Go: checker/checker.go:365 intrinsicTypeKinds
// PORT: Go package map var; read with `INTRINSIC_TYPE_KINDS.get(name)`.
pub static INTRINSIC_TYPE_KINDS: LazyLock<FxHashMap<&'static str, IntrinsicTypeKind>> =
    LazyLock::new(|| {
        let mut m = FxHashMap::default();
        m.insert("Uppercase", IntrinsicTypeKind::UPPERCASE);
        m.insert("Lowercase", IntrinsicTypeKind::LOWERCASE);
        m.insert("Capitalize", IntrinsicTypeKind::CAPITALIZE);
        m.insert("Uncapitalize", IntrinsicTypeKind::UNCAPITALIZE);
        m.insert("NoInfer", IntrinsicTypeKind::NO_INFER);
        m
    });

// Go: checker/checker.go:512 IterationTypes
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IterationTypes {
    pub yield_type: TypeId,
    pub return_type: TypeId,
    pub next_type: TypeId,
}

// Go: checker/checker.go:542 WideningContext
// PORT: Go `*WideningContext` links become `Rc<RefCell<WideningContext>>`;
// a nil parent is `None`.
#[derive(Clone, Default)]
pub struct WideningContext {
    /// Parent context
    // PORT: weak, so a parent and its `child_contexts` do not form an `Rc`
    // cycle that leaks (Go's GC frees them). A child is only used while its
    // parent is alive: the widening recursion holds the parent.
    pub parent: Option<std::rc::Weak<RefCell<WideningContext>>>,
    /// Name of property in parent
    pub property_name: String,
    /// Types of siblings
    pub siblings: Option<Rc<[TypeId]>>,
    /// Properties occurring in sibling object literals
    pub resolved_properties: Option<Rc<[SymbolId]>>,
    pub child_contexts: FxHashMap<String, Rc<RefCell<WideningContext>>>,
    pub widened_types: FxHashMap<TypeId, TypeId>,
}

// Go: checker/checker.go:551 VarianceStackEntry
#[derive(Clone, Debug, Default)]
pub struct VarianceStackEntry {
    pub time: Time,
    pub symbol: SymbolId,
    pub type_parameters: Vec<TypeId>,
}

// Go: checker/checker.go:563 maxSerializationLevel
pub const MAX_SERIALIZATION_LEVEL: i32 = 2;

// PORT: Go `Program` and `Host` interfaces (checker.go:555-583) are not
// ported as types. The checker reads the installed program through
// `prog()` and the free functions in `program.rs`.

// PORT: Go `map[jsnum.Number]*Type` key. `crate::jsnum::Number` is not `Hash`.
// Go compares float map keys with `==`, so -0 and +0 are one key. NaN never
// matches in Go, which keeps its types apart (`nanType`,
// `enumNaNLiteralTypes`). Here each NaN is the same key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NumberKey(pub u64);

impl From<Number> for NumberKey {
    fn from(n: Number) -> Self {
        let v = match n.0 {
            0.0 => 0.0,
            v if v.is_nan() => f64::NAN,
            v => v,
        };
        NumberKey(v.to_bits())
    }
}

// PORT: Go `map[jsnum.PseudoBigInt]*Type` key. `crate::jsnum::PseudoBigInt` is
// not `Hash`. Go compares the struct fields, like this key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PseudoBigIntKey {
    pub negative: bool,
    pub base10_value: Name,
}

impl From<&PseudoBigInt> for PseudoBigIntKey {
    fn from(v: &PseudoBigInt) -> Self {
        PseudoBigIntKey {
            negative: v.negative,
            base10_value: Name::from(v.base10_value.as_str()),
        }
    }
}

// PORT: Go `symbolTableID` (symbolaccessibility.go:402) is used as a map key
// in a `Checker` field, so its Rust type name is fixed here. The owner of
// symbolaccessibility.go defines its constants and constructors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolTableID(pub u64);

/// The instantiation cache of one active mapper (an entry of Go
/// `activeTypeMappersCaches`, keyed by a `keyBuilder` hash).
// PERF: Go hashes a key with no alias from the type id and a 0 byte, a
// bijection of the id, so `plain` keys it by the type id itself. A key with
// an alias stays a hashed key in `aliased`. The maps are never iterated, so
// their layout cannot change any output.
#[derive(Default)]
pub struct ActiveMapperCache {
    pub plain: ClearMap<TypeId, TypeId>,
    pub aliased: ClearMap<CacheHashKey, TypeId>,
    /// The oldest unfinished state that a value depends on, or `ASKED`.
    pub low: Time,
    /// Until when the first of its values has asked for something (`asks.rs`), or
    /// `FINAL`.
    pub asked: Time,
    /// The type parameters that `plain` does not have, but Go's cache has:
    /// bit `i` is the place `i` of `MapperId::map_plain`.
    pub sources: u64,
}

impl ActiveMapperCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            low: FINAL,
            asked: FINAL,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plain.is_empty() && self.aliased.is_empty() && self.sources == 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.plain.clear();
        self.aliased.clear();
        (self.low, self.asked) = (FINAL, FINAL);
        self.sources = 0;
    }
}

impl FlatKey for TypeId {
    #[inline]
    fn flat_hash(&self) -> u64 {
        mix(u64::from(self.bits()))
    }
}

/// For `Checker::string_literal_types`.
impl FlatKey for Name {
    #[inline]
    fn flat_hash(&self) -> u64 {
        mix(u64::from(self.id()))
    }
}

/// The part of a checker that its start makes (`Checker::new`) and that
/// nothing changes later: options, special types, global types. All checkers
/// that share their types have the same one.
///
/// Not in Go. `Checker` gives these fields as its own (`Deref`), but only to
/// read them.
#[derive(Clone)]
pub struct Fixed {
    pub program: &'static GoProgram,
    pub compiler_options: &'static CompilerOptions,
    /// Not in Go: a file of the program is a JS file.
    pub has_js_files: bool,
    pub file_index_map: Arc<FileIndexMap>,
    pub language_version: ScriptTarget,
    pub module_kind: ModuleKind,
    pub module_resolution_kind: ModuleResolutionKind,
    pub legacy_decorators: bool,
    pub emit_standard_class_fields: bool,
    pub strict_null_checks: bool,
    pub strict_function_types: bool,
    pub strict_bind_call_apply: bool,
    pub strict_property_initialization: bool,
    pub strict_builtin_iterator_return: bool,
    pub no_implicit_any: bool,
    pub no_implicit_this: bool,
    pub use_unknown_in_catch_variables: bool,
    pub exact_optional_property_types: bool,
    pub can_collect_symbol_alias_accessibility_data: bool,
    pub array_variances: List<VarianceFlags>,
    pub globals: SymbolTable,
    /// For the literal types of private names (`get_literal_type_of_name`).
    pub private_numbers: Arc<OnceLock<PrivateNumbers>>,
    pub undefined_symbol: SymbolId,
    pub arguments_symbol: SymbolId,
    pub require_symbol: SymbolId,
    pub unknown_symbol: SymbolId,
    pub global_this_symbol: SymbolId,
    /// PORT: port-only. Set at the end of `initialize_checker`. After that,
    /// nothing adds names to the globals table or removes them.
    pub globals_complete: bool,
    pub any_type: TypeId,
    pub auto_type: TypeId,
    pub wildcard_type: TypeId,
    pub blocked_string_type: TypeId,
    pub error_type: TypeId,
    pub unresolved_type: TypeId,
    pub non_inferrable_any_type: TypeId,
    pub intrinsic_marker_type: TypeId,
    pub unknown_type: TypeId,
    pub undefined_type: TypeId,
    pub undefined_widening_type: TypeId,
    pub missing_type: TypeId,
    pub undefined_or_missing_type: TypeId,
    pub optional_type: TypeId,
    pub null_type: TypeId,
    pub null_widening_type: TypeId,
    pub string_type: TypeId,
    pub number_type: TypeId,
    pub bigint_type: TypeId,
    pub regular_false_type: TypeId,
    pub false_type: TypeId,
    pub regular_true_type: TypeId,
    pub true_type: TypeId,
    pub boolean_type: TypeId,
    pub es_symbol_type: TypeId,
    pub void_type: TypeId,
    pub never_type: TypeId,
    pub silent_never_type: TypeId,
    pub implicit_never_type: TypeId,
    pub unreachable_never_type: TypeId,
    pub non_primitive_type: TypeId,
    pub string_or_number_type: TypeId,
    pub string_number_symbol_type: TypeId,
    pub number_or_big_int_type: TypeId,
    pub template_constraint_type: TypeId,
    pub numeric_string_type: TypeId,
    pub unique_literal_type: TypeId,
    pub unique_literal_mapper: MapperId,
    pub report_unreliable_mapper: MapperId,
    pub report_unmeasurable_mapper: MapperId,
    pub restrictive_mapper: MapperId,
    pub permissive_mapper: MapperId,
    pub empty_object_type: TypeId,
    pub empty_jsx_object_type: TypeId,
    pub empty_fresh_jsx_object_type: TypeId,
    pub empty_type_literal_type: TypeId,
    pub unknown_empty_object_type: TypeId,
    pub unknown_union_type: TypeId,
    pub empty_generic_type: TypeId,
    pub any_function_type: TypeId,
    pub no_constraint_type: TypeId,
    pub circular_constraint_type: TypeId,
    pub resolving_default_type: TypeId,
    pub marker_super_type: TypeId,
    pub marker_sub_type: TypeId,
    pub marker_other_type: TypeId,
    pub marker_super_type_for_check: TypeId,
    pub marker_sub_type_for_check: TypeId,
    pub no_type_predicate: TypePredicateId,
    pub any_signature: SignatureId,
    pub unknown_signature: SignatureId,
    pub resolving_signature: SignatureId,
    pub silent_never_signature: SignatureId,
    pub enum_number_index_info: IndexInfoId,
    pub any_base_type_index_info: IndexInfoId,
    pub pattern_ambient_modules: Arc<[PatternAmbientModule]>,
    /// PORT: the Go bytes (`go_string_bytes`) of the prefix and suffix of each
    /// `pattern_ambient_modules` entry, in the same order, so that a pattern
    /// test does not convert them again.
    pub pattern_ambient_module_go_bytes: Arc<[(Vec<u8>, Vec<u8>)]>,
    pub pattern_ambient_module_augmentations: SymbolTable,
    pub pattern_ambient_module_augmentation_targets: SymbolTable,
    pub global_object_type: TypeId,
    pub global_function_type: TypeId,
    pub global_callable_function_type: TypeId,
    pub global_newable_function_type: TypeId,
    pub global_array_type: TypeId,
    pub global_readonly_array_type: TypeId,
    pub global_string_type: TypeId,
    pub global_number_type: TypeId,
    pub global_boolean_type: TypeId,
    pub global_reg_exp_type: TypeId,
    pub global_this_type: TypeId,
    pub any_array_type: TypeId,
    pub auto_array_type: TypeId,
    pub any_readonly_array_type: TypeId,
    pub empty_string_type: TypeId,
    pub zero_type: TypeId,
    pub zero_big_int_type: TypeId,
    pub typeof_type: TypeId,
    /// See `Checker::is_fast`.
    fast: bool,
    /// What takes the place of answers that depend on time (`shared_rules`).
    pub shared_rules: RulesOfMode,
    /// nevfast1: `GOPORT_FAST_NEVER_ORDER=1` (`fast_never_order_from_env`).
    /// Not in Go. Set once at creation; on, `some_property_reduces_to_never`
    /// tests the names in the port's faster order.
    pub(crate) fast_never_order: bool,
    /// The number of the last type that the start made, 0 before its end.
    pub(crate) start_type_count: u32,
    /// PERF: the comparisons with a doubt, for all workers
    /// (`Checker::is_guess_useful`).
    pub(crate) doubts: Arc<PairMap>,
    /// The global types and symbols that are looked up later.
    pub(crate) lazy_globals: LazyGlobals,
}

impl std::ops::Deref for Checker {
    type Target = Fixed;
    #[inline(always)]
    fn deref(&self) -> &Fixed {
        &self.fixed
    }
}

impl Fixed {
    /// `store`: the checkers share one store of types.
    fn new(program: &'static GoProgram, has_js_files: bool, store: bool, is_fast: bool) -> Self {
        let compiler_options = &program.options;
        Self {
            program,
            compiler_options,
            has_js_files,
            file_index_map: Arc::new(FileIndexMap::new(&crate::program::source_files())),
            language_version: compiler_options.get_emit_script_target(),
            module_kind: compiler_options.get_emit_module_kind(),
            module_resolution_kind: compiler_options.get_module_resolution_kind(),
            legacy_decorators: compiler_options.experimental_decorators == Tristate::True,
            emit_standard_class_fields: compiler_options.get_emit_standard_class_fields(),
            strict_null_checks: compiler_options
                .get_strict_option_value(compiler_options.strict_null_checks),
            strict_function_types: compiler_options
                .get_strict_option_value(compiler_options.strict_function_types),
            strict_bind_call_apply: compiler_options
                .get_strict_option_value(compiler_options.strict_bind_call_apply),
            strict_property_initialization: compiler_options
                .get_strict_option_value(compiler_options.strict_property_initialization),
            strict_builtin_iterator_return: compiler_options
                .get_strict_option_value(compiler_options.strict_builtin_iterator_return),
            no_implicit_any: compiler_options
                .get_strict_option_value(compiler_options.no_implicit_any),
            no_implicit_this: compiler_options
                .get_strict_option_value(compiler_options.no_implicit_this),
            use_unknown_in_catch_variables: compiler_options
                .get_strict_option_value(compiler_options.use_unknown_in_catch_variables),
            exact_optional_property_types: compiler_options.exact_optional_property_types
                == Tristate::True,
            can_collect_symbol_alias_accessibility_data: compiler_options
                .verbatim_module_syntax
                .is_false_or_unknown(),
            array_variances: List::NIL,
            globals: SymbolTable::NIL,
            private_numbers: Arc::default(),
            undefined_symbol: SymbolId::NIL,
            arguments_symbol: SymbolId::NIL,
            require_symbol: SymbolId::NIL,
            unknown_symbol: SymbolId::NIL,
            global_this_symbol: SymbolId::NIL,
            globals_complete: false,
            any_type: TypeId::NIL,
            auto_type: TypeId::NIL,
            wildcard_type: TypeId::NIL,
            blocked_string_type: TypeId::NIL,
            error_type: TypeId::NIL,
            unresolved_type: TypeId::NIL,
            non_inferrable_any_type: TypeId::NIL,
            intrinsic_marker_type: TypeId::NIL,
            unknown_type: TypeId::NIL,
            undefined_type: TypeId::NIL,
            undefined_widening_type: TypeId::NIL,
            missing_type: TypeId::NIL,
            undefined_or_missing_type: TypeId::NIL,
            optional_type: TypeId::NIL,
            null_type: TypeId::NIL,
            null_widening_type: TypeId::NIL,
            string_type: TypeId::NIL,
            number_type: TypeId::NIL,
            bigint_type: TypeId::NIL,
            regular_false_type: TypeId::NIL,
            false_type: TypeId::NIL,
            regular_true_type: TypeId::NIL,
            true_type: TypeId::NIL,
            boolean_type: TypeId::NIL,
            es_symbol_type: TypeId::NIL,
            void_type: TypeId::NIL,
            never_type: TypeId::NIL,
            silent_never_type: TypeId::NIL,
            implicit_never_type: TypeId::NIL,
            unreachable_never_type: TypeId::NIL,
            non_primitive_type: TypeId::NIL,
            string_or_number_type: TypeId::NIL,
            string_number_symbol_type: TypeId::NIL,
            number_or_big_int_type: TypeId::NIL,
            template_constraint_type: TypeId::NIL,
            numeric_string_type: TypeId::NIL,
            unique_literal_type: TypeId::NIL,
            unique_literal_mapper: MapperId::NIL,
            report_unreliable_mapper: MapperId::NIL,
            report_unmeasurable_mapper: MapperId::NIL,
            restrictive_mapper: MapperId::NIL,
            permissive_mapper: MapperId::NIL,
            empty_object_type: TypeId::NIL,
            empty_jsx_object_type: TypeId::NIL,
            empty_fresh_jsx_object_type: TypeId::NIL,
            empty_type_literal_type: TypeId::NIL,
            unknown_empty_object_type: TypeId::NIL,
            unknown_union_type: TypeId::NIL,
            empty_generic_type: TypeId::NIL,
            any_function_type: TypeId::NIL,
            no_constraint_type: TypeId::NIL,
            circular_constraint_type: TypeId::NIL,
            resolving_default_type: TypeId::NIL,
            marker_super_type: TypeId::NIL,
            marker_sub_type: TypeId::NIL,
            marker_other_type: TypeId::NIL,
            marker_super_type_for_check: TypeId::NIL,
            marker_sub_type_for_check: TypeId::NIL,
            no_type_predicate: TypePredicateId::NIL,
            any_signature: SignatureId::NIL,
            unknown_signature: SignatureId::NIL,
            resolving_signature: SignatureId::NIL,
            silent_never_signature: SignatureId::NIL,
            enum_number_index_info: IndexInfoId::NIL,
            any_base_type_index_info: IndexInfoId::NIL,
            pattern_ambient_modules: Arc::default(),
            pattern_ambient_module_go_bytes: Arc::default(),
            pattern_ambient_module_augmentations: SymbolTable::NIL,
            pattern_ambient_module_augmentation_targets: SymbolTable::NIL,
            global_object_type: TypeId::NIL,
            global_function_type: TypeId::NIL,
            global_callable_function_type: TypeId::NIL,
            global_newable_function_type: TypeId::NIL,
            global_array_type: TypeId::NIL,
            global_readonly_array_type: TypeId::NIL,
            global_string_type: TypeId::NIL,
            global_number_type: TypeId::NIL,
            global_boolean_type: TypeId::NIL,
            global_reg_exp_type: TypeId::NIL,
            global_this_type: TypeId::NIL,
            any_array_type: TypeId::NIL,
            auto_array_type: TypeId::NIL,
            any_readonly_array_type: TypeId::NIL,
            empty_string_type: TypeId::NIL,
            zero_type: TypeId::NIL,
            zero_big_int_type: TypeId::NIL,
            typeof_type: TypeId::NIL,
            fast: is_fast,
            shared_rules: SharedRules::of_mode(program, is_fast),
            start_type_count: 0,
            doubts: Arc::new(if store {
                PairMap::shared()
            } else {
                PairMap::private()
            }),
            fast_never_order: crate::checker::checker_p24::fast_never_order_from_env(),
            lazy_globals: LazyGlobals::NIL,
        }
    }
}

// Checker

// Go: checker/checker.go:596 Checker
// PORT: Go fields keep their order and snake names. Differences:
// - `program Program` is `&'static GoProgram` (the installed `prog()`).
// - What does not change after `NewChecker` is in `Fixed`.
// - `symbolArena`, `signatureArena`, `indexInfoArena` are replaced by the
//   object heap of the checker (`heap`), see `checker/type_objects.rs`.
// - `regExpScanner` (Go scanner) and `mu` are out of scope (scanner object,
//   concurrency) and are not fields. The nil-able Go `ctx` is
//   `Option<Context>`. `tracer` is the last field (see `crate::tracing`).
//   `emitResolverLinks` (ts#64649) is in `links`. The
//   `emit_resolver` field is not in Go N' (ts#64649 removed `emitResolver`
//   and `emitResolverOnce`): it keeps the resolver of `get_emit_resolver`,
//   which the declarations symbol tracker and declaration diagnostics use
//   (see its note).
// - `sync.Once` fields become `bool` "done" flags.
// - `*T` pools and shared structs (`*Relation`, `*Relater`,
//   `*InferenceState`) are `Rc<RefCell<T>>`; nil-able ones are `Option`.
//   `*FlowState` is `&mut FlowState` on the walk's stack, with no free list
//   (see `FlowState`).
// - `ast.NodeId` map keys are `Node` handles.
pub struct Checker {
    pub id: u32,
    pub(crate) fixed: Fixed,
    /// The tables of the objects that are found by their content.
    pub(crate) tables: Tables,
    pub type_count: u32,
    pub symbol_count: u32,
    pub signature_count: u32,
    pub(super) type_ids: ObjectIds,
    pub(super) signature_ids: ObjectIds,
    pub(super) found_base_types: Vec<crate::checker::checker_p21::BaseTypesRun>,
    /// The calls of function expressions whose arguments give a parameter its
    /// type now, with the start of the computation. Their signature is
    /// `any_signature` as long as that takes.
    // PORT: Go sets `resolvedSignature`, but other threads can see that.
    pub(super) open_iifes: Vec<(Node, Time)>,
    pub total_instantiation_count: u32,
    /// The type aliases whose declared type was found again, and how many times
    /// (`Checker::alias_instantiation_key`).
    pub(super) aliases_found_again: FxHashMap<SymbolId, u32>,
    /// Fast mode (`program/fast_check.rs`), not in Go. True when a limit
    /// decided a result since the check of the current file started, or would
    /// in a checker that knew less (`Checker::reach_limit`).
    pub limit_decides: Cell<bool>,
    /// As `limit_decides`: the first file that asked for a value decided a
    /// result (`Checker::first_decides`).
    pub first_file_decides: Cell<bool>,
    /// The order of the types of other jobs has decided a result, and the other
    /// answer is known, too (`Checker::order_is_open`).
    pub has_open_order: Cell<bool>,
    /// What the rules for the order know about the running job.
    pub job_order: JobOrder,
    /// Fast mode, not in Go: the comparisons that end in two ways, in the
    /// check of the current file (`Checker::settle_doubt`).
    pub unsettled: Option<Box<Unsettled>>,
    /// As `limit_decides`: a value needed itself, so its type depends on
    /// where the cycle started (`Checker::cycle_decides`).
    pub cycle_decides: bool,
    /// The tables that `get_resolved_members_or_exports_of_symbol` makes now,
    /// for `cycle_decides` and `merge_can_follow`.
    pub open_tables: Vec<(SymbolId, MembersOrExportsResolutionKind)>,
    /// Not in Go. True when nobody needs the result of the running check of
    /// all files any more (`fast_check::Pass`).
    pub(crate) is_stopped: Option<OfThreads<AtomicBool>>,
    /// For the job of a file (`Checker::tell_sign`).
    pub(crate) early_signs: Option<OfThreads<super::job_order::EarlySigns>>,
    /// PERF (identmatch1, not in Go): the count of member resolves of
    /// anonymous object types (ObjectFlags `ANONYMOUS`, so also reverse
    /// mapped types) that ended with an empty resolved type. Go's
    /// IsEmptyAnonymousObjectType (checker.go:27493) reads
    /// `MEMBERS_RESOLVED` and does not resolve, so its answer for such a
    /// type goes from false to true at that resolve and at no other time
    /// outside it. `normalize_for_matching` keeps a normalized type only
    /// while this count does not move.
    pub empty_anonymous_resolves: u32,
    pub instantiation_count: u32,
    pub instantiation_stack: Vec<TypeId>,
    /// The greatest length of `instantiation_stack` in the instantiation that
    /// is evaluated now, as if none was known (`SharedRules::limits`). At
    /// most 100, Go's limit, and always 100 without that rule.
    pub deepest_instantiation: usize,
    pub conditional_constraint_depth: u32,
    /// Not in Go: the calls of `is_generic_mapped_type_worker` that run now.
    pub(crate) generic_mapped_depth: u32,
    /// Not in Go: how many constants `evaluate_entity` evaluates now, each one
    /// for the one before.
    pub constant_depth: u32,
    /// PERF (constvar1, not in Go): see `ConstTypeVariableMemo`.
    pub(crate) const_type_variable_memo: crate::checker::checker_p15::ConstTypeVariableMemo,
    pub inline_level: i32,
    pub serialization_level: i32,
    pub current_node: Node,
    /// The file that `check_source_file` checks now, or nil. Not in Go.
    pub checking_file: Node,
    pub variance_type_parameter: TypeId,
    pub is_inference_partially_blocked: bool,
    pub emit_resolver: Option<Rc<crate::checker::emit_resolver_p1::EmitResolver>>,
    pub was_canceled: bool,
    pub this_expando_kinds: FxHashMap<SymbolId, ThisAssignmentDeclarationKind>,
    pub this_expando_locations: FxHashMap<SymbolId, Node>,
    /// By the specifier node: the last `location`, its module symbol and the
    /// `merge_version` then (`resolve_external_module_name`).
    pub resolved_specifiers: FxHashMap<Node, (Node, SymbolId, u64)>,
    /// Not in Go: the results of `find_applicable_index_info` for the long
    /// lists, by the list and the key type.
    pub applicable_index_infos: FlatMap<(u32, TypeId), IndexInfoId>,
    /// Not in Go: the calls of `resolve_structured_type_members_slow` and
    /// `get_base_types` that run now. A member table can be incomplete, or the
    /// end of the call can replace it.
    pub members_in_progress: u32,
    /// Not in Go: in a store, the types whose members are in work, and what
    /// gets their members (`start_type_members`). The innermost is last.
    pub open_members: Vec<(TypeId, ResolvedMembers)>,
    /// Go `resolvingObjectTypeStack`: only the types with bases.
    pub resolving_object_types: Vec<ResolvingObjectType>,
    /// Not in Go: the last place of each type in `resolving_object_types`,
    /// when it is not one of the first (`FEW_OBJECT_TYPES`).
    pub deep_object_types: FxHashMap<TypeId, usize>,
    pub resolving_explicit_type_of_symbol: FxHashMap<SymbolId, Time>,
    pub symbol_table_alias_cache: FxHashMap<SymbolTableID, Vec<SymbolId>>,
    pub class_expression_name_tables: FxHashMap<Node, SymbolTable>,
    /// PORT: port-only memo of the spelling suggestion from the globals
    /// table, by name id and meaning (`get_suggestion_for_symbol_name_lookup`),
    /// with the `merge_version` from before its scan. Read and filled only
    /// when `globals_complete` is set.
    pub global_spelling_suggestions: FxHashMap<(u32, SymbolFlags), (u64, GlobalSpellingSuggestion)>,
    /// PERF (unionmemo1, not in Go): see `UnionCalls`.
    pub(crate) union_calls: crate::checker::checker_p28::UnionCalls,
    /// PERF (not in Go): see `union_runs`.
    pub(crate) type_order: crate::checker::union_runs::TypeOrder,
    /// The errors, and what is checked.
    pub job: FileJob,
    /// What the start of this checker found, for the jobs of the files.
    pub(crate) start_errors: Arc<Vec<Diagnostic>>,
    /// Not nil when other checkers check the other files with the same types.
    pub(crate) foreign_nodes: StoreOnly<Arc<ForeignNodes>>,
    pub factory: NodeFactory,
    /// All link stores of Go (`links.rs`).
    pub links: crate::checker::links::Links,
    /// Go `NodeCheckFlagsInCheckIdentifier`: the nodes that have it now. It
    /// tells what this checker does, so it is not in the links of the node.
    pub in_check_identifier: Vec<(Node, Time)>,
    // ts#64469, Go N' checker.go:701. Go nil is `None`.
    pub external_module_containers:
        Option<Box<crate::checker::symbol_accessibility::ExternalModuleContainerIndex>>,
    pub reliability_flags: RelationComparisonResult,
    pub cached_arguments_referenced: FxHashMap<Node, bool>,
    /// PERF: `get_property_of_type_ex`'s filters of the member
    /// names of the 4 types above (`augment_lookups_miss`). A type's filter
    /// is built when its members are set (`augment_members_set`) and dropped
    /// at the base types reset (`drop_augment_filter_of`). A later merge adds
    /// no names to these members (`merge_can_follow`).
    pub augment_filters: AugmentFilters,
    pub contextual_binding_patterns: Vec<(Node, Time)>,
    pub type_resolutions: Vec<TypeResolution>,
    /// Notes what `push_type_resolution` is asked for (`flow_order.rs`).
    pub(super) resolution_log: Option<Vec<TypeResolution>>,
    pub resolution_start: i32,
    pub variance_stack: Vec<VarianceStackEntry>,
    /// Where the stack of Go starts: Go takes an empty one when it starts a
    /// circular computation again.
    pub variance_start: usize,
    /// Fast mode: the types whose variances the outermost computation of the
    /// stack has found so far (`share_variances`, `settle_variances`).
    pub variance_group: Vec<VarianceStackEntry>,
    /// In a store: what the variances need beside this stack.
    pub(crate) open_variances: OpenVariances,
    #[cfg(debug_assertions)]
    pub(crate) recheck: Option<Box<super::recheck::Recheck>>,
    pub call_resolution_stack: Vec<Node>,
    /// Go `*int`; nil is `None`.
    pub apparent_argument_count: Option<i32>,
    pub last_get_combined_node_flags_node: Node,
    pub last_get_combined_node_flags_result: NodeFlags,
    pub last_get_combined_modifier_flags_node: Node,
    pub last_get_combined_modifier_flags_result: ModifierFlags,
    pub freeinference_state: Option<Rc<RefCell<InferenceState>>>,
    pub flow_loop_stack: Vec<FlowLoopInfo>,
    pub shared_flows: Vec<SharedFlow>,
    pub antecedent_types: Vec<TypeId>,
    pub flow_analysis_disabled: bool,
    pub flow_invocation_count: i32,
    pub flow_type_cache: FlowTypeCache,
    pub last_flow_node: FlowNodeId,
    pub last_flow_node_reachable: bool,
    /// PORT: has no reachable flow node with the bit of this checker.
    pub flow_node_reachable: FxHashMap<FlowNodeId, bool>,
    /// The bit of this checker in the flow nodes (`ast/flow.rs`).
    pub(crate) flow_bit: FlowFlags,
    /// The number of `get_effects_signature` calls that look for a signature.
    pub(crate) effects_lookups: u32,
    pub flow_node_post_super: LazyMap<FlowNodeId, bool>,
    pub contextual_infos: Vec<ContextualInfo>,
    /// PERF, not in Go: the cached entry that the last change of
    /// `contextual_infos` popped, or the zero value.
    pub popped_contextual_info: ContextualInfo,
    pub inference_context_infos: Vec<InferenceContextInfo>,
    pub awaited_type_stack: Vec<TypeId>,
    pub reverse_mapped_source_stack: Vec<TypeId>,
    pub reverse_mapped_target_stack: Vec<TypeId>,
    /// The start of the first computation on these stacks.
    pub reverse_mapped_start: Time,
    pub reverse_expanding_flags: ExpandingFlags,
    /// The number of types that this call of `get_spread_type` or
    /// `get_rest_type` has made (`MadeFrom::place`).
    pub(crate) made_types: u32,
    /// PORT: replaces Go `freeRelater`: the relaters by `Relater::number`. The
    /// first `used_relaters` of them are in use.
    pub relaters: Vec<Rc<RefCell<Relater>>>,
    pub used_relaters: usize,
    pub subtype_relation: Rc<RefCell<Relation>>,
    pub strict_subtype_relation: Rc<RefCell<Relation>>,
    pub assignable_relation: Rc<RefCell<Relation>>,
    pub comparable_relation: Rc<RefCell<Relation>>,
    pub identity_relation: Rc<RefCell<Relation>>,
    pub _jsx_namespace: Name,
    pub _jsx_factory_entity: Node,
    pub skip_direct_inference_nodes: FxHashSet<Node>,
    pub ctx: Option<Context>,
    pub packages_map: FxHashMap<String, bool>,
    pub active_mappers: Vec<MapperId>,
    pub active_type_mappers_caches: Vec<ActiveMapperCache>,
    /// Go `ambientModulesOnce sync.Once`: true once the Go `Do` body ran.
    pub ambient_modules_once: bool,
    pub ambient_modules: Vec<SymbolId>,
    pub within_unreachable_code: bool,
    /// Go `typeToStringNodeBuilder` (`getNodeBuilder` caches it).
    pub type_to_string_nodebuilder: Option<Rc<RefCell<NodeBuilder>>>,
    /// PORT: not in Go. Reusable buffers of `get_named_members`.
    pub(crate) named_members_scratch: crate::checker::checker_p24::NamedMembersScratch,
    /// PERF: not in Go. The `(symbol, enclosing declaration)` calls of
    /// `get_alternative_containing_modules` whose import loop found nothing.
    pub(crate) alternative_module_import_misses: FxHashMap<(SymbolId, Node), ForMemo>,
    /// PERF: not in Go. The searches of `get_alias_for_symbol_in_container`:
    /// for an exports table and a symbol, the `merge_version` from before the
    /// search and what it found.
    pub(crate) aliases_in_exports: FxHashMap<(SymbolTable, SymbolId), (u64, SymbolId)>,
    /// Go `memberLayoutCache` (ts#64915).
    pub(crate) member_layouts: MemberLayouts,
    /// By `Properties::id` (`pair_properties`).
    pub(crate) long_lists: FxHashMap<u32, crate::checker::relater_p2::LongList>,
    /// PERF: not in Go. See `MatchingReferenceMemo`.
    pub(crate) matching_reference_memo: crate::checker::flow_p2::MatchingReferenceMemo,
    /// The index and state of the flow walk skip (flow_skip.rs).
    pub flow_skip: crate::checker::flow_skip::FlowSkip,
    pub infer_memo: crate::checker::infer_memo::InferMemo,
    pub managed_memo: crate::checker::managed_memo::ManagedMemo,
    pub tag_memo: crate::checker::tag_memo::TagMemo,
    /// PERF: not in Go. Counts the merges (`merge_symbol` and
    /// `record_merged_symbol`), so a memo of a merged symbol or of the flags
    /// a merge adds knows when to read them again (`MatchingReferenceMemo`,
    /// `global_spelling_suggestions`, `aliases_in_exports`).
    pub(crate) merge_version: u64,
    pub(crate) own_declarations: OwnDeclarations,
    /// PERF: not in Go. `merge_version` when the globals were complete, or
    /// `u64::MAX` before that (`names_are_final`).
    pub(crate) merges_at_start: u64,
    /// PERF: not in Go. Set when `merge_symbol` adds
    /// `OPTIONAL` in place to a transient target. The test looks at any
    /// transient symbol, not only a property, so it can turn the bits off
    /// when no property changed. From then on, `is_weak_type` does not read
    /// or store `weak_known` and `is_weak`. It never resets: a long-lived
    /// checker (an editor session) then runs without the cache. That costs
    /// only speed.
    pub(crate) weak_bits_off: bool,
    /// PERF: not in Go. See `is_type_subset_of_union`.
    pub(crate) union_subset_answers: FxHashMap<(TypeId, TypeId), bool>,
    /// Go `freePropertyCounts` (checker.go:708): the empty count maps that
    /// `some_property_reduces_to_never` reuses
    /// (`get_temporary_property_counts`).
    pub(crate) free_property_counts: Vec<crate::checker::checker_p24::TemporaryPropertyCounts>,

    /// The memory of the types, signatures, mappers and other objects that
    /// this checker makes. Go allocates each with `new`.
    pub heap: Bump,
    /// The memory of the candidates of the inferences. An inference walk that
    /// only adds candidates leaves `heap` as it was (`infer_memo.rs`).
    pub inference_heap: Bump,
    /// Contexts of conditional types that nothing uses any more, and their
    /// counts of inferences (`end_conditional_context`).
    pub(super) free_contexts: Vec<(InferenceContextId, usize)>,
    /// Which facts are final, and the maps of facts.
    pub(crate) frames: Frames,

    /// Go `tracer *Tracer` (checker.go:897): optional tracer for trace
    /// events and type recording (for --generateTrace). None is Go nil.
    pub tracer: Option<crate::tracing::Tracer>,
    /// Something happens at the end of the check of an expression: a trace event,
    /// or its type goes to `checked_types`.
    pub(super) watches_expressions: bool,
    pub(super) checked_types: Option<Box<super::checked_types::CheckedTypes>>,

    /// Effect-TS/tsgo patch 023 `EffectLinks`: the Effect type parser caches
    /// (`effect::typeparser`). None until a rule first runs.
    pub effect_links: Option<Box<crate::effect::typeparser::EffectLinks>>,
    /// Rust-only: what the enum rules of `--lint` know about types.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) lint_enums: Option<Box<crate::lint::enums::EnumTypes>>,
    /// Rust-only: the work stack of `check_binary_like_expression` (issue
    /// #99). Go checks each operand that is a BinaryExpression by
    /// recursion; here it gets a frame. Empty between checks, and it keeps
    /// the memory of at most `KEEP_BINARY_FRAMES` frames (checker_p14.rs).
    pub binary_frames: Vec<CheckBinaryFrame>,
}

// Go: checker/checker.go:950 NewChecker
// PORT: Go `NewChecker(program) (*Checker, *sync.Mutex)` becomes
// `Checker::new(checker_index)`. The program is the installed `prog()`; the
// mutex is dropped, and the tracer comes from the process tracing session
// (`crate::tracing::new_checker_tracer`). Go `c.id = nextCheckerID.Add(1)` numbers
// checkers from 1 in creation order; the pool creates them in index order,
// so `id = checker_index + 1`.
// PORT: Go binds every file (`program.BindSourceFiles`) before it creates
// checkers. Here the checker binds the program first if nothing has
// (`program::bind_all`).
// PORT: the checker reads its program through `program` and
// `compiler_options`, but the `program.rs` functions it calls read the
// current program (`prog()`). A thread that holds checkers of several
// programs makes the checker's program current while it uses the checker
// (`core::enter_program`).
// PORT: Go `make(map...)` initializations are the `Default` values in the
// struct literal; Go nil fields not set here keep their nil value.
impl Checker {
    /// A checker that goes on after `start`. All that is not in it is empty.
    pub(crate) fn with_start(checker_index: usize, start: Start) -> Checker {
        let Start {
            fixed,
            tables,
            frames,
            links,
            type_ids,
            signature_ids,
            member_layouts,
            relations,
            augment_filters,
            weak_bits_off,
            errors,
            foreign_nodes,
        } = start;
        // The start has these nodes when it is over.
        if foreign_nodes.is_some() {
            goport_cell::writers::begin();
        }
        let [
            subtype_relation,
            strict_subtype_relation,
            assignable_relation,
            comparable_relation,
            identity_relation,
        ] = relations.map(|relation| Rc::new(RefCell::new(relation)));
        let job = FileJob::with_errors(errors.iter().cloned());
        let merges_at_start = if fixed.globals_complete { 0 } else { u64::MAX };
        let flow_bit = crate::ast::checker_bit(links.number());
        Checker {
            id: u32::try_from(checker_index + 1).expect("checker id overflow"),
            fixed,
            tables,
            type_count: 0,
            symbol_count: 0,
            signature_count: 0,
            type_ids,
            signature_ids,
            found_base_types: Vec::new(),
            open_iifes: Vec::new(),
            total_instantiation_count: 0,
            aliases_found_again: FxHashMap::default(),
            limit_decides: Cell::new(false),
            first_file_decides: Cell::new(false),
            has_open_order: Cell::new(false),
            job_order: JobOrder::default(),
            unsettled: None,
            cycle_decides: false,
            open_tables: Vec::new(),
            is_stopped: None,
            early_signs: None,
            empty_anonymous_resolves: 0,
            instantiation_count: 0,
            instantiation_stack: Vec::new(),
            deepest_instantiation: 100,
            conditional_constraint_depth: 0,
            generic_mapped_depth: 0,
            constant_depth: 0,
            const_type_variable_memo: Default::default(),
            inline_level: 0,
            serialization_level: 0,
            current_node: Node::NIL,
            checking_file: Node::NIL,
            variance_type_parameter: TypeId::NIL,
            is_inference_partially_blocked: false,
            emit_resolver: None,
            was_canceled: false,
            this_expando_kinds: FxHashMap::default(),
            this_expando_locations: FxHashMap::default(),
            resolved_specifiers: FxHashMap::default(),
            applicable_index_infos: FlatMap::default(),
            members_in_progress: 0,
            open_members: Vec::new(),
            resolving_object_types: Vec::new(),
            deep_object_types: FxHashMap::default(),
            resolving_explicit_type_of_symbol: FxHashMap::default(),
            symbol_table_alias_cache: FxHashMap::default(),
            class_expression_name_tables: FxHashMap::default(),
            global_spelling_suggestions: FxHashMap::default(),
            union_calls: Default::default(),
            type_order: Default::default(),
            job,
            start_errors: errors,
            foreign_nodes,
            // Go leaves `factory` as the zero `ast.NodeFactory`.
            factory: NodeFactory::new(),
            links,
            in_check_identifier: Vec::new(),
            external_module_containers: None,
            reliability_flags: RelationComparisonResult::default(),
            cached_arguments_referenced: FxHashMap::default(),
            augment_filters,
            contextual_binding_patterns: Vec::new(),
            type_resolutions: Vec::new(),
            resolution_log: None,
            resolution_start: 0,
            variance_stack: Vec::new(),
            variance_start: 0,
            variance_group: Vec::new(),
            open_variances: OpenVariances::default(),
            #[cfg(debug_assertions)]
            recheck: None,
            call_resolution_stack: Vec::new(),
            apparent_argument_count: None,
            last_get_combined_node_flags_node: Node::NIL,
            last_get_combined_node_flags_result: NodeFlags::default(),
            last_get_combined_modifier_flags_node: Node::NIL,
            last_get_combined_modifier_flags_result: ModifierFlags::default(),
            freeinference_state: None,
            flow_loop_stack: Vec::new(),
            shared_flows: Vec::new(),
            antecedent_types: Vec::new(),
            flow_analysis_disabled: false,
            flow_invocation_count: 0,
            flow_type_cache: FlowTypeCache::default(),
            last_flow_node: FlowNodeId::NIL,
            last_flow_node_reachable: false,
            flow_node_reachable: Default::default(),
            flow_bit,
            effects_lookups: 0,
            flow_node_post_super: Default::default(),
            contextual_infos: Vec::new(),
            popped_contextual_info: ContextualInfo::default(),
            inference_context_infos: Vec::new(),
            awaited_type_stack: Vec::new(),
            reverse_mapped_source_stack: Vec::new(),
            reverse_mapped_target_stack: Vec::new(),
            reverse_mapped_start: FINAL,
            reverse_expanding_flags: ExpandingFlags::default(),
            relaters: Vec::new(),
            used_relaters: 0,
            subtype_relation,
            strict_subtype_relation,
            assignable_relation,
            comparable_relation,
            identity_relation,
            _jsx_namespace: Name::EMPTY,
            _jsx_factory_entity: Node::NIL,
            skip_direct_inference_nodes: FxHashSet::default(),
            ctx: None,
            packages_map: FxHashMap::default(),
            active_mappers: Vec::new(),
            active_type_mappers_caches: Vec::new(),
            ambient_modules_once: false,
            ambient_modules: Vec::new(),
            within_unreachable_code: false,
            type_to_string_nodebuilder: None,
            named_members_scratch: Default::default(),
            member_layouts,
            long_lists: Default::default(),
            alternative_module_import_misses: FxHashMap::default(),
            aliases_in_exports: FxHashMap::default(),
            matching_reference_memo: Default::default(),
            flow_skip: Default::default(),
            infer_memo: Default::default(),
            managed_memo: Default::default(),
            tag_memo: Default::default(),
            merge_version: 0,
            own_declarations: OwnDeclarations::default(),
            merges_at_start,
            weak_bits_off,
            union_subset_answers: FxHashMap::default(),
            made_types: 0,
            frames,
            free_property_counts: Vec::new(),
            heap: Bump::new(),
            inference_heap: Bump::new(),
            free_contexts: Vec::new(),
            tracer: None,
            watches_expressions: false,
            checked_types: None,
            effect_links: None,
            #[cfg(not(target_family = "wasm"))]
            lint_enums: None,
            binary_frames: Vec::new(),
        }
    }

    pub fn new(checker_index: usize) -> Checker {
        let store = crate::program::uses_store();
        Self::first(checker_index, store, crate::fast_mode::enabled())
    }

    /// A checker that does what Go does, also in fast mode, for the check of
    /// `file` and of the files before it in its line. It shares nothing.
    pub(crate) fn of_one_file(checker_index: usize, file: Node) -> Checker {
        let mut checker = Self::first(checker_index, false, false);
        checker.fixed.shared_rules = SharedRules::alone();
        checker.begin_order(file);
        checker
    }

    /// A checker for the second check of a program in fast mode
    /// (`program::second_check`).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn again(checker_index: usize) -> Checker {
        let mut checker = Self::first(checker_index, false, false);
        checker.fixed.shared_rules = SharedRules::again();
        checker
    }

    /// The checker is one of fast mode (`crate::fast_mode`). Never on wasm.
    #[inline]
    pub fn is_fast(&self) -> bool {
        !cfg!(target_family = "wasm") && self.fast
    }

    /// `store`: more checkers can go on after its start (`Checker::start`).
    pub(crate) fn first(checker_index: usize, store: bool, is_fast: bool) -> Checker {
        goport_cell::writers::end();
        let bound = crate::program::bound_files();
        let program = prog();
        let fixed = Fixed::new(program, bound.has_js_files, store, is_fast);
        let mut c = Checker::with_start(checker_index, Start::new(fixed, store));
        // Go: compiler/checkerpool.go:375 makes the tracer when the pool
        // has a tracing session; NewChecker stores it (checker.go:941).
        c.tracer = crate::tracing::new_checker_tracer(checker_index);
        c.watches_expressions = c.tracer.is_some();
        c.fixed.array_variances = c.list(&[VarianceFlags::COVARIANT]);
        c.fixed.lazy_globals = LazyGlobals::alloc(&c.heap);
        // PORT: Go `make(ast.SymbolTable, n)` sizes the map, and so does this.
        let global_symbol_count = usize::try_from(c.count_global_symbols(&bound.global_files))
            .expect("negative symbol count");
        c.fixed.globals = SymbolTable::with_capacity(&c.heap, global_symbol_count);
        c.fixed.undefined_symbol = c.new_symbol(SymbolFlags::PROPERTY, "undefined");
        c.fixed.arguments_symbol = c.new_symbol(SymbolFlags::PROPERTY, "arguments");
        c.fixed.require_symbol = c.new_symbol(SymbolFlags::PROPERTY, "require");
        c.fixed.unknown_symbol = c.new_symbol(SymbolFlags::PROPERTY, "unknown");
        c.fixed.global_this_symbol =
            c.new_symbol_ex(SymbolFlags::MODULE, "globalThis", CheckFlags::READONLY);
        let globals = c.globals;
        let global_this_symbol = c.global_this_symbol;
        global_this_symbol.set_exports(&c.heap, globals);
        let global_this_name = global_this_symbol.name();
        globals.set(&c.heap, global_this_name, global_this_symbol);
        c.fixed.any_type = c.new_intrinsic_type(TypeFlags::ANY, "any");
        c.fixed.auto_type =
            c.new_intrinsic_type_ex(TypeFlags::ANY, "any", ObjectFlags::NON_INFERRABLE_TYPE);
        c.fixed.wildcard_type = c.new_intrinsic_type(TypeFlags::ANY, "any");
        c.fixed.blocked_string_type = c.new_intrinsic_type(TypeFlags::ANY, "any");
        c.fixed.error_type = c.new_intrinsic_type(TypeFlags::ANY, "error");
        c.fixed.unresolved_type = c.new_intrinsic_type(TypeFlags::ANY, "unresolved");
        c.fixed.non_inferrable_any_type =
            c.new_intrinsic_type_ex(TypeFlags::ANY, "any", ObjectFlags::CONTAINS_WIDENING_TYPE);
        c.fixed.intrinsic_marker_type = c.new_intrinsic_type(TypeFlags::ANY, "intrinsic");
        c.fixed.unknown_type = c.new_intrinsic_type(TypeFlags::UNKNOWN, "unknown");
        c.fixed.undefined_type = c.new_intrinsic_type(TypeFlags::UNDEFINED, "undefined");
        c.fixed.undefined_widening_type = c.create_widening_type(c.undefined_type);
        c.fixed.missing_type = c.new_intrinsic_type(TypeFlags::UNDEFINED, "undefined");
        c.fixed.undefined_or_missing_type = if c.exact_optional_property_types {
            c.missing_type
        } else {
            c.undefined_type
        };
        c.fixed.optional_type = c.new_intrinsic_type(TypeFlags::UNDEFINED, "undefined");
        c.fixed.null_type = c.new_intrinsic_type(TypeFlags::NULL, "null");
        c.fixed.null_widening_type = c.create_widening_type(c.null_type);
        c.fixed.string_type = c.new_intrinsic_type(TypeFlags::STRING, "string");
        c.fixed.number_type = c.new_intrinsic_type(TypeFlags::NUMBER, "number");
        c.fixed.bigint_type = c.new_intrinsic_type(TypeFlags::BIG_INT, "bigint");
        // PORT: Go `value any` is `Option<LiteralValue>` (see `LiteralType`).
        c.fixed.regular_false_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(false)),
            TypeId::NIL,
        );
        c.fixed.false_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(false)),
            c.regular_false_type,
        );
        let (regular_false_type, false_type) = (c.regular_false_type, c.false_type);
        regular_false_type
            .as_literal_type()
            .fresh_type()
            .init(false_type);
        false_type.as_literal_type().fresh_type().init(false_type);
        c.fixed.regular_true_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(true)),
            TypeId::NIL,
        );
        c.fixed.true_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(true)),
            c.regular_true_type,
        );
        let (regular_true_type, true_type) = (c.regular_true_type, c.true_type);
        regular_true_type
            .as_literal_type()
            .fresh_type()
            .init(true_type);
        true_type.as_literal_type().fresh_type().init(true_type);
        c.fixed.boolean_type = c.get_union_type(&[c.regular_false_type, c.regular_true_type]);
        c.fixed.es_symbol_type = c.new_intrinsic_type(TypeFlags::ES_SYMBOL, "symbol");
        c.fixed.void_type = c.new_intrinsic_type(TypeFlags::VOID, "void");
        c.fixed.never_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.fixed.silent_never_type =
            c.new_intrinsic_type_ex(TypeFlags::NEVER, "never", ObjectFlags::NON_INFERRABLE_TYPE);
        c.fixed.implicit_never_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.fixed.unreachable_never_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.fixed.non_primitive_type = c.new_intrinsic_type(TypeFlags::NON_PRIMITIVE, "object");
        c.fixed.string_or_number_type = c.get_union_type(&[c.string_type, c.number_type]);
        c.fixed.string_number_symbol_type =
            c.get_union_type(&[c.string_type, c.number_type, c.es_symbol_type]);
        c.fixed.number_or_big_int_type = c.get_union_type(&[c.number_type, c.bigint_type]);
        // The `${number}` type
        c.fixed.numeric_string_type = c.get_template_literal_type(&["", ""], &[c.number_type]);
        c.fixed.template_constraint_type = c.get_union_type(&[
            c.string_type,
            c.number_type,
            c.boolean_type,
            c.bigint_type,
            c.null_type,
            c.undefined_type,
        ]);
        // Special `never` flagged by union reduction to behave as a literal
        c.fixed.unique_literal_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.fixed.unique_literal_mapper = c.new_function_type_mapper(MapperData::UniqueLiteral);
        c.fixed.report_unreliable_mapper = c.new_function_type_mapper(MapperData::ReportUnreliable);
        c.fixed.report_unmeasurable_mapper =
            c.new_function_type_mapper(MapperData::ReportUnmeasurable);
        c.fixed.restrictive_mapper = c.new_function_type_mapper(MapperData::Restrictive);
        c.fixed.permissive_mapper = c.new_function_type_mapper(MapperData::Permissive);
        c.fixed.empty_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.empty_jsx_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.empty_fresh_jsx_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        let type_literal_symbol =
            c.new_symbol(SymbolFlags::TYPE_LITERAL, INTERNAL_SYMBOL_NAME_TYPE);
        c.fixed.empty_type_literal_type =
            c.new_anonymous_type(type_literal_symbol, SymbolTable::NIL, &[], &[], &[]);
        c.fixed.unknown_empty_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.unknown_union_type = c.create_unknown_union_type();
        c.fixed.empty_generic_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.any_function_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        let any_function_type = c.any_function_type;
        any_function_type
            .set_object_flags(any_function_type.object_flags() | ObjectFlags::NON_INFERRABLE_TYPE);
        c.fixed.no_constraint_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.circular_constraint_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.resolving_default_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.fixed.marker_super_type = c.new_type_parameter(SymbolId::NIL);
        c.fixed.marker_sub_type = c.new_type_parameter(SymbolId::NIL);
        let (marker_sub_type, marker_super_type) = (c.marker_sub_type, c.marker_super_type);
        marker_sub_type
            .as_type_parameter()
            .type_parameter_constraint()
            .init(marker_super_type);
        c.fixed.marker_other_type = c.new_type_parameter(SymbolId::NIL);
        c.fixed.marker_super_type_for_check = c.new_type_parameter(SymbolId::NIL);
        c.fixed.marker_sub_type_for_check = c.new_type_parameter(SymbolId::NIL);
        let (marker_sub_type_for_check, marker_super_type_for_check) =
            (c.marker_sub_type_for_check, c.marker_super_type_for_check);
        marker_sub_type_for_check
            .as_type_parameter()
            .type_parameter_constraint()
            .init(marker_super_type_for_check);
        c.fixed.no_type_predicate = TypePredicateId::new(
            &c.heap,
            TypePredicateKind::IDENTIFIER,
            0,
            "<<unresolved>>",
            c.any_type,
        );
        c.fixed.any_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.any_type,
            TypePredicateId::NIL,
            0,
        );
        c.fixed.unknown_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.error_type,
            TypePredicateId::NIL,
            0,
        );
        c.fixed.resolving_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.any_type,
            TypePredicateId::NIL,
            0,
        );
        c.fixed.silent_never_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.silent_never_type,
            TypePredicateId::NIL,
            0,
        );
        let (number_type, string_type, any_type) = (c.number_type, c.string_type, c.any_type);
        c.fixed.enum_number_index_info =
            c.new_index_info(number_type, string_type, true, Node::NIL, &[]);
        c.fixed.any_base_type_index_info =
            c.new_index_info(string_type, any_type, false, Node::NIL, &[]);
        c.fixed.empty_string_type = c.get_string_literal_type("");
        c.fixed.zero_type = c.get_number_literal_type(Number(0.0));
        c.fixed.zero_big_int_type = c.get_big_int_literal_type(PseudoBigInt::default());
        // PORT: Go `slices.Sorted(maps.Keys(typeofNEFacts))` (flow.go:623).
        // The sorted keys are written out; they must match that map.
        let typeof_types: Vec<TypeId> = [
            "bigint",
            "boolean",
            "function",
            "number",
            "object",
            "string",
            "symbol",
            "undefined",
        ]
        .into_iter()
        .map(|s| c.get_string_literal_type(s))
        .collect();
        c.fixed.typeof_type = c.get_union_type(&typeof_types);
        c.initialize_checker(&bound.global_files);
        c.fixed.start_type_count = c.type_ids.id(c.type_count);
        c
    }
}
