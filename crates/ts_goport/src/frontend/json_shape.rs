//! The JSON reader and writer of all types that have a shape: the generated
//! LSP types, the API types and the generic containers. Go's JSON v2 uses
//! reflection for the same job (`arshal_default.go`).
//!
//! A type gets its shape from a macro of `goport_cell::shape`, or from
//! `json_struct!` here. A type with a shape has the traits `MarshalerTo`,
//! `UnmarshalerFrom`.

use crate::frontend::json::{JsonDecoder, JsonError, JsonToken, append_json_quote, unquote_name};
use crate::frontend::json_ext::{self, LspAny, unmarshal_kind_error, wrap_method_error};
use goport_cell::shape::{self, Field, Mut, Ref, StructMut, StructRef, View, ViewMut};
pub use goport_cell::shape::{Custom, Shaped};

/// The format of `goport_cell::shape` for JSON.
pub enum Json {}

impl shape::Format for Json {
    type Out = String;
    type In<'a> = JsonDecoder<'a>;
    type Error = JsonError;
    type Rules = dyn Rules;
    type Any = LspAny;
}

pub type Shape = shape::Shape<Json>;

/// Field flag: Go `omitzero`. A zero value is not written.
pub const OMIT_ZERO: u8 = 2;
/// Field flag: Go v2 `omitempty`. A value that is written as `null`, `""`,
/// `{}` or `[]` is not written.
pub const OMIT_EMPTY: u8 = 4;
/// Field flag: not a JSON member.
pub const SKIP: u8 = 32;
/// Field flag of `Plain`: a Go embedded struct, whose members are
/// members of this one.
pub const INLINE: u8 = 1;
/// Field flag of `Plain`: a Go `int`, which has 64 bits. The errors
/// name it, and a field of 32 bits gets its low bits.
pub const GO_INT: u8 = 8;
/// How a struct is read and written.
// SIZE: each form is a type of its own, so a program only has the code of the
// forms that its types use. `tsc` has no type of the LSP (`json_union`).
pub trait Rules: Sync {
    /// The Go package of the type, with a dot.
    fn package(&self) -> &'static str;
    fn read(
        &self,
        v: &mut StructMut<'_, Json>,
        shape: &'static Shape,
        dec: &mut JsonDecoder<'_>,
    ) -> Result<(), JsonError>;
    fn write(
        &self,
        v: &StructRef<'_, Json>,
        _shape: &'static Shape,
        enc: &mut String,
    ) -> Result<(), JsonError> {
        write_members(v, enc)
    }
}

/// The Go v2 default struct arshaler (`makeStructArshaler`), with the Go
/// package of the type and a dot.
pub struct Plain(pub &'static str);

impl Rules for Plain {
    fn package(&self) -> &'static str {
        self.0
    }

    fn read(
        &self,
        v: &mut StructMut<'_, Json>,
        shape: &'static Shape,
        dec: &mut JsonDecoder<'_>,
    ) -> Result<(), JsonError> {
        read_plain(v, shape, true, dec)
    }
}

/// `Plain`, but null is an error.
/// PORT: for a Go `[]*T` whose elements are values here.
pub struct NotNull(pub &'static str);

impl Rules for NotNull {
    fn package(&self) -> &'static str {
        self.0
    }

    fn read(
        &self,
        v: &mut StructMut<'_, Json>,
        shape: &'static Shape,
        dec: &mut JsonDecoder<'_>,
    ) -> Result<(), JsonError> {
        read_plain(v, shape, false, dec)
    }
}

/// Go `reflect.Type.String()` of the type of a shape.
#[must_use]
pub fn go_type(shape: &Shape) -> String {
    let mut out = String::new();
    let mut next = Some(shape);
    while let Some(shape) = next {
        if let Some(rules) = shape.rules() {
            out.push_str(rules.package());
        }
        out.push_str(shape.name());
        next = shape.inner();
    }
    out
}

// ---- write -----------------------------------------------------------------

/// Go v2 `omitzero`: `reflect.Value.IsZero`.
/// PORT: a `Vec` and a map cannot tell nil from empty, so empty is zero.
pub fn is_zero(v: &View<'_, Json>) -> bool {
    match v {
        View::Bool(v) => !v,
        View::Int(v) => *v == 0,
        View::Uint(v) => *v == 0,
        // Go reflect: a float is zero only when all bits are zero.
        View::Float(v) => v.to_bits() == 0,
        View::Str(v) => v.is_empty(),
        View::Struct(v) => v.fields().all(|(_, v)| is_zero(&v.view())),
        View::Option(v) => v.is_none(),
        View::List(v) => v.is_empty(),
        View::Custom(v) => v.is_zero(),
    }
}

