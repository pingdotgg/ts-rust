//! Port of internal/api/proto_test.go, and tests of the API copy of Go
//! `tspath.ToRootedPath` (`api::to_rooted_path`, ts#64159).

use super::Subtests;
use ts_goport::api::{
    DiagnosticPositionResponse, DiagnosticSourceLineResponse, DocumentIdentifier, EnsurePrograms,
    TranspileOptions, new_diagnostic_response, to_rooted_path,
};
use ts_goport::ast::{TextRange, new_diagnostic, source_file_get_position_map};
use ts_goport::diag;
use ts_goport::flags::{ModuleKind, ScriptKind};
use ts_goport::frontend::json::json_unmarshal;
use ts_goport::frontend::parser::{SourceFileParseOptions, parse_source_file};
use ts_goport::frontend::{tsoptions, tspath};
use ts_goport::project;

// Go: api/proto_test.go:18 TestCompilerOptionsInput (ts#64159)
// PORT: Go `Finalize` also returns diagnostics (always none); the port's
// `finalize_raw_compiler_options` returns only the options.
#[test]
fn test_compiler_options_input() {
    let mut options = TranspileOptions::default();
    json_unmarshal(
        br#"{"compilerOptions":{"module":1,"outDir":"dist"}}"#,
        &mut options,
        &[],
    )
    .unwrap_or_else(|err| panic!("unmarshal: {err}"));
    let input = options
        .compiler_options_input
        .as_ref()
        .expect("CompilerOptionsInput != nil");
    let compiler_options = tsoptions::finalize_raw_compiler_options(&input.values, "/project");
    assert_eq!(compiler_options.module, ModuleKind::COMMON_JS);
    assert_eq!(compiler_options.out_dir, "/project/dist");
}

