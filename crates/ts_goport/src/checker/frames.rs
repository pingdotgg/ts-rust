//! Frames: they tell which lazy facts are final. Not in Go.
//!
//! A fact is a value that the checker computes when it is read for the first
//! time, and then keeps: the type of a symbol, the members of a type, the
//! result of a comparison. The code that computes one can read *unfinished
//! state*: a type that is being resolved, the contextual type of an outer
//! expression, a comparison that is assumed to be true. Its result is then
//! right for the computation that it is a part of, but nobody else may have
//! it before that one ends.
//!
//! The rules for all code:
//! 1. A fact is read with `get` and written with `set`.
//! 2. A read of unfinished state calls `depends_on`.
//! 3. A computation that stops at a limit calls `never_final`.
//!
//! `begin` and `end` go around the computation of a fact. They keep apart
//! what this fact depends on and what its caller has read before. A fact
//! without them is also right, but it depends on all that its caller read.
//!
//! How it works: each computation has a number, its start. Unfinished state
//! keeps the start of the computation that made it (`now`). `low` is the
//! lowest start that the running computation has read. When it is `FINAL`,
//! `set` writes to the slot of the fact. Else the value goes to a private
//! list with the `low` of that moment, where only this checker finds it. When
//! a computation ends and depends on nothing that began before it, all
//! private values that were made in it are final, and they go to their slots
//! in one step.
//!
//! With frames off (`Frames::new`) all starts are `FINAL`, so each fact goes
//! to its slot at once, as in Go.

use crate::checker::checker_p01::{
    AssignmentReducedKey, CachedSignatureKey, CachedTypeKey, FlowLoopKey, IterationTypesKey,
    NarrowedTypeKey, ReverseMappedTypeKey,
};
use crate::checker::relater_p1::{CacheKeyMap, RelationKey, RelationKind};
use crate::prelude::*;
use goport_cell::fact::Fact;
use goport_cell::list::{List, Word};
use std::cell::Cell;
use std::hash::{Hash, Hasher};

/// The start of a computation: how many began before it, and itself. 0 is
/// older than all.
pub type Time = u64;

/// Newer than all: nothing unfinished was read.
pub const FINAL: Time = Time::MAX;

/// The slot of a fact: a field of an object, or a key of a map. Nil means
/// that the fact is not computed.
pub trait Slot: Copy {
    type Value: Word;
    /// The value in the slot.
    fn load(self, c: &Checker) -> Self::Value;
    fn store(self, c: &mut Checker, value: Self::Value);
    /// The name of the slot in the private list.
    fn place(self) -> Place;
}

impl<T: Word> Slot for Fact<T> {
    type Value = T;
    #[inline(always)]
    fn load(self, _: &Checker) -> T {
        self.published()
    }
    #[inline(always)]
    fn store(self, _: &mut Checker, value: T) {
        self.init(value);
    }
    fn place(self) -> Place {
        Place::Field(self.untyped())
    }
}

