//! Port of the files of `internal/typeparser` that take the types of Effect
//! apart, for example `effect_type.go` and `layer_type.go`.

use crate::effect::typeparser::{EffectMajorVersion, LinkKey, Topic, TypeParser};
use crate::prelude::*;
use goport_cell::atom::Known;

/// A type that a property marks. The type of this property has a function for
/// each type argument.
struct Marked {
    /// The property in version 4.
    property: &'static str,
    /// A part of its name before version 4.
    old_property: &'static str,
    arguments: &'static [&'static str],
}

pub(super) const EFFECT_MARK: &str = "~effect/Effect";
pub(super) const LAYER_MARK: &str = "~effect/Layer";

static EFFECT: Marked = Marked {
    property: EFFECT_MARK,
    old_property: "EffectTypeId",
    arguments: &["_A", "_E", "_R"],
};
static STREAM: Marked = Marked {
    property: "~effect/Stream",
    ..EFFECT
};
static LAYER: Marked = Marked {
    property: LAYER_MARK,
    old_property: "LayerTypeId",
    arguments: &[LAYER_OUTPUT, "_E", "_RIn"],
};
/// Only before version 4.
static SCHEMA: Marked = Marked {
    property: "",
    old_property: "",
    arguments: &["_A", "_I", "_R"],
};
static TAG: Marked = Marked {
    property: "",
    old_property: "TypeId",
    arguments: &["_Identifier", "_Service"],
};
/// Its function takes the type. All others give it.
const LAYER_OUTPUT: &str = "_ROut";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EffectKind {
    Effect,
    /// An `Effect` by its name too.
    StrictEffect,
    /// An effect that is something else, for example an `Exit`.
    EffectSubtype,
    Fiber,
    /// What `yield*` takes in a generator.
    Yieldable,
    HasEffectId,
    Stream,
    Layer,
    Schema,
    /// `Context.Service` of version 4.
    Service,
    /// `Context.Tag` of version 3.
    Tag,
    Scope,
    Pipeable,
    Promise,
    /// The global `Error`.
    Error,
    YieldableError,
}

/// `Effect<A, E, R>`
#[derive(Clone, Copy, Debug)]
pub struct Effect {
    pub a: TypeId,
    pub e: TypeId,
    pub r: TypeId,
}

/// `Layer<ROut, E, RIn>`
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub r_out: TypeId,
    pub e: TypeId,
    pub r_in: TypeId,
}

/// The type of a schema and its encoded type.
#[derive(Clone, Copy, Debug)]
pub struct SchemaTypes {
    pub a: TypeId,
    pub e: TypeId,
}

#[derive(Clone, Copy, Debug)]
pub struct Service {
    pub identifier: TypeId,
    pub shape: TypeId,
}

