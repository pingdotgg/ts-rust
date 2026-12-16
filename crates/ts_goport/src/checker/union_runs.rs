//! The sort of the members of a union under construction.
//!
//! PERF: no Go file. Go `addTypesToUnion` makes one list of all members and
//! sorts it with `slices.SortStableFunc(types, CompareTypes)`. The members
//! of a union are sorted already, and most other lists have few sorted runs,
//! so this merges the runs.
//!
//! The merge gives the list of Go's sort, and has its effects, for these
//! reasons.
//! - `CompareTypes` compares two types step by step. It has an effect in one
//!   place: the last step of `compareSymbolsWorker` gives an id to a symbol
//!   that has none. A merge does not do that. It gives up
//!   (`TypeOrder::needs_id`), and Go's sort runs.
//! - The steps are transitive but in two places: two files with one index in
//!   `compareNodes`, and an instantiation expression type (`f<string>`)
//!   against another object type whose symbol has the same name (a spread can
//!   give the symbol of such a type to a new type). When a compare of this
//!   checker meets one of them, the checker stops to merge
//!   (`TypeOrder::not_transitive`).
//! - Two types that are equal in the steps before such a place have only
//!   such types between them in the sorted list. All neighbors in the list
//!   were compared: by this merge, or by the sort that made their run (a
//!   filter only takes types out of a run). So if no compare gave up, no pair
//!   of the list reaches such a place. Then the order is a strict total
//!   order, and there is one sorted list.

use crate::checker::utilities_p1::get_sort_order_flags;
use crate::prelude::*;
use goport_cell::small::SmallVec;
use goport_cell::writers::allow;
use std::cell::{Cell, RefCell};

/// What the compares of the types and symbols of a checker met.
#[derive(Debug, Default)]
pub(crate) struct TypeOrder {
    /// A merge or a sort is running that must not give a symbol an id.
    pub(crate) merging: Cell<bool>,
    /// A compare of it needs a symbol id, so its result is not valid.
    pub(crate) needs_id: Cell<bool>,
    /// A compare was at a place where Go's order is not transitive.
    pub(crate) not_transitive: Cell<bool>,
    /// The pairs of types (their `bits`) with equal parts, for
    /// `compare_type_structure`.
    pub(crate) equal_parts: RefCell<FxHashSet<(u32, u32)>>,
    /// How many pairs of parts were compared without ids.
    pub(crate) compared_parts: Cell<u32>,
    /// The results of long compares (`compare_members`).
    long_compares: RefCell<FxHashMap<(u32, u32), i32>>,
}

/// A compare with more parts than this is a long one.
const LONG_COMPARE: u32 = 64;

/// The bit of `includes` for a fresh literal type. Go has no such flag and
/// looks at each member.
pub(crate) const INCLUDES_FRESH_LITERAL: TypeFlags = TypeFlags::RESERVED3;

impl Checker {
    /// Sorts `types` and removes the repeated types, as Go `addTypesToUnion`
    /// does at its end. `unions` has the places in `types` (start and end)
    /// of the members of a union. False when only Go's sort can tell the
    /// order; then `types` did not change.
    pub(crate) fn merge_sorted_runs(&self, types: &mut TypeSet, unions: &[(usize, usize)]) -> bool {
        let order = &self.type_order;
        if order.not_transitive.get() {
            return false;
        }
        order.merging.set(true);
        let merged = self.merge_runs(types, unions);
        order.merging.set(false);
        if order.needs_id.replace(false) || order.not_transitive.get() {
            return false;
        }
        if let Some(merged) = merged {
            *types = merged;
        }
        true
    }

