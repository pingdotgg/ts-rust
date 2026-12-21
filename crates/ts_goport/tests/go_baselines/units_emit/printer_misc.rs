//! Ports of internal/printer/utilities_test.go and of the printer_test.go
//! tests that are not TestEmit or TestParenthesize*: TestNameGeneration,
//! TestNoTrailingCommaAfterTransform, TestTrailingCommaAfterTransform,
//! TestPartiallyEmittedExpression, TestOmitTrailingSemicolon,
//! TestEmitTrailingArrayHoles and
//! TestSyntheticLeadingCommentsIntroducingNewLine.
//!
//! Not ported (blocked, see bugs/S3.md): TestEscapeNonAsciiString and
//! TestEscapeJsxAttributeString (`escape_non_ascii_string` and
//! `escape_jsx_attribute_string` are `pub(crate)`).

use super::emittestutil::{check_emit, new_source_file};
use super::parsetestutil::{mark_synthetic_recursive, parse_type_script};
use super::{Subtests, assert_equal, must, nil};
use ts_goport::prelude::*;
use ts_goport::transformers::tstransforms::type_eraser::new_type_eraser_transformer;

/// Go TestEscapeString rows: (s, quoteChar, expected).
#[rustfmt::skip]
const ESCAPE_STRING: &[(&str, QuoteChar, &str)] = &[
    ("", QuoteChar::DOUBLE_QUOTE, ""),
    ("abc", QuoteChar::DOUBLE_QUOTE, "abc"),
    ("ab\"c", QuoteChar::DOUBLE_QUOTE, r#"ab\"c"#),
    ("ab\tc", QuoteChar::DOUBLE_QUOTE, r#"ab\tc"#),
    ("ab\nc", QuoteChar::DOUBLE_QUOTE, r#"ab\nc"#),
    ("ab'c", QuoteChar::DOUBLE_QUOTE, "ab'c"),
    ("ab'c", QuoteChar::SINGLE_QUOTE, r#"ab\'c"#),
    ("ab\"c", QuoteChar::SINGLE_QUOTE, r#"ab"c"#),
    ("ab`c", QuoteChar::BACKTICK, "ab\\`c"),
    ("\u{001f}", QuoteChar::BACKTICK, "\\u001F"),
];

// Go: printer/utilities_test.go:12 TestEscapeString
#[test]
fn test_escape_string() {
    let mut t = Subtests::new("TestEscapeString");
    for (i, &(s, quote_char, expected)) in ESCAPE_STRING.iter().enumerate() {
        t.run(
            &format!("[{i}] escapeString({s:?}, {quote_char:?})"),
            || {
                let actual = escape_string(s, quote_char);
                assert_equal(actual.as_str(), expected, "EscapeString")
            },
        );
    }
    t.finish();
}

/// Go TestIsRecognizedTripleSlashComment rows: (s, commentRange.Kind,
/// expected). `None` is a zero `commentRange`.
#[rustfmt::skip]
const TRIPLE_SLASH: &[(&str, Option<SyntaxKind>, bool)] = &[
    ("", Some(SyntaxKind::MultiLineCommentTrivia), false),
    ("", Some(SyntaxKind::SingleLineCommentTrivia), false),
    ("/a", None, false),
    ("//", None, false),
    ("//a", None, false),
    ("///", None, false),
    ("///a", None, false),
    ("///<reference path=\"foo\" />", None, true),
    ("///<reference types=\"foo\" />", None, true),
    ("///<reference lib=\"foo\" />", None, true),
    ("///<reference no-default-lib=\"foo\" />", None, true),
    ("///<amd-dependency path=\"foo\" />", None, true),
    ("///<amd-module />", None, true),
    ("/// <reference path=\"foo\" />", None, true),
    ("/// <reference types=\"foo\" />", None, true),
    ("/// <reference lib=\"foo\" />", None, true),
    ("/// <reference no-default-lib=\"foo\" />", None, true),
    ("/// <amd-dependency path=\"foo\" />", None, true),
    ("/// <amd-module />", None, true),
    ("/// <reference path=\"foo\"/>", None, true),
    ("/// <reference types=\"foo\"/>", None, true),
    ("/// <reference lib=\"foo\"/>", None, true),
    ("/// <reference no-default-lib=\"foo\"/>", None, true),
    ("/// <amd-dependency path=\"foo\"/>", None, true),
    ("/// <amd-module/>", None, true),
    ("/// <reference path='foo' />", None, true),
    ("/// <reference types='foo' />", None, true),
    ("/// <reference lib='foo' />", None, true),
    ("/// <reference no-default-lib='foo' />", None, true),
    ("/// <amd-dependency path='foo' />", None, true),
    ("/// <reference path=\"foo\" />  ", None, true),
    ("/// <reference types=\"foo\" />  ", None, true),
    ("/// <reference lib=\"foo\" />  ", None, true),
    ("/// <reference no-default-lib=\"foo\" />  ", None, true),
    ("/// <amd-dependency path=\"foo\" />  ", None, true),
    ("/// <amd-module />  ", None, true),
    ("/// <foo />", None, false),
    ("/// <reference />", None, false),
    ("/// <amd-dependency />", None, false),
];

// Go: printer/utilities_test.go:94 TestIsRecognizedTripleSlashComment
#[test]
fn test_is_recognized_triple_slash_comment() {
    let mut t = Subtests::new("TestIsRecognizedTripleSlashComment");
    for (i, &(s, kind, expected)) in TRIPLE_SLASH.iter().enumerate() {
        t.run(&format!("[{i}] isRecognizedTripleSlashComment()"), || {
            let comment_range = match kind {
                Some(kind) => CommentRange {
                    text_range: TextRange::new(0, 0),
                    kind,
                    has_trailing_new_line: false,
                },
                None => CommentRange {
                    text_range: TextRange::new(0, s.len() as i32),
                    kind: SyntaxKind::SingleLineCommentTrivia,
                    has_trailing_new_line: false,
                },
            };
            let actual = is_recognized_triple_slash_comment(s, comment_range);
            assert_equal(actual, expected, "IsRecognizedTripleSlashComment")
        });
    }
    t.finish();
}

// Go: printer/printer_test.go:1901 TestNameGeneration
#[test]
fn test_name_generation() {
    let ec = new_emit_context();
    let f = ec.factory();
    let file = new_source_file(
        f,
        f.new_node_list(&[
            f.new_variable_statement(
                nil(),
                f.new_variable_declaration_list(
                    f.new_node_list(&[f.new_variable_declaration(
                        f.new_temp_variable(),
                        nil(),
                        nil(),
                        nil(),
                    )]),
                    NodeFlags::NONE,
                ),
            ),
            f.new_function_declaration(
                nil(),
                nil(),
                f.new_identifier("f"),
                nil(),
                f.new_node_list(&[]),
                nil(),
                nil(),
                f.new_block(
                    f.new_node_list(&[f.new_variable_statement(
                        nil(),
                        f.new_variable_declaration_list(
                            f.new_node_list(&[f.new_variable_declaration(
                                f.new_temp_variable(),
                                nil(),
                                nil(),
                                nil(),
                            )]),
                            NodeFlags::NONE,
                        ),
                    )]),
                    true,
                ),
            ),
        ]),
        f.new_token(SyntaxKind::EndOfFile),
    );

    mark_synthetic_recursive(file);
    must(check_emit(
        Some(Rc::clone(&ec)),
        file,
        "var _a;\nfunction f() {\n    var _a;\n}",
    ));
}

/// The visitor of TestNoTrailingCommaAfterTransform and
/// TestTrailingCommaAfterTransform: it drops each `!` (NonNullExpression).
struct StripNonNull<'a>(&'a EmitContext);

impl<'a> NodeVisitor<'a> for StripNonNull<'a> {
    fn visit(&mut self, node: Node) -> Node {
        match node.kind() {
            SyntaxKind::NonNullExpression => node.expression(),
            _ => self.visit_each_child(node),
        }
    }

    fn factory(&self) -> &'a NodeFactory {
        self.0.factory().as_node_factory()
    }

    fn emit_context(&self) -> Option<&'a EmitContext> {
        Some(self.0)
    }
}

fn strip_non_null(emit_context: &EmitContext, file: Node) -> Node {
    visit_source_file(&mut StripNonNull(emit_context), file)
}

// Go: printer/printer_test.go:1934 TestNoTrailingCommaAfterTransform
#[test]
fn test_no_trailing_comma_after_transform() {
    let file = parse_type_script("[a!]", false /*jsx*/);
    let emit_context = new_emit_context();
    let file = strip_non_null(&emit_context, file);

    must(check_emit(Some(emit_context), file, "[a];"));
}

// Go: printer/printer_test.go:1955 TestTrailingCommaAfterTransform
#[test]
fn test_trailing_comma_after_transform() {
    let file = parse_type_script("[a!,]", false /*jsx*/);
    let emit_context = new_emit_context();
    let file = strip_non_null(&emit_context, file);

    must(check_emit(Some(emit_context), file, "[a,];"));
}

// Go: printer/printer_test.go:1976 TestPartiallyEmittedExpression
#[test]
fn test_partially_emitted_expression() {
    let compiler_options: &'static CompilerOptions = Box::leak(Box::default());

    let file = parse_type_script(
        "return ((container.parent
    .left as PropertyAccessExpression)
    .expression as PropertyAccessExpression)
    .expression;",
        false, /*jsx*/
    );

    let emit_context = new_emit_context();
    let options = super::tstransforms::transform_options(compiler_options, &emit_context);
    let mut tx = new_type_eraser_transformer(&options).expect("type eraser");
    let file = visit_source_file(&mut *tx, file);
    drop(tx);
    must(check_emit(
        Some(emit_context),
        file,
        "return container.parent
    .left
    .expression
    .expression;",
    ));
}

