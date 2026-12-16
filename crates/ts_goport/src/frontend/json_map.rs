//! The JSON forms of maps: `IndexMap<String, V>` is Go
//! `collections.OrderedMap`. `FxHashMap<String, V>`, `SortedMap<String, V>`
//! and `IndexMap<K, V>` with a named key type (`JsonMapKey`) are Go
//! `map[K]V`.
//!
//! The loops see a map as `StringMap` or as a function, so each map type
//! adds only a few small functions.

use crate::frontend::json::{JsonDecoder, JsonError, JsonToken, append_json_quote};
use crate::frontend::json_ext::{GoType, unmarshal_kind_error, unmarshal_string_as};
use crate::frontend::json_shape::{self, Custom, Json, Shape, Shaped};
use goport_cell::index_map::{Entry, IndexMap};
use goport_cell::shape::{Mut, Ref, ShapeRef, View, clone_shaped};
use goport_cell::sorted_map::SortedMap;
use rustc_hash::{FxHashMap, FxHashSet};
use std::hash::Hash;

/// A type that can be the value of a map.
pub trait JsonValueType: Shaped<Json> + Default + Clone {}
impl<T: Shaped<Json> + Default + Clone> JsonValueType for T {}

/// Writes the members that `next` gives.
fn write_map<'a>(
    enc: &mut String,
    next: &mut dyn FnMut() -> Option<(&'a str, Ref<'a, Json>)>,
) -> Result<(), JsonError> {
    enc.push('{');
    let mut first = true;
    while let Some((name, value)) = next() {
        if !first {
            enc.push(',');
        }
        first = false;
        append_json_quote(enc, name);
        enc.push(':');
        match value.view() {
            // A nil Go slice.
            View::Option(None) if value.shape().inner().is_some_and(|s| s.name() == "[]") => {
                enc.push_str("[]");
            }
            _ => json_shape::write(value, enc)?,
        }
    }
    enc.push('}');
    Ok(())
}

/// A map with a string key and a value whose type is data.
trait StringMap {
    fn is_empty(&self) -> bool;
    fn clear(&mut self);
    /// The text of the key for the member name `name`.
    fn read_name(&self, name: String) -> Result<String, JsonError> {
        Ok(name)
    }
    /// The value of `key`, and whether the key is new. A new key gets the
    /// zero value.
    fn value(&mut self, key: String) -> (bool, Mut<'_, Json>);
}

// ---- Go collections.OrderedMap ----------------------------------------------

// Go: collections/ordered_map.go:263 (*OrderedMap).UnmarshalJSONFrom
fn read_ordered_map(dec: &mut JsonDecoder<'_>, map: &mut dyn StringMap) -> Result<(), JsonError> {
    match dec.read_token()? {
        // By convention, to approximate the behavior of Unmarshal itself,
        // Unmarshalers implement UnmarshalJSON([]byte("null")) as a no-op.
        JsonToken::Null => return Ok(()),
        JsonToken::BeginObject => {}
        _ => {
            return Err(JsonError::new(
                "cannot unmarshal non-object JSON value into Map",
            ));
        }
    }
    while dec.peek_kind() != b'}' {
        let mut key = String::new();
        unmarshal_string_as(dec, &mut key, "string")?;
        // As `OrderedMap.Set`: a known key keeps its place and gets the new
        // value.
        // PORT: after an error of the value, the key is in the map. No caller
        // uses a map with an error.
        let (_, mut value) = map.value(key);
        value.reset();
        json_shape::read(value, dec)?;
    }
    dec.read_token()?;
    Ok(())
}

/// The value of `key` in an `IndexMap`, and whether the key is new.
fn index_map_value<K: Hash + Eq, V: Default>(map: &mut IndexMap<K, V>, key: K) -> (bool, &mut V) {
    match map.entry(key) {
        Entry::Occupied(e) => (false, e.into_mut()),
        Entry::Vacant(e) => (true, e.insert(V::default())),
    }
}

/// A clone of `map` with little code: the values are data.
fn copy_index_map<K: Hash + Eq + Clone, V: JsonValueType>(map: &IndexMap<K, V>) -> IndexMap<K, V> {
    let mut copy = IndexMap::default();
    for (key, value) in map {
        *index_map_value(&mut copy, key.clone()).1 = clone_shaped(value);
    }
    copy
}

impl<V: JsonValueType> StringMap for IndexMap<String, V> {
    fn is_empty(&self) -> bool {
        self.is_empty()
    }
    fn clear(&mut self) {
        self.clear();
    }
    fn value(&mut self, key: String) -> (bool, Mut<'_, Json>) {
        let (new, value) = index_map_value(self, key);
        (new, Mut::new(value))
    }
}

impl<V: JsonValueType> Custom<Json> for IndexMap<String, V> {
    const NAME: &'static str = "map[string]";
    const INNER: Option<ShapeRef<Json>> = Some(V::SHAPE);

