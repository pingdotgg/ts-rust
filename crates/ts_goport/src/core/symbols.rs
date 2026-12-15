//! Names, symbols and symbol tables. They live in the object heap (`goport_cell::heap`), in the memory
//! of their file or, for the symbols that a checker makes, of the checker.

use super::Node;
use crate::checker::ValueSymbolLinks;
use crate::flags::{CheckFlags, SymbolFlags};
use goport_cell::atom::{Atom, Known};
use goport_cell::heap::Bump;
use goport_cell::list::{Column, List, Word};
use goport_cell::table::{NameMap, NameMapIter};
use goport_cell::{heap_struct, scalar_newtype};

// ── Name ──────────────────────────────────────────────────────────────

/// A symbol name, identifier text or symbol table key (Go `string`). Every
/// distinct text is stored once for the process, so `==` compares two
/// 4-byte handles. It orders and prints like the `str` it holds.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct Name(pub(crate) Atom);

scalar_newtype!(Name: Atom;);

impl Word for Name {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self.id()
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        Self::from_id(bits)
    }
}

impl Name {
    /// Go `""`.
    pub const EMPTY: Self = Self(Atom::EMPTY);

    /// The text. Interned text lives until the process ends.
    #[inline]
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.0.as_str()
    }

    #[inline(always)]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    #[inline(always)]
    #[must_use]
    pub fn len(self) -> usize {
        self.0.len()
    }

    /// The identity of the name, for a key. It is valid only in this process.
    #[inline(always)]
    #[must_use]
    pub const fn id(self) -> u32 {
        self.0.bits()
    }

    /// The name whose `id` is `id`.
    #[inline(always)]
    #[must_use]
    pub const fn from_id(id: u32) -> Self {
        Self(Atom::of(id))
    }

    /// True when the text starts with `INTERNAL_SYMBOL_NAME_PREFIX`.
    #[inline]
    #[must_use]
    pub fn is_internal(self) -> bool {
        self.as_str()
            .starts_with(crate::ast::INTERNAL_SYMBOL_NAME_PREFIX)
    }

    /// True when the text is `INTERNAL_SYMBOL_NAME_DEFAULT` ("default").
    #[inline]
    #[must_use]
    pub fn is_default_symbol_name(self) -> bool {
        self.0 == goport_cell::known!("default")
    }

    /// The name with this text when something interned it.
    #[must_use]
    pub fn find(text: &str) -> Option<Self> {
        Atom::get(text).map(Self)
    }
}

impl std::hash::Hash for Name {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u32(self.id());
    }
}

impl PartialOrd for Name {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Name {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        if self.0 == other.0 {
            return std::cmp::Ordering::Equal;
        }
        self.as_str().cmp(other.as_str())
    }
}

impl std::ops::Deref for Name {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Debug for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.as_str(), f)
    }
}

impl From<&str> for Name {
    fn from(s: &str) -> Self {
        Self(Atom::new(s))
    }
}

impl From<String> for Name {
    fn from(s: String) -> Self {
        Self(Atom::new(&s))
    }
}

impl From<&String> for Name {
    fn from(s: &String) -> Self {
        Self(Atom::new(s))
    }
}

/// Interns the text of a key that has no name yet.
impl From<TableKey<'_>> for Name {
    #[inline]
    fn from(key: TableKey<'_>) -> Self {
        match key {
            TableKey::Name(name) => name,
            TableKey::Text(text) => text.into(),
        }
    }
}

impl From<&Name> for Name {
    fn from(s: &Name) -> Self {
        *s
    }
}

impl From<Known> for Name {
    #[inline(always)]
    fn from(s: Known) -> Self {
        Self(s.atom())
    }
}

impl PartialEq<Known> for Name {
    #[inline(always)]
    fn eq(&self, other: &Known) -> bool {
        self.0 == other.atom()
    }
}

