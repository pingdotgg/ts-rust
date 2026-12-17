//! Go JSON v2 default arshalers that `frontend/json.rs` lacks, for the
//! language-service port (plan contract C2).
//!
//! Behavior reference: `github.com/go-json-experiment/json`
//! v0.0.0-20260601182631-00ed12fed2a6 (`arshal_default.go`,
//! `arshal_any.go`, `jsontext/encode.go`, `jsontext/state.go`,
//! `internal/jsonwire`). Go reflects over types; here `json_shape` reads the
//! table of a type. This file has the number, string and `any` arshalers that
//! it calls, the error texts and the raw values.
//!
//! Unmarshal errors are Go v2 `SemanticError` texts (see `SemanticError`).
//! The JSON pointer is added by `unmarshal_root`; an error that reaches the
//! caller through `json.rs` `json_unmarshal` has no pointer.
//!
//! PORT: integer arshalers do not port the stringified form that v2 uses
//! for integer map keys (no LSP type has integer keys).

use crate::frontend::json_shape::{self, Custom, Json, Shape};
use crate::frontend::prelude::*;

use goport_cell::shape::{Mut, Ref};
use std::borrow::Cow;

/// Go `any` holding a value that the LSP layer can marshal
/// (`RequestMessage.Params`, `ResponseMessage.Result`).
/// Read it with `downcast_ref::<T>()`. Inbound LSP params and results are a
/// raw `JsonValue`; `lsproto::unmarshal_params` and `unmarshal_result`
/// decode them.
pub type AnyValue = goport_cell::shape::Owned<Json>;
/// A type that an `AnyValue` can hold.
pub type AnyType = goport_cell::shape::OwnedType<Json>;

// Go: arshal_default.go:1847 makeInterfaceArshaler for a Go `any` field held
// as `Option<AnyValue>`. A nil `any` gets a fresh `LspAny`; an existing
// `LspAny` decodes in place.
impl Custom<Json> for AnyValue {
    const NAME: &'static str = "interface {}";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        json_shape::write(self.as_ref(), enc)
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        match self.downcast_mut::<LspAny>() {
            Some(v) => v.unmarshal_json_from(dec),
            None => unported!("json.Unmarshal into a non-nil any of a typed value"),
        }
    }
}
goport_cell::shape_custom!(Json, AnyValue);

/// Go `any` decoded from JSON (LSPAny): nil, `bool`, `float64`, `string`,
/// `[]any` and `map[string]any`.
/// PORT: `Object` keeps insertion order; Go map order is random.
#[derive(Default, PartialEq)]
pub enum LspAny {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<LspAny>),
    Object(IndexMap<String, LspAny>),
}

// By hand: a derived `clone` is inline, so each crate has its own copy.
impl Clone for LspAny {
    fn clone(&self) -> Self {
        match self {
            LspAny::Null => LspAny::Null,
            LspAny::Bool(v) => LspAny::Bool(*v),
            LspAny::Number(v) => LspAny::Number(*v),
            LspAny::String(v) => LspAny::String(v.clone()),
            LspAny::Array(v) => LspAny::Array(v.clone()),
            LspAny::Object(v) => LspAny::Object(v.clone()),
        }
    }
}

// By hand: a build with `-Zfmt-debug=shallow` cuts a derive to the variant
// name, and the language server logs this text.
impl std::fmt::Debug for LspAny {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LspAny::Null => f.write_str("Null"),
            LspAny::Bool(v) => f.debug_tuple("Bool").field(v).finish(),
            LspAny::Number(v) => f.debug_tuple("Number").field(v).finish(),
            LspAny::String(v) => f.debug_tuple("String").field(v).finish(),
            LspAny::Array(v) => f.debug_tuple("Array").field(v).finish(),
            LspAny::Object(v) => f.debug_tuple("Object").field(v).finish(),
        }
    }
}

/// Go `json.Value` (`jsontext.Value`): raw JSON bytes.
/// PORT: Go nil and empty are both an empty `Vec`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JsonValue(pub Vec<u8>);

impl AsRef<[u8]> for JsonValue {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

// Go jsontext `Kind.normalize`.
fn normalize_kind(c: u8) -> u8 {
    match c {
        b'-' | b'0'..=b'9' => b'0',
        _ => c,
    }
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

fn skip_ws(data: &[u8], mut p: usize) -> usize {
    while p < data.len() && is_ws(data[p]) {
        p += 1;
    }
    p
}

/// Go `newUnmarshalErrorAfter(dec, t, nil)`: a default arshaler error for a
/// JSON value of kind `k` ("json: cannot unmarshal JSON string into Go
/// uint32").
#[must_use]
pub fn unmarshal_kind_error(k: u8, go_type: impl Into<GoType>) -> JsonError {
    SemanticError::after(k, go_type.into(), "").into_json_error()
}

// Go `newUnmarshalErrorAfterWithValue(dec, t, err)`: Go keeps the value of a
// string or a number, and the text shows it when it is shorter than 100 bytes.
pub(crate) fn unmarshal_value_error(
    val: &[u8],
    go_type: &'static str,
    detail: &'static str,
) -> JsonError {
    let k = val.first().map_or(0, |&c| normalize_kind(c));
    let mut err = SemanticError::after(k, GoType::Name(go_type), detail);
    if k == b'"' || k == b'0' {
        err.json_value = val.to_vec();
    }
    err.into_json_error()
}

// ---------------------------------------------------------------------------
// Go v2 unmarshal errors
// ---------------------------------------------------------------------------

/// Where the decoder stands when an unmarshal error is made. It gives the Go
/// `where` argument of `appendStackPointer` (the JSON pointer) and the byte
/// offset of the error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ErrorPos {
    /// Before the value (Go `newUnmarshalErrorBefore`, where = +1).
    Before,
    /// Just after the value, or after the name of an object member (Go
    /// `newUnmarshalErrorAfter`, where = -1).
    #[default]
    After,
    /// Just after the closing token of an object or array that was read token
    /// by token (where = -1; the offset is that of the closing token).
    AfterEnd,
    /// Inside a value that the method read in part (Go `where` = 0 in
    /// `newSemanticErrorWithPosition`): the pointer names the last member of
    /// the innermost object only while that member's value is unread. The
    /// offset is the start of the last token or value read (Go
    /// `PreviousTokenOrValue`), which the method sets in `byte_offset`.
    Ambiguous,
}

/// Go `GoType` of a `SemanticError`, whose text is `GoType.String()`.
#[derive(Clone, Copy, Default)]
pub enum GoType {
    #[default]
    None,
    Name(&'static str),
    Of(&'static Shape),
    /// A map with keys of the type of this name.
    Map(&'static str, &'static Shape),
}

impl From<&'static str> for GoType {
    fn from(name: &'static str) -> GoType {
        GoType::Name(name)
    }
}

impl From<&'static Shape> for GoType {
    fn from(shape: &'static Shape) -> GoType {
        GoType::Of(shape)
    }
}

impl std::fmt::Display for GoType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GoType::None => Ok(()),
            GoType::Name(name) => f.write_str(name),
            GoType::Of(shape) => f.write_str(&json_shape::go_type(shape)),
            GoType::Map(key, value) => write!(f, "map[{key}]{}", json_shape::go_type(value)),
        }
    }
}

