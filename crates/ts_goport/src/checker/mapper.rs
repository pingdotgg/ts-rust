//! Port of `checker/mapper.go`.
//!
//! Go `*TypeMapper` is a `MapperId`: an object of the heap with the kind of
//! the Go `TypeMapperData` and 2 words. Go `m.Map(t)` is
//! `self.mapper_map(m, t)`.

use crate::prelude::*;
use goport_cell::frames::{FINAL, Time};
use goport_cell::list::{List, Word};

// TypeMapperKind

// Go: checker/mapper.go:16 TypeMapperKind
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(i32)]
pub enum TypeMapperKind {
    #[default]
    Unknown = 0,
    Simple = 1,
    Array = 2,
    Merged = 3,
}

// TypeMapper

/// The Go struct of `TypeMapper.data`, and what the words of the mapper are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum MapperData {
    /// Go `TypeMapperBase`: maps each type to itself.
    #[default]
    Base,
    /// Go `SimpleTypeMapper`: `a` source, `b` target.
    Simple,
    /// Go `ArrayTypeMapper`: `a` list of sources, `b` list of targets.
    Array,
    /// Go `ArrayToSingleTypeMapper`: `a` list of sources, `b` target.
    ArrayToSingle,
    /// Go `DeferredTypeMapper`: `a` list of sources, `b` the type reference
    /// node. Target `i` is `getEffectiveTypeArgumentAtIndex(b, a, i)`.
    Deferred,
    /// Go `FunctionTypeMapper` of `getUniqueLiteralTypeForTypeParameter`.
    UniqueLiteral,
    /// Go `FunctionTypeMapper` of `reportUnreliableWorker`.
    ReportUnreliable,
    /// Go `FunctionTypeMapper` of `reportUnmeasurableWorker`.
    ReportUnmeasurable,
    /// Go `FunctionTypeMapper` of `restrictiveMapperWorker`.
    Restrictive,
    /// Go `FunctionTypeMapper` of `permissiveMapperWorker`.
    Permissive,
    /// Go `MergedTypeMapper`: `a` m1, `b` m2.
    Merged,
    /// Go `CompositeTypeMapper`: `a` m1, `b` m2.
    Composite,
    /// Go `InferenceTypeMapper`: `a` the context, `b` 1 when fixing.
    Inference,
}

goport_cell::scalar_enum!(
    MapperData: Base Simple Array ArrayToSingle Deferred UniqueLiteral ReportUnreliable
        ReportUnmeasurable Restrictive Permissive Merged Composite; Inference
);

goport_cell::heap_struct! {
    // Go: checker/mapper.go:26 TypeMapper
    /// Go `*TypeMapper`. Read the words with the getters below.
    pub struct MapperId: (16) {
        a, set_a: u32 = 0;
        b, set_b: u32 = 4;
        data, set_data: MapperData = 8;
        /// PORT: Go `mapsThisOnly` calls isThisTypeParameter(source). The
        /// constructors compute it once.
        this_only, set_this_only: bool = 9;
    }
}

impl MapperId {
    /// Go `m.data.(*SimpleTypeMapper).source`.
    #[inline(always)]
    #[must_use]
    pub fn source(self) -> TypeId {
        debug_assert_eq!(self.data(), MapperData::Simple);
        TypeId::of(self.a())
    }

    /// Go `target` of a `SimpleTypeMapper` or an `ArrayToSingleTypeMapper`.
    #[inline(always)]
    #[must_use]
    pub fn target(self) -> TypeId {
        debug_assert!(matches!(
            self.data(),
            MapperData::Simple | MapperData::ArrayToSingle
        ));
        TypeId::of(self.b())
    }

    /// Go `sources` of a mapper with a list of sources.
    #[inline(always)]
    #[must_use]
    pub fn sources(self) -> List<TypeId> {
        debug_assert!(matches!(
            self.data(),
            MapperData::Array | MapperData::ArrayToSingle | MapperData::Deferred
        ));
        List::from_bits(self.a())
    }

    /// Go `m.data.(*ArrayTypeMapper).targets`.
    #[inline(always)]
    #[must_use]
    pub fn targets(self) -> List<TypeId> {
        debug_assert_eq!(self.data(), MapperData::Array);
        List::from_bits(self.b())
    }

