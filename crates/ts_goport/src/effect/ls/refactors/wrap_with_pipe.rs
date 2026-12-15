//! Port of Effect-TS/tsgo `internal/refactors/wrap_with_pipe.go`.

use crate::effect::ls::prelude::*;

// Go: refactors/wrap_with_pipe.go:9 WrapWithPipe
pub static WRAP_WITH_PIPE: Refactor = Refactor {
    kind: "wrapWithPipe",
    run: run_wrap_with_pipe,
};

// Go: refactors/wrap_with_pipe.go:16 runWrapWithPipe
fn run_wrap_with_pipe(ctx: &mut ActionContext<'_, '_>) {
    // Only applicable when the selection is non-empty.
    if ctx.span.pos() == ctx.span.end() {
        return;
    }

    let start_pos = ctx.byte_pos_to_lsp_position(ctx.span.pos());
    let end_pos = ctx.byte_pos_to_lsp_position(ctx.span.end());

    let sf = ctx.source_file;
    ctx.action("Wrap with pipe", &mut |tracker| {
        tracker.insert_text(sf, start_pos, "pipe(");
        tracker.insert_text(sf, end_pos, ")");
    });
}
