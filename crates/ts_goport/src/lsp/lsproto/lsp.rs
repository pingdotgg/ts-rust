//! Port of internal/lsp/lsproto/lsp.go.
//!
//! PORT: `DocumentUri`, `URI` and `Method` are Go string types. The JSON form
//! of `Method` is the v2 string arshaler; the two URI types have a method
//! that normalizes a URI as it is read (`unmarshal_uri`).
//! `IndexMap<DocumentUri, V>` (Go `map[DocumentUri]V`) gets the v2 map
//! arshaler through `JsonMapKey`. The
//! `err*` functions, the asserts and the union helpers of Go `lsp.go` are in
//! goport_util (`json_union`, `json_shape`), with the engine that reads and
//! writes all types.

use crate::lsp::lsproto::prelude::*;

use crate::frontend::bundled::is_bundled;
use crate::frontend::json::append_json_quote;
use crate::frontend::json_ext::{GoType, SemanticError};
use crate::frontend::json_map::JsonMapKey;
use crate::frontend::json_shape::write_object;
use std::marker::PhantomData;

// Go: lsp.go:17 DocumentUri
#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DocumentUri(pub String);

// By hand: a build with `-Zfmt-debug=shallow` cuts a derive to `DocumentUri`, and the
// language server logs this text.
impl std::fmt::Debug for DocumentUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("DocumentUri").field(&self.0).finish()
    }
}

// Go: lsp.go:30 unmarshalURI (ts#64396, ts#65646)
/// The normalized text of the URI `value` that a JSON string holds.
/// PORT: Go also reads the JSON string. The error is the one that the caller
/// of Go `UnmarshalJSONFrom` makes for the type `go_type`.
fn unmarshal_uri(go_type: &'static str, value: String) -> Result<String, JsonError> {
    let invalid = |suffix: &str| {
        SemanticError {
            wrapped: true,
            go_type: GoType::Name(go_type),
            err: format!("invalid URI {}{suffix}", gostd::strconv::quote(&value)).into(),
            ..SemanticError::default()
        }
        .into_json_error()
    };
    let mut parsed = gostd::url::parse(&value).map_err(|_| invalid(""))?;
    // Match vscode-uri's compatibility behavior, which is used by
    // vscode-languageclient: schemeless values use the file scheme, and file
    // URI paths are resolved against the root.
    if parsed.scheme.is_empty() {
        parsed.scheme = "file".to_string();
    }
    if parsed.scheme != "file" {
        return Ok(value);
    }
    parsed.omit_host = false;
    if !parsed.opaque.is_empty() {
        parsed.path = gostd::url::path_unescape(&parsed.opaque).map_err(|_| invalid(""))?;
        parsed.opaque.clear();
    }
    if !parsed.path.starts_with('/') {
        parsed.path.insert(0, '/');
    }
    if parsed.host.is_empty() && parsed.path.starts_with("//") {
        return Err(invalid(": path cannot start with // without an authority"));
    }
    Ok(parsed.string())
}

impl DocumentUri {
    // Go: lsp.go:69 Path (ts#64159: N's FileName; FileName at :77 is the
    // same text with file intent)
    // ts#64159: a bundled or file URI gives a rooted, normalized path
    // (`RootedPathFromAbsolute`; a relative path panics), so "/a/../b.ts"
    // is "/b.ts" and a trailing separator goes.
    // PORT: Go also validates the dynamic name with
    // `RootedPathFromNormalized`; the encoding above never gives one that
    // fails it.
    pub fn file_name(&self) -> String {
        let uri = self.0.as_str();
        if is_bundled(uri) {
            return rooted_path_from_absolute(uri);
        }
        if uri.starts_with("file://") {
            let parsed = match gostd::url::parse(uri) {
                Ok(parsed) => parsed,
                Err(_) => crate::core::go_panic(format!("invalid file URI: {uri}")),
            };
            if !parsed.host.is_empty() {
                return rooted_path_from_absolute(&format!("//{}{}", parsed.host, parsed.path));
            }
            return rooted_path_from_absolute(&fix_windows_uri_path(&parsed.path));
        }

        // Leave all other URIs escaped so we can round-trip them.

        let Some((scheme, path)) = uri.split_once(':') else {
            crate::core::go_panic(format!("invalid URI: {uri}"));
        };

        // ts#64544: a query or fragment is encoded with the last segment.
        let (mut path, suffix) = match path.find(['?', '#']) {
            Some(suffix_start) => (&path[..suffix_start], &path[suffix_start..]),
            None => (path, ""),
        };

        let mut authority = "ts-nul-authority";
        let mut has_authority = false;
        let mut has_path = true;
        if let Some(rest) = path.strip_prefix("//") {
            has_authority = true;
            match rest.split_once('/') {
                Some((a, p)) => {
                    authority = a;
                    path = p;
                }
                None => {
                    authority = rest;
                    path = "";
                    has_path = false;
                }
            }
        }

        let encoded_authority = if !has_authority {
            authority.to_string()
        } else if authority == "ts-nul-authority" {
            tspath::force_encode_dynamic_uri_path_segment(authority, false)
        } else {
            tspath::encode_dynamic_uri_path(authority)
        };
        let encoded_path = if has_path {
            tspath::encode_dynamic_uri_path_with_suffix(path, suffix)
        } else {
            tspath::encode_dynamic_uri_no_path(suffix)
        };

        format!(
            "{}{scheme}/{encoded_authority}/{encoded_path}",
            tspath::DYNAMIC_URI_FILE_NAME_PREFIX
        )
    }