/// Go `json.MarshalEncode`.
pub fn write(v: Ref<'_, Json>, enc: &mut String) -> Result<(), JsonError> {
    write_view(&v.view(), v.shape(), enc)
}

fn write_view(
    v: &View<'_, Json>,
    shape: &'static Shape,
    enc: &mut String,
) -> Result<(), JsonError> {
    match v {
        View::Bool(v) => enc.push_str(if *v { "true" } else { "false" }),
        View::Int(v) => json_ext::append_int(enc, *v),
        View::Uint(v) => json_ext::append_uint(enc, *v),
        View::Float(v) => return json_ext::marshal_float(enc, *v),
        View::Str(v) => append_json_quote(enc, v),
        View::Struct(v) => return v.rules().write(v, shape, enc),
        View::Option(None) => enc.push_str("null"),
        View::Option(Some(v)) => return write(*v, enc),
        View::List(v) => {
            enc.push('[');
            for (i, item) in v.items().enumerate() {
                if i > 0 {
                    enc.push(',');
                }
                write(item, enc)?;
            }
            enc.push(']');
        }
        View::Custom(v) => return v.write(enc),
    }
    Ok(())
}

/// Writes a struct as an object of its fields.
pub(super) fn write_members(v: &StructRef<'_, Json>, enc: &mut String) -> Result<(), JsonError> {
    enc.push('{');
    write_members_at(v, enc.len(), enc)?;
    enc.push('}');
    Ok(())
}

/// Writes the members of an object whose text starts at `start`.
fn write_members_at(
    v: &StructRef<'_, Json>,
    start: usize,
    enc: &mut String,
) -> Result<(), JsonError> {
    for (field, value) in v.fields() {
        if field.flags & INLINE != 0
            && let View::Struct(inner) = value.view()
        {
            write_members_at(&inner, start, enc)?;
        } else {
            write_member(field.name(), field.flags, value, start, enc)?;
        }
    }
    Ok(())
}

fn write_member(
    name: &'static str,
    flags: u8,
    value: Ref<'_, Json>,
    start: usize,
    enc: &mut String,
) -> Result<(), JsonError> {
    let view = value.view();
    if flags & (OMIT_ZERO | OMIT_EMPTY | SKIP) != 0 && is_omitted(&view, flags) {
        return Ok(());
    }
    let before = enc.len();
    // PERF: the name is in a table, so it needs no escape (`Field::new`).
    enc.push_str(if before > start { ",\"" } else { "\"" });
    enc.push_str(name);
    enc.push_str("\":");
    let at = enc.len();
    write_view(&view, value.shape(), enc)?;
    if flags & OMIT_EMPTY != 0 && matches!(&enc[at..], "null" | "\"\"" | "{}" | "[]") {
        enc.truncate(before);
    }
    Ok(())
}

/// Whether a member with these flags is left out, as far as the value shows
/// it. `OMIT_EMPTY` needs the text of the other values.
fn is_omitted(v: &View<'_, Json>, flags: u8) -> bool {
    flags & SKIP != 0
        || match v {
            // Zero, and the text is `null`, `""` or `[]`.
            View::Option(None) => true,
            View::Str(v) => v.is_empty(),
            View::List(v) => v.is_empty(),
            _ => flags & OMIT_ZERO != 0 && is_zero(v),
        }
}

/// Writes an object with these members: name (that needs no escape), field
/// flags and value.
pub fn write_object(
    enc: &mut String,
    members: &[(&'static str, u8, Ref<'_, Json>)],
) -> Result<(), JsonError> {
    enc.push('{');
    let start = enc.len();
    for (name, flags, value) in members {
        write_member(name, *flags, *value, start, enc)?;
    }
    enc.push('}');
    Ok(())
}

// ---- read ------------------------------------------------------------------

/// Go `json.UnmarshalDecode`: reads one value. A plain error of a generated
/// or hand-written method gets the Go type of the value
/// (`json_ext::wrap_method_error`).
pub fn read(v: Mut<'_, Json>, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
    let shape = v.shape();
    read_method(v, dec).map_err(|err| wrap_method_error(err, shape))
}