    // Go: collections.OrderedMap.MarshalJSONTo: members in insertion order.
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let mut iter = self.iter();
        write_map(enc, &mut || {
            iter.next().map(|(k, v)| (k.as_str(), Ref::new(v)))
        })
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        read_ordered_map(dec, self)
    }

    fn is_zero(&self) -> bool {
        self.is_empty()
    }

    fn copy(&self) -> Self {
        copy_index_map(self)
    }
}
goport_cell::shape_custom!(Json, {V: JsonValueType} IndexMap<String, V>);

// ---- Go map[K]V --------------------------------------------------------------

// Go v2 map arshaler (arshal_default.go:955): null sets nil; an object merges
// into the existing map (a value for a key that is already present decodes
// into the old value); a name repeated in this object is an error unless
// duplicates are allowed. A plain error of the method of `V` gets the Go type
// `V`.
// PORT: Go sets a nil map for null; the Rust zero value is an empty map.
fn read_go_map(
    dec: &mut JsonDecoder<'_>,
    map: &mut dyn StringMap,
    key_type: &'static str,
    value_type: &'static Shape,
) -> Result<(), JsonError> {
    match dec.read_token()? {
        JsonToken::Null => {
            map.clear();
            return Ok(());
        }
        JsonToken::BeginObject => {}
        // Go `newUnmarshalErrorAfterWithSkipping` skips the rest of the value
        // only with legacy semantics.
        tok => {
            return Err(unmarshal_kind_error(
                tok.kind(),
                GoType::Map(key_type, value_type),
            ));
        }
    }
    // String keys have a unique representation unless invalid UTF-8 is
    // allowed, so the map does its own duplicate check.
    if !dec.options.allow_invalid_utf8 {
        dec.disable_namespace();
    }
    let allow_dup = dec.options.allow_duplicate_names;
    // The names of this object, for a map that was not empty.
    let mut seen = (!allow_dup && !map.is_empty()).then(FxHashSet::<String>::default);
    while dec.peek_kind() != b'}' {
        let mut key = String::new();
        unmarshal_string_as(dec, &mut key, key_type)?;
        let key = map.read_name(key)?;
        let first = seen.as_mut().map(|s| s.insert(key.clone()));
        let (new, value) = map.value(key);
        if !allow_dup && !first.unwrap_or(new) {
            return Err(dec.duplicate_name_error());
        }
        json_shape::read(value, dec)?;
    }
    dec.read_token()?;
    Ok(())
}

impl<V: JsonValueType> StringMap for FxHashMap<String, V> {
    fn is_empty(&self) -> bool {
        self.is_empty()
    }
    fn clear(&mut self) {
        self.clear();
    }
    fn value(&mut self, key: String) -> (bool, Mut<'_, Json>) {
        use hashbrown::hash_map::Entry;
        let (new, value) = match self.entry(key) {
            Entry::Occupied(e) => (false, e.into_mut()),
            Entry::Vacant(e) => (true, e.insert(V::default())),
        };
        (new, Mut::new(value))
    }
}

