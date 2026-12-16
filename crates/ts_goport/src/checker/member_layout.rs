//! The members of resolved structured types: Go `StructuredType.members` and
//! `StructuredType.properties`, with the shared member layouts of ts#64915.
//!
//! A type reference, class or interface that has a mapper or base types does
//! not make its members when it is resolved. It has a `LazyMembers`: a
//! `MemberLayout`, which all types with the same declared members and the
//! same bases share, and a slot for each member. A member is made when it is
//! read. Every other type has its table and its property list, as in Go.
//!
//! PORT: Go at the pin makes all members in `resolveObjectTypeMembers`. The
//! result here is the same, because the resolve keeps what the pin decides
//! at that moment: which members the type shares with its source, how many
//! symbols it makes (`Checker::symbol_count`) and their ids, and the members
//! of each base. A member also has the flags that its declared symbol has at
//! that moment. When a merge can still change these flags, the resolve makes
//! all members (`Checker::merge_can_follow`).
//!
//! All reads and writes of the two fields go through this file.

use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::list::{Column, Scalar, Slots, Word};
use goport_cell::map::{HashIndex, PairMap, hash_words};
use goport_cell::shared::{self, HandleSet, pair};
use goport_cell::small::{SmallVec, smallvec};
use goport_cell::store_only::StoreOnly;
use std::sync::{Arc, Mutex, PoisonError};

/// The places of the two fields of `ResolvedMembers`. With `has_lazy_members` the
/// first one has the `LazyMembers`, and the second one the full list or nil.
const MEMBERS: usize = 40;
const PROPERTIES: usize = 44;

goport_cell::heap_struct! {
    /// The names and places of the members. Nothing in it is of one
    /// instantiation, and no field changes after the layout was made.
    // Go: checker/types.go MemberLayout (ts#64915)
    pub struct MemberLayout: (goport_cell::table::BYTES + 8) {
        // At 0: `members`.
        /// Where each member comes from: see `INHERITED` and `SELF`.
        origins, set_origins: List<u32> = goport_cell::table::BYTES;
        /// `Checker::member_layout`.
        key, set_key: List<u32> = goport_cell::table::BYTES + 4;
    }

    /// The members of one type.
    // Go: checker/types.go LazyState (ts#64915)
    pub struct LazyMembers: (32) [
        /// The members in the order of the layout. A slot is nil until its
        /// member is made, and does not change after that. A checker of a
        /// store also makes members of types of the others.
        slots: Slots<SymbolId> = 12;
    ] {
        layout, set_layout: MemberLayout = 0;
        /// Nil when the declared members are the members.
        mapper, set_mapper: MapperId = 4;
        /// The members of each base type when this type was resolved: nil
        /// for a base without a layout. Go `getBaseTypes` can make a base
        /// resolve again, and this type keeps the first members then.
        bases, set_bases: List<LazyMembers> = 8;
        /// A bit for each declared named member that is also the member of
        /// this type: here the first 32, then the others.
        shared, set_shared: u32 = 16;
        more_shared, set_more_shared: List<u32> = 20;
        /// The ids of the members that are not shared, one after the other
        /// from this one, or in `ids` when they do not follow each other.
        first_id, set_first_id: u32 = 24;
        ids, set_ids: List<u32> = 28;
    }
}

// `MemberLayout::origins` has one word for each member. A declared member has
// its place in the declared named members.

/// A member of a base with a layout: this bit, and the place in the members
/// of all such bases, one after the other.
const INHERITED: u32 = 1 << 31;
/// The symbol in the layout is the member: the base has no layout.
const SELF: u32 = u32::MAX;

/// The properties of a type in the order of Go `getPropertiesOfType`. The
/// members of a type with lazy members are made one by one, by
/// `Checker::property_at`.
// Go: checker/checker.go getLayoutPropertiesOfType (ts#64915)
#[derive(Clone, Copy)]
pub struct Properties {
    declared: Column<SymbolId>,
    /// Nil when `declared` has the properties themselves.
    lazy: LazyMembers,
}

impl Properties {
    #[inline]
    #[must_use]
    pub fn len(self) -> usize {
        self.declared.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.declared.is_empty()
    }

    /// The properties as declared: for the names, flags and declarations
    /// only.
    #[inline]
    pub fn declared(self) -> impl Iterator<Item = SymbolId> + Clone {
        self.declared.iter()
    }

    #[inline]
    #[must_use]
    pub fn declared_at(self, i: usize) -> SymbolId {
        self.declared.get(i)
    }

    /// Equal for two that have the same symbols.
    #[inline]
    #[must_use]
    pub fn id(self) -> u32 {
        self.declared.object()
    }

    // PERF: the table of a layout has the names, so this reads no symbol
    // there.
    #[inline]
    pub fn names(self) -> impl Iterator<Item = Name> {
        let layout = self.lazy.layout();
        self.declared().enumerate().map(move |(i, symbol)| {
            if layout.is_some() {
                layout.members().name_at(i)
            } else {
                symbol.name()
            }
        })
    }
}

impl From<List<SymbolId>> for Properties {
    #[inline]
    fn from(properties: List<SymbolId>) -> Self {
        Self {
            declared: properties.column(),
            lazy: LazyMembers::NIL,
        }
    }
}

/// The members of a base type: its lazy members, or its property list.
#[derive(Clone, Copy)]
pub(super) struct LayoutBase {
    lazy: LazyMembers,
    properties: List<SymbolId>,
}

