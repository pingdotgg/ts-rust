//! Port of Effect-TS/tsgo `internal/typeparser/effect_context.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): is a node in the generator of an
//! `Effect.gen` or in the function of an `Effect.sync`?
//!
//! PERF: Go goes through the whole file and keeps flags for each node. Few nodes
//! are asked about, and all nodes in the body of one function have the same flags,
//! up to the next function in it. So the port goes from a node up to the function
//! around it, and keeps the flags of that function.

use crate::effect::typeparser::*;
use crate::prelude::*;

crate::flags_macros::go_flags!(EffectContextFlags, u8 {
    NONE = 0;
    /// In a generator, where `yield*` of an Effect is allowed.
    CAN_YIELD_EFFECT = 1 << 1;
    /// In the function that an Effect constructor takes.
    IN_EFFECT_CONSTRUCTOR_THUNK = 1 << 2;
    IN_EFFECT = (1 << 1) | (1 << 2);
});

/// The functions of Effect that take a function to run. The last two also take
/// an object with it in the property `try`.
static CONSTRUCTORS: [ExportMember; 6] = [
    ExportMember::new("sync"),
    ExportMember::new("promise"),
    ExportMember::new("callback"),
    ExportMember::new("suspend"),
    ExportMember::new("try"),
    ExportMember::new("tryPromise"),
];

impl TypeParser<'_> {
    // Go: typeparser/effect_context.go GetEffectContextFlags
    pub fn get_effect_context_flags(&mut self, node: Node) -> EffectContextFlags {
        let function = function_with_body_around(node);
        self.flags_of_function(function)
    }

    // Go: typeparser/effect_context.go GetEffectYieldGeneratorFunction
    /// The function of the closest `Effect.gen` or `Effect.fn`.
    pub fn get_effect_yield_generator_function(&mut self, node: Node) -> Node {
        let function = function_with_body_around(node);
        let flags = self.flags_of_function(function);
        if flags.intersects(EffectContextFlags::CAN_YIELD_EFFECT) {
            return function;
        }
        Node::NIL
    }

    /// The flags of the nodes in the body of `function`.
    // Go: typeparser/effect_context.go analyzeEffectContextForSourceFile
    fn flags_of_function(&mut self, function: Node) -> EffectContextFlags {
        if !matches!(
            function.kind(),
            SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
        ) {
            return EffectContextFlags::NONE;
        }
        let flags = self.kept(LinkKey::new(Topic::Context, function, 0), &mut |tp| {
            let mut flags = EffectContextFlags::NONE;
            if tp.is_effect_generator(function) {
                flags |= EffectContextFlags::CAN_YIELD_EFFECT;
            }
            if tp.is_effect_thunk(function) {
                flags |= EffectContextFlags::IN_EFFECT_CONSTRUCTOR_THUNK;
            }
            flags.0.into()
        });
        EffectContextFlags(flags as u8)
    }

    /// `function` is the generator in the call of an `Effect.gen` or an `Effect.fn`.
    fn is_effect_generator(&mut self, function: Node) -> bool {
        let call = function.parent();
        if function.asterisk_token().is_nil() || call.kind() != SyntaxKind::CallExpression {
            return false;
        }
        let generator = match self.effect_gen_call(call) {
            Some(call) => call.generator_function(),
            None => self
                .effect_fn_call(call)
                .map_or(Node::NIL, EffectFn::generator_function),
        };
        generator == function
    }

    /// `function` is `f` in `Effect.sync(f)`, or in `Effect.try({ try: f })`.
    fn is_effect_thunk(&mut self, function: Node) -> bool {
        let value = wrapped(function);
        let parent = value.parent();
        if parent.kind() == SyntaxKind::PropertyAssignment {
            let object = parent.parent();
            return parent.initializer() == value
                && object.kind() == SyntaxKind::ObjectLiteralExpression
                && parent.name().text() == "try"
                && self.is_taken_by(wrapped(object), &CONSTRUCTORS[4..]);
        }
        self.is_taken_by(value, &CONSTRUCTORS)
    }

    /// `value` is the first argument of a call of one of these.
    fn is_taken_by(&mut self, value: Node, constructors: &[ExportMember]) -> bool {
        let call = value.parent();
        call.kind() == SyntaxKind::CallExpression
            && call.arguments().at(0) == value
            && self.is_one_of_effect(call.expression(), constructors)
    }
}

/// The closest function that has `node` in its body. Nil when another part of a
/// function, for example a parameter, is closer.
fn function_with_body_around(mut node: Node) -> Node {
    loop {
        let parent = node.parent();
        if parent.is_nil() {
            return Node::NIL;
        }
        if is_function_like(parent) {
            return if parent.body() == node {
                parent
            } else {
                Node::NIL
            };
        }
        node = parent;
    }
}

/// `node`, or the outermost expression that is only `node` in parentheses, with
/// `as`, `satisfies` or `!`.
fn wrapped(mut node: Node) -> Node {
    while matches!(
        node.parent().kind(),
        SyntaxKind::ParenthesizedExpression
            | SyntaxKind::SatisfiesExpression
            | SyntaxKind::AsExpression
            | SyntaxKind::NonNullExpression
            | SyntaxKind::TypeAssertionExpression
    ) {
        node = node.parent();
    }
    node
}
