//! Port of internal/lsp/lsproto/jsonrpc.go.
//!
//! PORT: the Go `any` fields `RequestMessage.Params` and
//! `ResponseMessage.Result` are `Option<AnyValue>` (`None` is nil), and
//! `Message.msg` is `Msg`. An inbound message keeps its params as the raw
//! `JsonValue`; the handler decodes them (`lsp.rs` `unmarshal_params`). Go
//! `UnmarshalJSON` methods are kept as `unmarshal_json`, which returns the
//! `GoError` chain (`errors::is(&err, &from_value(ErrorCode::X))` works on
//! it). `Custom` calls it and keeps only the error text, so callers that
//! test the error code call `unmarshal_json`.

use crate::lsp::lsproto::prelude::*;

// Go: `fmt.Errorf("%w: %w", code, err)`.
pub(crate) fn wrap_error_code(code: ErrorCode, err: GoError) -> GoError {
    let code = gostd::errors::from_value(code);
    gostd::errors::errorf(
        format!("{}: {}", code.error(), err.error()),
        vec![code, err],
    )
}

// Go: jsonrpc.go:12 NewID
// NewID creates an ID from an IntegerOrString value.
// This wrapper exists because lsproto has its own IntegerOrString type.
// PORT: Go returns `*jsonrpc.ID`; it is never nil, so the Rust result is
// the value.
pub fn new_id(raw_value: &IntegerOrString) -> crate::jsonrpc::ID {
    if let Some(s) = &raw_value.string {
        return crate::jsonrpc::new_id_string(s);
    }
    crate::jsonrpc::new_id_int(
        raw_value
            .integer
            // Go loads `*rawValue.Integer`: addr=0x0 (jsonrpc.go:16).
            .unwrap_or_else(|| crate::core::go_nil_dereference_at(0x0)),
    )
}

// Go: jsonrpc.go:19 Message
#[derive(Debug, Default)]
pub struct Message {
    pub kind: crate::jsonrpc::MessageKind,
    msg: Msg,
}

/// Go `any` that holds nil, a `*RequestMessage` or a `*ResponseMessage`.
#[derive(Debug, Default)]
enum Msg {
    #[default]
    Nil,
    Request(RequestMessage),
    Response(ResponseMessage),
}

/// The Go runtime panic of a failed type assertion `m.msg.(want)`.
#[cold]
#[track_caller]
fn interface_conversion_panic(msg: &Msg, want: &str) -> ! {
    let have = match msg {
        Msg::Nil => "nil",
        Msg::Request(_) => "*lsproto.RequestMessage",
        Msg::Response(_) => "*lsproto.ResponseMessage",
    };
    crate::core::go_panic(format!(
        "interface conversion: interface {{}} is {have}, not {want}"
    ))
}

impl Message {
    // Go: jsonrpc.go:24 AsRequest
    pub fn as_request(&self) -> &RequestMessage {
        match &self.msg {
            Msg::Request(msg) => msg,
            msg => interface_conversion_panic(msg, "*lsproto.RequestMessage"),
        }
    }

    // Go: jsonrpc.go:28 AsResponse
    pub fn as_response(&self) -> &ResponseMessage {
        match &self.msg {
            Msg::Response(msg) => msg,
            msg => interface_conversion_panic(msg, "*lsproto.ResponseMessage"),
        }
    }

    // PORT: Go shares the `*RequestMessage` pointer after `AsRequest`; Rust
    // moves the message out. It panics where `AsRequest` panics.
    pub fn into_request(self) -> RequestMessage {
        match self.msg {
            Msg::Request(msg) => msg,
            msg => interface_conversion_panic(&msg, "*lsproto.RequestMessage"),
        }
    }

    // PORT: Go shares the `*ResponseMessage` pointer after `AsResponse`;
    // Rust moves the message out. It panics where `AsResponse` panics.
    pub fn into_response(self) -> ResponseMessage {
        match self.msg {
            Msg::Response(msg) => msg,
            msg => interface_conversion_panic(&msg, "*lsproto.ResponseMessage"),
        }
    }

    // Go: jsonrpc.go:32 UnmarshalJSON
    pub fn unmarshal_json(&mut self, data: &[u8]) -> Result<(), GoError> {
        let mut raw = RawMessage::default();
        // Go `json.Unmarshal(data, &raw)`, with the v2 error texts.
        if let Err(err) = json_ext::unmarshal_root(data, &mut raw) {
            return Err(wrap_error_code(
                ErrorCode::INVALID_REQUEST,
                gostd::errors::from_value(err),
            ));
        }
        if raw.id.is_some() && raw.method.0.is_empty() {
            self.kind = crate::jsonrpc::MessageKind::RESPONSE;
            self.msg = Msg::Response(ResponseMessage {
                id: raw.id,
                // Go stores the json.Value in `any`: never a nil `any`, even
                // when the member is missing.
                result: Some(AnyValue::new(raw.result)),
                error: raw.error,
                ..ResponseMessage::default()
            });
            return Ok(());
        }

        let mut params = None;
        if !raw.params.0.is_empty() {
            params = Some(AnyValue::new(raw.params));
        }

        if raw.id.is_none() {
            self.kind = crate::jsonrpc::MessageKind::NOTIFICATION;
        } else {
            self.kind = crate::jsonrpc::MessageKind::REQUEST;
        }

        self.msg = Msg::Request(RequestMessage {
            id: raw.id,
            method: raw.method,
            params,
            ..RequestMessage::default()
        });

        Ok(())
    }
}

impl Custom<Json> for Message {
    const NAME: &'static str = "lsproto.Message";

