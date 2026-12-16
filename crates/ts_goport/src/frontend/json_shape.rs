//! The JSON reader and writer of all types that have a shape: the generated
//! LSP types, the API types and the generic containers. Go's JSON v2 uses
//! reflection for the same job (`arshal_default.go`).
//!
//! A type gets its shape from a macro of `goport_cell::shape`, or from
//! `json_struct!` here. A type with a shape has the traits `MarshalerTo`,
//! `UnmarshalerFrom`.

use crate::frontend::json::{
    ERROR_TEXTS, JsonDecoder, JsonError, JsonToken, append_json_quote, json_unmarshal_dyn,
    unquote_name,
};
use crate::frontend::json_ext::{
    self, LspAny, SemanticError, unmarshal_kind_error, wrap_method_error,
};
use crate::frontend::json_union::{
    err_invalid_kind, err_invalid_value, err_literal_mismatch, err_missing, err_not_object,
    err_null, json_key_check, json_object_has_key, scan_discriminated_struct,
    unmarshal_discriminated_arm,
};
use goport_cell::shape::{self, Field, Mut, Ref, StructMut, StructRef, View, ViewMut};
pub use goport_cell::shape::{Custom, Shaped};

/// The format of `goport_cell::shape` for JSON.
pub enum Json {}

impl shape::Format for Json {
    type Out = String;
    type In<'a> = JsonDecoder<'a>;
    type Error = JsonError;
    type Rules = Rules;
    type Any = LspAny;
}

pub type Shape = shape::Shape<Json>;

/// Field flag: Go `omitzero`. A zero value is not written.
pub const OMIT_ZERO: u8 = 2;
/// Field flag: Go v2 `omitempty`. A value that is written as `null`, `""`,
/// `{}` or `[]` is not written.
pub const OMIT_EMPTY: u8 = 4;
/// Field flag of `Rules::Message`: an error when the member is absent.
pub const REQUIRED: u8 = 8;
/// Field flag of `Rules::Message`: `null` is an error.
pub const NO_NULL: u8 = 16;
/// Field flag: not a JSON member.
pub const SKIP: u8 = 32;
/// Field flag of `Rules::Plain`: a Go embedded struct, whose members are
/// members of this one.
pub const INLINE: u8 = 16;
/// Field flag of `Rules::Plain`: a Go `int`, which has 64 bits. The errors
/// name it, and a field of 32 bits gets its low bits.
pub const GO_INT: u8 = 8;
/// Field flags of `Rules::Message`: a Go map field, for which a value that is
/// not an object or null is an error of the map type. The two high bits are
/// the index in this list, plus 1.
const GO_MAPS: [&str; 3] = [
    "map[string]string",
    "map[string]interface {}",
    "map[string]*lsproto.ChangeAnnotation",
];
/// The flag of a Go map type.
#[must_use]
pub const fn go_map(index: u8) -> u8 {
    (index + 1) << 6
}

