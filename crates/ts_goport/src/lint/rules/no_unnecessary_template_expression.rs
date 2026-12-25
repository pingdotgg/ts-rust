//! `no-unnecessary-template-expression`: a `${..}` in a template that is not needed.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unnecessary-template-expression",
    kinds: &[
        SyntaxKind::TemplateExpression,
        SyntaxKind::TemplateLiteralType,
    ],
    start: None,
    check,
};

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