/// The named members of a declared table, in the order of the table.
#[derive(Clone, Copy, Default)]
pub(super) struct NamedMembers {
    symbols: List<SymbolId>,
    /// The place in `MemberLayouts::answers` of the first 32 symbols, for a
    /// mapper that maps only `this`. The next ones follow, and then those for
    /// all other mappers.
    answers: u32,
}

/// What Go `instantiateSymbol` does with 32 of the named members.
#[derive(Clone, Copy, Default)]
struct Answers {
    /// The members with a final answer.
    known: u32,
    /// Those of them that each instantiation shares.
    shared: u32,
}

/// The ids of the new symbols of a type, in the order of the symbols.
#[derive(Default)]
struct NewIds {
    first: u32,
    len: u32,
    /// All of them, when they do not follow each other.
    list: Vec<u32>,
}

impl NewIds {
    fn add(&mut self, id: u32, n: u32) {
        if self.len == 0 {
            self.first = id;
        }
        if self.list.is_empty() && id != self.first + self.len {
            self.list.extend(self.first..self.first + self.len);
        }
        if !self.list.is_empty() {
            self.list.extend(id..id + n);
        }
        self.len += n;
    }
}

/// The layouts of one checker (Go `memberLayoutCache`), and the reused
/// buffers of `create_member_layout`.
#[derive(Default)]
pub struct MemberLayouts {
    by_key: HashIndex,
    /// In a store, instead of `by_key`.
    store: StoreOnly<Arc<StoreLayouts>>,
    /// The place in `named_members`, by the declared table and the
    /// `Checker::merge_version`. A merge can change a table in place.
    named: PairMap<SymbolTable, u32, u32>,
    named_members: Vec<NamedMembers>,
    answers: Vec<Answers>,
    origins: Vec<u32>,
    places: ClearMap<Name, u32>,
    /// The members that types made at once, when a merge could follow, by
    /// their declared member. In a store: `StoreLayouts::made_at_once`.
    made_at_once: FxHashMap<SymbolId, Vec<SymbolId>>,
    /// The symbols with members that another symbol has too
    /// (`Checker::mark_shared_members`).
    pub(super) shared_members: FxHashSet<SymbolId>,
}

/// What all checkers of a store have together.
struct StoreLayouts {
    by_key: HandleSet<MemberLayout>,
    /// `NamedMembers::symbols`, by the declared table and its number of
    /// entries. One list for each: it is a part of the key of a layout.
    named: shared::PairMap<List<SymbolId>>,
    /// `MemberLayouts::made_at_once`, for a merge of any checker. Few types
    /// have an entry.
    made_at_once: Mutex<FxHashMap<SymbolId, Vec<SymbolId>>>,
}

impl MemberLayouts {
    /// `shared`: for all checkers of a store.
    pub(super) fn new(shared: bool) -> Self {
        let store = || StoreLayouts {
            by_key: HandleSet::shared(),
            named: shared::PairMap::shared(),
            made_at_once: Mutex::default(),
        };
        Self {
            store: StoreOnly::new(shared, || Arc::new(store())),
            ..Self::default()
        }
    }

    /// The layouts for another checker of the same store.
    #[must_use]
    pub fn share(&self) -> Self {
        Self {
            store: self.store.clone(),
            shared_members: self.shared_members.clone(),
            ..Self::default()
        }
    }

    fn add_made_at_once(&mut self, declared: SymbolId, member: SymbolId) {
        if let Some(store) = self.store.get() {
            let mut made = store
                .made_at_once
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            made.entry(declared).or_default().push(member);
        } else {
            self.made_at_once.entry(declared).or_default().push(member);
        }
    }

    fn made_at_once(&self, declared: SymbolId) -> Vec<SymbolId> {
        let made = match self.store.get() {
            Some(store) => store
                .made_at_once
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&declared)
                .cloned(),
            None => self.made_at_once.get(&declared).cloned(),
        };
        made.unwrap_or_default()
    }

    /// The layout with this key, or nil.
    fn find(&self, hash: u32, key: &[u32]) -> MemberLayout {
        let same = |layout: MemberLayout| layout.key()[..] == *key;
        match self.store.get() {
            Some(store) => store.by_key.find(hash, same),
            None => MemberLayout::of(self.by_key.find(hash, |h| same(MemberLayout::of(h)))),
        }
    }

    /// Adds a layout that is complete. Returns the one that then has its key.
    fn add(&mut self, hash: u32, layout: MemberLayout) -> MemberLayout {
        let key = layout.key();
        if let Some(store) = self.store.get() {
            let same = |other: MemberLayout| other.key()[..] == key[..];
            return store.by_key.insert(hash, same, layout);
        }
        self.by_key.add(hash, layout.bits());
        layout
    }
}

/// Is `symbol` the result of a merge? A late bound symbol is not, and no
/// merge changes it after its late binding.
fn can_change_in_place(symbol: SymbolId) -> bool {
    symbol.flags().intersects(SymbolFlags::TRANSIENT)
        && !symbol.check_flags().intersects(CheckFlags::LATE)
}

impl MemberLayout {
    /// The symbols before instantiation, in property order: the place of a
    /// member is its number.
    // PERF: a part of the object, so a lookup reads one object less.
    #[inline(always)]
    pub fn members(self) -> SymbolTable {
        SymbolTable::from_bits(self.bits())
    }
}

