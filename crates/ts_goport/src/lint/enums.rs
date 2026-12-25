//! What the two enum rules know about types: which enums are in a type, and when a
//! value of one type can break an enum of another type (`mismatch`).
//!
//! `mismatch` goes through the type arguments, the elements and the properties of two
//! types, `MOST_STEPS` levels deep. And it needs the type of the sender, for which the
//! checker checks an expression again. So a rule first asks `can_mismatch(receiver)`,
//! which needs only the receiver:
//!
//! - A mismatch is always at an enum of the receiver (`is_direct_mismatch`), and there are
//!   only three ways from one type of the receiver to the next: a type argument, the element
//!   type, the type of a property. When none of them comes to an enum, no sender can mismatch.
//! - `is_free` says so for most types, from their flags. `reaches_enum` goes the three ways,
//!   but only for a small type. For a large one it takes more time than `mismatch`.
//! - A union also has properties from the index signatures of its parts, and from `Object` and
//!   `Function`. So the search goes to each index signature, and there is no search at all
//!   when a project gives one of the global types an enum (`has_search`).
//!
//! `GOPORT_LINT_ENUMS=slow` is for tests: it turns off each short way of the two rules. The
//! findings must be the same.

use crate::lint::context::{LintContext, parts};
use crate::prelude::*;
use crate::read_once;
use goport_cell::small::SmallVec;
use std::collections::BTreeSet;

/// How many steps `mismatch` and `enum_names` go from the first type.
const MOST_STEPS: u8 = 5;

/// How many object types `reaches_enum` looks into, and how many properties one of them can
/// have that it must look at. More of them find no more enums in the same time.
const MOST_OBJECTS: usize = 4;
const MOST_PROPERTIES: usize = 4;

/// The state of `no-unsafe-enum-assignment` for one file.
#[derive(Default)]
pub struct EnumFile {
    /// The values of a finding: what is inside of one gets no finding of its own.
    pub(super) reported: FxHashSet<Node>,
    /// The file has asked for `EnumTypes`.
    has_types: bool,
}

/// What a checker knows about types, from all files so far.
#[derive(Default)]
pub struct EnumTypes {
    /// The answers of `mismatch`.
    mismatches: FxHashMap<(TypeId, TypeId), bool>,
    /// The answers of `is_generic`.
    generic: FxHashMap<TypeId, bool>,
    /// What `reaches_enum` has found out.
    near: FxHashMap<Place, Near>,
    /// The answer of `has_search`.
    has_search: Option<bool>,
}

/// Where a search is: at a type, or at that type as a part of an intersection or below
/// one. There, `undefined` does not end the search: `{ a?: A } & { a: B }` has an `A` at `a`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    t: TypeId,
    in_intersection: bool,
}

/// What is known about the enums near a type.
#[derive(Clone, Copy, Default)]
struct Near {
    /// There is none in fewer steps than this.
    free_steps: u8,
    /// The search has found one in at most `MOST_STEPS` steps, or it was too long.
    is_open: bool,
}

/// The types of enums. Nearly always there is one or none.
pub(super) type Enums = SmallVec<[TypeId; 4]>;

/// Is a member of an enum in `t`? Not when the value of the member is not known.
#[must_use]
pub(super) fn has_enum_member(t: TypeId) -> bool {
    has_part(t, TypeFlags::ENUM_LITERAL)
}

/// Has a part of the union `t` a flag of `flags`?
fn has_part(t: TypeId, flags: TypeFlags) -> bool {
    if t.flags().intersects(TypeFlags::UNION) {
        return t.member_mask().intersects(flags)
            && (t.types().into_iter()).any(|part| part.flags().intersects(flags));
    }
    t.flags().intersects(flags)
}

/// Has each value of `t` a flag of `flags`? Of an intersection one part is enough.
#[must_use]
pub(super) fn is_like(t: TypeId, flags: TypeFlags) -> bool {
    parts(t, TypeFlags::UNION)
        .all(|part| parts(part, TypeFlags::INTERSECTION).any(|part| part.flags().intersects(flags)))
}

#[must_use]
pub(super) fn share_type(a: &Enums, b: &Enums) -> bool {
    a.iter().any(|t| b.contains(t))
}

/// Is each instantiation of `t` an object type, or a union of them? The one of a mapped type
/// can be the argument of the type.
fn is_always_object(t: TypeId) -> bool {
    t.flags().intersects(TypeFlags::OBJECT) && !t.object_flags().intersects(ObjectFlags::MAPPED)
}

/// The switch `GOPORT_LINT_ENUMS`: no short way of the rules.
pub(super) fn is_slow() -> bool {
    read_once!(bool, {
        crate::switch::var("GOPORT_LINT_ENUMS").as_deref() == Some("slow")
    })
}