/// Go v2 `*json.SemanticError` of an unmarshal (errors.go:73).
#[derive(Clone, Default)]
pub struct SemanticError {
    /// `false` while this is a plain error that an `UnmarshalJSONFrom` method
    /// returned: its text is `err` alone. The caller of the method wraps it
    /// (`wrap_method_error`).
    pub wrapped: bool,
    /// Go `JSONKind` (0 when unknown).
    pub json_kind: u8,
    /// Go `JSONValue`: the raw string or number that failed, or empty.
    pub json_value: Vec<u8>,
    pub go_type: GoType,
    /// Go `JSONPointer`. `None` until `unmarshal_root` finds it.
    pub pointer: Option<String>,
    /// The input and the offset of the decoder, for an error that knows its
    /// place: the text finds the pointer there.
    pub input: Option<(Vec<u8>, usize)>,
    /// Go `ByteOffset`. The text shows it only when the pointer is empty.
    pub byte_offset: usize,
    pub pos: ErrorPos,
    /// The text of Go `Err` (empty for nil).
    pub err: Cow<'static, str>,
}

impl SemanticError {
    // Go `newUnmarshalErrorAfter` for a default arshaler.
    fn after(json_kind: u8, go_type: GoType, err: impl Into<Cow<'static, str>>) -> SemanticError {
        SemanticError {
            wrapped: true,
            json_kind,
            go_type,
            err: err.into(),
            ..SemanticError::default()
        }
    }

    /// A plain error that an `UnmarshalJSONFrom` method returns (Go
    /// `fmt.Errorf` in the method). `pos` is where the method left the
    /// decoder.
    #[must_use]
    pub fn method(pos: ErrorPos, err: impl Into<Cow<'static, str>>) -> JsonError {
        SemanticError {
            pos,
            err: err.into(),
            ..SemanticError::default()
        }
        .into_json_error()
    }

    #[must_use]
    pub fn into_json_error(self) -> JsonError {
        JsonError::Semantic(Box::new(self))
    }

    /// The `SemanticError` in `err`. Other errors (syntax errors, texts) give
    /// `None`.
    #[must_use]
    pub fn of(err: &JsonError) -> Option<SemanticError> {
        match err {
            JsonError::Semantic(err) => Some((**err).clone()),
            _ => None,
        }
    }

    /// Go `JSONPointer`, or `None` when `unmarshal_root` must find it.
    #[must_use]
    pub fn known_pointer(&self) -> Option<String> {
        let found = |(input, end): &(Vec<u8>, usize)| error_pointer(input, *end, self.pos);
        self.pointer
            .clone()
            .or_else(|| self.input.as_ref().map(found))
    }
}

// Go: errors.go:356 (*SemanticError).Error
// PORT: Go picks "cannot" or "unable to" at random once per process; the
// port always writes "cannot".
impl std::fmt::Display for SemanticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.wrapped {
            return f.write_str(&self.err);
        }
        let mut sb = String::from("json: cannot unmarshal");
        match self.json_kind {
            b'n' => sb.push_str(" JSON null"),
            b'f' | b't' => sb.push_str(" JSON boolean"),
            b'"' => sb.push_str(" JSON string"),
            b'0' => sb.push_str(" JSON number"),
            b'{' | b'}' => sb.push_str(" JSON object"),
            b'[' | b']' => sb.push_str(" JSON array"),
            _ => {}
        }
        let json_value = String::from_utf8_lossy(&self.json_value);
        if !json_value.is_empty() && json_value.len() < 100 {
            sb.push(' ');
            sb.push_str(&json_value);
        }
        let go_type = self.go_type.to_string();
        if !go_type.is_empty() {
            sb.push_str(" into Go ");
            // Go prints only the kind of a type whose name is longer than 100
            // bytes (the lsproto telemetry union).
            if go_type.len() > 100 {
                sb.push_str(go_kind_of_type_name(&go_type));
            } else {
                sb.push_str(&go_type);
            }
        }
        match self.known_pointer().as_deref() {
            Some(ptr) if !ptr.is_empty() => {
                sb.push_str(" within ");
                // PORT: the pointer is Go's bytes (`json::unquote_pointer_name`).
                sb.push_str(&crate::gostd::strconv::quote_bytes(
                    truncate_pointer(ptr, 100).as_bytes(),
                ));
            }
            _ if self.byte_offset > 0 => {
                sb.push_str(" after offset ");
                sb.push_str(&self.byte_offset.to_string());
            }
            _ => {}
        }
        if !self.err.is_empty() {
            sb.push_str(": ");
            sb.push_str(&self.err);
        }
        f.write_str(&sb)
    }
}

/// Go `reflect.Kind.String()` of the type that `go_type_name` names.
// PORT: the port keeps only the type name. A named type with a long name is
// an lsproto union, a struct.
fn go_kind_of_type_name(name: &str) -> &'static str {
    match name.as_bytes() {
        [b'm', b'a', b'p', b'[', ..] => "map",
        [b'[', b']', ..] => "slice",
        [b'[', ..] => "array",
        [b'*', ..] => "ptr",
        _ => "struct",
    }
}

