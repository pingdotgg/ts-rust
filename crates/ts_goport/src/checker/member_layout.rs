//! The members of resolved structured types: Go `StructuredType.members` and
//! `StructuredType.properties`, with the shared member layouts.
//!
//! A class, an interface or a type reference does not make its members when it
//! is resolved. It has a `LazyMembers`: a `MemberLayout`, which all types with
//! the same declared members and the same bases share, and a slot for each
//! member. A member is made when it is read, so the readers of a property list
//! make the same members as Go: `get_properties_of_type` makes all, and
//! `lazy_properties_of_type` none. Every other type has its table and its
//! property list.
//!
//! PORT: a class or an interface without type parameters and without bases also
//! has the declared table and a list, when no merge can change the table any
//! more (`Checker::merge_can_follow`). Its members are the declared ones.
//!
//! All reads and writes of the two fields go through this file.

use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::heap::raw;
use goport_cell::list::{Column, Scalar, Slots, Word};
use goport_cell::map::{HashIndex, hash_words};
use goport_cell::shared::HandleSet;
use goport_cell::small::{SmallVec, smallvec};
use goport_cell::store_only::StoreOnly;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

/// The places of the two fields of `ResolvedMembers`. With `has_lazy_members` the
/// first one has the `LazyMembers`, and the second one the full list or nil.
const MEMBERS: usize = 40;
const PROPERTIES: usize = 44;

goport_cell::heap_struct! {
    /// The names and places of the members. Nothing in it is of one
    /// instantiation. After it was made, it only gets more `PLAIN` bits.
    // Go: checker/types.go:1323 MemberLayout
    pub struct MemberLayout: (goport_cell::table::BYTES + 8) {
        // At 0: `members`.
        /// Where each member is from: the number of its base type + 1 from bit
        /// `BASE` on, or 0 for a declared member. Then the place that it has in
        /// the layout of that base, and `PLAIN`.
        // PORT: Go `baseIndices` has the number of the base for each member.
        origins, set_origins: Slots<u32> = goport_cell::table::BYTES;
        /// `Checker::member_layout_key`. Nil when the layout is of one type.
        key, set_key: List<u32> = goport_cell::table::BYTES + 4;
    }

    /// The members of one type.
    // Go: checker/types.go:1316 LazyState
    pub struct LazyMembers: (16) [
        /// The members in the order of the layout. A slot is nil until its
        /// member is made, and does not change after that. The one of a `PLAIN`
        /// member can stay nil. A checker of a store also makes members of types
        /// of the others.
        slots: Slots<SymbolId> = 12;
    ] {
        layout, set_layout: MemberLayout = 0;
        /// Nil when the declared members are members of this type.
        mapper, set_mapper: MapperId = 4;
        /// The bases of this instantiation.
        base_types, set_base_types: List<TypeId> = 8;
    }
}

goport_cell::heap_bits! {
    ResolvedMembers at 22:
    /// PORT: no Go field. `resolve_object_type_members` runs for the type.
    is_in_work, set_is_in_work = 12;
}

/// The bit of `MemberLayout::origins` for a member that is the declared symbol in
/// each type with the layout: the source of the symbol has no type parameters, or
/// only `this`, which the declaration does not use.
// PERF: such a member needs no slot. Most members of the DOM types are PLAIN.
const PLAIN: u32 = 1;
const BASE: u32 = 22;
/// The place is not known, or it is too large: the name tells the member.
const ANY_PLACE: u32 = (1 << (BASE - 1)) - 1;
/// This base type or a later one.
const LAST_BASE: u32 = (1 << (32 - BASE)) - 1;

