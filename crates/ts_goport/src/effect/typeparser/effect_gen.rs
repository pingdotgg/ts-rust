//! Port of Effect-TS/tsgo `internal/typeparser/effect_gen.go` and
//! `effect_fn.go` at `@effect/tsgo@0.51.1` (`47cb1ed7`): the calls
//! `Effect.gen(..)` and `Effect.fn(..)`.

use crate::effect::typeparser::*;
use crate::prelude::*;
use goport_cell::atom::Atom;
use goport_cell::heap_struct;

heap_struct! {
    /// Go `EffectGenCallResult`:
    /// `Effect.gen(options?, function*() { .. }, ...pipe_arguments)`.
    pub struct EffectGen: (16) {
        /// `Effect` in `Effect.gen`. Nil for a named import.
        effect_module, set_effect_module: Node = 0;
        options_node, set_options_node: Node = 4;
        generator_function, set_generator_function: Node = 8;
        pipe_arguments, set_pipe_arguments: List<Node> = 12;
    }

    /// Go `EffectFnCallResult`:
    /// `Effect.fn(trace?)(options?, function, ...pipe_arguments)`.
    pub struct EffectFn: (28) {
        effect_module, set_effect_module: Node = 0;
        function_node, set_function_node: Node = 4;
        trace_expression, set_trace_expression: Node = 8;
        pipe_arguments, set_pipe_arguments: List<Node> = 12;
        /// What each pipe argument returns.
        out_types, set_out_types: List<TypeId> = 16;
        /// What the function returns.
        subject_type, set_subject_type: TypeId = 20;
        /// `fn`, `fnUntraced` or `fnUntracedEager`.
        method, set_method: Atom = 24;
    }
}

impl EffectGen {
    pub fn body(self) -> Node {
        self.generator_function().body()
    }
}

impl EffectFn {
    // Go: typeparser/effect_fn.go EffectFnCallResult.GeneratorFunction
    pub fn generator_function(self) -> Node {
        if is_generator(self.function_node()) {
            return self.function_node();
        }
        Node::NIL
    }
}

fn is_generator(node: Node) -> bool {
    node.kind() == SyntaxKind::FunctionExpression && node.asterisk_token().is_some()
}

/// The place of the function in `(options?, function, ...pipe_arguments)`.
// Go: typeparser/effect_fn.go splitEffectFnArguments
fn place_of_function(arguments: &[Node]) -> Option<usize> {
    arguments.iter().position(|argument| {
        matches!(
            argument.kind(),
            SyntaxKind::ArrowFunction | SyntaxKind::FunctionExpression
        )
    })
}

impl TypeParser<'_> {
    // Go: typeparser/effect_gen.go EffectGenCall
    pub fn effect_gen_call(&mut self, node: Node) -> Option<EffectGen> {
        if node.kind() != SyntaxKind::CallExpression {
            return None;
        }
        // Only a call with a generator is worth an entry.
        let arguments = node.arguments();
        let place = place_of_function(&arguments)?;
        if !is_generator(arguments[place]) {
            return None;
        }
        self.kept_some(LinkKey::new(Topic::EffectGen, node, 0), &mut |tp| {
            let callee = node.expression();
            if !tp.is_effect_api(callee, member!("gen")) {
                return None;
            }
            let heap = &tp.checker.heap;
            let found = EffectGen::alloc(heap);
            found.set_effect_module(module_of(callee));
            if place > 0 {
                found.set_options_node(arguments[0]);
            }
            found.set_generator_function(arguments[place]);
            found.set_pipe_arguments(List::new(heap, &arguments[place + 1..]));
            Some(found)
        })
    }

    // Go: typeparser/effect_fn.go EffectFnCall
    pub fn effect_fn_call(&mut self, node: Node) -> Option<EffectFn> {
        if node.kind() != SyntaxKind::CallExpression {
            return None;
        }
        let arguments = node.arguments();
        let place = place_of_function(&arguments)?;
        self.kept_some(LinkKey::new(Topic::EffectFn, node, 0), &mut |tp| {
            let mut callee = node.expression();
            let mut trace = Node::NIL;
            if callee.kind() == SyntaxKind::CallExpression {
                trace = callee.arguments().at(0);
                callee = callee.expression();
            }
            let methods = [
                member!("fn"),
                member!("fnUntraced"),
                member!("fnUntracedEager"),
            ];
            let method = methods
                .into_iter()
                .find(|method| tp.is_effect_api(callee, method))?;
            if method.name != "fn" && trace.is_some() {
                return None;
            }
            let found = EffectFn::alloc(&tp.checker.heap);
            found.set_effect_module(module_of(callee));
            found.set_function_node(arguments[place]);
            found.set_trace_expression(trace);
            found.set_method(Atom::new(method.name));
            let first = place + 1;
            found.set_pipe_arguments(List::new(&tp.checker.heap, &arguments[first..]));
            found.set_subject_type(tp.effect_fn_return_type(node, first));
            let mut out_types = Grow::NIL;
            for i in first..arguments.len() {
                let step = tp
                    .checker
                    .get_contextual_type_for_argument_at_index_exported(node, i as i32);
                let out_type = tp.first_return_type(step);
                out_types = out_types.push(&tp.checker.heap, out_type);
            }
            found.set_out_types(out_types.list());
            Some(found)
        })
    }

    /// What the function in `call` returns: with pipe arguments, what the
    /// first one takes. It is the argument at `first`.
    // Go: typeparser/effect_fn.go buildEffectFnFunctionReturnType
    fn effect_fn_return_type(&mut self, call: Node, first: usize) -> TypeId {
        let step = call.arguments().at(first);
        if step.is_nil() {
            let t = self.get_type_at_location(call);
            return self.first_return_type(t);
        }
        let c = &mut *self.checker;
        let signature = c.get_resolved_signature_exported(call);
        let Some(&parameter) = signature.parameters().get(first) else {
            return TypeId::NIL;
        };
        let t = c.get_type_of_symbol_at_location(parameter, step);
        let signatures = c.get_signatures_of_type(t, SignatureKind::CALL);
        let taken = signatures.first().map(|s| s.parameters());
        match taken.unwrap_or_default().first() {
            Some(&taken) => c.get_type_of_symbol_at_location(taken, step),
            None => TypeId::NIL,
        }
    }
}