impl ResolvedMembers {
    /// Nil for a type that has its table and list.
    #[inline]
    pub(super) fn lazy_members(self) -> LazyMembers {
        if self.has_lazy_members() {
            LazyMembers::load(self.bits(), MEMBERS)
        } else {
            LazyMembers::NIL
        }
    }

    #[inline]
    fn property_list(self) -> List<SymbolId> {
        self.property_field().plain()
    }

    #[inline]
    fn property_field(self) -> Fact<List<SymbolId>> {
        Fact::at(self.bits(), PROPERTIES)
    }

    /// Go `t.properties` of a resolved type.
    #[inline]
    #[must_use]
    pub fn properties(self) -> Properties {
        let list = self.property_list();
        if list.is_nil() && self.has_lazy_members() {
            let lazy = self.lazy_members();
            Properties {
                declared: lazy.layout().members().column(),
                lazy,
            }
        } else {
            list.into()
        }
    }

    /// The properties as declared, also when all of them are made
    /// (`make_all_members`).
    #[must_use]
    pub fn layout_properties(self) -> Properties {
        let lazy = self.lazy_members();
        if lazy.is_nil() {
            return self.property_list().into();
        }
        Properties {
            declared: lazy.layout().members().column(),
            lazy,
        }
    }

    /// The members as declared, by name: for the names, flags and
    /// declarations only. Makes no member.
    #[inline]
    #[must_use]
    pub fn layout_members(self) -> SymbolTable {
        let lazy = self.lazy_members();
        if lazy.is_nil() {
            SymbolTable::load(self.bits(), MEMBERS)
        } else {
            lazy.layout().members()
        }
    }

    /// Go `t.members = members`.
    #[inline]
    pub(super) fn set_members(self, members: SymbolTable) {
        self.set_has_lazy_members(false);
        SymbolTable::store(self.bits(), MEMBERS, members);
    }

    /// Go `t.members = other.members` and the same for the properties, for a
    /// new type `t`.
    pub(super) fn share_members(self, other: Self) {
        self.set_has_lazy_members(other.has_lazy_members());
        self.copy_tables(other);
    }

    /// `share_members` without `has_lazy_members`.
    pub(super) fn copy_tables(self, other: Self) {
        SymbolTable::store(
            self.bits(),
            MEMBERS,
            SymbolTable::load(other.bits(), MEMBERS),
        );
        self.set_properties(other.property_list());
    }

    /// Go `t.properties = properties`.
    #[inline]
    pub(super) fn set_properties(self, properties: List<SymbolId>) {
        self.property_field().init(properties);
    }
}

