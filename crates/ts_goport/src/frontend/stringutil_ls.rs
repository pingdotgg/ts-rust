//! Port of Go `stringutil/compare.go` (whole file) and
//! `stringutil/util.go:256-273` (`TruncateByRunes`) for the language service.
//!
//! PORT: Go strings can hold invalid UTF-8; Rust `&str` cannot. Go decodes
//! runes with `utf8.DecodeRuneInString`, which gives U+FFFD for an invalid
//! byte. Over a `&str` that case only happens where Go slices bytes inside a
//! rune (`HasPrefix`, `HasSuffix`), so those compare byte slices with
//! `strings::equal_fold`.

use crate::frontend::prelude::*;
use crate::gostd::{strings, unicode};

// Go: stringutil/compare.go:9 EquateStringCaseInsensitive
pub fn equate_string_case_insensitive(a: &str, b: &str) -> bool {
    // !!!
    // return a == b || strings.ToUpper(a) == strings.ToUpper(b)
    strings::equal_fold(a.as_bytes(), b.as_bytes())
}

// Go: stringutil/compare.go:15 EquateStringCaseSensitive
pub fn equate_string_case_sensitive(a: &str, b: &str) -> bool {
    a == b
}

// Go: stringutil/compare.go:19 GetStringEqualityComparer
pub fn get_string_equality_comparer(ignore_case: bool) -> fn(&str, &str) -> bool {
    if ignore_case {
        return equate_string_case_insensitive;
    }
    equate_string_case_sensitive
}

// Go: stringutil/compare.go:26 Comparison
pub type Comparison = i32;

// Go: stringutil/compare.go:29 ComparisonLessThan
pub const COMPARISON_LESS_THAN: Comparison = -1;
// Go: stringutil/compare.go:30 ComparisonEqual
pub const COMPARISON_EQUAL: Comparison = 0;
// Go: stringutil/compare.go:31 ComparisonGreaterThan
pub const COMPARISON_GREATER_THAN: Comparison = 1;

// Go: stringutil/compare.go:34 CompareStringsCaseInsensitive
pub fn compare_strings_case_insensitive(a: &str, b: &str) -> Comparison {
    if a == b {
        return COMPARISON_EQUAL;
    }
    let mut a = a;
    let mut b = b;
    loop {
        let (ca, sa) = decode_rune_in_string(a);
        let (cb, sb) = decode_rune_in_string(b);
        if sa == 0 {
            if sb == 0 {
                return COMPARISON_EQUAL;
            }
            return COMPARISON_LESS_THAN;
        }
        if sb == 0 {
            return COMPARISON_GREATER_THAN;
        }
        let lca = unicode::to_lower(ca);
        let lcb = unicode::to_lower(cb);
        if lca != lcb {
            if lca < lcb {
                return COMPARISON_LESS_THAN;
            }
            return COMPARISON_GREATER_THAN;
        }
        a = &a[sa..];
        b = &b[sb..];
    }
}

// Go: stringutil/compare.go:63 CompareStringsCaseSensitive
// PORT: Go `strings.Compare` is a byte-wise comparison, like `str::cmp`.
pub fn compare_strings_case_sensitive(a: &str, b: &str) -> Comparison {
    a.cmp(b) as Comparison
}

// Go: stringutil/compare.go:67 GetStringComparer
pub fn get_string_comparer(ignore_case: bool) -> fn(&str, &str) -> Comparison {
    if ignore_case {
        return compare_strings_case_insensitive;
    }
    compare_strings_case_sensitive
}

// Go: stringutil/compare.go:74 HasPrefix
pub fn has_prefix(s: &str, prefix: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        return s.starts_with(prefix);
    }
    if prefix.len() > s.len() {
        return false;
    }
    // PORT: Go `s[0:len(prefix)]` can end inside a rune; compare bytes.
    strings::equal_fold(&s.as_bytes()[0..prefix.len()], prefix.as_bytes())
}

// Go: stringutil/compare.go:84 HasSuffix
pub fn has_suffix(s: &str, suffix: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        return s.ends_with(suffix);
    }
    if suffix.len() > s.len() {
        return false;
    }
    // PORT: Go `s[len(s)-len(suffix):]` can start inside a rune; compare bytes.
    strings::equal_fold(&s.as_bytes()[s.len() - suffix.len()..], suffix.as_bytes())
}

// Go: stringutil/compare.go:94 HasPrefixAndSuffixWithoutOverlap
pub fn has_prefix_and_suffix_without_overlap(
    s: &str,
    prefix: &str,
    suffix: &str,
    case_sensitive: bool,
) -> bool {
    if prefix.len() + suffix.len() > s.len() {
        return false;
    }

    has_prefix(s, prefix, case_sensitive) && has_suffix(s, suffix, case_sensitive)
}

// Go: stringutil/compare.go:102 CompareStringsCaseInsensitiveThenSensitive
pub fn compare_strings_case_insensitive_then_sensitive(a: &str, b: &str) -> Comparison {
    let cmp = compare_strings_case_insensitive(a, b);
    if cmp != COMPARISON_EQUAL {
        return cmp;
    }
    compare_strings_case_sensitive(a, b)
}

// Go: stringutil/compare.go:121 CompareStringsCaseInsensitiveEslintCompatible
/// CompareStringsCaseInsensitiveEslintCompatible performs a case-insensitive comparison
/// using toLowerCase() instead of toUpperCase() for ESLint compatibility.
///
/// `CompareStringsCaseInsensitive` transforms letters to uppercase for unicode reasons,
/// while eslint's `sort-imports` rule transforms letters to lowercase. Which one you choose
/// affects the relative order of letters and ASCII characters 91-96, of which `_` is a
/// valid character in an identifier. So if we used `CompareStringsCaseInsensitive` for
/// import sorting, TypeScript and eslint would disagree about the correct case-insensitive
/// sort order for `__String` and `Foo`. Since eslint's whole job is to create consistency
/// by enforcing nitpicky details like this, it makes way more sense for us to just adopt
/// their convention so users can have auto-imports without making eslint angry.
pub fn compare_strings_case_insensitive_eslint_compatible(a: &str, b: &str) -> Comparison {
    if a == b {
        return COMPARISON_EQUAL;
    }
    let a = strings::to_lower(a);
    let b = strings::to_lower(b);
    compare_strings_case_sensitive(&a, &b)
}

// Go: stringutil/util.go:256 TruncateByRunes
pub fn truncate_by_runes(str: &str, max_length: i32) -> String {
    if (str.len() as i32) < max_length {
        return str.to_string();
    }
    if max_length <= 0 {
        return String::new();
    }
    let mut rune_count: i32 = 0;
    // Go: for i := range str (byte index of each rune start)
    for (i, _) in str.char_indices() {
        rune_count += 1;
        if rune_count > max_length {
            return str[..i].to_string();
        }
    }
    str.to_string()
}

// ---------------------------------------------------------------------------
// Go standard library helper (`unicode/utf8`).
// ---------------------------------------------------------------------------

/// Go `utf8.DecodeRuneInString` on a valid `&str`: `(RuneError, 0)` when empty.
fn decode_rune_in_string(s: &str) -> (char, usize) {
    match s.chars().next() {
        Some(c) => (c, c.len_utf8()),
        None => (char::REPLACEMENT_CHARACTER, 0),
    }
}
