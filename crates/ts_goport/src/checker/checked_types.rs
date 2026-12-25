//! PERF, not in TypeScript-Go: the types that the check of a file gives its
//! expressions, for the rules that run after it. Effect-TS/tsgo has the same
//! (`internal/typeparser/checked_expression_types.go` and patch 033).
//!
//! A rule asks for the type of nearly each node of the file. Without this the
//! checker checks each expression again, with all expressions in it.
//!
//! Only `--lint` turns it on, for the check of each file (`Checker::keep_types_of`).

use crate::prelude::*;

/// See the head of this file.
#[derive(Default)]
pub(super) struct CheckedTypes {
    /// The check of this file is done, so its types are final. Nil for none.
    file: Node,
    /// Also the types of expressions in other files that a check has asked for.
    types: LinkStore<TypeId>,
}

impl Checker {
    /// From now on the type of each expression is kept, until `use_checked_types`.
    /// Not in a store: there a type can end before the rules run.
    pub fn keep_checked_types(&mut self) {
        if !self.has_frames() {
            self.checked_types.get_or_insert_default();
            self.watches_expressions = true;
        }
    }

    /// The rules of `file` run now. `checked_type` answers for this file, and what
    /// they ask is not kept.
    pub fn use_checked_types(&mut self, file: Node) {
        self.watches_expressions = self.tracer.is_some();
        // A file that gets no check has no types from it.
        let links = self.find_source_file_links(file);
        let is_checked = links.is_some_and(|links| links.type_checked);
        if let Some(checked) = &mut self.checked_types {
            checked.file = if is_checked { file } else { Node::NIL };
        }
    }

    /// The rules of the file are done.
    pub fn end_checked_types(&mut self) {
        if let Some(checked) = &mut self.checked_types {
            checked.file = Node::NIL;
        }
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
        file.is_some() && checked.is_some_and(|checked| checked.file == file)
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
        let Some(checked) = &self.checked_types else {
            return TypeId::NIL;
        };
        if checked.file.is_nil() {
            return TypeId::NIL;
        }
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
