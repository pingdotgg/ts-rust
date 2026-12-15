//! Port of Effect-TS/tsgo `internal/refactors/async_await_to_gen.go`,
//! `async_await_to_gen_try_promise.go`, `async_await_to_fn.go` and
//! `async_await_to_fn_try_promise.go`.

use super::effect_gen_to_fn::*;
use crate::effect::ls::prelude::*;
use crate::ls::change::LeadingTriviaOption;

pub static ASYNC_AWAIT_TO_GEN: Refactor = Refactor {
    kind: "asyncAwaitToGen",
    run: |ctx| rewrite(ctx, "Rewrite to Effect.gen", false, false),
};

pub static ASYNC_AWAIT_TO_GEN_TRY_PROMISE: Refactor = Refactor {
    kind: "asyncAwaitToGenTryPromise",
    run: |ctx| rewrite(ctx, "Rewrite to Effect.gen with failures", false, true),
};

pub static ASYNC_AWAIT_TO_FN: Refactor = Refactor {
    kind: "asyncAwaitToFn",
    run: |ctx| rewrite(ctx, "Rewrite to Effect.fn", true, false),
};

pub static ASYNC_AWAIT_TO_FN_TRY_PROMISE: Refactor = Refactor {
    kind: "asyncAwaitToFnTryPromise",
    run: |ctx| rewrite(ctx, "Rewrite to Effect.fn with failures", true, true),
};

/// An async function becomes a function that returns `Effect.gen(..)`, or the
/// value `Effect.fn(..)`. `await promise` becomes `yield* Effect.promise(..)`, or
/// `yield* Effect.tryPromise(..)` with an error class for each promise.
fn rewrite(ctx: &ActionContext<'_, '_>, description: &str, as_fn: bool, with_failures: bool) {
    let sf = ctx.source_file;
    let function = find_async_function(ctx.enclosing());
    if function.is_nil() {
        return;
    }
    ctx.action(description, &mut |tracker| {
        let f = tracker.node_factory();
        let effect = find_effect_module_identifier(sf);
        let mut errors: Vec<Node> = Vec::new();
        let body = {
            let errors = RefCell::new(&mut errors);
            let data = find_module_identifier(sf, "Data");
            let is_exported = is_exported(function);
            let mut visitor = new_node_visitor(
                |node: Node, v| {
                    if node.kind() != SyntaxKind::AwaitExpression {
                        return v.visit_each_child(node);
                    }
                    let promise = arrow(f, &[], v.visit_node(node.expression()));
                    let (method, argument) = if with_failures {
                        let mut errors = errors.borrow_mut();
                        let name = format!("Error{}", errors.len() + 1);
                        errors.push(error_class(f, data, &name, is_exported));
                        ("tryPromise", try_and_catch(f, promise, &name))
                    } else {
                        ("promise", promise)
                    };
                    let made = access(f, f.new_identifier(effect), method);
                    let made = call(f, made, &[argument]);
                    f.new_yield_expression(f.new_token(SyntaxKind::AsteriskToken), made)
                },
                Some(f),
                NodeVisitorHooks::default(),
                (),
            );
            f.deep_clone_node(visitor.visit_node(get_function_like_body(function)))
        };
        set_parent_in_children(body);
        let module = f.new_identifier(effect);
        let is_async = [SyntaxKind::AsyncKeyword];
        let new = if as_fn {
            let is_statement = function.kind() == SyntaxKind::FunctionDeclaration;
            let value = effect_fn(f, module, function, body, &[]);
            if is_statement {
                declare(f, function, value, &is_async)
            } else {
                value
            }
        } else {
            let body = generator(f, NodeList::NIL, f.new_node_list(&[]), body);
            let value = call(f, access(f, module, "gen"), &[body]);
            with_body(
                f,
                function,
                value,
                modifiers(f, function.modifiers(), &is_async),
            )
        };
        for &error in &errors {
            set_parent_in_children(error);
            let statement = find_ancestor(function, |node| {
                node.parent().is_nil() || node.parent().kind() == SyntaxKind::SourceFile
            });
            tracker.insert_node_before(sf, statement, error, true, LeadingTriviaOption::NONE);
        }
        replace_function(tracker, function, new);
    });
}

// Go: refactors/async_await_to_gen.go findAsyncFunction
/// The function around the request, when it is async.
fn find_async_function(mut nodes: impl Iterator<Item = Node>) -> Node {
    let kinds = [
        SyntaxKind::FunctionDeclaration,
        SyntaxKind::FunctionExpression,
        SyntaxKind::ArrowFunction,
    ];
    let function = nodes.find(|node| kinds.contains(&node.kind()));
    let function = function.filter(|&node| {
        get_combined_modifier_flags(node).intersects(ModifierFlags::ASYNC)
            && get_function_like_body(node).is_some()
    });
    function.unwrap_or_default()
}

