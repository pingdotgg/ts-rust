//! Go keeps these functions in fields of the checker, so that it makes each
//! closure once (Go: checker/checker.go:1282 initializeClosures). Here they are
//! methods.

use crate::diagnostics::Message;
use crate::prelude::*;

impl Checker {
    pub fn compare_symbols(&mut self, a: SymbolId, b: SymbolId) -> i32 {
        self.compare_symbols_worker(a, b)
    }

    pub fn compare_symbol_chains(&mut self, a: &[SymbolId], b: &[SymbolId]) -> i32 {
        self.compare_symbol_chains_worker(a, b)
    }

    // PORT: takes the plain Go message. A caller that defers the "cannot
    // find name" message calls `NameResolver::resolve` with a `NameNotFound`.
    pub fn resolve_name(
        &mut self,
        location: Node,
        name: impl Into<Name>,
        meaning: SymbolFlags,
        name_not_found_message: Option<&'static Message>,
        is_use: bool,
        exclude_globals: bool,
    ) -> SymbolId {
        self.create_name_resolver().resolve(
            self,
            location,
            name.into(),
            meaning,
            name_not_found_message.map(NameNotFound::Message),
            is_use,
            exclude_globals,
        )
    }

    pub fn evaluate(&mut self, expr: Node, location: Node) -> EvaluatorResult {
        let evaluate_entity =
            |c: &mut Self, expr: Node, location: Node| c.evaluate_entity(expr, location);
        crate::evaluator::evaluate_expression(self, &evaluate_entity, expr, location)
    }

    pub fn is_primitive_or_object_or_empty_type(&mut self, t: TypeId) -> bool {
        t.flags()
            .intersects(TypeFlags::PRIMITIVE | TypeFlags::NON_PRIMITIVE)
            || self.is_empty_anonymous_object_type(t)
    }

    pub fn contains_missing_type(&self, t: TypeId) -> bool {
        t == self.missing_type
            || t.flags().intersects(TypeFlags::UNION) && t.types()[0] == self.missing_type
    }

    /// Go `c.couldContainTypeVariables(t)`. Go stores a func field that only
    /// calls the worker, so the port has no field and calls it directly. The
    /// first two worker tests run inline here, because they answer most calls.
    #[inline]
    pub fn could_contain_type_variables(&mut self, t: TypeId) -> bool {
        if !t.flags().intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
            return false;
        }
        if t.object_flags()
            .intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES_COMPUTED)
        {
            return t
                .object_flags()
                .intersects(ObjectFlags::COULD_CONTAIN_TYPE_VARIABLES);
        }
        self.could_contain_type_variables_worker(t)
    }

    pub fn is_string_index_signature_only_type(&mut self, t: TypeId) -> bool {
        self.is_string_index_signature_only_type_worker(t)
    }

    pub fn mark_node_assignments(&mut self, node: Node) -> bool {
        self.mark_node_assignments_worker(node)
    }
}
