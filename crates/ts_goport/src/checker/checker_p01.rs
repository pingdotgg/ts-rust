//! Port of `checker/checker.go` lines 1-1115: checker-wide key and state
//! types, `Checker` itself, and `NewChecker` as `Checker::new`.
//!
//! PORT: Go consts in this range (`CheckMode`, `TypeSystemPropertyName`,
//! `WideningKind`, `CachedTypeKind`, `InferenceFlags`, `InferencePriority`,
//! `DeclarationMeaning`, `DeclarationSpaces`, `IntrinsicTypeKind`,
//! `MappedTypeModifiers`, `MappedTypeNameTypeKind`, `ReferenceHint`,
//! `TypeFacts`, `IterationUse`, `IterationTypeKind`) are generated in
//! `crate::flags` and are not repeated here.

use crate::checker::shared_rules::{Doubt, Failures, ImportDefault, Instantiation, SharedRules};
use crate::diagnostics::Message;
use crate::gostd::Context;
use crate::jsnum::{Number, PseudoBigInt};
use crate::prelude::*;
use goport_cell::heap::Bump;
use goport_cell::list::List;
use goport_cell::map::{HMap, HSet};
use goport_cell::once::LazyLock;

// Go: checker/checker.go:53 TypeSystemEntity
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

// Go: checker/checker.go:70 TypeResolution
#[derive(Clone, Copy, Debug)]
pub struct TypeResolution {
    pub target: TypeSystemEntity,
    pub property_name: TypeSystemPropertyName,
    pub result: bool,
}

// ContextualInfo

// Go: checker/checker.go:78 ContextualInfo
#[derive(Clone, Copy, Debug, Default)]
pub struct ContextualInfo {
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

// Go: checker/checker.go:86 InferenceContextInfo
#[derive(Clone, Copy, Debug, Default)]
pub struct InferenceContextInfo {
    pub node: Node,
    pub context: InferenceContextId,
}

// EnumLiteralKey

// Go: checker/checker.go:104 EnumLiteralKey
// PORT: Go `value any` holds a `LiteralValue`. `LiteralValue` is not `Hash`
// (it holds `f64`), so the key stores `LiteralValueKey`, which compares like
// Go interface `==` (numbers as floats, -0 == +0). Build it with
// `LiteralValueKey::from(&value)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnumLiteralKey {
    pub enum_symbol: SymbolId,
    pub value: LiteralValueKey,
}

// PORT: hashable form of `LiteralValue` for Go map keys of type `any`.
// NaN cannot match in Go; Go callers keep NaN out of these keys.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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

// Go: checker/checker.go:111 EnumRelationKey
// PORT: Go `ast.SymbolId` values are symbol handles here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EnumRelationKey {
    pub source_id: SymbolId,
    pub target_id: SymbolId,
}

// CachedTypeKey

// Go: checker/checker.go:149 CachedTypeKey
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

// Go: checker/checker.go:156 NarrowedTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NarrowedTypeKey {
    pub t: TypeId,
    pub candidate: TypeId,
    pub assume_true: bool,
    pub check_derived: bool,
}

// UnionOfUnionKey

// Go: checker/checker.go:165 UnionOfUnionKey
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnionOfUnionKey {
    pub id1: TypeId,
    pub id2: TypeId,
    pub r: UnionReduction,
    pub a: CacheHashKey,
}

// CachedSignatureKey

// Go: checker/checker.go:174 CachedSignatureKey
#[derive(Clone, Copy, Default, PartialEq, Eq)]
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

// Go: checker/checker.go:180 SignatureKeyErased
// PORT: Go package vars become lazily computed statics. Read with
// `*SIGNATURE_KEY_ERASED`.
pub static SIGNATURE_KEY_ERASED: LazyLock<CacheHashKey> = LazyLock::new(|| text_key("-"));
// Go: checker/checker.go:181 SignatureKeyCanonical
pub static SIGNATURE_KEY_CANONICAL: LazyLock<CacheHashKey> = LazyLock::new(|| text_key("*"));
// Go: checker/checker.go:182 SignatureKeyBase
pub static SIGNATURE_KEY_BASE: LazyLock<CacheHashKey> = LazyLock::new(|| text_key("#"));
// Go: checker/checker.go:183 SignatureKeyInner
pub static SIGNATURE_KEY_INNER: LazyLock<CacheHashKey> = LazyLock::new(|| text_key("<"));
// Go: checker/checker.go:184 SignatureKeyOuter
pub static SIGNATURE_KEY_OUTER: LazyLock<CacheHashKey> = LazyLock::new(|| text_key(">"));

// StringMappingKey

// Go: checker/checker.go:189 StringMappingKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StringMappingKey {
    pub s: SymbolId,
    pub t: TypeId,
}

// AssignmentReducedKey

// Go: checker/checker.go:196 AssignmentReducedKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AssignmentReducedKey {
    pub id1: TypeId,
    pub id2: TypeId,
}

// DiscriminatedContextualTypeKey

// Go: checker/checker.go:203 DiscriminatedContextualTypeKey
// PORT: Go `ast.NodeId` is the node handle here (a `Node` is unique per
// node, like a Go node id).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DiscriminatedContextualTypeKey {
    pub node_id: Node,
    pub type_id: TypeId,
}

// InstantiationExpressionKey

// Go: checker/checker.go:210 InstantiationExpressionKey
// PORT: Go `ast.NodeId` is the node handle here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InstantiationExpressionKey {
    pub node_id: Node,
    pub type_id: TypeId,
}

// SubstitutionTypeKey

// Go: checker/checker.go:217 SubstitutionTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SubstitutionTypeKey {
    pub base_id: TypeId,
    pub constraint_id: TypeId,
}

// ReverseMappedTypeKey

// Go: checker/checker.go:224 ReverseMappedTypeKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReverseMappedTypeKey {
    pub source_id: TypeId,
    pub target_id: TypeId,
    pub constraint_id: TypeId,
}

// IterationTypesKey

// Go: checker/checker.go:232 IterationTypesKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IterationTypesKey {
    pub type_id: TypeId,
    pub use_: IterationUse,
}

// PropertiesTypesKey

// Go: checker/checker.go:239 PropertiesTypesKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PropertiesTypesKey {
    pub type_id: TypeId,
    pub include: TypeFlags,
    pub include_origin: bool,
}

// NonExistentPropertyKey

// Go: checker/checker.go:247 NonExistentPropertyKey
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NonExistentPropertyKey {
    pub prop_node: Node,
    pub containing_type: TypeId,
    pub is_unchecked_js: bool,
}

// FlowLoopKey

// Go: checker/checker.go:255 FlowLoopKey
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FlowLoopKey {
    pub flow_node: FlowNodeId,
    pub ref_key: CacheHashKey,
}

// Go: checker/checker.go:260 FlowLoopInfo
#[derive(Clone)]
pub struct FlowLoopInfo {
    pub key: FlowLoopKey,
    pub types: Vec<TypeId>,
}

// InferenceContext

// Go: checker/checker.go:279 InferenceContext
// PERF: 56 bytes (asserted below), not 120. The port keeps every context
// of a run (typebox: about 3.9M, almost all from conditional types with
// `infer`), so the fields that those contexts never set are in `rare`, a box
// that is made on the first write. The accessors give Go's zero values while
// it is absent.
#[derive(Clone)]
pub struct InferenceContext {
    /// Inferences made for each type parameter
    // PERF: a boxed slice, 8 bytes less than a `Vec`. The list
    // never changes its length after the context is made.
    pub inferences: Frees<Box<[InferenceInfo]>>,
    /// Generic signature for which inferences are made (if any)
    pub signature: SignatureId,
    /// Inference flags
    pub flags: InferenceFlags,
    /// Type comparer function
    pub compare_types: TypeComparer,
    /// Mapper that fixes inferences
    pub mapper: MapperId,
    /// Mapper that doesn't fix inferences
    pub non_fixing_mapper: MapperId,
    /// The other Go fields, or `None` while all of them are Go zero values.
    pub rare: Option<Frees<Box<InferenceContextRare>>>,
}

// 32-bit targets (wasm32) have smaller pointers and do not check this.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<InferenceContext>() == 56);

/// The fields of Go `InferenceContext` that only signature inference sets.
#[derive(Clone, Default)]
pub struct InferenceContextRare {
    /// Type mapper for inferences from return types (if any)
    pub return_mapper: MapperId,
    /// Type mapper for inferences from return types of outer function (if any)
    pub outer_return_mapper: MapperId,
    /// Inferred type parameters for function result
    pub inferred_type_parameters: List<TypeId>,
    pub intra_expression_inference_sites: Vec<IntraExpressionInferenceSite>,
}

impl InferenceContext {
    /// Go `n.returnMapper`.
    #[must_use]
    pub fn return_mapper(&self) -> MapperId {
        self.rare
            .as_ref()
            .map_or(MapperId::NIL, |r| r.return_mapper)
    }

    /// Go `n.outerReturnMapper`.
    #[must_use]
    pub fn outer_return_mapper(&self) -> MapperId {
        self.rare
            .as_ref()
            .map_or(MapperId::NIL, |r| r.outer_return_mapper)
    }

    /// Go `n.inferredTypeParameters`.
    #[must_use]
    pub fn inferred_type_parameters(&self) -> List<TypeId> {
        self.rare
            .as_ref()
            .map_or(List::NIL, |r| r.inferred_type_parameters)
    }

    /// Go `n.intraExpressionInferenceSites`.
    #[must_use]
    pub fn intra_expression_inference_sites(&self) -> &[IntraExpressionInferenceSite] {
        self.rare
            .as_ref()
            .map_or(&[], |r| &r.intra_expression_inference_sites)
    }

    /// The rare fields for a write. Makes the box on the first write.
    pub fn rare_mut(&mut self) -> &mut InferenceContextRare {
        self.rare.get_or_insert_default()
    }
}

