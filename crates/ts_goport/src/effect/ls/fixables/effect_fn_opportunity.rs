//! Port of Effect-TS/tsgo `internal/fixables/effect_fn_opportunity.go`.

use crate::astnav::get_token_at_position;
use crate::effect::ls::prelude::*;
use crate::effect::rules::effect_fn_opportunity::{EffectFnForm, FUNCTIONS, forms};
use crate::frontend::scanner::new_scanner;
use crate::gostd::strconv;
use crate::ls::utilities::{go_check_slice_bounds, go_text_slice};
use crate::lsp::lsproto;
use rustc_hash::FxHashSet;

pub static EFFECT_FN_OPPORTUNITY_FIX: Fixable = Fixable {
    error_codes: &[377047],
    fix_ids: &[
        "effectFnOpportunity_toEffectFnWithSpan",
        "effectFnOpportunity_toEffectFnUntraced",
        "effectFnOpportunity_toEffectFnNoSpan",
        "effectFnOpportunity_toEffectFnSpanInferred",
        "effectFnOpportunity_toEffectFnSpanSuggested",
    ],
    fix: Fix::File(|ctx| {
        for node in ctx.tp.nodes_of(ctx.source_file, FUNCTIONS) {
            let Some(function) = ctx.tp.parse_effect_fn_opportunity(node) else {
                continue;
            };
            if !ctx.touches(function.reported()) {
                continue;
            }
            for form in forms(ctx.options, &function) {
                let description = if form.keeps_span {
                    "Convert to Effect.fn (with span from withSpan)".to_string()
                } else if form.method == "fnUntraced" {
                    "Convert to Effect.fnUntraced".to_string()
                } else if form.new_span.is_empty() {
                    "Convert to Effect.fn (no span)".to_string()
                } else {
                    format!("Convert to Effect.fn(\"{}\")", form.new_span)
                };
                ctx.action(&description, &mut |tracker| {
                    write_effect_fn(ctx, tracker, &function, &form);
                });
            }
            return;
        }
    }),
};

// Go: fixables/effect_fn_opportunity.go effectFnBuildReplacement
/// Writes the text around the body of the function again. The body stays as it
/// is.
fn write_effect_fn(
    ctx: &ActionContext<'_, '_>,
    tracker: &mut Tracker,
    function: &EffectFnOpportunityResult,
    form: &EffectFnForm,
) {
    let sf = ctx.source_file;
    let target = function.target_node;
    let has_generator = function.has_gen_body && function.generator_function.is_some();
    let body = if has_generator {
        function.generator_function.body()
    } else {
        get_function_like_body(target)
    };
    if body.is_nil() {
        return;
    }
    let text = &*source_file_text(sf);
    let slice = |a: i32, b: i32| go_text_slice(text, a, b);
    let start = get_token_pos_of_node(target, sf, false);
    let body_start = get_token_pos_of_node(body, sf, false);
    let is_declaration = target.kind() == SyntaxKind::FunctionDeclaration;
    let modifiers = target.modifiers();

    let mut prefix = String::new();
    if is_declaration {
        if modifiers.is_some() {
            prefix += &slice(start, modifiers.end());
            prefix += " ";
        }
        prefix += &format!("const {} = ", get_text_of_node(target.name()));
    }
    let module = if function.effect_module.is_some() {
        get_text_of_node(function.effect_module)
    } else {
        find_effect_module_identifier(sf)
    };
    prefix += &format!("{module}.{}", form.method);
    let mut moved_span = Node::NIL;
    if form.keeps_span {
        moved_span = function.explicit_trace_expression;
        prefix += &format!("({})", get_text_of_node(moved_span));
    } else if !form.new_span.is_empty() {
        prefix += &format!("({})", strconv::quote(form.new_span));
    }
    prefix += "(";
    let mut suffix = String::new();
    if !function.has_gen_body && target.kind() == SyntaxKind::FunctionExpression {
        prefix += &slice(start, body_start);
    } else {
        prefix += if function.has_gen_body {
            "function*"
        } else {
            "function"
        };
        let signature = effect_fn_signature_range(sf, target);
        let mut comment_start = start;
        if is_declaration && modifiers.is_some() {
            comment_start = modifiers.end();
        }
        prefix += &effect_fn_comments(sf, comment_start, signature.pos(), Node::NIL);
        let signature_text = slice(signature.pos(), signature.end());
        let Some(&first) = signature_text.as_bytes().first() else {
            crate::core::go_panic(
                "runtime error: index out of range [0] with length 0".to_string(),
            );
        };
        if first == b'(' || first == b'<' {
            prefix += &signature_text;
        } else {
            prefix += &format!("({signature_text})");
        }
        let comments = effect_fn_comments(sf, signature.end(), body_start, Node::NIL);
        prefix += if comments.is_empty() { " " } else { &comments };
        if body.kind() != SyntaxKind::Block {
            prefix += "{ return ";
            suffix += " }";
        }
    }

    let mut cursor = body.end();
    for &step in form.steps(function) {
        let end = skip_trivia(text, step.end());
        let start = get_token_pos_of_node(step, sf, false);
        suffix += ",";
        suffix += &effect_fn_comments(sf, cursor, step.pos(), Node::NIL);
        suffix += &slice(step.pos(), start);
        suffix += &effect_fn_pipe_argument_text(step, &slice(start, step.end()));
        suffix += &slice(step.end(), end);
        cursor = end;
    }
    suffix += &effect_fn_comments(sf, cursor, target.end(), moved_span);
    suffix += if is_declaration { ");" } else { ")" };

    let mut replace = |start, end, text: &str| {
        let start = ctx.byte_pos_to_lsp_position(start);
        let end = ctx.byte_pos_to_lsp_position(end);
        tracker.replace_range_with_text(sf, lsproto::Range { start, end }, text);
    };
    replace(start, body_start, &prefix);
    replace(body.end(), target.end(), &suffix);
}

