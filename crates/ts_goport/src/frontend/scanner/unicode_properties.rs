//! Port of `scanner/unicodeproperties.go`: the Unicode property names and
//! values that regular expression `\p{...}` escapes accept.

use crate::frontend::prelude::*;
use goport_cell::once::LazyLock;
use goport_util::packed::{self, Reader};

// PORT: Go builds these as `map[string]string` and `collections.Set[string]`
// package vars. Rust keeps them as lists in Go source order and looks them up
// with the functions below. Lookups only happen on `\p{...}` escapes. The
// spelling-suggestion callers do not depend on order.

/// The lists of `unicode_property_names.rs`.
pub struct PropertyNames {
    pub binary: Vec<&'static str>,
    pub script: Vec<&'static str>,
    pub general_category: Vec<&'static str>,
}

/// build.rs packs the lists. The first `\p{...}` escape unpacks them.
pub static PROPERTY_NAMES: LazyLock<PropertyNames> = LazyLock::new(|| {
    let mut r = Reader(packed::unpack_bytes(packed::PROPERTY_NAMES).leak());
    let mut names = || (0..r.int()).map(|_| r.text()).collect();
    PropertyNames {
        binary: names(),
        script: names(),
        general_category: names(),
    }
});

// Go: scanner/unicodeproperties.go:7 nonBinaryUnicodeProperties
/// Table 66: Non-binary Unicode property aliases and their canonical property names
/// https://tc39.es/ecma262/#table-nonbinary-unicode-properties
pub static NON_BINARY_UNICODE_PROPERTIES: &[(&str, &str)] = &[
    ("General_Category", "General_Category"),
    ("gc", "General_Category"),
    ("Script", "Script"),
    ("sc", "Script"),
    ("Script_Extensions", "Script_Extensions"),
    ("scx", "Script_Extensions"),
];

// PORT: Go `nonBinaryUnicodeProperties[name]`. A missing key gives "", the
// Go zero value.
pub fn non_binary_unicode_property(name: &str) -> &'static str {
    NON_BINARY_UNICODE_PROPERTIES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map_or("", |(_, canonical)| canonical)
}

// Go: scanner/unicodeproperties.go:55 binaryUnicodePropertiesOfStrings
/// Table 68: Binary Unicode properties of strings
/// https://tc39.es/ecma262/#table-binary-unicode-properties-of-strings
pub static BINARY_UNICODE_PROPERTIES_OF_STRINGS: &[&str] = &[
    "Basic_Emoji",
    "Emoji_Keycap_Sequence",
    "RGI_Emoji_Modifier_Sequence",
    "RGI_Emoji_Flag_Sequence",
    "RGI_Emoji_Tag_Sequence",
    "RGI_Emoji_ZWJ_Sequence",
    "RGI_Emoji",
];

// Go: scanner/unicodeproperties.go:139 valuesOfNonBinaryUnicodeProperties
// PORT: Go map lookup. `None` is the nil set that Go returns for a missing key.
pub fn values_of_non_binary_unicode_properties(
    property_name: &str,
) -> Option<&'static [&'static str]> {
    match property_name {
        "General_Category" => Some(&PROPERTY_NAMES.general_category),
        "Script" => Some(&PROPERTY_NAMES.script),
        // The Script_Extensions property of a character contains one or more Script values.
        // See https://www.unicode.org/reports/tr24/#Script_Extensions
        // Here, since each Unicode property value expression only allows a single value,
        // its values can be considered the same as those of the Script property.
        "Script_Extensions" => Some(&PROPERTY_NAMES.script),
        _ => None,
    }
}