// Go: internal/jsonwire/wire.go:165 TruncatePointer
pub(crate) fn truncate_pointer(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut i = n / 2;
    let mut j = s.len() - n / 2;

    // Avoid truncating a name if there are multiple names present.
    if let Some(k) = s.as_bytes()[..i].iter().rposition(|&c| c == b'/')
        && k > 0
    {
        i = k;
    }
    if let Some(k) = s.as_bytes()[j..].iter().position(|&c| c == b'/') {
        j += k + 1;
    }

    // Avoid truncation in the middle of a UTF-8 rune.
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    while j < s.len() && !s.is_char_boundary(j) {
        j += 1;
    }

    // Determine the right middle fragment to use.
    let mid = &s[i..j];
    let mut middle = match mid.matches('/').count() {
        0 => "…",
        1 => "…/…",
        _ => "…/…/…",
    };
    if mid.starts_with('/') && middle != "…" {
        middle = middle.strip_prefix('…').unwrap_or(middle);
    }
    if mid.ends_with('/') && middle != "…" {
        middle = middle.strip_suffix('…').unwrap_or(middle);
    }
    format!("{}{middle}{}", &s[..i], &s[j..])
}

/// Go `newUnmarshalErrorAfter(dec, t, err)` and `collapseSemanticErrors`
/// for the error `err` of a v1 `UnmarshalJSON` method of the Go type
/// `go_type`, which got the raw value `val`: a plain error gets the JSON kind
/// and the Go type; a `SemanticError` that the method returned stays as it
/// is, and `unmarshal_root` gives it the pointer.
#[must_use]
pub fn unmarshal_json_method_error(
    val: &[u8],
    go_type: &'static str,
    err: &crate::gostd::GoError,
) -> JsonError {
    let value = err.value().and_then(|value| value.downcast_ref());
    if let Some(err @ JsonError::Semantic(_)) = value {
        return err.clone();
    }
    let k = val.first().map_or(0, |&c| normalize_kind(c));
    SemanticError::after(k, GoType::Name(go_type), err.error()).into_json_error()
}

/// Go `newSemanticErrorWithPosition` for the type of an `UnmarshalJSONFrom`
/// method (arshal_methods.go:343): a plain error from the method gets the Go
/// type of `shape`. A `SemanticError` keeps its type, and other errors pass
/// through.
///
/// PORT: Go wraps at every type that has a method. The port wraps at every
/// `json_shape::read`, so the innermost type whose method made the error
/// names it. Only method types make plain errors (`SemanticError::method`);
/// the errors of the default arshalers have their type already.
pub(super) fn wrap_method_error(mut err: JsonError, shape: &'static Shape) -> JsonError {
    if let JsonError::Semantic(s) = &mut err
        && !s.wrapped
    {
        s.wrapped = true;
        s.go_type = GoType::Of(shape);
    }
    err
}

/// Go `json.Unmarshal(data, v)` (`json.rs` `json_unmarshal`) with the Go v2
/// error text: a plain error of the method of `T` is wrapped, and a
/// `SemanticError` gets its JSON pointer in `data` (or, for the root value,
/// its byte offset).
///
/// PORT: the pointer is found again from `data` and the decoder's input
/// offset where decoding stopped (Go `InputOffset`). A method that
/// unmarshals a raw sub-value (LSP unions) uses `unmarshal_read_value`.
/// The body is `unmarshal_root_dyn`, so each `T` adds only this call.
#[inline(always)]
pub fn unmarshal_root<T: UnmarshalerFrom>(data: &[u8], v: &mut T) -> Result<(), JsonError> {
    unmarshal_root_dyn(data, Mut::new(v))
}

/// `unmarshal_root` of a value whose type is erased.
#[inline(never)]
pub fn unmarshal_root_dyn(data: &[u8], v: Mut<'_, Json>) -> Result<(), JsonError> {
    let mut dec = JsonDecoder::new(data, JsonOptions::default());
    let err = match json_shape::read(v, &mut dec) {
        Ok(()) => return dec.check_eof(),
        Err(err) => err,
    };
    let Some(mut s) = SemanticError::of(&err) else {
        return Err(err);
    };
    if !s.wrapped || s.known_pointer().is_some() {
        return Err(err);
    }
    let end = dec.input_offset();
    s.pointer = Some(stack_pointer(&stack_at(data, end), s.pos));
    s.byte_offset = match s.pos {
        // Go `cmp.Or(serr.ByteOffset, offset)`: the method set the start of
        // its last token.
        ErrorPos::Ambiguous if s.byte_offset > 0 => s.byte_offset,
        pos => error_offset(data, end, pos),
    };
    Err(s.into_json_error())
}

/// The byte offset that `unmarshal_root` gives an error at `end` of `data`
/// (the text shows it only when the pointer is empty).
#[must_use]
pub fn error_offset(data: &[u8], end: usize, pos: ErrorPos) -> usize {
    match pos {
        // Go `CountNextDelimWhitespace`: the next token.
        ErrorPos::Before => {
            let p = skip_ws(data, end);
            if p < data.len() && matches!(data[p], b',' | b':') {
                skip_ws(data, p + 1)
            } else {
                p
            }
        }
        // The text shows the offset only for the root value itself.
        ErrorPos::After | ErrorPos::Ambiguous => skip_ws(data, 0),
        ErrorPos::AfterEnd => end.saturating_sub(1),
    }
}

/// The JSON pointer that `unmarshal_root` gives an error at `end` of `data`.
/// PORT: not in Go; Go keeps the decoder state. The lsproto union decoder
/// finds the pointer of an error in a member that it read earlier.
#[must_use]
pub fn error_pointer(data: &[u8], end: usize, pos: ErrorPos) -> String {
    stack_pointer(&stack_at(data, end), pos)
}

