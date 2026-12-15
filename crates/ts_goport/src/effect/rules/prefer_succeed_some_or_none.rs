// Go: internal/rules/prefer_succeed_some_or_none.go

use super::prelude::*;

/// PreferSucceedSomeOrNone suggests using Effect.succeedSome and
/// Effect.succeedNone instead of Effect.succeed with an Option.
pub static PREFER_SUCCEED_SOME_OR_NONE: Rule = Rule {
    name: "preferSucceedSomeOrNone",
    default_severity: Severity::Suggestion,
    codes: &[377117],
    only: None,
    check: Check::Steps(|ctx, step| {
        if let Some(m) = prefer_succeed_some_or_none(ctx.tp, step) {
            ctx.report_node(step.callee(), diag::Effect_0_expresses_this_Option_success_value_directly_effect_preferSucceedSomeOrNone, &[m.method]);
        }
    }),
};

pub struct SucceedOption {
    pub method: &'static str,
    /// The value of `Option.some`, and its type arguments.
    pub value: Node,
    pub type_arguments: NodeList,
}

pub fn prefer_succeed_some_or_none(
    tp: &mut TypeParser<'_>,
    step: Step,
) -> Option<SucceedOption> {
    if !step.args().is_empty()
        || step.has_type_arguments()
        || !tp.is_effect_api(step.callee(), member!("succeed"))
    {
        return None;
    }
    let flow = step.flow();
    let Some(before) = (step.index() as usize).checked_sub(1) else {
        return is_option_none_call(tp, flow.subject_node()).then_some(SucceedOption {
            method: "succeedNone",
            value: Node::NIL,
            type_arguments: NodeList::NIL,
        });
    };
    let some = flow.transformations()[before];
    let is_some = some.args().is_empty() && tp.is_option_api(some.callee(), member!("some"));
    is_some.then(|| SucceedOption {
        method: "succeedSome",
        value: flow.transformation_input_node(before),
        type_arguments: some.type_arguments(),
    })
}

pub fn is_option_none_call(tp: &mut TypeParser<'_>, node: Node) -> bool {
    node.kind() == SyntaxKind::CallExpression
        && node.arguments().is_empty()
        && node.type_arguments().is_empty()
        && tp.is_option_api(node.expression(), member!("none"))
}