// ── The types around a type ───────────────────────────────────────────

impl LintContext<'_> {
    fn enum_types(&mut self) -> &mut EnumTypes {
        if !self.enums.has_types {
            self.enums.has_types = true;
            // In a store a type can end with the job of its file.
            if self.checker.has_frames() {
                self.checker.lint_enums = None;
            }
        }
        self.checker.lint_enums.get_or_insert_default()
    }

    /// The enums of the members in `t`, one for each member.
    pub(super) fn enums_in(&mut self, t: TypeId) -> Enums {
        let mut enums = Enums::new();
        if !has_enum_member(t) {
            return enums;
        }
        for part in parts(t, TypeFlags::UNION) {
            if !part.flags().intersects(TypeFlags::ENUM_LITERAL) {
                continue;
            }
            let symbol = part.symbol();
            enums.push(if symbol.flags().intersects(SymbolFlags::ENUM_MEMBER) {
                self.type_at(symbol.value_declaration().parent())
            } else {
                part
            });
        }
        enums
    }

    /// The type arguments of a type reference, else none.
    pub(super) fn arguments_of(&mut self, t: TypeId) -> List<TypeId> {
        if t.flags().intersects(TypeFlags::OBJECT)
            && t.object_flags().intersects(ObjectFlags::REFERENCE)
        {
            return self.checker.get_type_arguments(t);
        }
        List::NIL
    }

    /// `Checker::get_number_index_type`.
    ///
    /// PERF: the checker finds the elements of a union or an intersection only together with
    /// its signatures. These took two thirds of the time of the rule, and it has no use for
    /// them.
    pub(super) fn element_of(&mut self, t: TypeId) -> TypeId {
        let t = self.checker.get_reduced_apparent_type(t);
        let flags = t.flags();
        if !flags.intersects(TypeFlags::UNION_OR_INTERSECTION) || t.known_members().is_some() {
            return self.checker.get_number_index_type(t);
        }
        let is_union = flags.intersects(TypeFlags::UNION);
        let mut elements: SmallVec<[TypeId; 8]> = SmallVec::new();
        for part in t.types() {
            let element = self.element_of(part);
            if element.is_some() {
                elements.push(element);
            } else if is_union {
                return TypeId::NIL;
            }
        }
        if is_union {
            return self.checker.get_union_type(&elements);
        }
        let first = elements.first().copied().unwrap_or(TypeId::NIL);
        (elements.into_iter().skip(1)).fold(first, |all, element| {
            self.checker.get_intersection_type(&[all, element])
        })
    }

    /// Has `t` a type that is not known before an instantiation, in its parts or its type
    /// arguments, at any depth?
    fn is_generic(&mut self, t: TypeId) -> bool {
        if let Some(&known) = self.enum_types().generic.get(&t) {
            return known;
        }
        let mut seen = FxHashSet::default();
        let answer = self.finds_generic(t, &mut seen);
        if answer {
            self.enum_types().generic.insert(t, true);
        } else {
            let seen = seen.into_iter().map(|t| (t, false));
            self.enum_types().generic.extend(seen);
        }
        answer
    }

    /// A type can have itself as an argument. So `seen` has the types of this search, and only
    /// the answer for the first one is sure.
    fn finds_generic(&mut self, t: TypeId, seen: &mut FxHashSet<TypeId>) -> bool {
        if t.flags().intersects(TypeFlags::INSTANTIABLE) {
            return true;
        }
        if !seen.insert(t) {
            return false;
        }
        let whole = TypeFlags::UNION_OR_INTERSECTION;
        t.flags().intersects(whole) && parts(t, whole).any(|part| self.finds_generic(part, seen))
            || (t.alias().type_arguments().into_iter())
                .any(|argument| self.finds_generic(argument, seen))
            || (self.arguments_of(t).into_iter()).any(|argument| self.finds_generic(argument, seen))
    }

    /// The enums in `types` and `MOST_STEPS` steps around them, as `'A', 'B'`.
    pub(super) fn enum_names(&mut self, types: &[TypeId]) -> String {
        let mut names = BTreeSet::new();
        let mut seen = FxHashMap::default();
        for &t in types {
            self.add_enum_names(t, 0, &mut names, &mut seen);
        }
        names.into_iter().collect::<Vec<_>>().join(", ")
    }

    fn add_enum_names(
        &mut self,
        t: TypeId,
        step: u8,
        names: &mut BTreeSet<String>,
        seen: &mut FxHashMap<TypeId, u8>,
    ) {
        if step > MOST_STEPS {
            return;
        }
        let t = self.constraint(t);
        if seen.get(&t).is_some_and(|&before| before <= step) {
            return;
        }
        seen.insert(t, step);
        for t in self.enums_in(t) {
            let name = self.checker.type_to_string_exported(t);
            names.insert(format!("'{name}'"));
        }
        for argument in self.arguments_of(t) {
            self.add_enum_names(argument, step + 1, names, seen);
        }
        let element = self.element_of(t);
        if element.is_some() {
            self.add_enum_names(element, step + 1, names, seen);
        }
        for property in self.checker.get_properties_of_type(t) {
            let property = self.checker.get_type_of_symbol(property);
            self.add_enum_names(property, step + 1, names, seen);
        }
    }
}

