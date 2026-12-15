//! Port of Effect-TS/tsgo `internal/fixables/run_of_exit_to_run_exit.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::run_of_exit_to_run_exit::runs_of_exit;

pub static RUN_OF_EXIT_TO_RUN_EXIT_FIX: Fixable = Fixable {
    error_codes: &[377123],
    fix_ids: &["runOfExitToRunExit_fix"],
    fix: Fix::File(|ctx| {
        for m in runs_of_exit(ctx.tp, ctx.source_file) {
            let description = format!("Replace with Effect.{}", m.new_name);
            if ctx.touches(m.at)
                && ctx.action(&description, &mut |tracker| {
                    if remove_exit(tracker, ctx.source_file, m.exit) {
                        tracker.rename_effect_method(m.runner, m.new_name);
                    }
                })
            {
                return;
            }
        }
    }),
};

/// Takes the step `Effect.exit` out of its flow. False when that is not
/// possible.
fn remove_exit(tracker: &mut Tracker, sf: Node, exit: Step) -> bool {
    let callee = exit.callee();
    let whole = |tracker: &mut Tracker, call: Node, subject: Node| {
        let subject = tracker.node_factory().deep_clone_node(subject);
        tracker.replace(call, subject);
        true
    };
    let first_argument = match exit.kind() {
        TransformationKind::DataFirst | TransformationKind::DataLast | TransformationKind::Call => {
            // `Effect.exit(effect)`
            let call = callee.parent();
            return call.kind() == SyntaxKind::CallExpression
                && call.expression() == callee
                && call.arguments().len() == 1
                && whole(tracker, call, call.arguments().get(0));
        }
        TransformationKind::Pipe => 1,
        TransformationKind::Pipeable => 0,
        _ => return false,
    };
    // The call of `pipe` that has the step as an argument.
    let mut argument = callee;
    let (call, index) = loop {
        let parent = argument.parent();
        if parent.is_nil() {
            return false;
        }
        if parent.kind() == SyntaxKind::CallExpression {
            let index = parent
                .arguments()
                .iter()
                .position(|other| other == argument);
            if let Some(index) = index {
                break (parent, index);
            }
        }
        argument = parent;
    };
    let arguments = call.arguments();
    if arguments.len() == first_argument + 1 {
        let subject = if first_argument == 1 {
            arguments.get(0)
        } else {
            module_of(call.expression())
        };
        return subject.is_some() && whole(tracker, call, subject);
    }
    let start = |i| get_token_pos_of_node(arguments.get(i), sf, false);
    let range = if index < arguments.len() - 1 {
        TextRange::new(start(index), start(index + 1))
    } else if index > 0 {
        TextRange::new(arguments.get(index - 1).end(), arguments.get(index).end())
    } else {
        return false;
    };
    tracker.delete_range(sf, range);
    true
}