    /// Adds the types that this mapper gives. A mapper that makes its types
    /// when they are asked for adds none.
    pub fn append_targets(self, out: &mut Vec<TypeId>) {
        if self.is_nil() {
            return;
        }
        match self.data() {
            MapperData::Simple | MapperData::ArrayToSingle => out.push(self.target()),
            MapperData::Array => out.extend(self.targets()),
            MapperData::Merged | MapperData::Composite => {
                self.m1().append_targets(out);
                self.m2().append_targets(out);
            }
            MapperData::Base
            | MapperData::Deferred
            | MapperData::UniqueLiteral
            | MapperData::ReportUnreliable
            | MapperData::ReportUnmeasurable
            | MapperData::Restrictive
            | MapperData::Permissive
            | MapperData::Inference => {}
        }
    }

    /// The start of the oldest computation that makes inferences in a context
    /// of this mapper, or `FINAL`. Until its end the mapper can give other
    /// types.
    pub(crate) fn open_since(self) -> Time {
        match self.data() {
            MapperData::Merged | MapperData::Composite => {
                self.m1().open_since().min(self.m2().open_since())
            }
            MapperData::Inference => InferenceContextId::of(self.a()).time(),
            _ => FINAL,
        }
    }

    /// Go `m1` of a `MergedTypeMapper` or a `CompositeTypeMapper`.
    #[inline(always)]
    #[must_use]
    pub fn m1(self) -> MapperId {
        debug_assert!(matches!(
            self.data(),
            MapperData::Merged | MapperData::Composite
        ));
        MapperId::of(self.a())
    }

    /// Go `m2` of a `MergedTypeMapper` or a `CompositeTypeMapper`.
    #[inline(always)]
    #[must_use]
    pub fn m2(self) -> MapperId {
        debug_assert!(matches!(
            self.data(),
            MapperData::Merged | MapperData::Composite
        ));
        MapperId::of(self.b())
    }

    // Go: checker/mapper.go:73 (*TypeMapper).Kind
    #[must_use]
    pub fn kind(self) -> TypeMapperKind {
        match self.data() {
            MapperData::Simple => TypeMapperKind::Simple,
            MapperData::Array => TypeMapperKind::Array,
            MapperData::Merged => TypeMapperKind::Merged,
            // Go: TypeMapperBase.Kind for every other mapper.
            _ => TypeMapperKind::Unknown,
        }
    }

    // Go: checker/mapper.go:75 (*TypeMapper).MapsThisOnly
    #[must_use]
    pub fn maps_this_only(self) -> bool {
        self.this_only()
    }
}

// Go: checker/mapper.go:346 initInferenceTypeMapper
/// Makes `m`, a part of the context `n`, one of its two mappers.
pub(super) fn init_inference_type_mapper(m: MapperId, n: InferenceContextId, fixing: bool) {
    m.set_data(MapperData::Inference);
    m.set_a(n.bits());
    m.set_b(u32::from(fixing));
}

impl Checker {
    /// Go `&TypeMapper{data}`.
    #[inline]
    fn alloc_type_mapper(&self, data: MapperData, a: u32, b: u32) -> MapperId {
        let m = MapperId::alloc(&self.heap);
        m.set_data(data);
        m.set_a(a);
        m.set_b(b);
        m
    }

    /// `alloc_type_mapper` for a mapper with a list of sources.
    fn alloc_list_mapper(&self, data: MapperData, sources: List<TypeId>, b: u32) -> MapperId {
        let m = self.alloc_type_mapper(data, sources.bits(), b);
        m.set_this_only(sources.len() == 1 && self.is_this_type_parameter(sources[0]));
        m
    }

    // Go: checker/mapper.go:92 getMappedType
    pub fn get_mapped_type(&mut self, t: TypeId, mapper: MapperId) -> TypeId {
        let t = self.get_non_distributed_type_parameter(t);
        self.mapper_map(mapper, t)
    }

