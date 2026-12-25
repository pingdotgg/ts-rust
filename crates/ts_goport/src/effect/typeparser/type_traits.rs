//! PERF, not in Go: what the rules that ask for the type of each node look for.
//!
//! These rules find nothing in nearly all files, and most nodes share their type
//! with others. So a type gets its `TypeTraits` once, and one walk over a file says
//! which of them it has. A rule whose trait is not there does not walk.
//!
//! The walk asks for no type that the check of the file has not made, but for a few
//! names. And it does not look into a type whose members nobody has asked for yet
//! (`marks_of`): that can take long, and it can report an error.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::once::LazyLock;

crate::flags_macros::go_flags!(TypeTraits, u8 {
    NONE = 0;
    /// An `Effect` or a layer with `any` or `unknown` as its error or as what it
    /// requires (`anyUnknownInErrorContext`).
    UNTYPED_CHANNEL = 1 << 0;
    /// An `Effect` that can fail with an Effect (`effectInFailure`).
    EFFECT_IN_FAILURE = 1 << 1;
    /// An `Effect` that can succeed with a promise (`promiseInEffectSuccess`).
    PROMISE_IN_SUCCESS = 1 << 2;
    /// An effect of any kind that can succeed with an Effect (`effectInVoidSuccess`).
    EFFECT_IN_SUCCESS = 1 << 3;
});

crate::flags_macros::go_flags!(Marks, u8 {
    NONE = 0;
    /// The type can have the property that marks an effect.
    EFFECT = 1 << 0;
    /// The one that marks a layer.
    LAYER = 1 << 1;
    /// It can have both, and only more work could tell.
    UNSURE = 1 << 2;
});

/// `marks_of` does not go deeper.
const MOST_STEPS: u32 = 20;