/// `Kind(key) -> value` for each map.
macro_rules! fact_maps {
    ($($(#[$doc:meta])* $kind:ident($key:ty) -> $value:ty, $map:ident: $type:ty;)*) => {
        /// The maps whose values are facts. Only their slots reach them.
        #[derive(Default)]
        struct Maps {
            $($map: $type,)*
        }

        $(
            $(#[$doc])*
            #[derive(Clone, Copy)]
            pub struct $kind(pub $key);

            impl Slot for $kind {
                type Value = $value;
                #[inline(always)]
                fn load(self, c: &Checker) -> $value {
                    let value = c.frames.maps.$map.get(&self.0);
                    value.copied().unwrap_or(Word::from_bits(0))
                }
                #[inline(always)]
                fn store(self, c: &mut Checker, value: $value) {
                    c.frames.maps.$map.insert(self.0, value);
                }
                fn place(self) -> Place {
                    Place::$kind(self.0)
                }
            }
        )*

        /// Any slot.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Place {
            Field(Fact),
            $($kind($key),)*
            NodeType(Node),
            NodeSignature(Node),
            Related(RelationKind, RelationKey),
            Members(TypeId),
            DeclaredMembers(TypeId),
            BaseTypes(TypeId),
            ReducedIntersection(TypeId),
            ContextChecked(Node),
            UnionProperty(UnionProperty),
            KeyProperty(TypeId),
        }

        impl Place {
            fn store(self, c: &mut Checker, value: u32) {
                match self {
                    Self::Field(fact) => fact.store(c, value),
                    $(Self::$kind(key) => $kind(key).store(c, Word::from_bits(value)),)*
                    Self::NodeType(node) => NodeType(node).store(c, Word::from_bits(value)),
                    Self::NodeSignature(node) => {
                        NodeSignature(node).store(c, Word::from_bits(value));
                    }
                    Self::Related(kind, key) => {
                        Related(kind, key).store(c, Word::from_bits(value));
                    }
                    Self::Members(t) => Members(t).store(c, t),
                    Self::DeclaredMembers(t) => DeclaredMembers(t).store(c, t),
                    Self::BaseTypes(t) => BaseTypes(t).store(c, t),
                    Self::ReducedIntersection(t) => {
                        ReducedIntersection(t).store(c, Word::from_bits(value));
                    }
                    Self::ContextChecked(node) => ContextChecked(node).store(c, value),
                    Self::UnionProperty(slot) => slot.store(c, Word::from_bits(value)),
                    Self::KeyProperty(t) => KeyProperty(t).store(c, t),
                }
            }
        }
    };
}

fact_maps! {
    /// Go `ObjectType.instantiations`, `TypeAliasLinks.instantiations` and
    /// `ConditionalRoot.instantiations` of each target, by
    /// `instantiation_key`.
    Instantiation(CacheHashKey) -> TypeId, instantiations: CacheKeyMap<TypeId>;
    /// Go `cachedTypes`.
    CachedType(CachedTypeKey) -> TypeId, cached_types: FxHashMap<CachedTypeKey, TypeId>;
    /// Go `cachedSignatures`.
    CachedSignature(CachedSignatureKey) -> SignatureId,
        cached_signatures: FxHashMap<CachedSignatureKey, SignatureId>;
    /// Go `intersectionTypes`.
    Intersection(CacheHashKey) -> TypeId, intersection_types: CacheKeyMap<TypeId>;
    /// Go `subtypeReductionCache`.
    SubtypeReduction(CacheHashKey) -> List<TypeId>,
        subtype_reductions: CacheKeyMap<List<TypeId>>;
    /// Go `narrowedTypes`.
    NarrowedType(NarrowedTypeKey) -> TypeId, narrowed_types: FxHashMap<NarrowedTypeKey, TypeId>;
    /// Go `assignmentReducedTypes`.
    AssignmentReduced(AssignmentReducedKey) -> TypeId,
        assignment_reduced_types: FxHashMap<AssignmentReducedKey, TypeId>;
    /// Go `reverseMappedCache`.
    ReverseMapped(ReverseMappedTypeKey) -> TypeId,
        reverse_mapped_types: FxHashMap<ReverseMappedTypeKey, TypeId>;
    /// Go `reverseHomomorphicMappedCache`.
    ReverseHomomorphicMapped(ReverseMappedTypeKey) -> TypeId,
        reverse_homomorphic_mapped_types: FxHashMap<ReverseMappedTypeKey, TypeId>;
    /// Go `iterationTypesCache`: the yield, return and next type.
    IterationTypesOf(IterationTypesKey) -> List<TypeId>,
        iteration_types: FxHashMap<IterationTypesKey, List<TypeId>>;
    /// Go `flowLoopCache`.
    FlowLoopType(FlowLoopKey) -> TypeId, flow_loop_types: FxHashMap<FlowLoopKey, TypeId>;
    /// Go `contextFreeTypes`.
    ContextFreeType(Node) -> TypeId, context_free_types: FxHashMap<Node, TypeId>;
}

/// Facts of several words. The words are fields of the type, and the slot is
/// the flag that says that they are complete. The value is the type itself.
macro_rules! flag_slots {
    ($($(#[$doc:meta])* $kind:ident: |$t:ident| $get:expr, |$set:pat_param| $write:expr;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy)]
        pub struct $kind(pub TypeId);

        impl Slot for $kind {
            type Value = TypeId;
            #[inline(always)]
            fn load(self, _: &Checker) -> TypeId {
                let $t = self.0;
                if $get { $t } else { TypeId::NIL }
            }
            #[inline(always)]
            fn store(self, _: &mut Checker, value: TypeId) {
                let ($t, $set) = (self.0, value.is_some());
                $write;
            }
            fn place(self) -> Place {
                Place::$kind(self.0)
            }
        }
    )*};
}

flag_slots! {
    /// Go `ObjectFlagsMembersResolved`: the members, properties, signatures
    /// and index infos.
    Members: |t| t.object_flags().intersects(ObjectFlags::MEMBERS_RESOLVED),
        |resolved| t.set_object_flags(if resolved {
            t.object_flags() | ObjectFlags::MEMBERS_RESOLVED
        } else {
            t.object_flags().without(ObjectFlags::MEMBERS_RESOLVED)
        });
    /// Go `InterfaceType.declaredMembersResolved`.
    DeclaredMembers: |t| t.declared_members_resolved(),
        |resolved| t.set_declared_members_resolved(resolved);
    /// Go `InterfaceType.baseTypesResolved`.
    BaseTypes: |t| t.base_types_resolved(), |resolved| t.set_base_types_resolved(resolved);
    /// `UnionType.keyPropertyName` and `constituentMap` are known.
    KeyProperty: |t| t.key_property_known(), |known| t.set_key_property_known(known);
}

/// Go `ObjectFlagsIsNeverIntersection`: the never type, or the intersection
/// itself.
#[derive(Clone, Copy)]
pub struct ReducedIntersection(pub TypeId);

impl Slot for ReducedIntersection {
    type Value = TypeId;
    #[inline(always)]
    fn load(self, c: &Checker) -> TypeId {
        let flags = self.0.object_flags();
        if !flags.intersects(ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED) {
            TypeId::NIL
        } else if flags.intersects(ObjectFlags::IS_NEVER_INTERSECTION) {
            c.never_type
        } else {
            self.0
        }
    }
    fn store(self, c: &mut Checker, value: TypeId) {
        let mut flags = self.0.object_flags() | ObjectFlags::IS_NEVER_INTERSECTION_COMPUTED;
        if value == c.never_type {
            flags |= ObjectFlags::IS_NEVER_INTERSECTION;
        }
        self.0.set_object_flags(flags);
    }
    fn place(self) -> Place {
        Place::ReducedIntersection(self.0)
    }
}

/// Go `propertyCache` and `propertyCacheWithoutFunctionPropertyAugment` of a
/// union or intersection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnionProperty {
    pub t: TypeId,
    pub name: Name,
    pub without_augment: bool,
}

impl Slot for UnionProperty {
    type Value = SymbolId;
    fn load(self, c: &Checker) -> SymbolId {
        let cache = c.property_cache_table(self.t, self.without_augment);
        cache.get(self.name)
    }
    fn store(self, c: &mut Checker, value: SymbolId) {
        let cache = c.property_cache_table(self.t, self.without_augment);
        cache.set(&c.heap, self.name, value);
    }
    fn place(self) -> Place {
        Place::UnionProperty(self)
    }
}

/// Go `NodeCheckFlagsContextChecked`: 1 when the parameters of a function
/// expression have their contextual types.
#[derive(Clone, Copy)]
pub struct ContextChecked(pub Node);

impl Slot for ContextChecked {
    type Value = u32;
    #[inline(always)]
    fn load(self, c: &Checker) -> u32 {
        let flags = c.find_node_links(self.0).flags();
        u32::from(flags.intersects(NodeCheckFlags::CONTEXT_CHECKED))
    }
    fn store(self, c: &mut Checker, _: u32) {
        c.add_node_check_flags(self.0, NodeCheckFlags::CONTEXT_CHECKED);
    }
    fn place(self) -> Place {
        Place::ContextChecked(self.0)
    }
}

/// Go `typeNodeLinks.Get(node).resolvedType`.
#[derive(Clone, Copy)]
pub struct NodeType(pub Node);

impl Slot for NodeType {
    type Value = TypeId;
    #[inline(always)]
    fn load(self, c: &Checker) -> TypeId {
        TypeId::of(c.links.node_types.get(self.0.known_id()))
    }
    #[inline(always)]
    fn store(self, c: &mut Checker, value: TypeId) {
        c.links.node_types.set(&c.heap, self.0.id(), value.bits());
    }
    fn place(self) -> Place {
        Place::NodeType(self.0)
    }
}

/// Go `signatureLinks.Get(node).resolvedSignature`.
#[derive(Clone, Copy)]
pub struct NodeSignature(pub Node);

impl Slot for NodeSignature {
    type Value = SignatureId;
    #[inline(always)]
    fn load(self, c: &Checker) -> SignatureId {
        SignatureId::of(c.links.node_signatures.get(self.0.known_id()))
    }
    #[inline(always)]
    fn store(self, c: &mut Checker, value: SignatureId) {
        let id = self.0.id();
        c.links.node_signatures.set(&c.heap, id, value.bits());
    }
    fn place(self) -> Place {
        Place::NodeSignature(self.0)
    }
}

impl Word for RelationComparisonResult {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self.0
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        Self(bits)
    }
}

/// Go `relation.get(key)`: the result of a comparison.
#[derive(Clone, Copy)]
pub struct Related(pub RelationKind, pub RelationKey);

impl Slot for Related {
    type Value = RelationComparisonResult;
    #[inline(always)]
    fn load(self, c: &Checker) -> RelationComparisonResult {
        c.relation_of(self.0).borrow().get(self.1)
    }
    #[inline(always)]
    fn store(self, c: &mut Checker, value: RelationComparisonResult) {
        c.relation_of(self.0).borrow_mut().set(self.1, value);
    }
    fn place(self) -> Place {
        Place::Related(self.0, self.1)
    }
}

/// A value that is not final. A slot has at most one.
struct Private {
    place: Place,
    value: u32,
    /// The next older value with the same hash (its number from 1), or 0.
    next: u32,
    /// The oldest unfinished state that it depends on.
    low: Time,
    /// It says "this is being computed".
    unfinished: bool,
}

/// The state of the frames of one checker, and the maps of facts.
#[derive(Default)]
pub struct Frames {
    /// The start of the newest computation.
    time: Time,
    /// The starts of the running computation and those around it.
    open: Vec<Time>,
    low: Cell<Time>,
    /// The private values, oldest first.
    privates: Vec<Private>,
    /// The newest private value of each hash: its number from 1, or 0.
    heads: Vec<u32>,
    maps: Maps,
}

/// A computation between `begin` and `end`.
#[must_use]
pub struct Frame {
    /// `low` of the caller.
    outer: Time,
}

/// A statement between `begin_statement` and `end_statement`.
#[must_use]
pub struct Statement {
    frame: Frame,
    /// The number of private values that are older.
    older: usize,
}

/// Finds a forgotten `end`.
#[cfg(debug_assertions)]
impl Drop for Frame {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "a frame has no end");
    }
}