// ── The comparison ────────────────────────────────────────────────────

impl LintContext<'_> {
    /// Can a value of the type `sender` break an enum that `receiver` expects, at any
    /// place inside of the value?
    pub(super) fn mismatch(&mut self, sender: TypeId, receiver: TypeId) -> bool {
        if !self.can_mismatch(receiver) {
            return false;
        }
        let key = (sender, receiver);
        if let Some(&known) = self.enum_types().mismatches.get(&key) {
            return known;
        }
        let mut comparison = Comparison {
            ctx: self,
            seen: FxHashMap::default(),
        };
        let answer = comparison.differs(sender, receiver, 0, false);
        self.enum_types().mismatches.insert(key, answer);
        answer
    }

    /// Is there an enum in `receiver`, and a value in `sender` that is no member of it and of
    /// no other type in `receiver`?
    pub(super) fn is_direct_mismatch(&mut self, sender: TypeId, receiver: TypeId) -> bool {
        if !has_part(receiver, TypeFlags::ENUM_LIKE) {
            return false;
        }
        let expected = self.enums_in(receiver);
        let mut others: SmallVec<[TypeId; 4]> = SmallVec::new();
        // An enum with a value that is not known counts as an enum of texts.
        let (mut has_numbers, mut has_texts) = (false, false);
        for part in parts(receiver, TypeFlags::UNION) {
            if part.flags().intersects(TypeFlags::ENUM_LIKE) {
                let is_number = part.flags().intersects(TypeFlags::NUMBER_LITERAL);
                has_numbers |= is_number;
                has_texts |= !is_number;
            }
            if !has_enum_member(part) {
                others.push(part);
            }
        }
        for part in parts(sender, TypeFlags::UNION) {
            let is_possible = has_numbers && is_like(part, TypeFlags::NUMBER_LIKE)
                || has_texts && is_like(part, TypeFlags::STRING_LIKE);
            if !is_possible || share_type(&self.enums_in(part), &expected) {
                continue;
            }
            let mut others = others.iter();
            if !others.any(|&other| self.checker.is_type_assignable_to(part, other)) {
                return true;
            }
        }
        false
    }
}

/// One run of `mismatch`.
struct Comparison<'a, 'b> {
    ctx: &'a mut LintContext<'b>,
    /// The two types, the last argument of `differs`, and the step of the comparison.
    seen: FxHashMap<(TypeId, TypeId, bool), u8>,
}

impl Comparison<'_, '_> {
    /// `in_generic`: the two types are elements or members of a generic type. There, the
    /// elements and the members of the next generic type do not count.
    fn differs(&mut self, sender: TypeId, receiver: TypeId, step: u8, in_generic: bool) -> bool {
        // The types with flags of one of these have the same members. Only the enums in them
        // count.
        const SAME_MEMBERS: [TypeFlags; 5] = [
            TypeFlags(TypeFlags::STRING.0 | TypeFlags::STRING_LITERAL.0),
            TypeFlags::NUMBER_LIKE,
            TypeFlags::BIG_INT_LIKE,
            TypeFlags::BOOLEAN_LIKE,
            TypeFlags::ES_SYMBOL_LIKE,
        ];
        if step > MOST_STEPS {
            return false;
        }
        let sender = self.ctx.constraint(sender);
        let receiver = self.ctx.constraint(receiver);
        if sender == receiver || self.ctx.is_free(receiver) {
            return false;
        }
        let key = (sender, receiver, in_generic);
        if self.seen.get(&key).is_some_and(|&before| before <= step) {
            return false;
        }
        self.seen.insert(key, step);
        if self.ctx.is_direct_mismatch(sender, receiver) {
            return true;
        }
        let have_both = |&flags: &TypeFlags| {
            sender.flags().intersects(flags) && receiver.flags().intersects(flags)
        };
        if SAME_MEMBERS.iter().any(have_both) {
            return false;
        }
        let given = self.ctx.arguments_of(sender);
        let expected = self.ctx.arguments_of(receiver);
        // Also when they are not of the same generic type.
        if given.len() == expected.len()
            && (given.into_iter().zip(expected))
                .any(|(given, expected)| self.differs(given, expected, step + 1, in_generic))
        {
            return true;
        }
        let is_generic = self.ctx.is_generic(sender) || self.ctx.is_generic(receiver);
        if is_generic && in_generic {
            return false;
        }
        let in_generic = is_generic || in_generic;
        let expected = self.ctx.element_of(receiver);
        if expected.is_some() {
            let given = self.ctx.element_of(sender);
            if given.is_some() && self.differs(given, expected, step + 1, in_generic) {
                return true;
            }
        }
        for property in self.ctx.checker.get_properties_of_type(receiver) {
            if self.ctx.is_free_property(property) {
                continue;
            }
            let checker = &mut *self.ctx.checker;
            let given = checker.get_property_of_type(sender, property.name());
            if given.is_nil() {
                continue;
            }
            let expected = checker.get_type_of_symbol(property);
            let given = checker.get_type_of_symbol(given);
            if self.differs(given, expected, step + 1, in_generic) {
                return true;
            }
        }
        false
    }
}

