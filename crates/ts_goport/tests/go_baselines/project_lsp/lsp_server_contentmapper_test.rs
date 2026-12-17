//! Port of Go `internal/lsp/server_contentmapper_test.go` (tsgo#4712,
//! ts#65047, ts#65849).
//!
//! PORT: Go `<-client.Server.InitComplete()` has no port (see
//! `lsptestutil`). Go `<-unregisteredSignal` waits up to 120 s here, the
//! request timeout of `lsptestutil`.

use std::collections::BTreeMap;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ts_goport::frontend::json::json_unmarshal;
use ts_goport::frontend::json_ext::LspAny;
use ts_goport::frontend::vfs::Fs;
use ts_goport::lsp::lsproto;

use super::lsptestutil::{self, LspClient, result_response};
use super::projecttestutil::{self, files};
use super::util::uri;
use crate::support::contentmappertest;

// Go: server_contentmapper_test.go:28 component
const COMPONENT: &str = r#"<component name="ProfileCard">
<template><h1>{{ title }}</h1></template>
<script lang="ts">
export const title = "Profile";
</script>"#;

/// The one document filter of a registration's document selector has the
/// relative pattern `*.vue` of the project directory.
fn assert_project_vue_pattern(selector: &lsproto::DocumentSelectorOrNull) {
    let filters = selector.document_selector.as_ref().expect("a selector");
    assert_eq!(filters.len(), 1);
    let pattern = filters[0]
        .pattern
        .as_ref()
        .and_then(|pattern| pattern.pattern.relative_pattern.as_ref())
        .expect("a relative pattern");
    let base_uri = pattern.base_uri.uri.as_ref().expect("a base URI");
    assert_eq!(base_uri.0, "file:///home/project");
    assert_eq!(pattern.pattern, "*.vue");
}

/// Go `client.SendRequest(t, lsproto.RequestInfo[any, any]{Method: request.method}, request.params)`.
/// PORT: the parameters are JSON text. The answer must be null, not an error.
fn assert_null_fallback(client: &LspClient, method: &'static lsproto::Method, params: &str) {
    let mut value = LspAny::default();
    json_unmarshal(params.as_bytes(), &mut value, &[])
        .unwrap_or_else(|err| panic!("{}: {err:?}", method.0));
    let info: &'static lsproto::RequestInfo<LspAny, LspAny> =
        Box::leak(Box::new(lsproto::RequestInfo::new(method)));
    let (response, result) = client.send_request(info, value);
    assert!(
        response.error.is_none(),
        "{}: expected null fallback, got {:?}",
        method.0,
        response.error
    );
    assert_eq!(
        result,
        Some(LspAny::Null),
        "{}: expected null fallback",
        method.0
    );
}

/// Go `lsproto.TextDocumentIdentifier{Uri: uri}`.
fn document(u: &lsproto::DocumentUri) -> lsproto::TextDocumentIdentifier {
    lsproto::TextDocumentIdentifier { uri: u.clone() }
}

