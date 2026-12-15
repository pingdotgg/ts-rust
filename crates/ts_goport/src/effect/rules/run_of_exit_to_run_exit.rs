// Go: internal/rules/run_of_exit_to_run_exit.go

use super::prelude::*;

/// RunOfExitToRunExit suggests using Effect.runPromiseExit when
/// Effect.runPromise runs an effect that ends in Effect.exit.
pub static RUN_OF_EXIT_TO_RUN_EXIT: Rule = Rule {
    name: "runOfExitToRunExit",
    default_severity: Severity::Suggestion,
    codes: &[377123],
    only: None,
    check: Check::File(|ctx| {
        for m in runs_of_exit(ctx.tp, ctx.source_file) {
            ctx.report_node(m.at, diag::Effect_0_of_Effect_exit_re_implements_Effect_1_Use_the_dedicated_Exit_runner_directly_effect_runOfExitToRunExit, &[m.name, m.new_name]);
        }
    }),
};

#[derive(Clone, Copy)]
pub struct RunOfExit {
    pub at: Node,
    /// The step `Effect.exit`. The fix fills it in.
    pub exit: Step,
    /// The reference to the runner, and the names of the old and the new one.
    pub runner: Node,
    pub name: &'static str,
    pub new_name: &'static str,
}

pub fn runs_of_exit(tp: &mut TypeParser<'_>, sf: Node) -> Vec<RunOfExit> {
    let mut found: Vec<RunOfExit> = Vec::new();
    let mut add = |tp: &mut TypeParser<'_>, exit: Step, callee: Node| {
        if let Some(run) = exit_runner(tp, callee)
            && tp.step_calls(exit, 0, member!("exit"))
            && found.iter().all(|other| other.at != run.at)
        {
            found.push(RunOfExit { exit, ..run });
        }
    };
    for flow in tp.piping_flows(sf, false) {
        for pair in flow.transformations().windows(2) {
            add(tp, pair[0], pair[1].callee());
        }
    }
    for node in tp.nodes_of(sf, &[SyntaxKind::CallExpression]) {
        if !node.arguments().is_empty()
            && exit_runner(tp, node.expression()).is_some()
            && let Some(flow) = tp.longest_piping_flow_at(node.arguments().get(0), false)
            && let Some(&last) = flow.transformations().last()
        {
            add(tp, last, node.expression());
        }
    }
    crate::gostd::slices::stable_sort_by(&mut found, |a, b| {
        let start = |node| get_error_range_for_node(sf, node).pos();
        start(a.at).cmp(&start(b.at))
    });
    found
}

/// `callee` is `Effect.runPromise` or `Effect.runPromiseWith(services)`.
fn exit_runner(tp: &mut TypeParser<'_>, callee: Node) -> Option<RunOfExit> {
    let runner = if callee.kind() == SyntaxKind::CallExpression {
        callee.expression()
    } else {
        callee
    };
    let (name, new_name) = if tp.is_effect_api(runner, member!("runPromise")) {
        ("runPromise", "runPromiseExit")
    } else if tp.is_effect_api(runner, member!("runPromiseWith")) {
        ("runPromiseWith", "runPromiseExitWith")
    } else {
        return None;
    };
    let at = if method_of(runner).is_some() {
        runner
    } else {
        callee
    };
    Some(RunOfExit {
        at,
        exit: Step::NIL,
        runner,
        name,
        new_name,
    })
}