    // Go: lsp.go:52 Path (at 673a5f17d713; ts#64159 renames it PathKey,
    // lsp.go:81)
    // ts#64544: an encoded dynamic file name keeps its case, and its bare
    // root ends with "/" (Go `canonicalDynamicFileName`, removed by ts#64159;
    // `tspath::to_path` gives the same key).
    pub fn path(&self, use_case_sensitive_file_names: bool) -> tspath::Path {
        let file_name = self.file_name();
        tspath::to_path(&file_name, "", use_case_sensitive_file_names)
    }
}

// Go: lsp.go:85 DynamicFileNameToDocumentUri (ts#64544)
#[must_use]
pub fn dynamic_file_name_to_document_uri(file_name: &str) -> DocumentUri {
    match dynamic_file_name_to_document_uri_worker(file_name, false) {
        Some(uri) => uri,
        None => crate::core::go_panic(format!("invalid file name: {file_name}")),
    }
}

// Go: lsp.go:93 TryDynamicFileNameToDocumentUri (ts#64544)
// `None` is Go's `ok == false`: the name is not a valid dynamic file name.
#[must_use]
pub fn try_dynamic_file_name_to_document_uri(file_name: &str) -> Option<DocumentUri> {
    dynamic_file_name_to_document_uri_worker(file_name, true)
}

// Go: lsp.go:97 dynamicFileNameToDocumentUri (ts#64544)
// It decodes the encoded names (`^/~ts-uri~/...`) and takes the literal
// names (`^/<scheme>/...`) as they are.
fn dynamic_file_name_to_document_uri_worker(file_name: &str, strict: bool) -> Option<DocumentUri> {
    let encoded = tspath::is_encoded_dynamic_file_name(file_name);
    let start = if encoded {
        tspath::DYNAMIC_URI_FILE_NAME_PREFIX.len()
    } else {
        2
    };
    let (scheme, rest) = file_name[start..].split_once('/')?;
    if strict && scheme.is_empty() {
        return None;
    }
    let (authority, uri_path) = rest.split_once('/')?;
    let has_authority = authority != "ts-nul-authority";
    let authority: Cow<'_, str> = if !encoded {
        Cow::Borrowed(authority)
    } else if strict {
        Cow::Owned(tspath::try_decode_dynamic_uri_path_segment(authority)?)
    } else {
        Cow::Owned(tspath::decode_dynamic_uri_path_segment(authority))
    };
    if encoded
        && has_authority
        && let Some(suffix) = tspath::decode_dynamic_uri_no_path(uri_path)
    {
        return Some(DocumentUri(format!("{scheme}://{authority}{suffix}")));
    }
    let uri_path: Cow<'_, str> = if !encoded {
        Cow::Borrowed(uri_path)
    } else if strict {
        Cow::Owned(tspath::try_decode_dynamic_uri_path(uri_path)?)
    } else {
        Cow::Owned(tspath::decode_dynamic_uri_path(uri_path))
    };
    if !has_authority {
        return Some(DocumentUri(format!("{scheme}:{uri_path}")));
    }
    Some(DocumentUri(format!("{scheme}://{authority}/{uri_path}")))
}

// Go: tspath/rooted_path.go:48 RootedPathFromAbsolute (ts#64159)
// The rooted, normalized form of an absolute path; a relative path, or a
// URL path with a query or fragment, is a Go panic.
// PORT: the port keeps string paths (bump D plan section 3, behavior only),
// and the Rust tspath (program lane) has no typed path helpers, so the
// server files share this copy.
pub fn rooted_path_from_absolute(path: &str) -> String {
    match try_rooted_path_from_absolute(path) {
        Some(path) => path,
        None => crate::core::go_panic("path must be absolute".to_string()),
    }
}

// Go: tspath/rooted_path.go:58 TryRootedPathFromAbsolute (ts#64159)
pub fn try_rooted_path_from_absolute(path: &str) -> Option<String> {
    if has_rooted_url_suffix(path) || !tspath::path_is_absolute(path) {
        return None;
    }
    let mut normalized = tspath::get_normalized_absolute_path(path, "");
    // Go: tspath/rooted_path.go:65 ensureRootedPathRootSeparator
    if tspath::get_root_length(&normalized) == normalized.len()
        && !tspath::has_trailing_directory_separator(&normalized)
    {
        normalized.push('/');
    }
    Some(normalized)
}

// Go: tspath/rooted_path.go:106 hasRootedURLSuffix (ts#64159)
fn has_rooted_url_suffix(path: &str) -> bool {
    // Go: tspath/rooted_path.go:114 hasURLRoot
    if !(tspath::get_encoded_root_length(path) < 0 && path.contains("://")) {
        return false;
    }
    let after_scheme = path.split_once("://").map_or("", |(_, rest)| rest);
    after_scheme.contains(['?', '#'])
}

// Go: lsp.go:144 fixWindowsURIPath
pub fn fix_windows_uri_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix('/') {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && tspath::is_volume_character(bytes[0]) && bytes[1] == b':' {
            return rest.to_string();
        }
    }
    path.to_string()
}

// Go: lsp.go:153 HasTextDocumentURI
pub trait HasTextDocumentURI {
    fn text_document_uri(&self) -> DocumentUri;
}

// Go: lsp.go:157 HasTextDocumentPosition
pub trait HasTextDocumentPosition: HasTextDocumentURI {
    fn text_document_position(&self) -> Position;
}

// Go: lsp.go:162 HasLocations
pub trait HasLocations {
    fn get_locations(&self) -> Option<&Vec<Location>>;
}

// Go: lsp.go:166 HasLocation
pub trait HasLocation {
    fn get_location(&self) -> Location;
}

// Go: lsp.go:220 URI
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct URI(pub String);

