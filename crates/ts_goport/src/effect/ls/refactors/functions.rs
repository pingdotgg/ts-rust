//! Port of Effect-TS/tsgo `internal/refactors/function_to_arrow.go` and
//! `effect_gen_to_fn.go`, and what the refactors of functions share.

use crate::effect::ls::prelude::*;

/// `function name(..) { .. }` becomes `const name = (..) => ..`.
pub static FUNCTION_TO_ARROW: Refactor = Refactor {
    kind: "functionToArrow",
    run: |ctx| {
        let kinds = [
            SyntaxKind::FunctionDeclaration,
            SyntaxKind::MethodDeclaration,
        ];
        let function = ctx.enclosing().find(|&node| {
            kinds.contains(&node.kind())
                && get_function_like_body(node).is_some()
                && !get_combined_modifier_flags(node).intersects(ModifierFlags::ASYNC)
                && node.name().is_some()
                && (ctx.is_on(node.name()) || ctx.span.pos() == node.name().end())
        });
        let Some(function) = function else {
            return;
        };
        ctx.action("Convert to arrow", &mut |tracker| {
            let f = tracker.node_factory();
            let skipped = [SyntaxKind::ExportKeyword, SyntaxKind::DefaultKeyword];
            let arrow = f.new_arrow_function(
                modifiers(f, function.modifiers(), &skipped),
                clone_list(f, function.type_parameter_list()),
                clone_list(f, function.parameter_list()),
                Node::NIL,
                Node::NIL,
                f.new_token(SyntaxKind::EqualsGreaterThanToken),
                f.deep_clone_node(returned_expression(get_function_like_body(function))),
            );
            tracker.replace_by_new(function, declare(f, function, arrow, &[]));
        });
    },
};

/// `(..) => Effect.gen(function*() { .. })` becomes
/// `Effect.fn("name")(function*(..) { .. })`.
pub static EFFECT_GEN_TO_FN: Refactor = Refactor {
    kind: "effectGenToFn",
    run: |ctx| {
        let kinds = [
            SyntaxKind::ArrowFunction,
            SyntaxKind::FunctionDeclaration,
            SyntaxKind::MethodDeclaration,
            SyntaxKind::FunctionExpression,
        ];
        let function = ctx.enclosing().find(|node| {
            let is_generator =
                node.kind() == SyntaxKind::FunctionExpression && node.asterisk_token().is_some();
            kinds.contains(&node.kind()) && !is_generator
        });
        let Some(function) = function else {
            return;
        };
        let mut subject = returned_expression(get_function_like_body(function));
        let mut steps: Vec<Node> = Vec::new();
        while let Some(pipe) = ctx.tp.parse_pipe_call(subject) {
            steps.splice(..0, pipe.args);
            subject = pipe.subject;
        }
        let Some(generator) = ctx.tp.effect_gen_call(subject) else {
            return;
        };
        let name = get_function_like_name(function);
        let description = if name.is_empty() {
            "Convert to Effect.fn".to_string()
        } else {
            format!("Convert to Effect.fn(\"{name}\")")
        };
        ctx.action(&description, &mut |tracker| {
            replace_with_effect_fn(tracker, function, generator, &steps);
        });
    },
};

fn replace_with_effect_fn(
    tracker: &mut Tracker,
    function: Node,
    generator: EffectGenCallResult,
    steps: &[Node],
) {
    if generator.body.is_nil() {
        return;
    }
    let f = tracker.node_factory();
    let body = f.deep_clone_node(generator.body);
    let module = f.deep_clone_node(generator.effect_module);
    let value = effect_fn(f, module, function, body, steps);
    let new = declare(f, function, value, &[]);
    replace_function(tracker, function, new);
}