impl PartialEq<Name> for Known {
    #[inline(always)]
    fn eq(&self, other: &Name) -> bool {
        other.0 == self.atom()
    }
}

impl From<std::borrow::Cow<'_, str>> for Name {
    fn from(s: std::borrow::Cow<'_, str>) -> Self {
        Self(Atom::new(&s))
    }
}

impl From<Name> for String {
    fn from(s: Name) -> Self {
        s.as_str().to_owned()
    }
}

macro_rules! name_eq_text {
    ($($text:ty)*) => {$(
        impl PartialEq<$text> for Name {
            #[inline]
            fn eq(&self, other: &$text) -> bool {
                self.as_str() == &other[..]
            }
        }
        impl PartialEq<Name> for $text {
            #[inline]
            fn eq(&self, other: &Name) -> bool {
                other.as_str() == &self[..]
            }
        }
    )*};
}
name_eq_text!(str &str String);

// ── Symbol table ──────────────────────────────────────────────────────

/// Go `ast.SymbolTable`: a map from names to symbols, in insert order. 4
/// bytes; a copy is the same table, as for a Go map. `NIL` is Go's nil map:
/// it reads as empty, and `set` panics. A table has no nil symbols: a nil
/// symbol is the same as no entry.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct SymbolTable(NameMap<SymbolId>);

scalar_newtype!(SymbolTable: NameMap<SymbolId>;);

impl Word for SymbolTable {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self.0.bits()
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        Self(NameMap::from_bits(bits))
    }
}

impl std::hash::Hash for SymbolTable {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u32(self.0.bits());
    }
}

impl std::fmt::Debug for SymbolTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        goport_cell::list::debug_handle("SymbolTable", self.0.bits(), f)
    }
}

/// A key of a table lookup: a `Name`, or a text that the lookup does not
/// intern.
#[derive(Clone, Copy, Debug)]
pub enum TableKey<'a> {
    Name(Name),
    Text(&'a str),
}

impl<'a> TableKey<'a> {
    /// The text of the key.
    #[must_use]
    pub fn text(self) -> &'a str {
        match self {
            TableKey::Name(name) => name.as_str(),
            TableKey::Text(text) => text,
        }
    }

    /// The name of the key, or `None` when no table can have it.
    #[inline]
    #[must_use]
    pub fn name(self) -> Option<Name> {
        match self {
            TableKey::Name(name) => Some(name),
            TableKey::Text(text) => Name::find(text),
        }
    }
}

impl From<Name> for TableKey<'_> {
    #[inline(always)]
    fn from(name: Name) -> Self {
        TableKey::Name(name)
    }
}
impl From<&Name> for TableKey<'_> {
    #[inline(always)]
    fn from(name: &Name) -> Self {
        TableKey::Name(*name)
    }
}
impl From<Known> for TableKey<'_> {
    #[inline(always)]
    fn from(name: Known) -> Self {
        TableKey::Name(name.into())
    }
}
impl<'a> From<&'a str> for TableKey<'a> {
    #[inline(always)]
    fn from(text: &'a str) -> Self {
        TableKey::Text(text)
    }
}
impl<'a> From<&'a String> for TableKey<'a> {
    #[inline(always)]
    fn from(text: &'a String) -> Self {
        TableKey::Text(text)
    }
}
impl<'a> From<&'a std::borrow::Cow<'_, str>> for TableKey<'a> {
    #[inline(always)]
    fn from(text: &'a std::borrow::Cow<'_, str>) -> Self {
        TableKey::Text(text)
    }
}

impl SymbolTable {
    pub const NIL: Self = Self(NameMap::NIL);

    /// Go `make(ast.SymbolTable)`.
    #[must_use]
    pub fn new(heap: &Bump) -> Self {
        Self(NameMap::new(heap, 0))
    }

    /// Go `make(ast.SymbolTable, room)`.
    #[must_use]
    pub fn with_capacity(heap: &Bump, room: usize) -> Self {
        Self(NameMap::new(heap, room))
    }

