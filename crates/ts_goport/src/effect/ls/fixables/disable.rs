//! Port of Effect-TS/tsgo `internal/fixables/disable.go`.

use crate::effect::ls::prelude::*;
use crate::effect::rule::code_to_rule_name;
use crate::effect::rules;

// Go: fixables/disable.go:17 EffectDisable
/// The actions that turn a rule off for the line and for the file.
// PORT: Go's comment (disable.go:16) says the file action inserts a
// `skip-file` directive; its code (`createDisableFileAction`) inserts
// `{ruleName}:off`, which this port does.
pub static EFFECT_DISABLE: Fixable = Fixable {
    error_codes: &[],
    fix_ids: &["effectDisableNextLine", "effectDisableFile"],
    fix: Fix::File(disable),
};

// Go: fixables/disable.go:26 runEffectDisable
fn disable(ctx: &mut ActionContext<'_, '_>) {
    let rule = code_to_rule_name(rules::ALL, ctx.error_code);
    if rule.is_empty() {
        return;
    }
    let sf = ctx.source_file;
    let text = source_file_text(sf);

    // The line of the diagnostic, and its indentation.
    let before = usize::try_from(ctx.span.pos()).ok();
    let before = before
        .and_then(|pos| text.as_bytes().get(..pos))
        .unwrap_or_default();
    let line = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let indented = text.as_bytes()[line..].iter();
    let indent = indented.take_while(|&&b| b == b' ' || b == b'\t').count();
    let indent = &text[line..line + indent];
    let mut at_line = ctx.byte_pos_to_lsp_position(line as i32);
    // The text has the whole indentation.
    at_line.character = 0;

    let description = format!("Disable {rule} for this line");
    ctx.action(&description, &mut |tracker| {
        let text = format!("{indent}// @effect-diagnostics-next-line {rule}:off\n");
        tracker.insert_text(sf, at_line, &text);
    });
    let description = format!("Disable {rule} for entire file");
    let at_start = ctx.byte_pos_to_lsp_position(0);
    ctx.action(&description, &mut |tracker| {
        tracker.insert_text(
            sf,
            at_start,
            &format!("/** @effect-diagnostics {rule}:off */\n"),
        );
    });
}
