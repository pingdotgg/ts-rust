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
            let name = catch_name(ctx.tp, step.callee());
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
    let result = lazy_expression(step.args().at(0), flags);
    if result.is_nil() || catch_name(tp, step.callee()).is_empty() {
        return Node::NIL;
    }
    result
}

/// `catch` or `catchAll` when `callee` is this function, by any name. Empty for
/// another one.
pub fn catch_name(tp: &mut TypeParser<'_>, callee: Node) -> &'static str {
    if tp.is_effect_api(callee, member!("catch")) {
        "catch"
    } else if tp.is_effect_api(callee, member!("catchAll")) {
        "catchAll"
    } else {
        ""
    }
}