child_test! {
    // Go: server_contentmapper_test.go:22 TestSetContentMapperContributionsBeforeDidOpen
    // PORT: Go `bundled.Embedded` is always true in the port, so the skip is dropped.
    fn set_content_mapper_contributions_before_did_open() {
        let mapper = contentmappertest::package_json(contentmappertest::COMPONENT_MAPPER);
        let file_map = files(&[
            (
                "/home/project/tsconfig.json",
                r#"{
			"compilerOptions": { "target": "es2020", "module": "esnext", "moduleResolution": "bundler", "strict": true },
			"contentMappers": [ { "package": "mapper", "extensions": [".vue"], "include": ["*.vue"] } ]
		}"#,
            ),
            ("/home/project/node_modules/mapper/package.json", mapper.as_str()),
            ("/home/project/ProfileCard.vue", COMPONENT),
        ]);

        let registrations: Arc<Mutex<Vec<lsproto::Registration>>> = Arc::default();
        let unregistrations: Arc<Mutex<Vec<lsproto::Unregistration>>> = Arc::default();
        let (unregistered_tx, unregistered_rx) = sync_channel::<()>(1);
        let on_server_request: lsptestutil::ServerRequestHandler = {
            let registrations = registrations.clone();
            let unregistrations = unregistrations.clone();
            Arc::new(move |req| {
                if req.method == lsproto::Method::WORKSPACE_CONFIGURATION {
                    return Some(result_response(
                        req,
                        vec![LspAny::Null, LspAny::Null, LspAny::Null, LspAny::Null],
                    ));
                }
                if req.method == lsproto::Method::CLIENT_REGISTER_CAPABILITY {
                    let params = lsproto::unmarshal_params::<lsproto::RegistrationParams>(req)
                        .unwrap_or_else(|err| panic!("RegistrationParams: {}", err.error()));
                    registrations
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend(params.registrations);
                    return Some(result_response(req, lsproto::Null));
                }
                if req.method == lsproto::Method::CLIENT_UNREGISTER_CAPABILITY {
                    let params = lsproto::unmarshal_params::<lsproto::UnregistrationParams>(req)
                        .unwrap_or_else(|err| panic!("UnregistrationParams: {}", err.error()));
                    unregistrations
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend(params.unregisterations);
                    let _ = unregistered_tx.try_send(());
                    return Some(result_response(req, lsproto::Null));
                }
                None
            })
        };

        let mut setup = lsptestutil::server_setup("/home/project", file_map);
        setup.spawner = Some(contentmappertest::new_spawner);
        let fs = projecttestutil::current_map_fs_for_test().fs();
        let client = lsptestutil::new_lsp_client(setup, Some(on_server_request), None);

        let caps = lsproto::ClientCapabilities {
            workspace: Some(lsproto::WorkspaceClientCapabilities {
                file_operations: Some(lsproto::FileOperationClientCapabilities {
                    dynamic_registration: Some(true),
                    will_rename: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            text_document: Some(lsproto::TextDocumentClientCapabilities {
                filters: Some(lsproto::TextDocumentFilterClientCapabilities {
                    relative_pattern_support: Some(true),
                }),
                synchronization: Some(lsproto::TextDocumentSyncClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                document_symbol: Some(lsproto::DocumentSymbolClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                folding_range: Some(lsproto::FoldingRangeClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                selection_range: Some(lsproto::SelectionRangeClientCapabilities {
                    dynamic_registration: Some(true),
                }),
                inlay_hint: Some(lsproto::InlayHintClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                code_lens: Some(lsproto::CodeLensClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                code_action: Some(lsproto::CodeActionClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                formatting: Some(lsproto::DocumentFormattingClientCapabilities {
                    dynamic_registration: Some(true),
                }),
                range_formatting: Some(lsproto::DocumentRangeFormattingClientCapabilities {
                    dynamic_registration: Some(true),
                    ..Default::default()
                }),
                on_type_formatting: Some(lsproto::DocumentOnTypeFormattingClientCapabilities {
                    dynamic_registration: Some(true),
                }),
                linked_editing_range: Some(lsproto::LinkedEditingRangeClientCapabilities {
                    dynamic_registration: Some(true),
                }),
                call_hierarchy: Some(lsproto::CallHierarchyClientCapabilities {
                    dynamic_registration: Some(true),
                }),
                semantic_tokens: Some(lsproto::SemanticTokensClientCapabilities {
                    dynamic_registration: Some(true),
                    requests: Some(lsproto::ClientSemanticTokensRequestOptions::default()),
                    token_types: Vec::new(),
                    token_modifiers: Vec::new(),
                    formats: vec![lsproto::TokenFormat::RELATIVE],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (init_msg, init_result) = client.send_request(
            &lsproto::INITIALIZE_INFO,
            lsproto::InitializeParams {
                capabilities: Some(caps),
                root_uri: lsproto::DocumentUriOrNull {
                    document_uri: Some(uri("file:///home/project")),
                },
                initialization_options: Some(lsproto::InitializationOptionsOrNull {
                    initialization_options: Some(lsproto::InitializationOptions {
                        run_external_code: Some(true),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        );
        assert!(
            init_result.is_some() && init_msg.error.is_none(),
            "initialize failed"
        );
        client.send_notification(&lsproto::INITIALIZED_INFO, lsproto::InitializedParams::default());

        let u = uri("file:///home/project/ProfileCard.vue");
        let (msg, result) = client.send_request(
            &lsproto::CUSTOM_SET_CONTENT_MAPPER_CONTRIBUTIONS_INFO,
            lsproto::SetContentMapperContributionsParams {
                open_documents: vec![document(&u)],
                contributions: vec![Some(lsproto::ContentMapperContribution {
                    contributor_id: "test".to_string(),
                    extensions: Some(vec![".vue".to_string(), ".svelte".to_string()]),
                    inferred_project_contribution: None,
                })],
            },
        );
        assert!(result.is_some() && msg.error.is_none());

        let registered = registrations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert!(!registered.is_empty(), "expected dynamic registrations");
        let mut expected_mapper_registrations: BTreeMap<&str, bool> = [
            "content-mapper-did-open",
            "content-mapper-did-change",
            "content-mapper-did-close",
            "content-mapper-semantic-tokens",
            "content-mapper-document-symbol",
            "content-mapper-folding-range",
            "content-mapper-selection-range",
            "content-mapper-inlay-hint",
            "content-mapper-code-lens",
            "content-mapper-code-action",
            "content-mapper-formatting",
            "content-mapper-range-formatting",
            "content-mapper-on-type-formatting",
            "content-mapper-linked-editing",
            "content-mapper-call-hierarchy",
            "content-mapper-will-rename-files",
        ]
        .into_iter()
        .map(|id| (id, false))
        .collect();
        for registration in &registered {
            match expected_mapper_registrations.get_mut(registration.id.as_str()) {
                Some(found) => *found = true,
                None => assert!(
                    !registration.id.starts_with("content-mapper-"),
                    "unexpected unsupported content mapper registration {:?}",
                    registration.id
                ),
            }
            if registration.id == "content-mapper-did-open" {
                let options = registration
                    .register_options
                    .as_ref()
                    .and_then(|options| options.text_document_did_open.as_ref())
                    .expect("expected textDocument/didOpen register options");
                assert_project_vue_pattern(&options.document_selector);
            }
            // ts#63951
            if registration.id == "content-mapper-code-action" {
                let options = registration
                    .register_options
                    .as_ref()
                    .and_then(|options| options.text_document_code_action.as_ref())
                    .expect("expected textDocument/codeAction register options");
                assert_eq!(
                    options.code_action_kinds.clone().expect("code action kinds"),
                    super::lsp_server_projectinfo_test::expected_code_action_kinds()
                );
            }
            if registration.id == "content-mapper-semantic-tokens" {
                let options = registration
                    .register_options
                    .as_ref()
                    .and_then(|options| options.text_document_semantic_tokens.as_ref())
                    .expect("expected textDocument/semanticTokens register options");
                assert_project_vue_pattern(&options.document_selector);
            }
        }
        for registration in &registered {
            if registration.id == "content-mapper-will-rename-files" {
                // Rename filters deliberately cover the whole extension, even for narrowed selectors.
                let filters = registration
                    .register_options
                    .as_ref()
                    .and_then(|options| options.workspace_will_rename_files.as_ref())
                    .map(|options| &options.filters)
                    .expect("expected workspace/willRenameFiles register options");
                assert_eq!(filters.len(), 1);
                let pattern = filters[0].pattern.as_ref().expect("a pattern");
                assert_eq!(pattern.glob, "**/*.vue");
            }
        }
        for (id, found) in &expected_mapper_registrations {
            assert!(*found, "expected {id} registration for .vue");
        }

        client.send_notification(
            &lsproto::TEXT_DOCUMENT_DID_OPEN_INFO,
            lsproto::DidOpenTextDocumentParams {
                text_document: Some(lsproto::TextDocumentItem {
                    uri: u.clone(),
                    language_id: lsproto::LanguageKind("vue".into()),
                    version: 1,
                    text: COMPONENT.to_string(),
                }),
            },
        );
        let position = lsproto::Position {
            line: 3,
            character: 15,
        };
        let (hover_msg, hover) = client.send_request(
            &lsproto::TEXT_DOCUMENT_HOVER_INFO,
            lsproto::HoverParams {
                text_document: document(&u),
                position,
                ..Default::default()
            },
        );
        assert!(hover.is_some() && hover_msg.error.is_none());
        assert!(
            hover.is_some_and(|hover| hover.hover.is_some()),
            "expected hover after first foreign didOpen"
        );

        Fs::write_file(
            &*fs,
            "/home/project/tsconfig.json",
            r#"{
		"compilerOptions": { "target": "es2020", "module": "esnext", "moduleResolution": "bundler", "strict": true }
	}"#,
        )
        .unwrap_or_else(|err| panic!("WriteFile: {err:?}"));
        client.send_notification(
            &lsproto::WORKSPACE_DID_CHANGE_WATCHED_FILES_INFO,
            lsproto::DidChangeWatchedFilesParams {
                changes: vec![Some(lsproto::FileEvent {
                    uri: uri("file:///home/project/tsconfig.json"),
                    type_: lsproto::FileChangeType::CHANGED,
                })],
            },
        );
        let (hover_msg, hover) = client.send_request(
            &lsproto::TEXT_DOCUMENT_HOVER_INFO,
            lsproto::HoverParams {
                text_document: document(&u),
                position,
                ..Default::default()
            },
        );
        assert!(
            hover_msg.error.is_none(),
            "request before didClose should return a null result"
        );
        assert!(hover.is_none_or(|hover| hover.hover.is_none()));
        let (diagnostic_msg, diagnostics) = client.send_request(
            &lsproto::TEXT_DOCUMENT_DIAGNOSTIC_INFO,
            lsproto::DocumentDiagnosticParams {
                text_document: document(&u),
                ..Default::default()
            },
        );
        assert!(
            diagnostics.is_some() && diagnostic_msg.error.is_none(),
            "diagnostics before didClose should return an empty report"
        );
        let report = diagnostics
            .and_then(|diagnostics| diagnostics.full_document_diagnostic_report)
            .expect("expected a full document diagnostic report");
        assert!(report.items.is_empty());
        let (completion_msg, completion) = client.send_request(
            &lsproto::TEXT_DOCUMENT_COMPLETION_INFO,
            lsproto::CompletionParams {
                text_document: document(&u),
                position,
                ..Default::default()
            },
        );
        assert!(completion.is_some() && completion_msg.error.is_none());
        assert!(
            completion.is_some_and(|completion| completion.items.is_none() && completion.list.is_none())
        );
        let (references_msg, references) = client.send_request(
            &lsproto::TEXT_DOCUMENT_REFERENCES_INFO,
            lsproto::ReferenceParams {
                text_document: document(&u),
                position,
                context: Some(lsproto::ReferenceContext {
                    include_declaration: true,
                }),
                ..Default::default()
            },
        );
        assert!(references.is_some() && references_msg.error.is_none());
        assert!(references.is_some_and(|references| references.locations.is_none()));
        let (rename_msg, rename) = client.send_request(
            &lsproto::TEXT_DOCUMENT_RENAME_INFO,
            lsproto::RenameParams {
                text_document: document(&u),
                position,
                new_name: "renamed".to_string(),
                ..Default::default()
            },
        );
        assert!(rename.is_some() && rename_msg.error.is_none());
        assert!(rename.is_some_and(|rename| rename.workspace_edit.is_none()));
        const DOCUMENT: &str = r#""textDocument": {"uri": "file:///home/project/ProfileCard.vue"}"#;
        const POSITION: &str = r#""position": {"line": 3, "character": 15}"#;
        const RANGE: &str = r#"{"start": {"line": 3, "character": 15}, "end": {"line": 3, "character": 15}}"#;
        const OPTIONS: &str = r#""options": {"tabSize": 4, "insertSpaces": true}"#;
        let at_document = format!("{{{DOCUMENT}}}");
        let at_position = format!("{{{DOCUMENT}, {POSITION}}}");
        let at_range = format!(r#"{{{DOCUMENT}, "range": {RANGE}}}"#);
        let item = format!(
            r#"{{"item": {{"name": "stale", "kind": 12, "uri": "file:///home/project/ProfileCard.vue", "range": {RANGE}, "selectionRange": {RANGE}}}}}"#
        );
        for (method, params) in [
            (&lsproto::Method::TEXT_DOCUMENT_SIGNATURE_HELP, &at_position),
            (&lsproto::Method::TEXT_DOCUMENT_DEFINITION, &at_position),
            (&lsproto::Method::TEXT_DOCUMENT_TYPE_DEFINITION, &at_position),
            (&lsproto::Method::TEXT_DOCUMENT_IMPLEMENTATION, &at_position),
            (&lsproto::Method::TEXT_DOCUMENT_DOCUMENT_HIGHLIGHT, &at_position),
            (
                &lsproto::Method::TEXT_DOCUMENT_CODE_ACTION,
                &format!(r#"{{{DOCUMENT}, "range": {RANGE}, "context": {{"diagnostics": []}}}}"#),
            ),
            (&lsproto::Method::TEXT_DOCUMENT_SEMANTIC_TOKENS_FULL, &at_document),
            (&lsproto::Method::TEXT_DOCUMENT_SEMANTIC_TOKENS_RANGE, &at_range),
            (&lsproto::Method::TEXT_DOCUMENT_DOCUMENT_SYMBOL, &at_document),
            (&lsproto::Method::TEXT_DOCUMENT_FOLDING_RANGE, &at_document),
            (
                &lsproto::Method::TEXT_DOCUMENT_SELECTION_RANGE,
                &format!(r#"{{{DOCUMENT}, "positions": [{{"line": 3, "character": 15}}]}}"#),
            ),
            (&lsproto::Method::TEXT_DOCUMENT_INLAY_HINT, &at_range),
            (&lsproto::Method::TEXT_DOCUMENT_CODE_LENS, &at_document),
            (
                &lsproto::Method::TEXT_DOCUMENT_FORMATTING,
                &format!("{{{DOCUMENT}, {OPTIONS}}}"),
            ),
            (
                &lsproto::Method::TEXT_DOCUMENT_RANGE_FORMATTING,
                &format!(r#"{{{DOCUMENT}, "range": {RANGE}, {OPTIONS}}}"#),
            ),
            (
                &lsproto::Method::TEXT_DOCUMENT_ON_TYPE_FORMATTING,
                &format!(r#"{{{DOCUMENT}, {POSITION}, "ch": ";", {OPTIONS}}}"#),
            ),
            (&lsproto::Method::TEXT_DOCUMENT_LINKED_EDITING_RANGE, &at_position),
            (&lsproto::Method::TEXT_DOCUMENT_PREPARE_CALL_HIERARCHY, &at_position),
            (&lsproto::Method::TEXT_DOCUMENT_PREPARE_RENAME, &at_position),
            (&lsproto::Method::CALL_HIERARCHY_INCOMING_CALLS, &item),
            (&lsproto::Method::CALL_HIERARCHY_OUTGOING_CALLS, &item),
            (
                &lsproto::Method::WORKSPACE_WILL_RENAME_FILES,
                &r#"{"files": [{"oldUri": "file:///home/project/ProfileCard.vue", "newUri": "file:///home/project/Renamed.vue"}]}"#.to_string(),
            ),
        ] {
            assert_null_fallback(&client, method, params);
        }
        let stale_completion_item = lsproto::CompletionItem {
            label: "stale".to_string(),
            data: Some(lsproto::CompletionItemData {
                file_name: "/home/project/ProfileCard.vue".to_string(),
                position: 0,
                name: "stale".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (completion_resolve_msg, completion_item) = client.send_request(
            &lsproto::COMPLETION_ITEM_RESOLVE_INFO,
            stale_completion_item.clone(),
        );
        assert!(completion_resolve_msg.error.is_none());
        assert_eq!(completion_item.flatten(), Some(stale_completion_item));
        let (code_lens_msg, _) = client.send_request(
            &lsproto::CODE_LENS_RESOLVE_INFO,
            lsproto::CodeLens {
                range: lsproto::Range {
                    start: position,
                    end: position,
                },
                command: None,
                data: Some(lsproto::CodeLensData {
                    uri: u.clone(),
                    kind: lsproto::CodeLensKind::REFERENCES,
                    position: 0,
                    ..Default::default()
                }),
            },
        );
        assert_eq!(
            code_lens_msg.error.map(|error| error.code),
            Some(lsproto::ErrorCode::CONTENT_MODIFIED.0)
        );
        unregistered_rx
            .recv_timeout(Duration::from_mins(2))
            .unwrap_or_else(|err| panic!("expected an unregistration: {err}"));
        let unregistered = unregistrations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert!(!unregistered.is_empty(), "expected dynamic unregistration");
        let mut expected_unregistrations: BTreeMap<&str, bool> = expected_mapper_registrations
            .keys()
            .map(|id| (*id, false))
            .collect();
        for unregistration in &unregistered {
            match expected_unregistrations.get_mut(unregistration.id.as_str()) {
                Some(found) => *found = true,
                None => assert!(
                    !unregistration.id.starts_with("content-mapper-"),
                    "unexpected unsupported content mapper unregistration {:?}",
                    unregistration.id
                ),
            }
        }
        for (id, found) in &expected_unregistrations {
            assert!(*found, "expected {id} unregistration");
        }

        client.send_notification(
            &lsproto::TEXT_DOCUMENT_DID_CLOSE_INFO,
            lsproto::DidCloseTextDocumentParams {
                text_document: document(&u),
            },
        );
    }
}

/// Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption (the body of the table)
/// PORT: Go reads `app.box` from the program of the server's session. The
/// server has its own thread here, so the hover of `version` in `main.ts`
/// shows whether the mapper made the text `export const version = 7;`.
/// Without the mapper the import has no symbol and no hover.
fn run_external_code_server_option_and_initialization_option(
    server_option: bool,
    initialization_option: Option<bool>,
    expect_content_mappings: bool,
) {
    const MAIN_TEXT: &str =
        "import { version } from \"./app.box\";\nexport const twice: number = version * 2;\n";
    let mapper = contentmappertest::package_json(contentmappertest::TRANSFORMING_MAPPER);
    let file_map = files(&[
        (
            "/home/project/tsconfig.json",
            r#"{
			"compilerOptions": { "target": "es2020", "module": "esnext", "moduleResolution": "bundler", "strict": true },
			"contentMappers": [ { "package": "mapper", "extensions": [".box"] } ]
		}"#,
        ),
        (
            "/home/project/node_modules/mapper/package.json",
            mapper.as_str(),
        ),
        (
            "/home/project/app.box",
            "export const version = #{target};\n",
        ),
        ("/home/project/main.ts", MAIN_TEXT),
    ]);
    let on_server_request: lsptestutil::ServerRequestHandler = Arc::new(|req| {
        if req.method == lsproto::Method::WORKSPACE_CONFIGURATION {
            return Some(result_response(
                req,
                vec![LspAny::Null, LspAny::Null, LspAny::Null, LspAny::Null],
            ));
        }
        if req.method == lsproto::Method::CLIENT_REGISTER_CAPABILITY
            || req.method == lsproto::Method::CLIENT_UNREGISTER_CAPABILITY
        {
            return Some(result_response(req, lsproto::Null));
        }
        None
    });
    let mut setup = lsptestutil::server_setup("/home/project", file_map);
    setup.spawner = Some(contentmappertest::new_spawner);
    setup.run_external_code = server_option;
    let client = lsptestutil::new_lsp_client(setup, Some(on_server_request), None);

    let (init_msg, init_result) = client.send_request(
        &lsproto::INITIALIZE_INFO,
        lsproto::InitializeParams {
            capabilities: Some(lsproto::ClientCapabilities::default()),
            root_uri: lsproto::DocumentUriOrNull {
                document_uri: Some(uri("file:///home/project")),
            },
            initialization_options: Some(lsproto::InitializationOptionsOrNull {
                initialization_options: Some(lsproto::InitializationOptions {
                    run_external_code: initialization_option,
                    ..Default::default()
                }),
            }),
            ..Default::default()
        },
    );
    assert!(
        init_result.is_some() && init_msg.error.is_none(),
        "initialize failed"
    );
    client.send_notification(
        &lsproto::INITIALIZED_INFO,
        lsproto::InitializedParams::default(),
    );

    let u = uri("file:///home/project/main.ts");
    client.send_notification(
        &lsproto::TEXT_DOCUMENT_DID_OPEN_INFO,
        lsproto::DidOpenTextDocumentParams {
            text_document: Some(lsproto::TextDocumentItem {
                uri: u.clone(),
                language_id: lsproto::LanguageKind::TYPE_SCRIPT,
                version: 1,
                text: MAIN_TEXT.to_string(),
            }),
        },
    );
    let (hover_msg, hover) = client.send_request(
        &lsproto::TEXT_DOCUMENT_HOVER_INFO,
        lsproto::HoverParams {
            text_document: document(&u),
            position: lsproto::Position {
                line: 1,
                character: 29,
            },
            ..Default::default()
        },
    );
    assert!(hover_msg.error.is_none(), "{:?}", hover_msg.error);
    let text = hover
        .and_then(|hover| hover.hover)
        .and_then(|hover| hover.contents.markup_content)
        .map(|content| content.value);
    assert_eq!(text.is_some(), expect_content_mappings, "{text:?}");
    if let Some(text) = text {
        assert!(text.contains("const version: 7"), "{text}");
    }
}

child_test! {
    // Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption/neither (ts#65849)
    fn run_external_code_neither() {
        run_external_code_server_option_and_initialization_option(false, None, false);
    }
}

child_test! {
    // Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption/initialization option false (ts#65849)
    fn run_external_code_initialization_option_false() {
        run_external_code_server_option_and_initialization_option(false, Some(false), false);
    }
}

child_test! {
    // Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption/server option (ts#65849)
    fn run_external_code_server_option() {
        run_external_code_server_option_and_initialization_option(true, None, true);
    }
}

child_test! {
    // Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption/initialization option (ts#65849)
    fn run_external_code_initialization_option() {
        run_external_code_server_option_and_initialization_option(false, Some(true), true);
    }
}

child_test! {
    // Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption/both (ts#65849)
    fn run_external_code_both() {
        run_external_code_server_option_and_initialization_option(true, Some(true), true);
    }
}

child_test! {
    // Go: server_contentmapper_test.go:323 TestRunExternalCodeServerOptionAndInitializationOption/server option with initialization option false (ts#65849)
    fn run_external_code_server_option_with_initialization_option_false() {
        run_external_code_server_option_and_initialization_option(true, Some(false), true);
    }
}

child_test! {
    // PORT: not in Go. The search of another project runs on a search thread
    // (`ls/search_thread.rs`). It gave the places of the text that the mapper
    // made, so the rename changed the wrong text of the component.
    fn cross_project_rename_in_content_mapped_file() {
        const LIB: &str = "export const title = \"Profile\";\n";
        const COMPONENT: &str = "<template><h1>Card</h1></template>\n<script lang=\"ts\">\nimport { title } from \"../lib/title\";\ntitle.length;\n</script>";
        const APP_CONFIG: &str = r#"{
			"compilerOptions": { "composite": true, "module": "esnext", "moduleResolution": "bundler" },
			"contentMappers": [ { "package": "mapper", "extensions": [".vue"] } ],
			"files": ["Card.vue"],
			"references": [{ "path": "../lib" }]
		}"#;
        let mapper = contentmappertest::package_json(contentmappertest::COMPONENT_MAPPER);
        let mut setup = lsptestutil::server_setup(
            "/root",
            files(&[
                (
                    "/root/tsconfig.json",
                    r#"{ "files": [], "references": [{ "path": "./lib" }, { "path": "./app" }] }"#,
                ),
                (
                    "/root/lib/tsconfig.json",
                    r#"{ "compilerOptions": { "composite": true }, "files": ["title.ts"] }"#,
                ),
                ("/root/lib/title.ts", LIB),
                ("/root/app/tsconfig.json", APP_CONFIG),
                ("/root/app/Card.vue", COMPONENT),
                ("/root/node_modules/mapper/package.json", mapper.as_str()),
            ]),
        );
        setup.spawner = Some(contentmappertest::new_spawner);
        let client = lsptestutil::new_lsp_client(setup, None, None);
        let (message, _) = client.send_request(
            &lsproto::INITIALIZE_INFO,
            lsproto::InitializeParams {
                capabilities: Some(lsproto::ClientCapabilities::default()),
                root_uri: lsproto::DocumentUriOrNull {
                    document_uri: Some(uri("file:///root")),
                },
                initialization_options: Some(lsproto::InitializationOptionsOrNull {
                    initialization_options: Some(lsproto::InitializationOptions {
                        run_external_code: Some(true),
                        ..Default::default()
                    }),
                }),
                ..Default::default()
            },
        );
        assert!(message.error.is_none(), "{:?}", message.error);
        client.send_notification(
            &lsproto::INITIALIZED_INFO,
            lsproto::InitializedParams::default(),
        );
        let lib = uri("file:///root/lib/title.ts");
        client.send_notification(
            &lsproto::TEXT_DOCUMENT_DID_OPEN_INFO,
            lsproto::DidOpenTextDocumentParams {
                text_document: Some(lsproto::TextDocumentItem {
                    uri: lib.clone(),
                    language_id: lsproto::LanguageKind::TYPE_SCRIPT,
                    text: LIB.to_string(),
                    ..Default::default()
                }),
            },
        );
        let (message, rename) = client.send_request(
            &lsproto::TEXT_DOCUMENT_RENAME_INFO,
            lsproto::RenameParams {
                text_document: document(&lib),
                position: lsproto::Position { line: 0, character: 13 },
                new_name: "heading".to_string(),
                ..Default::default()
            },
        );
        assert!(message.error.is_none(), "{:?}", message.error);
        let changes = rename
            .and_then(|rename| rename.workspace_edit)
            .and_then(|edit| edit.changes)
            .expect("the edits of the rename");
        let mut places: Vec<(u32, u32)> = changes[&uri("file:///root/app/Card.vue")]
            .iter()
            .flatten()
            .map(|edit| (edit.range.start.line, edit.range.start.character))
            .collect();
        places.sort_unstable();
        assert_eq!(places, [(2, 9), (3, 0)]);
    }
}