// Go: printer/printer_test.go:2131 TestOmitTrailingSemicolon
#[test]
fn test_omit_trailing_semicolon() {
    let factory = NodeFactory::new();
    let method_signature = factory.new_method_signature_declaration(
        nil(), /*modifiers*/
        factory.new_identifier("m"),
        nil(), /*postfixToken*/
        nil(), /*typeParameters*/
        factory.new_node_list(&[]),
        factory.new_keyword_type_node(SyntaxKind::VoidKeyword),
    );
    let file = parse_type_script("interface I {}", false /*jsx*/);

    let mut default_printer = new_printer(
        PrinterOptions {
            new_line: NewLineKind::LF,
            ..Default::default()
        },
        PrintHandlers::default(),
        None,
    );
    let got = default_printer.emit(method_signature, file);
    assert_eq!(got, "m(): void;", "default Emit()");

    let mut omit_printer = new_printer(
        PrinterOptions {
            new_line: NewLineKind::LF,
            omit_trailing_semicolon: true,
            ..Default::default()
        },
        PrintHandlers::default(),
        None,
    );
    let got = omit_printer.emit(method_signature, file);
    assert_eq!(got, "m(): void", "omit Emit()");

    let for_file = parse_type_script("for (;;) {}", false /*jsx*/);
    let text = omit_printer.emit_source_file_exported(for_file);
    let got = text.strip_suffix('\n').unwrap_or(&text);
    assert_eq!(got, "for (;;) { }", "omit EmitSourceFile(for)");
}