/// `Effect.fn("name")(function*(..) { .. }, steps)`
pub fn effect_fn(
    f: &NodeFactory,
    module: Node,
    function: Node,
    body: Node,
    steps: &[Node],
) -> Node {
    let mut parameters = clone_list(f, function.parameter_list());
    if parameters.is_nil() {
        parameters = f.new_node_list(&[]);
    }
    let type_parameters = clone_list(f, function.type_parameter_list());
    let mut arguments = vec![generator(f, type_parameters, parameters, body)];
    arguments.extend(steps.iter().map(|&step| f.deep_clone_node(step)));
    let mut callee = access(f, module, "fn");
    let name = get_function_like_name(function);
    if !name.is_empty() {
        callee = call(f, callee, &[f.new_string_literal(name, TokenFlags::NONE)]);
    }
    call(f, callee, &arguments)
}

/// `function*<..>(..) { .. }`
pub fn generator(
    f: &NodeFactory,
    type_parameters: NodeList,
    parameters: NodeList,
    body: Node,
) -> Node {
    f.new_function_expression(
        ModifierList::NIL,
        f.new_token(SyntaxKind::AsteriskToken),
        Node::NIL,
        type_parameters,
        parameters,
        Node::NIL,
        Node::NIL,
        if body.kind() == SyntaxKind::Block {
            body
        } else {
            return_block(f, body)
        },
    )
}

/// `{ return value }`
pub fn return_block(f: &NodeFactory, value: Node) -> Node {
    f.new_block(f.new_node_list(&[f.new_return_statement(value)]), true)
}

/// What a block returns that has nothing but a `return`, else the block.
fn returned_expression(body: Node) -> Node {
    let returned = match *body.statements() {
        [only] if only.kind() == SyntaxKind::ReturnStatement => only.expression(),
        _ => Node::NIL,
    };
    if body.kind() == SyntaxKind::Block && returned.is_some() {
        returned
    } else {
        body
    }
}

/// `const name = value` for a function declaration, a property for a method and
/// `value` for the other functions.
pub fn declare(f: &NodeFactory, function: Node, value: Node, skipped: &[SyntaxKind]) -> Node {
    let is_method = function.kind() == SyntaxKind::MethodDeclaration;
    let is_declaration =
        function.kind() == SyntaxKind::FunctionDeclaration && function.name().is_some();
    if !is_method && !is_declaration {
        return value;
    }
    let modifiers = modifiers(f, function.modifiers(), skipped);
    let name = f.deep_clone_node(function.name());
    if is_method {
        return f.new_property_declaration(modifiers, name, Node::NIL, Node::NIL, value);
    }
    let variable = f.new_variable_declaration(name, Node::NIL, Node::NIL, value);
    let variables = f.new_node_list(&[variable]);
    let variables = f.new_variable_declaration_list(variables, NodeFlags::CONST);
    f.new_variable_statement(modifiers, variables)
}

/// New modifiers of the same kinds.
pub fn modifiers(f: &NodeFactory, old: ModifierList, skipped: &[SyntaxKind]) -> ModifierList {
    if old.is_nil() {
        return ModifierList::NIL;
    }
    let kinds = old.nodes().into_iter().map(|modifier| modifier.kind());
    let new = kinds
        .filter(|kind| !skipped.contains(kind))
        .map(|kind| f.new_modifier(kind));
    let new: Vec<Node> = new.collect();
    if new.is_empty() {
        ModifierList::NIL
    } else {
        f.new_modifier_list(&new)
    }
}

/// Go `cloneNodeList` (in its `refactor` package).
pub fn clone_list(f: &NodeFactory, list: NodeList) -> NodeList {
    if list.is_nil() {
        return NodeList::NIL;
    }
    let nodes = list.nodes().into_iter().map(|node| f.deep_clone_node(node));
    f.new_node_list(&nodes.collect::<Vec<_>>())
}

/// Puts `new` in the place of a function. The value of a variable is replaced
/// with its statement.
pub fn replace_function(tracker: &mut Tracker, function: Node, new: Node) {
    set_parent_in_children(new);
    match function.kind() {
        SyntaxKind::FunctionDeclaration | SyntaxKind::MethodDeclaration => {
            tracker.replace(function, new);
        }
        _ => replace_expression_via_statement(tracker, function, new),
    }
}

