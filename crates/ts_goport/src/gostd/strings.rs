//! Go `strings` functions on the simple case mappings of `unicode.rs`.
//!
//! PORT: Rust `str::to_lowercase` and `char::to_uppercase` are full mappings:
//! U+0130 lowers to two chars, and a final sigma to U+03C2. Go maps each rune
//! on its own. One caller of the Rust functions also puts their tables in the
//! binary (27 KB).

use super::unicode;
use crate::scanner_util::go_map_runes;

// Go: strings/strings.go:743 ToLower
/// ToLower returns s with all Unicode letters mapped to their lower case.
/// `s` is the port form of a Go string (see `GO_STRING_MARKER`).
pub fn to_lower(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    go_map_runes(s, unicode::to_lower)
}

// Go: strings/strings.go:702 ToUpper
/// ToUpper returns s with all Unicode letters mapped to their upper case.
pub fn to_upper(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_uppercase();
    }
    go_map_runes(s, unicode::to_upper)
}

// Go: strings/strings.go:1242 EqualFold
/// EqualFold reports whether s and t, interpreted as UTF-8 strings, are equal
/// under simple Unicode case-folding.
pub fn equal_fold(s: &[u8], t: &[u8]) -> bool {
    // PERF: most strings are ASCII.
    s.eq_ignore_ascii_case(t)
        || !(s.is_ascii() && t.is_ascii()) && equal_fold_runes(runes(s), runes(t))
}

/// `equal_fold` on the runes of two strings.
pub fn equal_fold_runes(
    s: impl IntoIterator<Item = char>,
    t: impl IntoIterator<Item = char>,
) -> bool {
    let (mut s, mut t) = (s.into_iter(), t.into_iter());
    loop {
        match (s.next(), t.next()) {
            (None, None) => return true,
            (Some(sr), Some(tr)) if unicode::equal_fold(sr, tr) => {}
            _ => return false,
        }
    }
}

/// The runes of `bytes`: U+FFFD for each byte that is not valid UTF-8.
fn runes(bytes: &[u8]) -> impl Iterator<Item = char> {
    bytes.utf8_chunks().flat_map(|chunk| {
        let invalid = chunk.invalid().iter();
        let invalid = invalid.map(|_| char::REPLACEMENT_CHARACTER);
        chunk.valid().chars().chain(invalid)
    })
}