    // Go: checker/mapper.go:50 (*TypeMapper).Map
    // Dispatches to the Go `Map` method of each mapper kind.
    // PERF: the simple and array mappers (about 60% of the calls
    // on T3 server) map here. Each other kind is a tail call with the
    // mapper's fields, so this function saves no registers and no kind
    // reads its mapper twice.
    pub fn mapper_map(&mut self, m: MapperId, t: TypeId) -> TypeId {
        match m.data() {
            MapperData::Simple => {
                if t == m.source() {
                    return m.target();
                }
                t
            }
            MapperData::Array => {
                let sources = m.sources();
                match sources.iter().position(|&s| s == t) {
                    Some(i) => m.targets()[i],
                    None => t,
                }
            }
            MapperData::ArrayToSingle => {
                if m.sources().contains(&t) {
                    return m.target();
                }
                t
            }
            MapperData::Base => t,
            MapperData::Merged => {
                let t1 = self.mapper_map(m.m1(), t);
                self.mapper_map(m.m2(), t1)
            }
            MapperData::Composite => {
                let t1 = self.mapper_map(m.m1(), t);
                if t1 != t {
                    return self.instantiate_type(t1, m.m2());
                }
                self.mapper_map(m.m2(), t)
            }
            MapperData::Deferred => {
                let sources = m.sources();
                match sources.iter().position(|&s| s == t) {
                    Some(i) => {
                        let node = Node::from_bits(m.b());
                        self.get_effective_type_argument_at_index(node, &sources, i as i32)
                    }
                    None => t,
                }
            }
            MapperData::UniqueLiteral => self.get_unique_literal_type_for_type_parameter(t),
            MapperData::ReportUnreliable => self.report_unreliable_worker(t),
            MapperData::ReportUnmeasurable => self.report_unmeasurable_worker(t),
            MapperData::Restrictive => self.restrictive_mapper_worker(t),
            MapperData::Permissive => self.permissive_mapper_worker(t),
            MapperData::Inference => {
                self.inference_type_mapper_map(InferenceContextId::of(m.a()), m.b() != 0, t)
            }
        }
    }

    // Factory functions

    // Go: checker/mapper.go:96 newTypeMapper
    pub fn new_type_mapper(&mut self, sources: &[TypeId], targets: &[TypeId]) -> MapperId {
        if sources.len() == 1 {
            return self.new_simple_type_mapper(sources[0], targets[0]);
        }
        self.new_array_type_mapper(sources, targets)
    }

    /// `new_type_mapper` over shared lists. See `new_array_type_mapper_shared`.
    pub fn new_type_mapper_shared(
        &mut self,
        sources: List<TypeId>,
        targets: List<TypeId>,
    ) -> MapperId {
        if sources.len() == 1 {
            return self.new_simple_type_mapper(sources[0], targets[0]);
        }
        self.new_array_type_mapper_shared(sources, targets)
    }

    // Go: checker/mapper.go:103 combineTypeMappers
    pub fn combine_type_mappers(&mut self, m1: MapperId, m2: MapperId) -> MapperId {
        if m1.is_some() {
            return self.new_composite_type_mapper(m1, m2);
        }
        m2
    }

    // Go: checker/mapper.go:110 mapTypeWithCompositeMapper
    pub fn map_type_with_composite_mapper(
        &mut self,
        t: TypeId,
        m1: MapperId,
        m2: MapperId,
    ) -> TypeId {
        if m1.is_nil() {
            return self.get_mapped_type(t, m2);
        }
        let t1 = self.get_mapped_type(t, m1);
        if t1 != t {
            return self.instantiate_type(t1, m2);
        }
        self.get_mapped_type(t, m2)
    }

    // Go: checker/mapper.go:121 mergeTypeMappers
    pub fn merge_type_mappers(&mut self, m1: MapperId, m2: MapperId) -> MapperId {
        if m1.is_some() {
            return self.new_merged_type_mapper(m1, m2);
        }
        m2
    }

    // Go: checker/mapper.go:128 prependTypeMapping
    pub fn prepend_type_mapping(
        &mut self,
        source: TypeId,
        target: TypeId,
        mapper: MapperId,
    ) -> MapperId {
        if mapper.is_nil() {
            let source = self.get_non_distributed_type_parameter(source);
            return self.new_simple_type_mapper(source, target);
        }
        let source = self.get_non_distributed_type_parameter(source);
        let simple = self.new_simple_type_mapper(source, target);
        self.new_merged_type_mapper(simple, mapper)
    }

    // Go: checker/mapper.go:135 appendTypeMapping
    pub fn append_type_mapping(
        &mut self,
        mapper: MapperId,
        source: TypeId,
        target: TypeId,
    ) -> MapperId {
        if mapper.is_nil() {
            let source = self.get_non_distributed_type_parameter(source);
            return self.new_simple_type_mapper(source, target);
        }
        let source = self.get_non_distributed_type_parameter(source);
        let simple = self.new_simple_type_mapper(source, target);
        self.new_merged_type_mapper(mapper, simple)
    }

