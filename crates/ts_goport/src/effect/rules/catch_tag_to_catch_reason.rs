// Go: internal/rules/catch_tag_to_catch_reason.go

use super::result_dispatch::{TagHandler, Tagged, tag_handler};
use super::prelude::*;

/// CatchTagToCatchReason suggests using Effect.catchReason or
/// Effect.catchReasons when a handler selects on the `_tag` of the reason.
pub static CATCH_TAG_TO_CATCH_REASON: Rule = Rule {
    name: "catchTagToCatchReason",
    default_severity: Severity::Suggestion,
    codes: &[377110],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some((method, handler)) = catch_tag_with_reasons(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Branching_on_0_reason_tag_inside_Effect_1_hand_rolls_reason_dispatch_use_Effect_catchReason_or_Effect_catchReasons_which_re_fail_unmatched_reasons_automatically_effect_catchTagToCatchReason, &[handler.name, method]);
        }
    }),
};

/// The step is `Effect.catchTag("Tag", handler)`, or
/// `Effect.catchTags({ Tag: handler })` with such a handler.
pub fn catch_tag_with_reasons(
    tp: &mut TypeParser<'_>,
    step: Step,
) -> Option<(&'static str, TagHandler)> {
    let args = step.args();
    if tp.step_calls(step, 2, member!("catchTag")) {
        let tag = unwrap_expression(args[0]);
        let handler = is_string_literal(tag).then(|| reason_handler(tp, args[1]))?;
        return handler.map(|handler| ("catchTag", handler));
    }
    if !tp.step_calls(step, 1, member!("catchTags")) {
        return None;
    }
    let cases = unwrap_expression(args[0]);
    if cases.kind() != SyntaxKind::ObjectLiteralExpression {
        return None;
    }
    let mut cases = cases.properties().iter().filter(|case| {
        case.kind() == SyntaxKind::PropertyAssignment
            && matches!(
                case.name().kind(),
                SyntaxKind::Identifier | SyntaxKind::StringLiteral
            )
    });
    let handler = cases.find_map(|case| reason_handler(tp, case.initializer()));
    handler.map(|handler| ("catchTags", handler))
}

fn reason_handler(tp: &mut TypeParser<'_>, node: Node) -> Option<TagHandler> {
    let mut handler = tag_handler(tp, node, Tagged::Reason)?;
    let mut used = vec![false; handler.branches.len()];
    if !find_uses(tp, &handler, &mut used, handler.node.body()) {
        return None;
    }
    for (branch, used) in handler.branches.iter_mut().zip(used) {
        if used {
            let name = unused_name(tp.checker, branch.result);
            branch.parameters = [tp.text(&name), handler.name];
        }
    }
    Some(handler)
}

/// Finds the branches whose result reads the error. False: something else reads
/// it too.
fn find_uses(
    tp: &mut TypeParser<'_>,
    handler: &TagHandler,
    used: &mut [bool],
    node: Node,
) -> bool {
    if !tp.is_name_of(node, handler.symbol) {
        return !node.for_each_child(|child| !find_uses(tp, handler, used, child));
    }
    if node == handler.refailed || handler.branches.iter().any(|branch| branch.tested == node) {
        return true;
    }
    for (branch, used) in handler.branches.iter().zip(used) {
        if branch.result.pos() <= node.pos() && node.end() <= branch.result.end() {
            *used = true;
            return true;
        }
    }
    false
}

/// `_`, `_0`, `_1`, ..: the first name that no value at `location` has.
fn unused_name(c: &mut Checker, location: Node) -> String {
    let symbols = c.get_symbols_in_scope_exported(location, SymbolFlags::VALUE);
    let used: Vec<String> = symbols
        .into_iter()
        .map(|symbol| c.symbol_to_string_exported(symbol))
        .collect();
    let mut name = "_".to_string();
    let mut i = 0;
    while used.contains(&name) {
        name = format!("_{i}");
        i += 1;
    }
    name
}