// The readers.
impl Checker {
    /// Go `t.members[name]`: the member, or nil.
    // Go: checker/types.go getMember (ts#64915)
    // PERF: always inline, so a type with a table pays only one test.
    #[inline(always)]
    pub fn get_member<'a>(
        &mut self,
        t: ResolvedMembers,
        name: impl Into<TableKey<'a>>,
    ) -> SymbolId {
        if t.has_lazy_members() {
            match name.into().name() {
                Some(name) => self.get_lazy_member(t, name),
                None => SymbolId::NIL,
            }
        } else {
            SymbolTable::load(t.bits(), MEMBERS).get(name)
        }
    }

    /// The member that `layout_members` has as `declared` at place `i`.
    #[inline(always)]
    pub(super) fn member_at(&mut self, t: ResolvedMembers, i: u32, declared: SymbolId) -> SymbolId {
        if t.has_lazy_members() {
            self.lazy_member_at(t.lazy_members(), i as usize)
        } else {
            declared
        }
    }

    #[inline(never)]
    fn get_lazy_member(&mut self, t: ResolvedMembers, name: Name) -> SymbolId {
        let lazy = t.lazy_members();
        match lazy.layout().members().position(name) {
            Some(i) => self.lazy_member_at(lazy, i),
            None => SymbolId::NIL,
        }
    }

    /// Go `t.members`. Makes a new table for a type with lazy members.
    // Go: checker/types.go getMembers (ts#64915)
    pub fn get_members(&mut self, t: ResolvedMembers) -> SymbolTable {
        if !t.has_lazy_members() {
            return t.layout_members();
        }
        let properties = self.get_properties(t);
        let members = SymbolTable::new(&self.heap);
        members.fill(&self.heap, properties.len(), |i| properties[i]);
        members
    }

    /// Go `t.properties`: all members, in property order.
    // Go: checker/types.go getProperties (ts#64915)
    #[inline]
    pub fn get_properties(&mut self, t: ResolvedMembers) -> List<SymbolId> {
        let properties = t.property_list();
        if properties.is_nil() && t.has_lazy_members() {
            self.make_all_members(t)
        } else {
            properties
        }
    }

    #[inline(never)]
    fn make_all_members(&mut self, t: ResolvedMembers) -> List<SymbolId> {
        let lazy = t.lazy_members();
        let n = lazy.layout().members().slots();
        for i in 0..n {
            self.lazy_member_at(lazy, i);
        }
        if n != 0 {
            // Each checker that does this has the same list.
            let list = lazy.slots().plain().as_list();
            let _ = t.property_field().put(list, self.links.is_shared());
        }
        t.property_list()
    }

    /// Go `getPropertiesOfType(t)`, for a reader that needs only some of the
    /// members, or only their names, flags and declarations.
    // PORT: ts#64915 calls `getPropertiesOfType` with the reduced apparent
    // type, which reduces it again. That can make new types.
    // Go: checker/checker.go getLayoutPropertiesOfType (ts#64915)
    pub fn lazy_properties_of_type(&mut self, t: TypeId) -> Properties {
        let t = self.get_reduced_apparent_type(t);
        if t.flags().intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.get_properties_of_union_or_intersection_type(t).into();
        }
        self.lazy_properties_of_object_type(t)
    }

    /// Go `getPropertiesOfObjectType(t)`, as `lazy_properties_of_type`.
    pub fn lazy_properties_of_object_type(&mut self, t: TypeId) -> Properties {
        if !t.flags().intersects(TypeFlags::OBJECT) {
            return List::NIL.into();
        }
        self.resolve_structured_type_members(t).properties()
    }

    /// The property that `properties.declared()` has as number `i`.
    #[inline]
    pub fn property_at(
        &mut self,
        properties: Properties,
        i: usize,
        declared: SymbolId,
    ) -> SymbolId {
        if properties.lazy.is_nil() {
            declared
        } else {
            self.lazy_member_at(properties.lazy, i)
        }
    }

    /// Member number `i` of the layout.
    // Go: checker/types.go getPropertyAt (ts#64915)
    #[inline]
    pub(super) fn lazy_member_at(&mut self, lazy: LazyMembers, i: usize) -> SymbolId {
        let slots = lazy.slots().plain();
        if slots.is_some() {
            let member = slots.get(i);
            if member.is_some() {
                return member;
            }
        }
        self.make_lazy_member(lazy, i)
    }

    #[inline(never)]
    fn make_lazy_member(&mut self, lazy: LazyMembers, i: usize) -> SymbolId {
        let layout = lazy.layout();
        let symbol = layout.members().symbol_at(i);
        let origin = layout.origins()[i];
        let member = if origin == SELF {
            symbol
        } else if origin & INHERITED != 0 {
            let mut i = (origin ^ INHERITED) as usize;
            let mut bases = lazy.bases().into_iter();
            loop {
                let base = bases.next().expect("the layout has the member of a base");
                let n = base.layout().members().slots();
                if i < n {
                    break self.lazy_member_at(base, i);
                }
                i -= n;
            }
        } else if lazy.mapper().is_nil() || lazy.is_shared(origin as usize) {
            symbol
        } else {
            let id = lazy.id_of(origin as usize);
            let member = self.new_instantiated_symbol(symbol, lazy.mapper(), id);
            // `new_lazy_members` counted it.
            self.symbol_count -= 1;
            member
        };
        let shared = self.links.is_shared();
        let mut slots = lazy.slots().plain();
        if slots.is_nil() {
            let new = Slots::new(&self.heap, layout.members().slots());
            slots = lazy.slots().put(new, shared);
        }
        if shared {
            // Another checker can make the same member now.
            return slots.publish(i, member);
        }
        slots.set(i, member);
        member
    }
}

impl LazyMembers {
    /// `shared` or `more_shared` has the bit of declared named member `i`.
    #[inline]
    fn is_shared(self, i: usize) -> bool {
        self.shared_word(i / 32) >> (i % 32) & 1 != 0
    }

    #[inline]
    fn shared_word(self, i: usize) -> u32 {
        match i.checked_sub(1) {
            None => self.shared(),
            Some(i) => self.more_shared()[i],
        }
    }

    /// The id that Go gives to declared named member `i`, which is not
    /// shared.
    fn id_of(self, i: usize) -> u32 {
        // The members before it that are not shared.
        let words: u32 = (0..i / 32)
            .map(|word| self.shared_word(word).count_zeros())
            .sum();
        let place = words + (!self.shared_word(i / 32) & ((1 << (i % 32)) - 1)).count_ones();
        if self.ids().is_nil() {
            self.first_id() + place
        } else {
            self.ids()[place as usize]
        }
    }
}

// The parts of `resolve_object_type_members`.
impl Checker {
    /// The named members of a declared table, in the order of the table.
    pub(super) fn declared_named_members(&mut self, declared: SymbolTable) -> NamedMembers {
        if declared.is_nil() {
            return NamedMembers::default();
        }
        let version = self.merge_version as u32;
        if let Some(place) = self.member_layouts.named.get(declared, version) {
            return self.member_layouts.named_members[place as usize];
        }
        let key = pair(declared, declared.slots() as u32);
        let store = self.member_layouts.store.clone();
        // The start of the first checker changes tables in place.
        let store = store.get().filter(|_| self.globals_complete);
        let symbols = store.and_then(|store| store.named.get(key));
        let symbols = symbols.unwrap_or_else(|| {
            let mut named = Vec::with_capacity(declared.slots());
            for (id, symbol) in declared {
                if self.is_named_member(symbol, &id) {
                    named.push(symbol);
                }
            }
            let symbols = List::new(&self.heap, &named);
            store.map_or(symbols, |store| store.named.insert(key, symbols))
        });
        let layouts = &mut self.member_layouts;
        let named = NamedMembers {
            symbols,
            answers: layouts.answers.len() as u32,
        };
        let answers = layouts.answers.len() + named.symbols.len().div_ceil(32) * 2;
        layouts.answers.resize(answers, Answers::default());
        let place = layouts.named_members.len() as u32;
        layouts.named.insert(declared, version, place);
        layouts.named_members.push(named);
        named
    }

