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

/// Go `strings.Index` and `bytes.Index` for a needle of more than one byte.
#[cfg(not(target_family = "wasm"))]
pub use memchr::memmem;
#[cfg(target_family = "wasm")]
pub use small_memmem as memmem;

/// The part of `memchr::memmem` that the port uses, for wasm: `memchr` for the
/// first byte and a compare. The crate picks one of its searches for each
/// needle, which is 3 KB of code. Without SIMD it is not faster for the short
/// texts here.
#[cfg(any(test, target_family = "wasm"))]
pub mod small_memmem {
    /// A needle to find in more than one text.
    pub struct Finder<'n>(&'n [u8]);

    impl<'n> Finder<'n> {
        pub fn new<B: ?Sized + AsRef<[u8]>>(needle: &'n B) -> Self {
            Self(needle.as_ref())
        }

        pub fn find(&self, text: &[u8]) -> Option<usize> {
            find(text, self.0)
        }
    }

    pub fn find(text: &[u8], needle: &[u8]) -> Option<usize> {
        let Some(&first) = needle.first() else {
            return Some(0);
        };
        let mut from = 0;
        loop {
            let at = from + memchr::memchr(first, &text[from..])?;
            if text[at..].starts_with(needle) {
                return Some(at);
            }
            from = at + 1;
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

#[cfg(test)]
mod tests {
    use super::{memmem, small_memmem};

    /// All texts of `a` and `b` with at most `len` bytes.
    fn texts(len: u32) -> impl Iterator<Item = Vec<u8>> {
        (0..=len).flat_map(|n| {
            (0..1u32 << n).map(move |bits| (0..n).map(|i| b'a' + (bits >> i & 1) as u8).collect())
        })
    }

    #[test]
    fn small_memmem_finds_what_memmem_finds() {
        for needle in texts(4) {
            let (small, finder) = (
                small_memmem::Finder::new(&needle),
                memmem::Finder::new(&needle),
            );
            for text in texts(8) {
                assert_eq!(small.find(&text), finder.find(&text), "{needle:?} {text:?}");
            }
        }
    }
}
