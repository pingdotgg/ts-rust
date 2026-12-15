//! The members of a union under construction, as sorted runs.
//!
//! PERF: no Go file. Go `addTypesToUnion` makes one list of all members and
//! sorts it with `slices.SortStableFunc(types, CompareTypes)`. The members
//! of a union are sorted already, and most other lists have few runs, so
//! this keeps the runs and merges them.
//!
//! The merge gives the list of Go's sort, and has its effects, for these
//! reasons.
//! - `CompareTypes` orders the types step by step. It has an effect in one
//!   place: the last step of `compareSymbolsWorker` gives an id to a symbol
//!   that has none. A merge does not do that: it gives up
//!   (`TypeOrder::needs_id`), and Go's sort runs.
//! - The steps are transitive but in two places: two files with one index in
//!   `compareNodes`, and an instantiation expression type against another
//!   object type. When a compare of this checker meets one of them, the
//!   checker stops to merge (`TypeOrder::not_transitive`).
//! - Two types that are equal in the steps before such a place have only
//!   such types between them in the sorted list. All neighbors in the list
//!   were compared: by this merge, or by the sort that made their run. So if
//!   no compare gave up, no pair of the list reaches such a place: the order
//!   is a strict total order, and there is one sorted list.

use crate::checker::utilities_p1::get_sort_order_flags;
use crate::prelude::*;
use smallvec::SmallVec;
use std::cell::Cell;

/// What the compares of types of a checker met.
#[derive(Debug, Default)]
pub(crate) struct TypeOrder {
    /// A merge is running: a compare must not give a symbol an id.
    pub(crate) merging: Cell<bool>,
    /// A compare of this merge needs a symbol id.
    pub(crate) needs_id: Cell<bool>,
    /// A compare was at a place where Go's order is not transitive.
    pub(crate) not_transitive: Cell<bool>,
}

/// The bit of `includes` for a fresh literal type. Go has no such flag and
/// looks at each member.
pub(crate) const INCLUDES_FRESH_LITERAL: TypeFlags = TypeFlags::RESERVED3;

/// Sorted runs in one list. `starts` has the start of each run but the first.
#[derive(Default)]
struct Runs {
    types: TypeSet,
    starts: SmallVec<[usize; 8]>,
}

impl Checker {
    /// The members of `source_types` as Go `addTypesToUnion` gives them, or
    /// `None` when only Go's sort can tell the order (see the file comment).
    pub(crate) fn merge_types_of_union(
        &self,
        source_types: &[TypeId],
    ) -> Option<(TypeSet, TypeFlags)> {
        let order = &self.type_order;
        if order.not_transitive.get() {
            return None;
        }
        order.merging.set(true);
        let result = self.merge_runs(source_types);
        order.merging.set(false);
        if order.needs_id.replace(false) || order.not_transitive.get() {
            return None;
        }
        Some(result)
    }

    fn merge_runs(&self, source_types: &[TypeId]) -> (TypeSet, TypeFlags) {
        let mut runs = Runs {
            types: TypeSet::with_capacity(source_types.len()),
            starts: SmallVec::new(),
        };
        let mut includes = TypeFlags::NONE;
        let mut last_type = TypeId::NIL;
        for &t in source_types {
            if t == last_type {
                continue;
            }
            last_type = t;
            if t.flags().intersects(TypeFlags::UNION) {
                if t.alias().is_some() || t.origin().is_some() {
                    includes |= TypeFlags::UNION;
                }
                let members = t.types();
                let added = self.member_includes_of_union(t);
                if !added.intersects(TypeFlags::NEVER)
                    && (self.strict_null_checks || !added.intersects(TypeFlags::NULLABLE))
                {
                    includes |= added;
                    self.append_run(&mut runs, &members);
                } else {
                    for &s in &members {
                        self.append_type(&mut runs, &mut includes, s);
                    }
                }
            } else {
                self.append_type(&mut runs, &mut includes, t);
            }
        }
        while !runs.starts.is_empty() {
            runs = self.merge_neighbors(&runs);
        }
        (runs.types, includes)
    }

    /// Adds one type that is not a union.
    // Go: checker/checker.go:26364 addType
    fn append_type(&self, runs: &mut Runs, includes: &mut TypeFlags, t: TypeId) {
        // We ignore 'never' types in unions
        if t.flags().intersects(TypeFlags::NEVER) {
            return;
        }
        *includes |= self.includes_of_type(t);
        if self.strict_null_checks || !t.flags().intersects(TypeFlags::NULLABLE) {
            self.append_run(runs, &[t]);
        }
    }

