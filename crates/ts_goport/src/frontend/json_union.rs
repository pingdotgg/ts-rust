//! The parts of the generated lsproto codecs that need more than the shape of
//! a type: the error texts (Go lsproto `lsp.go`) and the unions that a member
//! of the object tells apart (Go lsproto `structcodec.go`). `json_shape`
//! calls them.

use crate::frontend::json::{JsonDecoder, JsonError, json_new_decoder};
use crate::frontend::json_ext::{ErrorPos, SemanticError, error_offset, error_pointer, quote_rune};
use crate::frontend::json_shape::{Json, read_method};
use crate::gostd;
use goport_cell::shape::Mut;

// Go `%v` of a `jsontext.Kind` (jsontext/token.go:643 Kind.String).
fn json_kind_string(k: u8) -> String {
    match k {
        0 => "invalid".to_string(),
        b'n' => "null".to_string(),
        b'f' => "false".to_string(),
        b't' => "true".to_string(),
        b'"' => "string".to_string(),
        b'0' => "number".to_string(),
        b'{' => "{".to_string(),
        b'}' => "}".to_string(),
        b'[' => "[".to_string(),
        b']' => "]".to_string(),
        _ => format!("<invalid jsontext.Kind: {}>", quote_rune(&[k])),
    }
}

// Go: lsp.go:174 errNotObject
// Generated methods return it before they read the value.
pub fn err_not_object(k: u8) -> JsonError {
    SemanticError::method(
        ErrorPos::Before,
        format!(
            "expected object start, but encountered {}",
            json_kind_string(k)
        ),
    )
}

// Go: lsp.go:178 errNull
// Generated methods return it after the member name.
pub(super) fn err_null(field: &str) -> JsonError {
    SemanticError::method(
        ErrorPos::After,
        format!(
            "null value is not allowed for field {}",
            gostd::strconv::quote(field)
        ),
    )
}

// Go: lsp.go:182 errMissing
// Generated methods return it after the closing `}`.
pub fn err_missing(props: &[&str]) -> JsonError {
    SemanticError::method(
        ErrorPos::AfterEnd,
        format!("missing required properties: {}", props.join(", ")),
    )
}

// Go: lsp.go:186 errInvalidKind
// Generated methods return it after a peek, before they read the value.
pub(super) fn err_invalid_kind(type_name: &str, got: u8) -> JsonError {
    SemanticError::method(
        ErrorPos::Before,
        format!("invalid {}: got {}", type_name, json_kind_string(got)),
    )
}

// Go: lsp.go:190 errInvalidValue
// Generated methods return it after they read the value.
pub(super) fn err_invalid_value(type_name: &str, data: impl AsRef<[u8]>) -> JsonError {
    SemanticError::method(
        ErrorPos::After,
        format!(
            "invalid {}: {}",
            type_name,
            String::from_utf8_lossy(data.as_ref())
        ),
    )
}

// Go: lsp.go:194 errLiteralMismatch
// Generated methods return it after they read the value.
pub(super) fn err_literal_mismatch(
    type_name: &str,
    expected: &str,
    got: impl AsRef<[u8]>,
) -> JsonError {
    SemanticError::method(
        ErrorPos::After,
        format!(
            "expected {} value {}, got {}",
            type_name,
            expected,
            String::from_utf8_lossy(got.as_ref())
        ),
    )
}

// Go: lsp.go:211 jsonKeyCheck
// jsonKeyCheck compares a raw JSON key token (including quotes) against a Go string.
pub(super) fn json_key_check(name: &[u8], key: &str) -> bool {
    name.len() == key.len() + 2 && name[0] == b'"' && &name[1..name.len() - 1] == key.as_bytes()
}

// Go: structcodec.go:172 discriminatedStructDecoder
/// The state of [`scan_discriminated_struct`]: the discriminator value and
/// the object members that come before it.
///
/// PORT: Go keeps each earlier member as its name and raw value
/// (`deferredStructField`); here each is the raw name (with quotes) and the
/// raw value. `last_start` and `last_end` are the decoder offsets of the last
/// token or value that the scan read (Go `PreviousTokenOrValue`): the
/// discriminator value, or with no discriminator the closing `}`. Go decodes
/// the discriminator and the members before it while its decoder stands
/// there, so their errors get this position (Go keeps the decoder state).
#[derive(Debug, Default)]
pub(super) struct DiscriminatedStructDecoder {
    type_name: &'static str,
    discriminator: &'static str,
    pub discriminator_value: Vec<u8>,
    has_discriminator: bool,
    deferred: Vec<(Vec<u8>, Vec<u8>)>,
    closed: bool,
    last_start: usize,
    last_end: usize,
}