// Go: refactors/async_await_to_gen.go replaceExpressionViaStatement
/// Replaces an expression. When it is in a variable statement, the statement is
/// replaced, with the expression as the value of its variable.
pub fn replace_expression_via_statement(tracker: &mut Tracker, old: Node, new: Node) {
    let variable = find_ancestor_kind(old.parent(), SyntaxKind::VariableDeclaration);
    let statement = find_ancestor_kind(variable.parent(), SyntaxKind::VariableStatement);
    if statement.is_nil() {
        tracker.replace(old, new);
        return;
    }
    let f = tracker.node_factory();
    let variables = variable.parent();
    if variables.kind() != SyntaxKind::VariableDeclarationList {
        // Go casts the parent.
        go_node_as_panic(variables, "VariableDeclarationList");
    }
    let clone = |node: Node| {
        if node.is_nil() {
            node
        } else {
            f.deep_clone_node(node)
        }
    };
    let (name, t) = (clone(variable.name()), clone(variable.type_()));
    let new = f.new_variable_declaration(name, Node::NIL, t, new);
    let flags = variables.flags() & NodeFlags::BLOCK_SCOPED;
    let new = f.new_variable_declaration_list(f.new_node_list(&[new]), flags);
    let new = f.new_variable_statement(modifiers(f, statement.modifiers(), &[]), new);
    tracker.replace_by_new(statement, new);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
    use crate::ls::{change, lsconv, lsutil};
    use crate::lsp::lsproto;

    /// The Go panic text of the effectGenToFn edit on the function around the
    /// first `gen(` of `text`, a named import of gen.
    fn named_gen_panic(text: &'static str) -> Option<String> {
        let opts = SourceFileParseOptions {
            file_name: "/gen.ts".to_string(),
            ..Default::default()
        };
        let sf = parse_source_file(&opts, text, ScriptKind::TS).root;
        let pos = text.find("gen(").expect("a gen call") as i32;
        let call = astnav::get_token_at_position(sf, pos).parent();
        assert_eq!(call.kind(), SyntaxKind::CallExpression);
        let generator_function = call.arguments().at(0);
        let parsed = EffectGenParsed {
            func_node: call.parent(),
            // typeparser EffectGenCall gives no module for a named import.
            gen_call: EffectGenCallResult {
                call,
                effect_module: Node::NIL,
                options_node: Node::NIL,
                generator_function,
                body: generator_function.body(),
                pipe_arguments: Vec::new(),
            },
            pipe_args: Vec::new(),
        };
        let fn_name = get_function_like_name(parsed.func_node);
        let mut tracker = Tracker::new(change::new_tracker(
            &crate::gostd::context::background(),
            &crate::options::CompilerOptions::default(),
            lsutil::FormatCodeSettings::default(),
            lsconv::new_converters(lsproto::PositionEncodingKind::UTF16, |_| None),
        ));
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            replace_with_effect_fn(&mut tracker, sf, &parsed, &fn_name);
        }))
        .expect_err("Go panics");
        payload
            .downcast_ref::<crate::core::GoPanic>()
            .map(|p| p.message.clone())
    }

    // Go builds `<nil>.fn` for a named gen import with no panic
    // (effect_gen_to_fn.go:216). The nil dereference comes when ReplaceNode
    // prints the new node. In a catch clause variable,
    // replaceExpressionViaStatement panics first (async_await_to_gen.go:93),
    // before any print.
    #[test]
    fn named_gen_panics_where_go_panics() {
        assert_eq!(
            named_gen_panic(
                "import { gen } from \"effect/Effect\"\nexport const program = () => gen(function*() { return 1 })\n"
            )
            .as_deref(),
            Some("runtime error: invalid memory address or nil pointer dereference")
        );
        assert_eq!(
            named_gen_panic(
                "import { gen } from \"effect/Effect\"\nexport const handler = () => {\n  try {\n    return 1\n  } catch (e = () => gen(function*() { return 1 })) {\n    return 2\n  }\n}\n"
            )
            .as_deref(),
            Some(
                "interface conversion: ast.nodeData is *ast.CatchClause, not *ast.VariableDeclarationList"
            )
        );
    }
}