// Go: lsp.go:172 Method
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Method(pub Cow<'static, str>);

// Go `%s` / `%v` of a string type prints the string.
impl std::fmt::Display for DocumentUri {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for URI {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

// Go v2 string arshaler.
goport_cell::shape_newtype!(Json, Method, "lsproto.Method");

/// The JSON form of the types `DocumentUri` and `URI`.
macro_rules! uri_type {
    ($ty:ident, $name:literal) => {
        impl Custom<Json> for $ty {
            const NAME: &'static str = $name;

            fn write(&self, enc: &mut String) -> Result<(), JsonError> {
                append_json_quote(enc, &self.0);
                Ok(())
            }

            // Go: lsp.go:21 and :224 UnmarshalJSONFrom (ts#64396)
            fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
                let mut value = String::new();
                json_unmarshal_decode(dec, &mut value)?;
                self.0 = unmarshal_uri($name, value)?;
                Ok(())
            }

            fn is_zero(&self) -> bool {
                self.0.is_empty()
            }
        }
        goport_cell::shape_custom!(Json, $ty);
    };
}
uri_type!(DocumentUri, "lsproto.DocumentUri");
uri_type!(URI, "lsproto.URI");

/// The JSON form of a generated type: `json_type!(Name: Rules { .. })` with its
/// `Rules` (`json_union`: `Message`, `Literal` or `Union`),
/// the JSON name and the flags of each field (`json_shape`). A type that is
/// not `Copy` also gets a `Clone` that reads the shape, so that it has no
/// code of its own.
macro_rules! json_type {
    (copy $ty:ident : $rules:ident $(($($rule:tt)*))? { $($field:ident : $name:literal $flags:expr),* $(,)? }) => {
        goport_cell::shape_struct!(Json, $ty, stringify!($ty), json_type!(@rules $rules $(($($rule)*))?), {
            $($field: ($name $flags)),*
        });
    };
    ($ty:ident : $rules:ident $(($($rule:tt)*))? { $($fields:tt)* }) => {
        json_type!(copy $ty: $rules $(($($rule)*))? { $($fields)* });
        impl Clone for $ty {
            #[inline(always)]
            fn clone(&self) -> Self {
                goport_cell::shape::clone_shaped::<Json, _>(self)
            }
        }
    };
    (@rules Plain($package:literal)) => { &$crate::frontend::json_shape::Plain($package) };
    (@rules Message) => { &$crate::frontend::json_union::Message };
    (@rules Literal($text:literal)) => { &$crate::frontend::json_union::Literal($text) };
    (@rules Union($union:expr)) => { &$union };
}
pub(super) use json_type;

// Go `map[DocumentUri]V` is `IndexMap<DocumentUri, V>`.
impl JsonMapKey for DocumentUri {
    const NAME: &'static str = "lsproto.DocumentUri";
    const MAP_NAME: &'static str = "map[lsproto.DocumentUri]";

    fn text(&self) -> &str {
        &self.0
    }

    fn from_text(text: String) -> Self {
        DocumentUri(text)
    }

    fn read_name(name: String) -> Result<String, JsonError> {
        unmarshal_uri(<Self as JsonMapKey>::NAME, name)
    }
}

/// `Registration`: the options are read and written with the type that the
/// method has.
impl Custom<Json> for Registration {
    const NAME: &'static str = "lsproto.Registration";

    // Go: (s *Registration) MarshalJSONTo
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let Some(register_options) = &self.register_options else {
            crate::core::go_panic("RegisterOptions must be set".to_string());
        };
        let View::Struct(options) = Ref::new(register_options).view() else {
            unreachable!("RegisterOptions is a struct");
        };
        let mut set = options
            .fields()
            .enumerate()
            .filter_map(|(i, (_, v))| match v.view() {
                View::Option(Some(v)) => Some((REGISTRATION_METHODS[i], v)),
                _ => None,
            });
        let (Some((method, options)), None) = (set.next(), set.next()) else {
            crate::core::go_panic(
                "exactly one element of RegisterOptions should be set".to_string(),
            );
        };
        write_object(
            enc,
            &[
                ("id", 0, Ref::new(&self.id)),
                ("method", 0, Ref::new(&method.to_string())),
                ("registerOptions", 0, options),
            ],
        )
    }

    // Go: (s *Registration) UnmarshalJSONFrom
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        *self = Registration::default();
        let k = dec.peek_kind();
        if k != b'{' {
            return Err(err_not_object(k));
        }
        dec.read_token()?;

        let mut missing = vec!["id", "method"];
        let mut method = String::new();
        let mut raw_options: &[u8] = &[];
        while dec.peek_kind() != b'}' {
            match dec.read_value()? {
                b"\"id\"" => {
                    missing.retain(|m| *m != "id");
                    json_unmarshal_decode(dec, &mut self.id)?;
                }
                b"\"method\"" => {
                    missing.retain(|m| *m != "method");
                    json_unmarshal_decode(dec, &mut method)?;
                }
                b"\"registerOptions\"" => raw_options = dec.read_value()?,
                _ => dec.skip_value()?,
            }
        }
        dec.read_token()?;
        if !missing.is_empty() {
            return Err(err_missing(&missing));
        }
        if raw_options.is_empty() {
            return Err(JsonError::new(format!(
                "missing registerOptions for method: {method}"
            )));
        }
        let register_options = self.register_options.insert(RegisterOptions::default());
        let Some(i) = REGISTRATION_METHODS.iter().position(|m| *m == method) else {
            return Err(JsonError::new(format!(
                "unknown registration method: {method}"
            )));
        };
        let ViewMut::Struct(mut options) = Mut::new(register_options).view() else {
            unreachable!("RegisterOptions is a struct");
        };
        let mut field = options.field(i);
        let ViewMut::Option(option) = field.reborrow().view() else {
            unreachable!("each field of RegisterOptions is an Option");
        };
        let result = json_unmarshal_dyn(raw_options, option.get_or_default(), &[]);
        if result.is_err() {
            field.reset();
        }
        result
    }
}
goport_cell::shape_custom!(Json, Registration);

