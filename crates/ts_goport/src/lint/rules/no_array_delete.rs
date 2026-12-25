//! `no-array-delete`: `delete` on an element of an array.

use crate::lint::context::{LintContext, parts};
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-array-delete",
    kinds: &[SyntaxKind::DeleteExpression],
    start: None,
    check,
};

fn check(ctx: &mut LintContext<'_>, node: Node) {
    let element = skip_parentheses(node.expression());
    if element.kind() != SyntaxKind::ElementAccessExpression {
        return;
    }
    let array = element.expression();
    let t = ctx.constrained_type_at(array);
    if !is_array(ctx.checker, t) {
        return;
    }
    let (delete, array) = (ctx.token(node.pos()), ctx.trim(array));
    let text = "Using the `delete` operator with an array expression is unsafe.";
    ctx.report(delete, "noArrayDelete", text)
        .label(array, "This expression evaluates to an array.");
}

/// Each type of a union must be an array, and one type of an intersection. An
/// intersection in a union is none: `tsgolint` looks at one level only.
fn is_array(checker: &Checker, t: TypeId) -> bool {
    if t.flags().intersects(TypeFlags::UNION) {
        return parts(t, TypeFlags::UNION).all(|part| checker.is_array_or_tuple_type(part));
    }
    parts(t, TypeFlags::INTERSECTION).any(|part| checker.is_array_or_tuple_type(part))
}
