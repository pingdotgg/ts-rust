//! Port of the files `internal/typeparser/extends_*.go`: the classes that extend
//! what a function of Effect makes.

use crate::effect::typeparser::{
    CONTEXT, DATA, EFFECT, EffectMajorVersion, ExportMember, MODEL, Module, NodeAt, SCHEMA,
    SQL_MODEL, TypeParser, same_symbol_reference,
};
use crate::prelude::*;

/// A function that makes the parent of a class, and where the parts of the
/// class are in `class A extends make<..>(..)<..>(..)`.
pub struct ClassMaker {
    module: &'static Module,
    member: ExportMember,
    /// Not in version 4.
    is_old: bool,
    /// 2, or 1 for `class A extends make(..)`, or 0 for `class A extends made`.
    calls: u8,
    /// The type argument for the class, which is there with 2 calls.
    self_type: Call,
    /// How many type arguments that call can have.
    max_types: usize,
    /// The text that identifies the class.
    key: Call,
    /// The argument of the last call that has the fields or the options.
    options: usize,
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
        calls: 2,
        self_type,
        max_types: usize::MAX,
        key,
        options: 1,
    }
}

/// A maker of the Data module, where the fields are a type argument of the
/// parent.
const fn data(member: &'static str, calls: u8) -> ClassMaker {
    ClassMaker {
        calls,
        ..maker(&DATA, member, First, First)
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
pub static SCHEMA_CLASS: ClassMaker = ClassMaker {
    options: 0,
    ..maker(&SCHEMA, "Class", First, First)
};
pub static SCHEMA_REQUEST_CLASS: ClassMaker = ClassMaker {
    options: 0,
    ..maker(&SCHEMA, "RequestClass", First, First)
};
pub static SCHEMA_ERROR: ClassMaker = ClassMaker {
    options: 0,
    ..maker(&SCHEMA, "Error", First, First)
};
/// `Schema.TaggedClass<A>("A")("tag", fields)`
pub static SCHEMA_TAGGED_CLASS: ClassMaker = maker(&SCHEMA, "TaggedClass", First, First);
pub static SCHEMA_TAGGED_ERROR: ClassMaker = maker(&SCHEMA, "TaggedError", First, First);
pub static SCHEMA_TAGGED_REQUEST: ClassMaker = maker(&SCHEMA, "TaggedRequest", First, First);
/// `Schema.Opaque<A>()(schema)` or `Schema.Opaque<A, Brand>()(schema)`
pub static SCHEMA_OPAQUE: ClassMaker = ClassMaker {
    max_types: 2,
    ..maker(&SCHEMA, "Opaque", First, First)
};
pub static SQL_MODEL_CLASS: ClassMaker = maker(&SQL_MODEL, "Class", First, First);
pub static MODEL_CLASS: ClassMaker = maker(&MODEL, "Class", First, First);
/// `Data.TaggedError("A")<Fields>`
pub static DATA_TAGGED_ERROR: ClassMaker = data("TaggedError", 1);
pub static DATA_TAGGED_CLASS: ClassMaker = data("TaggedClass", 1);
/// `Data.Error<Fields>`
pub static DATA_ERROR: ClassMaker = data("Error", 0);

/// The parts of the class. Nil ones are not there.
#[derive(Clone, Copy, Debug)]
pub struct ClassParent {
    pub self_type: Node,
    pub key: Node,
    /// The first argument of the last call, when it is a text.
    pub tag: Node,
    /// The argument with the fields of a Schema class or the options of a service.
    pub options: Node,
    /// The type of the fields of a Data class.
    pub fields_type: Node,
    /// `Data.TaggedError("A")`: all of the parent but its type arguments.
    pub made: Node,
}

impl TypeParser<'_> {
    /// The parent of the class when `maker` makes it. The class can be one
    /// without a name.
    pub fn class_parent(&mut self, class: Node, maker: &ClassMaker) -> Option<ClassParent> {
        get_extends_heritage_clause_elements(class)
            .into_iter()
            .find_map(|parent| self.made_parent(parent, maker))
    }

    fn made_parent(&mut self, parent: Node, maker: &ClassMaker) -> Option<ClassParent> {
        let last = parent.expression();
        let first = if maker.calls == 2 {
            last.expression()
        } else {
            last
        };
        let mut callee = first;
        if maker.calls > 0 {
            if first.kind() != SyntaxKind::CallExpression
                || last.kind() != SyntaxKind::CallExpression
            {
                return None;
            }
            callee = first.expression();
        }
        let call = |which| if which == First { first } else { last };
        let mut self_type = Node::NIL;
        if maker.calls == 2 {
            let types = call(maker.self_type).type_arguments();
            self_type = types.at(0);
            if self_type.is_nil() || types.len() > maker.max_types {
                return None;
            }
        }
        if maker.is_old && self.supported_effect_version() == EffectMajorVersion::V4 {
            return None;
        }
        if !self.is_api(callee, maker.module, &maker.member)
            || maker.calls == 0 && !self.is_value_in_scope(callee)
        {
            return None;
        }
        Some(ClassParent {
            self_type,
            key: first_text(call(maker.key)),
            tag: first_text(last),
            options: last.arguments().at(maker.options),
            fields_type: parent.type_arguments().at(0),
            made: last,
        })
    }

    /// The checker can look up `Data` of `extends Data.Error` as a namespace and
    /// not see that a value with this name hides it.
    // Go: typeparser/extends_data_error.go ExtendsDataError
    fn is_value_in_scope(&mut self, callee: Node) -> bool {
        if !is_entity_name_expression(callee) {
            return true;
        }
        let root = get_first_identifier(callee);
        if root.kind() != SyntaxKind::Identifier {
            return true;
        }
        let value = self.checker.get_resolved_symbol_exported(root);
        let value = self.reference_symbol_from(root, value);
        let known = self.reference_symbol_at_node(root);
        same_symbol_reference(self.checker, value, known)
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
