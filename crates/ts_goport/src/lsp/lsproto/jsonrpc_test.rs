//! Port of internal/lsp/lsproto/jsonrpc_test.go.
//!
//! PORT: Go `t.Parallel()` is dropped (cargo runs tests in parallel).

use crate::jsonrpc::{
    CODE_INTERNAL_ERROR, CODE_INVALID_PARAMS, ResponseError, new_id_int, new_id_string,
};
use crate::lsp::lsproto::prelude::*;

// Go: jsonrpc_test.go:12 TestMarshalMessage (ts#65407)
// PORT: the text has no byte that is not UTF-8, because a Rust string has none.
#[test]
fn test_marshal_message() {
    let text = || "utf8 <b>&amp; \"quoted\" \u{2028}".to_string();
    let hover = Hover {
        contents: MarkupContentOrStringOrMarkedStringWithLanguageOrMarkedStrings {
            markup_content: Some(MarkupContent {
                kind: MarkupKind::MARKDOWN,
                value: text(),
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let response = |id, result, error| ResponseMessage {
        id: Some(id),
        result,
        error,
        ..Default::default()
    };
    let error = ResponseError {
        code: -32601,
        message: text(),
        data: None,
    };
    let request = |id, method, params| RequestMessage {
        id,
        method,
        params: Some(params),
        ..Default::default()
    };
    let log = LogMessageParams {
        type_: MessageType::INFO,
        message: text(),
    };
    for msg in [
        response(new_id_int(1), Some(AnyValue::new(hover)), None),
        response(new_id_string("a"), None, None),
        response(new_id_int(2), None, Some(error)),
    ] {
        let expected = json_marshal(&msg, &[]).expect("the inner message marshals");
        let actual = json_marshal(&msg.message(), &[]).expect("the message marshals");
        assert_eq!(actual, expected);
    }
    for msg in [
        request(
            Some(new_id_string("ts1")),
            Method::WORKSPACE_CONFIGURATION,
            AnyValue::new(ConfigurationParams::default()),
        ),
        request(None, Method::WINDOW_LOG_MESSAGE, AnyValue::new(log)),
    ] {
        let expected = json_marshal(&msg, &[]).expect("the inner message marshals");
        let actual = json_marshal(&msg.message(), &[]).expect("the message marshals");
        assert_eq!(actual, expected);
    }
}

// Go: jsonrpc_test.go:39 TestResponseErrorString (ts#65500)
#[test]
fn test_response_error_string() {
    let error = |code, message: &str, data| ResponseError {
        code,
        message: message.to_string(),
        data,
    };
    let details = ["expected \"name\"", "line\nbreak"].map(|text| LspAny::String(text.to_string()));
    let details = [("details".to_string(), LspAny::Array(details.to_vec()))];
    let tests = [
        (
            "JSON details",
            Some(error(
                CODE_INVALID_PARAMS,
                "invalid params",
                Some(LspAny::Object(details.into_iter().collect())),
            )),
            "[-32602]: invalid params\n{\"details\":[\"expected \\\"name\\\"\",\"line\\nbreak\"]}",
        ),
        ("nil receiver", None, ""),
        (
            "nil data",
            Some(error(CODE_INTERNAL_ERROR, "failed", None)),
            "[-32603]: failed",
        ),
        // PORT: Go uses a channel. NaN is the value here that has no JSON.
        (
            "unmarshalable data",
            Some(error(
                CODE_INTERNAL_ERROR,
                "failed",
                Some(LspAny::Number(f64::NAN)),
            )),
            "[-32603]: failed",
        ),
    ];
    for (name, err, want) in tests {
        assert_eq!(ResponseError::string(err.as_ref()), want, "{name}");
        assert_eq!(ResponseError::error(err.as_ref()), want, "{name}");
    }
}
