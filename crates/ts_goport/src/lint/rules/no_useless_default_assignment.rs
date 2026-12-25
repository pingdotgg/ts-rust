//! `no-useless-default-assignment`: a default value that is never used.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-useless-default-assignment",
    kinds: &[SyntaxKind::BindingElement, SyntaxKind::Parameter],
    start: Some(start),
    check,
};

fn start(_ctx: &mut LintContext<'_>) {}

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