// Go: api/proto_test.go:30 TestDocumentIdentifierUnmarshalJSON (ts#64159, ts#65646)
#[test]
fn test_document_identifier_unmarshal_json() {
    /// What a case gives: Go `fileName`, `uri` with `resolved` ("": not
    /// tested), or `err`.
    enum Want {
        FileName(&'static str),
        Uri(&'static str, &'static str),
        Err(&'static str),
    }
    use Want::{Err as Fails, FileName, Uri};
    let tests = [
        ("plain string", r#""foo.ts""#, FileName("foo.ts")),
        (
            "uri object",
            r#"{"uri":"file:///foo.ts"}"#,
            Uri("file:///foo.ts", ""),
        ),
        (
            "file uri with one slash",
            r#"{"uri":"file:/workspace/sub/src/index.ts"}"#,
            Uri(
                "file:///workspace/sub/src/index.ts",
                "/workspace/sub/src/index.ts",
            ),
        ),
        (
            "file uri with opaque path",
            r#"{"uri":"file:workspace/sub/src/index.ts"}"#,
            Uri(
                "file:///workspace/sub/src/index.ts",
                "/workspace/sub/src/index.ts",
            ),
        ),
        (
            "uri without scheme",
            r#"{"uri":"/workspace/sub/src/index.ts"}"#,
            Uri(
                "file:///workspace/sub/src/index.ts",
                "/workspace/sub/src/index.ts",
            ),
        ),
        (
            "escaped file uri",
            r#"{"uri":"file:/workspace/file%20name.ts"}"#,
            Uri(
                "file:///workspace/file%20name.ts",
                "/workspace/file name.ts",
            ),
        ),
        (
            "escaped opaque file uri",
            r#"{"uri":"file:workspace/file%20name.ts"}"#,
            Uri(
                "file:///workspace/file%20name.ts",
                "/workspace/file name.ts",
            ),
        ),
        (
            "invalid opaque file uri escape",
            r#"{"uri":"file:workspace/file%xx.ts"}"#,
            Fails("invalid URI"),
        ),
        (
            "file uri with authority",
            r#"{"uri":"file://server/share/index.ts"}"#,
            Uri("file://server/share/index.ts", "//server/share/index.ts"),
        ),
        (
            "empty file uri path",
            r#"{"uri":"file://"}"#,
            Uri("file:///", "/"),
        ),
        (
            "untitled uri",
            r#"{"uri":"untitled:Untitled-1"}"#,
            Uri("untitled:Untitled-1", ""),
        ),
        (
            "remote uri",
            r#"{"uri":"vscode-remote://ssh-remote+host/workspace/file%20name.ts?query#fragment"}"#,
            Uri(
                "vscode-remote://ssh-remote+host/workspace/file%20name.ts?query#fragment",
                "",
            ),
        ),
        (
            "file uri as plain file name",
            r#""file:/workspace/sub/src/index.ts""#,
            FileName("file:/workspace/sub/src/index.ts"),
        ),
        (
            "invalid uri escape",
            r#"{"uri":"file:///test%xx.ts"}"#,
            Fails("invalid URI"),
        ),
        (
            "invalid non-file uri",
            r#"{"uri":"vscode-remote://host/test%xx.ts"}"#,
            Fails("invalid URI"),
        ),
        (
            "file uri path without authority",
            r#"{"uri":"file:////server/share"}"#,
            Fails("invalid URI"),
        ),
        (
            "uri object with unknown fields",
            r#"{"uri":"file:///foo.ts","extra":true}"#,
            Uri("file:///foo.ts", ""),
        ),
        (
            "uri object with nested unknown field",
            r#"{"extra":{"nested":true},"uri":"file:///foo.ts"}"#,
            Uri("file:///foo.ts", ""),
        ),
        ("empty object", "{}", Fails("object must contain uri")),
        (
            "empty file name",
            r#""""#,
            Fails("file name must not be empty"),
        ),
        (
            "empty uri",
            r#"{"uri":""}"#,
            Fails("uri must be a non-empty string"),
        ),
        (
            "null uri",
            r#"{"uri":null}"#,
            Fails("uri must be a non-empty string"),
        ),
        (
            "non-string uri",
            r#"{"uri":42}"#,
            Fails("uri must be a non-empty string"),
        ),
        (
            "duplicate uri",
            r#"{"uri":"file:///foo.ts","uri":"file:///bar.ts"}"#,
            Fails(r#"duplicate object member name "uri""#),
        ),
        (
            "invalid type",
            "42",
            Fails("expected string or object, got number"),
        ),
    ];

    let mut t = Subtests::new("TestDocumentIdentifierUnmarshalJSON");
    for (name, input, want) in &tests {
        t.run(name, || {
            let mut d = DocumentIdentifier::default();
            let result = json_unmarshal(input.as_bytes(), &mut d, &[]);
            let (file_name, uri, resolved) = match (want, result) {
                (Fails(want), Err(err)) if err.to_string().contains(want) => return Ok(()),
                (Fails(want), result) => {
                    return Err(format!("{result:?} is no error that contains {want:?}"));
                }
                (_, Err(err)) => return Err(format!("error is not nil: {err}")),
                (FileName(file_name), Ok(())) => (*file_name, "", ""),
                (Uri(uri, resolved), Ok(())) => ("", *uri, *resolved),
            };
            assert_eq!(d.file_name, file_name);
            assert_eq!(d.uri.0, uri);
            if !resolved.is_empty() {
                assert_eq!(d.to_file_name("/cwd"), resolved);
                assert_eq!(d.to_uri("/cwd").0, uri);
            }
            Ok(())
        });
    }
    t.finish();
}

// Go: api/proto_test.go:194 TestEnsureProgramsUnmarshalJSON (ts#64204, ts#64319)
#[test]
fn test_ensure_programs_unmarshal_json() {
    let mut all = EnsurePrograms::default();
    json_unmarshal(b"true", &mut all, &[]).unwrap_or_else(|err| panic!("unmarshal: {err}"));
    assert!(all.all);

    let mut projects = EnsurePrograms::default();
    json_unmarshal(
        br#"["/tsconfig.json","/dev/null/synthetic/1"]"#,
        &mut projects,
        &[],
    )
    .unwrap_or_else(|err| panic!("unmarshal: {err}"));
    assert_eq!(
        projects.projects,
        vec![
            project::ConfiguredProjectID(tspath::Path::from("/tsconfig.json")).as_id(),
            project::new_synthetic_project_id(1).as_id(),
        ]
    );

    let mut invalid = EnsurePrograms::default();
    match json_unmarshal(b"false", &mut invalid, &[]) {
        Ok(()) => panic!("expected an error containing \"must be true or an array\", got nil"),
        Err(err) => assert!(
            err.to_string().contains("must be true or an array"),
            "expected error {:?} to contain \"must be true or an array\"",
            err.to_string()
        ),
    }
}

// Go: api/proto_test.go:212 TestNewDiagnosticResponseIncludesFormattingContext (ts#63935; was
// TestNewDiagnosticResponseUsesUTF16Offsets)
#[test]
fn test_new_diagnostic_response_includes_formatting_context() {
    let text = "const 💩 = 1;";
    let file = parse_source_file(
        &SourceFileParseOptions {
            file_name: "/unicode.ts".to_string(),
            ..Default::default()
        },
        text,
        ScriptKind::TS,
    )
    .root;
    // Go `strings.Index` is -1 when the text has no "=".
    let pos = text.find('=').map_or(-1, |i| i as i32);
    assert!(pos > 0);
    let end = pos + "=".len() as i32;

    let diag = new_diagnostic(
        file,
        TextRange::new(pos, end),
        diag::Expression_expected,
        Vec::new(),
    );
    let resp = new_diagnostic_response(&diag);

    assert_eq!(resp.pos, 9);
    assert_eq!(resp.end, 10);
    assert_eq!(
        resp.start_position,
        Some(DiagnosticPositionResponse {
            line: 0,
            character: 9
        })
    );
    assert_eq!(
        resp.end_position,
        Some(DiagnosticPositionResponse {
            line: 0,
            character: 10
        })
    );
    assert_eq!(
        resp.source_lines,
        vec![DiagnosticSourceLineResponse {
            line: 0,
            text: text.to_string()
        }]
    );
    assert_eq!(
        resp.pos,
        source_file_get_position_map(file).utf8_to_utf16(pos)
    );
    assert_eq!(
        resp.end,
        source_file_get_position_map(file).utf8_to_utf16(end)
    );
}

// Go: api/proto_test.go:233 TestNewDiagnosticResponseTruncatesLongFormattingContext (ts#63935)
#[test]
fn test_new_diagnostic_response_truncates_long_formatting_context() {
    let text = "one\ntwo\nthree\nfour\nfive\nsix\nseven";
    let file = parse_source_file(
        &SourceFileParseOptions {
            file_name: "/multiline.ts".to_string(),
            ..Default::default()
        },
        text,
        ScriptKind::TS,
    )
    .root;
    let diag = new_diagnostic(
        file,
        TextRange::new(0, text.len() as i32),
        diag::Expression_expected,
        Vec::new(),
    );
    let resp = new_diagnostic_response(&diag);

    assert_eq!(
        resp.start_position,
        Some(DiagnosticPositionResponse {
            line: 0,
            character: 0
        })
    );
    assert_eq!(
        resp.end_position,
        Some(DiagnosticPositionResponse {
            line: 6,
            character: 5
        })
    );
    let line = |line: i32, text: &str| DiagnosticSourceLineResponse {
        line,
        text: text.to_string(),
    };
    assert_eq!(
        resp.source_lines,
        vec![
            line(0, "one\n"),
            line(1, "two\n"),
            line(5, "six\n"),
            line(6, "seven"),
        ]
    );
}

/// The message of the Go panic (`go_panic`) that `f` raises.
fn go_panic_text<R>(f: impl FnOnce() -> R) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .err()
        .expect("no panic");
    match payload.downcast::<ts_goport::core::GoPanic>() {
        Ok(panic) => panic.message,
        Err(_) => panic!("not a Go panic"),
    }
}

// Go: tspath/typed_paths_test.go:10 TestToRootedFilePath and :275
// TestToRootedFilePathRequiresRoot (ts#64159): the `ToRootedPath` asserts,
// on the API copy (`api::to_rooted_path`, session_p2.rs).
// PORT: Go `ToRootedFilePath` and `ToRootedDirectoryPath` are
// `ToRootedPath` with a typed result, so one call checks the three.
#[test]
fn to_rooted_path_matches_go_to_rooted_path() {
    assert_eq!(
        to_rooted_path("./src/../src/a.ts", "/project"),
        "/project/src/a.ts"
    );
    assert_eq!(to_rooted_path("/project/src/", "/ignored"), "/project/src");
    assert_eq!(to_rooted_path("/", "/ignored"), "/");
    assert_eq!(
        to_rooted_path("file:///project/src/a.ts", "/ignored"),
        "file:///project/src/a.ts"
    );
    assert_eq!(
        to_rooted_path("^/untitled/ts-nul-authority/Untitled-1", "/ignored"),
        "^/untitled/ts-nul-authority/Untitled-1"
    );
    for (input, expected) in [
        ("c:", "c:/"),
        ("//server", "//server/"),
        ("file://server", "file://server/"),
        (
            "^/~ts-uri~/custom/ts-nul-authority",
            "^/~ts-uri~/custom/ts-nul-authority/",
        ),
        (
            "^/~ts-uri~/custom/authority?query",
            "^/~ts-uri~/custom/authority?query/",
        ),
    ] {
        assert_eq!(to_rooted_path(input, "/ignored"), expected, "{input}");
    }
    assert_eq!(to_rooted_path("/a://b?x/../y", "/ignored"), "/a:/y");
    for input in [
        "http://server?query#fragment",
        "http://server?x/../y",
        "file:///c:?query/path",
    ] {
        assert_eq!(
            go_panic_text(|| to_rooted_path(input, "/ignored")),
            "path must not contain a URL query or fragment",
            "{input}"
        );
    }
    assert_eq!(
        go_panic_text(|| to_rooted_path("file.ts?query/..", "http://server/base")),
        "relative URL path must not contain a query or fragment"
    );
    assert_eq!(
        go_panic_text(|| to_rooted_path("", "/project")),
        "path must not be empty"
    );
    assert_eq!(
        go_panic_text(|| to_rooted_path("src/a.ts", "")),
        "path must be rooted"
    );
}

// Go: api/proto.go:393 DocumentIdentifier.ToFileName (ts#64159). Port-only
// test (api skeptic, bump D wave 2b): a file name is rooted with Go
// `tspath.ToRootedFilePath`, so the zero identifier (a request without the
// field) and a URL name with a query or fragment panic as in Go N'. A URI
// gives its file name.
#[test]
fn document_identifier_to_file_name_roots_like_go() {
    let name = |file_name: &str| DocumentIdentifier {
        file_name: file_name.to_string(),
        ..Default::default()
    };
    assert_eq!(name("src/../a.ts").to_file_name("/p"), "/p/a.ts");
    assert_eq!(
        DocumentIdentifier {
            uri: ts_goport::lsp::lsproto::DocumentUri("file:///p/a.ts".to_string()),
            ..Default::default()
        }
        .to_file_name("/q"),
        "/p/a.ts"
    );
    assert_eq!(
        go_panic_text(|| DocumentIdentifier::default().to_file_name("/p")),
        "path must not be empty"
    );
    for file_name in ["file:///a.ts?x", "http://h/a.ts#f"] {
        assert_eq!(
            go_panic_text(|| name(file_name).to_file_name("/p")),
            "path must not contain a URL query or fragment",
            "{file_name}"
        );
    }
}
