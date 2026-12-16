//! The fields of `core.CompilerOptions` as a list.
//!
//! PORT: Go reads the fields by reflection, or generates code for each field
//! (tsoptions/options_generated.go, ts#64457). The port reads the table of
//! their JSON form (`options_json`), which has them in Go declaration order.
// SIZE: 3 functions with code for each of the 132 fields were 33 KB.

use crate::frontend::json::json_new_decoder;
use crate::frontend::json_shape::{GO_INT, Json, SKIP, is_zero};
use crate::frontend::prelude::*;
use crate::frontend::tsoptions::CompilerOptionsValue as V;
use crate::frontend::tsoptions::{
    float_or_int32_to_flag, parse_number, parse_string, parse_string_array, parse_string_map,
    parse_tristate,
};
use goport_cell::shape::{self, Field, Mut, Ref, StructMut, View, ViewMut};

/// A field of `CompilerOptions`.
pub struct OptionField<'a> {
    options: &'a CompilerOptions,
    field: &'static Field<Json>,
    value: Ref<'a, Json>,
}

/// The exported fields, without the port's `effect`.
pub fn option_fields(options: &CompilerOptions) -> impl Iterator<Item = OptionField<'_>> {
    let View::Struct(fields) = Ref::new(options).view() else {
        unreachable!("CompilerOptions is a struct");
    };
    fields
        .fields()
        .filter(|(field, _)| field.flags & SKIP == 0)
        .map(move |(field, value)| OptionField {
            options,
            field,
            value,
        })
}

impl OptionField<'_> {
    /// The JSON name, which is the name of the option.
    pub fn name(&self) -> &'static str {
        self.field.name()
    }

    /// Go `reflect.Value.IsZero`.
    pub fn is_zero(&self) -> bool {
        is_zero(&self.value.view())
    }

    /// The field in a Go `any`.
    // PORT: Go `[]T` fields are `Option<Vec<T>>` in Rust, and `None` is an
    // empty list here, so nil and empty compare equal. Go nil and empty slices
    // differ under `reflect.DeepEqual`.
    pub fn value(&self) -> V {
        match (self.name(), self.value.view()) {
            ("paths", _) => V::Paths(self.options.paths.clone()),
            // ts#64397: Go `[]PluginImport`. Each element is its JSON form, a
            // map with "name" (Go `reflect.DeepEqual` compares the names).
            ("plugins", _) => {
                let plugins = self.options.plugins.iter().flatten().map(|plugin| {
                    let name = V::String(plugin.name.clone());
                    V::Map(IndexMap::from_iter([("name".to_string(), name)]))
                });
                V::List(plugins.collect())
            }
            (_, View::Str(text)) => V::String(text.to_string()),
            (_, View::Int(number)) => enum_value(self.value.shape().name(), number as i32),
            (_, View::Custom(tristate)) => {
                let mut text = String::new();
                tristate.write(&mut text).expect("a Tristate has a text");
                V::Tristate(match &*text {
                    "true" => Tristate::True,
                    "false" => Tristate::False,
                    _ => Tristate::Unknown,
                })
            }
            (_, View::Option(number)) if self.field.flags & GO_INT != 0 => {
                V::IntPtr(number.map(|number| match number.view() {
                    View::Int(number) => number,
                    _ => unreachable!("a Go *int"),
                }))
            }
            (_, View::Option(list)) => {
                let mut texts = Vec::new();
                if let Some(View::List(list)) = list.map(Ref::view) {
                    texts.extend(list.items().map(|item| match item.view() {
                        View::Str(text) => text.to_string(),
                        _ => unreachable!("a Go []string"),
                    }));
                }
                V::StringList(texts)
            }
            _ => unreachable!("no field has another type"),
        }
    }
}

fn fields_mut(options: &mut CompilerOptions) -> StructMut<'_, Json> {
    let ViewMut::Struct(fields) = Mut::new(options).view() else {
        unreachable!("CompilerOptions is a struct");
    };
    fields
}