    /// The first part of the members of an instantiated type, at the place
    /// of Go `instantiateSymbolTable`: which of the declared members does
    /// `instantiateSymbol` give back now? The others are new symbols of the
    /// type, so they count now and take their ids now, and are made when they
    /// are read. `source` is the symbol that has the members.
    // PORT: an answer can change later, when the type of a member is known.
    pub(super) fn new_lazy_members(
        &mut self,
        source: SymbolId,
        named: &mut NamedMembers,
        mapper: MapperId,
    ) -> LazyMembers {
        if self.merge_can_follow(source) && named.symbols.into_iter().any(can_change_in_place) {
            // The new members are the named members of a layout that only
            // this type has.
            named.symbols = self.instantiate_named_members(named.symbols, mapper);
            return LazyMembers::alloc(&self.heap);
        }
        let mut ids = NewIds::default();
        let mut words: SmallVec<[u32; 4]> = SmallVec::new();
        let mut place = named.answers as usize;
        if !mapper.maps_this_only() {
            place += named.symbols.len().div_ceil(32);
        }
        for symbols in named.symbols.chunks(32) {
            let mut answers = self.member_layouts.answers[place];
            let all = u32::MAX >> (32 - symbols.len());
            if answers.known == all {
                // PERF: soon most answers are final. Then this looks at no
                // member.
                let n = (all ^ answers.shared).count_ones();
                self.take_symbol_ids(n, |id, n| ids.add(id, n));
            } else {
                for (i, &symbol) in symbols.iter().enumerate() {
                    let bit = 1 << i;
                    if answers.known & bit == 0 {
                        let (shared, known) = self.shares_member(symbol, mapper);
                        // The last answer can be of a file that has ended.
                        answers.shared &= !bit;
                        answers.shared |= bit * u32::from(shared);
                        answers.known |= bit * u32::from(known);
                    }
                    if answers.shared & bit == 0 {
                        ids.add(self.take_symbol_id(), 1);
                    }
                }
                self.member_layouts.answers[place] = answers;
            }
            // Another thread can find the type of a member now.
            #[cfg(debug_assertions)]
            if !self.has_frames() || crate::fast_mode::is_one_thread() {
                for (i, &symbol) in symbols.iter().enumerate() {
                    let shared = self.is_unaffected_by_instantiation(symbol, mapper);
                    assert_eq!(shared, answers.shared >> i & 1 != 0, "{:?}", symbol.name());
                }
            }
            words.push(answers.shared);
            place += 1;
        }
        self.symbol_count += ids.len;
        let lazy = LazyMembers::alloc(&self.heap);
        lazy.set_mapper(mapper);
        lazy.set_first_id(ids.first);
        // A declared member took its own id between two of them, or another
        // checker has the block of ids after this one.
        if !ids.list.is_empty() {
            lazy.set_ids(self.list(&ids.list));
        }
        if let Some((&first, more)) = words.split_first() {
            lazy.set_shared(first);
            lazy.set_more_shared(self.list(more));
        }
        lazy
    }

    /// Go copies the flags of a declared member when it instantiates the
    /// member. Can a merge change the declared members of `symbol` after now?
    /// - The start of the checker merges, and so does the late binding of
    ///   `symbol`, which ends before most types of `symbol` are resolved.
    /// - Another symbol can have the same members, and its late binding can
    ///   come later. Then `symbol` has an entry in `merged_symbols`.
    #[inline]
    fn merge_can_follow(&self, symbol: SymbolId) -> bool {
        !self.globals_complete || !self.open_tables.is_empty() || self.shares_members(symbol)
    }

    /// Go `instantiateSymbolTable`.
    #[cold]
    fn instantiate_named_members(
        &mut self,
        symbols: List<SymbolId>,
        mapper: MapperId,
    ) -> List<SymbolId> {
        let mut members = Vec::with_capacity(symbols.len());
        for symbol in symbols {
            let member = self.instantiate_symbol(symbol, mapper);
            if member != symbol && can_change_in_place(symbol) {
                self.member_layouts.add_made_at_once(symbol, member);
            }
            members.push(member);
        }
        self.list(&members)
    }

    /// A merge changed `target` in place. In Go its instances have a pointer
    /// to its data, and only their flags are their own.
    pub(super) fn share_data_with_instances(&self, target: SymbolId) {
        let plain = target.check_flags() & CheckFlags::PLAIN_DECLARATIONS;
        for member in self.member_layouts.made_at_once(target) {
            member.share_data(target);
            let flags = member.check_flags();
            member.set_check_flags(flags.without(CheckFlags::PLAIN_DECLARATIONS) | plain);
        }
    }

    /// Does `instantiateSymbol` give back `symbol` itself? And is that final?
    fn shares_member(&mut self, symbol: SymbolId, mapper: MapperId) -> (bool, bool) {
        let reads = self.unfinished_reads();
        let shared = self.is_unaffected_by_instantiation(symbol, mapper);
        // The answer can change while a type of the symbol is not known.
        let links = self.value_symbol_links_without_id(symbol);
        let is_final = shared
            || self.get_final(links.resolved_type()).is_some()
                && (!symbol.flags().intersects(SymbolFlags::SET_ACCESSOR)
                    || self.get_final(links.write_type()).is_some());
        (shared, is_final && reads == self.unfinished_reads())
    }