// Go: structcodec.go:184 scanDiscriminatedStruct
// scanDiscriminatedStruct advances through an object until it finds the
// discriminator. Only fields preceding the discriminator are retained.
pub(super) fn scan_discriminated_struct(
    dec: &mut JsonDecoder<'_>,
    type_name: &'static str,
    discriminator: &'static str,
) -> Result<DiscriminatedStructDecoder, JsonError> {
    let k = dec.peek_kind();
    if k != b'{' {
        return Err(err_not_object(k));
    }
    dec.read_token()?;

    let mut state = DiscriminatedStructDecoder {
        type_name,
        discriminator,
        ..Default::default()
    };
    while dec.peek_kind() != b'}' {
        let raw_name = dec.read_value()?.to_vec();
        if json_key_check(&raw_name, discriminator) {
            state.discriminator_value = dec.read_value()?.to_vec();
            state.has_discriminator = true;
            state.last_end = dec.input_offset();
            state.last_start = state.last_end - state.discriminator_value.len();
            return Ok(state);
        }

        let value = dec.read_value()?.to_vec();
        state.deferred.push((raw_name, value));
    }
    dec.read_token()?;
    state.closed = true;
    state.last_end = dec.input_offset();
    state.last_start = state.last_end - 1;
    Ok(state)
}

impl DiscriminatedStructDecoder {
    // Go: structcodec.go:226 (discriminatedStructDecoder).invalidDiscriminator
    // PORT: with no discriminator the scan read the closing `}`; else it
    // stopped just after the discriminator value.
    #[must_use]
    pub fn invalid_discriminator(&self) -> JsonError {
        if !self.has_discriminator {
            return SemanticError::method(
                ErrorPos::AfterEnd,
                format!(
                    "invalid {}: missing discriminator {}",
                    self.type_name,
                    gostd::strconv::quote(self.discriminator)
                ),
            );
        }
        // Go's method read a part of the object (`where` = 0), last the
        // discriminator value.
        self.error_after_discriminator(format!(
            "invalid {} discriminator {}: {}",
            self.type_name,
            gostd::strconv::quote(self.discriminator),
            String::from_utf8_lossy(&self.discriminator_value)
        ))
    }

    /// A plain error of the union method `err`, made while Go's decoder
    /// stands just after the discriminator value.
    fn error_after_discriminator(&self, err: String) -> JsonError {
        SemanticError {
            wrapped: false,
            json_kind: 0,
            json_value: String::new(),
            go_type: String::new(),
            pointer: None,
            byte_offset: self.last_start,
            pos: ErrorPos::Ambiguous,
            err,
        }
        .into_json_error()
    }

    /// The JSON pointer in `input` and the byte offset of Go's decoder while
    /// Go decodes the discriminator and the members before it. With a
    /// discriminator the decoder stands inside the object, just after the
    /// discriminator value (Go `where` = 0). With none, the scan read the
    /// closing `}`, so the decoder stands just after the object (`where` = -1).
    fn deferred_position(&self, input: &[u8]) -> (String, usize) {
        let pos = if self.has_discriminator {
            ErrorPos::Ambiguous
        } else {
            ErrorPos::AfterEnd
        };
        (error_pointer(input, self.last_end, pos), self.last_start)
    }