    /// Puts `n` symbols, each with another name, into a new table
    /// (`NameMap::fill`).
    pub fn fill(self, heap: &Bump, n: usize, mut symbol: impl FnMut(usize) -> SymbolId) {
        self.0.fill(heap, n, |i| {
            let symbol = symbol(i);
            (symbol.name().0, symbol)
        });
    }

    #[inline(always)]
    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0.is_nil()
    }

    #[inline(always)]
    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0.is_some()
    }

    /// The identity of the table.
    #[inline(always)]
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0.bits()
    }

    /// Go `table[name]`: the symbol, or nil.
    #[inline]
    #[must_use]
    pub fn get<'a>(self, name: impl Into<TableKey<'a>>) -> SymbolId {
        match name.into().name() {
            Some(name) => self.0.get(name.0),
            None => SymbolId::NIL,
        }
    }

    /// `get(name)` in a loop over the names of another table (`NameMap`).
    #[inline]
    #[must_use]
    pub fn get_in_order(self, name: Name, next: &mut u32) -> SymbolId {
        self.0.get_in_order(name.0, next)
    }

    /// The symbol at place `i` when its name is `name`, else nil.
    #[inline(always)]
    #[must_use]
    pub fn get_at(self, i: u32, name: Name) -> SymbolId {
        self.0.get_at(i, name.0)
    }

    /// True when the table is small and cannot have `name`.
    #[inline(always)]
    #[must_use]
    pub fn lacks(self, name: Name) -> bool {
        self.0.lacks(name.0)
    }

    /// The place of the name in insert order, for `symbol_at`. Only for a
    /// table from which nothing is deleted.
    #[inline]
    #[must_use]
    pub fn position<'a>(self, name: impl Into<TableKey<'a>>) -> Option<usize> {
        self.0.position(name.into().name()?.0)
    }

    /// The symbol that was inserted as number `i`, from 0.
    #[inline]
    #[must_use]
    pub fn symbol_at(self, i: usize) -> SymbolId {
        self.0.entry_at(i).1
    }

    /// The name of that symbol.
    #[inline]
    #[must_use]
    pub fn name_at(self, i: usize) -> Name {
        Name(self.0.entry_at(i).0)
    }

    /// The symbols in insert order. As for `position`.
    #[inline(always)]
    #[must_use]
    pub fn column(self) -> Column<SymbolId> {
        self.0.column()
    }

    /// The number of entries, with deleted ones. PERF: `len` counts them.
    #[inline(always)]
    #[must_use]
    pub fn slots(self) -> usize {
        self.0.slots()
    }

    /// Go `_, ok := table[name]`.
    #[inline]
    #[must_use]
    pub fn contains<'a>(self, name: impl Into<TableKey<'a>>) -> bool {
        self.get(name).is_some()
    }

    /// Go `table[name] = symbol`. `heap` is the memory of the owner of the
    /// table.
    #[inline]
    pub fn set(self, heap: &Bump, name: impl Into<Name>, symbol: SymbolId) {
        self.0.set(heap, name.into().0, symbol);
    }

    /// `set` for a name that the table does not have.
    #[inline]
    pub fn add(self, heap: &Bump, name: Name, symbol: SymbolId) {
        self.0.add(heap, name.0, symbol);
    }

    /// Go `delete(table, name)`.
    pub fn delete<'a>(self, name: impl Into<TableKey<'a>>) {
        if let Some(name) = name.into().name() {
            self.0.remove(name.0);
        }
    }

    /// Go `len(table)`.
    #[must_use]
    pub fn len(self) -> usize {
        self.0.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// The entries in insert order. Entries that are added while it runs are
    /// not seen.
    #[inline]
    #[must_use]
    pub fn iter(self) -> SymbolTableIter {
        SymbolTableIter(self.0.iter())
    }

    /// The symbols in insert order.
    #[inline]
    pub fn values(self) -> impl Iterator<Item = SymbolId> + Clone {
        self.0.values()
    }

    /// Go `maps.Clone(table)`.
    #[must_use]
    pub fn copy(self, heap: &Bump) -> Self {
        Self(self.0.copy(heap))
    }
}

