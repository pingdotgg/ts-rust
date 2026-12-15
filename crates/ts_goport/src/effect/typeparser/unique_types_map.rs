// Go: internal/typeparser/unique_types_map.go

use crate::effect::typeparser::TypeParser;
use crate::prelude::*;

impl TypeParser<'_> {
    // Go: typeparser/unique_types_map.go AppendToUniqueTypesMap
    /// Adds the members of a union to `known`, but no member that is equal to
    /// one there, and none for which `exclude` gives true. Returns the index
    /// in `known` of each member.
    pub fn add_unique_types(
        &mut self,
        known: &mut Vec<TypeId>,
        union: TypeId,
        exclude: fn(&mut TypeParser<'_>, TypeId) -> bool,
    ) -> Vec<usize> {
        let mut indexes = Vec::new();
        let mut to_test = vec![union];
        while let Some(t) = to_test.pop() {
            if t.is_nil() || exclude(self, t) {
                continue;
            }
            if t.flags().intersects(TypeFlags::UNION) {
                to_test.extend_from_slice(&t.types());
                continue;
            }
            let equal = known.iter().position(|&other| {
                self.checker.is_type_assignable_to(other, t)
                    && self.checker.is_type_assignable_to(t, other)
            });
            indexes.push(equal.unwrap_or(known.len()));
            if equal.is_none() {
                known.push(t);
            }
        }
        indexes
    }
}
