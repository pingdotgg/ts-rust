//! Port of Effect-TS/tsgo `internal/refactors/toggle_pipe_style.go`.

use crate::effect::ls::prelude::*;

/// `pipe(x, f)` becomes `x.pipe(f)`, and the other way.
pub static TOGGLE_PIPE_STYLE: Refactor = Refactor {
    kind: "togglePipeStyle",
    run: |ctx| {
        let sf = ctx.source_file;
        let text_of = |node| get_source_text_of_node_from_source_file(sf, node, false);
        for node in ctx.enclosing() {
            let Some(pipe) = ctx.tp.parse_pipe_call(node) else {
                continue;
            };
            let steps: Vec<String> = pipe.args().iter().map(|&step| text_of(step)).collect();
            let steps = steps.join(", ");
            let subject = text_of(pipe.subject());
            let (description, new) = match pipe.kind() {
                TransformationKind::Pipe => {
                    let t = ctx.tp.get_type_at_location(pipe.subject());
                    if !ctx.tp.pipe_accepts_functions(t, pipe.args().len()) {
                        continue;
                    }
                    (
                        "Rewrite as X.pipe(Y, Z, ...)",
                        format!("{subject}.pipe({steps})"),
                    )
                }
                TransformationKind::Pipeable => {
                    let comma = if pipe.args().is_empty() { "" } else { ", " };
                    let new = format!("pipe({subject}{comma}{steps})");
                    ("Rewrite as pipe(X, Y, Z, ...)", new)
                }
                _ => continue,
            };
            let range = ctx.lsp_range_of(node);
            ctx.action(description, &mut |tracker| {
                tracker.replace_range_with_text(sf, range, &new);
            });
            return;
        }
    },
};
