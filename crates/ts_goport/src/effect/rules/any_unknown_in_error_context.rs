// Go: internal/rules/any_unknown_in_error_context.go

use super::prelude::*;

pub static ANY_UNKNOWN_IN_ERROR_CONTEXT: Rule = Rule {
    name: "anyUnknownInErrorContext",
    default_severity: Severity::Off,
    codes: &[377030],
    only: None,
    check: Check::FileWith(TypeTraits::UNTYPED_CHANNEL, |ctx| {
        let order = ctx.tp.node_order(ctx.source_file);
        let mut todo: Vec<u32> = order.children(0).collect();
        let mut found: Vec<(Node, TextRange, Untyped)> = Vec::new();
        while let Some(i) = todo.pop() {
            let node = order.node(i);
            if is_type_node(node) {
                if is_expression_with_type_arguments_in_class_extends_clause(node) {
                    todo.extend(order.children(i).next());
                }
                continue;
            }
            if is_typed_by_author(ctx.tp, node) {
                continue;
            }
            todo.extend(order.children(i));
            if type_equivalent_node(node).is_some() {
                continue;
            }
            let untyped = untyped_channels(ctx.tp, node);
            if untyped.is_none() {
                continue;
            }
            let start = get_token_pos_of_node(node, ctx.source_file, false);
            let place = TextRange::new(start, node.end());
            // Of two places only the inner one is reported, when it has all that the
            // outer one has.
            found.retain(|(_, outer, of_outer)| {
                outer.pos() > start || outer.end() < place.end() || !untyped.covers(*of_outer)
            });
            found.push((node, place, untyped));
        }
        for (node, _, untyped) in found {
            ctx.report_node(
                node,
                diag::X_0_effect_anyUnknownInErrorContext,
                &[&untyped.text()],
            );
        }
    }),
};

/// The author of the code gave the type, so nothing in `node` is reported.
fn is_typed_by_author(tp: &mut TypeParser<'_>, node: Node) -> bool {
    match node.kind() {
        SyntaxKind::TypeAliasDeclaration | SyntaxKind::InterfaceDeclaration => true,
        SyntaxKind::AsExpression => node.type_().kind() == SyntaxKind::AnyKeyword,
        SyntaxKind::Parameter
        | SyntaxKind::PropertyDeclaration
        | SyntaxKind::VariableDeclaration => {
            let t = tp.get_type_at_location(node.type_());
            tp.strict_effect_type(t).is_some() || tp.layer_type(t).is_some()
        }
        _ => false,
    }
}

/// The flag `ANY` or `UNKNOWN` for each channel that has one.
#[derive(Clone, Copy)]
struct Untyped {
    required: TypeFlags,
    error: TypeFlags,
}

/// What `node` has when it is an Effect or a layer.
fn untyped_channels(tp: &mut TypeParser<'_>, node: Node) -> Untyped {
    let mut t = TypeId::NIL;
    if node.kind() == SyntaxKind::CallExpression {
        t = tp.type_of_call(node);
    }
    if t.is_nil() {
        t = tp.get_type_at_location(node);
    }
    let [required, error] = match tp.strict_effect_type(t) {
        Some(effect) => [effect.r, effect.e],
        None => tp
            .layer_type(t)
            .map_or([TypeId::NIL; 2], |layer| [layer.r_in, layer.e]),
    };
    let flags = |t: TypeId| {
        if required.is_nil() || error.is_nil() {
            return TypeFlags::NONE;
        }
        t.flags() & TypeFlags::ANY_OR_UNKNOWN
    };
    Untyped {
        required: flags(required),
        error: flags(error),
    }
}

impl Untyped {
    fn is_none(self) -> bool {
        self.required.is_empty() && self.error.is_empty()
    }

    /// Each channel of `other` is here too, with the same `any` or `unknown`.
    fn covers(self, other: Untyped) -> bool {
        (other.required.is_empty() || other.required == self.required)
            && (other.error.is_empty() || other.error == self.error)
    }

    fn text(self) -> String {
        let name = |flags: TypeFlags| {
            if flags.intersects(TypeFlags::ANY) {
                "any"
            } else {
                "unknown"
            }
        };
        let (required, error) = (!self.required.is_empty(), !self.error.is_empty());
        let mut parts = vec!["This has "];
        if required {
            parts.extend([name(self.required), " in the requirements channel"]);
        }
        if required && error {
            parts.push(" and ");
        }
        if error {
            parts.extend([name(self.error), " in the error channel"]);
        }
        parts.push(" which is not recommended.");
        if required {
            parts.push("\nOnly service identifiers should appear in the requirements channel.");
        }
        if error {
            parts.push("\nHaving an unknown or any error type is not useful. Consider instead using specific error types baked by Data.TaggedError for example.");
        }
        parts.concat()
    }
}