/// `read` as the `UnmarshalJSONFrom` method of the type: a plain error stays
/// plain.
pub(super) fn read_method(v: Mut<'_, Json>, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
    let shape = v.shape().unboxed();
    match v.view() {
        ViewMut::Bool(v) => json_ext::unmarshal_bool(dec, v),
        ViewMut::Number(v) => {
            let n = if v.signed {
                json_ext::unmarshal_int(dec, v.bits(), shape.name())?.cast_unsigned()
            } else {
                json_ext::unmarshal_uint(dec, v.bits(), shape.name())?
            };
            v.set(n);
            Ok(())
        }
        ViewMut::Float(v) => json_ext::unmarshal_float(dec, v),
        ViewMut::Str(v) => json_ext::unmarshal_string_as(dec, v, shape.name()),
        ViewMut::Cow(v) => {
            let mut text = String::new();
            json_ext::unmarshal_string_as(dec, &mut text, shape.name())?;
            *v = text.into();
            Ok(())
        }
        // Go: arshal_default.go:1742 makePointerArshaler: null sets nil;
        // otherwise a nil pointer gets a new zero value and the value decodes
        // into the pointee (merging into an existing one).
        ViewMut::Option(v) => {
            if dec.peek_kind() == b'n' {
                dec.read_token()?;
                v.clear();
                return Ok(());
            }
            read(v.get_or_default(), dec)
        }
        // Go: arshal_default.go:1528 makeSliceArshaler: null sets nil, each
        // element starts from its zero value, `[]` sets an empty slice.
        // PORT: nil and empty are both an empty `Vec`.
        ViewMut::List(mut v) => {
            let tok = dec.read_token()?;
            match tok {
                JsonToken::Null => v.clear(),
                JsonToken::BeginArray => {
                    v.clear();
                    while dec.peek_kind() != b']' {
                        read(v.push_default(), dec)?;
                    }
                    dec.read_token()?;
                }
                // Go `newUnmarshalErrorAfterWithSkipping` skips the rest of
                // the value only with legacy semantics.
                _ => return Err(unmarshal_kind_error(tok.kind(), shape)),
            }
            Ok(())
        }
        ViewMut::Struct(mut v) => v.rules().read(&mut v, shape, dec),
        ViewMut::Custom(v) => dec.one_value(shape.name(), |dec| v.read(dec)),
    }
}

/// Sets all fields to their zero values.
pub(super) fn reset(v: &mut StructMut<'_, Json>) {
    for i in 0..v.fields().len() {
        v.field(i).reset();
    }
}

/// Go v2 default struct unmarshal (arshal_default.go:1283
/// makeStructArshaler). `null` sets the zero value. An object merges into the
/// value; a member with an unknown name is skipped. Names match exactly (v2
/// has no case folding by default).
fn read_plain(
    v: &mut StructMut<'_, Json>,
    shape: &'static Shape,
    nullable: bool,
    dec: &mut JsonDecoder<'_>,
) -> Result<(), JsonError> {
    let tok = dec.read_token()?;
    match tok {
        JsonToken::Null if nullable => reset(v),
        JsonToken::BeginObject => {
            while dec.peek_kind() != b'}' {
                // Go reads the name as a value, which gives the error text of
                // a name that is not a string.
                let name = unquote_name(dec.read_value()?);
                match member(v.reborrow(), &name) {
                    Some((flags, v)) if flags & GO_INT != 0 => read_go_int(v, dec)?,
                    Some((_, v)) => read(v, dec)?,
                    None => dec.skip_value()?,
                }
            }
            dec.read_token()?;
        }
        _ => return Err(unmarshal_kind_error(tok.kind(), shape)),
    }
    Ok(())
}

/// Reads a field with the flag `GO_INT`.
fn read_go_int(v: Mut<'_, Json>, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
    match v.view() {
        ViewMut::Option(v) if dec.peek_kind() == b'n' => {
            dec.read_token()?;
            v.clear();
            Ok(())
        }
        ViewMut::Option(v) => read_go_int(v.get_or_default(), dec),
        ViewMut::Number(v) => {
            v.set(json_ext::unmarshal_int(dec, 64, "int")?.cast_unsigned());
            Ok(())
        }
        _ => unreachable!("a Go int is a number"),
    }
}

/// The field with this JSON name in a struct of `Plain`, or in one of
/// its embedded structs. With the flags of the field.
fn member<'a>(v: StructMut<'a, Json>, name: &str) -> Option<(u8, Mut<'a, Json>)> {
    let index = v.fields().iter().position(|f| has_member(f, name))?;
    let flags = v.fields()[index].flags;
    let field = v.into_field(index);
    if flags & INLINE == 0 {
        return Some((flags, field));
    }
    match field.view() {
        ViewMut::Struct(inner) => member(inner, name),
        _ => None,
    }
}