impl Frames {
    pub fn new(on: bool) -> Self {
        let time = if on { 0 } else { FINAL };
        Self {
            time,
            open: vec![time],
            low: Cell::new(FINAL),
            ..Self::default()
        }
    }

    /// At least the length of Go `flowLoopCache`, for a test whether it grew.
    pub(super) fn flow_loop_types(&self) -> usize {
        self.maps.flow_loop_types.len() + self.privates.len()
    }

    /// The place in `heads`.
    fn head(&self, place: Place) -> usize {
        let mut hasher = rustc_hash::FxHasher::default();
        place.hash(&mut hasher);
        hasher.finish() as usize & (self.heads.len() - 1)
    }

    /// The place of the private value of `place` in `privates`.
    fn find(&self, place: Place) -> Option<usize> {
        if self.privates.is_empty() {
            return None;
        }
        let mut number = self.heads[self.head(place)];
        while number != 0 {
            let at = number as usize - 1;
            if self.privates[at].place == place {
                return Some(at);
            }
            number = self.privates[at].next;
        }
        None
    }

    /// Sets the private value of `place`. A nil value hides an older one.
    fn put(&mut self, place: Place, value: u32, low: Time, unfinished: bool) {
        if let Some(at) = self.find(place) {
            let private = &mut self.privates[at];
            private.value = value;
            private.low = low;
            private.unfinished = unfinished;
        } else if value != 0 {
            self.add(place, value, low, unfinished);
        }
    }

