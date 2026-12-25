//! `no-for-in-array`: `for..in` over an array.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-for-in-array",
    kinds: &[SyntaxKind::ForInStatement],
    start: None,
    check,
};

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
