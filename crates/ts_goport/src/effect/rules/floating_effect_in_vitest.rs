// Go: internal/rules/floating_effect_in_vitest.go

use super::prelude::*;

pub static FLOATING_EFFECT_IN_VITEST: Rule = Rule {
    name: "floatingEffectInVitest",
    default_severity: Severity::Error,
    codes: &[377105],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, call| {
        let Some(first) = first_callback(ctx.tp, call.expression()) else {
            return;
        };
        let mut callbacks = call.arguments().into_iter().skip(first);
        if let Some(callback) = callbacks.find(|&callback| returns_effect(ctx.tp, callback)) {
            let body = lazy_expression(callback, LazyExpressionFlags::ALLOW_ASYNC);
            let place = if body.is_some() { body } else { callback };
            ctx.report_node(place, diag::This_Vitest_callback_returns_an_Effect_that_Vitest_does_not_run_Use_an_Effect_aware_test_API_or_run_the_Effect_with_Effect_runPromise_effect_floatingEffectInVitest, &[]);
        }
    }),
};

static HOOKS: [ExportMember; 6] = [
    ExportMember::new("afterAll"),
    ExportMember::new("afterEach"),
    ExportMember::new("aroundAll"),
    ExportMember::new("aroundEach"),
    ExportMember::new("beforeAll"),
    ExportMember::new("beforeEach"),
];

/// The number of the first argument that can be a callback: 1 for `test`, 0 for
/// `beforeAll`. None: Vitest does not call the arguments.
fn first_callback(tp: &mut TypeParser<'_>, callee: Node) -> Option<usize> {
    const CHANGES: &[&str] = &[
        "concurrent",
        "each",
        "fails",
        "for",
        "only",
        "prop",
        "runIf",
        "sequential",
        "skip",
        "skipIf",
        "todo",
    ];
    let mut node = skip_parentheses(callee);
    // `["skip", "effect"]` for `it.effect.skip`.
    let mut members: Vec<&str> = Vec::new();
    let mut is_of_effect = false;
    let is_hook = |name: &str| HOOKS.iter().any(|hook| hook.name == name);
    loop {
        // PERF: nearly no call is one of these.
        if tp.is_of_packages(node) {
            if tp.is_vitest_api(node, member!("it")) || tp.is_vitest_api(node, member!("test")) {
                break;
            }
            if tp.is_effect_vitest_api(node, member!("it")) {
                is_of_effect = true;
                break;
            }
            if HOOKS.iter().any(|hook| tp.is_vitest_api(node, hook)) {
                return members.is_empty().then_some(0);
            }
        }
        node = match node.kind() {
            SyntaxKind::PropertyAccessExpression => {
                let name = node.name().text();
                // With another name the answer is no, whatever is before it.
                if !CHANGES.contains(&name) && !is_hook(name) {
                    return None;
                }
                members.push(name);
                node.expression()
            }
            SyntaxKind::CallExpression => node.expression(),
            SyntaxKind::TaggedTemplateExpression => node.tag(),
            _ => return None,
        };
        node = skip_parentheses(node);
    }
    let knows_effects = |name: &&str| ["effect", "live", "scoped", "scopedLive"].contains(name);
    if is_of_effect && members.last().is_some_and(knows_effects) {
        return None;
    }
    if let [member] = *members
        && is_hook(member)
    {
        return Some(0);
    }
    members
        .iter()
        .all(|member| CHANGES.contains(member))
        .then_some(1)
}

fn returns_effect(tp: &mut TypeParser<'_>, callback: Node) -> bool {
    let t = tp.get_type_at_location(callback);
    if t.is_nil() {
        return false;
    }
    if tp.member_returns(t, &mut |tp, returned| has_effect(tp, returned, true)) {
        return true;
    }
    let body = lazy_expression(callback, LazyExpressionFlags::ALLOW_ASYNC);
    let t = tp.get_type_at_location(body);
    has_effect(tp, t, true)
}

/// `t` is an Effect, or a promise of one.
fn has_effect(tp: &mut TypeParser<'_>, t: TypeId, or_promise: bool) -> bool {
    tp.unroll_union_members(t).into_iter().any(|member| {
        tp.strict_is_effect_type(member)
            || or_promise && tp.is_of_kind(member, EffectKind::Promise) && {
                let mut arguments = tp.checker.get_type_arguments(member).into_iter();
                arguments.any(|argument| has_effect(tp, argument, false))
            }
    })
}
