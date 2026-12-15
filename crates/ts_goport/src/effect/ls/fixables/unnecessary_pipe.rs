//! Port of Effect-TS/tsgo `internal/fixables/unnecessary_pipe.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rules::unnecessary_pipe::subject_of_empty_pipe;

pub static UNNECESSARY_PIPE_FIX: Fixable = Fixable {
    error_codes: &[377013],
    fix_ids: &["unnecessaryPipe_fix"],
    fix: Fix::Nodes(&[SyntaxKind::CallExpression], |ctx, node| {
        let subject = subject_of_empty_pipe(ctx.tp, node);
        if subject.is_some() && ctx.touches(node) {
            ctx.action("Remove the pipe call", &mut |tracker| {
                tracker.keep_part(node, subject)
            });
        }
    }),
};
