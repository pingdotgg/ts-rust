//! Port of Effect-TS/tsgo `internal/typeparser/effect_gen.go`.

use crate::effect::typeparser::*;
use crate::prelude::*;

/// EffectGenCallResult represents a parsed Effect.gen(...) call.
// Go: typeparser/effect_gen.go EffectGenCallResult
#[derive(Clone, Copy)]
pub struct EffectGenCallResult {
    pub call: Node,
    /// Namespace receiver for Effect.gen; nil for named imports and local aliases.
    pub effect_module: Node,
    pub options_node: Node,
    pub generator_function: Node,
    pub body: Node,
    pub pipe_arguments: List<Node>,
}

impl TypeParser<'_> {
    /// EffectGenCall parses a node as Effect.gen(<generator>).
    /// Returns nil when the node is not an Effect.gen call.
    // Go: typeparser/effect_gen.go EffectGenCall
    pub fn effect_gen_call(&mut self, node: Node) -> Option<EffectGenCallResult> {
        if node.is_nil() || node.kind() != SyntaxKind::CallExpression {
            return None;
        }

        cached!(self, effect_gen_call, node, 'compute: {
            if node.argument_list().is_nil() || node.arguments().is_empty() {
                break 'compute None;
            }

            let arguments = node.arguments();
            let (options_node, body_arg, trailing_count) = split_effect_fn_arguments(&arguments);
            if !is_generator_function_node(body_arg) {
                break 'compute None;
            }

            let expr = node.expression();
            if expr.is_nil() || !self.is_node_reference_to_effect_module_api(expr, member!("gen")) {
                break 'compute None;
            }

            let mut effect_module = Node::NIL;
            if expr.kind() == SyntaxKind::PropertyAccessExpression {
                effect_module = expr.expression();
            }

            Some(EffectGenCallResult {
                call: node,
                effect_module,
                options_node,
                generator_function: body_arg,
                body: body_arg.body(),
                pipe_arguments: List::new(
                    &self.checker.heap,
                    &arguments[arguments.len() - trailing_count..],
                ),
            })
        })
    }
}