// Inspired by https://www.youtube.com/watch?v=dab3I-HcTVk

// Go: lsp.go:275 RequestInfo
// PORT: Go `_ [0]Params` / `_ [0]Resp` are `PhantomData`. Go builds the
// value with a struct literal; `new` is the const constructor the
// generated `*_INFO` consts use.
pub struct RequestInfo<P, R> {
    _params: PhantomData<fn() -> P>,
    _resp: PhantomData<fn() -> R>,
    pub method: &'static Method,
}

impl<P, R> RequestInfo<P, R> {
    pub const fn new(method: &'static Method) -> RequestInfo<P, R> {
        RequestInfo {
            _params: PhantomData,
            _resp: PhantomData,
            method,
        }
    }
}

impl<P, R: UnmarshalerFrom + Default> RequestInfo<P, R> {
    // Go: lsp.go:281 UnmarshalResult
    // PORT: Go type assertion on `any`. `None` is a nil `any`. `%T` in the
    // error prints the type name.
    pub fn unmarshal_result(&self, result: Option<AnyValue>) -> Result<R, GoError> {
        let mut r = R::default();
        unmarshal_result_dyn(result, Mut::new(&mut r))?;
        Ok(r)
    }
}

fn unmarshal_result_dyn(result: Option<AnyValue>, r: Mut<'_, Json>) -> Result<(), GoError> {
    let Some(result) = result else {
        return Err(gostd::errors::new("expected json.Value, got <nil>"));
    };
    let Some(raw) = result.downcast_ref::<JsonValue>() else {
        return Err(gostd::errors::new(format!(
            "expected json.Value, got {result:?}"
        )));
    };
    unmarshal_root_dyn(&raw.0, r).map_err(gostd::errors::from_value)
}

impl<P: MarshalerTo + Send + 'static, R> RequestInfo<P, R> {
    // Go: lsp.go:294 NewRequestMessage
    pub fn new_request_message(&self, id: Option<crate::jsonrpc::ID>, params: P) -> RequestMessage {
        RequestMessage {
            id,
            method: self.method.clone(),
            params: Some(AnyValue::new(params)),
            ..RequestMessage::default()
        }
    }
}

// Go: lsp.go:302 NotificationInfo
pub struct NotificationInfo<P> {
    _params: PhantomData<fn() -> P>,
    pub method: &'static Method,
}

impl<P> NotificationInfo<P> {
    pub const fn new(method: &'static Method) -> NotificationInfo<P> {
        NotificationInfo {
            _params: PhantomData,
            method,
        }
    }
}

impl<P: MarshalerTo + Send + 'static> NotificationInfo<P> {
    // Go: lsp.go:307 NewNotificationMessage
    pub fn new_notification_message(&self, params: P) -> RequestMessage {
        RequestMessage {
            method: self.method.clone(),
            params: Some(AnyValue::new(params)),
            ..RequestMessage::default()
        }
    }
}

// Go: lsp.go:353 Null
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Null;

impl Custom<Json> for Null {
    const NAME: &'static str = "lsproto.Null";

    // Go: lsp.go:366 (Null) MarshalJSONTo
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        enc.push_str("null");
        Ok(())
    }

    // Go: lsp.go:355 (Null) UnmarshalJSONFrom
    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        let data = dec.read_value()?;
        if data != b"null" {
            return Err(SemanticError::method(
                ErrorPos::After,
                format!("expected null, got {}", String::from_utf8_lossy(data)),
            ));
        }
        Ok(())
    }

    // Go reflect: an empty struct is always zero.
    fn is_zero(&self) -> bool {
        true
    }
}
goport_cell::shape_custom!(Json, Null);

// Go: lsp.go:322 UnmarshalParams
// UnmarshalParams decodes the params of an inbound request or notification
// message into the requested type. Inbound messages store their params as a
// raw [json.Value] (see [Message.UnmarshalJSON]); decoding is deferred to the
// point of dispatch so that param types for methods the server never handles
// are not forced into the binary.
//
// A [NoParams] method must be given no params; every other method must be given
// params as an object or array. A violation returns [ErrorCodeInvalidParams].
// PORT: Go `T` is a pointer type (or `NoParams`); a successful decode never
// gives a nil pointer, so the port returns the value. `%T` in the error prints
// the type name.
pub fn unmarshal_params<T: UnmarshalerFrom + Default + 'static>(
    req: &RequestMessage,
) -> Result<T, GoError> {
    let mut params = T::default();
    unmarshal_params_dyn(req, Mut::new(&mut params), is_type::<T, NoParams>())?;
    Ok(params)
}

/// Whether `A` is `B`.
pub fn is_type<A: 'static, B: 'static>() -> bool {
    std::any::TypeId::of::<A>() == std::any::TypeId::of::<B>()
}

