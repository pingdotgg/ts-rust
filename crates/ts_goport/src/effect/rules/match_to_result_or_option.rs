// Go: internal/rules/match_to_result_or_option.go

use super::prelude::*;

/// MatchToResultOrOption suggests using Effect.result, Effect.option or
/// Effect.either when handlers only wrap the value and the error.
pub static MATCH_TO_RESULT_OR_OPTION: Rule = Rule {
    name: "matchToResultOrOption",
    default_severity: Severity::Suggestion,
    codes: &[377175],
    only: None,
    // One time for each flow: all matches in it come before the other pattern.
    check: Check::AllSteps(|ctx, step| {
        if step.index() != 0 {
            return;
        }
        for find in [wrapped_match, wrapped_map_and_catch] {
            for step in step.flow().transformations() {
                if let Some((last, method, source)) = find(ctx.tp, step) {
                    ctx.report_node(last.callee(), diag::Effect_0_reifies_the_outcome_directly_these_Effect_1_handlers_only_wrap_the_value_and_the_error_effect_matchToResultOrOption, &[method, source]);
                }
            }
        }
    }),
};

/// The last step of the pattern, the function that does the same, and the names
/// of the functions that the pattern has.
type Found = (Step, &'static str, &'static str);

/// What a function wraps its argument in: the function of the Effect module for
/// this container, and whether the argument is an error.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Wrapper {
    method: &'static str,
    of_error: bool,
}

const fn wrapper(method: &'static str, of_error: bool) -> Wrapper {
    Wrapper { method, of_error }
}

/// `Option.none` drops the error.
const NONE: Wrapper = wrapper("option", true);

static CONSTRUCTORS: [(&Module, ExportMember, Wrapper); 6] = [
    (
        &RESULT,
        ExportMember::new("succeed"),
        wrapper("result", false),
    ),
    (&RESULT, ExportMember::new("fail"), wrapper("result", true)),
    (&OPTION, ExportMember::new("some"), wrapper("option", false)),
    (&OPTION, ExportMember::new("none"), NONE),
    (
        &EITHER,
        ExportMember::new("right"),
        wrapper("either", false),
    ),
    (&EITHER, ExportMember::new("left"), wrapper("either", true)),
];

/// `Effect.match({ onFailure: Result.fail, onSuccess: Result.succeed })`, or
/// `Effect.matchEffect` with an `Effect.succeed` in both handlers.
fn wrapped_match(tp: &mut TypeParser<'_>, step: Step) -> Option<Found> {
    let (source, classify): (_, fn(&mut TypeParser<'_>, Node) -> Option<Wrapper>) =
        if tp.step_calls(step, 1, member!("match")) {
            ("match", wrapper_of)
        } else if tp.step_calls(step, 1, member!("matchEffect")) {
            ("matchEffect", succeeding_wrapper_of)
        } else {
            return None;
        };
    let handlers = skip_parentheses(step.args()[0]);
    if handlers.kind() != SyntaxKind::ObjectLiteralExpression || handlers.properties().len() != 2 {
        return None;
    }
    let mut handler = |name| classify(tp, object_literal_property_initializer(handlers, name));
    let on_failure = handler("onFailure")?;
    let on_success = handler("onSuccess")?;
    Some((step, common_method(on_failure, on_success)?, source))
}

/// `Effect.map(Option.some)` and then `Effect.catch(() =>
/// Effect.succeed(Option.none()))`.
fn wrapped_map_and_catch(tp: &mut TypeParser<'_>, map: Step) -> Option<Found> {
    if !tp.step_calls(map, 1, member!("map")) {
        return None;
    }
    let steps = map.flow().transformations();
    let &catch = steps.get(map.index() as usize + 1)?;
    let source = if tp.step_calls(catch, 1, member!("catch")) {
        "map/catch"
    } else if tp.step_calls(catch, 1, member!("catchAll")) {
        "map/catchAll"
    } else {
        return None;
    };
    let on_success = wrapper_of(tp, map.args()[0])?;
    let on_failure = succeeding_wrapper_of(tp, catch.args()[0])?;
    Some((catch, common_method(on_failure, on_success)?, source))
}

fn common_method(on_failure: Wrapper, on_success: Wrapper) -> Option<&'static str> {
    let is_pair =
        on_failure.of_error && !on_success.of_error && on_failure.method == on_success.method;
    is_pair.then_some(on_success.method)
}

fn constructor(tp: &mut TypeParser<'_>, node: Node) -> Option<Wrapper> {
    let mut constructors = CONSTRUCTORS.iter();
    let found = constructors.find(|(module, member, _)| tp.is_api(node, module, member));
    found.map(|&(_, _, wrapper)| wrapper)
}

/// `Result.fail`, `(x) => Result.fail(x)` or `() => Option.none()`.
// Go: rules/match_to_result_or_option.go reifyingHandler
fn wrapper_of(tp: &mut TypeParser<'_>, handler: Node) -> Option<Wrapper> {
    let (target, type_arguments, _) = tp.unwrap_identity_forwarder(handler);
    if let Some(wrapper) = constructor(tp, target) {
        return type_arguments.nodes().is_empty().then_some(wrapper);
    }
    let lazy = parse_handler(handler)?;
    is_none_call(tp, lazy.expression).then_some(NONE)
}

/// `(x) => Effect.succeed(Result.fail(x))` or
/// `() => Effect.succeed(Option.none())`.
// Go: rules/match_to_result_or_option.go succeedReifyingHandler
fn succeeding_wrapper_of(tp: &mut TypeParser<'_>, handler: Node) -> Option<Wrapper> {
    let lazy = parse_handler(handler)?;
    let flow = tp.longest_piping_flow_at(lazy.expression, false)?;
    let steps = flow.transformations();
    let (&succeed, before) = steps.split_last()?;
    let is_plain = |step: Step| step.args().is_empty() && !step.has_type_arguments();
    let wrapper = match before {
        [] if is_none_call(tp, flow.subject_node()) => NONE,
        &[wrap] if is_plain(wrap) => {
            let parameter = tp.get_symbol_at_location(lazy.params.at(0).name());
            if !tp.refers_to(flow.subject_node(), parameter) {
                return None;
            }
            constructor(tp, wrap.callee()).filter(|&wrapper| wrapper != NONE)?
        }
        _ => return None,
    };
    (is_plain(succeed) && tp.is_effect_api(succeed.callee(), member!("succeed"))).then_some(wrapper)
}

/// A function with one plain parameter or none.
fn parse_handler(handler: Node) -> Option<ParsedLazyExpression> {
    let lazy = parse_lazy_expression(handler, LazyExpressionFlags::AT_MOST_ONE_PARAMETER)?;
    lazy.params.iter().all(is_plain_parameter).then_some(lazy)
}

/// `Option.none()`, also with type arguments.
fn is_none_call(tp: &mut TypeParser<'_>, node: Node) -> bool {
    let call = call_in(node);
    call.is_some()
        && call.arguments().is_empty()
        && tp.is_option_api(call.expression(), member!("none"))
}
