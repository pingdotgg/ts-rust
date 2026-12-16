//! Port of Go `internal/lsp/server_documenthighlight_test.go` (ts#65681).

use std::sync::Arc;

use ts_goport::lsp::lsproto;

use super::lsptestutil::{self, result_response};
use super::projecttestutil::{self, files};
use super::util::uri;

/// Go: server_documenthighlight_test.go:17 TestDocumentHighlightsWithEquivalentFileURIs (the body of the table)
/// PORT: the harness wraps the file system with the bundled files; the
/// project has `noLib`, so the server reads none of them.
fn document_highlights_with_equivalent_file_uris(
    root: &str,
    document_uri: &str,
    case_sensitive: bool,
) {
    const CONTENTS: &str = "import { greet } from './library';\ngreet('Ada');\ngreet('Lin');\n";
    let file_map = files(&[
        (
            &format!("{root}/tsconfig.json"),
            r#"{"compilerOptions":{"noLib":true}}"#,
        ),
        (
            &format!("{root}/library.ts"),
            "export function greet(name: string) { return name; }",
        ),
        (&format!("{root}/main.ts"), CONTENTS),
    ]);
    let mut setup = lsptestutil::server_setup(root, files(&[]));
    setup.files = Some(projecttestutil::wrapped_map_fs(file_map, case_sensitive).0);
    let on_server_request: lsptestutil::ServerRequestHandler = Arc::new(|req| {
        (req.method == lsproto::Method::CLIENT_REGISTER_CAPABILITY
            || req.method == lsproto::Method::CLIENT_UNREGISTER_CAPABILITY)
            .then(|| result_response(req, lsproto::Null))
    });
    let client = lsptestutil::new_lsp_client(setup, Some(on_server_request), None);

    let (init_msg, _) = client.send_request(
        &lsproto::INITIALIZE_INFO,
        lsproto::InitializeParams {
            capabilities: Some(lsproto::ClientCapabilities::default()),
            ..Default::default()
        },
    );
    assert!(init_msg.error.is_none(), "Initialize failed");
    client.send_notification(
        &lsproto::INITIALIZED_INFO,
        lsproto::InitializedParams::default(),
    );

    client.send_notification(
        &lsproto::TEXT_DOCUMENT_DID_OPEN_INFO,
        lsproto::DidOpenTextDocumentParams {
            text_document: Some(lsproto::TextDocumentItem {
                uri: uri(document_uri),
                language_id: lsproto::LanguageKind::TYPE_SCRIPT,
                text: CONTENTS.to_string(),
                ..Default::default()
            }),
        },
    );
    let (message, result) = client.send_request(
        &lsproto::TEXT_DOCUMENT_DOCUMENT_HIGHLIGHT_INFO,
        lsproto::DocumentHighlightParams {
            text_document: lsproto::TextDocumentIdentifier {
                uri: uri(document_uri),
            },
            position: lsproto::Position {
                line: 1,
                character: 2,
            },
            ..Default::default()
        },
    );
    assert!(message.error.is_none(), "Document highlight request failed");
    let highlights = result
        .and_then(|result| result.document_highlights)
        .expect("expected document highlights");
    let mut ranges: Vec<[u32; 4]> = highlights
        .iter()
        .map(|highlight| highlight.range)
        .map(|range| {
            [
                range.start.line,
                range.start.character,
                range.end.line,
                range.end.character,
            ]
        })
        .collect();
    ranges.sort_unstable();
    assert_eq!(ranges, [[0, 9, 0, 14], [1, 0, 1, 5], [2, 0, 2, 5]]);
}

child_test! {
    // Go: server_documenthighlight_test.go:26 TestDocumentHighlightsWithEquivalentFileURIs/Windows drive
    fn document_highlights_windows_drive() {
        document_highlights_with_equivalent_file_uris("c:/Project", "file:///C:/Project/main.ts", false);
    }
}

child_test! {
    // Go: server_documenthighlight_test.go:27 TestDocumentHighlightsWithEquivalentFileURIs/escaped filename
    fn document_highlights_escaped_filename() {
        document_highlights_with_equivalent_file_uris("/Project", "file:///Project/%6Dain.ts", true);
    }
}

child_test! {
    // Go: server_documenthighlight_test.go:28 TestDocumentHighlightsWithEquivalentFileURIs/unescaped @ in directory
    fn document_highlights_unescaped_at_in_directory() {
        document_highlights_with_equivalent_file_uris("/tmp/a@b/proj", "file:///tmp/a@b/proj/main.ts", true);
    }
}