// PORT: `Default` exists only for the dummy entry at index 0 of
// `Checker::inference_contexts`. Go never has a nil `compareTypes`, so the
// placeholder comparer panics like a call of a nil Go func.
impl Default for InferenceContext {
    fn default() -> Self {
        InferenceContext {
            inferences: Default::default(),
            signature: SignatureId::NIL,
            flags: InferenceFlags::NONE,
            compare_types: nil_type_comparer(),
            mapper: MapperId::NIL,
            non_fixing_mapper: MapperId::NIL,
            rare: None,
        }
    }
}

// Go: checker/checker.go:293 InferenceInfo
// PORT: Go `*InferenceInfo` is an index into `InferenceContext::inferences`.
// PERF: 32 bytes (asserted below), not 72. The two candidate
// lists are in one box that the second candidate makes (typebox: about 6M
// infos, under a third of them with candidates). The first candidate is
// kept inline in `first_candidate`, so a single candidate needs no box and
// no list. `candidates()` and `contra_candidates()` give Go's
// lists.
#[derive(Clone, Debug, Default)]
pub struct InferenceInfo {
    /// Type parameter for which inferences are being made
    pub type_parameter: TypeId,
    /// Go `candidates` and `contraCandidates` when they hold more than one
    /// candidate, else `None`. Written only through `push_candidate`,
    /// `clear_candidates` and a copy (`clone_inference_info`, `Clone`).
    pub(super) candidate_lists: Option<Frees<Box<InferenceCandidates>>>,
    /// The one candidate while `candidate_lists` is `None` (NIL when there
    /// is none). `first_is_contra` tells its list.
    pub(super) first_candidate: TypeId,
    pub(super) first_is_contra: bool,
    /// Cache for resolved inferred type
    pub inferred_type: TypeId,
    /// Priority of current inference set
    pub priority: InferencePriority,
    /// True if all inferences are to top level occurrences
    pub top_level: bool,
    /// True if inferences are fixed
    pub is_fixed: bool,
    /// Implied arity (or -1)
    pub implied_arity: i32,
}

// 32-bit targets (wasm32) have smaller pointers and do not check this.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<InferenceInfo>() == 32);

/// The candidate lists of an `InferenceInfo`.
#[derive(Clone, Debug, Default)]
pub struct InferenceCandidates {
    /// Candidates in covariant positions in decreasing depth order
    pub candidates: Frees<Vec<TypeId>>,
    /// Candidates in contravariant positions
    pub contra_candidates: Frees<Vec<TypeId>>,
}

impl InferenceInfo {
    /// Go `info.candidates`.
    #[inline]
    #[must_use]
    pub fn candidates(&self) -> &[TypeId] {
        match &self.candidate_lists {
            Some(l) => &l.candidates,
            None if self.first_candidate.is_some() && !self.first_is_contra => {
                std::slice::from_ref(&self.first_candidate)
            }
            None => &[],
        }
    }

    /// Go `info.contraCandidates`.
    #[inline]
    #[must_use]
    pub fn contra_candidates(&self) -> &[TypeId] {
        match &self.candidate_lists {
            Some(l) => &l.contra_candidates,
            None if self.first_candidate.is_some() && self.first_is_contra => {
                std::slice::from_ref(&self.first_candidate)
            }
            None => &[],
        }
    }

    /// Go `info.candidates = append(info.candidates, t)`, or
    /// `info.contraCandidates` when `contra`. The first candidate goes
    /// inline; the second moves both into the box.
    #[inline]
    pub fn push_candidate(&mut self, t: TypeId, contra: bool) {
        // A nil first candidate would read as no candidate. Go appends
        // only inferred source types, which are never nil.
        debug_assert!(t.is_some(), "nil inference candidate");
        if self.candidate_lists.is_none() {
            if self.first_candidate.is_nil() {
                self.first_candidate = t;
                self.first_is_contra = contra;
                return;
            }
            self.spill_first_candidate();
        }
        let lists = self.candidate_lists.as_mut().unwrap();
        if contra {
            lists.contra_candidates.push(t);
        } else {
            lists.candidates.push(t);
        }
    }

    /// Moves the inline candidate into a new box.
    #[cold]
    fn spill_first_candidate(&mut self) {
        let mut lists = Frees::<Box<InferenceCandidates>>::default();
        let first = std::mem::take(&mut self.first_candidate);
        if self.first_is_contra {
            lists.contra_candidates.push(first);
        } else {
            lists.candidates.push(first);
        }
        self.candidate_lists = Some(lists);
    }

    /// Go `info.candidates = nil; info.contraCandidates = nil`.
    #[inline]
    pub fn clear_candidates(&mut self) {
        self.candidate_lists = None;
        self.first_candidate = TypeId::NIL;
    }
}

// Go: checker/checker.go:325 IntraExpressionInferenceSite
#[derive(Clone, Copy, Debug, Default)]
pub struct IntraExpressionInferenceSite {
    pub node: Node,
    pub t: TypeId,
}

// Go: checker/checker.go:364 intrinsicTypeKinds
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

// Go: checker/checker.go:511 IterationTypes
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IterationTypes {
    pub yield_type: TypeId,
    pub return_type: TypeId,
    pub next_type: TypeId,
}

// Go: checker/checker.go:525 IterationTypesResolver
// PORT: Go func fields are `Rc<dyn Fn(&mut Checker, ...)>`. Go
// `*diagnostics.Message` fields are always set by
// `initializeIterationResolvers`, so they are plain `&'static Message`.
#[derive(Clone)]
pub struct IterationTypesResolver {
    pub iterator_symbol_name: String,
    pub get_global_iterator_type: GlobalTypeFn,
    pub get_global_iterable_type: GlobalTypeFn,
    pub get_global_iterable_type_checked: GlobalTypeFn,
    pub get_global_iterable_iterator_type: GlobalTypeFn,
    pub get_global_iterable_iterator_type_checked: GlobalTypeFn,
    pub get_global_iterator_object_type: GlobalTypeFn,
    pub get_global_generator_type: GlobalTypeFn,
    pub get_global_builtin_iterator_types: GlobalTypesFn,
    pub resolve_iteration_type: Rc<dyn Fn(&mut Checker, TypeId, Node) -> TypeId>,
    pub must_have_a_next_method_diagnostic: &'static Message,
    pub must_be_a_method_diagnostic: &'static Message,
    pub must_have_a_value_diagnostic: &'static Message,
}

// Go: checker/checker.go:541 WideningContext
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
    pub siblings: Vec<TypeId>,
    /// Properties occurring in sibling object literals
    pub resolved_properties: Vec<SymbolId>,
    pub child_contexts: FxHashMap<String, Rc<RefCell<WideningContext>>>,
    pub widened_types: FxHashMap<TypeId, TypeId>,
}

// Go: checker/checker.go:550 VarianceStackEntry
#[derive(Clone, Debug, Default)]
pub struct VarianceStackEntry {
    pub symbol: SymbolId,
    pub type_parameters: Vec<TypeId>,
}

// Go: checker/checker.go:555 maxSerializationLevel
pub const MAX_SERIALIZATION_LEVEL: i32 = 2;

// PORT: Go `Program` and `Host` interfaces (checker.go:555-583) are not
// ported as types. The checker reads the installed program through
// `prog()` and the free functions in `program.rs`.

// PORT: Go `map[jsnum.Number]*Type` key. `crate::jsnum::Number` is not `Hash`.
// Go compares float map keys with `==`, so -0 and +0 are one key. NaN never
// matches in Go; `getNumberLiteralType` caches NaN separately, so NaN never
// reaches this key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NumberKey(pub u64);

impl From<Number> for NumberKey {
    fn from(n: Number) -> Self {
        let v = if n.0 == 0.0 { 0.0 } else { n.0 };
        NumberKey(v.to_bits())
    }
}

// PORT: Go `map[jsnum.PseudoBigInt]*Type` key. `crate::jsnum::PseudoBigInt` is
// not `Hash`. Go compares the struct fields, like this key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PseudoBigIntKey {
    pub negative: bool,
    pub base10_value: String,
}

impl From<&PseudoBigInt> for PseudoBigIntKey {
    fn from(v: &PseudoBigInt) -> Self {
        PseudoBigIntKey {
            negative: v.negative,
            base10_value: v.base10_value.clone(),
        }
    }
}

impl From<PseudoBigInt> for PseudoBigIntKey {
    fn from(v: PseudoBigInt) -> Self {
        PseudoBigIntKey {
            negative: v.negative,
            base10_value: v.base10_value,
        }
    }
}

// PORT: Go `symbolTableID` (symbolaccessibility.go:402) is used as a map key
// in a `Checker` field, so its Rust type name is fixed here. The owner of
// symbolaccessibility.go defines its constants and constructors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SymbolTableID(pub u64);

// PORT: type aliases for the Go func-typed `Checker` fields. They are plain
// aliases, so code that spells out the `Rc<dyn Fn ...>` type still matches.
/// Go `func() *Type`.
pub type GlobalTypeFn = Rc<dyn Fn(&mut Checker) -> TypeId>;
/// Go `func() *ast.Symbol`.
pub type GlobalSymbolFn = Rc<dyn Fn(&mut Checker) -> SymbolId>;
/// Go `func() []*Type`.
pub type GlobalTypesFn = Rc<dyn Fn(&mut Checker) -> Vec<TypeId>>;
/// Go `func(*Type) bool`.
pub type TypeTestFn = Rc<dyn Fn(&mut Checker, TypeId) -> bool>;
/// Go `func(*ast.Symbol, *ast.Symbol) int`.
pub type CompareSymbolsFn = Rc<dyn Fn(&mut Checker, SymbolId, SymbolId) -> i32>;
/// Go `func([]*ast.Symbol, []*ast.Symbol) int`.
pub type CompareSymbolChainsFn = Rc<dyn Fn(&mut Checker, &[SymbolId], &[SymbolId]) -> i32>;

// PORT: placeholders for Go func fields before `NewChecker` assigns them.
// Calling one panics, like calling a nil Go func.
fn nil_global_type_fn() -> GlobalTypeFn {
    Rc::new(|_: &mut Checker| -> TypeId { panic!("call of nil func") })
}

