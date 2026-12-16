// Go: internal/rules/run_effect_inside_effect.go

use super::prelude::*;

static RUNNERS: [ExportMember; 4] = [
    ExportMember::new("runSync"),
    ExportMember::new("runPromise"),
    ExportMember::new("runFork"),
    ExportMember::new("runCallback"),
];

/// RunEffectInsideEffect detects `Effect.run*` in an Effect generator.
pub static RUN_EFFECT_INSIDE_EFFECT: Rule = Rule {
    name: "runEffectInsideEffect",
    default_severity: Severity::Suggestion,
    codes: &[377024, 377025, 377074],
    only: None,
    check: Check::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        let Some(run) = run_in_generator(ctx.tp, node) else {
            return;
        };
        let message = if !run.in_function {
            diag::X_0_is_called_inside_an_existing_Effect_context_Here_the_inner_Effect_can_be_used_directly_effect_runEffectInsideEffect
        } else if ctx.tp.supported_effect_version() == EffectMajorVersion::V4 {
            diag::X_0_is_called_inside_an_Effect_with_a_separate_services_invocation_In_this_context_child_Effects_run_with_the_surrounding_services_which_can_be_accessed_through_Effect_context_and_Effect_1_With_effect_runEffectInsideEffect
        } else {
            diag::X_0_is_called_inside_an_Effect_with_a_separate_runtime_invocation_In_this_context_run_child_Effects_with_the_surrounding_runtime_which_can_be_accessed_through_Effect_runtime_and_Runtime_1_effect_runEffectInsideEffect
        };
        let callee = node.expression();
        let text = get_source_text_of_node_from_source_file(ctx.source_file, callee, false);
        let arguments = [&text[..], run.method];
        let count = if run.in_function { 2 } else { 1 };
        ctx.report_node(callee, message, &arguments[..count]);
    }),
};

pub struct RunInGenerator {
    /// The name of the function that runs the effect.
    pub method: &'static str,
    pub generator: Node,
    /// The call is in another function in the generator.
    pub in_function: bool,
}

/// The call `node` runs an effect in an Effect generator.
pub fn run_in_generator(tp: &mut TypeParser<'_>, node: Node) -> Option<RunInGenerator> {
    if node.arguments().is_empty() {
        return None;
    }
    let mut runners = RUNNERS.iter();
    let runner = runners.find(|&runner| tp.is_effect_api(node.expression(), runner))?;
    let mut generator = tp.get_effect_yield_generator_function(node);
    let mut around = node.parent();
    while generator.is_nil() && around.is_some() {
        let flags = tp.get_effect_context_flags(around);
        if flags.intersects(EffectContextFlags::CAN_YIELD_EFFECT) {
            generator = tp.get_effect_yield_generator_function(around);
        }
        around = around.parent();
    }
    let body = generator.body();
    if body.kind() != SyntaxKind::Block || body.statements().is_empty() {
        return None;
    }
    Some(RunInGenerator {
        method: runner.name,
        generator,
        in_function: get_containing_function(node) != generator,
    })
}
