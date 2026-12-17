//! Port of internal/astnav/tokens_test.go.
//!
//! Baselines: `astnav/<Function>.<file>.baseline.json`.
//!
//! PORT: Go `*tokenInfo` is the token `Node`. Go `*ast.SourceFile` is the
//! SourceFile `Node`. Go positions are `int`; the port uses `i32` like the
//! astnav API.

use super::{Subtests, repo};
use crate::support::baseline;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Once;
use ts_goport::ast::FileText;
use ts_goport::astdata::SyntaxKind;
use ts_goport::astnav;
use ts_goport::core::Node;
use ts_goport::frontend::core_ext::get_script_kind_from_file_name;
use ts_goport::frontend::json::json_marshal_indent;
use ts_goport::frontend::parser::{SourceFileParseOptions, parse_source_file};
use ts_goport::frontend::tspath::Path;
use ts_goport::scanner_util::go_string_from_bytes;

// Go: astnav/tokens_test.go:20 testFiles
const TEST_FILES: [&str; 3] = ["mapCode.ts", "jsxReactTestSuite.tsx", "jsdocInJs.js"];

// Go: astnav/tokens_test.go:26 TestGetTokenAtPositionBaselineJSON
#[test]
fn test_get_token_at_position_baseline_json() {
    baseline_go_tokens_json(
        "TestGetTokenAtPositionBaselineJSON",
        "GetTokenAtPosition",
        astnav::get_token_at_position,
    );
}

// Go: astnav/tokens_test.go:33 TestGetTouchingPropertyNameBaselineJSON
#[test]
fn test_get_touching_property_name_baseline_json() {
    baseline_go_tokens_json(
        "TestGetTouchingPropertyNameBaselineJSON",
        "GetTouchingPropertyName",
        astnav::get_touching_property_name,
    );
}

// Go: astnav/tokens_test.go:40 TestFindPrecedingTokenBaselineJSON
#[test]
fn test_find_preceding_token_baseline_json() {
    baseline_go_tokens_json(
        "TestFindPrecedingTokenBaselineJSON",
        "FindPrecedingToken",
        astnav::find_preceding_token,
    );
}

// Go: astnav/tokens_test.go:47 TestFindNextTokenBaselineJSON
#[test]
fn test_find_next_token_baseline_json() {
    baseline_go_tokens_json(
        "TestFindNextTokenBaselineJSON",
        "FindNextToken",
        |file, pos| {
            recover_quietly(|| {
                let token = astnav::get_token_at_position(file, pos);
                astnav::find_next_token(token, file, file)
            })
            .unwrap_or(Node::NIL)
        },
    );
}

// Go: astnav/tokens_test.go:60 TestGetTokenAtPositionPointerEquality
#[test]
fn test_get_token_at_position_pointer_equality() {
    let file = parse_type_script("\nfunction foo() {\n    return 0;\n}\n");
    assert_eq!(
        astnav::get_token_at_position(file, 0),
        astnav::get_token_at_position(file, 0)
    );
}

// Go: astnav/tokens_test.go:70 TestFindPrecedingTokenEdgeCases
#[test]
fn test_find_preceding_token_edge_cases() {
    let after_dot = r"const re = /\\/g;
re.

// Tests

/** Documentation */
function f() {}";
    for (name, text, position, expected_kind) in [
        (
            "after dot followed by comments",
            after_dot,
            after_dot.find("// Tests").unwrap() as i32,
            SyntaxKind::DotToken,
        ),
        (
            "after trailing parameter comma",
            "takesCb((n, s, ))",
            15,
            SyntaxKind::CommaToken,
        ),
    ] {
        let token = astnav::find_preceding_token(parse_type_script(text), position);
        assert_eq!(token.kind(), expected_kind, "{name}");
    }
}

// Go: astnav/tokens_test.go:110 TestFindPrecedingTokenAtEndOfFile
#[test]
fn test_find_preceding_token_at_end_of_file() {
    let text = "const value = 1;";
    let token = astnav::find_preceding_token(parse_type_script(text), text.len() as i32);
    assert_eq!(token.kind(), SyntaxKind::SemicolonToken);
}

