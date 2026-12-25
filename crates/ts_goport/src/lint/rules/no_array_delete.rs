//! `no-array-delete`: `delete` on an element of an array.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-array-delete",
    kinds: &[SyntaxKind::DeleteExpression],
    start: None,
    check,
};

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