    /// Go `getPropertiesOfType(t)` for the base type `t`.
    pub(super) fn layout_base(&mut self, t: TypeId) -> LayoutBase {
        if !t
            .object_flags()
            .intersects(ObjectFlags::REFERENCE | ObjectFlags::CLASS_OR_INTERFACE)
        {
            return LayoutBase {
                lazy: LazyMembers::NIL,
                properties: self.get_properties_of_type(t),
            };
        }
        let t = self.resolve_structured_type_members(t);
        LayoutBase {
            lazy: t.lazy_members(),
            properties: t.property_list(),
        }
    }

    /// The last part: `lazy` gets its layout and its bases and becomes the
    /// members of `t`. `source` declares the members `named`.
    pub(super) fn set_lazy_members(
        &mut self,
        t: ResolvedMembers,
        source: TypeId,
        lazy: LazyMembers,
        named: NamedMembers,
        bases: &[LayoutBase],
    ) {
        lazy.set_layout(self.member_layout(source, named.symbols, bases));
        lazy.set_bases(List::build(&self.heap, bases.len(), |i| bases[i].lazy));
        t.set_has_lazy_members(true);
        LazyMembers::store(t.bits(), MEMBERS, lazy);
        t.set_properties(List::NIL);
    }

    /// The layout for these members, by its key: the source type, its named
    /// members, and for each base the layout or the property list.
    // Go: checker/checker.go getMemberLayout, getMemberLayoutKey (ts#64915)
    fn member_layout(
        &mut self,
        source: TypeId,
        named: List<SymbolId>,
        bases: &[LayoutBase],
    ) -> MemberLayout {
        let mut key: SmallVec<[u32; 8]> = smallvec![source.bits(), named.bits()];
        key.extend(bases.iter().map(|base| {
            if base.lazy.is_some() {
                base.lazy.layout().bits()
            } else {
                base.properties.bits()
            }
        }));
        let hash = hash_words(key.iter().copied());
        let found = self.member_layouts.find(hash, &key);
        if found.is_some() {
            return found;
        }
        let layout = self.create_member_layout(source, named, bases);
        layout.set_key(self.list(&key));
        self.member_layouts.add(hash, layout)
    }

