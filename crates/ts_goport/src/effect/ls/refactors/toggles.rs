//! Port of Effect-TS/tsgo `internal/refactors/toggle_type_annotation.go`,
//! `toggle_return_type_annotation.go` and `toggle_lazy_const.go`.

use crate::effect::ls::prelude::*;

/// Writes or deletes the type of a variable or a property.
pub static TOGGLE_TYPE_ANNOTATION: Refactor = Refactor {
    kind: "toggleTypeAnnotation",
    run: |ctx| {
        let kinds = [
            SyntaxKind::VariableDeclaration,
            SyntaxKind::PropertyDeclaration,
        ];
        if let Some(declaration) = value_at(ctx, &kinds) {
            let end = declaration.name().end();
            toggle_type(
                ctx,
                "Toggle type annotation",
                declaration,
                end,
                |tp, declaration| tp.get_type_at_location(declaration.initializer()),
            );
        }
    },
};

/// Writes or deletes the return type of a function.
pub static TOGGLE_RETURN_TYPE_ANNOTATION: Refactor = Refactor {
    kind: "toggleReturnTypeAnnotation",
    run: |ctx| {
        let kinds = [
            SyntaxKind::FunctionDeclaration,
            SyntaxKind::FunctionExpression,
            SyntaxKind::ArrowFunction,
            SyntaxKind::MethodDeclaration,
        ];
        let function = ctx.enclosing().find(|node| kinds.contains(&node.kind()));
        let Some(function) = function else {
            return;
        };
        let kind = SyntaxKind::CloseParenToken;
        let mut end = astnav::find_child_of_kind(function, kind, ctx.source_file);
        if end.is_nil() && function.kind() == SyntaxKind::ArrowFunction {
            // `a => 1`
            end = function.parameters().last().unwrap_or_default();
        }
        if end.is_some() {
            let description = "Toggle return type annotation";
            toggle_type(ctx, description, function, end.end(), inferred_return_type);
        }
    },
};

/// `value` becomes `() => value`, and back.
pub static TOGGLE_LAZY_CONST: Refactor = Refactor {
    kind: "toggleLazyConst",
    run: |ctx| {
        let Some(declaration) = value_at(ctx, &[SyntaxKind::VariableDeclaration]) else {
            return;
        };
        let value = declaration.initializer();
        let is_arrow = value.kind() == SyntaxKind::ArrowFunction;
        let body = if is_arrow { value.body() } else { Node::NIL };
        if body.kind() == SyntaxKind::Block {
            return;
        }
        let start = ctx.byte_pos_to_lsp_position(value.pos());
        ctx.action("Toggle lazy const", &mut |tracker| {
            let sf = ctx.source_file;
            if body.is_nil() || !value.parameters().is_empty() {
                tracker.insert_text(sf, start, " () =>");
                return;
            }
            if body.end() != value.end() {
                tracker.delete_range(sf, TextRange::new(body.end(), value.end()));
            }
            tracker.delete_range(sf, TextRange::new(value.pos(), body.pos()));
        });
    },
};

/// The declaration of one of the kinds that has a value, and whose name the
/// request is at.
fn value_at(ctx: &ActionContext<'_, '_>, kinds: &[SyntaxKind]) -> Option<Node> {
    ctx.enclosing().find(|node| {
        kinds.contains(&node.kind())
            && node.initializer().is_some()
            && (ctx.is_on(node.name()) || ctx.span.pos() == node.name().end())
    })
}

/// Deletes the type of `declaration`, that is after `end`, or writes the type
/// that the checker found.
fn toggle_type(
    ctx: &mut ActionContext<'_, '_>,
    description: &str,
    declaration: Node,
    end: i32,
    find_type: fn(&mut TypeParser<'_>, Node) -> TypeId,
) {
    let sf = ctx.source_file;
    let annotation = declaration.type_();
    let mut text = String::new();
    if annotation.is_nil() {
        let t = find_type(ctx.tp, declaration);
        if t.is_nil() {
            return;
        }
        let flags = TypeFormatFlags::NO_TRUNCATION;
        text = ctx
            .tp
            .checker
            .type_to_string_ex(t, declaration, flags, None);
    }
    let start = ctx.byte_pos_to_lsp_position(end);
    ctx.action(description, &mut |tracker| {
        if annotation.is_some() {
            tracker.delete_range(sf, TextRange::new(end, annotation.end()));
        } else if !text.is_empty() {
            tracker.insert_text(sf, start, &format!(": {text}"));
        }
    });
}

// Go: refactors/toggle_return_type_annotation.go getInferredReturnTypeFromChecker
/// What the function returns. For overloads the union of all of them.
fn inferred_return_type(tp: &mut TypeParser<'_>, function: Node) -> TypeId {
    if function.body().is_nil() {
        return TypeId::NIL;
    }
    let t = tp.get_type_at_location(function);
    let c = &mut *tp.checker;
    if t.is_some() {
        let signatures = c.get_signatures_of_type_exported(t, SignatureKind::CALL);
        if signatures.len() > 1 {
            let returned = signatures
                .iter()
                .map(|&s| c.get_return_type_of_signature(s));
            let returned: Vec<TypeId> = returned.filter(|t| t.is_some()).collect();
            if !returned.is_empty() {
                return c.get_union_type(&returned);
            }
        }
    }
    let signature = c.get_signature_from_declaration(function);
    if signature.is_nil() {
        return TypeId::NIL;
    }
    c.get_return_type_of_signature(signature)
}
