//! What the two enum rules know about types: which enums are in a type, and when
//! a value of one type can break an enum of another type (`mismatch`).
//!
//! `mismatch` is slow: it goes through the type arguments, the elements and the
//! properties of two types, `MOST_STEPS` levels deep. And it needs the type of the
//! sender, for which the checker checks an expression again. So a rule first asks
//! `can_mismatch(receiver)`, which needs only the receiver.
//!
//! Its answer is right, because a mismatch is always at an enum of the receiver:
//! `is_direct_mismatch` is false when no part of the receiver is an enum. And
//! `mismatch` gets from a type of the receiver to the next one in three ways only: a
//! type argument, the element type, the type of a property. `can_mismatch` goes all
//! these ways and as many steps. `GOPORT_LINT_ENUMS=slow` turns it off: the findings
//! must be the same.

use crate::lint::context::{LintContext, parts};
use crate::prelude::*;
use crate::read_once;
use goport_cell::small::SmallVec;

/// How many steps `mismatch` and `enum_names` go from the first type.
const MOST_STEPS: u8 = 5;

/// The state of `no-unsafe-enum-assignment` for one file.
#[derive(Default)]
pub struct EnumFile {
    /// The values of a finding: what is inside of one gets no finding of its own.
    pub(super) reported: FxHashSet<Node>,
    /// The answers of `mismatch`.
    mismatches: FxHashMap<(TypeId, TypeId), bool>,
    /// The answers of `is_generic`.
    generic: FxHashMap<TypeId, bool>,
    /// The answers of `reaches_enum`, by the type after `constraint`.
    near: FxHashMap<TypeId, Near>,
}

/// What is known about the enums near a type.
#[derive(Clone, Copy, Default)]
struct Near {
    /// There is one in `MOST_STEPS` steps.
    has_enum: bool,
    /// There is none in fewer steps than this.
    free_steps: u8,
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
            && t.types()
                .into_iter()
                .any(|part| part.flags().intersects(flags));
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

impl LintContext<'_> {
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

    /// Can a value of the type `sender` break an enum that `receiver` expects, at any
    /// place inside of the value?
    pub(super) fn mismatch(&mut self, sender: TypeId, receiver: TypeId) -> bool {
        if let Some(&known) = self.enums.mismatches.get(&(sender, receiver)) {
            return known;
        }
        let answer = self.can_mismatch(receiver)
            && Comparison {
                ctx: self,
                seen: FxHashMap::default(),
            }
            .differs(sender, receiver, 0, false);
        self.enums.mismatches.insert((sender, receiver), answer);
        answer
    }

    /// Is `receiver` an enum that no enum and no other type of `sender` allows?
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
            let checker = &mut *self.checker;
            if !others
                .iter()
                .any(|&other| checker.is_type_assignable_to(part, other))
            {
                return true;
            }
        }
        false
    }

    /// False when `mismatch` is false for each sender.
    pub(super) fn can_mismatch(&mut self, receiver: TypeId) -> bool {
        if read_once!(bool, {
            crate::switch::var("GOPORT_LINT_ENUMS").as_deref() == Some("slow")
        }) {
            return true;
        }
        self.reaches_enum(receiver)
    }

    /// Is there an enum in `t`, or in a type that is at most `MOST_STEPS` steps away
    /// from it?
    fn reaches_enum(&mut self, t: TypeId) -> bool {
        let start = self.constraint(t);
        if let Some(near) = self.enums.near.get(&start)
            && (near.has_enum || near.free_steps > MOST_STEPS)
        {
            return near.has_enum;
        }
        // The nearest types come first. So each type gets the most steps that it can
        // have, and one visit.
        let mut found = vec![(start, MOST_STEPS)];
        let mut next = 0;
        while let Some(&(t, steps)) = found.get(next) {
            next += 1;
            if has_part(t, TypeFlags::ENUM_LIKE) {
                // What this search has written is only right without an enum.
                for (t, _) in &found[..next] {
                    self.enums.near.remove(t);
                }
                self.enums.near.entry(start).or_default().has_enum = true;
                return true;
            }
            let near = self.enums.near.entry(t).or_default();
            if near.free_steps > steps {
                continue;
            }
            near.free_steps = steps + 1;
            if steps == 0 {
                continue;
            }
            for argument in self.arguments_of(t) {
                found.push((self.constraint(argument), steps - 1));
            }
            let element = self.checker.get_number_index_type(t);
            if element.is_some() {
                found.push((self.constraint(element), steps - 1));
            }
            for property in self.checker.get_properties_of_type(t) {
                let property = self.checker.get_type_of_symbol(property);
                found.push((self.constraint(property), steps - 1));
            }
        }
        false
    }

    /// Has `t` a type that is not known before an instantiation, in its parts or its type
    /// arguments?
    fn is_generic(&mut self, t: TypeId) -> bool {
        if let Some(&known) = self.enums.generic.get(&t) {
            return known;
        }
        // A type can have itself as an argument.
        self.enums.generic.insert(t, false);
        let flags = t.flags();
        let mut answer = flags.intersects(TypeFlags::INSTANTIABLE);
        if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            answer = t.types().into_iter().any(|part| self.is_generic(part));
        }
        let of_alias = t.alias().type_arguments();
        answer = answer
            || of_alias
                .into_iter()
                .any(|argument| self.is_generic(argument));
        if !answer {
            let arguments = self.arguments_of(t);
            answer = arguments
                .into_iter()
                .any(|argument| self.is_generic(argument));
        }
        self.enums.generic.insert(t, answer);
        answer
    }

    /// The enums in `types` and `MOST_STEPS` steps around them, as `'A', 'B'`.
    pub(super) fn enum_names(&mut self, types: &[TypeId]) -> String {
        let mut names = std::collections::BTreeSet::new();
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
        names: &mut std::collections::BTreeSet<String>,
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
        let element = self.checker.get_number_index_type(t);
        if element.is_some() {
            self.add_enum_names(element, step + 1, names, seen);
        }
        for property in self.checker.get_properties_of_type(t) {
            let property = self.checker.get_type_of_symbol(property);
            self.add_enum_names(property, step + 1, names, seen);
        }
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
        // Flags of types that have the same members. Only the enums in them count.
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
        if sender == receiver {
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
        let have_same_members = |&flags: &TypeFlags| {
            sender.flags().intersects(flags) && receiver.flags().intersects(flags)
        };
        if SAME_MEMBERS.iter().any(have_same_members) {
            return false;
        }
        let given = self.ctx.arguments_of(sender);
        let expected = self.ctx.arguments_of(receiver);
        // Also when the two generic types are not the same.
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
        let given = self.ctx.checker.get_number_index_type(sender);
        let expected = self.ctx.checker.get_number_index_type(receiver);
        if given.is_some()
            && expected.is_some()
            && self.differs(given, expected, step + 1, in_generic)
        {
            return true;
        }
        for expected in self.ctx.checker.get_properties_of_type(receiver) {
            let checker = &mut *self.ctx.checker;
            let given = checker.get_property_of_type(sender, expected.name());
            if given.is_nil() {
                continue;
            }
            let given = checker.get_type_of_symbol(given);
            let expected = checker.get_type_of_symbol(expected);
            if self.differs(given, expected, step + 1, in_generic) {
                return true;
            }
        }
        false
    }
}
