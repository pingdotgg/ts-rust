//! `no-unsafe-unary-minus`: `-` before a value that is not a number or a bigint.

use crate::lint::context::{LintContext, parts};
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unsafe-unary-minus",
    kinds: &[SyntaxKind::PrefixUnaryExpression],
    start: None,
    check,
};

fn check(ctx: &mut LintContext<'_>, node: Node) {
    if node.operator() != SyntaxKind::MinusToken {
        return;
    }
    let good = TypeFlags::ANY | TypeFlags::NEVER | TypeFlags::BIG_INT_LIKE | TypeFlags::NUMBER_LIKE;
    let t = ctx.constrained_type_at(node.operand());
    let Some(bad) = parts(t, TypeFlags::UNION).find(|part| !part.flags().intersects(good)) else {
        return;
    };
    // The text has the first bad part, and not the whole type.
    let bad = ctx.checker.type_to_string_exported(bad);
    let text = format!(
        "Argument of unary negation should be assignable to number | bigint but is {bad} instead."
    );
    ctx.report(ctx.trim(node), "unaryMinus", text);
}
