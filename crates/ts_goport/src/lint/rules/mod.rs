//! The typed rules, which are not Effect rules. Each one is `RULE` in a file of its
//! own. `context` tells how to write one, and `walk` when it runs.

use crate::lint::context::LintContext;
use crate::prelude::*;

mod no_array_delete;
mod no_for_in_array;
mod no_unnecessary_template_expression;
mod no_unsafe_enum_assignment;
mod no_unsafe_enum_comparison;
mod no_unsafe_unary_minus;
mod no_useless_default_assignment;

pub struct TypedRule {
    /// The name in the request and in the answer.
    pub name: &'static str,
    /// The nodes that `check` gets.
    pub kinds: &'static [SyntaxKind],
    /// Runs once for the file, before the walk.
    pub start: Option<fn(&mut LintContext<'_>)>,
    pub check: fn(&mut LintContext<'_>, Node),
}

/// All typed rules.
pub static ALL: [TypedRule; 7] = [
    no_array_delete::RULE,
    no_for_in_array::RULE,
    no_unnecessary_template_expression::RULE,
    no_unsafe_enum_assignment::RULE,
    no_unsafe_enum_comparison::RULE,
    no_unsafe_unary_minus::RULE,
    no_useless_default_assignment::RULE,
];

#[must_use]
pub fn by_name(name: &str) -> Option<&'static TypedRule> {
    ALL.iter().find(|rule| rule.name == name)
}