    /// Adds a sorted list. It continues the last run when it sorts after it.
    fn append_run(&self, runs: &mut Runs, run: &[TypeId]) {
        let mut run = run;
        if let Some(&last) = runs.types.last() {
            if last == run[0] {
                run = &run[1..];
            } else if self.type_order_of(last, run[0]) > 0 {
                runs.starts.push(runs.types.len());
            }
        }
        runs.types.extend_from_slice(run);
    }

    /// Merges each two runs that are neighbors.
    fn merge_neighbors(&self, runs: &Runs) -> Runs {
        let mut merged = Runs {
            types: TypeSet::with_capacity(runs.types.len()),
            starts: SmallVec::new(),
        };
        let mut start = 0;
        let mut ends = runs.starts.iter().copied().chain([runs.types.len()]);
        while let Some(middle) = ends.next() {
            if start > 0 {
                merged.starts.push(merged.types.len());
            }
            let first = &runs.types[start..middle];
            let end = ends.next().unwrap_or(middle);
            self.merge_two(first, &runs.types[middle..end], &mut merged.types);
            start = end;
        }
        merged
    }

    /// Adds the merge of two sorted lists to `out`. A type of both lists
    /// comes once.
    fn merge_two(&self, a: &[TypeId], b: &[TypeId], out: &mut TypeSet) {
        let (long, short) = if a.len() < b.len() { (b, a) } else { (a, b) };
        if short.len() * 8 <= long.len() {
            // A search for each type of the short list needs fewer compares.
            let mut rest = long;
            for &t in short {
                let (i, found) = self.search_union_types(rest, t);
                out.extend_from_slice(&rest[..i]);
                out.push(t);
                rest = &rest[i + usize::from(found)..];
            }
            out.extend_from_slice(rest);
            return;
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            let (x, y) = (a[i], b[j]);
            if x == y {
                i += 1;
                j += 1;
                out.push(x);
            } else if self.type_order_of(x, y) < 0 {
                i += 1;
                out.push(x);
            } else {
                j += 1;
                out.push(y);
            }
        }
        out.extend_from_slice(&a[i..]);
        out.extend_from_slice(&b[j..]);
    }

    /// `compare_types` of two different types. The flags tell most answers.
    #[inline]
    fn type_order_of(&self, t1: TypeId, t2: TypeId) -> i32 {
        let (f1, f2) = (get_sort_order_flags(t1), get_sort_order_flags(t2));
        if f1 != f2 {
            return if f1 < f2 { -1 } else { 1 };
        }
        self.compare_types(t1, t2)
    }

    /// The flags that the members of a union add to `includes`, kept in the
    /// union.
    fn member_includes_of_union(&self, union: TypeId) -> TypeFlags {
        let mut includes = union.member_includes();
        if includes == TypeFlags::NONE {
            for t in union.types() {
                includes |= self.includes_of_type(t);
            }
            union.set_member_includes(includes);
        }
        includes
    }

    /// What Go `addType` adds to `includes` for `t`, and
    /// `INCLUDES_FRESH_LITERAL`.
    fn includes_of_type(&self, t: TypeId) -> TypeFlags {
        let flags = t.flags();
        let object_flags = t.object_flags();
        let mut includes = flags & TypeFlags::INCLUDES_MASK;
        if flags.intersects(TypeFlags::INSTANTIABLE) {
            includes |= TypeFlags::INCLUDES_INSTANTIABLE;
        }
        if flags.intersects(TypeFlags::INTERSECTION)
            && object_flags.intersects(ObjectFlags::IS_CONSTRAINED_TYPE_VARIABLE)
        {
            includes |= TypeFlags::INCLUDES_CONSTRAINED_TYPE_VARIABLE;
        }
        if t == self.wildcard_type {
            includes |= TypeFlags::INCLUDES_WILDCARD;
        }
        if self.is_error_type(t) {
            includes |= TypeFlags::INCLUDES_ERROR;
        }
        if !self.strict_null_checks
            && flags.intersects(TypeFlags::NULLABLE)
            && !object_flags.intersects(ObjectFlags::CONTAINS_WIDENING_TYPE)
        {
            includes |= TypeFlags::INCLUDES_NON_WIDENING_TYPE;
        }
        if self.is_fresh_literal_type(t) {
            includes |= INCLUDES_FRESH_LITERAL;
        }
        includes
    }
}
