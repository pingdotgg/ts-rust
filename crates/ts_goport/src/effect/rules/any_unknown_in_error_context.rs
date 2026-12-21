// Go: internal/rules/any_unknown_in_error_context.go

use super::prelude::*;

pub static ANY_UNKNOWN_IN_ERROR_CONTEXT: Rule = Rule {
    name: "anyUnknownInErrorContext",
    default_severity: Severity::Off,
    codes: &[377030],
    only: None,
    check: Check::File(|ctx| {
        let order = ctx.tp.node_order(ctx.source_file);
        let mut todo: Vec<u32> = order.children(0).collect();
        let mut found: Vec<(Node, TextRange, &'static str)> = Vec::new();
        while let Some(i) = todo.pop() {
            let node = order.node(i);
            if is_skipped(ctx.tp, node) {
                continue;
            }
            todo.extend(order.children(i));
            if let Some(text) = untyped_channels(ctx.tp, node) {
                let start = get_token_pos_of_node(node, ctx.source_file, false);
                let place = TextRange::new(start, node.end());
                // Only the inner one of two places is reported.
                found.retain(|(_, outer, _)| outer.pos() > start || outer.end() < place.end());
                found.push((node, place, text));
            }
        }
        for (node, _, text) in found {
            ctx.report_node(node, diag::X_0_effect_anyUnknownInErrorContext, &[text]);
        }
    }),
};

/// The author of the code gave the type, so nothing in `node` is reported.
fn is_skipped(tp: &mut TypeParser<'_>, node: Node) -> bool {
    match node.kind() {
        SyntaxKind::TypeAliasDeclaration | SyntaxKind::InterfaceDeclaration => true,
        SyntaxKind::AsExpression => node.type_().kind() == SyntaxKind::AnyKeyword,
        SyntaxKind::Parameter
        | SyntaxKind::PropertyDeclaration
        | SyntaxKind::VariableDeclaration => {
            let t = tp.get_type_at_location(node.type_());
            tp.strict_effect_type(t).is_some() || tp.layer_type(t).is_some()
        }
        _ => is_type_node(node),
    }
}

/// What is wrong when `node` is an Effect or a layer with `any` or `unknown` as
/// its error or its requirements.
fn untyped_channels(tp: &mut TypeParser<'_>, node: Node) -> Option<&'static str> {
    let mut t = tp.get_type_at_location(node);
    if node.kind() == SyntaxKind::CallExpression {
        let returned = tp.type_of_call(node);
        if returned.is_some() {
            t = returned;
        }
    }
    let [error, required] = match tp.strict_effect_type(t) {
        Some(effect) => [effect.e, effect.r],
        None => tp.layer_type(t).map(|layer| [layer.e, layer.r_in])?,
    };
    let name = |t: TypeId| match t.flags() {
        flags if flags.intersects(TypeFlags::ANY) => "any",
        flags if flags.intersects(TypeFlags::UNKNOWN) => "unknown",
        _ => "",
    };
    let (error, required) = (name(error), name(required));
    let mut parts = vec!["This has "];
    if !required.is_empty() {
        parts.extend([required, " in the requirements channel"]);
    }
    if !required.is_empty() && !error.is_empty() {
        parts.push(" and ");
    }
    if !error.is_empty() {
        parts.extend([error, " in the error channel"]);
    }
    if parts.len() == 1 {
        return None;
    }
    parts.push(" which is not recommended.");
    if !required.is_empty() {
        parts.push("\nOnly service identifiers should appear in the requirements channel.");
    }
    if !error.is_empty() {
        parts.push("\nHaving an unknown or any error type is not useful. Consider instead using specific error types baked by Data.TaggedError for example.");
    }
    Some(tp.concat(&parts))
}