// Go: printer/printer_test.go:1089 TestEmitTrailingArrayHoles
#[test]
fn test_emit_trailing_array_holes() {
    let f = NodeFactory::new();
    let file = new_source_file(
        &f,
        f.new_node_list(&[
            f.new_expression_statement(f.new_array_literal_expression(
                f.new_node_list(&[
                    f.new_numeric_literal("1", TokenFlags::NONE),
                    f.new_omitted_expression(),
                ]),
                false, /*multiLine*/
            )),
            f.new_variable_statement(
                nil(),
                f.new_variable_declaration_list(
                    f.new_node_list(&[f.new_variable_declaration(
                        f.new_binding_pattern(
                            SyntaxKind::ArrayBindingPattern,
                            f.new_node_list(&[
                                f.new_binding_element(nil(), nil(), f.new_identifier("a"), nil()),
                                f.new_binding_element(nil(), nil(), nil(), nil()),
                            ]),
                        ),
                        nil(), /*exclamationToken*/
                        nil(), /*typeNode*/
                        f.new_identifier("b"),
                    )]),
                    NodeFlags::CONST,
                ),
            ),
        ]),
        f.new_token(SyntaxKind::EndOfFile),
    );

    mark_synthetic_recursive(file);
    must(check_emit(None, file, "[1, ,];\nconst [a, ,] = b;"));
}

// Go: printer/printer_test.go:1994 TestSyntheticLeadingCommentsIntroducingNewLine
#[test]
fn test_synthetic_leading_comments_introducing_new_line() {
    let comment = |text: &str| SynthesizedComment {
        kind: SyntaxKind::MultiLineCommentTrivia,
        loc: TextRange::new(0, 0),
        has_leading_new_line: false,
        has_trailing_new_line: false,
        text: text.to_string(),
    };
    let mut leading = comment(" comment ");
    leading.has_leading_new_line = true;
    let mut trailing = comment(" comment ");
    trailing.has_trailing_new_line = true;
    let mut single_line = comment(" comment");
    single_line.kind = SyntaxKind::SingleLineCommentTrivia;
    let mut tests = vec![
        ("inline", comment(" comment "), "/* comment */ x"),
        ("leading newline", leading, "(\n/* comment */ x)"),
        ("trailing newline", trailing, "(/* comment */\nx)"),
        ("single line", single_line, "(\n// comment\nx)"),
    ];
    for (name, line_break) in [
        ("LF", "\n"),
        ("CR", "\r"),
        ("CRLF", "\r\n"),
        ("LS", "\u{2028}"),
        ("PS", "\u{2029}"),
    ] {
        let text = format!(" first{line_break}second ");
        tests.push((name, comment(&text), "(/* first\nsecond */ x)"));
    }

    let mut t = Subtests::new("TestSyntheticLeadingCommentsIntroducingNewLine");
    for keyword in ["return", "throw"] {
        for (name, comment, operand) in &tests {
            t.run(&format!("{keyword}/{name}"), || {
                let emit_context = new_emit_context();
                let x = emit_context.factory().new_identifier("x");
                emit_context.set_synthetic_leading_comments(x, vec![comment.clone()]);
                let statement = if keyword == "throw" {
                    emit_context.factory().new_throw_statement(x)
                } else {
                    emit_context.factory().new_return_statement(x)
                };
                let options = PrinterOptions {
                    new_line: NewLineKind::LF,
                    ..Default::default()
                };
                let mut p = new_printer(options, PrintHandlers::default(), Some(emit_context));
                let got = p.emit(statement, nil());
                assert_equal(got.as_str(), &format!("{keyword} {operand};"), "Emit()")
            });
        }
    }
    t.finish();
}