// Go: fixables/effect_fn_opportunity.go:243 effectFnPipeArgumentText
/// effectFnPipeArgumentText prevents Effect.fn's additional function arguments
/// from reaching a bare pipeable's optional parameters. Factory calls already
/// produce data-last pipeables and can be retained as written.
fn effect_fn_pipe_argument_text(arg: Node, text: &str) -> String {
    if skip_parentheses(arg).kind() == SyntaxKind::CallExpression {
        return text.to_string();
    }

    // Avoid capturing references such as _.ignore in the new arrow's scope.
    fn visit(node: Node, identifiers: &mut FxHashSet<&'static str>) -> bool {
        if node.kind() == SyntaxKind::Identifier {
            identifiers.insert(node.text());
        }
        node.for_each_child(|child| visit(child, identifiers));
        false
    }
    let mut identifiers = FxHashSet::default();
    visit(arg, &mut identifiers);
    let mut parameter = "_".to_string();
    let mut suffix = 1;
    while identifiers.contains(parameter.as_str()) {
        parameter = format!("_{suffix}");
        suffix += 1;
    }

    let text = match arg.kind() {
        // These expressions can be used directly as a callee.
        SyntaxKind::Identifier
        | SyntaxKind::PropertyAccessExpression
        | SyntaxKind::ElementAccessExpression
        | SyntaxKind::ParenthesizedExpression => text.to_string(),
        _ => format!("({text})"),
    };
    format!("{parameter} => {text}({parameter})")
}

// Go: fixables/effect_fn_opportunity.go:276 effectFnSignatureRange
/// effectFnSignatureRange locates the complete parameter/type-parameter spelling,
/// including comments and defaults. Bare arrow parameters need parentheses when
/// moved to a function expression.
fn effect_fn_signature_range(sf: Node, target: Node) -> TextRange {
    let text = &*source_file_text(sf);
    let params = get_function_like_parameters(target);
    let (mut start, mut end) = (params.pos(), params.end());
    if start > 0 && text.as_bytes()[(start - 1) as usize] == b'(' {
        start -= 1;
        end = skip_trivia(text, end) + 1; // closing parenthesis
    } else {
        return TextRange::new(skip_trivia(text, start), end);
    }
    let type_params = get_function_like_type_parameters(target);
    if type_params.is_some() {
        start = type_params.pos() - 1; // opening angle bracket
    }
    TextRange::new(start, end)
}