/// Go generated `parseCompilerOptions`: sets the field of the option `name`
/// from a JSON value. Gives `false` when there is no such field.
pub fn parse_option_field(options: &mut CompilerOptions, name: &str, value: &V) -> bool {
    match name {
        "paths" => options.paths = parse_string_map(value),
        // PORT: Go `core.Map` keeps a nil `[]any` (`NilList`) nil.
        "plugins" => {
            let import = |plugin: &V| match plugin {
                V::Map(plugin) => PluginImport {
                    name: plugin.get("name").map(parse_string).unwrap_or_default(),
                },
                _ => PluginImport::default(),
            };
            options.plugins = match value {
                V::List(plugins) => Some(plugins.iter().map(import).collect()),
                _ => None,
            };
        }
        _ => {
            let mut fields = fields_mut(options);
            let known = |f: &Field<Json>| f.name() == name && f.flags & SKIP == 0;
            let Some(i) = fields.fields().iter().position(known) else {
                return false;
            };
            parse_field(fields.field(i), value);
        }
    }
    true
}

fn parse_field(field: Mut<'_, Json>, value: &V) {
    let shape = field.shape();
    match field.view() {
        ViewMut::Str(text) => *text = parse_string(value),
        ViewMut::Number(number) => {
            let n = match enum_parts(value) {
                Some((name, n)) if name == shape.name() => n,
                _ => float_or_int32_to_flag(value),
            };
            number.set(i64::from(n).cast_unsigned());
        }
        ViewMut::Custom(tristate) => {
            let text = match parse_tristate(value) {
                Tristate::True => "true",
                Tristate::False => "false",
                Tristate::Unknown => "null",
            };
            let read = tristate.read(&mut json_new_decoder(text.as_bytes()));
            read.expect("the text of a Tristate");
        }
        ViewMut::Option(list) if shape.inner().and_then(|list| list.inner()).is_some() => {
            let Some(texts) = parse_string_array(value) else {
                return list.clear();
            };
            let ViewMut::List(mut list) = list.get_or_default().view() else {
                unreachable!("a Go []string");
            };
            list.clear();
            for text in texts {
                if let ViewMut::Str(item) = list.push_default().view() {
                    *item = text;
                }
            }
        }
        ViewMut::Option(pointer) => {
            let Some(n) = parse_number(value) else {
                return pointer.clear();
            };
            if let ViewMut::Number(number) = pointer.get_or_default().view() {
                number.set(n.cast_unsigned());
            }
        }
        _ => unreachable!("no field has another type"),
    }
}

/// Go `mergeCompilerOptions`: copies each field of `source` that is not zero,
/// and sets the fields that are `null` in `raw` to their zero value.
pub fn merge_option_fields(
    target: &mut CompilerOptions,
    source: &CompilerOptions,
    raw: Option<&IndexMap<String, V>>,
) {
    shape::copy_fields(target, source, |field, value| {
        field.flags & SKIP == 0 && !is_zero(&value.view())
    });
    let mut fields = fields_mut(target);
    for (name, value) in raw.into_iter().flatten() {
        if value.is_nil()
            && let Some(i) = fields
                .fields()
                .iter()
                .position(|field| field.name() == name && field.flags & SKIP == 0)
        {
            fields.field(i).reset();
        }
    }
}

macro_rules! enum_options {
    ($($name:ident)*) => {
        /// The Go type name and the number of an enum value.
        fn enum_parts(value: &V) -> Option<(&'static str, i32)> {
            match value {
                $(V::$name(v) => Some((concat!("core.", stringify!($name)), v.0)),)*
                _ => None,
            }
        }

        /// The value `n` of the Go enum type `name`.
        fn enum_value(name: &str, n: i32) -> V {
            match name {
                $(concat!("core.", stringify!($name)) => V::$name($name(n)),)*
                _ => unreachable!("no option has the type {name}"),
            }
        }
    };
}

enum_options! { ScriptTarget ModuleKind ModuleResolutionKind ModuleDetectionKind JsxEmit NewLineKind }
