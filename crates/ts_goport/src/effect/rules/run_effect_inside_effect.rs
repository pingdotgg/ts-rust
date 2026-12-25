// Go: internal/rules/run_effect_inside_effect.go

use super::prelude::*;

static RUNNERS: [ExportMember; 6] = [
    ExportMember::new("runSync"),
    ExportMember::new("runSyncExit"),
    ExportMember::new("runPromise"),
    ExportMember::new("runPromiseExit"),
    ExportMember::new("runFork"),
    ExportMember::new("runCallback"),
];

/// RunEffectInsideEffect detects `Effect.run*` in an Effect generator, and
/// `NodeRuntime.runMain` in anything that an Effect runs.
pub static RUN_EFFECT_INSIDE_EFFECT: Rule = Rule {
    name: "runEffectInsideEffect",
    default_severity: Severity::Suggestion,
    codes: &[377024, 377025, 377074, 377160],
    only: None,
    check: Check::Steps(|ctx, step| {
        let (callee, node) = (step.callee(), step.flow().node());
        let text = |ctx: &RuleContext<'_, '_>| {
            get_source_text_of_node_from_source_file(ctx.source_file, callee, false)
        };
        if ctx.tp.is_platform_api(callee, member!("runMain")) {
            if is_in_effect(ctx.tp, node) {
                let text = text(ctx);
                ctx.report_node(callee, diag::X_0_is_called_inside_an_existing_Effect_context_and_starts_a_separate_root_runtime_that_the_surrounding_Effect_does_not_own_Return_the_Effect_instead_and_call_0_once_at_the_application_entry_point_effect_runEffectInsideEffect, &[&text]);
            }
            return;
        }
        let Some(run) = run_in_generator(ctx.tp, callee, node) else {
            return;
        };
        let message = if !run.in_function {
            diag::X_0_is_called_inside_an_existing_Effect_context_Here_the_inner_Effect_can_be_used_directly_effect_runEffectInsideEffect
        } else if ctx.tp.supported_effect_version() == EffectMajorVersion::V4 {
            diag::X_0_is_called_inside_an_Effect_with_a_separate_services_invocation_In_this_context_child_Effects_run_with_the_surrounding_services_which_can_be_accessed_through_Effect_context_and_Effect_1_With_effect_runEffectInsideEffect
        } else {
            diag::X_0_is_called_inside_an_Effect_with_a_separate_runtime_invocation_In_this_context_run_child_Effects_with_the_surrounding_runtime_which_can_be_accessed_through_Effect_runtime_and_Runtime_1_effect_runEffectInsideEffect
        };
        let text = text(ctx);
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

/// `node` or something around it runs in an Effect, such as the function of
/// `Effect.sync`.
fn is_in_effect(tp: &mut TypeParser<'_>, mut node: Node) -> bool {
    while node.is_some() && tp.get_effect_context_flags(node) == EffectContextFlags::NONE {
        node = node.parent();
    }
    node.is_some()
}

/// `callee` runs an effect, and `node`, the expression that calls it, is in an
/// Effect generator.
pub fn run_in_generator(
    tp: &mut TypeParser<'_>,
    callee: Node,
    node: Node,
) -> Option<RunInGenerator> {
    let mut runners = RUNNERS.iter();
    let runner = runners.find(|&runner| tp.is_effect_api(callee, runner))?;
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