/// How a struct is read and written.
pub enum Rules {
    /// The Go v2 default struct arshaler (`makeStructArshaler`), with the Go
    /// package of the type and a dot.
    Plain(&'static str),
    /// `Plain`, but null is an error.
    /// PORT: for a Go `[]*T` whose elements are values here.
    NotNull(&'static str),
    // The last three are for the generated lsproto types only (`LSP_RULES`).
    /// The generated `UnmarshalJSONFrom` of an lsproto structure.
    Message,
    /// A generated lsproto union: each field is an `Option`, and one is set.
    Union(Union),
    /// A generated lsproto literal type: this JSON text.
    Literal(&'static str),
}

/// Whether a type with the rules of the lsproto types is read or written. The
/// wasm module has no language server, so it has no such type. The compiler
/// cannot see that, because the rules are data.
const LSP_RULES: bool = cfg!(not(target_family = "wasm"));

/// The generated codec of a union (`lsp_generated.go`).
pub struct Union {
    pub cases: &'static [Case],
    /// No field set is `null`.
    pub nullable: bool,
}

/// How a union reads a value of the JSON kind in the first field
/// (`JsonDecoder::peek_kind`; `f` is any boolean, 0 is any value). A field of
/// the union is given by its index.
pub enum Case {
    /// The value is of this field.
    Field(u8, u8),
    Keys(u8, &'static Keys),
    Tag(u8, &'static Tag),
}

/// The first member of the object with a name of `keys` gives the field. With
/// no such member: `last` when it is given, else the first field of `tries`
/// that reads the value with no error.
pub struct Keys {
    pub keys: &'static [(&'static str, u8)],
    pub last: Option<u8>,
    pub tries: &'static [u8],
}

/// The value of the member `name` gives the field.
pub struct Tag {
    pub name: &'static str,
    pub values: &'static [(&'static str, u8)],
    pub other: Option<u8>,
}

impl Case {
    fn kind(&self) -> u8 {
        match self {
            Case::Field(kind, _) | Case::Keys(kind, _) | Case::Tag(kind, _) => *kind,
        }
    }
}

/// Go `reflect.Type.String()` of the type of a shape.
#[must_use]
pub fn go_type(shape: &Shape) -> String {
    let mut out = String::new();
    if !ERROR_TEXTS {
        // Only the text of an error has it.
        return out;
    }
    let mut next = Some(shape);
    while let Some(shape) = next {
        match shape.rules() {
            None => {}
            Some(Rules::Plain(package) | Rules::NotNull(package)) => out.push_str(package),
            Some(_) => out.push_str("lsproto."),
        }
        out.push_str(shape.name());
        next = shape.inner();
    }
    out
}

// ---- write -----------------------------------------------------------------

/// Go v2 `omitzero`: `reflect.Value.IsZero`.
/// PORT: a `Vec` and a map cannot tell nil from empty, so empty is zero.
fn is_zero(v: &View<'_, Json>) -> bool {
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

fn write_view(v: &View<'_, Json>, shape: &Shape, enc: &mut String) -> Result<(), JsonError> {
    match v {
        View::Bool(v) => enc.push_str(if *v { "true" } else { "false" }),
        View::Int(v) => json_ext::append_int(enc, *v),
        View::Uint(v) => json_ext::append_uint(enc, *v),
        View::Float(v) => return json_ext::marshal_float(enc, *v),
        View::Str(v) => append_json_quote(enc, v),
        View::Struct(v) => return write_struct(v, shape, enc),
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

fn write_struct(v: &StructRef<'_, Json>, shape: &Shape, enc: &mut String) -> Result<(), JsonError> {
    match v.rules() {
        Rules::Literal(text) if LSP_RULES => {
            enc.push_str(text);
            return Ok(());
        }
        Rules::Union(union) if LSP_RULES => return write_union(v, union, shape, enc),
        _ => {}
    }
    enc.push('{');
    write_members(v, enc.len(), enc)?;
    enc.push('}');
    Ok(())
}

/// Writes the members of an object whose text starts at `start`.
fn write_members(v: &StructRef<'_, Json>, start: usize, enc: &mut String) -> Result<(), JsonError> {
    for (field, value) in v.fields() {
        if field.flags & INLINE != 0
            && matches!(v.rules(), Rules::Plain(_))
            && let View::Struct(inner) = value.view()
        {
            write_members(&inner, start, enc)?;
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

// Go: the generated `MarshalJSONTo` of a union.
fn write_union(
    v: &StructRef<'_, Json>,
    union: &Union,
    shape: &Shape,
    enc: &mut String,
) -> Result<(), JsonError> {
    let mut fields = v.fields().filter_map(|(_, v)| match v.view() {
        View::Option(v) => v,
        _ => unreachable!("a union field is an Option"),
    });
    let first = fields.next();
    // Go: lsp.go assertOnlyOne, assertAtMostOne
    if fields.next().is_some() || first.is_none() && !union.nullable {
        let name = shape.unboxed().name();
        crate::core::go_panic(if union.nullable {
            format!("more than one element of {name} is set")
        } else {
            format!("exactly one element of {name} should be set")
        });
    }
    match first {
        Some(v) => write(v, enc),
        // Go: enc.WriteToken(json.Null)
        None => {
            enc.push_str("null");
            Ok(())
        }
    }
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
                _ => return Err(unmarshal_kind_error(tok.kind(), &go_type(shape))),
            }
            Ok(())
        }
        ViewMut::Struct(mut v) => match v.rules() {
            Rules::Message if LSP_RULES => read_message(&mut v, dec),
            Rules::Union(union) if LSP_RULES => read_union(&mut v, union, shape.name(), dec),
            Rules::Literal(text) if LSP_RULES => {
                let value = dec.read_value()?;
                if value == text.as_bytes() {
                    return Ok(());
                }
                Err(err_literal_mismatch(shape.name(), text, value))
            }
            _ => read_plain(&mut v, shape, dec),
        },
        ViewMut::Custom(v) => dec.one_value(shape.name(), |dec| v.read(dec)),
    }
}

/// Sets all fields to their zero values.
fn reset(v: &mut StructMut<'_, Json>) {
    for i in 0..v.fields().len() {
        v.field(i).reset();
    }
}

/// Go v2 default struct unmarshal (arshal_default.go:1283
/// makeStructArshaler). `null` sets the zero value. An object merges into the
/// value; a member with an unknown name is skipped. Names match exactly (v2
/// has no case folding by default). `Rules::Plain`.
fn read_plain(
    v: &mut StructMut<'_, Json>,
    shape: &Shape,
    dec: &mut JsonDecoder<'_>,
) -> Result<(), JsonError> {
    let tok = dec.read_token()?;
    match tok {
        JsonToken::Null if matches!(v.rules(), Rules::Plain(_)) => reset(v),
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
        _ => return Err(unmarshal_kind_error(tok.kind(), &go_type(shape))),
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

/// The field with this JSON name in a struct of `Rules::Plain`, or in one of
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

/// The generated `UnmarshalJSONFrom` of a structure (Go lsp_generated.go):
/// an object, its members in input order (unknown names are skipped), `null`
/// rejected for `NO_NULL` members (`errNull`), then `errMissing` for the
/// `REQUIRED` members that did not appear, in member order. The raw name is
/// compared, so an escaped name is unknown. `Rules::Message`.
fn read_message(v: &mut StructMut<'_, Json>, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
    let fields = v.fields();
    let mut seen: u64 = 0;
    let k = dec.peek_kind();
    if k != b'{' {
        return Err(err_not_object(k));
    }
    dec.read_token()?;
    while dec.peek_kind() != b'}' {
        let raw = dec.read_value()?;
        let name = &raw[1..raw.len() - 1];
        let Some(i) = fields.iter().position(|f| f.name().as_bytes() == name) else {
            dec.skip_value()?;
            continue;
        };
        seen |= 1 << i;
        let flags = fields[i].flags;
        if flags & NO_NULL != 0 && dec.peek_kind() == b'n' {
            return Err(err_null(fields[i].name()));
        }
        if flags >> 6 != 0 && !matches!(dec.peek_kind(), b'{' | b'n') {
            // PORT: `IndexMap<String, V>` decodes as Go
            // `collections.OrderedMap`, whose error text differs.
            let kind = dec.read_token()?.kind();
            let go_type = GO_MAPS[usize::from(flags >> 6) - 1];
            return Err(unmarshal_kind_error(kind, go_type));
        }
        read(v.field(i), dec)?;
    }
    dec.read_token()?;
    let missing: Vec<&str> = fields
        .iter()
        .enumerate()
        .filter(|(i, f)| f.flags & REQUIRED != 0 && seen & (1 << i) == 0)
        .map(|(_, f)| f.name())
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(err_missing(&missing))
    }
}

/// Decodes `data` into a field of a union with `f`. The field stays `None`
/// when that fails.
fn read_arm(
    v: &mut StructMut<'_, Json>,
    index: u8,
    f: impl FnOnce(Mut<'_, Json>) -> Result<(), JsonError>,
) -> Result<(), JsonError> {
    let mut field = v.field(usize::from(index));
    let ViewMut::Option(arm) = field.reborrow().view() else {
        unreachable!("a union field is an Option");
    };
    let result = f(arm.get_or_default());
    if result.is_err() {
        field.reset();
    }
    result
}

// Go: the generated `UnmarshalJSONFrom` of a union. `Rules::Union`.
fn read_union(
    v: &mut StructMut<'_, Json>,
    union: &'static Union,
    name: &'static str,
    dec: &mut JsonDecoder<'_>,
) -> Result<(), JsonError> {
    reset(v);
    let kind = match dec.peek_kind() {
        b't' => b'f',
        k => k,
    };
    let any = union.cases.first().is_some_and(|c| c.kind() == 0);
    if union.nullable && kind == b'n' && !any {
        dec.read_token()?;
        return Ok(());
    }
    let Some(case) = union.cases.iter().find(|c| any || c.kind() == kind) else {
        return Err(err_invalid_kind(name, dec.peek_kind()));
    };
    match case {
        Case::Field(_, i) => read_arm(v, *i, |v| read(v, dec)),
        Case::Tag(_, tag) => {
            let state = scan_discriminated_struct(dec, name, tag.name)?;
            let arm = tag
                .values
                .iter()
                .find(|(value, _)| json_key_check(&state.discriminator_value, value))
                .map_or(tag.other, |(_, i)| Some(*i));
            match arm {
                Some(i) => read_arm(v, i, |v| unmarshal_discriminated_arm(&state, dec, v)),
                None => Err(state.invalid_discriminator()),
            }
        }
        Case::Keys(_, Keys { keys, last, tries }) => {
            let data = dec.read_value()?;
            if union.nullable && data == b"null" {
                return Ok(());
            }
            let arm = json_object_has_key(data, keys).or(*last);
            if let Some(i) = arm {
                return read_arm(v, i, |v| json_ext::unmarshal_read_value(data, v));
            }
            for i in *tries {
                if read_arm(v, *i, |v| json_unmarshal_dyn(data, v, &[])).is_ok() {
                    return Ok(());
                }
            }
            Err(err_invalid_value(name, data))
        }
    }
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
/// `json_struct!("pkg" not_null Name { .. })` is `Rules::NotNull`,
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
            &$crate::frontend::json_shape::Rules::$rules($package),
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