fn nil_global_symbol_fn() -> GlobalSymbolFn {
    Rc::new(|_: &mut Checker| -> SymbolId { panic!("call of nil func") })
}

fn nil_type_test_fn() -> TypeTestFn {
    Rc::new(|_: &mut Checker, _: TypeId| -> bool { panic!("call of nil func") })
}

fn nil_compare_symbols_fn() -> CompareSymbolsFn {
    Rc::new(|_: &mut Checker, _: SymbolId, _: SymbolId| -> i32 { panic!("call of nil func") })
}

fn nil_compare_symbol_chains_fn() -> CompareSymbolChainsFn {
    Rc::new(|_: &mut Checker, _: &[SymbolId], _: &[SymbolId]| -> i32 { panic!("call of nil func") })
}

fn nil_type_comparer() -> TypeComparer {
    Rc::new(
        |_: &mut Checker, _: TypeId, _: TypeId, _: bool| -> Ternary { panic!("call of nil func") },
    )
}

fn nil_evaluator() -> Evaluator {
    Rc::new(|_: &mut Checker, _: Node, _: Node| -> EvaluatorResult { panic!("call of nil func") })
}

// PORT: stands for a nil `*IterationTypesResolver`. Every func field panics.
// The message fields need some `&'static Message`; Go never reads them from
// a nil resolver, so the values are never observed.
fn nil_iteration_types_resolver() -> Rc<IterationTypesResolver> {
    Rc::new(IterationTypesResolver {
        iterator_symbol_name: String::new(),
        get_global_iterator_type: nil_global_type_fn(),
        get_global_iterable_type: nil_global_type_fn(),
        get_global_iterable_type_checked: nil_global_type_fn(),
        get_global_iterable_iterator_type: nil_global_type_fn(),
        get_global_iterable_iterator_type_checked: nil_global_type_fn(),
        get_global_iterator_object_type: nil_global_type_fn(),
        get_global_generator_type: nil_global_type_fn(),
        get_global_builtin_iterator_types: Rc::new(|_: &mut Checker| -> Vec<TypeId> {
            panic!("call of nil func")
        }),
        resolve_iteration_type: Rc::new(|_: &mut Checker, _: TypeId, _: Node| -> TypeId {
            panic!("call of nil func")
        }),
        must_have_a_next_method_diagnostic: diag::An_iterator_must_have_a_next_method,
        must_be_a_method_diagnostic: diag::The_0_property_of_an_iterator_must_be_a_method,
        must_have_a_value_diagnostic:
            diag::The_type_returned_by_the_0_method_of_an_iterator_must_have_a_value_property,
    })
}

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
}