/// The properties of a type in the order of Go `getPropertiesOfType`. The
/// members of a type with lazy members are made one by one, by
/// `Checker::property_at`.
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

    /// Its members are made one by one.
    #[inline]
    #[must_use]
    pub fn is_lazy(self) -> bool {
        self.lazy.is_some()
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

/// The instances of declared members that a later merge can change, by the
/// declared member. Few symbols have an entry.
type Instances = FxHashMap<SymbolId, Vec<SymbolId>>;

/// The layouts of one checker (Go `memberLayoutCache`), and the reused
/// buffers of `join_members`.
#[derive(Default)]
pub struct MemberLayouts {
    by_key: HashIndex,
    /// In a store, instead of `by_key`, `instances` and `asks_bases`.
    store: StoreOnly<Arc<StoreLayouts>>,
    instances: Instances,
    asks_bases: bool,
    scratch: LayoutScratch,
    /// The symbols with members that another symbol has too
    /// (`Checker::mark_shared_members`).
    pub(super) shared_members: FxHashSet<SymbolId>,
}

/// What all checkers of a store have together.
struct StoreLayouts {
    by_key: HandleSet<MemberLayout>,
    /// For a merge of any checker.
    instances: Mutex<Instances>,
    /// `MemberLayouts::ask_bases`.
    asks_bases: AtomicBool,
}

/// Go `layoutMembers` and `layoutBaseIndices`.
#[derive(Default)]
struct LayoutScratch {
    symbols: Vec<SymbolId>,
    names: ClearMap<Name, ()>,
    origins: Vec<u32>,
}

impl MemberLayouts {
    /// `shared`: for all checkers of a store.
    pub(super) fn new(shared: bool) -> Self {
        let store = || StoreLayouts {
            by_key: HandleSet::shared(),
            instances: Mutex::default(),
            asks_bases: AtomicBool::new(false),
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

    fn with_instances<R>(&mut self, run: impl FnOnce(&mut Instances) -> R) -> R {
        match self.store.get() {
            Some(store) => {
                let instances = store.instances.lock();
                run(&mut instances.unwrap_or_else(PoisonError::into_inner))
            }
            None => run(&mut self.instances),
        }
    }

    #[inline]
    fn asks_bases(&self) -> bool {
        match self.store.get() {
            Some(store) => store.asks_bases.load(Relaxed),
            None => self.asks_bases,
        }
    }

    /// A type is resolved once more inside of its own resolve. In the end it can
    /// get other members than those that the types see which have it as a base
    /// and are resolved in between. So each type asks its bases from now on.
    #[cold]
    fn ask_bases(&mut self) {
        match self.store.get() {
            Some(store) => store.asks_bases.store(true, Relaxed),
            None => self.asks_bases = true,
        }
    }

    /// The layout with this key, or nil.
    fn find(&self, hash: u32, key: &[u32]) -> MemberLayout {
        let same = |layout: MemberLayout| layout.key()[..] == *key;
        match self.store.get() {
            Some(store) => store.by_key.find(hash, same),
            None => MemberLayout::of(self.by_key.find(hash, |h| same(MemberLayout::of(h)))),
        }
    }

    /// Adds a layout. Returns the one that then has its key.
    fn add(&mut self, hash: u32, layout: MemberLayout) -> MemberLayout {
        let key = layout.key();
        let same = |other: MemberLayout| other.key()[..] == key[..];
        if let Some(store) = self.store.get() {
            return store.by_key.insert(hash, same, layout);
        }
        // The work for a layout can come to the same key again, when a base is
        // not complete. As in Go, the last one to end has the key.
        self.by_key
            .set(hash, layout.bits(), |other| same(MemberLayout::of(other)));
        layout
    }
}

impl MemberLayout {
    /// The symbols before instantiation, in property order: the place of a
    /// member is its number.
    // PERF: a part of the object, so a lookup reads one object less.
    #[inline(always)]
    pub fn members(self) -> SymbolTable {
        SymbolTable::from_bits(self.bits())
    }

    /// Member `i` is a `PLAIN` one.
    fn set_plain(self, i: usize) {
        // Other checkers of a store can do the same now.
        let origins = self.origins().to_bits();
        raw::or32(origins, List::<u32>::FIRST + i * 4, PLAIN);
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

    /// The properties as declared, also when all of them are made
    /// (`Checker::get_properties`).
    #[inline]
    #[must_use]
    pub fn properties(self) -> Properties {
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

    /// Go `t.lazy = lazy`, with no members so far.
    fn set_lazy_members(self, lazy: LazyMembers) {
        self.set_has_lazy_members(true);
        LazyMembers::store(self.bits(), MEMBERS, lazy);
        self.set_properties(List::NIL);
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
    // Go: checker/types.go:1163 getMember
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
    // Go: checker/types.go:1178 getMembers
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
    // Go: checker/types.go:1212 getProperties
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
        let n = lazy.layout().members().len();
        if n == 0 {
            return List::NIL;
        }
        let slots = self.member_slots(lazy);
        let mut has_all = true;
        for i in 0..n {
            let mut member = slots.get(i);
            if member.is_nil() {
                member = self.make_lazy_member(lazy, i);
                member = self.keep_member(lazy, i, member);
            }
            has_all &= member.is_some();
        }
        if !has_all {
            // A base has lost a member in a circle.
            let made = (0..n).map(|i| slots.get(i));
            let made: Vec<SymbolId> = made.filter(|member| member.is_some()).collect();
            return self.list(&made);
        }
        // Each checker that does this has the same list.
        let list = slots.as_list();
        t.property_field().put(list, self.links.is_shared())
    }

    /// Go `getPropertiesOfType(t)`, for a reader that needs only the names,
    /// flags and declarations. It makes no member of a class, an interface or a
    /// reference.
    // Go: checker/checker.go:19393 getLayoutPropertiesOfType
    // PORT: Go `getPropertyCountOfType(t)` is the length of this.
    pub fn lazy_properties_of_type(&mut self, t: TypeId) -> Properties {
        let t = self.get_reduced_apparent_type(t);
        if t.object_flags()
            .intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE)
            && t.flags().intersects(TypeFlags::OBJECT)
        {
            return self.resolve_structured_type_members(t).properties();
        }
        self.get_properties_of_type(t).into()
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
    // Go: checker/types.go:1190 getPropertyAt
    #[inline]
    fn lazy_member_at(&mut self, lazy: LazyMembers, i: usize) -> SymbolId {
        let slots = lazy.slots().plain();
        if slots.is_some() {
            let member = slots.get(i);
            if member.is_some() {
                return member;
            }
        }
        self.make_lazy_member(lazy, i)
    }

    /// Member number `i`, when its slot is nil.
    #[inline(never)]
    fn make_lazy_member(&mut self, lazy: LazyMembers, i: usize) -> SymbolId {
        let layout = lazy.layout();
        let symbol = layout.members().symbol_at(i);
        let origin = layout.origins().get(i);
        let is_declared = origin >> BASE == 0;
        if origin & PLAIN != 0 && (is_declared || !self.member_layouts.asks_bases()) {
            return symbol;
        }
        let member = if is_declared {
            let mapper = lazy.mapper();
            if mapper.is_nil() {
                return symbol;
            }
            let source = TypeId::from_bits(layout.key()[0]);
            let member = self.instantiate_member(source, symbol, mapper);
            // The first time is as in Go: it gives the symbol its id.
            if member == symbol
                && mapper.maps_this_only()
                && self.is_thisless(symbol)
                && !self.merge_can_follow(source.symbol())
            {
                layout.set_plain(i);
            }
            member
        } else {
            let base = (origin >> BASE) as usize - 1;
            let place = origin >> 1 & ANY_PLACE;
            let name = layout.members().name_at(i);
            let known = lazy.base_types()[base].known_members().lazy_members();
            // The base can have another layout than when this one was made.
            if known.layout().members().get_at(place, name) == symbol {
                let place = place as usize;
                let member = self.lazy_member_at(known, place);
                if known.layout().origins().get(place) & PLAIN != 0 {
                    layout.set_plain(i);
                }
                member
            } else {
                self.inherited_member(lazy.base_types(), base, name)
            }
        };
        self.keep_member(lazy, i, member)
    }

    /// `get_property_of_type` for the base type with this number (`LAST_BASE`).
    fn inherited_member(&mut self, base_types: List<TypeId>, base: usize, name: Name) -> SymbolId {
        let mut member = self.get_property_of_type(base_types[base], name);
        if base + 1 == LAST_BASE as usize {
            for &base_type in &base_types[base + 1..] {
                if member.is_nil() {
                    member = self.get_property_of_type(base_type, name);
                }
            }
        }
        member
    }

    /// Puts member number `i` into its slot. Returns the one that it then has.
    #[inline]
    fn keep_member(&self, lazy: LazyMembers, i: usize, member: SymbolId) -> SymbolId {
        let slots = self.member_slots(lazy);
        if !self.links.is_shared() {
            // The work for a member can come to the same member again and make
            // it. As in Go, the last one to end wins.
            slots.set(i, member);
            return member;
        }
        let known = slots.get(i);
        if known.is_some() || member.is_nil() {
            return known;
        }
        // Another checker can make the same member now.
        slots.publish(i, member)
    }

    /// The slots of `lazy`, made when there are none.
    #[inline]
    fn member_slots(&self, lazy: LazyMembers) -> Slots<SymbolId> {
        let slots = lazy.slots().plain();
        if slots.is_some() {
            return slots;
        }
        self.new_member_slots(lazy)
    }

    #[inline(never)]
    fn new_member_slots(&self, lazy: LazyMembers) -> Slots<SymbolId> {
        let new = Slots::new(&self.heap, lazy.layout().members().len());
        lazy.slots().put(new, self.links.is_shared())
    }
}

// The members that a merge changes after they are made.
impl Checker {
    /// Go `instantiateSymbol` for a declared member of `source`. Go shares the
    /// data of the two symbols, so the instance has the declarations of a later
    /// merge into `symbol`, too (`share_data_with_instances`).
    fn instantiate_member(
        &mut self,
        source: TypeId,
        symbol: SymbolId,
        mapper: MapperId,
    ) -> SymbolId {
        let member = self.instantiate_symbol(symbol, mapper);
        if member != symbol && can_change_in_place(symbol) && self.merge_can_follow(source.symbol())
        {
            self.member_layouts.with_instances(|instances| {
                instances.entry(symbol).or_default().push(member);
            });
        }
        member
    }

    /// Can a merge change the declared members of `symbol` after now?
    /// - The start of the checker merges, and so does the late binding of
    ///   `symbol`, which ends before most types of `symbol` are resolved.
    /// - Another symbol can have the same members, and its late binding can
    ///   come later. Then `symbol` has an entry in `merged_symbols`.
    #[inline]
    pub(super) fn merge_can_follow(&self, symbol: SymbolId) -> bool {
        !self.globals_complete || !self.open_tables.is_empty() || self.shares_members(symbol)
    }

    /// A merge changed `target` in place. In Go its instances have a pointer
    /// to its data, and only their flags are their own.
    pub(super) fn share_data_with_instances(&mut self, target: SymbolId) {
        let plain = target.check_flags() & CheckFlags::PLAIN_DECLARATIONS;
        let instances = self
            .member_layouts
            .with_instances(|instances| instances.get(&target).cloned());
        for member in instances.into_iter().flatten() {
            member.share_data(target);
            let flags = member.check_flags();
            member.set_check_flags(flags.without(CheckFlags::PLAIN_DECLARATIONS) | plain);
        }
    }
}

/// Is `symbol` the result of a merge? A late bound symbol is not, and no
/// merge changes it after its late binding.
#[inline]
fn can_change_in_place(symbol: SymbolId) -> bool {
    symbol.flags().intersects(SymbolFlags::TRANSIENT)
        && !symbol.check_flags().intersects(CheckFlags::LATE)
}

/// A class, an interface or a reference whose members are resolved now.
// Go: checker/checker.go:556 ResolvingObjectType
pub struct ResolvingObjectType {
    t: TypeId,
    mapper: MapperId,
    /// Nil until all of them are instantiated.
    base_types: List<TypeId>,
    /// What `get_declared_property_of_resolving_type` has found.
    resolved_members: SmallVec<[(Name, SymbolId); 2]>,
    time: Time,
    /// How many types have their members in work, with this one.
    members_in_progress: u32,
    /// The place of `t` in `Checker::deep_object_types` before this one.
    outer: Option<usize>,
}

/// So many entries of `resolving_object_types` are searched one by one. The
/// others are in `deep_object_types`: in a type without an end, each of ten
/// thousands of types asks for properties of types that are not in work.
const FEW_OBJECT_TYPES: usize = 32;

// The parts of `resolve_object_type_members`.
impl Checker {
    /// Its first call. True when the type is resolved once more inside of its own
    /// resolve.
    #[inline]
    pub(super) fn begin_object_type(&mut self, resolved: ResolvedMembers) -> bool {
        let is_nested = if self.has_frames() {
            self.in_itself_since().is_some()
        } else {
            resolved.is_in_work()
        };
        if is_nested {
            self.member_layouts.ask_bases();
        }
        resolved.set_is_in_work(true);
        is_nested
    }

    /// Its last call, with the result of `begin_object_type`.
    #[inline]
    pub(super) fn end_object_type(&self, resolved: ResolvedMembers, is_nested: bool) {
        resolved.set_is_in_work(is_nested);
        if is_nested && !self.has_frames() {
            // Who has read a member of the outer one gets another symbol now.
            goport_cell::lazy::change();
        }
    }

    /// The base types of `t`, with the type arguments and the `this` type of
    /// `t`. The members of `t` that are declared are there from now on, because
    /// the base types can ask for them. `set_object_type_members` ends that.
    pub(super) fn open_object_type(
        &mut self,
        t: TypeId,
        mapper: MapperId,
        base_types: List<TypeId>,
        this_argument: TypeId,
    ) -> List<TypeId> {
        let place = self.resolving_object_types.len();
        let outer = if place < FEW_OBJECT_TYPES {
            None
        } else {
            self.deep_object_types.insert(t, place)
        };
        self.resolving_object_types.push(ResolvingObjectType {
            t,
            mapper,
            base_types: List::NIL,
            resolved_members: SmallVec::new(),
            time: self.now(),
            members_in_progress: self.members_in_progress,
            outer,
        });
        let mut instantiated_base_types = base_types;
        if this_argument.is_some() {
            let mut types: SmallVec<[TypeId; 8]> = SmallVec::new();
            for base_type in base_types {
                let instantiated = self.instantiate_type(base_type, mapper);
                types.push(self.get_type_with_this_argument(
                    instantiated,
                    this_argument,
                    false, /*needsApparentType*/
                ));
            }
            instantiated_base_types = self.list(&types);
        }
        self.resolving_object_types[place].base_types = instantiated_base_types;
        instantiated_base_types
    }

    /// `resolved` gets its lazy members, with those that were asked for since
    /// `open_object_type`.
    // Go: checker/checker.go:19795 propagateResolvedDeclaredMembers
    // PERF: out of line, so a type without an end needs less of the stack.
    #[inline(never)]
    pub(super) fn set_object_type_members(
        &mut self,
        resolved: ResolvedMembers,
        layout: MemberLayout,
        mapper: MapperId,
        base_types: List<TypeId>,
    ) {
        let lazy = LazyMembers::alloc(&self.heap);
        lazy.set_layout(layout);
        lazy.set_mapper(mapper);
        lazy.set_base_types(base_types);
        if !base_types.is_empty() {
            let resolving = self.resolving_object_types.pop();
            let resolving = resolving.expect("open_object_type has added it");
            if self.resolving_object_types.len() >= FEW_OBJECT_TYPES {
                match resolving.outer {
                    Some(place) => self.deep_object_types.insert(resolving.t, place),
                    None => self.deep_object_types.remove(&resolving.t),
                };
            }
            for (name, member) in resolving.resolved_members {
                if let Some(i) = layout.members().position(name) {
                    self.keep_member(lazy, i, member);
                }
            }
        }
        resolved.set_lazy_members(lazy);
    }

    /// The last entry of `resolving_object_types` with `t`.
    #[inline]
    fn resolving_place(&self, t: TypeId) -> Option<usize> {
        self.deep_object_types.get(&t).copied().or_else(|| {
            let entries = &self.resolving_object_types;
            let few = &entries[..entries.len().min(FEW_OBJECT_TYPES)];
            few.iter().rposition(|entry| entry.t == t)
        })
    }

    /// We allow accessing declared members of a class or interface while building its member layout. This
    /// means that base classes of a class or interface can access members declared in the class or interface
    /// during its resolution without causing a circularity error. Members resolved by this function are
    /// eventually propagated into the resolved members of the class or interface.
    // Go: checker/checker.go:19535 getDeclaredPropertyOfResolvingType
    #[inline(never)]
    pub(super) fn get_declared_property_of_resolving_type(
        &mut self,
        t: TypeId,
        name: TableKey<'_>,
    ) -> SymbolId {
        let Some(place) = self.resolving_place(t) else {
            return SymbolId::NIL;
        };
        if self.get(Members(t)).is_some() {
            // It was resolved once more inside of its own resolve.
            return SymbolId::NIL;
        }
        let entry = &self.resolving_object_types[place];
        self.sees_unfinished(entry.time);
        let last = self.type_resolutions.last();
        if last.is_some_and(|last| last.time > entry.time) {
            // A base of `t` needs a type that asks for this member. Who asks for
            // that type before `t` finds a circle and an error (TS4110, TS7022).
            self.reach_limit();
        }
        if self.members_in_progress > entry.members_in_progress {
            // The members of a base of `t` ask. When that base comes first, `t`
            // does not get what the base has only later, as an index signature.
            self.first_decides();
        }
        let (mapper, base_types) = (entry.mapper, entry.base_types);
        let mut known = entry.resolved_members.iter();
        if let Some(known) = known.find(|member| name.name() == Some(member.0)) {
            return known.1;
        }
        let source = self.get_target_type(t);
        let symbol = self.resolve_declared_members(source).members().get(name);
        let mut resolved = SymbolId::NIL;
        if symbol.is_some() && self.is_named_member(symbol, &symbol.name()) {
            resolved = if mapper.is_nil() {
                symbol
            } else {
                self.instantiate_member(source, symbol, mapper)
            };
        } else {
            for base_type in base_types {
                let symbol = self.get_property_of_type_ex(
                    base_type, name, true,  /*skipObjectFunctionPropertyAugment*/
                    false, /*includeTypeOnlyMembers*/
                );
                if symbol.is_some() && !self.is_static_private_identifier_property(symbol) {
                    resolved = symbol;
                    break;
                }
            }
        }
        if resolved.is_some() {
            let members = &mut self.resolving_object_types[place].resolved_members;
            // The lookup can ask for the same name. Go keeps the last member.
            match members.iter_mut().find(|known| known.0 == resolved.name()) {
                Some(known) => known.1 = resolved,
                None => members.push((resolved.name(), resolved)),
            }
        }
        resolved
    }

    /// The layout of `t`, which has the declared members of `source`.
    // Go: checker/checker.go:19809 getMemberLayout
    pub(super) fn get_member_layout(
        &mut self,
        t: TypeId,
        source: TypeId,
        declared: SymbolTable,
        base_types: List<TypeId>,
    ) -> MemberLayout {
        if !t.object_flags().intersects(ObjectFlags::REFERENCE) {
            return self.create_member_layout(declared, base_types, true /*hasNoMapper*/);
        }
        let key = self.member_layout_key(source, declared, base_types);
        let hash = hash_words(key.iter().copied());
        let found = self.member_layouts.find(hash, &key);
        if found.is_some() {
            return found;
        }
        let reads = self.unfinished_reads();
        let layout = self.create_member_layout(declared, base_types, false /*hasNoMapper*/);
        layout.set_key(self.list(&key));
        if self.has_frames() && reads != self.unfinished_reads() {
            // A base is not complete yet. No other type gets this layout.
            return layout;
        }
        self.member_layouts.add(hash, layout)
    }

    // Go: checker/checker.go:19826 getMemberLayoutKey
    fn member_layout_key(
        &mut self,
        source: TypeId,
        declared: SymbolTable,
        base_types: List<TypeId>,
    ) -> SmallVec<[u32; 8]> {
        // Late binding may add new declared members, so include the declared member count in the key.
        // PORT: a late member can also take the place of an early one. Then the count stays, and Go
        // keeps the layout with the early one. In a store who reads the early table reaches a limit, but
        // two threads can make a table each, with their own late symbols. So there it is in the key.
        let mut key: SmallVec<[u32; 8]> = smallvec![source.bits(), declared.len() as u32];
        if self.has_frames() {
            key.push(declared.bits());
        }
        for base_type in base_types {
            key.push(
                if base_type.object_flags().intersects(ObjectFlags::REFERENCE) {
                    // The table of a layout is at its start, so this is the layout.
                    let resolved = self.resolve_structured_type_members(base_type);
                    resolved.layout_members().bits()
                } else {
                    base_type.bits()
                },
            );
        }
        key
    }

    /// The declared members and then those of each base, in the order of their
    /// tables. The first member with a name stays.
    // Go: checker/checker.go:19846 createMemberLayout
    fn create_member_layout(
        &mut self,
        declared: SymbolTable,
        base_types: List<TypeId>,
        has_no_mapper: bool,
    ) -> MemberLayout {
        // PERF: a base can need a layout, too. So a type without an end needs less
        // of the stack when all of them have their members before the work here.
        for base_type in base_types {
            if self.members_so_far(base_type).is_some() {
                // Go keeps this type without the members that the base gets
                // later. It has them when it is asked for before the base.
                self.reach_limit();
            }
            self.properties_of_base(base_type);
        }
        self.join_members(declared, base_types, has_no_mapper)
    }

    /// The properties of a base type, not made when the base has a layout.
    fn properties_of_base(&mut self, base_type: TypeId) -> Properties {
        if base_type
            .object_flags()
            .intersects(ObjectFlags::REFERENCE | ObjectFlags::CLASS_OR_INTERFACE)
        {
            self.resolve_structured_type_members(base_type).properties()
        } else {
            self.get_properties_of_type(base_type).into()
        }
    }

    #[inline(never)]
    fn join_members(
        &mut self,
        declared: SymbolTable,
        base_types: List<TypeId>,
        has_no_mapper: bool,
    ) -> MemberLayout {
        let mut scratch = std::mem::take(&mut self.member_layouts.scratch);
        let LayoutScratch {
            symbols,
            names,
            origins,
        } = &mut scratch;
        symbols.clear();
        names.clear();
        origins.clear();
        for (id, symbol) in declared {
            if self.is_named_member(symbol, &id) {
                symbols.push(symbol);
                origins.push(u32::from(has_no_mapper));
            }
        }
        if !base_types.is_empty() {
            for symbol in &*symbols {
                names.insert(symbol.name(), ());
            }
        }
        for (base, base_type) in base_types.into_iter().enumerate() {
            let properties = self.properties_of_base(base_type);
            let base_layout = properties.lazy.layout();
            // An intersection makes a new symbol when it is asked for a property,
            // and a module does not give all that it lists.
            let gives_declared = base_type.flags().intersects(TypeFlags::OBJECT)
                && !base_type
                    .symbol()
                    .flags()
                    .intersects(SymbolFlags::VALUE_MODULE);
            let asks_bases = self.member_layouts.asks_bases();
            let base = (base as u32 + 1).min(LAST_BASE);
            for (place, symbol) in properties.declared().enumerate() {
                let name = symbol.name();
                if names.get(&name).is_some() || self.is_static_private_identifier_property(symbol)
                {
                    continue;
                }
                names.insert(name, ());
                symbols.push(symbol);
                let mut origin = base << BASE | ANY_PLACE << 1;
                if gives_declared {
                    let is_plain =
                        base_layout.is_nil() || base_layout.origins().get(place) & PLAIN != 0;
                    let place = (place as u32).min(ANY_PLACE);
                    origin = base << BASE | place << 1 | u32::from(is_plain && !asks_bases);
                }
                origins.push(origin);
            }
        }
        let layout = MemberLayout::alloc(&self.heap);
        layout
            .members()
            .fill(&self.heap, symbols.len(), |i| symbols[i]);
        let origins: List<u32> = List::new(&self.heap, origins);
        layout.set_origins(Slots::from_bits(origins.to_bits()));
        self.member_layouts.scratch = scratch;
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

    /// The cases of microsoft/TypeScript#64475, #64915, #65059, #65093 and
    /// #65479, and of merges after a resolve. The errors are the output of Go.
    #[test]
    fn the_cases_give_the_errors_of_go() {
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
            case!("circularDeclaredPropertyAccess"),
            case!("mixinTwoBases", errors),
            case!("variadicTupleBase", errors),
            case!("declaredMemberThroughInterfaces"),
            case!("inheritedMemberOverOther", errors),
            case!("memberMadeTwice", errors),
            case!("layoutOfUnfinishedBase", errors),
            case!("augmentationAfterLayout", errors),
            case!("mergeAfterResolve", errors),
            case!("lateBindingAfterResolve", errors),
            case!("lateBindingOfSharedMembers", errors),
            case!("lateMemberOfEarlyLayout", errors),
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
    /// the declaration of a merge after they were made, but not its flags. A
    /// member that nobody has read before the merge gets the new flags.
    #[test]
    fn an_instance_has_the_declaration_of_a_later_merge() {
        for (read_before, is_optional) in [("looked", true), ("changed", false)] {
            let text = include_str!("../../tests/fixtures/lazy_members/mergeAfterResolve.ts")
                .replace(
                    "export = foo.looked",
                    &format!("export = foo.{read_before}"),
                );
            let mut files = Vec::new();
            for file in text.split("// @filename: ").skip(1) {
                let (name, text) = file.split_once('\n').expect("a name and a text");
                files.push((name, text.to_string()));
            }
            files.push(("a.ts", "type T0 = typeof import(\"./foo\").foo;\n".into()));
            with_diagnostics_of_a(&files, OPTIONS, move |c, _, types| {
                let changed = c.get_property_of_type(types[0], "changed");
                assert_eq!(changed.declarations().len(), 3);
                assert_eq!(
                    changed.flags().intersects(SymbolFlags::OPTIONAL),
                    is_optional
                );
            });
        }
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
                assert_eq!(c.get_property_of_type(lazy.base_types()[0], "value"), value);
                assert_eq!(c.symbol_count - count, 2);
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

    /// A member gets its id when it is made: the order of the reads is the
    /// order of the ids. The resolve makes no member.
    #[test]
    fn a_member_has_the_id_of_its_first_read() {
        let text = "interface Two<T> { a: T; b: T; c: string; }\ntype T0 = Two<number>;\n";
        with_diagnostics_of_a(&[("a.ts", text.into())], OPTIONS, |c, _, types| {
            let count = c.symbol_count;
            let members = c.resolve_structured_type_members(types[0]);
            assert_eq!(c.symbol_count, count);
            let b = c.get_property_of_type(types[0], "b").go_id();
            let a = c.get_property_of_type(types[0], "a").go_id();
            assert!(b < a);
            // `c` is the declared symbol.
            assert_eq!(c.get_properties(members).len(), 3);
            assert_eq!(c.symbol_count, count + 2);
        });
    }

    /// A comparison resolves `T12` once more inside of its own resolve. Then `T12`
    /// has a new `d`, and the comparison reads that one. Go makes 59 symbols.
    #[test]
    fn a_nested_resolve_gives_new_members() {
        let count = |text: &str| {
            with_diagnostics_of_a(&[("a.ts", text.into())], OPTIONS, |c, _, _| c.symbol_count)
        };
        let nested = count(
            "interface T9<A> { d; a: A }
type T11<A> = T9<((A) extends { a: infer X extends T9<any> } ? any : never)>
interface T12<A extends T12<A>> extends T11<T9<A>> { d }",
        );
        assert_eq!(nested - count("export {}"), 59);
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

    /// `A<number>` is asked for its member `x` inside its own resolve: the base
    /// `C<U["x"]>` reads `A<number>["x"]`. A declared member is there then.
    #[test]
    fn a_type_has_its_declared_members_inside_its_own_resolve() {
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
        assert_eq!(codes, [2322, 2322]);
    }
}