    // Go: jsonrpc.go:76 MarshalJSON
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let msg = match &self.msg {
            Msg::Nil => {
                enc.push_str("null");
                return Ok(());
            }
            Msg::Request(msg) => Ref::new(msg),
            Msg::Response(msg) => Ref::new(msg),
        };
        // PERF: Go v2 writes the output of MarshalJSON with WriteValue, which
        // reads all of the text again. The text is already as WriteValue
        // writes it. It can only have an error when two names of a map became
        // equal, because U+FFFD is in the place of their invalid bytes.
        let start = enc.len();
        json_shape::write(msg, enc)?;
        if has_replaced_text(&enc[start..]) {
            enc.truncate(start);
            let text = json_marshal_dyn(msg, &[])?;
            write_value(enc, &crate::scanner_util::go_string_bytes(&text))?;
        }
        Ok(())
    }

    // Go v2 calls UnmarshalJSON with the raw value.
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = dec.read_value()?;
        self.unmarshal_json(data)
            .map_err(|e| JsonError { message: e.error() })
    }
}
goport_cell::shape_custom!(Json, text_only Message);

// Go: jsonrpc.go:34 the anonymous `raw` struct of Message.UnmarshalJSON.
#[derive(Default)]
struct RawMessage {
    jsonrpc: crate::jsonrpc::JSONRPCVersion,
    method: Method,
    id: Option<crate::jsonrpc::ID>,
    params: JsonValue,
    // We don't have a method in the response, so we have no idea what to decode.
    // Store the raw text and let the caller decode it.
    result: JsonValue,
    error: Option<crate::jsonrpc::ResponseError>,
}

json_struct!(struct RawMessage { jsonrpc: "jsonrpc" plain, method: "method" plain, id: "id" plain, params: "params" plain, result: "result" plain, error: "error" plain, });

// Go: jsonrpc.go:80 RequestMessage
#[derive(Debug, Default)]
pub struct RequestMessage {
    pub jsonrpc: crate::jsonrpc::JSONRPCVersion,
    pub id: Option<crate::jsonrpc::ID>,
    pub method: Method,
    pub params: Option<AnyValue>,
}

impl RequestMessage {
    // Go: jsonrpc.go:91 Message
    // PORT: Go wraps the pointer; Rust moves the request into the message.
    pub fn message(self) -> Message {
        let mut kind = crate::jsonrpc::MessageKind::REQUEST;
        if self.id.is_none() {
            kind = crate::jsonrpc::MessageKind::NOTIFICATION;
        }
        Message {
            kind,
            msg: Msg::Request(self),
        }
    }

    // Go: jsonrpc.go:102 UnmarshalJSON
    pub fn unmarshal_json(&mut self, data: &[u8]) -> Result<(), GoError> {
        let mut raw = RawRequestMessage::default();
        // Go `json.Unmarshal(data, &raw)`, with the v2 error texts.
        if let Err(err) = json_ext::unmarshal_root(data, &mut raw) {
            return Err(wrap_error_code(
                ErrorCode::INVALID_REQUEST,
                gostd::errors::from_value(err),
            ));
        }

        self.id = raw.id;
        self.method = raw.method;
        if !raw.params.0.is_empty() {
            self.params = Some(AnyValue::new(raw.params));
        }

        Ok(())
    }
}

impl Custom<Json> for RequestMessage {
    const NAME: &'static str = "lsproto.RequestMessage";

    // Go v2 default struct arshaler (no MarshalJSON method).
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        json_shape::write_object(
            enc,
            &[
                ("jsonrpc", 0, Ref::new(&self.jsonrpc)),
                ("id", OMIT_ZERO, Ref::new(&self.id)),
                ("method", 0, Ref::new(&self.method)),
                ("params", OMIT_ZERO, Ref::new(&self.params)),
            ],
        )
    }

    // Go v2 calls UnmarshalJSON with the raw value.
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = dec.read_value()?;
        self.unmarshal_json(data)
            .map_err(|e| unmarshal_json_method_error(data, Self::NAME, e.error()))
    }
}
goport_cell::shape_custom!(Json, text_only RequestMessage);

// Go: jsonrpc.go:103 the anonymous `raw` struct of RequestMessage.UnmarshalJSON.
#[derive(Default)]
struct RawRequestMessage {
    jsonrpc: crate::jsonrpc::JSONRPCVersion,
    id: Option<crate::jsonrpc::ID>,
    method: Method,
    params: JsonValue,
}

json_struct!(struct RawRequestMessage { jsonrpc: "jsonrpc" plain, id: "id" plain, method: "method" plain, params: "params" plain, });

// Go: jsonrpc.go:118 ResponseMessage
// PORT: `id` has no omitzero in Go, so a nil id writes `null`.
#[derive(Debug, Default)]
pub struct ResponseMessage {
    pub jsonrpc: crate::jsonrpc::JSONRPCVersion,
    pub id: Option<crate::jsonrpc::ID>,
    pub result: Option<AnyValue>,
    pub error: Option<crate::jsonrpc::ResponseError>,
}

impl ResponseMessage {
    // Go: jsonrpc.go:132 Message
    // PORT: Go wraps the pointer; Rust moves the response into the message.
    pub fn message(self) -> Message {
        Message {
            kind: crate::jsonrpc::MessageKind::RESPONSE,
            msg: Msg::Response(self),
        }
    }
}

// Go v2 default struct arshaler.
json_struct!("lsproto" ResponseMessage {
    jsonrpc: "jsonrpc" plain,
    id: "id" plain,
    result: "result" omitzero,
    error: "error" omitzero,
});
