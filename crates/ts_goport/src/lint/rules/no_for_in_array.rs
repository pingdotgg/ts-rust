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

fn check(ctx: &mut LintContext<'_>, node: Node) {
    let t = ctx.constrained_type_at(node.expression());
    if !ctx.any_part(t, &mut is_array_like) {
        return;
    }
    // To the end of the `)`.
    let head = TextRange::new(ctx.trim(node).pos(), node.statement().pos());
    let text = "For-in loops over arrays skips holes, returns indices as strings, and may visit the prototype chain or other enumerable properties.";
    ctx.report(head, "forInViolation", text)
        .help("Use a more robust iteration method such as for-of or array.forEach instead.");
}

/// Has `t` an index signature for numbers and a `length` that is a number? So a
/// string is one too.
fn is_array_like(checker: &mut Checker, t: TypeId) -> bool {
    if checker.get_number_index_type(t).is_nil() {
        return false;
    }
    let length = checker.get_property_of_type(t, "length");
    length.is_some()
        && checker
            .get_type_of_symbol(length)
            .flags()
            .intersects(TypeFlags::NUMBER_LIKE)
}