/// Go `json.Unmarshal(data, v)` inside an `UnmarshalJSONFrom` method, where
/// `data` is the value that the method read from its decoder (the LSP
/// unions). An error keeps the JSON pointer inside `data` (Go does not add
/// the pointer of `data` to it). An error at `data` itself has the empty
/// pointer, which the caller's arshaler fills in with the pointer of the
/// value the method read: here the error is given `ErrorPos::After` and no
/// pointer, so `unmarshal_root` finds that value.
pub fn unmarshal_read_value(data: &[u8], v: Mut<'_, Json>) -> Result<(), JsonError> {
    let err = match unmarshal_root_dyn(data, v) {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    match SemanticError::of(&err) {
        Some(mut s) if s.known_pointer().as_deref() == Some("") => {
            s.pointer = None;
            s.input = None;
            s.pos = ErrorPos::After;
            s.byte_offset = 0;
            Err(s.into_json_error())
        }
        _ => Err(err),
    }
}

/// Go v2 `json.Unmarshal(data, &v)` for a type `T` with a v1 `UnmarshalJSON`
/// method (arshal_methods.go:282); `unmarshal_json` is the method. The raw
/// value is read first, so a syntax error comes back as it is. An error of
/// the method is wrapped in a `SemanticError` for the JSON kind of the value
/// and the Go type `go_type` (`T`), and stays in the error chain.
///
/// Used for `lsproto.Message` (lsp server.go:146 `json.Unmarshal(data, req)`).
///
/// PORT: Go collapses a `SemanticError` that the method returns into the
/// outer one; no port method returns one.
pub fn unmarshal_json_method(
    data: &[u8],
    go_type: &'static str,
    unmarshal_json: impl FnOnce(&[u8]) -> Result<(), crate::gostd::GoError>,
) -> Result<(), crate::gostd::GoError> {
    let mut dec = JsonDecoder::new(data, JsonOptions::default());
    let val = dec.read_value().map_err(crate::gostd::errors::from_value)?;
    if let Err(err) = unmarshal_json(val) {
        let s = SemanticError {
            pointer: Some(String::new()),
            byte_offset: skip_ws(data, 0),
            ..SemanticError::after(
                val.first().map_or(0, |&c| normalize_kind(c)),
                GoType::Name(go_type),
                err.error(),
            )
        };
        return Err(crate::gostd::errors::errorf(s.to_string(), vec![err]));
    }
    dec.check_eof().map_err(crate::gostd::errors::from_value)
}

// One open object or array of the Go decoder state (jsontext `stateEntry`,
// with the last object name read in it).
struct StackEntry {
    is_object: bool,
    // Names and values read so far.
    len: usize,
    name: String,
}

// The open objects and arrays below the top level after the tokens in
// `data[..end]`.
fn stack_at(data: &[u8], end: usize) -> Vec<StackEntry> {
    let mut stack: Vec<StackEntry> = Vec::new();
    let mut i = 0;
    while i < end {
        let c = data[i];
        match c {
            b'{' | b'[' => {
                if let Some(e) = stack.last_mut() {
                    e.len += 1;
                }
                stack.push(StackEntry {
                    is_object: c == b'{',
                    len: 0,
                    name: String::new(),
                });
                i += 1;
            }
            b'}' | b']' => {
                stack.pop();
                i += 1;
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < data.len() && data[i] != b'"' {
                    i += if data[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(data.len());
                if let Some(e) = stack.last_mut() {
                    if e.is_object && e.len.is_multiple_of(2) {
                        e.name = crate::frontend::json::unquote_pointer_name(&data[start..i]);
                    }
                    e.len += 1;
                }
            }
            b',' | b':' => i += 1,
            c if is_ws(c) => i += 1,
            _ => {
                // A number or a literal.
                if let Some(e) = stack.last_mut() {
                    e.len += 1;
                }
                while i < data.len()
                    && !is_ws(data[i])
                    && !matches!(data[i], b',' | b':' | b'}' | b']')
                {
                    i += 1;
                }
            }
        }
    }
    stack
}

// Go: jsontext/state.go:180 appendStackPointer, with where = +1 for
// `Before`, 0 for `Ambiguous` and -1 otherwise.
fn stack_pointer(stack: &[StackEntry], pos: ErrorPos) -> String {
    let before = pos == ErrorPos::Before;
    let ambiguous = pos == ErrorPos::Ambiguous;
    let mut b = String::new();
    for (i, e) in stack.iter().enumerate() {
        // By default point to the previous array element.
        let mut index = e.len.wrapping_sub(1);
        if i == stack.len() - 1 {
            // Go `needObjectValue`: an object whose last member has no value yet.
            let need_object_value = e.is_object && !e.len.is_multiple_of(2);
            if (!before && !ambiguous && e.len == 0)
                || (ambiguous && !need_object_value)
                || (before && e.is_object && e.len.is_multiple_of(2))
            {
                return b;
            }
            if before && !e.is_object {
                // Point to the next array element.
                index = e.len;
            }
        }
        b.push('/');
        if e.is_object {
            // Per RFC 6901, section 3, escape '~' and '/' characters.
            for c in e.name.chars() {
                match c {
                    '~' => b.push_str("~0"),
                    '/' => b.push_str("~1"),
                    c => b.push(c),
                }
            }
        } else {
            b.push_str(&index.to_string());
        }
    }
    b
}

// Go: jsonwire/decode.go:593 ParseUint
// ParseUint parses b as a decimal unsigned integer according to
// a strict subset of the JSON number grammar, returning the value if valid.
// It returns (0, false) if there is a syntax error and
// returns (math.MaxUint64, false) if there is an overflow.
fn parse_uint(b: &[u8]) -> (u64, bool) {
    const UNSAFE_WIDTH: usize = 20; // len(fmt.Sprint(uint64(math.MaxUint64)))
    let mut v: u64 = 0;
    let mut n = 0;
    while b.len() > n && b[n].is_ascii_digit() {
        v = v.wrapping_mul(10).wrapping_add(u64::from(b[n] - b'0'));
        n += 1;
    }
    if n == 0 || b.len() != n || (b[0] == b'0' && b != b"0") {
        return (0, false);
    }
    if n >= UNSAFE_WIDTH && (b[0] != b'1' || v < 10_000_000_000_000_000_000 || n > UNSAFE_WIDTH) {
        return (u64::MAX, false);
    }
    (v, true)
}

// Go: arshal_default.go:492 makeIntArshaler (unmarshal)
// Returns the value to store. `null` stores 0. A JSON string is an error
// (not stringified), and so is a number with a fraction or exponent.
pub(super) fn unmarshal_int(
    dec: &mut JsonDecoder<'_>,
    bits: u32,
    go_type: &'static str,
) -> Result<i64, JsonError> {
    let val = dec.read_value()?;
    let k = val.first().map_or(0, |&c| normalize_kind(c));
    match k {
        b'n' => Ok(0),
        b'0' => {
            let neg = val[0] == b'-';
            let neg_offset = usize::from(neg);
            let (n, ok) = parse_uint(&val[neg_offset..]);
            let max_int = 1u64 << (bits - 1);
            let mut overflow = (neg && n > max_int) || (!neg && n > max_int - 1);
            if !ok {
                if n != u64::MAX {
                    return Err(unmarshal_value_error(val, go_type, "invalid syntax"));
                }
                overflow = true;
            }
            if overflow {
                return Err(unmarshal_value_error(val, go_type, "value out of range"));
            }
            if neg {
                Ok((n as i64).wrapping_neg())
            } else {
                Ok(n as i64)
            }
        }
        _ => Err(unmarshal_kind_error(k, go_type)),
    }
}

// Go: arshal_default.go:591 makeUintArshaler (unmarshal)
pub(super) fn unmarshal_uint(
    dec: &mut JsonDecoder<'_>,
    bits: u32,
    go_type: &'static str,
) -> Result<u64, JsonError> {
    let val = dec.read_value()?;
    let k = val.first().map_or(0, |&c| normalize_kind(c));
    match k {
        b'n' => Ok(0),
        b'0' => {
            let (n, ok) = parse_uint(val);
            // Go `uint64(1) << bits` is 0 for 64 bits, so `maxUint-1` wraps.
            let max_uint = 1u64.checked_shl(bits).unwrap_or(0);
            let mut overflow = n > max_uint.wrapping_sub(1);
            if !ok {
                if n != u64::MAX {
                    return Err(unmarshal_value_error(val, go_type, "invalid syntax"));
                }
                overflow = true;
            }
            if overflow {
                return Err(unmarshal_value_error(val, go_type, "value out of range"));
            }
            Ok(n)
        }
        _ => Err(unmarshal_kind_error(k, go_type)),
    }
}

/// Go v2 string arshaler (arshal_default.go:257) for a Go named string type
/// such as `lsproto.DocumentUri`: null sets "", a string sets the value, and
/// any other kind is an error that names `go_type`.
pub fn unmarshal_string_as(
    dec: &mut JsonDecoder<'_>,
    s: &mut String,
    go_type: &'static str,
) -> Result<(), JsonError> {
    match dec.peek_kind() {
        b'n' => {
            dec.read_token()?;
            s.clear();
            Ok(())
        }
        b'"' => {
            let JsonToken::String(text) = dec.read_token()? else {
                unreachable!("peeked a string")
            };
            *s = text;
            Ok(())
        }
        _ => {
            let val = dec.read_value()?;
            let k = val.first().map_or(0, |&c| normalize_kind(c));
            Err(unmarshal_kind_error(k, go_type))
        }
    }
}

/// Go v2 bool arshaler.
pub(super) fn unmarshal_bool(dec: &mut JsonDecoder<'_>, v: &mut bool) -> Result<(), JsonError> {
    match dec.peek_kind() {
        b'n' | b't' | b'f' => {
            *v = dec.read_token()? == JsonToken::True;
            Ok(())
        }
        // Go reads one token; it skips the rest of the value only with
        // legacy semantics.
        k => {
            dec.read_token()?;
            Err(unmarshal_kind_error(k, "bool"))
        }
    }
}

/// Go v2 float64 arshaler. An out-of-range number sets ±Inf and is an error,
/// like Go `strconv.ParseFloat`.
pub(super) fn unmarshal_float(dec: &mut JsonDecoder<'_>, f: &mut f64) -> Result<(), JsonError> {
    match dec.peek_kind() {
        b'n' => {
            dec.read_token()?;
            *f = 0.0;
            Ok(())
        }
        b'0' => {
            let JsonToken::Number(raw) = dec.read_token()? else {
                unreachable!("peeked a number")
            };
            let v =
                crate::jsnum::parse_float(&raw).ok_or_else(|| JsonError::new("invalid number"))?;
            *f = v;
            if v.is_infinite() {
                return Err(unmarshal_value_error(
                    raw.as_bytes(),
                    "float64",
                    "value out of range",
                ));
            }
            Ok(())
        }
        _ => {
            // Go reads the value with `ReadValue`, so its syntax error
            // comes first.
            let val = dec.read_value()?;
            Err(unmarshal_kind_error(normalize_kind(val[0]), "float64"))
        }
    }
}

// Go: jsonwire/encode.go:213 AppendFloat (bits == 64)
/// Appends a finite `src` as ECMA-262 writes it, but -0 as `-0`.
pub fn append_float(dst: &mut String, src: f64) {
    if src == 0.0 && src.is_sign_negative() {
        dst.push('-');
    }
    dst.push_str(&crate::jsnum::Number(src).to_string());
}

/// Go `%v` of a float that JSON has no form for.
pub fn non_finite_text(v: f64) -> Option<&'static str> {
    match v {
        f64::INFINITY => Some("+Inf"),
        f64::NEG_INFINITY => Some("-Inf"),
        _ => v.is_nan().then_some("NaN"),
    }
}

// ---------------------------------------------------------------------------
// Numbers
// ---------------------------------------------------------------------------

// Go: arshal_default.go:470 makeIntArshaler (marshal)
pub fn append_int(enc: &mut String, v: i64) {
    if v < 0 {
        enc.push('-');
    }
    append_uint(enc, v.unsigned_abs());
}

// Go: arshal_default.go:569 makeUintArshaler (marshal)
pub fn append_uint(enc: &mut String, v: u64) {
    // PERF: `to_string` allocates.
    if v > 9 {
        append_uint(enc, v / 10);
    }
    enc.push(char::from(b'0' + (v % 10) as u8));
}

// Go: arshal_default.go:659 makeFloatArshaler (marshal)
// NaN and infinities are an error ("nonfinite" format is not used).
pub(super) fn marshal_float(enc: &mut String, fv: f64) -> Result<(), JsonError> {
    if let Some(v) = non_finite_text(fv) {
        return Err(JsonError::new(format!(
            "cannot marshal from Go float64: unsupported value: {v}"
        )));
    }
    append_float(enc, fv);
    Ok(())
}

// ---------------------------------------------------------------------------
// Pointers, slices, arrays
// ---------------------------------------------------------------------------

// Go: arshal_default.go:1612 makeArrayArshaler (marshal)
// Go: arshal_default.go:1640 makeArrayArshaler (unmarshal): null sets the
// zero array; the JSON array must have exactly 2 elements.
impl Custom<Json> for [u32; 2] {
    const NAME: &'static str = "[2]uint32";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        self.to_vec().marshal_json_to(enc)
    }

    fn is_zero(&self) -> bool {
        *self == [0, 0]
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let tok = dec.read_token()?;
        match tok {
            JsonToken::Null => {
                *self = [0, 0];
                Ok(())
            }
            JsonToken::BeginArray => {
                let n = self.len();
                let mut i = 0;
                let mut err: Option<&str> = None;
                while dec.peek_kind() != b']' {
                    if i >= n {
                        dec.skip_value()?;
                        err = Some("too many array elements");
                        continue;
                    }
                    self[i] = 0;
                    json_unmarshal_decode(dec, &mut self[i])?;
                    i += 1;
                }
                while i < n {
                    self[i] = 0;
                    err = Some("too few array elements");
                    i += 1;
                }
                dec.read_token()?;
                if let Some(err) = err {
                    // Go `newUnmarshalErrorAfter` after the closing `]`.
                    let s = SemanticError {
                        pos: ErrorPos::AfterEnd,
                        ..SemanticError::after(b']', "[2]uint32".into(), err)
                    };
                    return Err(s.into_json_error());
                }
                Ok(())
            }
            // Go `newUnmarshalErrorAfterWithSkipping` skips the rest of the
            // value only with legacy semantics.
            _ => Err(unmarshal_kind_error(tok.kind(), "[2]uint32")),
        }
    }
}
goport_cell::shape_custom!(Json, [u32; 2]);

// ---------------------------------------------------------------------------
// any (LspAny)
// ---------------------------------------------------------------------------

// Go: arshal_any.go:32 marshalValueAny
// PORT: objects write in insertion order (Go map order is random).
// Go: arshal_default.go:1847 makeInterfaceArshaler (unmarshal, `any`)
// `null` sets nil. A nil `any` decodes a fresh value (`unmarshalValueAny`,
// or the typed arshalers when duplicate names are allowed). A non-nil `any`
// decodes into a copy of its dynamic value.
// PORT: `IndexMap<String, V>` decodes with the `packagejson.rs` impl
// (OrderedMap rules), so merging into an existing object with
// `AllowDuplicateNames` replaces values instead of merging them.
impl Custom<Json> for LspAny {
    const NAME: &'static str = "interface {}";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        match self {
            LspAny::Null => {
                enc.push_str("null");
                Ok(())
            }
            LspAny::Bool(v) => v.marshal_json_to(enc),
            LspAny::String(v) => v.marshal_json_to(enc),
            LspAny::Number(v) => v.marshal_json_to(enc),
            LspAny::Object(v) => v.marshal_json_to(enc),
            LspAny::Array(v) => v.marshal_json_to(enc),
        }
    }

    fn is_zero(&self) -> bool {
        matches!(self, LspAny::Null)
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        if dec.peek_kind() == b'n' {
            dec.read_token()?;
            *self = LspAny::Null;
            return Ok(());
        }
        if matches!(self, LspAny::Null) {
            if !dec.options.allow_duplicate_names {
                *self = unmarshal_value_any(dec)?;
                return Ok(());
            }
            *self = match dec.peek_kind() {
                b'f' | b't' => LspAny::Bool(false),
                b'"' => LspAny::String(String::new()),
                b'0' => LspAny::Number(0.0),
                b'{' => LspAny::Object(IndexMap::new()),
                b'[' => LspAny::Array(Vec::new()),
                _ => {
                    // An invalid kind: ReadValue reports the error.
                    dec.read_value()?;
                    return Ok(());
                }
            };
        }
        match self {
            LspAny::Null => unreachable!("null was replaced above"),
            LspAny::Bool(v) => v.unmarshal_json_from(dec),
            LspAny::String(v) => v.unmarshal_json_from(dec),
            LspAny::Number(v) => v.unmarshal_json_from(dec),
            LspAny::Object(v) => v.unmarshal_json_from(dec),
            LspAny::Array(v) => v.unmarshal_json_from(dec),
        }
    }
}
goport_cell::shape_custom!(Json, LspAny);