impl TypeParser<'_> {
    pub fn effect_type(&mut self, t: TypeId) -> Option<Effect> {
        self.effect_of_kind(t, EffectKind::Effect)
    }

    pub fn strict_effect_type(&mut self, t: TypeId) -> Option<Effect> {
        self.effect_of_kind(t, EffectKind::StrictEffect)
    }

    pub fn effect_yieldable_type(&mut self, t: TypeId) -> Option<Effect> {
        self.effect_of_kind(t, EffectKind::Yieldable)
    }

    pub fn stream_type(&mut self, t: TypeId) -> Option<Effect> {
        self.effect_of_kind(t, EffectKind::Stream)
    }

    fn effect_of_kind(&mut self, t: TypeId, kind: EffectKind) -> Option<Effect> {
        let [a, e, r] = self.type_of_kind(t, kind)?;
        Some(Effect { a, e, r })
    }

    pub fn layer_type(&mut self, t: TypeId) -> Option<Layer> {
        let [r_out, e, r_in] = self.type_of_kind(t, EffectKind::Layer)?;
        Some(Layer { r_out, e, r_in })
    }

    pub fn effect_schema_types(&mut self, t: TypeId) -> Option<SchemaTypes> {
        let [a, e, _] = self.type_of_kind(t, EffectKind::Schema)?;
        Some(SchemaTypes { a, e })
    }

    pub fn service_type(&mut self, t: TypeId) -> Option<Service> {
        let [identifier, shape, _] = self.type_of_kind(t, EffectKind::Service)?;
        Some(Service { identifier, shape })
    }

    pub fn context_tag(&mut self, t: TypeId) -> Option<Service> {
        let [identifier, shape, _] = self.type_of_kind(t, EffectKind::Tag)?;
        Some(Service { identifier, shape })
    }

    pub fn is_effect_type(&mut self, t: TypeId) -> bool {
        self.is_of_kind(t, EffectKind::Effect)
    }

    pub fn strict_is_effect_type(&mut self, t: TypeId) -> bool {
        self.is_of_kind(t, EffectKind::StrictEffect)
    }

    pub fn is_scope_type(&mut self, t: TypeId) -> bool {
        self.is_of_kind(t, EffectKind::Scope)
    }

    pub fn is_pipeable_type(&mut self, t: TypeId) -> bool {
        self.is_of_kind(t, EffectKind::Pipeable)
    }

    pub fn is_of_kind(&mut self, t: TypeId, kind: EffectKind) -> bool {
        self.type_of_kind(t, kind).is_some()
    }

    /// The type arguments of `t` when it is a type of this kind.
    pub fn type_of_kind(&mut self, t: TypeId, kind: EffectKind) -> Option<[TypeId; 3]> {
        if t.is_nil() {
            return None;
        }
        let parsed = self.kept_some(LinkKey::new(Topic::Parsed, t, kind as u32), &mut |tp| {
            let types = tp.parse_type(t, kind)?;
            Some(List::<TypeId>::new(&tp.checker.heap, &types))
        })?;
        Some([parsed[0], parsed[1], parsed[2]])
    }

    fn parse_type(&mut self, t: TypeId, kind: EffectKind) -> Option<[TypeId; 3]> {
        let is_kind = match kind {
            EffectKind::Effect => return self.marked_type(t, &EFFECT),
            EffectKind::Layer => return self.marked_type(t, &LAYER),
            EffectKind::Stream if self.is_v4() => return self.marked_type(t, &STREAM),
            EffectKind::Stream => return self.type_of_kind(t, EffectKind::Effect),
            EffectKind::Yieldable => return self.yieldable_type(t),
            EffectKind::StrictEffect
            | EffectKind::EffectSubtype
            | EffectKind::Fiber
            | EffectKind::HasEffectId => {
                let is_kind = match kind {
                    EffectKind::StrictEffect => {
                        let symbol = t.symbol();
                        symbol.is_some() && symbol.name() == EFFECT_NAME
                    }
                    EffectKind::EffectSubtype => self.has(t, "_tag") || self.has(t, "get"),
                    EffectKind::Fiber => self.has(t, "await") && self.has(t, "poll"),
                    _ if self.is_v4() => {
                        let id = self.get_type_of_property_by_name(t, EFFECT.property);
                        return id.is_some().then_some([id; 3]);
                    }
                    _ => true,
                };
                return is_kind
                    .then(|| self.type_of_kind(t, EffectKind::Effect))
                    .flatten();
            }
            EffectKind::Schema if self.is_v4() => {
                let names = ["~effect/Schema/Schema", "Type", "Encoded"];
                let [_, a, e] = self.types_of_properties(t, names)?;
                return Some([a, e, TypeId::NIL]);
            }
            EffectKind::Schema => {
                let is_schema = self.has(t, "ast");
                return is_schema.then(|| self.marked_type(t, &SCHEMA)).flatten();
            }
            EffectKind::Service => {
                if !self.is_v4() || !self.is_pipeable_type(t) {
                    return None;
                }
                let names = ["~effect/Context/Service", "Identifier", "Service"];
                let [_, identifier, shape] = self.types_of_properties(t, names)?;
                return Some([identifier, shape, TypeId::NIL]);
            }
            EffectKind::Tag => {
                let is_tag = self.detect_effect_version() == EffectMajorVersion::V3
                    && self.is_pipeable_type(t);
                return is_tag.then(|| self.marked_type(t, &TAG)).flatten();
            }
            EffectKind::Scope if self.is_v4() => self
                .get_type_of_property_by_name(t, "~effect/Scope")
                .is_some(),
            EffectKind::Scope => {
                self.is_pipeable_type(t)
                    && self
                        .checker
                        .get_properties_of_type(t)
                        .iter()
                        .any(|&property| is_mark(property) && has_text(property, "ScopeTypeId"))
            }
            EffectKind::Pipeable => {
                let pipe = self.get_type_of_property_by_name(t, "pipe");
                self.is_callable(pipe)
            }
            EffectKind::Promise => {
                let checker = &mut *self.checker;
                let promise = checker.get_global_promise_type_checked();
                promise.is_some()
                    && promise != checker.empty_generic_type
                    && (checker.is_reference_to_type(t, promise) || t == promise)
            }
            EffectKind::Error => self.is_global_error(t),
            EffectKind::YieldableError => self.is_yieldable_error(t),
        };
        is_kind.then_some([t; 3])
    }

    pub(super) fn is_v4(&mut self) -> bool {
        self.detect_effect_version() == EffectMajorVersion::V4
    }

    pub(super) fn has(&mut self, t: TypeId, property: &str) -> bool {
        self.checker
            .get_property_of_type_exported(t, property)
            .is_some()
    }

    fn types_of_properties(&mut self, t: TypeId, names: [&str; 3]) -> Option<[TypeId; 3]> {
        let mut types = [TypeId::NIL; 3];
        for (i, name) in names.into_iter().enumerate() {
            types[i] = self.get_type_of_property_by_name(t, name);
            if types[i].is_nil() {
                return None;
            }
        }
        Some(types)
    }

    fn marked_type(&mut self, t: TypeId, marked: &Marked) -> Option<[TypeId; 3]> {
        if self.is_v4() {
            let mark = self.get_type_of_property_by_name(t, marked.property);
            return self.type_arguments_of_mark(mark, marked);
        }
        // The property with the name comes first.
        let properties = self.checker.get_properties_of_type(t);
        for has_name in [true, false] {
            for &property in &properties {
                if is_mark(property) && has_text(property, marked.old_property) == has_name {
                    let checker = &mut *self.checker;
                    let mark = checker.get_type_of_symbol_at_location(property, Node::NIL);
                    let found = self.type_arguments_of_mark(mark, marked);
                    if found.is_some() {
                        return found;
                    }
                }
            }
        }
        None
    }

    fn type_arguments_of_mark(&mut self, mark: TypeId, marked: &Marked) -> Option<[TypeId; 3]> {
        let mut types = [TypeId::NIL; 3];
        for (i, &name) in marked.arguments.iter().enumerate() {
            let function = self.get_type_of_property_by_name(mark, name);
            if function.is_nil() {
                return None;
            }
            let checker = &mut *self.checker;
            let signatures = checker.get_signatures_of_type(function, SignatureKind::CALL);
            let &[signature] = &*signatures else {
                return None;
            };
            if !signature.type_parameters().is_empty() {
                return None;
            }
            types[i] = if name == LAYER_OUTPUT {
                checker.get_type_of_symbol_exported(*signature.parameters().first()?)
            } else {
                checker.get_return_type_of_signature_exported(signature)
            };
            if types[i].is_nil() {
                return None;
            }
        }
        Some(types)
    }

    // Go: typeparser/effect_yieldable_type.go
    fn yieldable_type(&mut self, t: TypeId) -> Option<[TypeId; 3]> {
        let effect = self.type_of_kind(t, EffectKind::Effect);
        if effect.is_some() || !self.is_v4() {
            return effect;
        }
        let as_effect = self.get_type_of_property_by_name(t, "asEffect");
        if as_effect.is_nil() {
            return None;
        }
        let kind = SignatureKind::CALL;
        let signatures = self.checker.get_signatures_of_type(as_effect, kind);
        signatures.iter().find_map(|&signature| {
            let t = self
                .checker
                .get_return_type_of_signature_exported(signature);
            self.type_of_kind(t, EffectKind::Effect)
        })
    }

    // Go: typeparser/global_error.go IsGlobalErrorType
    fn is_global_error(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::ANY | TypeFlags::UNKNOWN) {
            return false;
        }
        let checker = &mut *self.checker;
        let error = checker.resolve_name_exported("Error", Node::NIL, SymbolFlags::TYPE, false);
        if error.is_nil() {
            return false;
        }
        let error = checker.get_declared_type_of_symbol_exported(error);
        error.is_some()
            && checker.is_type_assignable_to(t, error)
            && checker.is_type_assignable_to(error, t)
    }

    // Go: typeparser/yieldable_error.go IsYieldableErrorType
    fn is_yieldable_error(&mut self, t: TypeId) -> bool {
        if t.flags().intersects(TypeFlags::NEVER | TypeFlags::ANY) {
            return false;
        }
        let program = self.program;
        program.source_files().any(|file| {
            if !self.is_source_file_in_package(file.root, "effect") {
                return false;
            }
            let checker = &mut *self.checker;
            let module = checker.get_symbol_of_declaration(file.root);
            if module.is_nil() {
                return false;
            }
            let mut export =
                |name| checker.try_get_member_in_module_exports_and_properties(name, module);
            let error = export("YieldableError");
            if error.is_nil() || export("Cause").is_nil() {
                return false;
            }
            let error = self.resolve_aliased_symbol(error);
            if error.is_nil() {
                return false;
            }
            let error = self.checker.get_declared_type_of_symbol_exported(error);
            error.is_some() && self.checker.is_type_assignable_to(t, error)
        })
    }
}

/// The property can be the mark of a type of Effect.
fn is_mark(property: SymbolId) -> bool {
    let flags = property.flags();
    flags.intersects(SymbolFlags::PROPERTY)
        && !flags.intersects(SymbolFlags::OPTIONAL)
        && property.value_declaration().is_some()
}

fn has_text(property: SymbolId, text: &str) -> bool {
    property.name().as_str().contains(text)
}

pub const EFFECT_NAME: Known = Known::new("Effect");