    // Go: checker/checker.go createMemberLayout (ts#64915)
    fn create_member_layout(
        &mut self,
        source: TypeId,
        named: List<SymbolId>,
        bases: &[LayoutBase],
    ) -> MemberLayout {
        let mut scratch = std::mem::take(&mut self.named_members_scratch);
        let mut origins = std::mem::take(&mut self.member_layouts.origins);
        let symbols = &mut scratch.symbols;
        symbols.clear();
        symbols.extend(named);
        origins.clear();
        origins.extend(0..named.len() as u32);
        if !bases.is_empty() {
            let mut places = std::mem::take(&mut self.member_layouts.places);
            places.clear();
            for (place, symbol) in (0..).zip(symbols.iter()) {
                places.insert(symbol.name(), place);
            }
            // Go `addInheritedMembers`.
            let mut add = |symbol: SymbolId, origin: u32| {
                if self.is_static_private_identifier_property(symbol) {
                    return;
                }
                let name = symbol.name();
                let Some(place) = places.get(&name) else {
                    places.insert(name, symbols.len() as u32);
                    symbols.push(symbol);
                    origins.push(origin);
                    return;
                };
                let place = place as usize;
                if !symbols[place].flags().intersects(SymbolFlags::VALUE) {
                    symbols[place] = symbol;
                    origins[place] = origin;
                }
            };
            let mut inherited = INHERITED;
            for base in bases {
                for (_, symbol) in base.lazy.layout().members() {
                    add(symbol, inherited);
                    inherited += 1;
                }
                if base.lazy.is_nil() {
                    for symbol in base.properties {
                        add(symbol, SELF);
                    }
                }
            }
            self.member_layouts.places = places;
        }
        self.sort_named_members(source.symbol(), &mut scratch);
        let sorted = &scratch.keys;
        let layout = MemberLayout::alloc(&self.heap);
        layout
            .members()
            .fill(&self.heap, sorted.len(), |i| sorted[i].symbol);
        layout.set_origins(List::build(&self.heap, sorted.len(), |i| {
            origins[sorted[i].index as usize]
        }));
        self.member_layouts.origins = origins;
        self.named_members_scratch = scratch;
        layout
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::checker_p21::augment_filter_tests::with_diagnostics_of_a;
    use crate::checker::tables::tests::threads;

    /// The checkers of a store have one layout for each key.
    #[test]
    fn a_store_has_one_layout_for_each_key() {
        const COUNT: u32 = if cfg!(miri) { 40 } else { 3000 };
        // Some keys are the start of others.
        let key = |i: u32| (0..2 + i % 3).map(|n| i / 3 + n + 8).collect::<Vec<u32>>();
        let store = MemberLayouts::new(true);
        let found = threads(|thread, heap| {
            let mut layouts = store.share();
            let mut found = vec![0; COUNT as usize];
            for i in 0..COUNT {
                let i = if thread % 2 == 0 { i } else { COUNT - 1 - i };
                let key = key(i);
                let hash = hash_words(key.iter().copied());
                let mut layout = layouts.find(hash, &key);
                if layout.is_nil() {
                    let new = MemberLayout::alloc(heap);
                    new.set_key(List::new(heap, &key));
                    layout = layouts.add(hash, new);
                }
                assert_eq!(layout.key()[..], key[..]);
                assert_eq!(layouts.find(hash, &key), layout);
                found[i as usize] = layout.bits();
            }
            found
        });
        for (layouts, _) in &found {
            assert!(*layouts == found[0].0, "a thread has other layouts");
        }
    }

    const OPTIONS: &str = r#""strict": true, "target": "esnext", "noEmit": true"#;

    /// A case of `tests/fixtures/lazy_members` and the lines of its
    /// `.errors.txt`, when it has one.
    macro_rules! case {
        ($name:literal) => {
            ($name, case!($name, ".ts"), "")
        };
        ($name:literal, errors) => {
            ($name, case!($name, ".ts"), case!($name, ".errors.txt"))
        };
        ($name:literal, $end:literal) => {
            include_str!(concat!("../../tests/fixtures/lazy_members/", $name, $end))
        };
    }

    /// The cases of microsoft/TypeScript#64475, #64915, #65093 and #65529,
    /// of the reviews of #64915, and of merges after a resolve. The errors are
    /// the output of Go at the pin, which makes all members in the resolve.
    /// Later versions give other errors for `inheritedMemberOrder` and
    /// `circularDeclaredPropertyAccess`.
    #[test]
    fn the_cases_give_the_errors_of_eager_members() {
        let cases = [
            case!("instantiatedReferenceLazyMembers", errors),
            case!("lateBoundMemberLayoutReentrancy"),
            case!("lazyInheritedMemberLookup"),
            case!("namespaceImportOfCallableInterfaceExport"),
            case!("sharedMemberLayoutGenericBase1"),
            case!("sharedMemberLayoutGenericBase2"),
            case!("sharedMemberLayoutThisIntersectionBase", errors),
            case!("sharedMemberLayoutTupleBases", errors),
            case!("inheritedMemberOrder", errors),
            case!("circularDeclaredPropertyAccess", errors),
            case!("mixinTwoBases", errors),
            case!("variadicTupleBase", errors),
            case!("declaredMemberThroughInterfaces"),
            case!("inheritedMemberOverOther", errors),
            case!("augmentationAfterLayout", errors),
            case!("mergeAfterResolve", errors),
            case!("lateBindingAfterResolve", errors),
            case!("lateBindingOfSharedMembers", errors),
        ];
        for (name, text, errors) in cases {
            // The option lines at the top are not a part of the file, and the
            // last file is the one with the errors.
            let mut files: Vec<(&str, String)> = Vec::new();
            for line in text.lines() {
                if let Some(file) = line.strip_prefix("// @filename: ") {
                    files.push((file, String::new()));
                } else if let Some((_, text)) = files.last_mut() {
                    *text += line;
                    *text += "\n";
                } else if !line.starts_with("// @") && !line.trim().is_empty() {
                    files.push((name, format!("{line}\n")));
                }
            }
            files.last_mut().expect("the case has a file").0 = "a.ts";
            let options = if name == "namespaceImportOfCallableInterfaceExport" {
                r#""strict": true, "module": "commonjs", "esModuleInterop": true, "noEmit": true"#
            } else {
                OPTIONS
            };
            let found = with_diagnostics_of_a(&files, options, |_, diagnostics, _| {
                let mut lines = Vec::new();
                for diagnostic in &diagnostics {
                    let text = crate::program::format_diagnostic(diagnostic);
                    lines.extend(text.lines().map(|line| {
                        let start = line.find("a.ts(").unwrap_or(0);
                        line[start..].to_string()
                    }));
                }
                lines
            });
            // The errors of the last file.
            let start = format!("{name}.ts(");
            let mut expected = Vec::new();
            let mut last = false;
            for line in errors.lines().take_while(|line| !line.trim().is_empty()) {
                if !line.starts_with(' ') {
                    last = line.starts_with(&start);
                }
                if last {
                    expected.push(line.trim_end().replace(&start, "a.ts("));
                }
            }
            assert_eq!(found, expected, "{name}");
        }
    }

    /// Go shares the data of a declared member with its instances: they have
    /// the declaration of a merge after the resolve, but not its flags.
    #[test]
    fn an_instance_has_the_declaration_of_a_later_merge() {
        let text = include_str!("../../tests/fixtures/lazy_members/mergeAfterResolve.ts");
        let mut files = Vec::new();
        for file in text.split("// @filename: ").skip(1) {
            let (name, text) = file.split_once('\n').expect("a name and a text");
            files.push((name, text.to_string()));
        }
        files.push(("a.ts", "type T0 = typeof import(\"./foo\").foo;\n".into()));
        with_diagnostics_of_a(&files, OPTIONS, |c, _, types| {
            let changed = c.get_property_of_type(types[0], "changed");
            assert_eq!(changed.declarations().len(), 3);
            assert!(!changed.flags().intersects(SymbolFlags::OPTIONAL));
        });
    }

    /// Two instantiations share the layout. A lookup makes one member, an
    /// inherited one comes from the base, and the full list keeps both.
    #[test]
    fn a_lookup_makes_one_member() {
        let text = r#"
interface Base<T> { value: T; shared: string; }
interface Derived<T> extends Base<T[]> { own: T; shared: "derived"; }
type T0 = Derived<number>;
type T1 = Derived<string>;
"#;
        with_diagnostics_of_a(
            &[("a.ts", text.into())],
            OPTIONS,
            |c, diagnostics, types| {
                assert!(diagnostics.is_empty());
                let (t, other) = (types[0], types[1]);
                let other = c.resolve_structured_type_members(other);
                let count = c.symbol_count;
                let value = c.get_property_of_type(t, "value");
                let own = c.get_property_of_type(t, "own");
                // `own` of `t` and `value` of its base; the types of the others
                // are known and have no type parameter.
                assert_eq!(c.symbol_count - count, 2);
                let members = c.resolve_structured_type_members(t);
                let lazy = members.lazy_members();
                assert!(lazy.layout() == other.lazy_members().layout());
                let made: Vec<SymbolId> = (0..3).map(|i| lazy.slots().plain().get(i)).collect();
                assert_eq!(made, [own, SymbolId::NIL, value]);
                assert_eq!(lazy.bases()[0].slots().plain().get(0), value);
                let properties: Vec<String> = c
                    .get_properties(members)
                    .into_iter()
                    .map(|p| {
                        let ty = c.get_type_of_symbol(p);
                        format!("{}: {}", p.name(), c.type_to_string(ty))
                    })
                    .collect();
                assert_eq!(
                    properties,
                    ["own: number", "shared: \"derived\"", "value: number[]"]
                );
                assert!(c.get_properties(members)[0] == own);
                assert!(c.get_members(members).get("value") == value);
            },
        );
    }

    /// Go gives the new members their ids at the resolve. The name of a
    /// unique symbol holds such an id, and `--generateTrace` prints it.
    #[test]
    fn a_member_has_the_id_of_the_resolve() {
        // 40 members. Each fourth one is shared.
        let members: String = (10..50)
            .map(|i| format!("m{i}: {}; ", if i % 4 == 0 { "string" } else { "T" }))
            .collect();
        let text = format!(
            "interface Many<T> {{ {members} }}\ntype T0 = Many<number>;\ntype T1 = Many<string>;\n"
        );
        with_diagnostics_of_a(&[("a.ts", text)], OPTIONS, |c, _, types| {
            // Five ids are left in the block, and another checker has the next
            // block.
            let split = |c: &mut Checker| {
                while c.take_symbol_id() % 256 != 250 {}
                crate::ast::SymbolIdGenerator::default().next_id();
            };
            for (t, other_block) in [(types[0], false), (types[1], true)] {
                while c.take_symbol_id() % 256 != 0 {}
                if other_block {
                    split(c);
                }
                let before = c.take_symbol_id();
                c.resolve_structured_type_members(t);
                let after = c.take_symbol_id();
                let last = c.get_property_of_type(t, "m49").go_id();
                assert_eq!(last, after - 1);
                let ids: Vec<u32> = (10..50)
                    .filter(|i| i % 4 != 0)
                    .map(|i| c.get_property_of_type(t, &*format!("m{i}")).go_id())
                    .collect();
                assert_eq!((ids[0], ids[29]), (before + 1, last));
                assert!(ids.is_sorted_by(|a, b| a < b));
                assert_eq!(last - before == 30, !other_block);
            }
        });
    }

    /// A type with no type arguments and no bases has the declared table, as
    /// in Go.
    #[test]
    fn a_plain_type_shares_the_declared_table() {
        let text = "interface Plain { (): void; a: number; }\ntype T0 = Plain;\n";
        with_diagnostics_of_a(&[("a.ts", text.into())], OPTIONS, |c, _, types| {
            let members = c.resolve_structured_type_members(types[0]);
            assert!(!members.has_lazy_members());
            let declared = c.resolve_declared_members(types[0]);
            assert!(c.get_members(members) == declared.members());
        });
    }

    /// The declared table has an entry for the call signatures. A type with
    /// lazy members has only the named members.
    #[test]
    fn a_reserved_name_is_not_a_member() {
        let text = "interface Call<T> { (): T; a: T; }\ntype T0 = Call<number>;\n";
        with_diagnostics_of_a(&[("a.ts", text.into())], OPTIONS, |c, _, types| {
            let t = c.resolve_structured_type_members(types[0]);
            assert!(t.has_lazy_members());
            assert_eq!(t.call_signatures().len(), 1);
            assert!(c.get_member(t, INTERNAL_SYMBOL_NAME_CALL).is_nil());
            assert_eq!(c.get_members(t).len(), 1);
        });
    }

    /// `A<number>` is resolved inside its own resolve: the base `C<U["x"]>`
    /// reads `A<number>["x"]`. Go at the pin gives these errors.
    #[test]
    fn a_type_that_resolves_inside_its_own_resolve() {
        let text = r#"
interface A<T> extends B<A<T>> { x: T; }
interface B<U extends { x: unknown }> extends C<U["x"]> {}
interface C<V> { v: V; }
declare const a: A<number>;
const x: string = a.x;
const v: boolean = a.v;
"#;
        let codes =
            with_diagnostics_of_a(&[("a.ts", text.into())], OPTIONS, |_, diagnostics, _| {
                diagnostics.iter().map(|d| d.code).collect::<Vec<i32>>()
            });
        assert_eq!(codes, [5114, 2322, 5114, 2322]);
    }
}