// Go: arshal_any.go:64 unmarshalValueAny
// PORT: Go also returns the partial value with an error; callers here stop
// on the first error, so only the error is returned.
pub fn unmarshal_value_any(dec: &mut JsonDecoder<'_>) -> Result<LspAny, JsonError> {
    match dec.peek_kind() {
        b'{' => unmarshal_object_any(dec).map(LspAny::Object),
        b'[' => unmarshal_array_any(dec).map(LspAny::Array),
        // Go reads any other value with `ReadValue`, which fails at a `}` or
        // `]` with its own error. For the other kinds `read_token` is the
        // same read.
        b'}' | b']' => {
            dec.read_value()?;
            unreachable!("a value cannot start with '}}' or ']'")
        }
        _ => match dec.read_token()? {
            JsonToken::Null => Ok(LspAny::Null),
            JsonToken::False => Ok(LspAny::Bool(false)),
            JsonToken::True => Ok(LspAny::Bool(true)),
            JsonToken::String(s) => Ok(LspAny::String(s)),
            JsonToken::Number(raw) => {
                let fv = crate::jsnum::parse_float(&raw)
                    .ok_or_else(|| JsonError::new("invalid number"))?;
                if fv.is_infinite() {
                    return Err(unmarshal_value_error(
                        raw.as_bytes(),
                        "float64",
                        "value out of range",
                    ));
                }
                Ok(LspAny::Number(fv))
            }
            tok => panic!("BUG: invalid kind: {}", char::from(tok.kind())),
        },
    }
}