/// The entries of a `SymbolTable`.
#[derive(Clone)]
pub struct SymbolTableIter(NameMapIter<SymbolId>);

impl Iterator for SymbolTableIter {
    type Item = (Name, SymbolId);
    #[inline]
    fn next(&mut self) -> Option<(Name, SymbolId)> {
        self.0.next().map(|(name, symbol)| (Name(name), symbol))
    }
}

impl IntoIterator for SymbolTable {
    type Item = (Name, SymbolId);
    type IntoIter = SymbolTableIter;
    #[inline]
    fn into_iter(self) -> SymbolTableIter {
        self.iter()
    }
}

// ── Symbol ────────────────────────────────────────────────────────────

heap_struct! {
    // Go: ast/symbol.go:10 Symbol
    /// Go `*ast.Symbol`. A checker does not write to a symbol that a binder
    /// made: other checkers read it.
    pub struct SymbolId: (60) [
        /// The Go id (`ast::get_symbol_id`), or 0 before the first use.
        go_id, publish_go_id: u32 = 32;
        /// `ValueSymbolLinks::state`: 0 until a checker takes `links`.
        links_state, publish_links_state: u32 = 36;
    ] {
        flags, set_flags: SymbolFlags = 0;
        /// Non-zero only in transient symbols created by Checker.
        check_flags, set_check_flags: CheckFlags = 4;
        name, set_name: Name = 8;
        declarations, set_declarations: List<Node> = 12;
        members, set_members: SymbolTable = 16;
        exports, set_exports: SymbolTable = 20;
        parent, set_parent: SymbolId = 24;
        export_symbol, set_export_symbol: SymbolId = 28;
        // 32 to 56: `links`.
        value_declaration, set_value_declaration: Node = 56;
    }
}

impl SymbolId {
    /// A new symbol. The caller counts it (`Checker::new_symbol`).
    #[inline]
    #[must_use]
    pub fn new(heap: &Bump, flags: SymbolFlags, name: impl Into<Name>) -> Self {
        let symbol = Self::alloc(heap);
        symbol.set_flags(flags);
        symbol.set_name(name.into());
        symbol
    }

    /// The links that are a part of the symbol, for the checker that has
    /// them. Use it only through the methods of `checker/links.rs`.
    #[inline(always)]
    #[must_use]
    pub const fn links(self) -> ValueSymbolLinks {
        ValueSymbolLinks::of(goport_cell::heap::after(self.bits(), 32))
    }

    /// `publish_go_id` and `publish_links_state` in one step. False when the
    /// symbol has an id or a checker has its links: then nothing changes.
    // PERF: one compare-and-swap in place of two.
    #[must_use]
    pub fn publish_id_and_links(self, id: u32, state: u32) -> bool {
        let both = u64::from(id) | u64::from(state) << 32;
        goport_cell::heap::raw::swap64(self.bits(), 32, 0, both) == 0
    }

    /// Go `symbol != nil`, as an `Option`.
    #[inline(always)]
    #[must_use]
    pub const fn get(self) -> Option<Self> {
        if self.is_nil() { None } else { Some(self) }
    }

    #[inline]
    pub fn add_flags(self, flags: SymbolFlags) {
        self.set_flags(self.flags() | flags);
    }

    /// A checker merged this symbol into another one. Other checkers can read
    /// and mark the symbol at the same time. The mark never goes away.
    pub fn mark_merged(self) {
        if !self.check_flags().intersects(CheckFlags::MAYBE_MERGED) {
            goport_cell::heap::raw::or32(self.bits(), 4, CheckFlags::MAYBE_MERGED.0);
        }
    }
}