impl ActiveMapperCache {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plain.is_empty() && self.aliased.is_empty()
    }

    #[inline]
    pub fn clear(&mut self) {
        self.plain.clear();
        self.aliased.clear();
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

// Checker

// Go: checker/checker.go:588 Checker
// PORT: Go fields keep their order and snake names. Differences:
// - `program Program` is `&'static GoProgram` (the installed `prog()`).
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
    pub program: &'static GoProgram,
    pub compiler_options: &'static CompilerOptions,
    pub files: Vec<Node>,
    /// Not in Go: a file of the program is a JS file.
    pub has_js_files: bool,
    pub file_index_map: FxHashMap<Node, i32>,
    pub compare_symbols: CompareSymbolsFn,
    pub compare_symbol_chains: CompareSymbolChainsFn,
    pub type_count: u32,
    pub symbol_count: u32,
    pub signature_count: u32,
    /// Go `LocalTypeParameters()` of each class: Go returns the same slice on
    /// every call (`class_local_type_parameters`).
    pub class_local_type_parameters: HMap<TypeId, List<TypeId>>,
    /// Go `UnionType.constituentMap`, by union type (`get_key_property_name`).
    pub constituent_maps: FxHashMap<TypeId, HMap<TypeId, TypeId>>,
    /// Go `StructuredType.objectTypeWithoutAbstractConstructSignatures`, by
    /// type. Only the node builder fills it.
    pub object_type_without_abstract_construct_signatures: FxHashMap<TypeId, TypeId>,
    pub total_instantiation_count: u32,
    /// Fast mode (`program/fast_check.rs`), not in Go. True when a limit
    /// decided a result since the check of the current file started, or would
    /// in a checker that knew less (`Checker::reach_limit`).
    pub limit_decides: bool,
    /// As `limit_decides`: the first file that asked for a value decided a
    /// result (`Checker::first_decides`).
    pub first_file_decides: std::cell::Cell<bool>,
    /// As `limit_decides`: a value needed itself, so its type depends on
    /// where the cycle started (`Checker::cycle_decides`).
    pub cycle_decides: bool,
    /// Not in Go. Set once at creation.
    pub shared_rules: SharedRules,
    /// Not in Go: the tables that `get_resolved_members_or_exports_of_symbol`
    /// makes now. For `cycle_decides` and `merge_can_follow`.
    pub open_tables: Vec<(SymbolId, MembersOrExportsResolutionKind)>,
    /// PERF (identmatch1, not in Go): the count of member resolves of
    /// anonymous object types (ObjectFlags `ANONYMOUS`, so also reverse
    /// mapped types) that ended with an empty resolved type. Go's
    /// IsEmptyAnonymousObjectType (checker.go:27077) reads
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
    /// PERF (constvar1, not in Go): see `ConstTypeVariableMemo`.
    pub(crate) const_type_variable_memo: crate::checker::checker_p15::ConstTypeVariableMemo,
    pub inline_level: i32,
    pub serialization_level: i32,
    pub current_node: Node,
    /// The file that `check_source_file` checks now, or nil. Not in Go.
    pub checking_file: Node,
    pub variance_type_parameter: TypeId,
    pub language_version: ScriptTarget,
    pub module_kind: ModuleKind,
    pub module_resolution_kind: ModuleResolutionKind,
    pub is_inference_partially_blocked: bool,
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
    pub emit_resolver: Option<Rc<crate::checker::emit_resolver_p1::EmitResolver>>,
    pub was_canceled: bool,
    pub array_variances: List<VarianceFlags>,
    pub globals: SymbolTable,
    pub evaluate: Evaluator,
    pub string_literal_types: FlatMap<Name, TypeId>,
    /// The types of long texts (`get_type_of_literal_text`), by `text_key`.
    pub long_string_literal_types: CacheKeyMap<TypeId>,
    pub number_literal_types: FxHashMap<NumberKey, TypeId>,
    pub nan_type: TypeId,
    pub bigint_literal_types: FxHashMap<PseudoBigIntKey, TypeId>,
    pub enum_literal_types: FxHashMap<EnumLiteralKey, TypeId>,
    pub enum_nan_literal_types: FxHashMap<SymbolId, TypeId>,
    pub indexed_access_types: CacheKeyMap<TypeId>,
    pub template_literal_types: CacheKeyMap<TypeId>,
    pub string_mapping_types: FxHashMap<StringMappingKey, TypeId>,
    pub unique_es_symbol_types: FxHashMap<SymbolId, TypeId>,
    pub this_expando_kinds: FxHashMap<SymbolId, ThisAssignmentDeclarationKind>,
    pub this_expando_locations: FxHashMap<SymbolId, Node>,
    pub subtype_reduction_cache: LazyMap<CacheHashKey, Vec<TypeId>>,
    pub cached_types: LazyFlatMap<CachedTypeKey, TypeId>,
    /// Who asked for the type of `import()`, by the type of the module
    /// (`SharedRules::creators`).
    pub import_defaults: FxHashMap<TypeId, ImportDefault>,
    pub cached_signatures: LazyFlatMap<CachedSignatureKey, SignatureId>,
    pub undefined_properties: FxHashMap<SymbolId, SymbolId>,
    pub narrowed_types: LazyMap<NarrowedTypeKey, TypeId>,
    pub assignment_reduced_types: LazyMap<AssignmentReducedKey, TypeId>,
    pub discriminated_contextual_types: LazyMap<DiscriminatedContextualTypeKey, TypeId>,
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
    pub instantiation_expression_types: LazyMap<InstantiationExpressionKey, TypeId>,
    pub substitution_types: FxHashMap<SubstitutionTypeKey, TypeId>,
    pub reverse_mapped_cache: LazyMap<ReverseMappedTypeKey, TypeId>,
    pub reverse_homomorphic_mapped_cache: LazyMap<ReverseMappedTypeKey, TypeId>,
    pub iteration_types_cache: LazyMap<IterationTypesKey, IterationTypes>,
    pub marker_types: HSet<TypeId>,
    pub resolving_explicit_type_of_symbol: FxHashSet<SymbolId>,
    // Go: checker/checker.go:653 constructorOrFunctionChecked (ts#64739)
    pub constructor_or_function_checked: FxHashSet<SymbolId>,
    pub undefined_symbol: SymbolId,
    pub arguments_symbol: SymbolId,
    pub require_symbol: SymbolId,
    pub unknown_symbol: SymbolId,
    pub unresolved_symbols: FxHashMap<String, SymbolId>,
    pub error_types: CacheKeyMap<TypeId>,
    pub global_this_symbol: SymbolId,
    pub symbol_table_alias_cache: FxHashMap<SymbolTableID, Vec<SymbolId>>,
    pub class_expression_name_tables: FxHashMap<Node, SymbolTable>,
    /// PORT: port-only memo of the spelling suggestion from the globals
    /// table, by name id and meaning (`get_suggestion_for_symbol_name_lookup`),
    /// with the `merge_version` from before its scan. Read and filled only
    /// when `globals_complete` is set.
    pub global_spelling_suggestions: FxHashMap<(u32, SymbolFlags), (u64, GlobalSpellingSuggestion)>,
    /// PORT: port-only. Set at the end of `initialize_checker`. After that,
    /// nothing adds names to the globals table or removes them.
    pub globals_complete: bool,
    pub tuple_types: CacheKeyMap<TypeId>,
    pub union_types: CacheKeyMap<TypeId>,
    pub union_of_union_types: LazyMap<UnionOfUnionKey, TypeId>,
    /// PERF (unionmemo1, not in Go): see `UnionCalls`.
    pub(crate) union_calls: crate::checker::checker_p28::UnionCalls,
    /// PERF (not in Go): see `union_runs`.
    pub(crate) type_order: crate::checker::union_runs::TypeOrder,
    pub intersection_types: LazyCacheKeyMap<TypeId>,
    pub properties_types: LazyMap<PropertiesTypesKey, TypeId>,
    pub diagnostics: DiagnosticsCollection,
    pub suggestion_diagnostics: DiagnosticsCollection,
    pub merged_symbols: FxHashMap<SymbolId, SymbolId>,
    /// Not in Go: the interfaces and classes of `Checker::shares_late_members`.
    pub merged_twice: Vec<SymbolId>,
    // Go N' checker.go:673 mergedExportsChecked (ts#64566)
    pub merged_exports_checked: FxHashSet<SymbolId>,
    pub factory: NodeFactory,
    /// All link stores of Go (`links.rs`).
    pub links: crate::checker::links::Links,
    // ts#64469, Go N' checker.go:701. Go nil is `None`.
    pub external_module_containers:
        Option<Frees<Box<crate::checker::symbol_accessibility::ExternalModuleContainerIndex>>>,
    pub pattern_for_type: FxHashMap<TypeId, Node>,
    pub context_free_types: LazyMap<Node, TypeId>,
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
    pub reliability_flags: RelationComparisonResult,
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
    pub cached_arguments_referenced: FxHashMap<Node, bool>,
    pub enum_number_index_info: IndexInfoId,
    pub any_base_type_index_info: IndexInfoId,
    pub pattern_ambient_modules: Vec<PatternAmbientModule>,
    /// PORT: the Go bytes (`go_string_bytes`) of the prefix and suffix of each
    /// `pattern_ambient_modules` entry, in the same order. Written with the list
    /// (checker_p02 `initialize_checker` and `merge_pattern_ambient_modules`), so a
    /// pattern test does not convert them again.
    pub pattern_ambient_module_go_bytes: Vec<(Vec<u8>, Vec<u8>)>,
    pub pattern_ambient_module_augmentations: SymbolTable,
    pub pattern_ambient_module_augmentation_targets: SymbolTable,
    pub module_import_attributes_types: FxHashMap<SymbolId, TypeId>,
    pub global_object_type: TypeId,
    pub global_function_type: TypeId,
    pub global_callable_function_type: TypeId,
    pub global_newable_function_type: TypeId,
    /// PERF: `get_property_of_type_ex`'s filters of the member
    /// names of the 4 types above (`augment_lookups_miss`). A type's filter
    /// is built when its members are set (`augment_members_set`), dropped
    /// at the base types reset (`drop_augment_filter_of`), and built again
    /// after each module augmentation merge (`rebuild_augment_filters`).
    pub augment_filters: AugmentFilters,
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
    pub deferred_global_import_meta_expression_type: TypeId,
    pub contextual_binding_patterns: Vec<Node>,
    pub empty_string_type: TypeId,
    pub zero_type: TypeId,
    pub zero_big_int_type: TypeId,
    pub typeof_type: TypeId,
    pub type_resolutions: Vec<TypeResolution>,
    pub resolution_start: i32,
    pub variance_stack: Vec<VarianceStackEntry>,
    pub ordered_variances: OrderedVariances,
    pub call_resolution_stack: Vec<Node>,
    /// Go `*int`; nil is `None`.
    pub apparent_argument_count: Option<i32>,
    pub last_get_combined_node_flags_node: Node,
    pub last_get_combined_node_flags_result: NodeFlags,
    pub last_get_combined_modifier_flags_node: Node,
    pub last_get_combined_modifier_flags_result: ModifierFlags,
    pub freeinference_state: Option<Rc<RefCell<InferenceState>>>,
    pub flow_loop_cache: LazyMap<FlowLoopKey, TypeId>,
    pub flow_loop_stack: Vec<FlowLoopInfo>,
    pub shared_flows: Vec<SharedFlow>,
    pub antecedent_types: Vec<TypeId>,
    pub flow_analysis_disabled: bool,
    pub flow_invocation_count: i32,
    pub flow_type_cache: FxHashMap<Node, TypeId>,
    pub last_flow_node: FlowNodeId,
    pub last_flow_node_reachable: bool,
    /// PORT: has no reachable flow node with the bit of this checker.
    pub flow_node_reachable: FxHashMap<FlowNodeId, bool>,
    /// The bit of this checker in the flow nodes (`ast/flow.rs`).
    pub(crate) flow_bit: FlowFlags,
    /// The number of `get_effects_signature` calls that look for a signature.
    pub(crate) effects_lookups: u32,
    pub flow_node_post_super: LazyMap<FlowNodeId, bool>,
    pub renamed_binding_elements_in_types: Vec<Node>,
    pub contextual_infos: Vec<ContextualInfo>,
    /// PERF, not in Go: the cached entry that the last change of
    /// `contextual_infos` popped, or the zero value.
    pub popped_contextual_info: ContextualInfo,
    pub inference_context_infos: Vec<InferenceContextInfo>,
    pub awaited_type_stack: Vec<TypeId>,
    pub reverse_mapped_source_stack: Vec<TypeId>,
    pub reverse_mapped_target_stack: Vec<TypeId>,
    pub reverse_expanding_flags: ExpandingFlags,
    pub free_relater: Option<Rc<RefCell<Relater>>>,
    pub subtype_relation: Rc<RefCell<Relation>>,
    pub strict_subtype_relation: Rc<RefCell<Relation>>,
    pub assignable_relation: Rc<RefCell<Relation>>,
    pub comparable_relation: Rc<RefCell<Relation>>,
    pub identity_relation: Rc<RefCell<Relation>>,
    pub enum_relation: LazyMap<EnumRelationKey, RelationComparisonResult>,
    pub get_global_es_symbol_type: GlobalTypeFn,
    pub get_global_big_int_type: GlobalTypeFn,
    pub get_global_import_meta_type: GlobalTypeFn,
    pub get_global_import_attributes_type: GlobalTypeFn,
    pub get_global_import_attributes_type_checked: GlobalTypeFn,
    pub get_global_non_nullable_type_alias_or_nil: GlobalSymbolFn,
    pub get_global_extract_symbol: GlobalSymbolFn,
    pub get_global_disposable_type: GlobalTypeFn,
    pub get_global_async_disposable_type: GlobalTypeFn,
    pub get_global_awaited_symbol: GlobalSymbolFn,
    pub get_global_awaited_symbol_or_nil: GlobalSymbolFn,
    pub get_global_na_n_symbol_or_nil: GlobalSymbolFn,
    pub get_global_record_symbol: GlobalSymbolFn,
    pub get_global_template_strings_array_type: GlobalTypeFn,
    pub get_global_es_symbol_constructor_symbol_or_nil: GlobalSymbolFn,
    pub get_global_es_symbol_constructor_type_symbol_or_nil: GlobalSymbolFn,
    pub get_global_import_call_options_type: GlobalTypeFn,
    pub get_global_import_call_options_type_checked: GlobalTypeFn,
    pub get_global_promise_type: GlobalTypeFn,
    pub get_global_promise_type_checked: GlobalTypeFn,
    pub get_global_promise_like_type: GlobalTypeFn,
    // ts#63915, Go N' checker.go:854
    pub get_global_abstract_module_source_type: GlobalTypeFn,
    pub get_global_promise_constructor_symbol: GlobalSymbolFn,
    pub get_global_promise_constructor_symbol_or_nil: GlobalSymbolFn,
    pub get_global_omit_symbol: GlobalSymbolFn,
    pub get_global_no_infer_symbol_or_nil: GlobalSymbolFn,
    pub get_global_iterator_type: GlobalTypeFn,
    pub get_global_iterable_type: GlobalTypeFn,
    pub get_global_iterable_type_checked: GlobalTypeFn,
    pub get_global_iterable_iterator_type: GlobalTypeFn,
    pub get_global_iterable_iterator_type_checked: GlobalTypeFn,
    pub get_global_iterator_object_type: GlobalTypeFn,
    pub get_global_generator_type: GlobalTypeFn,
    pub get_global_async_iterator_type: GlobalTypeFn,
    pub get_global_async_iterable_type: GlobalTypeFn,
    pub get_global_async_iterable_type_checked: GlobalTypeFn,
    pub get_global_async_iterable_iterator_type: GlobalTypeFn,
    pub get_global_async_iterable_iterator_type_checked: GlobalTypeFn,
    pub get_global_async_iterator_object_type: GlobalTypeFn,
    pub get_global_async_generator_type: GlobalTypeFn,
    pub get_global_iterator_yield_result_type: GlobalTypeFn,
    pub get_global_iterator_return_result_type: GlobalTypeFn,
    pub get_global_typed_property_descriptor_type: GlobalTypeFn,
    pub get_global_class_decorator_context_type: GlobalTypeFn,
    pub get_global_class_method_decorator_context_type: GlobalTypeFn,
    pub get_global_class_getter_decorator_context_type: GlobalTypeFn,
    pub get_global_class_setter_decorator_context_type: GlobalTypeFn,
    /// Go field with a typo; Go never assigns it.
    pub get_global_class_accessor_decorator_contxt_type: GlobalTypeFn,
    pub get_global_class_accessor_decorator_context_type: GlobalTypeFn,
    pub get_global_class_accessor_decorator_target_type: GlobalTypeFn,
    pub get_global_class_accessor_decorator_result_type: GlobalTypeFn,
    pub get_global_class_field_decorator_context_type: GlobalTypeFn,
    /// Go `*IterationTypesResolver`. PORT: not an `Option`; Go reads these
    /// only after `initializeIterationResolvers`, so a placeholder whose func
    /// fields panic (see `nil_iteration_types_resolver`) stands for nil.
    pub sync_iteration_types_resolver: Rc<IterationTypesResolver>,
    pub async_iteration_types_resolver: Rc<IterationTypesResolver>,
    pub is_primitive_or_object_or_empty_type: TypeTestFn,
    pub contains_missing_type: TypeTestFn,
    // PORT: Go field `couldContainTypeVariables` is the `#[inline]` method
    // `Checker::could_contain_type_variables` (fnfields.rs), not a stored fn.
    pub is_string_index_signature_only_type: TypeTestFn,
    pub compare_types_assignable: TypeComparer,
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
    pub reported_unreachable_nodes: FxHashSet<Node>,
    pub non_existent_properties: FxHashSet<NonExistentPropertyKey>,
    pub deferred_diagnostic_callbacks: Vec<Rc<dyn Fn(&mut Checker)>>,
    /// Go `typeToStringNodeBuilder` (`getNodeBuilder` caches it).
    pub type_to_string_nodebuilder: Option<Rc<RefCell<NodeBuilder>>>,
    /// PORT: not in Go. Reusable buffers of `get_named_members`.
    pub(crate) named_members_scratch: crate::checker::checker_p24::NamedMembersScratch,
    /// PERF: not in Go. The `(symbol, enclosing declaration)` calls of
    /// `get_alternative_containing_modules` whose import loop found nothing.
    pub(crate) alternative_module_import_misses: FxHashSet<(SymbolId, Node)>,
    /// PERF: not in Go. The searches of `get_alias_for_symbol_in_container`:
    /// for an exports table and a symbol, the `merge_version` from before the
    /// search and what it found.
    pub(crate) aliases_in_exports: FxHashMap<(SymbolTable, SymbolId), (u64, SymbolId)>,
    /// Go `memberLayoutCache` (ts#64915).
    pub(crate) member_layouts: crate::checker::member_layout::MemberLayouts,
    /// By `Properties::id` (`pair_properties`).
    pub(crate) long_lists: FxHashMap<u32, crate::checker::relater_p2::LongList>,
    /// PERF: not in Go. See `MatchingReferenceMemo`.
    pub(crate) matching_reference_memo: crate::checker::flow_p2::MatchingReferenceMemo,
    /// The index and state of the flow walk skip (flow_skip.rs).
    pub flow_skip: crate::checker::flow_skip::FlowSkip,
    pub infer_memo: crate::checker::infer_memo::InferMemo,
    pub managed_memo: crate::checker::managed_memo::ManagedMemo,
    /// PERF: not in Go. Counts the merges (`merge_symbol` and
    /// `record_merged_symbol`), so a memo of a merged symbol or of the flags
    /// a merge adds knows when to read them again (`MatchingReferenceMemo`,
    /// `global_spelling_suggestions`, `aliases_in_exports`).
    pub(crate) merge_version: u64,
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
    /// nevfast1: `GOPORT_FAST_NEVER_ORDER=1` (`fast_never_order_from_env`).
    /// Not in Go. Set once at creation; on, `some_property_reduces_to_never`
    /// tests the names in the port's faster order.
    pub(crate) fast_never_order: bool,
    /// The number of types that the start made, 0 before its end.
    pub(crate) start_type_count: u32,
    /// How many types there were when the check of this file began. 0 in the
    /// first file of a checker, and without shared rules
    /// (`Checker::is_of_this_file`).
    pub file_start: u32,
    /// The number of the first symbol that the check of this file made. 0 as
    /// `file_start`.
    pub file_start_symbol: u32,
    pub has_checked_file: bool,
    /// Rule `known`: the types that this file asked for by
    /// getRestrictiveInstantiation.
    pub restrictive_in_file: FxHashSet<TypeId>,
    /// Rule `depth`: the types whose base constraint this file computed, and
    /// what they have after its check. A value that a cut can have decided is
    /// only for this file.
    pub constraints_of_file: FxHashMap<TypeId, (TypeId, u8)>,
    /// Rule `known`: the conditional types that have no distributive
    /// constraint only because of `restrictive_in_file`.
    pub unconstrained_in_file: Vec<TypeId>,
    pub file_in_check: Node,
    /// This is the second check of the file, by a new checker, after a sign
    /// in the first one (`fast_check.rs`). The imports that decide came before
    /// it, so all orders and values are those of Go.
    pub checks_again: bool,
    /// The check of a file ends at the first sign (`first_decides`).
    pub stops_at_sign: bool,
    /// The values that `note_doubt` noted in this file.
    pub doubts: std::cell::RefCell<Vec<Doubt>>,
    /// How many values are in evaluation, with the one that `note_doubt` noted
    /// last. 0 when it is done.
    pub doubt_level: std::cell::Cell<usize>,
    /// The files that decide the first sign of this file. The second check of
    /// this file comes after the check of those that are before it.
    pub deciding_imports: std::cell::RefCell<Vec<Node>>,
    /// The declarations of private members that another file uses, and that
    /// file (`use_in_other_file`).
    pub uses: Vec<(Node, Node)>,
    /// The type references of other files whose type arguments this checker
    /// did not check (`check_type_reference_or_import`), with the value that
    /// `total_instantiation_count` had when `instantiation_count` was 0.
    pub left_out: Vec<(Node, u32)>,
    /// Those of this file whose check needed `MANY_INSTANTIATIONS`.
    pub costly_nodes: Vec<Node>,
    /// The instantiations of all statements that needed `MANY_INSTANTIATIONS`
    /// or more. The second number has only those of the files before this one.
    pub costly_statements: (u32, u32),
    /// The enums whose values are computed now (`compute_enum_member_values`).
    pub open_enums: Vec<Node>,
    /// The check of this file made a type that keeps an order of this file.
    /// The next file needs a new checker (`fast_check.rs`).
    pub leaves_order: std::cell::Cell<bool>,
    /// The results with `RelationComparisonResult::READS_ORDER`.
    pub relations_of_file: Vec<(RelationKind, RelationKey)>,
    /// `READS_ORDER`, and with the rule `failures` also `FAILED` when this
    /// checker has checked other files: the bits of a relation result that the
    /// rules note.
    pub noted_results: RelationComparisonResult,
    pub failures: Failures,
    /// `u32::MAX` with the rule `nesting`, else 0. Go counts a type of a stack
    /// when it is newer than the one before it (relater.go:783). The hot loops
    /// count also a type with this number or less, and `Checker::nesting`
    /// decides.
    pub counted_number: u32,
    /// How many levels of a stack were not sure in this file (`Checker::nesting`).
    pub unsure_levels: u32,
    /// The results of `Checker::last_file_of`.
    pub last_files: std::cell::RefCell<FxHashMap<TypeId, Node>>,
    /// The number of types that this call of `get_spread_type` or
    /// `get_rest_type` has made (`MadeFrom::place`).
    pub(crate) made_types: u32,
    /// Go `freePropertyCounts` (checker.go:694): the empty count maps that
    /// `some_property_reduces_to_never` reuses
    /// (`get_temporary_property_counts`).
    pub(crate) free_property_counts: Vec<crate::checker::checker_p24::TemporaryPropertyCounts>,

    /// The memory of the types, signatures, mappers and other objects that
    /// this checker makes. Go allocates each with `new`.
    pub heap: Bump,
    /// Go `ObjectType.instantiations` and `TypeAliasLinks.instantiations` of
    /// every target, by `instantiation_key`.
    pub instantiations: LazyCacheKeyMap<Instantiation>,
    /// Go `DeferredTypeMapper.targets`, by `MapperData::Deferred`.
    pub deferred_mapper_targets: Vec<Vec<crate::checker::mapper::DeferredTypeFn>>,
    /// Go `FunctionTypeMapper.fn`, by `MapperData::Function`.
    pub mapper_functions: Vec<crate::checker::mapper::TypeMapperFn>,
    pub inference_contexts: ChunkedArena<InferenceContext>,

    /// Go `tracer *Tracer` (checker.go:897): optional tracer for trace
    /// events and type recording (for --generateTrace). None is Go nil.
    pub tracer: Option<crate::tracing::Tracer>,

    /// Effect-TS/tsgo patch 023 `EffectLinks`: the Effect type parser caches
    /// (`effect::typeparser`). None until a rule first runs.
    pub effect_links: Option<Box<crate::effect::typeparser::EffectLinks>>,
    /// Effect-TS/tsgo patches 002 and 004 `SourceFileLinks.relationErrors`:
    /// the relation errors of each source file, for Effect rules. Kept only
    /// when the program has Effect diagnostics options.
    pub effect_relation_errors: FxHashMap<Node, Vec<crate::effect::RelationError>>,
    /// Rust-only: the work stack of `check_binary_like_expression` (issue
    /// #99). Go checks each operand that is a BinaryExpression by
    /// recursion; here it gets a frame. Empty between checks, and it keeps
    /// the memory of at most `KEEP_BINARY_FRAMES` frames (checker_p14.rs).
    pub binary_frames: Vec<CheckBinaryFrame>,
}