fn has_member(field: &Field<Json>, name: &str) -> bool {
    if field.flags & INLINE != 0 {
        return field.shape().fields().iter().any(|f| has_member(f, name));
    }
    field.name() == name && field.flags & SKIP == 0
}

/// Go lsproto `Resolve`: copies `from` to `to`, where a field that is an
/// `Option` in `from` can be the plain type in `to` (`derefOr`). `to` is the
/// zero value.
pub fn resolve(from: Ref<'_, Json>, to: Mut<'_, Json>) {
    match (from.view(), to.view()) {
        (View::Option(Some(v)), ViewMut::Option(to)) => resolve(v, to.get_or_default()),
        (View::Option(Some(v)), to) => resolve_view(v, to),
        (View::Option(None), _) => {}
        (_, to) => resolve_view(from, to),
    }
}

fn resolve_view(from: Ref<'_, Json>, to: ViewMut<'_, Json>) {
    match (from.view(), to) {
        (View::Struct(from), ViewMut::Struct(mut to)) => {
            for (i, (_, v)) in from.fields().enumerate() {
                resolve(v, to.field(i));
            }
        }
        (View::List(from), ViewMut::List(mut to)) => {
            for v in from.items() {
                resolve(v, to.push_default());
            }
        }
        (View::Bool(v), ViewMut::Bool(to)) => *to = v,
        (View::Int(v), ViewMut::Number(to)) => to.set(v.cast_unsigned()),
        (View::Uint(v), ViewMut::Number(to)) => to.set(v),
        (View::Str(v), ViewMut::Str(to)) => v.clone_into(to),
        (View::Str(v), ViewMut::Cow(to)) => *to = v.to_owned().into(),
        _ => unreachable!("the resolved type has the fields of the type"),
    }
}

// ---- macros ----------------------------------------------------------------

/// The JSON form of a struct whose Go type is in the package `$package` and
/// uses the default struct arshaler (Go struct tags). Each field has its JSON
/// name and its modes: `plain`, the Go tag options `omitzero` and
/// `omitempty`, `inline` for an embedded struct, `goint` for a Go `int`.
/// `skip` lists the fields that are not JSON members (`json:"-"`).
/// `json_struct!("pkg" not_null Name { .. })` is `NotNull`,
/// `json_struct!(struct Name { .. })` is for an anonymous Go struct (with its
/// Go type text as `struct "text" Name` when an error can show it), and
/// `json_struct!("pkg" "name" Name { .. })` for a type with another Go name.
#[macro_export]
macro_rules! json_struct {
    (struct $ty:ident $fields:tt $(skip $skip:tt)?) => {
        $crate::json_struct!(@ Plain "" "struct" $ty $fields $(skip $skip)?);
    };
    (struct $name:literal $ty:ident $fields:tt) => {
        $crate::json_struct!(@ Plain "" $name $ty $fields);
    };
    ($package:literal not_null $ty:ident $fields:tt $(skip $skip:tt)?) => {
        $crate::json_struct!(@ NotNull (concat!($package, ".")) (stringify!($ty)) $ty $fields $(skip $skip)?);
    };
    ($package:literal $ty:ident $fields:tt $(skip $skip:tt)?) => {
        $crate::json_struct!(@ Plain (concat!($package, ".")) (stringify!($ty)) $ty $fields $(skip $skip)?);
    };
    ($package:literal $name:literal $ty:ident $fields:tt $(skip $skip:tt)?) => {
        $crate::json_struct!(@ Plain (concat!($package, ".")) $name $ty $fields $(skip $skip)?);
    };
    (@ $rules:ident $package:tt $name:tt $ty:ident { $($field:ident : $json:literal $($mode:ident)+),* $(,)? }
        $(skip { $($skip:ident),* $(,)? })?) => {
        goport_cell::shape_struct!(
            $crate::frontend::json_shape::Json,
            $ty,
            $name,
            &$crate::frontend::json_shape::$rules($package),
            {
                $($field : ($json $(($crate::json_struct!(@flags $mode)))|+),)*
                $($($skip : (opaque $crate::frontend::json_shape::SKIP),)*)?
            }
        );
    };
    (@flags plain) => { 0 };
    (@flags omitzero) => { $crate::frontend::json_shape::OMIT_ZERO };
    (@flags omitempty) => { $crate::frontend::json_shape::OMIT_EMPTY };
    (@flags inline) => { $crate::frontend::json_shape::INLINE };
    (@flags goint) => { $crate::frontend::json_shape::GO_INT };
}
