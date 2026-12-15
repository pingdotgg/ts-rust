// Go: internal/rules/catch_to_or_else_succeed.go

use super::prelude::*;

/// CatchToOrElseSucceed suggests using Effect.orElseSucceed when a catch
/// handler only returns Effect.succeed.
pub static CATCH_TO_OR_ELSE_SUCCEED: Rule = Rule {
    name: "catchToOrElseSucceed",
    default_severity: Severity::Suggestion,
    codes: &[377095],
    only: None,
    check: Check::Steps(|ctx, step| {
        if catch_to_or_else_succeed(ctx.tp, step).is_some() {
            let name = catch_method_name(step.callee());
            ctx.report_node(step.callee(), diag::Effect_orElseSucceed_expresses_the_same_recovery_more_directly_than_Effect_0_followed_by_Effect_succeed_effect_catchToOrElseSucceed, &[name]);
        }
    }),
};

pub fn catch_to_or_else_succeed(tp: &mut TypeParser<'_>, step: Step) -> Option<Renamed> {
    let call = caught_with(tp, step, LazyExpressionFlags::THUNK);
    let argument = tp.argument_of(call, member!("succeed"));
    argument.is_some().then_some(Renamed {
        method: "orElseSucceed",
        parts: [(call, argument), Default::default()],
    })
}

/// What the handler of the step `Effect.catch(handler)` or
/// `Effect.catchAll(handler)` returns. Nil for another step.
pub fn caught_with(tp: &mut TypeParser<'_>, step: Step, flags: LazyExpressionFlags) -> Node {
    let callee = step.callee();
    if tp.is_effect_api(callee, member!("catch")) || tp.is_effect_api(callee, member!("catchAll"))
    {
        let handler = step.args().first().copied().unwrap_or(Node::NIL);
        lazy_expression(handler, flags)
    } else {
        Node::NIL
    }
}

/// The `catchAll` of the callee `Effect.catchAll`.
pub fn catch_method_name(callee: Node) -> &'static str {
    let name = method_of(callee);
    if name.is_some() { name.text() } else { "catch" }
}
