//! Port of internal/format/api_test.go.
//!
//! PORT: Go `t.Parallel()` is dropped (cargo runs tests in parallel). A Go
//! `t.Run` subtest is one `#[test]` named `<test>_<subtest>`. Go
//! `t.Context()` is `gostd::context::background()`. The Go file is the
//! external test package `format_test`; the port reaches the same items
//! through the format prelude. `BenchmarkFormat` and
//! `BenchmarkFormatPrintedFragmentBranches` are not ported (no benchmarks in
//! this crate).

use crate::format::prelude::*;

use crate::frontend::core_textchange::TextChange;
use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
use crate::frontend::tspath::Path;

// Go: format/api_test.go:19 applyBulkEdits
// Used by the other format test files, as in the Go test package.
pub(super) fn apply_bulk_edits(text: &str, edits: &[TextChange]) -> String {
    // PORT: Go `strings.Builder` over byte slices of `text`; the text is
    // built as bytes.
    let bytes = text.as_bytes();
    let mut b: Vec<u8> = Vec::with_capacity(text.len());
    let mut last_end: i32 = 0;
    for e in edits {
        let start = e.text_range.pos();
        if start != last_end {
            b.extend_from_slice(&bytes[last_end as usize..e.text_range.pos() as usize]);
        }
        b.extend_from_slice(e.new_text.as_bytes());

        last_end = e.text_range.end();
    }
    b.extend_from_slice(&bytes[last_end as usize..]);

    // PORT: Go keeps any bytes; a Rust `String` must be valid UTF-8.
    String::from_utf8(b).expect("edits split a UTF-8 character")
}

// Go: repo/paths.go TestDataPath
// PORT: Go finds the repo root (`tsc/`) from the test source path. The port
// reads the pinned Go checkout: `TS_GO_REPO` (set by goport-tests.sh), or
// the default checkout path that `pin.py exec` binds.
fn test_data_path() -> std::path::PathBuf {
    let repo = match std::env::var_os("TS_GO_REPO") {
        Some(repo) if !repo.is_empty() => std::path::PathBuf::from(repo),
        _ => std::path::Path::new(&std::env::var("HOME").unwrap_or_default())
            .join(".explore/repos/microsoft__typescript-go"),
    };
    repo.join("testdata")
}

// Go: format/api_test.go:37 TestFormat, "format checker.ts"
#[test]
fn test_format_format_checker_ts() {
    let ctx = with_format_code_settings(
        &gostd::context::background(),
        &lsutil::FormatCodeSettings {
            editor_settings: lsutil::EditorSettings {
                tab_size: 4,
                indent_size: 4,
                base_indent_size: 4,
                new_line_character: "\n".to_string(),
                convert_tabs_to_spaces: Tristate::True,
                indent_style: lsutil::IndentStyle::SMART,
                trim_trailing_whitespace: Tristate::True,
            },
            insert_space_before_type_annotation: Tristate::True,
            ..Default::default()
        },
        "\n",
    );
    let file_path = test_data_path().join("fixtures/compiler/checker.ts");
    let file_content = std::fs::read(&file_path);
    if let Err(err) = &file_content {
        panic!("expected no error, got {err}");
    }
    // PORT: Go `string(fileContent)` keeps any bytes; checker.ts is UTF-8.
    let text = String::from_utf8(file_content.unwrap()).expect("checker.ts is not UTF-8");
    let source_file = parse_source_file(
        &SourceFileParseOptions {
            file_name: "/checker.ts".to_string(),
            path: Path::from("/checker.ts"),
            ..Default::default()
        },
        FileText::new(text.clone(), /*freeable*/ false),
        ScriptKind::TS,
    )
    .root;
    let edits = format_document(&ctx, source_file);
    let new_text = apply_bulk_edits(&text, &edits);
    assert!(!new_text.is_empty());
    assert!(text != new_text);
}