    fn add(&mut self, place: Place, value: u32, low: Time, unfinished: bool) {
        if self.privates.len() == self.heads.len() {
            self.grow();
        }
        let head = self.head(place);
        let number = self.privates.len() as u32 + 1;
        self.privates.push(Private {
            place,
            value,
            next: std::mem::replace(&mut self.heads[head], number),
            low,
            unfinished,
        });
    }

    #[cold]
    fn grow(&mut self) {
        self.heads = vec![0; (self.heads.len() * 2).max(64)];
        for i in 0..self.privates.len() {
            let head = self.head(self.privates[i].place);
            self.privates[i].next = std::mem::replace(&mut self.heads[head], i as u32 + 1);
        }
    }

    /// Takes the newest private value out.
    fn pop(&mut self) -> Private {
        let private = self.privates.pop().expect("there is one");
        let head = self.head(private.place);
        self.heads[head] = private.next;
        private
    }
}

impl Checker {
    /// The computation of a fact starts. Before it makes unfinished state.
    #[inline(always)]
    pub(crate) fn begin(&mut self) -> Frame {
        self.frames.time = self.frames.time.saturating_add(1);
        self.frames.open.push(self.frames.time);
        Frame {
            outer: self.frames.low.replace(FINAL),
        }
    }

    /// The computation ends, after the fact was written.
    #[inline(always)]
    pub(crate) fn end(&mut self, frame: Frame) {
        let outer = frame.outer;
        std::mem::forget(frame);
        if self.frames.low.get() == FINAL {
            self.frames.low.set(outer);
        } else {
            self.end_unfinished(outer);
        }
        self.frames.open.pop();
    }

