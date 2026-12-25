//! `no-unnecessary-template-expression`: a `${..}` in a template that is not needed.

use crate::lint::context::{LintContext, parts};
use crate::lint::rules::TypedRule;
use crate::prelude::SyntaxKind as K;
use crate::prelude::*;
use crate::scanner_util::{SkipTriviaOptions, is_white_space_like, skip_trivia, skip_trivia_ex};

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unnecessary-template-expression",
    kinds: &[K::TemplateExpression, K::TemplateLiteralType],
    start: None,
    check,
};

fn check(ctx: &mut LintContext<'_>, node: Node) {
    let is_type = node.kind() == K::TemplateLiteralType;
    if !is_type && node.parent().kind() == K::TaggedTemplateExpression {
        return;
    }
    let (head, spans) = (node.head(), node.template_spans().nodes());
    // The value of the `${..}` in a span, and the text after the `}`.
    let fields = |span: Node| {
        let value = if is_type {
            span.type_()
        } else {
            span.expression()
        };
        (value, span.literal())
    };
    if let [span] = spans[..] {
        let (value, after) = fields(span);
        if head.text().is_empty()
            && after.text().is_empty()
            && !has_comment(ctx, head.end(), after)
            && is_string(ctx, value, is_type)
        {
            // Not the end of the `}` when there is space before it: the start of
            // the range is what counts, and `tsgolint` has this one.
            report(ctx, value.pos() - 2, after.pos() + 1);
            return;
        }
    }
    for (i, span) in spans.iter().enumerate().rev() {
        let start = if i == 0 { head } else { spans[i - 1] }.end();
        let (value, after) = fields(span);
        if is_literal(value, after) && !has_comment(ctx, start, after) {
            let end = ctx.token(after.pos()).pos();
            report(ctx, start - 2, end + 1);
        }
    }
}

fn report(ctx: &mut LintContext<'_>, start: i32, end: i32) {
    ctx.report(
        TextRange::new(start, end),
        "noUnnecessaryTemplateExpression",
        "Template literal expression is unnecessary and can be simplified.",
    );
}

/// Is there a comment after the `${` that ends at `start`, or before the `}` of
/// `after`? One in the middle of the value does not count.
fn has_comment(ctx: &LintContext<'_>, start: i32, after: Node) -> bool {
    let text = source_file_text(ctx.file);
    let options = SkipTriviaOptions {
        stop_at_comments: true,
        ..SkipTriviaOptions::default()
    };
    [start, after.pos()]
        .iter()
        .any(|&pos| skip_trivia_ex(&text, pos, Some(&options)) != skip_trivia(&text, pos))
}

/// Is `value` a string without the template too? In a type, a type parameter and
/// a member of an enum need the template.
fn is_string(ctx: &mut LintContext<'_>, value: Node, is_type: bool) -> bool {
    let t = ctx.type_at(value);
    let is_parameter = t.flags().intersects(TypeFlags::TYPE_PARAMETER);
    if is_type && is_parameter {
        return false;
    }
    let t = if is_parameter {
        ctx.checker.get_base_constraint_of_type(t)
    } else {
        t
    };
    let is_string = parts(t, TypeFlags::UNION).all(|part| {
        parts(part, TypeFlags::INTERSECTION).any(|p| p.flags().intersects(TypeFlags::STRING_LIKE))
    });
    is_string
        && !(is_type
            && ctx.any_part(t, &mut |_, part| {
                part.symbol().value_declaration().kind() == K::EnumMember
            }))
}

/// Can the template have `value` as text? `after` is the text after the `}`.
fn is_literal(value: Node, after: Node) -> bool {
    let value = if value.kind() == K::LiteralType {
        value.literal()
    } else {
        value
    };
    match value.kind() {
        K::Identifier => matches!(value.text(), "undefined" | "Infinity" | "NaN"),
        K::StringLiteral | K::NoSubstitutionTemplateLiteral => {
            // `${' '}` keeps the space at the end of a line.
            let after = after.raw_text();
            let ends_line = after.starts_with('\n') || after.starts_with("\r\n");
            !(ends_line && value.text().chars().all(is_white_space_like))
        }
        K::UndefinedKeyword
        | K::NullKeyword
        | K::TrueKeyword
        | K::FalseKeyword
        | K::TemplateExpression => true,
        _ => is_literal_expression(value),
    }
}