// Go: format/api_test.go:71 TestFormatPrintedFragment (ts#65491)
fn check_format_printed_fragment(
    text: &str,
    kind: SyntaxKind,
    want: &str,
    semicolons: lsutil::SemicolonPreference,
) {
    let source = parse_source_file(
        &SourceFileParseOptions {
            file_name: "/main.ts".to_string(),
            path: Path::from("/main.ts"),
            ..Default::default()
        },
        FileText::new(text.to_string(), /*freeable*/ false),
        ScriptKind::TS,
    );
    let source = source.root;
    assert!(source_file_diagnostics(source).is_empty());
    fn find(node: Node, kind: SyntaxKind, fragment: &mut Node) -> bool {
        if node.kind() == kind {
            *fragment = node;
            return true;
        }
        node.for_each_child(|child| find(child, kind, fragment))
    }
    let mut fragment = Node::NIL;
    source.for_each_child(|child| find(child, kind, &mut fragment));
    assert!(fragment.is_some());
    let factory = NodeFactory::default();
    let (text, positioned) = print_and_position_node(&factory, fragment, source, "\n", 4, None);
    let file =
        create_synthetic_source_file(&factory, &text, source_file_info(source).parse_options());
    // A source-file context must remain a valid AST for ordinary consumers.
    file.for_each_child(|child| {
        assert!(
            is_statement(child) || child.kind() == SyntaxKind::EndOfFile,
            "invalid source-file child: {:?}",
            child.kind()
        );
        false
    });
    let mut options = lsutil::get_default_format_code_settings();
    options.semicolons = semicolons;
    let ctx = with_format_code_settings(&gostd::context::background(), &options, "\n");
    let edits =
        format_node_given_indentation(&ctx, positioned, file, LanguageVariant::STANDARD, 0, 0);
    assert_eq!(apply_bulk_edits(&text, &edits), want);
}

#[test]
fn test_format_printed_fragment_class_member() {
    check_format_printed_fragment(
        "class C { method(x:number){return x;} }",
        SyntaxKind::MethodDeclaration,
        "method(x: number) { return x; }",
        lsutil::SemicolonPreference::IGNORE,
    );
}

#[test]
fn test_format_printed_fragment_case_clause() {
    check_format_printed_fragment(
        "switch (x) { case 1: break; }",
        SyntaxKind::CaseClause,
        "case 1: break;",
        lsutil::SemicolonPreference::IGNORE,
    );
}

#[test]
fn test_format_printed_fragment_type() {
    check_format_printed_fragment(
        "type T = {x:number};",
        SyntaxKind::TypeLiteral,
        "{\n    x: number;\n}",
        lsutil::SemicolonPreference::IGNORE,
    );
}

#[test]
fn test_format_printed_fragment_import_specifier() {
    check_format_printed_fragment(
        "import {x as y} from \"m\";",
        SyntaxKind::ImportSpecifier,
        "x as y",
        lsutil::SemicolonPreference::IGNORE,
    );
}

#[test]
fn test_format_printed_fragment_trailing_line_comment() {
    check_format_printed_fragment(
        "import { x } from \"m\"; // comment",
        SyntaxKind::ImportDeclaration,
        "import { x } from \"m\" // comment",
        lsutil::SemicolonPreference::REMOVE,
    );
}

#[test]
fn test_format_printed_fragment_trailing_block_comment() {
    check_format_printed_fragment(
        "import { x } from \"m\"; /* comment */",
        SyntaxKind::ImportDeclaration,
        "import { x } from \"m\" /* comment */",
        lsutil::SemicolonPreference::REMOVE,
    );
}

#[test]
fn test_format_printed_fragment_multiline_else_branches() {
    check_format_printed_fragment(
        "function f() {\nif (a)\none();\nelse if (b)\ntwo();\nelse // comment\nthree();\n}",
        SyntaxKind::FunctionDeclaration,
        "function f() {\n    if (a) one();\n    else if (b) two();\n    else // comment\n        three();\n}",
        lsutil::SemicolonPreference::IGNORE,
    );
}

#[test]
fn test_format_printed_fragment_else_block_trivia() {
    check_format_printed_fragment(
        "class C { method() {\nif (a) {\none();\n} else /* comment */ {\ntwo();\n}\n} }",
        SyntaxKind::MethodDeclaration,
        "method() {\n    if (a) {\n        one();\n    } else /* comment */ {\n        two();\n    }\n}",
        lsutil::SemicolonPreference::IGNORE,
    );
}

// Go: format/api_test.go:138 BenchmarkFormatPrintedFragmentBranches
// PORT: not ported (benchmark).

// Go: format/api_test.go:157 BenchmarkFormat
// PORT: not ported (benchmark).
