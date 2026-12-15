//! Port of Effect-TS/tsgo `internal/typeparser/effect_context.go` at
//! `@effect/tsgo@0.51.1` (`47cb1ed7`): is a node in the generator of an
//! `Effect.gen` or in the function of an `Effect.sync`?

use crate::effect::typeparser::*;
use crate::prelude::*;

crate::flags_macros::go_flags!(EffectContextFlags, u8 {
    NONE = 0;
    /// In a generator, where `yield*` of an Effect is allowed.
    CAN_YIELD_EFFECT = 1 << 1;
    /// In the function that an Effect constructor takes.
    IN_EFFECT_CONSTRUCTOR_THUNK = 1 << 2;
    /// The next function is the one of an Effect constructor.
    PENDING_NEXT_FUNCTION_IS_EFFECT_THUNK = 1 << 3;
    /// The property `try` of the next object has that function.
    PENDING_NEXT_OBJECT_TRY_PROPERTY_IS_EFFECT_THUNK = 1 << 4;
    IN_EFFECT = (1 << 1) | (1 << 2);
    PENDING = (1 << 3) | (1 << 4);
    ALL = (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4);
});

/// What is known about a node. A node has the flags of its parent without
/// `off` and with `on`, which a node above it sets.
#[derive(Clone, Copy, Default)]
pub(super) struct EffectContext {
    flags: EffectContextFlags,
    on: EffectContextFlags,
    off: EffectContextFlags,
    /// The function of the closest `Effect.gen` or `Effect.fn`.
    generator: Node,
}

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
        self.effect_context_of(node).flags & EffectContextFlags::IN_EFFECT
    }

    // Go: typeparser/effect_context.go GetEffectYieldGeneratorFunction
    pub fn get_effect_yield_generator_function(&mut self, node: Node) -> Node {
        self.effect_context_of(node).generator
    }

    /// The context of the closest node of the file, for a node that is not in
    /// the tree.
    fn effect_context_of(&mut self, mut node: Node) -> EffectContext {
        if !self.links().effect_context.has(node) {
            let file = get_source_file_of_node(node);
            if file.is_some() && !self.links().effect_context.has(file) {
                for &node in self.node_order(file).nodes() {
                    self.find_effect_context(node);
                }
            }
        }
        while node.is_some() {
            if let Some(&context) = self.links().effect_context.try_get(node) {
                return context;
            }
            node = node.parent();
        }
        EffectContext::default()
    }

    /// Finds the context of `node`, after the one of its parent, and what it
    /// changes for the nodes in it.
    // Go: typeparser/effect_context.go analyzeEffectContextForSourceFile
    fn find_effect_context(&mut self, node: Node) {
        type Flags = EffectContextFlags;
        let contexts = &mut self.links().effect_context;
        let mut above = EffectContext::default();
        if node.parent().is_some() {
            above = *contexts.get(node.parent());
        }
        let context = contexts.get(node);
        let flags = above.flags.without(context.off) | context.on;
        context.flags = flags;
        if context.generator.is_nil() {
            context.generator = above.generator;
        }
        if !flags.intersects(Flags::CAN_YIELD_EFFECT) {
            context.generator = Node::NIL;
        }

        let is_wrapper = matches!(
            node.kind(),
            SyntaxKind::ParenthesizedExpression
                | SyntaxKind::SatisfiesExpression
                | SyntaxKind::AsExpression
                | SyntaxKind::NonNullExpression
                | SyntaxKind::TypeAssertionExpression
        );
        let off = if is_function_like(node) {
            Flags::ALL
        } else if is_wrapper {
            Flags::NONE
        } else {
            flags & Flags::PENDING
        };
        if off != Flags::NONE {
            let off = off | Flags::PENDING;
            node.for_each_child(|child| {
                contexts.get(child).off |= off;
                false
            });
        }
        let mut turn_on = |node: Node, on: Flags| {
            if node.is_some() {
                contexts.get(node).on |= on;
            }
        };
        if flags.intersects(Flags::PENDING_NEXT_FUNCTION_IS_EFFECT_THUNK)
            && matches!(
                node.kind(),
                SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
            )
        {
            turn_on(node.body(), Flags::IN_EFFECT_CONSTRUCTOR_THUNK);
        } else if flags.intersects(Flags::PENDING_NEXT_OBJECT_TRY_PROPERTY_IS_EFFECT_THUNK)
            && node.kind() == SyntaxKind::ObjectLiteralExpression
        {
            for property in node.properties().iter() {
                if property.kind() == SyntaxKind::PropertyAssignment
                    && property.name().text() == "try"
                {
                    turn_on(
                        property.initializer(),
                        Flags::PENDING_NEXT_FUNCTION_IS_EFFECT_THUNK,
                    );
                }
            }
        }
        if node.kind() != SyntaxKind::CallExpression {
            return;
        }

        let generator = match self.effect_gen_call(node) {
            Some(call) => call.generator_function(),
            None => self
                .effect_fn_call(node)
                .map_or(Node::NIL, EffectFn::generator_function),
        };
        if generator.body().is_some() {
            let body = self.links().effect_context.get(generator.body());
            body.on |= Flags::CAN_YIELD_EFFECT;
            body.generator = generator;
        }
        let argument = node.arguments().at(0);
        if argument.is_nil() {
            return;
        }
        let place = CONSTRUCTORS
            .iter()
            .position(|member| self.is_effect_api(node.expression(), member));
        self.links().effect_context.get(argument).on |= match place {
            None => Flags::NONE,
            Some(0..4) => Flags::PENDING_NEXT_FUNCTION_IS_EFFECT_THUNK,
            Some(_) => Flags::PENDING,
        };
    }
}