// Go: fixables/effect_fn_opportunity.go:294 effectFnComments
/// effectFnComments retains comments from discarded wrapper syntax, such as the
/// outer return statement. Arguments and the function body are copied separately.
fn effect_fn_comments(sf: Node, start: i32, end: i32, moved: Node) -> String {
    let file_text = source_file_text(sf);
    go_check_slice_bounds(&file_text, start, end);
    if start == end {
        return String::new();
    }
    // Go slices bytes, so `start` can cut a char (the `+ 1` of
    // `effect_fn_signature_range`; the callers' ends are node bounds). The
    // text then starts with a byte that is not UTF-8, and Go's scanner reads
    // all of it as one NonTextFileMarkerTrivia token ("File appears to be
    // binary"), so the loop below adds nothing, unless `start` is in `moved`:
    // then it goes on from the end of `moved`, a char boundary.
    if !file_text.is_char_boundary(start as usize) {
        if moved.is_some()
            && start >= get_token_pos_of_node(moved, sf, false)
            && start < moved.end()
        {
            return effect_fn_comments(sf, moved.end().min(end), end, moved);
        }
        // Go's `default` case on that token: the token call, which can
        // panic as Go's does. Its token does not change the result, because
        // the next scan is EndOfFile.
        get_token_at_position(sf, start);
        return String::new();
    }
    // PORT: Go `sf.Text()[start:end]`. `start` is a char boundary here, and
    // each caller's `end` is a node or token bound (`signature.pos()`,
    // `body_start`, `arg.pos()`, `target.end()`), so this byte slice is Go's
    // slice. A cut `end` would need the port form of `go_text_slice`, whose
    // escape units are longer than Go's bytes and would move the scanner
    // offsets below away from the file positions.
    let text = &file_text[start as usize..end as usize];
    let slice = |a: i32, b: i32| &text[a as usize..b as usize];
    let mut s = new_scanner();
    s.set_skip_trivia(false);
    s.set_text(text);
    let mut comments = String::new();
    let mut trivia_start: i32 = 0;
    let mut has_comment = false;
    let mut token = s.scan();
    while token != SyntaxKind::EndOfFile {
        if moved.is_some()
            && start + s.token_start() >= get_token_pos_of_node(moved, sf, false)
            && start + s.token_start() < moved.end()
        {
            if has_comment {
                comments += slice(trivia_start, s.token_start());
            }
            trivia_start = moved.end().min(end) - start;
            s.reset_pos(trivia_start);
            has_comment = false;
            token = s.scan();
            continue;
        }
        match token {
            SyntaxKind::SingleLineCommentTrivia | SyntaxKind::MultiLineCommentTrivia => {
                comments += slice(trivia_start, s.token_end());
                trivia_start = s.token_end();
                has_comment = true;
            }
            SyntaxKind::WhitespaceTrivia | SyntaxKind::NewLineTrivia => {
                // Whitespace is retained with the adjacent comment.
            }
            _ => {
                if has_comment {
                    comments += slice(trivia_start, s.token_start());
                }
                // Use the parsed token's extent for contextual tokens (regexes and
                // template tails), so comment-like text inside literals is not moved.
                let original = get_token_at_position(sf, start + s.token_start());
                trivia_start = s.token_end();
                if original.end() > start + trivia_start {
                    trivia_start = original.end().min(end) - start;
                    s.reset_pos(trivia_start);
                }
                has_comment = false;
            }
        }
        token = s.scan();
    }
    if has_comment {
        comments += &text[trivia_start as usize..];
    }
    comments
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
    use crate::scanner_util::{go_string_bytes, go_string_from_bytes};

    // Go slices the file text by bytes (effect_fn_opportunity.go:296
    // `sf.Text()[start:end]`), so a start inside a char is no panic: the
    // text starts with a byte that is not UTF-8, which Go's scanner reads
    // as one NonTextFileMarkerTrivia token to the end, and no comment is
    // kept. The answers are those of the Go function on the same texts
    // (effect-tsgo 0.51.1).
    #[test]
    fn comments_from_a_start_inside_a_char_are_empty_as_go() {
        let cases = [
            (
                "const f = (a: string) => /* \u{e9} */ 1 // \u{fc}\n",
                "\u{e9}",
                1,
            ),
            (
                "const f = (a: string) => /* \u{e9} */ 1 // \u{fc}\n",
                "\u{fc}",
                1,
            ),
            ("const f\u{e9} = 1 /* c */ + 2\n", "\u{e9}", 1),
            ("const s = \"\u{4e2d}\" /* c */ + 2\n", "\u{4e2d}", 1),
            ("const s = \"\u{4e2d}\" /* c */ + 2\n", "\u{4e2d}", 2),
            ("const g = 1 /* \u{4e2d} */ + 2\n", "\u{4e2d}", 2),
        ];
        for (text, at, offset) in cases {
            let opts = SourceFileParseOptions {
                file_name: "/t.ts".to_string(),
                ..Default::default()
            };
            let sf = parse_source_file(&opts, text, ScriptKind::TS).root;
            let start = (text.find(at).expect("the char") + offset) as i32;
            assert_eq!(
                effect_fn_comments(sf, start, text.len() as i32, Node::NIL),
                "",
                "{text:?} from {start}"
            );
        }
        // The signature slice keeps the cut byte, as Go's `text[a:b]`.
        let text = "const f = (a) => 1 // \u{e9}\n";
        let cut = go_text_slice(text, 0, text.find('\u{e9}').expect("the char") as i32 + 1);
        let mut want = b"const f = (a) => 1 // ".to_vec();
        want.push(0xc3);
        assert_eq!(go_string_bytes(&cut).into_owned(), want);
        assert_eq!(cut, go_string_from_bytes(want));
    }
}