// Go: astnav/tokens_test.go:117 parseTypeScript
fn parse_type_script(text: &str) -> Node {
    parse_file("/file.ts", text)
}

// Go: astnav/tokens_test.go:121 parseFile
fn parse_file(file_name: &str, text: &str) -> Node {
    parse_source_file(
        &SourceFileParseOptions {
            file_name: file_name.to_string(),
            path: Path::from(file_name.to_string()),
            ..Default::default()
        },
        FileText::Shared(text.into()),
        get_script_kind_from_file_name(file_name),
    )
    .root
}

// Go: astnav/tokens_test.go:129 tokenRun
#[derive(Clone, Debug)]
struct TokenRun {
    start_pos: i32,
    end_pos: i32,
    kind: String,
    node_pos: i32,
    node_end: i32,
}

// PORT: Go marshals the struct through its json tags.
goport_util::json_struct!(struct TokenRun {
    start_pos: "startPos" plain, end_pos: "endPos" plain, kind: "kind" plain,
    node_pos: "nodePos" plain, node_end: "nodeEnd" plain,
});

// Go: astnav/tokens_test.go:137 baselineGoTokensJSON
fn baseline_go_tokens_json(
    test: &'static str,
    function_name: &str,
    get_token: impl Fn(Node, i32) -> Node,
) {
    let mut t = Subtests::new(test);
    for file_name in TEST_FILES {
        t.run(file_name, || {
            let path = repo::test_data_path()
                .join("fixtures/services")
                .join(file_name);
            let bytes = std::fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
            let max_pos = bytes.len() as i32;
            let file = parse_file(&format!("/{file_name}"), &go_string_from_bytes(bytes));

            let mut runs: Vec<TokenRun> = Vec::new();
            // True when the last run ends at the position before `pos`.
            let mut is_open = false;
            for pos in 0..max_pos {
                let token = get_token(file, pos);
                if token.is_nil() {
                    is_open = false;
                    continue;
                }
                let kind = token_kind_name(token);
                match runs.last_mut() {
                    Some(run)
                        if is_open
                            && run.kind == kind
                            && run.node_pos == token.pos()
                            && run.node_end == token.end() =>
                    {
                        run.end_pos = pos;
                    }
                    _ => runs.push(TokenRun {
                        start_pos: pos,
                        end_pos: pos,
                        kind: kind.to_string(),
                        node_pos: token.pos(),
                        node_end: token.end(),
                    }),
                }
                is_open = true;
            }

            // Go: core.Must(core.StringifyJson(runs, "", "  "))
            let output = json_marshal_indent(&runs, "", "  ").map_err(|err| err.to_string())?;
            baseline::run(
                &format!("{function_name}.{file_name}.baseline.json"),
                &output,
                &baseline::Options {
                    subfolder: "astnav".into(),
                    ..Default::default()
                },
            )
        });
    }
    t.finish();
}

// Go: astnav/tokens_test.go:182 toTokenInfo
fn token_kind_name(node: Node) -> &'static str {
    match node.kind() {
        SyntaxKind::EndOfFile => "EndOfFileToken",
        kind => kind.as_str(),
    }
}

thread_local! {
    /// True while `recover_quietly` runs on this thread.
    static QUIET_PANICS: Cell<bool> = const { Cell::new(false) };
}

/// Go `defer func() { if recover() != nil { ... } }()` around `f`: `None`
/// when `f` panics.
// PORT: Go `recover` prints nothing. The Rust panic hook would print each
// caught panic, so a hook that stays quiet on this thread while `f` runs is
// installed once. It passes every other panic to the previous hook.
fn recover_quietly<T>(f: impl FnOnce() -> T) -> Option<T> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET_PANICS.with(Cell::get) {
                previous(info);
            }
        }));
    });
    QUIET_PANICS.with(|quiet| quiet.set(true));
    let result = catch_unwind(AssertUnwindSafe(f));
    QUIET_PANICS.with(|quiet| quiet.set(false));
    result.ok()
}