// Go: arshal_any.go:177 unmarshalObjectAny
fn unmarshal_object_any(dec: &mut JsonDecoder<'_>) -> Result<IndexMap<String, LspAny>, JsonError> {
    let tok = dec.read_token()?;
    if tok != JsonToken::BeginObject {
        panic!("BUG: invalid kind: {}", char::from(tok.kind()));
    }
    let mut obj = IndexMap::new();
    // A Go map guarantees that each entry has a unique key.
    // The only possibility of duplicates is due to invalid UTF-8.
    if !dec.options.allow_invalid_utf8 {
        dec.disable_namespace();
    }
    while dec.peek_kind() != b'}' {
        let JsonToken::String(name) = dec.read_token()? else {
            unreachable!("object member names are strings")
        };

        // Manually check for duplicate names.
        if obj.contains_key(&name) {
            return Err(dec.duplicate_name_error());
        }

        let val = unmarshal_value_any(dec)?;
        obj.insert(name, val);
    }
    dec.read_token()?;
    Ok(obj)
}

// Go: arshal_any.go:266 unmarshalArrayAny
fn unmarshal_array_any(dec: &mut JsonDecoder<'_>) -> Result<Vec<LspAny>, JsonError> {
    let tok = dec.read_token()?;
    if tok != JsonToken::BeginArray {
        panic!("BUG: invalid kind: {}", char::from(tok.kind()));
    }
    let mut arr = Vec::new();
    while dec.peek_kind() != b']' {
        let val = unmarshal_value_any(dec)?;
        arr.push(val);
    }
    dec.read_token()?;
    Ok(arr)
}

