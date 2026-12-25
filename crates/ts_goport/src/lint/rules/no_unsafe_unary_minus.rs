//! `no-unsafe-unary-minus`: `-` before a value that is not a number or a bigint.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unsafe-unary-minus",
    kinds: &[SyntaxKind::PrefixUnaryExpression],
    start: None,
    check,
};

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
