//! Port of Effect-TS/tsgo `internal/typeparser/unroll_members.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

impl TypeParser<'_> {
    /// The members of a union type, else the type itself. None for nil.
    // Go: typeparser/unroll_members.go UnrollUnionMembers
    pub fn unroll_union_members(&mut self, t: TypeId) -> List<TypeId> {
        if t.is_nil() {
            List::NIL
        } else if t.flags().intersects(TypeFlags::UNION) {
            t.types()
        } else {
            List::new(&self.checker.heap, &[t])
        }
    }
}
