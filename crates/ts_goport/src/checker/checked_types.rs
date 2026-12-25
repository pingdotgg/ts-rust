//! PERF, not in TypeScript-Go: the types that the check of a file gives its
//! expressions, for the rules that run after it. Effect-TS/tsgo has the same
//! (`internal/typeparser/checked_expression_types.go` and patch 033).
//!
//! A rule asks for the type of nearly each node of the file. Without this the
//! checker checks each expression again, with all expressions in it.
//!
//! Only `--lint` turns it on, for one file at a time (`Checker::keep_types_of`).

use crate::prelude::*;

/// See the head of this file.
pub(super) struct CheckedTypes {
    file: Node,
    /// The check of the file is done, so the types are final.
    is_done: bool,
    types: LinkStore<TypeId>,
}

impl Checker {
    /// From now on the type of each expression is kept, until `stop_keeping_types`.
    /// Not in a store: there a type can end before the rules run.
    pub fn keep_types_of(&mut self, file: Node) {
        if !self.has_frames() {
            self.checked_types = Some(Box::new(CheckedTypes {
                file,
                is_done: false,
                types: LinkStore::default(),
            }));
            self.watches_expressions = true;
        }
    }

    /// The check of the file is done: what the rules ask is not kept.
    pub fn stop_keeping_types(&mut self) {
        self.watches_expressions = self.tracer.is_some();
        // A file that gets no check has no types from it.
        let Some(mut checked) = self.checked_types.take() else {
            return;
        };
        let links = self.find_source_file_links(checked.file);
        if links.is_some_and(|links| links.type_checked) {
            checked.is_done = true;
            self.checked_types = Some(checked);
        }
    }

    pub fn forget_checked_types(&mut self) {
        self.checked_types = None;
    }

    /// The check of `node` gave `t`. Only a final check counts: not one for an
    /// inference, and not one that only wants the type. The last one wins, because
    /// the errors come from it.
    // Go: typeparser/checked_expression_types.go RecordCheckedExpressionType
    #[inline(never)]
    pub(super) fn keep_checked_type(&mut self, node: Node, check_mode: CheckMode, t: TypeId) {
        if check_mode.without(CheckMode::CONTEXTUAL) == CheckMode::NORMAL
            && let Some(checked) = &mut self.checked_types
        {
            checked.types.set(node, t);
        }
    }

    /// The types of the expressions of `file` are kept.
    pub fn has_checked_types(&self, file: Node) -> bool {
        let checked = self.checked_types.as_ref();
        checked.is_some_and(|checked| checked.is_done && checked.file == file)
    }

    /// The type that a check gave `node`, as it is. Also for the name in `{ a }`,
    /// where it is the type of the value.
    #[inline]
    pub fn checked_type_as_is(&self, node: Node) -> TypeId {
        let types = self.checked_types.as_ref().map(|checked| &checked.types);
        let t = types.and_then(|types| types.try_get(node));
        t.unwrap_or_default()
    }

    /// The type that the check of its file gave the expression `node`. Nil when it
    /// has none.
    // Go: typeparser/checked_expression_types.go checkedExpressionType
    pub fn checked_type(&mut self, mut node: Node) -> TypeId {
        let Some(checked) = self.checked_types.as_ref().filter(|types| types.is_done) else {
            return TypeId::NIL;
        };
        if !is_expression_node(node) || is_part_of_type_node(node) {
            return TypeId::NIL;
        }
        if is_right_side_of_qualified_name_or_property_access(node) {
            node = node.parent();
        }
        let mut t = checked.types.try_get(node).unwrap_or_default();
        // The type of some expressions is kept in the links of the checker, and it
        // can be there from before the check of the file.
        if t.is_nil() {
            t = self.linked_type(node);
        }
        if t.is_nil() || get_source_file_of_node(node) != checked.file {
            return TypeId::NIL;
        }
        self.get_regular_type_of_literal_type(t)
    }
}