// ── The search for an enum ────────────────────────────────────────────

impl LintContext<'_> {
    /// False when `mismatch` is false for each sender.
    pub(super) fn can_mismatch(&mut self, receiver: TypeId) -> bool {
        !self.has_search()
            || !self.is_free(receiver) && self.reaches_enum(receiver, MOST_OBJECTS, MOST_PROPERTIES)
    }

    /// False when an enum is around one of the types whose properties other types have, too:
    /// the project has given it one. Then `is_free` and `reaches_enum` are not right.
    fn has_search(&mut self) -> bool {
        if let Some(known) = self.enum_types().has_search {
            return known;
        }
        // The search for these types needs the answer, for example at `String.length`. A yes is
        // right for it: all types that this leaves out are in the list.
        self.enum_types().has_search = Some(true);
        let c = &*self.checker;
        let types = [
            c.string_type,
            c.number_type,
            c.bigint_type,
            c.boolean_type,
            c.es_symbol_type,
            c.global_object_type,
            c.global_function_type,
            c.global_callable_function_type,
            c.global_newable_function_type,
        ];
        let answer = !is_slow()
            && !types.into_iter().any(|t| {
                let object = self.checker.get_reduced_apparent_type(t);
                self.reaches_enum(object, usize::MAX, usize::MAX)
            });
        self.enum_types().has_search = Some(answer);
        answer
    }

    /// False when there is no enum in `t`, and none in the types that are at most `MOST_STEPS`
    /// steps away from it. Else there can be one: the search ends after `most_objects` object
    /// types, and at one with more than `most_properties` properties that it must look at.
    ///
    /// A union or an intersection counts as its parts. These have all its enums and more, and
    /// the checker does not have to make its elements and properties.
    fn reaches_enum(&mut self, t: TypeId, most_objects: usize, most_properties: usize) -> bool {
        let start = Place {
            t: self.constraint(t),
            in_intersection: false,
        };
        if let Some(near) = self.enum_types().near.get(&start)
            && (near.is_open || near.free_steps > MOST_STEPS)
        {
            return near.is_open;
        }
        // The nearest types come first. So each type gets the most steps that it can have.
        let mut found = Vec::new();
        let mut is_open = self.look_at(start, MOST_STEPS, &mut found);
        let mut objects: SmallVec<[Place; MOST_OBJECTS]> = SmallVec::new();
        let mut next = 0;
        while !is_open && let Some(&(place, steps)) = found.get(next) {
            next += 1;
            let near = self.enum_types().near.entry(place).or_default();
            if near.free_steps > steps {
                continue;
            }
            is_open = objects.len() == most_objects
                || self.look_around(place, steps, most_properties, &mut found);
            // This is right only when the search finds no enum.
            self.enum_types().near.entry(place).or_default().free_steps = steps + 1;
            objects.push(place);
        }
        if is_open {
            for place in objects {
                self.enum_types().near.entry(place).or_default().free_steps = 0;
            }
        }
        let near = self.enum_types().near.entry(start).or_default();
        near.is_open = is_open;
        near.free_steps = if is_open { 0 } else { MOST_STEPS + 1 };
        is_open
    }

    /// Is an enum in the type of `place`? If not, and there are steps left, this adds the object
    /// types in it to `found`.
    fn look_at(&mut self, place: Place, steps: u8, found: &mut Vec<(Place, u8)>) -> bool {
        let t = self.constraint(place.t);
        let flags = t.flags();
        let is_combined = flags.intersects(TypeFlags::UNION_OR_INTERSECTION);
        let all = if is_combined { t.member_mask() } else { flags };
        if (flags | all).intersects(TypeFlags::ENUM_LIKE) {
            return true;
        }
        if steps == 0 {
            return false;
        }
        if is_combined {
            let in_intersection =
                place.in_intersection || flags.intersects(TypeFlags::INTERSECTION);
            if !in_intersection && self.is_free(t) {
                return false;
            }
            let mut parts = t.types().into_iter();
            return parts.any(|t| self.look_at(Place { t, in_intersection }, steps, found));
        }
        if !self.is_free(t) {
            // Of a primitive: `String` and so on.
            let t = self.checker.get_reduced_apparent_type(t);
            if t.flags().intersects(TypeFlags::OBJECT) {
                found.push((Place { t, ..place }, steps));
            }
        }
        false
    }

    /// `look_at` for the types that are one step away from the object type of `place`. Also true
    /// when there are too many of them.
    fn look_around(
        &mut self,
        place: Place,
        steps: u8,
        most_properties: usize,
        found: &mut Vec<(Place, u8)>,
    ) -> bool {
        let t = place.t;
        let steps = steps - 1;
        for t in self.arguments_of(t) {
            if self.look_at(Place { t, ..place }, steps, found) {
                return true;
            }
        }
        let mut properties: SmallVec<[SymbolId; MOST_PROPERTIES]> = SmallVec::new();
        for property in self.checker.get_properties_of_type(t) {
            if self.is_free_property(property)
                || steps == 0 && self.declared_type(property).is_some_and(is_always_object)
            {
                continue;
            }
            if properties.len() == most_properties {
                return true;
            }
            properties.push(property);
        }
        // Not only the one for numbers: a union with `t` can have a property from another one.
        for info in self.checker.get_index_infos_of_type(t) {
            let t = info.value_type();
            if self.look_at(Place { t, ..place }, steps, found) {
                return true;
            }
        }
        properties.into_iter().any(|property| {
            let t = self.checker.get_type_of_symbol(property);
            self.look_at(Place { t, ..place }, steps, found)
        })
    }

    /// True when there is no enum in `t`, and none around it (`reaches_enum`). This looks only at
    /// `t` itself.
    fn is_free(&mut self, t: TypeId) -> bool {
        if !self.has_search() {
            return false;
        }
        let flags = t.flags();
        let is_combined = flags.intersects(TypeFlags::UNION_OR_INTERSECTION);
        let all = if is_combined { t.member_mask() } else { flags };
        if all.intersects(TypeFlags::ENUM_LIKE | TypeFlags::INSTANTIABLE) {
            return false;
        }
        if !all.intersects(TypeFlags::OBJECT) {
            // `has_search` has looked at the properties of texts, numbers and so on.
            return true;
        }
        if is_combined {
            // A union has only the properties that all its parts have, and these parts have none.
            let has_none = TypeFlags::NULLABLE | TypeFlags::VOID;
            return flags.intersects(TypeFlags::UNION) && has_part(t, has_none);
        }
        self.is_bare(t)
    }

    /// Is `t` the type of a function with no properties and no elements?
    ///
    /// PERF: an instantiation has as many of them as its target. So this makes no signature.
    fn is_bare(&mut self, t: TypeId) -> bool {
        if !t.object_flags().intersects(ObjectFlags::ANONYMOUS) {
            return false;
        }
        let target = t.target();
        let t = if target.is_some() { target } else { t };
        self.checker.get_properties_of_type(t).is_empty()
            && self.checker.get_index_infos_of_type(t).is_empty()
    }

    /// `is_free` for the type of `property`, when this needs no instantiation.
    fn is_free_property(&mut self, property: SymbolId) -> bool {
        if !self.has_search() {
            return false;
        }
        let flags = property.flags();
        // The type of a method is a function, with a `?` also `undefined`. In a JavaScript file a
        // name can be both a method and a property.
        flags.intersects(SymbolFlags::METHOD) && !flags.intersects(SymbolFlags::PROPERTY)
            || (self.declared_type(property))
                .is_some_and(|t| is_always_object(t) && self.is_bare(t))
    }

    /// The type of `property` before its instantiation, if it has one.
    fn declared_type(&mut self, property: SymbolId) -> Option<TypeId> {
        if !property.check_flags().intersects(CheckFlags::INSTANTIATED) {
            return None;
        }
        let declared = self.checker.value_symbol_links(property).target();
        Some(self.checker.get_type_of_symbol(declared))
    }
}