    /// `compare_types`. In a store it keeps the result of a long compare.
    // PERF: without ids two mapped types of one declaration can have 10,000
    // parts that are equal. t3-mobile makes the same few unions of such types
    // 200 times, and that was 6% of the instructions of a store.
    #[inline]
    fn compare_members(&self, t1: TypeId, t2: TypeId) -> i32 {
        // The others have no parts.
        let can_be_long = TypeFlags::STRUCTURED_OR_INSTANTIABLE;
        if self.has_frames() && t1.flags().intersects(can_be_long) {
            return self.compare_in_store(t1, t2);
        }
        self.compare_types(t1, t2)
    }

    #[inline(never)]
    fn compare_in_store(&self, t1: TypeId, t2: TypeId) -> i32 {
        let order = &self.type_order;
        let pair = (t1.bits(), t2.bits());
        let long = order.long_compares.borrow();
        if !long.is_empty()
            && let Some(&known) = long.get(&pair)
        {
            return known;
        }
        drop(long);
        let before = order.compared_parts.get();
        let c = self.compare_types(t1, t2);
        if order.compared_parts.get().wrapping_sub(before) > LONG_COMPARE && !order.needs_id.get() {
            order.long_compares.borrow_mut().insert(pair, c);
        }
        c
    }

    /// The merged list, or `None` when `types` is one run.
    fn merge_runs(&self, types: &[TypeId], unions: &[(usize, usize)]) -> Option<TypeSet> {
        // The start of each run but the first.
        let mut starts: SmallVec<[usize; 16]> = SmallVec::new();
        let mut repeats = false;
        let mut unions = unions.iter().peekable();
        let mut i = 0;
        while i < types.len() {
            if i > 0 {
                let c = self.compare_members(types[i - 1], types[i]);
                repeats |= c == 0;
                if c > 0 {
                    starts.push(i);
                }
            }
            i = unions.next_if(|u| u.0 == i).map_or(i + 1, |u| u.1);
        }
        if starts.is_empty() && !repeats {
            return None;
        }
        let mut list = TypeSet::new();
        // Each round merges each two runs that are neighbors.
        while !starts.is_empty() {
            let from = if list.is_empty() { types } else { &list };
            let mut merged = TypeSet::with_capacity(from.len());
            let mut new_starts = SmallVec::new();
            let mut start = 0;
            let mut ends = starts.iter().copied().chain([from.len()]);
            while let Some(middle) = ends.next() {
                if start > 0 {
                    new_starts.push(merged.len());
                }
                let end = ends.next().unwrap_or(middle);
                self.merge_two_runs(&from[start..middle], &from[middle..end], &mut merged);
                start = end;
            }
            list = merged;
            starts = new_starts;
        }
        if repeats {
            if list.is_empty() {
                list.extend_from_slice(types);
            }
            list.dedup();
        }
        Some(list)
    }

    /// Adds the merge of two sorted lists to `out`. A type of both lists
    /// comes once. The last type of `a` sorts after the first type of `b`.
    fn merge_two_runs(&self, a: &[TypeId], b: &[TypeId], out: &mut TypeSet) {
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
        if a.len() == 1 {
            out.push(b[0]);
            j = 1;
        }
        while i < a.len() && j < b.len() {
            let c = self.compare_members(a[i], b[j]);
            out.push(if c > 0 { b[j] } else { a[i] });
            i += usize::from(c <= 0);
            j += usize::from(c >= 0);
        }
        out.extend_from_slice(&a[i..]);
        out.extend_from_slice(&b[j..]);
    }

    /// The flags that the members of a union add to `includes` in Go
    /// `addTypesToUnion`. The union keeps them.
    pub(crate) fn includes_of_union_members(&self, union: TypeId) -> TypeFlags {
        let mut includes = union.member_includes();
        if includes == TypeFlags::NONE {
            for t in union.types() {
                includes |= self.includes_of_union_member(t);
            }
            allow(|| union.set_member_includes(includes));
        }
        includes
    }

    /// The flags that `t` adds to `includes` in Go `addTypesToUnion`, and
    /// `INCLUDES_FRESH_LITERAL`.
    pub(crate) fn includes_of_union_member(&self, t: TypeId) -> TypeFlags {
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
