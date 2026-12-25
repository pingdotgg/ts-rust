//! `no-unsafe-enum-assignment`: a value that is not of the enum where an enum is expected.

use crate::lint::context::LintContext;
use crate::lint::rules::TypedRule;
use crate::prelude::*;

pub(super) const RULE: TypedRule = TypedRule {
    name: "no-unsafe-enum-assignment",
    kinds: &[
        SyntaxKind::ArrayLiteralExpression,
        SyntaxKind::ArrowFunction,
        SyntaxKind::AsExpression,
        SyntaxKind::BinaryExpression,
        SyntaxKind::BindingElement,
        SyntaxKind::CallExpression,
        SyntaxKind::ElementAccessExpression,
        SyntaxKind::JsxAttribute,
        SyntaxKind::NewExpression,
        SyntaxKind::ObjectLiteralExpression,
        SyntaxKind::Parameter,
        SyntaxKind::PostfixUnaryExpression,
        SyntaxKind::PrefixUnaryExpression,
        SyntaxKind::PropertyDeclaration,
        SyntaxKind::ReturnStatement,
        SyntaxKind::SatisfiesExpression,
        SyntaxKind::ShorthandPropertyAssignment,
        SyntaxKind::TaggedTemplateExpression,
        SyntaxKind::TypeAssertionExpression,
        SyntaxKind::VariableDeclaration,
    ],
    start: None,
    check,
};

fn check(_ctx: &mut LintContext<'_>, _node: Node) {}