    #[inline(never)]
    fn end_unfinished(&mut self, outer: Time) {
        let (start, low) = (self.now(), self.frames.low.get());
        if low < start {
            // It is a part of an outer computation, and so is its caller.
            self.frames.low.set(low.min(outer));
        } else {
            self.publish_since(start);
            self.frames.low.set(outer);
        }
    }

    /// The newest private values that depend on nothing before `start` go to
    /// their slots. These are all that were made since `start`, except in a
    /// statement: a value that was made before `start` depends on something
    /// older than itself.
    fn publish_since(&mut self, start: Time) {
        let privates = &self.frames.privates;
        let last = privates.iter().rposition(|private| private.low < start);
        let older = last.map_or(0, |last| last + 1);
        while self.frames.privates.len() > older {
            let private = self.frames.pop();
            if private.value != 0 && !private.unfinished {
                private.place.store(self, private.value);
            }
        }
    }

    /// A statement starts: code that has no result.
    #[inline]
    pub(crate) fn begin_statement(&mut self) -> Statement {
        Statement {
            older: self.frames.privates.len(),
            frame: self.begin(),
        }
    }

    /// The statement ends. What it has read says nothing about the code
    /// around it.
    #[inline]
    pub(crate) fn end_statement(&mut self, statement: Statement) {
        let Statement { frame, older } = statement;
        let outer = frame.outer;
        std::mem::forget(frame);
        if self.frames.low.get() != FINAL {
            self.end_unfinished_statement(older);
        }
        self.frames.low.set(outer);
        self.frames.open.pop();
    }

    #[inline(never)]
    fn end_unfinished_statement(&mut self, older: usize) {
        let (start, low) = (self.now(), self.frames.low.get());
        let made: Vec<Private> = (older..self.frames.privates.len())
            .map(|_| self.frames.pop())
            .collect();
        let finished = |made: &Private| made.value != 0 && !made.unfinished;
        for private in made.into_iter().rev().filter(finished) {
            // A computation that stopped at a limit is never final, and so
            // is each value that was made in it.
            let low = private.low.min(low);
            if low < start {
                self.frames.add(private.place, private.value, low, false);
            } else {
                private.place.store(self, private.value);
            }
        }
    }