impl Checker {
    #[must_use]
    pub fn inference_context(&self, c: InferenceContextId) -> &InferenceContext {
        debug_assert!(c.is_some(), "nil inference context dereference");
        &self.inference_contexts[c.index()]
    }

    pub fn inference_context_mut(&mut self, c: InferenceContextId) -> &mut InferenceContext {
        debug_assert!(c.is_some(), "nil inference context dereference");
        &mut self.inference_contexts[c.index()]
    }

    /// Frees the large tables that a drop of the checker leaves in the wasm
    /// module: those in an `Rc`, whose drop does nothing there
    /// (scripts/wasm/std.patch).
    #[cfg(target_family = "wasm")]
    pub(crate) fn free_shared_tables(&mut self) {
        for relation in [
            &self.subtype_relation,
            &self.strict_subtype_relation,
            &self.assignable_relation,
            &self.comparable_relation,
            &self.identity_relation,
        ] {
            relation.take();
        }
    }
}

// Go: checker/checker.go:936 NewChecker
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
    pub fn new(checker_index: usize) -> Checker {
        bind_all();
        let program = prog();
        let compiler_options = &program.options;
        let files: Vec<Node> = program.source_files().map(|f| f.root).collect();
        let file_index_map = create_file_index_map(&files);
        let links = crate::checker::links::Links::default();
        let flow_bit = crate::ast::checker_bit(links.number());
        let mut c = Checker {
            id: u32::try_from(checker_index + 1).expect("checker id overflow"),
            program,
            compiler_options,
            files,
            has_js_files: false,
            file_index_map,
            compare_symbols: nil_compare_symbols_fn(),
            compare_symbol_chains: nil_compare_symbol_chains_fn(),
            type_count: 0,
            symbol_count: 0,
            signature_count: 0,
            class_local_type_parameters: HMap::new(),
            constituent_maps: FxHashMap::default(),
            object_type_without_abstract_construct_signatures: FxHashMap::default(),
            total_instantiation_count: 0,
            limit_decides: false,
            first_file_decides: std::cell::Cell::new(false),
            cycle_decides: false,
            shared_rules: SharedRules::of_mode(),
            open_tables: Vec::new(),
            empty_anonymous_resolves: 0,
            instantiation_count: 0,
            instantiation_stack: Vec::new(),
            deepest_instantiation: 100,
            conditional_constraint_depth: 0,
            const_type_variable_memo: Default::default(),
            inline_level: 0,
            serialization_level: 0,
            current_node: Node::NIL,
            checking_file: Node::NIL,
            variance_type_parameter: TypeId::NIL,
            language_version: compiler_options.get_emit_script_target(),
            module_kind: compiler_options.get_emit_module_kind(),
            module_resolution_kind: compiler_options.get_module_resolution_kind(),
            is_inference_partially_blocked: false,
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
            emit_resolver: None,
            was_canceled: false,
            array_variances: List::NIL,
            globals: SymbolTable::NIL,
            evaluate: nil_evaluator(),
            string_literal_types: FlatMap::default(),
            long_string_literal_types: CacheKeyMap::default(),
            number_literal_types: FxHashMap::default(),
            nan_type: TypeId::NIL,
            bigint_literal_types: FxHashMap::default(),
            enum_literal_types: FxHashMap::default(),
            enum_nan_literal_types: FxHashMap::default(),
            indexed_access_types: CacheKeyMap::default(),
            template_literal_types: CacheKeyMap::default(),
            string_mapping_types: FxHashMap::default(),
            unique_es_symbol_types: FxHashMap::default(),
            this_expando_kinds: FxHashMap::default(),
            this_expando_locations: FxHashMap::default(),
            subtype_reduction_cache: Default::default(),
            cached_types: Default::default(),
            import_defaults: FxHashMap::default(),
            cached_signatures: Default::default(),
            undefined_properties: FxHashMap::default(),
            narrowed_types: Default::default(),
            assignment_reduced_types: Default::default(),
            discriminated_contextual_types: Default::default(),
            resolved_specifiers: FxHashMap::default(),
            applicable_index_infos: FlatMap::default(),
            members_in_progress: 0,
            instantiation_expression_types: Default::default(),
            substitution_types: FxHashMap::default(),
            reverse_mapped_cache: Default::default(),
            reverse_homomorphic_mapped_cache: Default::default(),
            iteration_types_cache: Default::default(),
            marker_types: HSet::new(),
            resolving_explicit_type_of_symbol: FxHashSet::default(),
            constructor_or_function_checked: FxHashSet::default(),
            undefined_symbol: SymbolId::NIL,
            arguments_symbol: SymbolId::NIL,
            require_symbol: SymbolId::NIL,
            unknown_symbol: SymbolId::NIL,
            unresolved_symbols: FxHashMap::default(),
            error_types: CacheKeyMap::default(),
            global_this_symbol: SymbolId::NIL,
            symbol_table_alias_cache: FxHashMap::default(),
            class_expression_name_tables: FxHashMap::default(),
            global_spelling_suggestions: FxHashMap::default(),
            globals_complete: false,
            tuple_types: CacheKeyMap::default(),
            union_types: CacheKeyMap::default(),
            union_of_union_types: Default::default(),
            union_calls: Default::default(),
            type_order: Default::default(),
            intersection_types: Default::default(),
            properties_types: Default::default(),
            diagnostics: DiagnosticsCollection::default(),
            suggestion_diagnostics: DiagnosticsCollection::default(),
            merged_symbols: FxHashMap::default(),
            merged_twice: Vec::new(),
            merged_exports_checked: FxHashSet::default(),
            // Go leaves `factory` as the zero `ast.NodeFactory`.
            factory: NodeFactory::new(),
            links,
            external_module_containers: None,
            pattern_for_type: FxHashMap::default(),
            context_free_types: Default::default(),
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
            reliability_flags: RelationComparisonResult::default(),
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
            cached_arguments_referenced: FxHashMap::default(),
            enum_number_index_info: IndexInfoId::NIL,
            any_base_type_index_info: IndexInfoId::NIL,
            pattern_ambient_modules: Vec::new(),
            pattern_ambient_module_go_bytes: Vec::new(),
            pattern_ambient_module_augmentations: SymbolTable::NIL,
            pattern_ambient_module_augmentation_targets: SymbolTable::NIL,
            module_import_attributes_types: FxHashMap::default(),
            global_object_type: TypeId::NIL,
            global_function_type: TypeId::NIL,
            global_callable_function_type: TypeId::NIL,
            global_newable_function_type: TypeId::NIL,
            augment_filters: Default::default(),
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
            deferred_global_import_meta_expression_type: TypeId::NIL,
            contextual_binding_patterns: Vec::new(),
            empty_string_type: TypeId::NIL,
            zero_type: TypeId::NIL,
            zero_big_int_type: TypeId::NIL,
            typeof_type: TypeId::NIL,
            type_resolutions: Vec::new(),
            resolution_start: 0,
            variance_stack: Vec::new(),
            ordered_variances: OrderedVariances::default(),
            call_resolution_stack: Vec::new(),
            apparent_argument_count: None,
            last_get_combined_node_flags_node: Node::NIL,
            last_get_combined_node_flags_result: NodeFlags::default(),
            last_get_combined_modifier_flags_node: Node::NIL,
            last_get_combined_modifier_flags_result: ModifierFlags::default(),
            freeinference_state: None,
            flow_loop_cache: Default::default(),
            flow_loop_stack: Vec::new(),
            shared_flows: Vec::new(),
            antecedent_types: Vec::new(),
            flow_analysis_disabled: false,
            flow_invocation_count: 0,
            flow_type_cache: FxHashMap::default(),
            last_flow_node: FlowNodeId::NIL,
            last_flow_node_reachable: false,
            flow_node_reachable: Default::default(),
            flow_bit,
            effects_lookups: 0,
            flow_node_post_super: Default::default(),
            renamed_binding_elements_in_types: Vec::new(),
            contextual_infos: Vec::new(),
            popped_contextual_info: ContextualInfo::default(),
            inference_context_infos: Vec::new(),
            awaited_type_stack: Vec::new(),
            reverse_mapped_source_stack: Vec::new(),
            reverse_mapped_target_stack: Vec::new(),
            reverse_expanding_flags: ExpandingFlags::default(),
            free_relater: None,
            subtype_relation: Rc::new(RefCell::new(Relation::default())),
            strict_subtype_relation: Rc::new(RefCell::new(Relation::default())),
            assignable_relation: Rc::new(RefCell::new(Relation::default())),
            comparable_relation: Rc::new(RefCell::new(Relation::default())),
            identity_relation: Rc::new(RefCell::new(Relation::default())),
            enum_relation: Default::default(),
            get_global_es_symbol_type: nil_global_type_fn(),
            get_global_big_int_type: nil_global_type_fn(),
            get_global_import_meta_type: nil_global_type_fn(),
            get_global_import_attributes_type: nil_global_type_fn(),
            get_global_import_attributes_type_checked: nil_global_type_fn(),
            get_global_non_nullable_type_alias_or_nil: nil_global_symbol_fn(),
            get_global_extract_symbol: nil_global_symbol_fn(),
            get_global_disposable_type: nil_global_type_fn(),
            get_global_async_disposable_type: nil_global_type_fn(),
            get_global_awaited_symbol: nil_global_symbol_fn(),
            get_global_awaited_symbol_or_nil: nil_global_symbol_fn(),
            get_global_na_n_symbol_or_nil: nil_global_symbol_fn(),
            get_global_record_symbol: nil_global_symbol_fn(),
            get_global_template_strings_array_type: nil_global_type_fn(),
            get_global_es_symbol_constructor_symbol_or_nil: nil_global_symbol_fn(),
            get_global_es_symbol_constructor_type_symbol_or_nil: nil_global_symbol_fn(),
            get_global_import_call_options_type: nil_global_type_fn(),
            get_global_import_call_options_type_checked: nil_global_type_fn(),
            get_global_promise_type: nil_global_type_fn(),
            get_global_promise_type_checked: nil_global_type_fn(),
            get_global_promise_like_type: nil_global_type_fn(),
            get_global_abstract_module_source_type: nil_global_type_fn(),
            get_global_promise_constructor_symbol: nil_global_symbol_fn(),
            get_global_promise_constructor_symbol_or_nil: nil_global_symbol_fn(),
            get_global_omit_symbol: nil_global_symbol_fn(),
            get_global_no_infer_symbol_or_nil: nil_global_symbol_fn(),
            get_global_iterator_type: nil_global_type_fn(),
            get_global_iterable_type: nil_global_type_fn(),
            get_global_iterable_type_checked: nil_global_type_fn(),
            get_global_iterable_iterator_type: nil_global_type_fn(),
            get_global_iterable_iterator_type_checked: nil_global_type_fn(),
            get_global_iterator_object_type: nil_global_type_fn(),
            get_global_generator_type: nil_global_type_fn(),
            get_global_async_iterator_type: nil_global_type_fn(),
            get_global_async_iterable_type: nil_global_type_fn(),
            get_global_async_iterable_type_checked: nil_global_type_fn(),
            get_global_async_iterable_iterator_type: nil_global_type_fn(),
            get_global_async_iterable_iterator_type_checked: nil_global_type_fn(),
            get_global_async_iterator_object_type: nil_global_type_fn(),
            get_global_async_generator_type: nil_global_type_fn(),
            get_global_iterator_yield_result_type: nil_global_type_fn(),
            get_global_iterator_return_result_type: nil_global_type_fn(),
            get_global_typed_property_descriptor_type: nil_global_type_fn(),
            get_global_class_decorator_context_type: nil_global_type_fn(),
            get_global_class_method_decorator_context_type: nil_global_type_fn(),
            get_global_class_getter_decorator_context_type: nil_global_type_fn(),
            get_global_class_setter_decorator_context_type: nil_global_type_fn(),
            get_global_class_accessor_decorator_contxt_type: nil_global_type_fn(),
            get_global_class_accessor_decorator_context_type: nil_global_type_fn(),
            get_global_class_accessor_decorator_target_type: nil_global_type_fn(),
            get_global_class_accessor_decorator_result_type: nil_global_type_fn(),
            get_global_class_field_decorator_context_type: nil_global_type_fn(),
            sync_iteration_types_resolver: nil_iteration_types_resolver(),
            async_iteration_types_resolver: nil_iteration_types_resolver(),
            is_primitive_or_object_or_empty_type: nil_type_test_fn(),
            contains_missing_type: nil_type_test_fn(),
            is_string_index_signature_only_type: nil_type_test_fn(),
            compare_types_assignable: nil_type_comparer(),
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
            reported_unreachable_nodes: FxHashSet::default(),
            non_existent_properties: FxHashSet::default(),
            deferred_diagnostic_callbacks: Vec::new(),
            type_to_string_nodebuilder: None,
            named_members_scratch: Default::default(),
            member_layouts: Default::default(),
            long_lists: Default::default(),
            alternative_module_import_misses: FxHashSet::default(),
            aliases_in_exports: FxHashMap::default(),
            matching_reference_memo: Default::default(),
            flow_skip: Default::default(),
            infer_memo: Default::default(),
            managed_memo: Default::default(),
            merge_version: 0,
            merges_at_start: u64::MAX,
            weak_bits_off: false,
            union_subset_answers: FxHashMap::default(),
            fast_never_order: crate::checker::checker_p24::fast_never_order_from_env(),
            start_type_count: 0,
            file_start: 0,
            file_start_symbol: 0,
            has_checked_file: false,
            restrictive_in_file: FxHashSet::default(),
            constraints_of_file: FxHashMap::default(),
            unconstrained_in_file: Vec::new(),
            file_in_check: Node::NIL,
            checks_again: false,
            stops_at_sign: false,
            doubts: std::cell::RefCell::default(),
            doubt_level: std::cell::Cell::new(0),
            deciding_imports: std::cell::RefCell::default(),
            uses: Vec::new(),
            left_out: Vec::new(),
            costly_nodes: Vec::new(),
            costly_statements: (0, 0),
            open_enums: Vec::new(),
            leaves_order: std::cell::Cell::new(false),
            relations_of_file: Vec::new(),
            noted_results: RelationComparisonResult::READS_ORDER,
            failures: Failures::default(),
            unsure_levels: 0,
            last_files: std::cell::RefCell::default(),
            counted_number: 0,
            made_types: 0,
            free_property_counts: Vec::new(),
            heap: Bump::new(),
            instantiations: Default::default(),
            deferred_mapper_targets: Vec::new(),
            mapper_functions: Vec::new(),
            inference_contexts: ChunkedArena::with_nil(InferenceContext::default()),
            // Go: compiler/checkerpool.go:375 makes the tracer when the pool
            // has a tracing session; NewChecker stores it (checker.go:941).
            tracer: crate::tracing::new_checker_tracer(checker_index),
            effect_links: None,
            effect_relation_errors: FxHashMap::default(),
            binary_frames: Vec::new(),
        };
        c.array_variances = c.list(&[VarianceFlags::COVARIANT]);
        // Closure optimization
        c.compare_symbols = Rc::new(|c: &mut Checker, s1: SymbolId, s2: SymbolId| -> i32 {
            c.compare_symbols_worker(s1, s2)
        });
        // Closure optimization
        c.compare_symbol_chains =
            Rc::new(|c: &mut Checker, a: &[SymbolId], b: &[SymbolId]| -> i32 {
                c.compare_symbol_chains_worker(a, b)
            });
        // PORT: Go `make(ast.SymbolTable, n)` sizes the map, and so does this.
        let global_symbol_count =
            usize::try_from(c.count_global_symbols(&c.files)).expect("negative symbol count");
        c.globals = SymbolTable::with_capacity(&c.heap, global_symbol_count);
        c.evaluate = new_evaluator(
            Rc::new(
                |c: &mut Checker, expr: Node, location: Node| -> EvaluatorResult {
                    c.evaluate_entity(expr, location)
                },
            ),
            OuterExpressionKinds::OEK_PARENTHESES,
        );
        c.undefined_symbol = c.new_symbol(SymbolFlags::PROPERTY, "undefined");
        c.arguments_symbol = c.new_symbol(SymbolFlags::PROPERTY, "arguments");
        c.require_symbol = c.new_symbol(SymbolFlags::PROPERTY, "require");
        c.unknown_symbol = c.new_symbol(SymbolFlags::PROPERTY, "unknown");
        c.global_this_symbol =
            c.new_symbol_ex(SymbolFlags::MODULE, "globalThis", CheckFlags::READONLY);
        let globals = c.globals;
        let global_this_symbol = c.global_this_symbol;
        global_this_symbol.set_exports(&c.heap, globals);
        let global_this_name = global_this_symbol.name();
        globals.set(&c.heap, global_this_name, global_this_symbol);
        c.any_type = c.new_intrinsic_type(TypeFlags::ANY, "any");
        c.auto_type =
            c.new_intrinsic_type_ex(TypeFlags::ANY, "any", ObjectFlags::NON_INFERRABLE_TYPE);
        c.wildcard_type = c.new_intrinsic_type(TypeFlags::ANY, "any");
        c.blocked_string_type = c.new_intrinsic_type(TypeFlags::ANY, "any");
        c.error_type = c.new_intrinsic_type(TypeFlags::ANY, "error");
        c.unresolved_type = c.new_intrinsic_type(TypeFlags::ANY, "unresolved");
        c.non_inferrable_any_type =
            c.new_intrinsic_type_ex(TypeFlags::ANY, "any", ObjectFlags::CONTAINS_WIDENING_TYPE);
        c.intrinsic_marker_type = c.new_intrinsic_type(TypeFlags::ANY, "intrinsic");
        c.unknown_type = c.new_intrinsic_type(TypeFlags::UNKNOWN, "unknown");
        c.undefined_type = c.new_intrinsic_type(TypeFlags::UNDEFINED, "undefined");
        c.undefined_widening_type = c.create_widening_type(c.undefined_type);
        c.missing_type = c.new_intrinsic_type(TypeFlags::UNDEFINED, "undefined");
        c.undefined_or_missing_type = if c.exact_optional_property_types {
            c.missing_type
        } else {
            c.undefined_type
        };
        c.optional_type = c.new_intrinsic_type(TypeFlags::UNDEFINED, "undefined");
        c.null_type = c.new_intrinsic_type(TypeFlags::NULL, "null");
        c.null_widening_type = c.create_widening_type(c.null_type);
        c.string_type = c.new_intrinsic_type(TypeFlags::STRING, "string");
        c.number_type = c.new_intrinsic_type(TypeFlags::NUMBER, "number");
        c.bigint_type = c.new_intrinsic_type(TypeFlags::BIG_INT, "bigint");
        // PORT: Go `value any` is `Option<LiteralValue>` (see `LiteralType`).
        c.regular_false_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(false)),
            TypeId::NIL,
        );
        c.false_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(false)),
            c.regular_false_type,
        );
        let (regular_false_type, false_type) = (c.regular_false_type, c.false_type);
        regular_false_type
            .as_literal_type()
            .set_fresh_type(false_type);
        false_type.as_literal_type().set_fresh_type(false_type);
        c.regular_true_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(true)),
            TypeId::NIL,
        );
        c.true_type = c.new_literal_type(
            TypeFlags::BOOLEAN_LITERAL,
            Some(LiteralValue::Bool(true)),
            c.regular_true_type,
        );
        let (regular_true_type, true_type) = (c.regular_true_type, c.true_type);
        regular_true_type
            .as_literal_type()
            .set_fresh_type(true_type);
        true_type.as_literal_type().set_fresh_type(true_type);
        c.boolean_type = c.get_union_type(&[c.regular_false_type, c.regular_true_type]);
        c.es_symbol_type = c.new_intrinsic_type(TypeFlags::ES_SYMBOL, "symbol");
        c.void_type = c.new_intrinsic_type(TypeFlags::VOID, "void");
        c.never_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.silent_never_type =
            c.new_intrinsic_type_ex(TypeFlags::NEVER, "never", ObjectFlags::NON_INFERRABLE_TYPE);
        c.implicit_never_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.unreachable_never_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.non_primitive_type = c.new_intrinsic_type(TypeFlags::NON_PRIMITIVE, "object");
        c.string_or_number_type = c.get_union_type(&[c.string_type, c.number_type]);
        c.string_number_symbol_type =
            c.get_union_type(&[c.string_type, c.number_type, c.es_symbol_type]);
        c.number_or_big_int_type = c.get_union_type(&[c.number_type, c.bigint_type]);
        // The `${number}` type
        c.numeric_string_type = c.get_template_literal_type(&["", ""], &[c.number_type]);
        c.template_constraint_type = c.get_union_type(&[
            c.string_type,
            c.number_type,
            c.boolean_type,
            c.bigint_type,
            c.null_type,
            c.undefined_type,
        ]);
        // Special `never` flagged by union reduction to behave as a literal
        c.unique_literal_type = c.new_intrinsic_type(TypeFlags::NEVER, "never");
        c.unique_literal_mapper =
            c.new_function_type_mapper(Rc::new(|c: &mut Checker, t: TypeId| -> TypeId {
                c.get_unique_literal_type_for_type_parameter(t)
            }));
        c.report_unreliable_mapper =
            c.new_function_type_mapper(Rc::new(|c: &mut Checker, t: TypeId| -> TypeId {
                c.report_unreliable_worker(t)
            }));
        c.report_unmeasurable_mapper =
            c.new_function_type_mapper(Rc::new(|c: &mut Checker, t: TypeId| -> TypeId {
                c.report_unmeasurable_worker(t)
            }));
        c.restrictive_mapper =
            c.new_function_type_mapper(Rc::new(|c: &mut Checker, t: TypeId| -> TypeId {
                c.restrictive_mapper_worker(t)
            }));
        c.permissive_mapper =
            c.new_function_type_mapper(Rc::new(|c: &mut Checker, t: TypeId| -> TypeId {
                c.permissive_mapper_worker(t)
            }));
        c.empty_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.empty_jsx_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.empty_fresh_jsx_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        let type_literal_symbol =
            c.new_symbol(SymbolFlags::TYPE_LITERAL, INTERNAL_SYMBOL_NAME_TYPE);
        c.empty_type_literal_type =
            c.new_anonymous_type(type_literal_symbol, SymbolTable::NIL, &[], &[], &[]);
        c.unknown_empty_object_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.unknown_union_type = c.create_unknown_union_type();
        c.empty_generic_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.any_function_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        let any_function_type = c.any_function_type;
        any_function_type
            .set_object_flags(any_function_type.object_flags() | ObjectFlags::NON_INFERRABLE_TYPE);
        c.no_constraint_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.circular_constraint_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.resolving_default_type = c.new_anonymous_type(
            SymbolId::NIL, /*symbol*/
            SymbolTable::NIL,
            &[],
            &[],
            &[],
        );
        c.marker_super_type = c.new_type_parameter(SymbolId::NIL);
        c.marker_sub_type = c.new_type_parameter(SymbolId::NIL);
        let (marker_sub_type, marker_super_type) = (c.marker_sub_type, c.marker_super_type);
        marker_sub_type
            .as_type_parameter()
            .set_constraint(marker_super_type);
        c.marker_other_type = c.new_type_parameter(SymbolId::NIL);
        c.marker_super_type_for_check = c.new_type_parameter(SymbolId::NIL);
        c.marker_sub_type_for_check = c.new_type_parameter(SymbolId::NIL);
        let (marker_sub_type_for_check, marker_super_type_for_check) =
            (c.marker_sub_type_for_check, c.marker_super_type_for_check);
        marker_sub_type_for_check
            .as_type_parameter()
            .set_constraint(marker_super_type_for_check);
        c.no_type_predicate = TypePredicateId::new(
            &c.heap,
            TypePredicateKind::IDENTIFIER,
            0,
            "<<unresolved>>",
            c.any_type,
        );
        c.any_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.any_type,
            TypePredicateId::NIL,
            0,
        );
        c.unknown_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.error_type,
            TypePredicateId::NIL,
            0,
        );
        c.resolving_signature = c.new_signature(
            SignatureFlags::NONE,
            Node::NIL,
            List::NIL,
            SymbolId::NIL,
            List::NIL,
            c.any_type,
            TypePredicateId::NIL,
            0,
        );
        c.silent_never_signature = c.new_signature(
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
        c.enum_number_index_info = c.new_index_info(number_type, string_type, true, Node::NIL, &[]);
        c.any_base_type_index_info = c.new_index_info(string_type, any_type, false, Node::NIL, &[]);
        c.empty_string_type = c.get_string_literal_type("");
        c.zero_type = c.get_number_literal_type(Number(0.0));
        c.zero_big_int_type = c.get_big_int_literal_type(PseudoBigInt::default());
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
        c.typeof_type = c.get_union_type(&typeof_types);
        c.get_global_es_symbol_type =
            c.get_global_type_resolver("Symbol", 0 /*arity*/, false /*reportErrors*/);
        c.get_global_big_int_type =
            c.get_global_type_resolver("BigInt", 0 /*arity*/, false /*reportErrors*/);
        c.get_global_import_meta_type =
            c.get_global_type_resolver("ImportMeta", 0 /*arity*/, true /*reportErrors*/);
        c.get_global_import_attributes_type = c.get_global_type_resolver(
            "ImportAttributes",
            0,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_import_attributes_type_checked = c.get_global_type_resolver(
            "ImportAttributes",
            0,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_non_nullable_type_alias_or_nil = c.get_global_type_alias_resolver(
            "NonNullable",
            1,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_extract_symbol = c.get_global_type_alias_resolver(
            "Extract", 2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_disposable_type =
            c.get_global_type_resolver("Disposable", 0 /*arity*/, true /*reportErrors*/);
        c.get_global_async_disposable_type = c.get_global_type_resolver(
            "AsyncDisposable",
            0,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_awaited_symbol = c.get_global_type_alias_resolver(
            "Awaited", 1,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_awaited_symbol_or_nil = c.get_global_type_alias_resolver(
            "Awaited", 1,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_na_n_symbol_or_nil =
            c.get_global_value_symbol_resolver("NaN", false /*reportErrors*/);
        c.get_global_record_symbol = c
            .get_global_type_alias_resolver("Record", 2 /*arity*/, true /*reportErrors*/);
        c.get_global_template_strings_array_type = c.get_global_type_resolver(
            "TemplateStringsArray",
            0,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_es_symbol_constructor_symbol_or_nil =
            c.get_global_value_symbol_resolver("Symbol", false /*reportErrors*/);
        c.get_global_es_symbol_constructor_type_symbol_or_nil =
            c.get_global_type_symbol_resolver("SymbolConstructor", false /*reportErrors*/);
        c.get_global_import_call_options_type = c.get_global_type_resolver(
            "ImportCallOptions",
            0,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_import_call_options_type_checked = c.get_global_type_resolver(
            "ImportCallOptions",
            0,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_promise_type =
            c.get_global_type_resolver("Promise", 1 /*arity*/, false /*reportErrors*/);
        c.get_global_promise_type_checked =
            c.get_global_type_resolver("Promise", 1 /*arity*/, true /*reportErrors*/);
        c.get_global_promise_like_type =
            c.get_global_type_resolver("PromiseLike", 1 /*arity*/, true /*reportErrors*/);
        // ts#63915, Go N' checker.go:1095
        c.get_global_abstract_module_source_type = c.get_global_type_resolver(
            "AbstractModuleSource",
            0,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_promise_constructor_symbol =
            c.get_global_value_symbol_resolver("Promise", true /*reportErrors*/);
        c.get_global_promise_constructor_symbol_or_nil =
            c.get_global_value_symbol_resolver("Promise", false /*reportErrors*/);
        c.get_global_omit_symbol =
            c.get_global_type_alias_resolver("Omit", 2 /*arity*/, true /*reportErrors*/);
        c.get_global_no_infer_symbol_or_nil = c.get_global_type_alias_resolver(
            "NoInfer", 1,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_iterator_type =
            c.get_global_type_resolver("Iterator", 3 /*arity*/, false /*reportErrors*/);
        c.get_global_iterable_type =
            c.get_global_type_resolver("Iterable", 3 /*arity*/, false /*reportErrors*/);
        c.get_global_iterable_type_checked =
            c.get_global_type_resolver("Iterable", 3 /*arity*/, true /*reportErrors*/);
        c.get_global_iterable_iterator_type = c.get_global_type_resolver(
            "IterableIterator",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_iterable_iterator_type_checked = c.get_global_type_resolver(
            "IterableIterator",
            3,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_iterator_object_type = c.get_global_type_resolver(
            "IteratorObject",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_generator_type =
            c.get_global_type_resolver("Generator", 3 /*arity*/, false /*reportErrors*/);
        c.get_global_async_iterator_type = c.get_global_type_resolver(
            "AsyncIterator",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_async_iterable_type = c.get_global_type_resolver(
            "AsyncIterable",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_async_iterable_type_checked = c.get_global_type_resolver(
            "AsyncIterable",
            3,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_async_iterable_iterator_type = c.get_global_type_resolver(
            "AsyncIterableIterator",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_async_iterable_iterator_type_checked = c.get_global_type_resolver(
            "AsyncIterableIterator",
            3,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_async_iterator_object_type = c.get_global_type_resolver(
            "AsyncIteratorObject",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_async_generator_type = c.get_global_type_resolver(
            "AsyncGenerator",
            3,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_iterator_yield_result_type = c.get_global_type_resolver(
            "IteratorYieldResult",
            1,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_iterator_return_result_type = c.get_global_type_resolver(
            "IteratorReturnResult",
            1,     /*arity*/
            false, /*reportErrors*/
        );
        c.get_global_typed_property_descriptor_type = c.get_global_type_resolver(
            "TypedPropertyDescriptor",
            1,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_decorator_context_type = c.get_global_type_resolver(
            "ClassDecoratorContext",
            1,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_method_decorator_context_type = c.get_global_type_resolver(
            "ClassMethodDecoratorContext",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_getter_decorator_context_type = c.get_global_type_resolver(
            "ClassGetterDecoratorContext",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_setter_decorator_context_type = c.get_global_type_resolver(
            "ClassSetterDecoratorContext",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_accessor_decorator_context_type = c.get_global_type_resolver(
            "ClassAccessorDecoratorContext",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_accessor_decorator_target_type = c.get_global_type_resolver(
            "ClassAccessorDecoratorTarget",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_accessor_decorator_result_type = c.get_global_type_resolver(
            "ClassAccessorDecoratorResult",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.get_global_class_field_decorator_context_type = c.get_global_type_resolver(
            "ClassFieldDecoratorContext",
            2,    /*arity*/
            true, /*reportErrors*/
        );
        c.initialize_closures();
        c.initialize_iteration_resolvers();
        c.initialize_checker();
        c.start_type_count = c.type_count;
        if c.shared_rules.nesting {
            c.counted_number = u32::MAX;
        }
        c
    }
}