    // Maps forward-references to later types parameters to the empty object type.
    // This is used during inference when instantiating type parameter defaults.
    // Go: checker/mapper.go:144 newBackreferenceMapper
    pub fn new_backreference_mapper(
        &mut self,
        context: InferenceContextId,
        index: usize,
    ) -> MapperId {
        let inferences = context.inferences();
        let forward = List::build(&self.heap, inferences.len() - index, |i| {
            inferences.get(index + i).type_parameter()
        });
        let unknown_type = self.unknown_type;
        self.alloc_list_mapper(MapperData::ArrayToSingle, forward, unknown_type.bits())
    }

    // Go: checker/mapper.go:169 newSimpleTypeMapper
    pub fn new_simple_type_mapper(&mut self, source: TypeId, target: TypeId) -> MapperId {
        let m = self.alloc_type_mapper(MapperData::Simple, source.bits(), target.bits());
        // Go: checker/mapper.go:184 (*SimpleTypeMapper).MapsThisOnly
        m.set_this_only(self.is_this_type_parameter(source));
        m
    }

    // Go: checker/mapper.go:196 newArrayTypeMapper
    pub fn new_array_type_mapper(&mut self, sources: &[TypeId], targets: &[TypeId]) -> MapperId {
        self.new_array_type_mapper_shared(self.list(sources), self.list(targets))
    }

    /// `new_array_type_mapper` over lists, which the mapper shares, like Go
    /// keeps the slices.
    pub fn new_array_type_mapper_shared(
        &mut self,
        sources: List<TypeId>,
        targets: List<TypeId>,
    ) -> MapperId {
        // Go: checker/mapper.go:213 (*ArrayTypeMapper).MapsThisOnly
        self.alloc_list_mapper(MapperData::Array, sources, targets.bits())
    }

    // Go: checker/mapper.go:225 newArrayToSingleTypeMapper
    pub fn new_array_to_single_type_mapper(
        &mut self,
        sources: &[TypeId],
        target: TypeId,
    ) -> MapperId {
        // Go: checker/mapper.go:240 (*ArrayToSingleTypeMapper).MapsThisOnly
        self.alloc_list_mapper(MapperData::ArrayToSingle, self.list(sources), target.bits())
    }

    // Go: checker/mapper.go:252 newDeferredTypeMapper
    // PORT: the targets are the type arguments of the type reference `node`,
    // as in the one caller of Go. So the mapper has no closure, and each
    // thread can use it.
    pub fn new_deferred_type_mapper(&mut self, sources: &[TypeId], node: Node) -> MapperId {
        // Go: checker/mapper.go:269 (*DeferredTypeMapper).MapsThisOnly
        self.alloc_list_mapper(MapperData::Deferred, self.list(sources), node.to_bits())
    }

    // Go: checker/mapper.go:280 newFunctionTypeMapper
    // PORT: `function` is one of the five functions that Go passes.
    pub fn new_function_type_mapper(&mut self, function: MapperData) -> MapperId {
        self.alloc_type_mapper(function, 0, 0)
    }

    // Go: checker/mapper.go:299 newMergedTypeMapper
    pub fn new_merged_type_mapper(&mut self, m1: MapperId, m2: MapperId) -> MapperId {
        self.alloc_type_mapper(MapperData::Merged, m1.bits(), m2.bits())
    }

    // Go: checker/mapper.go:320 newCompositeTypeMapper
    pub fn new_composite_type_mapper(&mut self, m1: MapperId, m2: MapperId) -> MapperId {
        self.alloc_type_mapper(MapperData::Composite, m1.bits(), m2.bits())
    }

    // Go: checker/mapper.go:354 (*InferenceTypeMapper).Map
    // PERF: out of line, so `mapper_map` makes only tail calls.
    #[inline(never)]
    fn inference_type_mapper_map(
        &mut self,
        n: InferenceContextId,
        fixing: bool,
        t: TypeId,
    ) -> TypeId {
        for (i, inference) in n.inferences().iter().enumerate() {
            if t == inference.type_parameter() {
                // The inferred type can change until the inference is fixed.
                self.sees_unfinished(n.time());
                if fixing && !inference.is_fixed() && !self.is_closed(n) {
                    // Before we commit to a particular inference (and thus lock out any further inferences),
                    // we infer from any intra-expression inference sites we have collected.
                    self.infer_from_intra_expression_sites(n);
                    self.clear_cached_inferences(n.inferences());
                    inference.set_is_fixed(true);
                }
                return self.get_inferred_type(n, i);
            }
        }
        t
    }
}