/// `unmarshal_params` of params whose type is erased. `no_params`: the type
/// is `NoParams`.
pub fn unmarshal_params_dyn(
    req: &RequestMessage,
    params: Mut<'_, Json>,
    no_params: bool,
) -> Result<(), GoError> {
    let mut raw: &[u8] = &[];
    if let Some(p) = &req.params {
        let Some(v) = p.downcast_ref::<JsonValue>() else {
            return Err(super::jsonrpc::wrap_error_code(
                ErrorCode::INVALID_PARAMS,
                gostd::errors::new(format!("unexpected params type {p:?}")),
            ));
        };
        raw = &v.0;
    }

    // params is the zero value of T; this asserts on its type, i.e. whether the
    // method was declared with NoParams.
    if no_params {
        if !raw.is_empty() {
            return Err(super::jsonrpc::wrap_error_code(
                ErrorCode::INVALID_PARAMS,
                gostd::errors::new(format!(
                    "expected no params, got {}",
                    String::from_utf8_lossy(raw)
                )),
            ));
        }
        return Ok(());
    }

    // The base protocol defines params as `array | object`; reject anything else
    // (absent, null, or a scalar).
    // PORT: Go `raw.Kind()` is the first byte after JSON whitespace.
    let kind = raw
        .iter()
        .copied()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
    if kind != Some(b'{') && kind != Some(b'[') {
        return Err(super::jsonrpc::wrap_error_code(
            ErrorCode::INVALID_PARAMS,
            gostd::errors::new("params must be an object or array"),
        ));
    }
    if let Err(err) = unmarshal_root_dyn(raw, params) {
        return Err(super::jsonrpc::wrap_error_code(
            ErrorCode::INVALID_PARAMS,
            gostd::errors::from_value(err),
        ));
    }
    Ok(())
}

// Go: lsp.go:370 NoParams
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoParams;

// Go v2 default struct arshaler for `struct{}`.
json_type!(copy NoParams: Plain("lsproto.") {});

// Go: lsp.go:374 clientCapabilitiesKey
static CLIENT_CAPABILITIES_KEY: gostd::context::ContextKey<Arc<ResolvedClientCapabilities>> =
    gostd::context::ContextKey::new("clientCapabilitiesKey");

// Go: lsp.go:376 WithClientCapabilities
// PORT: Go stores the `*ResolvedClientCapabilities` pointer; the context
// holds an `Arc` to it.
pub fn with_client_capabilities(ctx: &Context, caps: Arc<ResolvedClientCapabilities>) -> Context {
    gostd::context::with_value(ctx, &CLIENT_CAPABILITIES_KEY, caps)
}

// Go: lsp.go:380 GetClientCapabilities
pub fn get_client_capabilities(ctx: &Context) -> Arc<ResolvedClientCapabilities> {
    if let Some(caps) = ctx.value(&CLIENT_CAPABILITIES_KEY) {
        return (*caps).clone();
    }
    Arc::new(ResolvedClientCapabilities::default())
}

// Go: lsp.go:389 PreferredMarkupKind
// PreferredMarkupKind returns the first (most preferred) markup kind from the given formats,
// or MarkupKindPlainText if the slice is empty.
pub fn preferred_markup_kind(formats: &[MarkupKind]) -> MarkupKind {
    if !formats.is_empty() {
        return formats[0].clone();
    }
    MarkupKind::PLAIN_TEXT
}

impl CodeActionKind {
    // Go: lsp.go:397 (CodeActionKind).Contains
    // Contains reports whether other is this code action kind or one of its children.
    #[must_use]
    pub fn contains(&self, other: &CodeActionKind) -> bool {
        *self == *other
            || *self == CodeActionKind::EMPTY
            || other
                .0
                .strip_prefix(self.0.as_ref())
                .is_some_and(|rest| rest.starts_with('.'))
    }
}

// Go: lsp.go:403
impl CodeActionKind {
    // Go: CodeActionKindSourceFixAll + ".ts"
    pub const SOURCE_FIX_ALL_TS: CodeActionKind = CodeActionKind(Cow::Borrowed("source.fixAll.ts"));
    // Go: CodeActionKindSourceOrganizeImports + ".ts"
    pub const SOURCE_ORGANIZE_IMPORTS_TS: CodeActionKind =
        CodeActionKind(Cow::Borrowed("source.organizeImports.ts"));
    // Go: CodeActionKindSource + ".removeUnusedImports.ts"
    pub const SOURCE_REMOVE_UNUSED_IMPORTS_TS: CodeActionKind =
        CodeActionKind(Cow::Borrowed("source.removeUnusedImports.ts"));
    // Go: CodeActionKindSource + ".sortImports.ts"
    pub const SOURCE_SORT_IMPORTS_TS: CodeActionKind =
        CodeActionKind(Cow::Borrowed("source.sortImports.ts"));
}

#[cfg(test)]
mod unmarshal_error_tests {
    use super::*;

