//! `no-unsafe-enum-comparison`: a comparison of an enum with a value that is not of the enum.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unsafe-enum-comparison",
    kinds: &[SyntaxKind::BinaryExpression, SyntaxKind::CaseClause],
    start: None,
    check,
};

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
