//! The parts of Go `internal/module`, `internal/core`, `internal/stringutil`
//! and `internal/outputpaths` that modulespecifiers uses.

use crate::prelude::*;

pub use crate::frontend::module::{
    Pattern, get_conditions, get_package_name_from_types_package_name,
    is_applicable_versioned_types_key, match_pattern_or_exact, try_get_js_extension_for_file,
    try_parse_patterns,
};
pub use crate::frontend::outputpaths::{
    OutputPathsHost, get_output_declaration_file_name_worker, get_output_js_file_name_worker,
};

// Go: core/core.go:714 IndexAfter
pub fn index_after(s: &str, pattern: &str, start_index: usize) -> isize {
    match s.get(start_index..).and_then(|rest| rest.find(pattern)) {
        None => -1,
        Some(matched) => (matched + start_index) as isize,
    }
}

// Go: core/core.go:862 CompareBooleans
// CompareBooleans treats true as greater than false.
pub fn compare_booleans(a: bool, b: bool) -> i32 {
    if a && !b {
        1
    } else if !a && b {
        -1
    } else {
        0
    }
}

// Go: stringutil/compare.go:74 HasPrefix
// PORT: compares the Go bytes of the port forms (see
// `scanner_util::GO_STRING_MARKER`).
pub fn has_prefix(s: &str, prefix: &str, case_sensitive: bool) -> bool {
    let (s, prefix) = (go_string_bytes(s), go_string_bytes(prefix));
    if case_sensitive {
        return s.starts_with(&prefix);
    }
    if prefix.len() > s.len() {
        return false;
    }
    s[..prefix.len()].eq_ignore_ascii_case(&prefix)
}

// Go: stringutil/compare.go:84 HasSuffix
// PORT: see `has_prefix`.
pub fn has_suffix(s: &str, suffix: &str, case_sensitive: bool) -> bool {
    let (s, suffix) = (go_string_bytes(s), go_string_bytes(suffix));
    if case_sensitive {
        return s.ends_with(&suffix);
    }
    if suffix.len() > s.len() {
        return false;
    }
    s[s.len() - suffix.len()..].eq_ignore_ascii_case(&suffix)
}
// PORT: Go uses strings.EqualFold (Unicode simple folding). This compares
// ASCII case only, which matches for the ASCII paths in practice.

// Go: stringutil/compare.go:94 HasPrefixAndSuffixWithoutOverlap
pub fn has_prefix_and_suffix_without_overlap(
    s: &str,
    prefix: &str,
    suffix: &str,
    case_sensitive: bool,
) -> bool {
    if go_len(prefix) + go_len(suffix) > go_len(s) {
        return false;
    }
    has_prefix(s, prefix, case_sensitive) && has_suffix(s, suffix, case_sensitive)
}