    /// The error of `unmarshal_params::<T>` for a request whose raw params
    /// are `data`.
    fn params_err_text<T: UnmarshalerFrom + Default + std::fmt::Debug + 'static>(
        data: &str,
    ) -> String {
        let req = RequestMessage {
            params: Some(AnyValue::new(JsonValue(data.as_bytes().to_vec()))),
            ..RequestMessage::default()
        };
        unmarshal_params::<T>(&req)
            .expect_err("want an error")
            .error()
    }

    // Expected texts come from Go at the pin (tsgo-oracle-52168999f3dc; the
    // probe is in continuation-r97-goport/upstream/bumpA2/evidence/
    // lsp-invalid-params-N.txt). Since tsgo#4471 Go decodes params at
    // dispatch; the text is the old inner JSON error after "InvalidParams: ".
    // Go writes "cannot" or "unable to".
    #[test]
    fn params_errors_match_go() {
        assert_eq!(
            params_err_text::<HoverParams>(r#"{"textDocument":{"uri":"file:///a.ts"}}"#),
            "InvalidParams: json: cannot unmarshal into Go lsproto.HoverParams after offset 38: missing required properties: position"
        );
        assert_eq!(
            params_err_text::<SignatureHelpParams>(
                r#"{"textDocument":{"uri":"file:///a.ts"},"position":{"line":0,"character":0},"context":5}"#
            ),
            r#"InvalidParams: json: cannot unmarshal into Go lsproto.SignatureHelpContext within "/context": expected object start, but encountered number"#
        );
        assert_eq!(
            params_err_text::<HoverParams>(
                r#"{"textDocument":{"uri":5},"position":{"line":0,"character":0}}"#
            ),
            r#"InvalidParams: json: cannot unmarshal JSON number into Go string within "/textDocument/uri""#
        );
        assert_eq!(
            params_err_text::<HoverParams>(
                r#"{"textDocument":{"uri":"file:///a.ts"},"position":{"line":"x","character":0}}"#
            ),
            r#"InvalidParams: json: cannot unmarshal JSON string into Go uint32 within "/position/line""#
        );
        assert_eq!(
            params_err_text::<HoverParams>("null"),
            "InvalidParams: params must be an object or array"
        );
        assert_eq!(
            params_err_text::<HoverParams>("5"),
            "InvalidParams: params must be an object or array"
        );
        assert_eq!(
            params_err_text::<NoParams>("{}"),
            "InvalidParams: expected no params, got {}"
        );
    }

    // A Go `map[string]V` field whose value is not an object (`go_map`).
    // Expected texts come from Go at 3e9236361fa9: a probe test in package lsproto
    // that calls `(&RequestMessage{Params: ...}).UnmarshalParams[T]()`.
    #[test]
    fn map_field_kind_errors_match_go() {
        let within = |kind: &str, go_type: &str, pointer: &str| {
            format!(
                r#"InvalidParams: json: cannot unmarshal JSON {kind} into Go {go_type} within "{pointer}""#
            )
        };
        let string_map = "map[string]string";
        for (data, kind) in [
            (r#"{"outputExtensions":"x"}"#, "string"),
            (r#"{"outputExtensions":5}"#, "number"),
            (r#"{"outputExtensions":true}"#, "boolean"),
            (r#"{"outputExtensions":[],"cwd":"a"}"#, "array"),
        ] {
            assert_eq!(
                params_err_text::<ContentMapperManifest>(data),
                within(kind, string_map, "/outputExtensions"),
            );
        }
        assert_eq!(
            params_err_text::<SetContentMapperContributionsParams>(
                r#"{"contributions":[{"contributorId":"a","extensions":[".x"],"inferredProjectContribution":{"manifest":{"outputExtensions":[1]}}}],"openDocuments":[]}"#
            ),
            within(
                "array",
                string_map,
                "/contributions/0/inferredProjectContribution/manifest/outputExtensions"
            ),
        );
        assert_eq!(
            params_err_text::<InferredProjectContentMapperContribution>(
                r#"{"options":[1,2],"manifest":{}}"#
            ),
            within("array", "map[string]interface {}", "/options"),
        );
        assert_eq!(
            params_err_text::<WorkspaceEdit>(r#"{"changeAnnotations":"x"}"#),
            within(
                "string",
                "map[string]*lsproto.ChangeAnnotation",
                "/changeAnnotations"
            ),
        );
        assert_eq!(
            params_err_text::<ProjectInfoTelemetryEvent>(
                r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":5}"#
            ),
            within("number", string_map, "/properties"),
        );
    }

    /// The text of `unmarshal_params::<T>` for raw params `data`: the error,
    /// or `ok ` and the marshaled value.
    fn params_result_text<
        T: UnmarshalerFrom + MarshalerTo + Default + std::fmt::Debug + 'static,
    >(
        data: &str,
    ) -> String {
        let req = RequestMessage {
            params: Some(AnyValue::new(JsonValue(data.as_bytes().to_vec()))),
            ..RequestMessage::default()
        };
        match unmarshal_params::<T>(&req) {
            Ok(v) => format!("ok {}", json_marshal(&v, &[]).expect("the value marshals")),
            Err(err) => err.error(),
        }
    }

    /// The rows of `cases` whose text differs from Go's.
    fn go_mismatches(cases: &[(&str, &str, String)], text: impl Fn(&str) -> String) -> Vec<String> {
        cases
            .iter()
            .filter_map(|(name, data, want)| {
                let got = text(data);
                (got != *want).then(|| format!("{name}: {data}\n  got  {got}\n  want {want}"))
            })
            .collect()
    }

    // A Go `map[string]*T` value may be null (Go's pointer arshaler sets a nil
    // pointer); a field error inside a `documentChanges` union element keeps
    // Go's JSON pointer. Expected texts come from Go at 3e9236361fa9: a probe
    // test in package lsproto that calls `UnmarshalParams[T]()` and
    // `json.Marshal` of the value.
    #[test]
    fn workspace_edit_map_values_match_go() {
        let invalid = |s: &str| format!("InvalidParams: {s}");
        let ok = |s: &str| format!("ok {s}");
        let workspace_edit = [
            (
                "we-null-value",
                r#"{"changeAnnotations":{"a":null}}"#,
                ok(r#"{"changeAnnotations":{"a":null}}"#),
            ),
            (
                "we-null-and-value",
                r#"{"changeAnnotations":{"a":null,"b":{"label":"x"},"a":{"label":"y"}}}"#,
                invalid(
                    r#"jsontext: duplicate object member name "a" within "/changeAnnotations""#,
                ),
            ),
            (
                "we-value-then-null",
                r#"{"changeAnnotations":{"b":{"label":"x"},"b":null}}"#,
                invalid(
                    r#"jsontext: duplicate object member name "b" within "/changeAnnotations""#,
                ),
            ),
            (
                "we-uri-keys",
                r#"{"changes":{"file://":[],"x":[],"untitled:a":[]}}"#,
                ok(r#"{"changes":{"file:///":[],"file:///x":[],"untitled:a":[]}}"#),
            ),
            (
                "we-same-uri",
                r#"{"changes":{"file:///x":[],"x":[]}}"#,
                invalid(r#"jsontext: duplicate object member name "x" within "/changes""#),
            ),
            (
                "we-bad-uri",
                r#"{"changes":{"file:////x":[]}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go lsproto.DocumentUri within "/changes/file:~1~1~1~1x": invalid URI "file:////x": path cannot start with // without an authority"#,
                ),
            ),
            (
                "we-bad-value",
                r#"{"changeAnnotations":{"a":5}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go lsproto.ChangeAnnotation within "/changeAnnotations/a": expected object start, but encountered number"#,
                ),
            ),
        ];
        let code_action = [
            (
                "ca-null-value",
                r#"{"title":"t","edit":{"changeAnnotations":{"a":null}}}"#,
                ok(r#"{"title":"t","edit":{"changeAnnotations":{"a":null}}}"#),
            ),
            (
                "ca-docchange-after",
                r#"{"title":"t","edit":{"documentChanges":[{"kind":"create","uri":5}]}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON number into Go string within "/edit/documentChanges/0/uri""#,
                ),
            ),
            (
                "ca-docchange-deferred",
                r#"{"title":"t","edit":{"documentChanges":[{"uri":5,"kind":"create"}]}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON number into Go string within "/edit/documentChanges/0""#,
                ),
            ),
        ];
        let mut bad = go_mismatches(&workspace_edit, params_result_text::<WorkspaceEdit>);
        bad.extend(go_mismatches(
            &code_action,
            params_result_text::<CodeAction>,
        ));
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    // Field errors inside a discriminated union arm (structcodec.go:235
    // unmarshalDiscriminatedArm): a field before the discriminator decodes on
    // its own (its JSON pointer starts at the field value, or the error has
    // the offset in that value), a field after it on the request decoder; a
    // missing or null field errors at the union. Expected texts come from the
    // same Go probe.
    #[test]
    fn discriminated_union_field_errors_match_go() {
        let invalid = |s: &str| format!("InvalidParams: {s}");
        let ok = |s: &str| format!("ok {s}");
        let telemetry = [
            (
                "t-missing",
                r#"{"eventName":"languageServer.projectInfo"}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct after offset 41: missing required properties: telemetryPurpose, properties, measurements"#,
                ),
            ),
            (
                "t-missing-deferred",
                r#"{"telemetryPurpose":"usage","eventName":"languageServer.projectInfo"}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct after offset 68: missing required properties: properties, measurements"#,
                ),
            ),
            (
                "t-closed-missing",
                r#"{"telemetryPurpose":"usage","properties":{}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct after offset 43: invalid RequestFailureTelemetryEventOrPerformanceStatsTelemetryEventOrProjectInfoTelemetryEventOrNull: missing discriminator "eventName""#,
                ),
            ),
            (
                "t-after-kind",
                r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":5,"measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON number into Go map[string]string within "/properties""#,
                ),
            ),
            (
                "t-deferred-kind",
                r#"{"properties":5,"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON number into Go map[string]string after offset 28"#,
                ),
            ),
            (
                "t-after-mapvalue",
                r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":{"a":5},"measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON number into Go string within "/properties/a""#,
                ),
            ),
            (
                "t-deferred-mapvalue",
                r#"{"properties":{"a":5},"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","measurements":{}}"#,
                invalid(r#"json: cannot unmarshal JSON number into Go string within "/a""#),
            ),
            (
                "t-after-null",
                r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":null,"measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct within "/properties": null value is not allowed for field "properties""#,
                ),
            ),
            (
                "t-deferred-null",
                r#"{"properties":null,"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct after offset 31: null value is not allowed for field "properties""#,
                ),
            ),
            (
                "t-after-purpose",
                r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":5,"properties":{},"measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go lsproto.StringLiteralUsage within "/telemetryPurpose": expected StringLiteralUsage value "usage", got 5"#,
                ),
            ),
            (
                "t-deferred-purpose",
                r#"{"telemetryPurpose":"x","eventName":"languageServer.projectInfo","properties":{},"measurements":{}}"#,
                invalid(
                    r#"json: cannot unmarshal into Go lsproto.StringLiteralUsage after offset 36: expected StringLiteralUsage value "usage", got "x""#,
                ),
            ),
            (
                "t-after-measure",
                r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":{},"measurements":{"jsFileCount":"x"}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON string into Go float64 within "/measurements/jsFileCount""#,
                ),
            ),
            (
                "t-deferred-measure",
                r#"{"measurements":{"jsFileCount":"x"},"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":{}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON string into Go float64 within "/jsFileCount""#,
                ),
            ),
            (
                "t-err-props",
                r#"{"eventName":"languageServer.errorResponse","telemetryPurpose":"error","properties":{"errorCode":5}}"#,
                invalid(
                    r#"json: cannot unmarshal JSON number into Go string within "/properties/errorCode""#,
                ),
            ),
            (
                "t-err-props-deferred",
                r#"{"properties":{"errorCode":5},"eventName":"languageServer.errorResponse","telemetryPurpose":"error"}"#,
                invalid(r#"json: cannot unmarshal JSON number into Go string within "/errorCode""#),
            ),
            (
                "t-ok",
                r#"{"telemetryPurpose":"usage","eventName":"languageServer.projectInfo","properties":{"a":"b"},"measurements":{"jsFileCount":1},"extra":1}"#,
                ok(
                    r#"{"eventName":"languageServer.projectInfo","telemetryPurpose":"usage","properties":{"a":"b"},"measurements":{"jsFileCount":1}}"#,
                ),
            ),
            (
                "t-bad-disc",
                r#"{"eventName":"x"}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct after offset 13: invalid RequestFailureTelemetryEventOrPerformanceStatsTelemetryEventOrProjectInfoTelemetryEventOrNull discriminator "eventName": "x""#,
                ),
            ),
            (
                "t-no-disc",
                r#"{"a":1}"#,
                invalid(
                    r#"json: cannot unmarshal into Go struct after offset 6: invalid RequestFailureTelemetryEventOrPerformanceStatsTelemetryEventOrProjectInfoTelemetryEventOrNull: missing discriminator "eventName""#,
                ),
            ),
        ];
        let bad = go_mismatches(
            &telemetry,
            params_result_text::<
                RequestFailureTelemetryEventOrPerformanceStatsTelemetryEventOrProjectInfoTelemetryEventOrNull,
            >,
        );
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    // S6-002: a signatureHelp retrigger whose `activeSignatureHelp` is null.
    // Since tsgo#4471 the message reads without error and the handler's
    // `UnmarshalParams` fails (Go at the pin, same evidence file).
    #[test]
    fn null_active_signature_help_matches_go() {
        let data = br#"{"jsonrpc":"2.0","id":4,"method":"textDocument/signatureHelp","params":{"textDocument":{"uri":"file:///a.ts"},"position":{"line":0,"character":0},"context":{"triggerKind":3,"isRetrigger":true,"activeSignatureHelp":null}}}"#;
        let mut msg = Message::default();
        msg.unmarshal_json(data).expect("the message reads");
        let err =
            unmarshal_params::<SignatureHelpParams>(msg.as_request()).expect_err("want an error");
        assert_eq!(
            err.error(),
            r#"InvalidParams: json: cannot unmarshal into Go lsproto.SignatureHelpContext within "/context/activeSignatureHelp": null value is not allowed for field "activeSignatureHelp""#
        );
    }

    // A null member before the discriminator, and any member of an object
    // with no discriminator (the TextDocumentEdit arm), fail while Go's
    // decoder stands after the discriminator value or after the closing `}`:
    // the pointer names the union element and the root error has that offset.
    // Expected texts come from Go at 3e9236361fa9: the probe in
    // target/continuation-r97-goport/after226/followups74/goprobe.
    #[test]
    fn deferred_member_error_positions_match_go() {
        let doc_changes =
            |elems: &str| format!(r#"{{"title":"t","edit":{{"documentChanges":[{elems}]}}}}"#);
        let union = "lsproto.TextDocumentEditOrCreateFileOrRenameFileOrDeleteFile";
        let at = |pos: &str, err: &str| {
            format!("InvalidParams: json: cannot unmarshal into Go {union} {pos}: {err}")
        };
        let not_object = |pos: &str| {
            format!(
                "InvalidParams: json: cannot unmarshal into Go lsproto.OptionalVersionedTextDocumentIdentifier {pos}: expected object start, but encountered number"
            )
        };
        let null_options = r#"null value is not allowed for field "options""#;
        let null_edits = r#"null value is not allowed for field "edits""#;
        let def_null = r#"{"options":null,"kind":"create","uri":"a"}"#;
        let closed_bad = r#"{"textDocument":5,"edits":[]}"#;
        let closed_null = r#"{"textDocument":{"uri":"a","version":null},"edits":null}"#;
        let first = r#"{"kind":"create","uri":"z"},"#;
        let root = [
            (
                "r-def-null",
                def_null.to_string(),
                at("after offset 23", null_options),
            ),
            (
                "r-def-null-ws",
                r#"{ "options" : null , "kind" : "create" , "uri":"a"}"#.to_string(),
                at("after offset 30", null_options),
            ),
            (
                "r-closed-bad",
                closed_bad.to_string(),
                not_object("after offset 28"),
            ),
            (
                "r-closed-bad-ws",
                r#" { "textDocument" : 5 , "edits":[] } "#.to_string(),
                not_object("after offset 35"),
            ),
            (
                "r-closed-null",
                closed_null.to_string(),
                at("after offset 55", null_edits),
            ),
        ];
        let nested = [
            (
                "n0-def-null",
                doc_changes(def_null),
                at(r#"within "/edit/documentChanges/0""#, null_options),
            ),
            (
                "n1-def-null",
                doc_changes(&format!("{first}{def_null}")),
                at(r#"within "/edit/documentChanges/1""#, null_options),
            ),
            (
                "n0-closed-bad",
                doc_changes(closed_bad),
                not_object(r#"within "/edit/documentChanges/0""#),
            ),
            (
                "n1-closed-bad",
                doc_changes(&format!("{first}{closed_bad}")),
                not_object(r#"within "/edit/documentChanges/1""#),
            ),
            (
                "n0-closed-null",
                doc_changes(closed_null),
                at(r#"within "/edit/documentChanges/0""#, null_edits),
            ),
            (
                "n1-closed-null",
                doc_changes(&format!("{first}{closed_null}")),
                at(r#"within "/edit/documentChanges/1""#, null_edits),
            ),
        ];
        fn rows<'a>(
            cases: &'a [(&'static str, String, String)],
        ) -> Vec<(&'static str, &'a str, String)> {
            cases
                .iter()
                .map(|(n, d, w)| (*n, d.as_str(), w.clone()))
                .collect()
        }
        let mut bad = go_mismatches(
            &rows(&root),
            params_result_text::<TextDocumentEditOrCreateFileOrRenameFileOrDeleteFile>,
        );
        bad.extend(go_mismatches(
            &rows(&nested),
            params_result_text::<CodeAction>,
        ));
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
