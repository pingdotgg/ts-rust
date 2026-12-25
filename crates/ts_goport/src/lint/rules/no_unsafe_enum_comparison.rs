//! `no-unsafe-enum-comparison`: a comparison of an enum with a value that is not of the enum.

use crate::lint::context::{LintContext, parts};
use crate::lint::enums::{has_enum_member, is_like, is_slow, share_type};
use crate::lint::rules::TypedRule;
use crate::prelude::SyntaxKind as K;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unsafe-enum-comparison",
    kinds: &[K::BinaryExpression, K::CaseClause],
    start: None,
    check,
};

fn check(ctx: &mut LintContext<'_>, node: Node) {
    let is_case = node.kind() == K::CaseClause;
    let (left, right) = if is_case {
        // The parent is the block of the `switch`.
        (node.parent().parent().expression(), node.expression())
    } else {
        if !is_comparison(node.operator_token().kind()) {
            return;
        }
        (node.left(), node.right())
    };
    if !is_slow() && (is_never_like_enum(ctx, left, right) || is_never_like_enum(ctx, right, left))
    {
        return;
    }
    let left_type = ctx.type_at(left);
    let right_type = ctx.type_at(right);
    if !is_mismatch(ctx, left_type, right_type) {
        return;
    }
    let [id, text, help, left_label, right_label] = if is_case {
        [
            "mismatchedCase",
            "The case statement does not have a shared enum type with the switch predicate.",
            "Compare against a member of the same enum as the switch value, or normalize both sides \
             to the same primitive representation first.",
            "Switch value",
            "Case value",
        ]
    } else {
        [
            "mismatchedCondition",
            "The two values in this comparison do not have a shared enum type.",
            "Compare enum values to members of the same enum, or convert both sides to the same \
             primitive type before comparing them.",
            "Left operand",
            "Right operand",
        ]
    };
    let left_text = ctx.checker.type_to_string_exported(left_type);
    let right_text = ctx.checker.type_to_string_exported(right_type);
    let (range, left, right) = (ctx.trim(node), ctx.trim(left), ctx.trim(right));
    ctx.report(range, id, text)
        .help(help)
        .label(left, format!("{left_label}: {left_text}"))
        .label(right, format!("{right_label}: {right_text}"));
}

fn is_comparison(operator: SyntaxKind) -> bool {
    matches!(
        operator,
        K::LessThanToken
            | K::LessThanEqualsToken
            | K::GreaterThanToken
            | K::GreaterThanEqualsToken
            | K::EqualsEqualsToken
            | K::EqualsEqualsEqualsToken
            | K::ExclamationEqualsToken
            | K::ExclamationEqualsEqualsToken
    )
}

/// Does `node` say without a type that a comparison with `other` is right? A mismatch needs an
/// enum on one side, and an enum, a number or a text on the other one.
///
/// PERF: these are most comparisons, and the type of `other` can need a flow analysis.
fn is_never_like_enum(ctx: &mut LintContext<'_>, node: Node, other: Node) -> bool {
    let node = skip_parentheses(node);
    match node.kind() {
        K::NullKeyword | K::TrueKeyword | K::FalseKeyword | K::RegularExpressionLiteral => true,
        // `undefined` can also be the name of a parameter.
        K::Identifier => {
            node.text() == "undefined" && ctx.type_at(node).flags().intersects(TypeFlags::UNDEFINED)
        }
        // Both sides are texts.
        K::TypeOfExpression => is_string_literal_like(skip_parentheses(other)),
        _ => false,
    }
}

fn is_mismatch(ctx: &mut LintContext<'_>, left: TypeId, right: TypeId) -> bool {
    if !has_enum_member(left) && !has_enum_member(right) {
        return false;
    }
    if share_type(&ctx.enums_in(left), &ctx.enums_in(right)) {
        return false;
    }
    let of_union = |t| parts(t, TypeFlags::UNION);
    if of_union(left).any(|part| of_union(right).any(|other| other == part)) {
        return false;
    }
    has_enum_like(left, right) || has_enum_like(right, left)
}

/// Has `t` an enum with the kind of values that `other` has: numbers or texts?
fn has_enum_like(t: TypeId, other: TypeId) -> bool {
    let has_numbers = is_like(other, TypeFlags::NUMBER_LIKE);
    let has_texts = is_like(other, TypeFlags::STRING_LIKE);
    (has_numbers || has_texts)
        && parts(t, TypeFlags::UNION).any(|part| {
            let is_number = part.flags().intersects(TypeFlags::NUMBER_LITERAL);
            part.flags().intersects(TypeFlags::ENUM_LIKE)
                && if is_number { has_numbers } else { has_texts }
        })
}