/// Writes the members of a map in the order of the keys.
fn write_sorted(
    enc: &mut String,
    mut members: Vec<(&str, Ref<'_, Json>)>,
) -> Result<(), JsonError> {
    crate::gostd::slices::stable_sort_by(&mut members, |a, b| a.0.cmp(b.0));
    let mut iter = members.into_iter();
    write_map(enc, &mut || iter.next())
}

impl<V: JsonValueType> Custom<Json> for FxHashMap<String, V> {
    const NAME: &'static str = "map[string]";
    const INNER: Option<ShapeRef<Json>> = Some(V::SHAPE);

    // PORT: Go map order is random; the port writes the keys in sorted order.
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let mut members = Vec::new();
        for (k, v) in self {
            members.push((k.as_str(), Ref::new(v)));
        }
        write_sorted(enc, members)
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        read_go_map(dec, self, "string", &V::SHAPE)
    }

    fn is_zero(&self) -> bool {
        self.is_empty()
    }
}
goport_cell::shape_custom!(Json, {V: JsonValueType} FxHashMap<String, V>);

impl<V: JsonValueType> StringMap for SortedMap<String, V> {
    fn is_empty(&self) -> bool {
        self.is_empty()
    }
    fn clear(&mut self) {
        self.clear();
    }
    fn value(&mut self, key: String) -> (bool, Mut<'_, Json>) {
        let new = !self.contains_key(&key);
        (new, Mut::new(self.or_default(key)))
    }
}

impl<V: JsonValueType> Custom<Json> for SortedMap<String, V> {
    const NAME: &'static str = "map[string]";
    const INNER: Option<ShapeRef<Json>> = Some(V::SHAPE);

    // Go `json.Deterministic(true)`: the keys in sorted order (without it Go's
    // order is unspecified).
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let mut iter = self.iter();
        write_map(enc, &mut || {
            iter.next().map(|(k, v)| (k.as_str(), Ref::new(v)))
        })
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        read_go_map(dec, self, "string", &V::SHAPE)
    }

    fn is_zero(&self) -> bool {
        self.is_empty()
    }
}
goport_cell::shape_custom!(Json, {V: JsonValueType} SortedMap<String, V>);

/// A Go named string type that is the key of a Go `map[K]V` (lsproto
/// `DocumentUri`).
pub trait JsonMapKey: Hash + Eq + Clone + Default + 'static {
    /// The Go name of the type.
    const NAME: &'static str;
    /// `map[NAME]`
    const MAP_NAME: &'static str;
    fn text(&self) -> &str;
    fn from_text(text: String) -> Self;
    /// The Go method `UnmarshalJSONFrom` of the type: the text of the key for
    /// the member name `name`.
    fn read_name(name: String) -> Result<String, JsonError> {
        Ok(name)
    }
}

impl<K: JsonMapKey, V: JsonValueType> StringMap for IndexMap<K, V> {
    fn is_empty(&self) -> bool {
        self.is_empty()
    }
    fn clear(&mut self) {
        self.clear();
    }
    fn read_name(&self, name: String) -> Result<String, JsonError> {
        K::read_name(name)
    }
    fn value(&mut self, key: String) -> (bool, Mut<'_, Json>) {
        let (new, value) = index_map_value(self, K::from_text(key));
        (new, Mut::new(value))
    }
}

impl<K: JsonMapKey, V: JsonValueType> Custom<Json> for IndexMap<K, V> {
    const NAME: &'static str = K::MAP_NAME;
    const INNER: Option<ShapeRef<Json>> = Some(V::SHAPE);

    // Go v2 map arshaler (arshal_default.go:794).
    // PORT: members write in insertion order; Go map order is random.
    fn write(&self, enc: &mut String) -> Result<(), JsonError> {
        let mut iter = self.iter();
        write_map(enc, &mut || {
            iter.next().map(|(k, v)| (k.text(), Ref::new(v)))
        })
    }

    fn read(&mut self, dec: &mut JsonDecoder<'_>) -> Result<(), JsonError> {
        read_go_map(dec, self, K::NAME, &V::SHAPE)
    }

    fn is_zero(&self) -> bool {
        self.is_empty()
    }

    fn copy(&self) -> Self {
        copy_index_map(self)
    }
}
goport_cell::shape_custom!(Json, {K: JsonMapKey, V: JsonValueType} IndexMap<K, V>);
