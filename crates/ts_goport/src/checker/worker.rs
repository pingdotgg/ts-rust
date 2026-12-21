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
use goport_cell::store_only::StoreOnly;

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
    pub foreign_nodes: StoreOnly<Arc<ForeignNodes>>,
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
            foreign_nodes: StoreOnly::default(),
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
    /// The types of long texts (`get_type_of_literal_text`), by `text_key`.
    long_string_literal_types: CacheKeyMap<TypeId>,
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
        keep_heap(self);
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

    /// The errors of the start that are in no file.
    pub(crate) fn start_global_diagnostics(&self) -> Vec<Diagnostic> {
        let errors = self.start_errors.iter();
        errors
            .filter(|error| error.file.is_nil())
            .cloned()
            .collect()
    }

    /// The start is over, and this checker is a worker from now on.
    pub(crate) fn end_start(&mut self) {
        // The filters are for all workers, so they must be there now.
        for t in self.augment_globals() {
            self.resolve_structured_type_members(t);
        }
        // Go does it at the end of the first file that each checker checks.
        self.produce_deferred_diagnostics();
        self.publish_start();
        self.start_errors = Arc::new(self.job.diagnostics.all().to_vec());
        let nodes = ForeignNodes::new(&self.job);
        self.foreign_nodes = StoreOnly::new(true, || Arc::new(nodes));
        self.end_file();
        self.job = FileJob::with_errors(self.start_errors.iter().cloned());
        self.heap.give_to_all();
    }
}

thread_local! {
    /// The checkers that this thread does not use any more. All workers can use
    /// the objects of their heaps.
    static ENDED: RefCell<Vec<Box<Checker>>> = const { RefCell::new(Vec::new()) };
}

/// Ends the work of `checker`. Its heap lives until `free_ended_checkers`.
pub(crate) fn keep_heap(checker: Box<Checker>) {
    ENDED.with(|ended| ended.borrow_mut().push(checker));
}

/// Frees the checkers of `keep_heap`, when all workers of the store have ended.
pub(crate) fn free_ended_checkers() {
    drop(ENDED.take());
}

/// The process ends: nobody needs their memory.
pub(crate) fn forget_ended_checkers() {
    std::mem::forget(ENDED.take());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::utilities_p1::union_sort_tests::with_alias_types;
    use std::sync::Barrier;

    /// The workers of one start compute the same types at the same time. All
    /// get the same handles, and the job of the file gets each node that the
    /// others leave to it.
    #[test]
    fn workers_have_one_store() {
        const SOURCE: &str = "
            type A = { a: string } | { b: number };
            type B = { [K in 'x' | 'y']: A };
            type C = B['x'] & { c: keyof B };
            type D = C extends { c: infer U } ? [U, C] : never;";
        with_alias_types(SOURCE, |c, types| {
            let program = c.program;
            let file = get_source_file_of_node(types[1].symbol().declarations()[0]);
            const THREADS: usize = 8;
            for _ in 0..20 {
                let mut first = Checker::first(THREADS, true, false);
                first.end_start();
                let barrier = &Barrier::new(THREADS);
                let types: Vec<Vec<TypeId>> = std::thread::scope(|scope| {
                    let threads: Vec<_> = (0..THREADS)
                        .map(|index| {
                            let start = first.start();
                            scope.spawn(move || {
                                let _program = crate::core::enter_program(Some(program));
                                let mut worker = Checker::with_start(index, start);
                                let aliases = file.statements();
                                barrier.wait();
                                assert!(worker.leave_to_job(file, aliases[index % 4]));
                                let mut types: Vec<TypeId> = (aliases.iter())
                                    .map(|alias| worker.get_type_from_type_node(alias.type_()))
                                    .collect();
                                // No node has this one: it is found by its content.
                                let parts = [worker.string_type, worker.bigint_type];
                                types.push(worker.get_union_type(&parts));
                                // The other workers use the objects of its heap.
                                std::mem::forget(worker);
                                types
                            })
                        })
                        .collect();
                    (threads.into_iter())
                        .map(|thread| thread.join().unwrap())
                        .collect()
                });
                assert!(types.iter().all(|it| *it == types[0]));

                let mut worker = first.worker();
                worker.begin_file(file);
                assert!(worker.take_foreign_nodes(file));
                assert_eq!(worker.source_file_links(file).deferred_nodes.len(), 4);
                assert!(!worker.take_foreign_nodes(file));
            }
        });
    }
}
