//! The workers of a store. Not in Go.
//!
//! One checker makes the start: the globals, the intrinsic types, the global
//! types. Each thread that checks files has a copy of it (`Checker::worker`).
//! The handles of the copies are equal and their tables are the same tables,
//! so what one worker makes is there for all. Stacks, memos, errors and the
//! heap are of each worker.
//!
//! An object of one heap can refer to objects of all others. So a heap must
//! live as long as any worker runs.

use crate::checker::checker_p21::AugmentFilters;
use crate::checker::frames::UnionProperty;
use crate::checker::member_layout::MemberLayouts;
use crate::checker::tables::{ObjectIds, Table};
use crate::prelude::*;
use goport_cell::map::HMap;

/// All that a worker has from the start.
pub(crate) struct Start {
    pub fixed: Fixed,
    pub tables: Tables,
    pub frames: Frames,
    pub links: Links,
    pub type_ids: ObjectIds,
    pub signature_ids: ObjectIds,
    pub member_layouts: MemberLayouts,
    pub relations: [Relation; 5],
    pub augment_filters: AugmentFilters,
    pub weak_bits_off: bool,
    pub errors: Arc<Vec<Diagnostic>>,
    pub foreign_nodes: Option<Arc<ForeignNodes>>,
}

// The first checker sends it to the threads of the others.
const _: () = {
    const fn is_send<T: Send>() {}
    is_send::<Start>();
};

impl Start {
    /// For a checker that has made nothing yet. `store`: its tables are for
    /// other workers, too.
    pub fn new(fixed: Fixed, store: bool) -> Self {
        Self {
            fixed,
            tables: Tables::new(store),
            frames: Frames::new(store),
            links: Links::new(store),
            type_ids: ObjectIds::new(store),
            signature_ids: ObjectIds::new(store),
            member_layouts: MemberLayouts::new(store),
            relations: std::array::from_fn(|_| Relation::new(store)),
            augment_filters: AugmentFilters::default(),
            weak_bits_off: false,
            errors: Arc::default(),
            foreign_nodes: None,
        }
    }
}

macro_rules! tables {
    ($($(#[$doc:meta])* $name:ident: $map:ty,)*) => {
        /// The tables of objects that all workers have together.
        pub struct Tables {
            $($(#[$doc])* pub $name: Table<$map>,)*
        }

        impl Tables {
            fn new(store: bool) -> Self {
                Self {
                    $($name: Table::new(store),)*
                }
            }

            fn share(&self) -> Self {
                Self {
                    $($name: self.$name.share(),)*
                }
            }
        }
    };
}

tables! {
    /// Go `LocalTypeParameters()` of each class: Go returns the same slice on
    /// every call (`class_local_type_parameters`).
    class_local_type_parameters: HMap<TypeId, List<TypeId>>,
    /// Go `StructuredType.objectTypeWithoutAbstractConstructSignatures`, by
    /// type. Only the node builder fills it.
    object_type_without_abstract_construct_signatures: FxHashMap<TypeId, TypeId>,
    string_literal_types: FlatMap<Name, TypeId>,
    number_literal_types: FxHashMap<NumberKey, TypeId>,
    bigint_literal_types: FxHashMap<PseudoBigIntKey, TypeId>,
    enum_literal_types: FxHashMap<EnumLiteralKey, TypeId>,
    indexed_access_types: CacheKeyMap<TypeId>,
    template_literal_types: CacheKeyMap<TypeId>,
    string_mapping_types: FxHashMap<StringMappingKey, TypeId>,
    unique_es_symbol_types: FxHashMap<SymbolId, TypeId>,
    undefined_properties: FxHashMap<SymbolId, SymbolId>,
    substitution_types: FxHashMap<SubstitutionTypeKey, TypeId>,
    /// A set: each type has itself as value.
    marker_types: FxHashMap<TypeId, TypeId>,
    unresolved_symbols: FxHashMap<Name, SymbolId>,
    error_types: CacheKeyMap<TypeId>,
    tuple_types: CacheKeyMap<TypeId>,
    union_types: CacheKeyMap<TypeId>,
    pattern_for_type: FxHashMap<TypeId, Node>,
    /// Only in fast mode: the signature of the intrinsic JSX elements with
    /// this JSX namespace and attributes type.
    jsx_intrinsic_signatures: FxHashMap<JsxIntrinsicKey, SignatureId>,
    /// `UnionProperty`. Only in a store: else each union has its own caches.
    union_properties: FxHashMap<UnionProperty, SymbolId>,
}

impl Checker {
    /// Another checker with the same start and the same tables.
    pub(crate) fn worker(&self) -> Checker {
        Checker::with_start(self.id as usize - 1, self.start())
    }

    /// This checker has made the start, and it goes on as a worker.
    pub(crate) fn into_worker(self: Box<Self>) -> Box<Checker> {
        let mut worker = Box::new(self.worker());
        // The statistics count the start once.
        worker.type_count = self.type_count;
        worker.symbol_count = self.symbol_count;
        worker.signature_count = self.signature_count;
        worker.total_instantiation_count = self.total_instantiation_count;
        // Its heap holds the objects of the start.
        std::mem::forget(self);
        worker
    }

    /// The start for one more checker.
    pub(crate) fn start(&self) -> Start {
        Start {
            fixed: self.fixed.clone(),
            tables: self.tables.share(),
            frames: self.frames.share(),
            links: self.links.share(),
            type_ids: self.type_ids.share(),
            signature_ids: self.signature_ids.share(),
            member_layouts: self.member_layouts.share(),
            relations: [
                &self.subtype_relation,
                &self.strict_subtype_relation,
                &self.assignable_relation,
                &self.comparable_relation,
                &self.identity_relation,
            ]
            .map(|relation| relation.borrow().share()),
            augment_filters: self.augment_filters,
            weak_bits_off: self.weak_bits_off,
            errors: Arc::clone(&self.start_errors),
            foreign_nodes: self.foreign_nodes.clone(),
        }
    }

    /// The start is over, and this checker is a worker from now on.
    pub(crate) fn end_start(&mut self) {
        // The filters are for all workers, so they must be there now.
        for t in self.augment_globals() {
            self.resolve_structured_type_members(t);
        }
        self.publish_start();
        self.start_errors = Arc::new(self.job.diagnostics.all().to_vec());
        self.foreign_nodes = Some(Arc::new(ForeignNodes::new(self.program, &self.job)));
        self.end_file();
        self.job = FileJob::with_errors(self.start_errors.iter());
    }
}
