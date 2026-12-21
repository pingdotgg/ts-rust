//! Port of the files `internal/typeparser/extends_*.go`: the classes that extend
//! what a function of Effect makes.

use crate::effect::typeparser::{
    CONTEXT, DATA, EFFECT, EffectMajorVersion, ExportMember, MODEL, Module, NodeAt, SCHEMA,
    SQL_MODEL, TypeParser,
};
use crate::prelude::*;

/// A function that makes the parent of a class, and where the parts of the
/// class are in `class A extends make<..>(..)<..>(..)`.
pub struct ClassMaker {
    module: &'static Module,
    member: ExportMember,
    /// Not in version 4.
    is_old: bool,
    /// The type argument for the class. None: there is none.
    self_type: Option<Call>,
    /// It is the only type argument.
    only_self: bool,
    /// The text that identifies the class.
    key: Call,
}

/// Which one of two calls after another.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    First,
    Second,
}
use Call::{First, Second};

const fn maker(
    module: &'static Module,
    member: &'static str,
    self_type: Call,
    key: Call,
) -> ClassMaker {
    ClassMaker {
        module,
        member: ExportMember::new(member),
        is_old: false,
        self_type: Some(self_type),
        only_self: false,
        key,
    }
}

/// `Effect.Service<A>()("A", options)`, only before version 4.
pub static EFFECT_SERVICE: ClassMaker = ClassMaker {
    is_old: true,
    ..maker(&EFFECT, "Service", First, Second)
};
/// `Context.Service<A>()("A")`
pub static CONTEXT_SERVICE: ClassMaker = maker(&CONTEXT, "Service", First, Second);
/// `Context.Tag("A")<A, Shape>()`
pub static CONTEXT_TAG: ClassMaker = maker(&CONTEXT, "Tag", Second, First);
pub static EFFECT_TAG: ClassMaker = maker(&EFFECT, "Tag", Second, First);
/// `Schema.Class<A>("A")(fields)`
pub static SCHEMA_CLASS: ClassMaker = maker(&SCHEMA, "Class", First, First);
pub static SCHEMA_REQUEST_CLASS: ClassMaker = maker(&SCHEMA, "RequestClass", First, First);
/// `Schema.TaggedClass<A>("A")("tag", fields)`
pub static SCHEMA_TAGGED_CLASS: ClassMaker = maker(&SCHEMA, "TaggedClass", First, First);
pub static SCHEMA_TAGGED_ERROR: ClassMaker = maker(&SCHEMA, "TaggedError", First, First);
pub static SCHEMA_TAGGED_REQUEST: ClassMaker = maker(&SCHEMA, "TaggedRequest", First, First);
/// `Schema.Opaque<A>()(schema)`, but not `Schema.Opaque<A, Brand>()(schema)`
pub static SCHEMA_OPAQUE: ClassMaker = ClassMaker {
    only_self: true,
    ..maker(&SCHEMA, "Opaque", First, First)
};
pub static SQL_MODEL_CLASS: ClassMaker = maker(&SQL_MODEL, "Class", First, First);
pub static MODEL_CLASS: ClassMaker = maker(&MODEL, "Class", First, First);
/// `Data.TaggedError("A")`
pub static DATA_TAGGED_ERROR: ClassMaker = ClassMaker {
    self_type: None,
    ..maker(&DATA, "TaggedError", First, First)
};

/// The parts of the class. Nil ones are not there.
#[derive(Clone, Copy, Debug)]
pub struct ClassParent {
    pub self_type: Node,
    pub key: Node,
    /// The first argument of the last call, when it is a text.
    pub tag: Node,
    /// The second argument of the last call.
    pub options: Node,
}

impl TypeParser<'_> {
    /// The parent of the class when `maker` makes it.
    pub fn class_parent(&mut self, class: Node, maker: &ClassMaker) -> Option<ClassParent> {
        get_extends_heritage_clause_elements(class)
            .into_iter()
            .find_map(|parent| self.made_parent(parent.expression(), maker))
    }

    fn made_parent(&mut self, last: Node, maker: &ClassMaker) -> Option<ClassParent> {
        let first = if maker.self_type.is_some() {
            last.expression()
        } else {
            last
        };
        if first.kind() != SyntaxKind::CallExpression || last.kind() != SyntaxKind::CallExpression {
            return None;
        }
        let call = |which| if which == First { first } else { last };
        let mut self_type = Node::NIL;
        if let Some(which) = maker.self_type {
            let types = call(which).type_arguments();
            self_type = types.at(0);
            if self_type.is_nil() || maker.only_self && types.len() > 1 {
                return None;
            }
        }
        if maker.is_old && self.supported_effect_version() == EffectMajorVersion::V4 {
            return None;
        }
        let is_made = self.is_api(first.expression(), maker.module, &maker.member);
        is_made.then(|| ClassParent {
            self_type,
            key: first_text(call(maker.key)),
            tag: first_text(last),
            options: last.arguments().at(1),
        })
    }
}

/// The first argument when it is a text.
fn first_text(call: Node) -> Node {
    let argument = call.arguments().at(0);
    if is_string_literal(argument) {
        argument
    } else {
        Node::NIL
    }
}
