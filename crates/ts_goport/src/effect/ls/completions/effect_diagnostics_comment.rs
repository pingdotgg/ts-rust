//! What can follow an `@` in a comment. Port of Effect-TS/tsgo
//! `internal/completions/effect_diagnostics_comment.go`,
//! `effect_codegens_comment.go` and `effect_jsdoc_comment.go`.

use crate::effect::ls::completion::CompletionContext;
use crate::effect::{codegens, rules};
use crate::ls::prelude::*;

pub fn complete_comment(ctx: &mut CompletionContext<'_, '_>) {
    let Some(at) = find_comment_at(ctx) else {
        return;
    };
    let range = ctx.range_to_cursor(at);
    let mut add = |label: &str, more: &str| {
        let kind = lsproto::CompletionItemKind::CONSTANT;
        let snippet = [label, more].concat();
        ctx.add(range, kind, label.to_string(), snippet, None);
    };
    let rules = one_of(rules::ALL.iter().map(|rule| rule.name).collect());
    let rules = format!(" {rules}:${{2|off,warning,error,message,suggestion|}}$0");
    add("@effect-diagnostics", &rules);
    add("@effect-diagnostics-next-line", &rules);
    let codegens = one_of(codegens::ALL.iter().map(|codegen| codegen.name).collect());
    add("@effect-codegens", &format!(" {codegens} $0"));
    add("@effect-identifier", "");
}

/// The part of a snippet that lets the user take one of the names.
fn one_of(mut names: Vec<&str>) -> String {
    crate::gostd::slices::stable_sort_by(&mut names, Ord::cmp);
    format!("${{1|{}|}}", names.join(","))
}

// Go: completions/effect_diagnostics_comment.go:23 commentAtRegex
/// commentAtRegex matches `//`, `/*`, or `/**` followed by optional whitespace and `@` at end of string.
/// Returns the byte offset of the `@` (Go `loc[4]` of
/// `FindStringSubmatchIndex`), or None when there is no match.
// PORT: Go `regexp.MustCompile(`(//|/\*\*?)\s*(@)\s*$`)`. The Go regexp port
// (`gostd::regexp`) has no capture positions, so this matches by hand. RE2
// `\s` is `[\t\n\f\r ]` and `$` (no `m` flag) is the end of the text. The
// `@` group cannot hold `\s`, and the final `\s*$` takes only the trailing
// whitespace, so a match exists only when the last byte that is not `\s` is
// `@` and the text before it, without its trailing `\s`, ends with the
// opener (`//`, `/*` or `/**`). The `@` group then starts at that byte. The
// match runs on bytes, as Go's `sourceText[:ctx.Position]` does.
fn comment_at_regex_find(text_before_cursor: &[u8]) -> Option<usize> {
    let is_space = |b: &u8| matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ');
    let at = text_before_cursor.iter().rposition(|b| !is_space(b))?;
    if text_before_cursor[at] != b'@' {
        return None;
    }
    let opener_end = text_before_cursor[..at]
        .iter()
        .rposition(|b| !is_space(b))
        .map_or(0, |i| i + 1);
    let before = &text_before_cursor[..opener_end];
    if before.ends_with(b"//") || before.ends_with(b"/*") || before.ends_with(b"/**") {
        return Some(at);
    }
    None
}

/// Go `sourceText[:ctx.Position]` as bytes, then `commentAtRegex.FindStringSubmatchIndex`:
/// the byte offset of the `@` group start, or None.
// PORT: Go's slice panics on a position past the text; the LSP converter
// never gives one, and the port clamps instead of panicking.
fn find_comment_at(ctx: &CompletionContext<'_, '_>) -> Option<i32> {
    let source_text = source_file_text(ctx.source_file);
    let bytes = source_text.as_bytes();
    let end = usize::try_from(ctx.position).unwrap_or(0).min(bytes.len());
    comment_at_regex_find(&bytes[..end]).map(|at| i32::try_from(at).unwrap_or(i32::MAX))
}

#[cfg(test)]
mod tests {
    use super::comment_at_regex_find;

    // The hand match against Go's `(//|/\*\*?)\s*(@)\s*$` on the texts of the
    // Go comment tests and a few edge cases (Go `loc[4]`, or no match).
    #[test]
    fn comment_at_matches_the_go_pattern() {
        let cases: &[(&str, Option<usize>)] = &[
            ("// @", Some(3)),
            ("/* @", Some(3)),
            ("/** @", Some(4)),
            ("//  @  ", Some(4)),
            ("const x = 1\n// @", Some(15)),
            ("//@", Some(2)),
            ("/*@\n\t ", Some(2)),
            ("// some comment without at", None),
            ("const x = @", None),
            ("@", None),
            ("", None),
            ("/ @", None),
            ("*/ @", None),
            ("x** @", None),
            ("// @ x", None),
            ("// @@", None),
            ("// @ // @", Some(8)),
            ("// \u{b}@", None),
        ];
        for &(text, want) in cases {
            assert_eq!(
                comment_at_regex_find(text.as_bytes()),
                want,
                "text {text:?}"
            );
        }
    }
}
