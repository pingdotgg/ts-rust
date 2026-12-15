//! Port of Effect-TS/tsgo `internal/fixables/missing_effect_error_catch.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::missing_effect_error::missing_errors;
use crate::gostd::strconv;

pub static MISSING_EFFECT_ERROR_CATCH_FIX: Fixable = Fixable {
    error_codes: &[377003],
    fix_ids: &[
        "missingEffectError_catch",
        "missingEffectError_catchAll",
        "missingEffectError_tagged",
    ],
    fix: Fix::File(|ctx| {
        // The first effect for each of the two actions.
        let mut catch_all: Option<TextRange> = None;
        let mut catch_tags: Option<(TextRange, Vec<&'static str>)> = None;
        let is_before = |a: TextRange, b: TextRange| (a.pos(), a.end()) < (b.pos(), b.end());
        for m in missing_errors(ctx.tp, ctx.source_file) {
            let effect = effect_expression(m.node);
            if effect.is_nil() || !ctx.touches(m.node) {
                continue;
            }
            let start = get_token_pos_of_node(effect, ctx.source_file, false);
            let range = TextRange::new(start, effect.end());
            if m.expected.flags().intersects(TypeFlags::NEVER)
                && catch_all.is_none_or(|other| is_before(range, other))
            {
                catch_all = Some(range);
            }
            if let Some(tags) = tags_of(ctx.tp, &m.missing)
                && catch_tags
                    .as_ref()
                    .is_none_or(|other| is_before(range, other.0))
            {
                catch_tags = Some((range, tags));
            }
        }
        if let Some(range) = catch_all {
            let method = if ctx.tp.supported_effect_version() == EffectMajorVersion::V3 {
                "catchAll"
            } else {
                "catch"
            };
            let todo = strconv::quote(&format!("TODO: {method} not implemented"));
            let handler = format!("() => Effect.dieMessage({todo})");
            let description = format!("Catch all errors with Effect.{method}");
            call_with(ctx, &description, range, method, &handler);
        }
        if let Some((range, tags)) = catch_tags {
            let handlers = tags.into_iter().map(|tag| {
                let todo = strconv::quote(&format!("TODO: catchTags() not implemented for {tag}"));
                format!("{}: () => Effect.dieMessage({todo})", strconv::quote(tag))
            });
            let handlers = handlers.collect::<Vec<_>>().join(", ");
            let description = "Catch unexpected errors with Effect.catchTag";
            call_with(
                ctx,
                description,
                range,
                "catchTags",
                &format!("{{ {handlers} }}"),
            );
        }
    }),
};

/// Makes `Effect.method(effect, argument)` of the effect at `range`.
fn call_with(
    ctx: &ActionContext<'_, '_>,
    description: &str,
    range: TextRange,
    method: &str,
    argument: &str,
) {
    let sf = ctx.source_file;
    let start = ctx.byte_pos_to_lsp_position(range.pos());
    let end = ctx.byte_pos_to_lsp_position(range.end());
    ctx.action(description, &mut |tracker| {
        tracker.insert_text(sf, start, &format!("Effect.{method}("));
        tracker.insert_text(sf, end, &format!(", {argument})"));
    });
}

/// The sorted tags of the errors. None when an error has no tag.
fn tags_of(tp: &mut TypeParser<'_>, errors: &[TypeId]) -> Option<Vec<&'static str>> {
    let mut tags: Vec<&'static str> = Vec::new();
    for &error in errors {
        let mut tag = tp
            .checker
            .get_type_of_property_of_type_exported(error, "_tag");
        if tag.is_nil() {
            tag = tp.get_type_of_property_by_name(error, "_tag");
        }
        if tag.is_nil() || !tag.flags().intersects(TypeFlags::STRING_LITERAL) {
            return None;
        }
        let Some(LiteralValue::String(tag)) = tag.as_literal_type().literal_value() else {
            return None;
        };
        let tag = tag.as_str();
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    crate::gostd::slices::stable_sort_by(&mut tags, |a, b| a.cmp(b));
    (!tags.is_empty()).then_some(tags)
}

/// The expression with the effect at the node of the error. Nil when there is
/// none.
fn effect_expression(node: Node) -> Node {
    let inner = match node.kind() {
        SyntaxKind::SatisfiesExpression => return node.expression(),
        _ if is_expression(node) => return node,
        SyntaxKind::VariableDeclaration => node.initializer(),
        SyntaxKind::ReturnStatement => node.expression(),
        SyntaxKind::ArrowFunction => node.body(),
        _ => Node::NIL,
    };
    if is_expression(inner) {
        inner
    } else {
        Node::NIL
    }
}