impl TypeParser<'_> {
    /// Can the type of a node of `sf` have this trait? For a call also the type that
    /// its signature returns counts. That is another one for `a?.b()`.
    // Without the types of the check the walk would do what it is there to save.
    pub fn file_has(&mut self, sf: Node, wanted: TypeTraits) -> bool {
        if !self.checker.has_checked_types(sf) {
            return true;
        }
        if self.traits.0 != sf {
            let mut traits = TypeTraits::NONE;
            let mut last = TypeId::NIL;
            for &node in self.node_order(sf).nodes() {
                let t = self.type_of_value_at(node);
                if t.is_some() && t != last {
                    traits |= self.traits_of(t);
                    last = t;
                }
                if node.kind() == SyntaxKind::CallExpression {
                    let returned = self.type_of_call(node);
                    traits |= self.traits_of(returned);
                }
            }
            if cfg!(debug_assertions) {
                for &node in self.node_order(sf).nodes() {
                    let t = self.get_type_at_location(node);
                    let here = self.traits_of(t);
                    assert!(
                        here.without(traits) == TypeTraits::NONE,
                        "{here:?} is only at the node {}",
                        get_text_of_node(node)
                    );
                }
            }
            self.traits = (sf, traits);
        }
        self.traits.1.intersects(wanted)
    }

    /// `get_type_at_location`, but nil when the walk comes to another node that has
    /// the same type or, before it is widened, a type with the same traits.
    // PERF: the checker keeps the type of an expression, but not of these.
    fn type_of_value_at(&mut self, node: Node) -> TypeId {
        let checked = self.checker.checked_type_as_is(node);
        if checked.is_some() {
            return checked;
        }
        let has_other = match node.kind() {
            SyntaxKind::PropertyAssignment | SyntaxKind::JsxAttribute => {
                node.initializer().is_some()
            }
            SyntaxKind::BindingElement => node.name().kind() == SyntaxKind::Identifier,
            SyntaxKind::ShorthandPropertyAssignment => {
                let value = self.checker.checked_type_as_is(node.name());
                value.is_some()
            }
            _ => type_equivalent_node(node).is_some(),
        };
        if has_other {
            return TypeId::NIL;
        }
        self.get_type_at_location(node)
    }

    pub fn traits_of(&mut self, t: TypeId) -> TypeTraits {
        if !t.flags().intersects(
            TypeFlags::OBJECT | TypeFlags::UNION_OR_INTERSECTION | TypeFlags::INSTANTIABLE,
        ) {
            return TypeTraits::NONE;
        }
        let traits = self.kept(LinkKey::new(Topic::Traits, t, 0), &mut |tp| {
            tp.find_traits(t).0.into()
        });
        TypeTraits(traits as u8)
    }

    fn find_traits(&mut self, t: TypeId) -> TypeTraits {
        if self.is_v4() && self.marks_of(t, 0) == Marks::NONE {
            return TypeTraits::NONE;
        }
        let mut traits = TypeTraits::NONE;
        let strict = self.strict_effect_type(t);
        let channels = match strict {
            Some(effect) => [effect.e, effect.r],
            None => self
                .layer_type(t)
                .map_or([TypeId::NIL; 2], |layer| [layer.e, layer.r_in]),
        };
        let is_untyped = |t: TypeId| t.flags().intersects(TypeFlags::ANY_OR_UNKNOWN);
        if channels.into_iter().any(is_untyped) {
            traits |= TypeTraits::UNTYPED_CHANNEL;
        }
        if let Some(effect) = strict {
            if self.first_effect_of(effect.e).is_some() {
                traits |= TypeTraits::EFFECT_IN_FAILURE;
            }
            if self.has_promise(effect.a) {
                traits |= TypeTraits::PROMISE_IN_SUCCESS;
            }
        }
        if let Some(effect) = self.effect_type(t)
            && self.first_effect_of(effect.a).is_some()
        {
            traits |= TypeTraits::EFFECT_IN_SUCCESS;
        }
        traits
    }

    /// `t` is a promise, or a union with one.
    pub fn has_promise(&mut self, t: TypeId) -> bool {
        let mut members = self.unroll_union_members(t).into_iter();
        members.any(|member| self.is_of_kind(member, EffectKind::Promise))
    }

    /// False when `t` is no effect of any kind. In a lint this does not look into a
    /// type whose members nobody has asked for yet. In tsc mode the answer is always
    /// yes.
    pub fn can_be_effect(&mut self, sf: Node, t: TypeId) -> bool {
        !self.checker.has_checked_types(sf)
            || !self.is_v4()
            || self
                .marks_of(t, 0)
                .intersects(Marks::EFFECT | Marks::UNSURE)
    }

    /// The marks of Effect 4 that `t` can have. A union must have a mark in each
    /// part, but this says yes for one in any part.
    fn marks_of(&mut self, t: TypeId, steps: u32) -> Marks {
        let flags = t.flags();
        if !flags.intersects(
            TypeFlags::OBJECT | TypeFlags::UNION_OR_INTERSECTION | TypeFlags::INSTANTIABLE,
        ) {
            return Marks::NONE;
        }
        if steps > MOST_STEPS {
            return Marks::UNSURE;
        }
        let marks = self.kept(LinkKey::new(Topic::Marks, t, 0), &mut |tp| {
            tp.find_marks(t, steps + 1).0.into()
        });
        Marks(marks as u8)
    }

    fn find_marks(&mut self, t: TypeId, steps: u32) -> Marks {
        let flags = t.flags();
        if flags.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let has_no_property = |part: TypeId| {
                part.flags()
                    .intersects(TypeFlags::PRIMITIVE | TypeFlags::NEVER)
            };
            if flags.intersects(TypeFlags::UNION) && t.types().into_iter().any(has_no_property) {
                return Marks::NONE;
            }
            let parts = t.types().into_iter();
            return parts.fold(Marks::NONE, |marks, part| {
                marks | self.marks_of(part, steps)
            });
        }
        if flags.intersects(TypeFlags::INSTANTIABLE) {
            let constraint = self.checker.get_base_constraint_of_type(t);
            return self.marks_of(constraint, steps);
        }
        if t.known_members().is_nil() {
            let object_flags = t.object_flags();
            if object_flags.intersects(ObjectFlags::MAPPED) {
                return self.marks_of_mapped(t, steps);
            }
            // An instantiation has the names of its generic type.
            let mut target = TypeId::NIL;
            if object_flags.intersects(ObjectFlags::REFERENCE) {
                target = t.target();
            } else if object_flags.intersects(ObjectFlags::ANONYMOUS) {
                target = t.as_object_type().target();
            }
            if target.is_some() && target != t {
                return self.marks_of(target, steps);
            }
        }
        static NAMES: LazyLock<[Name; 2]> =
            LazyLock::new(|| [EFFECT_MARK, LAYER_MARK].map(Name::from));
        let mut marks = Marks::NONE;
        for (&name, mark) in NAMES.iter().zip([Marks::EFFECT, Marks::LAYER]) {
            if self.checker.get_property_of_type(t, name).is_some() {
                marks |= mark;
            }
        }
        marks
    }

    /// The names in a mapped type are the ones of `T` in `[K in keyof T]`, or the
    /// texts in another constraint.
    fn marks_of_mapped(&mut self, t: TypeId, steps: u32) -> Marks {
        let checker = &mut *self.checker;
        let has_new_names = t.as_mapped_type().declaration().name_type().is_some();
        if has_new_names {
            return Marks::UNSURE;
        }
        if checker.is_mapped_type_with_keyof_constraint_declaration(t) {
            let source = checker.get_modifiers_type_from_mapped_type(t);
            return self.marks_of(source, steps);
        }
        let names = checker.get_constraint_type_from_mapped_type(t);
        let mut marks = Marks::NONE;
        for name in self.unroll_union_members(names) {
            let flags = name.flags();
            if flags.intersects(TypeFlags::STRING_LITERAL) {
                match name.literal_text().as_str() {
                    EFFECT_MARK => marks |= Marks::EFFECT,
                    LAYER_MARK => marks |= Marks::LAYER,
                    _ => {}
                }
            } else if !flags.intersects(TypeFlags::PRIMITIVE) {
                return Marks::UNSURE;
            }
        }
        marks
    }
}