// Go: refactors/async_await_to_gen.go buildNonAsyncDeclaration
/// The function without its types, that returns `value`.
fn with_body(f: &NodeFactory, function: Node, value: Node, modifiers: ModifierList) -> Node {
    let type_parameters = clone_list(f, function.type_parameter_list());
    let parameters = clone_list(f, function.parameter_list());
    if function.kind() == SyntaxKind::ArrowFunction {
        let token = f.new_token(SyntaxKind::EqualsGreaterThanToken);
        let nil = Node::NIL;
        return f.new_arrow_function(
            modifiers,
            type_parameters,
            parameters,
            nil,
            nil,
            token,
            value,
        );
    }
    let name = match function.name() {
        Node::NIL => Node::NIL,
        name => f.deep_clone_node(name),
    };
    let make = if function.kind() == SyntaxKind::FunctionDeclaration {
        NodeFactory::new_function_declaration
    } else {
        NodeFactory::new_function_expression
    };
    let (nil, body) = (Node::NIL, return_block(f, value));
    make(
        f,
        modifiers,
        nil,
        name,
        type_parameters,
        parameters,
        nil,
        nil,
        body,
    )
}

// Go: refactors/async_await_to_gen_try_promise.go isExportedForErrorClasses
fn is_exported(function: Node) -> bool {
    let is_exported = |node| get_combined_modifier_flags(node).intersects(ModifierFlags::EXPORT);
    let statement = find_ancestor_kind(function.parent(), SyntaxKind::VariableStatement);
    is_exported(function) || statement.is_some() && is_exported(statement)
}

/// `{ try: promise, catch: cause => new Error1({ cause }) }`
fn try_and_catch(f: &NodeFactory, promise: Node, error: &str) -> Node {
    let (none, nil) = (ModifierList::NIL, Node::NIL);
    let cause = f.new_identifier("cause");
    let parameter = f.new_parameter_declaration(none, nil, cause, nil, nil, nil);
    let cause = f.new_identifier("cause");
    let fields = f.new_shorthand_property_assignment(none, cause, nil, nil, nil, nil);
    let fields = f.new_object_literal_expression(f.new_node_list(&[fields]), false);
    let error = f.new_identifier(error);
    let error = f.new_new_expression(error, NodeList::NIL, f.new_node_list(&[fields]));
    let catch = property(f, "catch", arrow(f, &[parameter], error));
    let options = f.new_node_list(&[property(f, "try", promise), catch]);
    f.new_object_literal_expression(options, false)
}

// Go: refactors/async_await_to_gen_try_promise.go buildTaggedErrorClass
/// `class Error1 extends Data.TaggedError("Error1")<{ cause: unknown }> {}`
fn error_class(f: &NodeFactory, data: &str, name: &str, is_exported: bool) -> Node {
    let maker = access(f, f.new_identifier(data), "TaggedError");
    let parent = call(f, maker, &[f.new_string_literal(name, TokenFlags::NONE)]);
    let cause = f.new_property_signature_declaration(
        ModifierList::NIL,
        f.new_identifier("cause"),
        Node::NIL,
        f.new_keyword_type_node(SyntaxKind::UnknownKeyword),
        Node::NIL,
    );
    let fields = f.new_type_literal_node(f.new_node_list(&[cause]));
    let parent = f.new_expression_with_type_arguments(parent, f.new_node_list(&[fields]));
    let parents = f.new_node_list(&[parent]);
    let extends = f.new_heritage_clause(SyntaxKind::ExtendsKeyword, parents);
    let modifiers = if is_exported {
        f.new_modifier_list(&[f.new_modifier(SyntaxKind::ExportKeyword)])
    } else {
        ModifierList::NIL
    };
    f.new_class_declaration(
        modifiers,
        f.new_identifier(name),
        NodeList::NIL,
        f.new_node_list(&[extends]),
        f.new_node_list(&[]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
    use crate::ls::{change, lsconv, lsutil};
    use crate::lsp::lsproto;

    // A catch clause variable with an initializer parses (TS1197 is a
    // checker error), and its VariableDeclaration has a CatchClause parent.
    // Go `varDecl.Parent.AsVariableDeclarationList()` (async_await_to_gen.go:93)
    // panics there, so the codeAction request answers an internal error
    // with this text instead of any action.
    #[test]
    fn replace_expression_via_statement_panics_as_go_on_a_catch_variable() {
        let text = "export const handler = () => {\n  try {\n    return 1\n  } catch (e = async () => 1) {\n    return 2\n  }\n}\n";
        let opts = SourceFileParseOptions {
            file_name: "/catch.ts".to_string(),
            ..Default::default()
        };
        let sf = parse_source_file(&opts, text, ScriptKind::TS).root;
        let pos = text.find("async").expect("the async arrow") as i32;
        let token = crate::astnav::get_token_at_position(sf, pos);
        let async_fn = find_async_function(std::iter::successors(Some(token), |node| {
            Some(node.parent())
        }));
        assert_eq!(async_fn.kind(), SyntaxKind::ArrowFunction);
        let mut tracker = Tracker::new(
            sf,
            change::new_tracker(
                &crate::gostd::context::background(),
                &crate::options::CompilerOptions::default(),
                lsutil::FormatCodeSettings::default(),
                lsconv::new_converters(lsproto::PositionEncodingKind::UTF16, |_| None),
            ),
        );
        let new_expr = tracker.node_factory().new_identifier("replacement");
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            replace_expression_via_statement(&mut tracker, async_fn, new_expr);
        }))
        .expect_err("Go panics");
        assert_eq!(
            payload
                .downcast_ref::<crate::core::GoPanic>()
                .map(|p| p.message.as_str()),
            Some(
                "interface conversion: ast.nodeData is *ast.CatchClause, not *ast.VariableDeclarationList"
            )
        );
    }
}