// ---------------------------------------------------------------------------
// json.Value
// ---------------------------------------------------------------------------

// Go: jsontext/value.go:238 Value.MarshalJSON, then the encoder writes the
// value with `WriteValue` (compact, canonical strings).
// Go: jsontext/value.go:248 Value.UnmarshalJSON: a copy of the raw input,
// `null` included.
impl Custom<Json> for JsonValue {
    const NAME: &'static str = "jsontext.Value";

    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        // NOTE: This matches the behavior of v1 json.RawMessage.MarshalJSON.
        if self.0.is_empty() {
            enc.push_str("null");
            return Ok(());
        }
        write_value(enc, &self.0)
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let val = dec.read_value()?;
        self.0.clear();
        self.0.extend_from_slice(val);
        Ok(())
    }
}
goport_cell::shape_custom!(Json, JsonValue);

// ---------------------------------------------------------------------------
// Encoder whitespace (compact and multiline)
// ---------------------------------------------------------------------------

// Go jsontext encoder state for `WriteToken` / `reformatValue`: one entry
// per open object or array (is object, number of names and values).
struct TokenWriter<'i> {
    stack: Vec<(bool, usize)>,
    top_len: usize,
    // Some((prefix, indent)) when `Multiline` is set.
    multiline: Option<(&'i str, &'i str)>,
}

impl TokenWriter<'_> {
    fn last(&self) -> (bool, usize) {
        self.stack.last().copied().unwrap_or((false, self.top_len))
    }

    fn increment(&mut self) {
        match self.stack.last_mut() {
            Some(e) => e.1 += 1,
            None => self.top_len += 1,
        }
    }

    // Go: jsontext/state.go:372 NeedIndent
    fn need_indent(&self, next: u8) -> usize {
        let will_end = next == b'}' || next == b']';
        let depth = self.stack.len() + 1;
        let (is_object, len) = self.last();
        let need_object_value = is_object && len % 2 == 1;
        let need_implicit_comma = !need_object_value && len > 0 && !will_end;
        if depth == 1 {
            0 // top-level values are never indented
        } else if len == 0 && will_end {
            0 // an empty object or array is never indented
        } else if len == 0 || need_implicit_comma {
            depth
        } else if will_end {
            depth - 1
        } else {
            0
        }
    }

    // Go: jsontext/encode.go:346 WriteToken with MayAppendDelim
    // (state.go:389), appendWhitespace (encode.go:634) and AppendIndent
    // (encode.go:652).
    fn write_token(&mut self, out: &mut String, tok: &JsonToken) -> Result<(), JsonError> {
        let k = tok.kind();
        let will_end = k == b'}' || k == b']';
        let (is_object, len) = self.last();
        let need_colon = is_object && len % 2 == 1;
        let need_comma = !need_colon && len > 0 && !will_end && !self.stack.is_empty();
        if need_colon {
            out.push(':');
        } else if need_comma {
            out.push(',');
        }
        if let Some((prefix, indent)) = self.multiline {
            if need_colon {
                // SpaceAfterColon is implied by Multiline.
                out.push(' ');
            } else {
                let n = self.need_indent(k);
                if n > 0 {
                    out.push('\n');
                    out.push_str(prefix);
                    for _ in 1..n {
                        out.push_str(indent);
                    }
                }
            }
        }
        match tok {
            JsonToken::Null => out.push_str("null"),
            JsonToken::False => out.push_str("false"),
            JsonToken::True => out.push_str("true"),
            JsonToken::String(s) => append_json_quote(out, s),
            JsonToken::Number(raw) => out.push_str(raw),
            JsonToken::BeginObject => out.push('{'),
            JsonToken::EndObject => out.push('}'),
            JsonToken::BeginArray => out.push('['),
            JsonToken::EndArray => out.push(']'),
        }
        match tok {
            JsonToken::BeginObject | JsonToken::BeginArray => {
                self.increment();
                self.stack.push((k == b'{', 0));
            }
            JsonToken::EndObject | JsonToken::EndArray => {
                self.stack.pop();
            }
            _ => self.increment(),
        }
        Ok(())
    }

    // Reads one complete value from `dec` and writes it.
    fn write_value_from(
        &mut self,
        out: &mut String,
        dec: &mut JsonDecoder<'_>,
    ) -> Result<(), JsonError> {
        let depth = self.stack.len();
        loop {
            let tok = dec.read_token()?;
            self.write_token(out, &tok)?;
            if self.stack.len() == depth {
                return Ok(());
            }
        }
    }
}

