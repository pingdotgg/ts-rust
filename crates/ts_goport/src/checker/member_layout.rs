//! The members of resolved structured types: Go `StructuredType.members` and
//! `StructuredType.properties`. All reads and writes of the two fields go
//! through the functions here.

use crate::prelude::*;
use goport_cell::list::Scalar;

/// The places of the two fields. KINDS: Object and the kinds that embed it,
/// Union, Intersection.
const MEMBERS: usize = 40;
const PROPERTIES: usize = 44;

impl TypeId {
    /// Go `len(t.properties) != 0`. Makes no member.
    // Go: checker/types.go hasProperties (ts#64915)
    #[inline]
    #[must_use]
    pub fn has_properties(self) -> bool {
        !List::<SymbolId>::load(self.bits(), PROPERTIES).is_empty()
    }

    /// The members as declared, by name: for the names, flags and
    /// declarations only. Makes no member.
    #[inline]
    #[must_use]
    pub fn layout_members(self) -> SymbolTable {
        SymbolTable::load(self.bits(), MEMBERS)
    }

    /// Go `t.members = members`.
    #[inline]
    pub(super) fn set_members(self, members: SymbolTable) {
        debug_assert!(self.kind().is_structured(), "{:?}", self.kind());
        SymbolTable::store(self.bits(), MEMBERS, members);
    }

    /// Go `t.properties = properties`.
    #[inline]
    pub(super) fn set_properties(self, properties: List<SymbolId>) {
        List::store(self.bits(), PROPERTIES, properties);
    }
}

// The readers. `t` is a structured type (`resolve_structured_type_members`).
impl Checker {
    /// Go `t.members[name]`: the member, or nil.
    // Go: checker/types.go getMember (ts#64915)
    #[inline]
    pub fn get_member<'a>(&mut self, t: TypeId, name: impl Into<TableKey<'a>>) -> SymbolId {
        t.layout_members().get(name)
    }

    /// Go `t.members`, a full table.
    // Go: checker/types.go getMembers (ts#64915)
    #[inline]
    pub fn get_members(&mut self, t: TypeId) -> SymbolTable {
        t.layout_members()
    }

    /// Go `t.properties`: all members, in property order.
    // Go: checker/types.go getProperties (ts#64915)
    #[inline]
    pub fn get_properties(&mut self, t: TypeId) -> List<SymbolId> {
        List::load(t.bits(), PROPERTIES)
    }

    /// The properties as declared: for the names, flags and declarations
    /// only. Makes no member.
    // Go: checker/types.go getLayoutProperties (ts#64915)
    #[inline]
    #[must_use]
    pub fn layout_properties(&self, t: TypeId) -> List<SymbolId> {
        List::load(t.bits(), PROPERTIES)
    }
}
