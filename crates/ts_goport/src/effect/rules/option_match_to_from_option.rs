// Go: internal/rules/option_match_to_from_option.go

use super::prelude::*;

/// OptionMatchToFromOption suggests using Effect.fromOption when code makes an
/// effect of an Option by hand.
pub static OPTION_MATCH_TO_FROM_OPTION: Rule = Rule {
    name: "optionMatchToFromOption",
    default_severity: Severity::Suggestion,
    codes: &[377118],
    only: Some(EffectMajorVersion::V4),
    check: Check::File(|ctx| {
        for m in options_to_effects(ctx.tp, ctx.source_file) {
            ctx.report_node(m.at, diag::Effect_fromOption_expresses_this_Option_to_Effect_conversion_more_directly_than_Option_match_or_an_Option_tag_conditional_effect_optionMatchToFromOption, &[]);
        }
    }),
};

/// A place that makes an effect of an option by hand.
#[derive(Clone, Copy)]
pub struct OptionToEffect {
    pub at: Node,
    /// The step `Option.match(handlers)`. Nil: the conditional `node` on
    /// `option`.
    pub step: Step,
    pub node: Node,
    pub option: Node,
    pub effect_module: Node,
    /// The failure for no value, and whether it is the one of fromOption.
    pub failure: Node,
    pub default_failure: bool,
    pub can_fix: bool,
}

pub fn options_to_effects(tp: &mut TypeParser<'_>, sf: Node) -> Vec<OptionToEffect> {
    let mut found: Vec<OptionToEffect> = Vec::new();
    for step in tp.steps(sf) {
        let in_effect_fn = matches!(
            step.kind(),
            TransformationKind::EffectFn | TransformationKind::EffectFnUntraced
        );
        if step.args().len() == 1
            && !in_effect_fn
            && tp.is_option_api(step.callee(), member!("match"))
            && let Some(m) = match_handlers(tp, step)
        {
            found.push(m);
        }
    }
    for node in tp.nodes_of(sf, &[SyntaxKind::ConditionalExpression]) {
        found.extend(option_conditional(tp, node));
    }
    found
}

/// The handlers are `onSome: Effect.succeed` and `onNone: () => Effect.fail(x)`.
fn match_handlers(tp: &mut TypeParser<'_>, step: Step) -> Option<OptionToEffect> {
    let handlers = skip_parentheses(step.args()[0]);
    if handlers.kind() != SyntaxKind::ObjectLiteralExpression || handlers.properties().len() != 2 {
        return None;
    }
    let (mut on_none, mut on_some) = (Node::NIL, Node::NIL);
    for property in handlers.properties() {
        if property.kind() != SyntaxKind::PropertyAssignment
            || property.name().kind() != SyntaxKind::Identifier
        {
            return None;
        }
        match get_text_of_node(property.name()).as_str() {
            "onNone" => on_none = property.initializer(),
            "onSome" => on_some = property.initializer(),
            _ => return None,
        }
    }
    let (succeed, type_arguments, _) = tp.unwrap_identity_forwarder(on_some);
    if !type_arguments.nodes().is_empty() || !tp.is_effect_api(succeed, member!("succeed")) {
        return None;
    }
    let thunk = parse_lazy_expression(on_none, LazyExpressionFlags::THUNK)?;
    let fail = tp.effect_call(thunk.expression, member!("fail"));
    let can_fix = thunk.node.kind() == SyntaxKind::ArrowFunction;
    let from = (Node::NIL, Node::NIL);
    option_to_effect(tp, step.callee(), step, from, succeed, fail, can_fix)
}

/// `node` is `Option.isSome(option) ? Effect.succeed(option.value) :
/// Effect.fail(x)`, or the same with `Option.isNone`.
fn option_conditional(tp: &mut TypeParser<'_>, node: Node) -> Option<OptionToEffect> {
    let dispatch = parse_result_dispatch(node)?;
    let &[branch] = &*dispatch.branches else {
        return None;
    };
    let test = skip_parentheses(branch.subject);
    let args = test.arguments();
    if dispatch.fallback.is_nil()
        || branch.value.is_some()
        || args.len() != 1
        || !test.type_arguments().is_empty()
    {
        return None;
    }
    let (some, none) = if tp.is_option_api(test.expression(), member!("isSome")) {
        (branch.result, dispatch.fallback)
    } else if tp.is_option_api(test.expression(), member!("isNone")) {
        (dispatch.fallback, branch.result)
    } else {
        return None;
    };
    let option = skip_parentheses(args[0]);
    if option.kind() != SyntaxKind::Identifier {
        return None;
    }
    let succeed = tp.effect_call(some, member!("succeed"));
    let value = skip_parentheses(succeed.arguments().at(0));
    if value.kind() != SyntaxKind::PropertyAccessExpression
        || value.question_dot_token().is_some()
        || get_text_of_node(value.name()) != "value"
    {
        return None;
    }
    let symbol = tp.get_symbol_at_location(option);
    if symbol.is_nil() || !tp.refers_to(value.expression(), symbol) {
        return None;
    }
    let fail = tp.effect_call(none, member!("fail"));
    let from = (dispatch.node, option);
    let step = Step::NIL;
    option_to_effect(
        tp,
        test.expression(),
        step,
        from,
        succeed.expression(),
        fail,
        true,
    )
}

fn option_to_effect(
    tp: &mut TypeParser<'_>,
    at: Node,
    step: Step,
    (node, option): (Node, Node),
    succeed: Node,
    fail: Node,
    can_fix: bool,
) -> Option<OptionToEffect> {
    if fail.is_nil() {
        return None;
    }
    let mut effect_module = effect_module_expression(succeed);
    if effect_module.is_nil() {
        effect_module = effect_module_expression(fail.expression());
    }
    let failure = fail.arguments().at(0);
    let default_failure = is_default_no_such_element_error(tp, failure);
    Some(OptionToEffect {
        at,
        step,
        node,
        option,
        effect_module,
        failure,
        default_failure,
        can_fix,
    })
}

#[must_use]
pub fn is_synchronous_function(node: Node) -> bool {
    match node.kind() {
        SyntaxKind::FunctionExpression if node.asterisk_token().is_some() => false,
        SyntaxKind::FunctionExpression | SyntaxKind::ArrowFunction => {
            !get_combined_modifier_flags(node).intersects(ModifierFlags::ASYNC)
        }
        _ => false,
    }
}

/// The name `Effect` of `Effect.method`. Nil for another form.
#[must_use]
pub fn effect_module_expression(node: Node) -> Node {
    let node = skip_parentheses(node);
    let receiver = skip_parentheses(module_of(node));
    if receiver.kind() != SyntaxKind::Identifier || node.question_dot_token().is_some() {
        return Node::NIL;
    }
    receiver
}

fn is_default_no_such_element_error(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let node = skip_parentheses(node);
    node.kind() == SyntaxKind::NewExpression
        && node.type_arguments().is_empty()
        && node.arguments().is_empty()
        && tp.is_cause_api(node.expression(), member!("NoSuchElementError"))
}