// Go: jsontext/encode.go:526 WriteValue (compact output)
// Writes one raw JSON value: whitespace is removed, names must be unique,
// strings are re-quoted in canonical form (invalid UTF-8 becomes U+FFFD, as
// `internal/json.Marshal` sets AllowInvalidUTF8), numbers are copied
// verbatim, and only whitespace may follow the value.
pub fn write_value(enc: &mut String, raw: &[u8]) -> Result<(), JsonError> {
    let mut dec = JsonDecoder::new(
        raw,
        JsonOptions {
            allow_duplicate_names: false,
            allow_invalid_utf8: true,
            port_form: false,
        },
    );
    let mut w = TokenWriter {
        stack: Vec::new(),
        top_len: 0,
        multiline: None,
    };
    w.write_value_from(enc, &mut dec)?;
    dec.check_eof()
}

// Go: jsonwire/wire.go:62 QuoteRune
// QuoteRune quotes the first rune in the input.
pub fn quote_rune(b: &[u8]) -> String {
    // Go utf8.DecodeRune: (RuneError, 0) for empty input, (RuneError, 1)
    // for an invalid or truncated sequence.
    let Some(&first) = b.first() else {
        return crate::gostd::strconv::quote_rune('\u{FFFD}');
    };
    let n = match first {
        0x00..=0x7F => 1,
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 0,
    };
    let r = b
        .get(..n)
        .and_then(|s| std::str::from_utf8(s).ok())
        .and_then(|s| s.chars().next());
    match r {
        Some(r) => crate::gostd::strconv::quote_rune(r),
        None => format!("'\\x{first:x}'"),
    }
}

// Go: internal/json/json.go:40 MarshalIndent with
// jsontext.WithIndentPrefix(prefix) and jsontext.WithIndent(indent):
// multiline output, a space after each colon, no space after commas, no
// newline inside an empty object or array, no trailing newline.
#[inline(always)]
pub fn marshal_indent<T: MarshalerTo>(
    value: &T,
    prefix: &str,
    indent: &str,
) -> Result<String, JsonError> {
    marshal_indent_dyn(Ref::new(value), prefix, indent)
}

/// `marshal_indent` of a value whose type is erased.
#[inline(never)]
pub fn marshal_indent_dyn(
    value: Ref<'_, Json>,
    prefix: &str,
    indent: &str,
) -> Result<String, JsonError> {
    if prefix.is_empty() && indent.is_empty() {
        // WithIndentPrefix and WithIndent imply multiline output, so skip them.
        return json_marshal_dyn(value, &[]);
    }
    // Go: jsontext/options.go:265 WithIndentPrefix, :232 WithIndent.
    let s = prefix.trim_matches(|c| c == ' ' || c == '\t');
    if !s.is_empty() {
        panic!(
            "json: invalid character {} in indent prefix",
            quote_rune(s.as_bytes())
        );
    }
    let s = indent.trim_matches(|c| c == ' ' || c == '\t');
    if !s.is_empty() {
        panic!(
            "json: invalid character {} in indent",
            quote_rune(s.as_bytes())
        );
    }
    let compact = json_marshal_dyn(value, &[])?;
    let mut dec = JsonDecoder::new(
        compact.as_bytes(),
        JsonOptions {
            allow_duplicate_names: false,
            allow_invalid_utf8: true,
            port_form: false,
        },
    );
    let mut w = TokenWriter {
        stack: Vec::new(),
        top_len: 0,
        multiline: Some((prefix, indent)),
    };
    let mut out = String::with_capacity(compact.len() * 2);
    w.write_value_from(&mut out, &mut dec)?;
    dec.check_eof()?;
    Ok(out)
}

#[cfg(test)]
mod unmarshal_error_tests {
    use super::*;

    fn err_text<T: UnmarshalerFrom + Default>(data: &str) -> String {
        let mut v = T::default();
        unmarshal_root(data.as_bytes(), &mut v)
            .expect_err("want an error")
            .to_string()
    }

    // Expected texts come from Go JSON v2 `json.Unmarshal`
    // (go-json-experiment v0.0.0-20260601182631-00ed12fed2a6). Go writes
    // "cannot" or "unable to"; the port writes "cannot".
    #[test]
    fn unmarshal_root_errors_match_go() {
        assert_eq!(
            err_text::<Vec<u32>>(r#"[1,"x"]"#),
            r#"json: cannot unmarshal JSON string into Go uint32 within "/1""#
        );
        assert_eq!(
            err_text::<Vec<u32>>(" {}"),
            "json: cannot unmarshal JSON object into Go []uint32 after offset 1"
        );
        assert_eq!(
            err_text::<[u32; 2]>("[1]"),
            "json: cannot unmarshal JSON array into Go [2]uint32 after offset 2: too few array elements"
        );
        assert_eq!(
            err_text::<LspAny>(r#"{"a":[1,1e999]}"#),
            r#"json: cannot unmarshal JSON number 1e999 into Go float64 within "/a/1": value out of range"#
        );
        assert_eq!(
            err_text::<FxHashMap<String, Vec<u32>>>(r#"{"a/b":[0,-1]}"#),
            r#"json: cannot unmarshal JSON number -1 into Go uint32 within "/a~1b/1": invalid syntax"#
        );
    }

    // The pointer holds Go's bytes of the names (a real U+FDD0 is one
    // char), and `%q` quotes them. Text from Go N (encoding/json/v2 of Go
    // 1.27.1, followups25 round b tools-b/gojsonptr).
    #[test]
    fn pointer_names_are_quoted_from_go_bytes() {
        assert_eq!(
            err_text::<FxHashMap<String, Vec<u32>>>("{\"\u{fdd0}\u{fdd0}\":[0,-1]}"),
            r#"json: cannot unmarshal JSON number -1 into Go uint32 within "/\ufdd0\ufdd0/1": invalid syntax"#
        );
    }
}