    /// The start of the running computation, for unfinished state that it
    /// makes.
    #[inline(always)]
    pub(crate) fn now(&self) -> Time {
        let open = &self.frames.open;
        open[open.len() - 1]
    }

    /// Whether the computation that began at `time` still runs.
    #[inline]
    pub(crate) fn is_open(&self, time: Time) -> bool {
        self.frames.open.binary_search(&time).is_ok()
    }

    /// The oldest unfinished state that the running computation has read. A
    /// cache that is not a fact keeps it with its values, for `depends_on`.
    #[inline(always)]
    pub(crate) fn low(&self) -> Time {
        self.frames.low.get()
    }

    /// The running computation has read unfinished state that was made at
    /// `time`.
    #[inline(always)]
    pub(crate) fn depends_on(&self, time: Time) {
        self.frames.low.set(self.frames.low.get().min(time));
    }

    /// The running computation has stopped at a limit, or its result is right
    /// for this checker only.
    #[inline]
    pub(crate) fn never_final(&self) {
        if self.frames.time != FINAL {
            self.depends_on(0);
        }
    }

    /// The value of a fact, or nil.
    #[inline(always)]
    pub fn get<S: Slot>(&self, slot: S) -> S::Value {
        let value = slot.load(self);
        if value.to_bits() == 0 && !self.frames.privates.is_empty() {
            return S::Value::from_bits(self.get_private(slot.place()));
        }
        value
    }

    #[inline(never)]
    fn get_private(&self, place: Place) -> u32 {
        let Some(at) = self.frames.find(place) else {
            return 0;
        };
        let private = &self.frames.privates[at];
        self.depends_on(private.low);
        private.value
    }

    /// Gives a fact its value.
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    pub(crate) fn set<S: Slot>(&mut self, slot: S, value: S::Value) {
        if self.frames.low.get() == FINAL {
            self.set_final(slot, value);
        } else {
            self.set_private(slot.place(), value.to_bits());
        }
    }

    /// Gives a fact a value that does not depend on what the running
    /// computation has read.
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    pub(crate) fn set_final<S: Slot>(&mut self, slot: S, value: S::Value) {
        debug_assert!(
            self.frames.find(slot.place()).is_none(),
            "a private value hides behind a final one: {:?}",
            slot.place()
        );
        slot.store(self, value);
    }

    #[inline(never)]
    fn set_private(&mut self, place: Place, value: u32) {
        let low = self.frames.low.get();
        self.frames.put(place, value, low, false);
    }

    /// The fact is computed again.
    pub(crate) fn forget_private<S: Slot>(&mut self, slot: S) {
        self.frames.put(slot.place(), 0, FINAL, false);
    }

    /// Gives a fact a value that says "this is being computed", until `set`
    /// changes it. Who reads it depends on the running computation.
    #[inline]
    pub(crate) fn set_unfinished<S: Slot>(&mut self, slot: S, value: S::Value) {
        let now = self.now();
        if now == FINAL {
            slot.store(self, value);
        } else {
            self.frames.put(slot.place(), value.to_bits(), now, true);
            // So `set` changes the private value, and `end` takes it out. A
            // value that is still unfinished then is lost.
            self.depends_on(now);
        }
    }

    /// Go `typeNodeLinks.Get(node).resolvedType`.
    #[inline(always)]
    pub fn linked_type(&self, node: Node) -> TypeId {
        self.get(NodeType(node))
    }

    #[inline]
    pub fn link_type(&mut self, node: Node, t: TypeId) {
        self.set(NodeType(node), t);
    }

    /// Go `signatureLinks.Get(node).resolvedSignature`.
    #[inline(always)]
    pub fn linked_signature(&self, node: Node) -> SignatureId {
        self.get(NodeSignature(node))
    }

    #[inline]
    pub fn link_signature(&mut self, node: Node, signature: SignatureId) {
        self.set(NodeSignature(node), signature);
    }
}