    /// Go's position of `err`, an error of the arm decoder at offset `end` of
    /// the joined object `object` (see `unmarshal_discriminated_arm`). Go
    /// decodes the discriminator and each member before it with
    /// `json.Unmarshal(value)`: an error keeps its pointer inside the value,
    /// and an error at the value itself, or a null member (`errNull`), gets
    /// the position of Go's decoder (`deferred_position`). Go decodes each
    /// later member on its decoder: the pointer starts at the root of
    /// `input`. A missing property (after the closing `}`) keeps its place:
    /// `dec` stands there.
    fn arm_error(
        &self,
        err: JsonError,
        end: usize,
        object: &[u8],
        members: &[ArmMember],
        input: &[u8],
    ) -> JsonError {
        let Some(mut s) = SemanticError::of(&err) else {
            return err;
        };
        if s.pos == ErrorPos::AfterEnd && !s.wrapped {
            return err;
        }
        let Some(m) = members.iter().rev().find(|m| m.name_start < end) else {
            return err;
        };
        if !s.wrapped {
            // Go `errNull` from `structDecoder.field`. For a later member Go's
            // decoder stands after the member name.
            match m.outer {
                None => {
                    let (pointer, offset) = self.deferred_position(input);
                    s.pointer = Some(pointer);
                    s.byte_offset = offset;
                }
                Some((name_end, _)) => {
                    s.pointer = Some(error_pointer(input, name_end, ErrorPos::Ambiguous));
                }
            }
            s.pos = ErrorPos::Ambiguous;
            return s.into_json_error();
        }
        if s.pointer.is_some() {
            return err;
        }
        match m.outer {
            None => {
                let value = &object[m.value_start..m.value_end];
                let inner = end.clamp(m.value_start, m.value_end) - m.value_start;
                let pointer = error_pointer(value, inner, s.pos);
                if pointer.is_empty() {
                    // Go `cmp.Or(serr.ByteOffset, offset)` and the pointer
                    // of its decoder.
                    let offset = error_offset(value, inner, s.pos);
                    let (outer, last_start) = self.deferred_position(input);
                    s.byte_offset = if offset > 0 { offset } else { last_start };
                    s.pointer = Some(outer);
                } else {
                    s.pointer = Some(pointer);
                }
            }
            Some((name_end, value_start)) => {
                let at = if end < m.value_start {
                    name_end
                } else {
                    value_start + (end.min(m.value_end) - m.value_start)
                };
                s.pointer = Some(error_pointer(input, at, s.pos));
            }
        }
        s.into_json_error()
    }
}

/// A member of the object that `unmarshal_discriminated_arm` joins: its
/// offsets there, and for a member read after the discriminator, the end of
/// its name and the start of its value in the decoder input.
struct ArmMember {
    name_start: usize,
    value_start: usize,
    value_end: usize,
    outer: Option<(usize, usize)>,
}

// Go: structcodec.go:235 unmarshalDiscriminatedArm
// unmarshalDiscriminatedArm decodes the retained and remaining object fields
// into a concrete union arm, assigning it only after the full object succeeds.
// PORT: Go feeds the discriminator, the retained fields and then the rest of
// the object to one reflective struct decoder. Rust has no reflection: the
// members are joined, in that order, into one object that the arm's
// decoder reads, and an error gets the position that Go gives it
// (`arm_error`). Go's struct decoder is not the arm's method, so a plain
// error names the union (the caller's type). The caller clears the arm after
// an error.
pub(super) fn unmarshal_discriminated_arm(
    state: &DiscriminatedStructDecoder,
    dec: &mut JsonDecoder<'_>,
    arm: Mut<'_, Json>,
) -> Result<(), JsonError> {
    let mut object = vec![b'{'];
    let mut members: Vec<ArmMember> = Vec::new();
    let mut push = |name: &[u8], value: &[u8], outer: Option<(usize, usize)>| {
        if object.len() > 1 {
            object.push(b',');
        }
        let name_start = object.len();
        object.extend_from_slice(name);
        object.push(b':');
        let value_start = object.len();
        object.extend_from_slice(value);
        members.push(ArmMember {
            name_start,
            value_start,
            value_end: object.len(),
            outer,
        });
    };
    if state.has_discriminator {
        push(
            format!("\"{}\"", state.discriminator).as_bytes(),
            &state.discriminator_value,
            None,
        );
    }
    for (name, value) in &state.deferred {
        push(name, value, None);
    }
    if !state.closed {
        while dec.peek_kind() != b'}' {
            let name = dec.read_value()?.to_vec();
            let name_end = dec.input_offset();
            let value = dec.read_value()?;
            let value_start = dec.input_offset() - value.len();
            push(&name, value, Some((name_end, value_start)));
        }
        dec.read_token()?;
    }
    object.push(b'}');
    let mut arm_dec = json_new_decoder(&object);
    read_method(arm, &mut arm_dec)
        .map_err(|err| state.arm_error(err, arm_dec.input_offset(), &object, &members, dec.input()))
}

// Go: lsp.go:248 jsonObjectHasKey
// jsonObjectHasKey scans the top-level keys of a JSON object looking for any of the
// given keys. Gives the union field of the first key found.
// Bails early on first match without decoding any values.
pub(super) fn json_object_has_key(data: &[u8], keys: &[(&str, u8)]) -> Option<u8> {
    if keys.is_empty() {
        return None;
    }
    let mut dec = json_new_decoder(data);
    if dec.peek_kind() != b'{' {
        return None;
    }
    dec.read_token().ok()?;
    while dec.peek_kind() != b'}' {
        let name = dec.read_value().ok()?;
        if let Some((_, field)) = keys.iter().find(|(key, _)| json_key_check(name, key)) {
            return Some(*field);
        }
        dec.skip_value().ok()?;
    }
    None
}
