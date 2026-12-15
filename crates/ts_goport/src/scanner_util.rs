//! Port of the scanner, stringutil and core text helpers that the pinned
//! typescript-go binder and checker call:
//! `scanner/scanner.go`, `scanner/utilities.go`, `stringutil/util.go`,
//! `stringutil/identifier.go`, `stringutil/js_case.go` (plus the generated
//! Unicode tables at the end of this file) and a few `core/core.go` helpers.
//!
//! Full tokenization (Go `Scanner.Scan`) uses the Go scanner port
//! (`frontend::scanner::Scanner`), through
//! `frontend::scanner::scanner_ls::get_scanner_for_source_file`.
//!
//! Go `rune` ports to `char` where the value is a real code point. Go strings
//! that hold WTF-8 lone-surrogate sentinels cannot exist in a Rust `&str`, so
//! the surrogate helpers take `u32` code points.

use std::borrow::Cow;
use std::sync::LazyLock;

use crate::frontend::scanner::scanner_ls::get_scanner_for_source_file;
use crate::prelude::*;
use goport_util::packed;

// ---------------------------------------------------------------------------
// Go `unicode/utf8` helpers (private).
// ---------------------------------------------------------------------------

/// Go `utf8.DecodeRuneInString(text[pos:])`. Returns `(RuneError, 0)` at the
/// end of the text and `(RuneError, 1)` when `pos` is not a char boundary.
fn decode_rune_at(text: &str, pos: usize) -> (char, usize) {
    if pos >= text.len() {
        return (char::REPLACEMENT_CHARACTER, 0);
    }
    match text.get(pos..).and_then(|rest| rest.chars().next()) {
        Some(ch) => (ch, ch.len_utf8()),
        None => (char::REPLACEMENT_CHARACTER, 1),
    }
}

/// Go `utf8.DecodeLastRuneInString(text[:end])`.
fn decode_last_rune_before(text: &str, end: usize) -> (char, usize) {
    if end == 0 {
        return (char::REPLACEMENT_CHARACTER, 0);
    }
    match text
        .get(..end)
        .and_then(|prefix| prefix.chars().next_back())
    {
        Some(ch) => (ch, ch.len_utf8()),
        None => (char::REPLACEMENT_CHARACTER, 1),
    }
}

/// The generated tables of `identifier_tables.rs` and `js_case_tables.rs`,
/// which `parts/goport_util/build.rs` packs: 32 KB as statics, 4 KB packed. The
/// first identifier with a non-ASCII character unpacks them.
struct CodePointTables {
    /// Go `unicodeESNextIdentifierStart`, `unicodeESNextIdentifierPart`,
    /// `unicodeCasedRanges` and `unicodeCaseIgnorableRanges`: sorted ranges
    /// (first, last).
    identifier_start: Vec<(u32, u32)>,
    identifier_part: Vec<(u32, u32)>,
    cased: Vec<(u32, u32)>,
    case_ignorable: Vec<(u32, u32)>,
    /// `js_case_tables::CASE_RANGES` and `SPECIAL_CASE_MAPPINGS`.
    case_ranges: Vec<(u32, u32, i32, i32)>,
    special_case_mappings: Vec<(u32, &'static str, &'static str)>,
}

static CODE_POINT_TABLES: LazyLock<CodePointTables> = LazyLock::new(|| {
    let reader = &mut packed::Reader(packed::unpack_bytes(packed::SCANNER_TABLES).leak());
    CodePointTables {
        identifier_start: reader.ranges(),
        identifier_part: reader.ranges(),
        cased: reader.ranges(),
        case_ignorable: reader.ranges(),
        case_ranges: reader
            .ranges()
            .into_iter()
            .map(|(lo, hi)| (lo, hi, reader.signed(), reader.signed()))
            .collect(),
        special_case_mappings: (0..reader.int())
            .map(|_| (reader.int(), reader.text(), reader.text()))
            .collect(),
    }
});

/// Go `unicode.Is(table, ch)` for a table of `CODE_POINT_TABLES`.
fn unicode_is(table: &[(u32, u32)], ch: char) -> bool {
    let next = table.partition_point(|&(first, _)| first <= ch as u32);
    next > 0 && ch as u32 <= table[next - 1].1
}

/// Go `unicode.ToLower(ch)` (simple case mapping).
// PORT: Rust only exposes full case mapping; when it yields several chars
// (only U+0130) Go's simple mapping equals the first one.
// PERF: an ASCII char maps with a table-free test; `to_lowercase` looks up
// the Unicode tables.
fn unicode_to_lower(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_lowercase();
    }
    ch.to_lowercase().next().unwrap_or(ch)
}

/// Go `unicode.ToUpper(ch)` (simple case mapping).
fn unicode_to_upper(ch: char) -> char {
    let mut upper = ch.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => ch,
    }
}

/// Go `strings.EqualFold(a, b)` on the runes of two strings. Go reads each
/// invalid byte as U+FFFD (see `go_runes`).
// PORT: approximates Go simple case folding with single-char lower/upper maps.
fn equal_fold(a: &[char], b: &[char]) -> bool {
    let mut left = a.iter().copied();
    let mut right = b.iter().copied();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                if x == y
                    || unicode_to_lower(x) == unicode_to_lower(y)
                    || unicode_to_upper(x) == unicode_to_upper(y)
                {
                    continue;
                }
                return false;
            }
            _ => return false,
        }
    }
}

// ---------------------------------------------------------------------------
// stringutil/util.go
// ---------------------------------------------------------------------------

// Go: stringutil/util.go:12 IsWhiteSpaceLike
pub fn is_white_space_like(ch: char) -> bool {
    is_white_space_single_line(ch) || is_line_break(ch)
}

// Go: stringutil/util.go:16 IsWhiteSpaceSingleLine
pub fn is_white_space_single_line(ch: char) -> bool {
    // Note: nextLine is in the Zs space, and should be considered to be a whitespace.
    // It is explicitly not a line-break as it isn't in the exact set specified by EcmaScript.
    matches!(
        ch,
        ' '          // space
        | '\t'       // tab
        | '\u{000B}' // verticalTab
        | '\u{000C}' // formFeed
        | '\u{0085}' // nextLine
        | '\u{00A0}' // nonBreakingSpace
        | '\u{1680}' // ogham
        | '\u{2000}' // enQuad
        | '\u{2001}' // emQuad
        | '\u{2002}' // enSpace
        | '\u{2003}' // emSpace
        | '\u{2004}' // threePerEmSpace
        | '\u{2005}' // fourPerEmSpace
        | '\u{2006}' // sixPerEmSpace
        | '\u{2007}' // figureSpace
        | '\u{2008}' // punctuationEmSpace
        | '\u{2009}' // thinSpace
        | '\u{200A}' // hairSpace
        | '\u{200B}' // zeroWidthSpace
        | '\u{202F}' // narrowNoBreakSpace
        | '\u{205F}' // mathematicalSpace
        | '\u{3000}' // ideographicSpace
        | '\u{FEFF}' // byteOrderMark
    )
}

// Go: stringutil/util.go:49 IsLineBreak
pub fn is_line_break(ch: char) -> bool {
    // ES5 7.3:
    // The ECMAScript line terminator characters are listed in Table 3.
    //     Table 3: Line Terminator Characters
    //     Code Unit Value     Name                    Formal Name
    //     \u000A              Line Feed               <LF>
    //     \u000D              Carriage Return         <CR>
    //                    Line separator          <LS>
    //                    Paragraph separator     <PS>
    // Only the characters in Table 3 are treated as line terminators. Other new line or line
    // breaking characters are treated as white space but not as line terminators.
    matches!(
        ch,
        '\n'         // lineFeed
        | '\r'       // carriageReturn
        | '\u{2028}' // lineSeparator
        | '\u{2029}' // paragraphSeparator
    )
}

// Go: stringutil/util.go:71 IsDigit
pub fn is_digit(ch: char) -> bool {
    ('0'..='9').contains(&ch)
}

// Go: stringutil/util.go:75 IsOctalDigit
pub fn is_octal_digit(ch: char) -> bool {
    ('0'..='7').contains(&ch)
}

// Go: stringutil/util.go:79 IsHexDigit
pub fn is_hex_digit(ch: char) -> bool {
    ('0'..='9').contains(&ch) || ('A'..='F').contains(&ch) || ('a'..='f').contains(&ch)
}

// Go: stringutil/util.go:83 IsASCIILetter
pub fn is_ascii_letter(ch: char) -> bool {
    ('A'..='Z').contains(&ch) || ('a'..='z').contains(&ch)
}

// Go: stringutil/util.go:222 StripQuotes
pub fn strip_quotes(name: &str) -> String {
    if name.len() < 2 {
        return name.to_string();
    }
    let (first_char, _) = decode_rune_at(name, 0);
    let (last_char, _) = decode_last_rune_before(name, name.len());
    if first_char == last_char && (first_char == '\'' || first_char == '"' || first_char == '`') {
        return name[1..name.len() - 1].to_string();
    }
    name.to_string()
}

// Go: stringutil/util.go:240 UnquoteString
pub fn unquote_string(str: &str) -> String {
    // strconv.Unquote is insufficient as that only handles a single character inside single quotes, as those are character literals in go
    let inner = strip_quotes(str);
    // In strada we do str.replace(/\\./g, s => s.substring(1)) - which is to say, replace all backslash-something with just something
    // That's replicated here faithfully, but it seems wrong! This should probably be an actual unquote operation?
    // PORT: Go uses regexp `\\.` (`.` does not match '\n'); this loop is the
    // same leftmost, non-overlapping replacement.
    let mut result = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if next != '\n' {
                    result.push(next);
                    chars.next();
                    continue;
                }
            }
        }
        result.push(ch);
    }
    result
}

// Go string helpers: `gostring.rs` in goport_util.
pub use goport_util::scanner_util::*;

// ---------------------------------------------------------------------------
// stringutil/identifier.go
// ---------------------------------------------------------------------------

// Go: stringutil/identifier.go:8 IsUnicodeIdentifierStart
// IsUnicodeIdentifierStart reports whether ch may begin an ECMAScript
// identifier, i.e. whether it has the Unicode ID_Start (or Other_ID_Start)
// property.
pub fn is_unicode_identifier_start(ch: char) -> bool {
    unicode_is(&CODE_POINT_TABLES.identifier_start, ch)
}

// Go: stringutil/identifier.go:15 IsUnicodeIdentifierPart
// IsUnicodeIdentifierPart reports whether ch may appear after the first
// character of an ECMAScript identifier, i.e. whether it has the Unicode
// ID_Continue (or Other_ID_Continue) property, which also includes ID_Start.
pub fn is_unicode_identifier_part(ch: char) -> bool {
    unicode_is(&CODE_POINT_TABLES.identifier_part, ch)
}

// ---------------------------------------------------------------------------
// stringutil/js_case.go
// ---------------------------------------------------------------------------

// Go stringutil/js_case_generated.go specialCasingMappings, in less space.
// crates/ts_goport/scripts/gen-js-case-tables.py writes it.
mod js_case_tables;

use js_case_tables::{FINAL_SIGMA, UPPER_LOWER};

/// The lower or the upper case of a code point in Go `specialCasingMappings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseMapping {
    Char(char),
    Str(&'static str),
}

impl CaseMapping {
    fn push_to(self, builder: &mut String) {
        match self {
            CaseMapping::Char(ch) => builder.push(ch),
            CaseMapping::Str(text) => builder.push_str(text),
        }
    }
}

/// Go `specialCasingMappings[r]`: `(lower, upper)`.
// PORT: Go keeps one map of strings. The port keeps the one to one mappings
// as runs (`case_ranges`), the others as strings, and the one conditional
// mapping (`conditionalLower`, Final_Sigma) as `FINAL_SIGMA`.
fn special_casing_mapping(r: char) -> Option<(CaseMapping, CaseMapping)> {
    let code = r as u32;
    let ranges = &CODE_POINT_TABLES.case_ranges;
    let index = ranges.partition_point(|&(_, hi, _, _)| hi < code);
    if let Some(&(lo, _, lower, upper)) = ranges.get(index)
        && lo <= code
    {
        let (lower, upper) = if lower == UPPER_LOWER {
            (lo + ((code - lo) | 1), lo + ((code - lo) & !1))
        } else {
            (
                code.wrapping_add_signed(lower),
                code.wrapping_add_signed(upper),
            )
        };
        // case_tables_hold_go_special_casing_mappings checks that every run
        // maps to valid chars.
        let mapping =
            |code| CaseMapping::Char(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
        return Some((mapping(lower), mapping(upper)));
    }
    let special = &CODE_POINT_TABLES.special_case_mappings;
    let index = special.binary_search_by_key(&code, |entry| entry.0).ok()?;
    let (_, lower, upper) = special[index];
    Some((CaseMapping::Str(lower), CaseMapping::Str(upper)))
}

// Go: stringutil/js_case.go:9 ToLowerJS
pub fn to_lower_js(str: &str) -> String {
    if let Some(ascii) = to_lower_ascii(str) {
        return ascii;
    }

    let mut builder = String::with_capacity(str.len());
    // casedBefore tracks whether the most recent non-Case_Ignorable code point is
    // "cased", which is the backward half of the Final_Sigma context. We
    // accumulate it as we stream so we never have to scan (or decode) backwards.
    let mut cased_before = false;
    let mut i = 0usize;
    while i < str.len() {
        let (code, size) = decode_js_string_rune(&str[i..]);
        i += size as usize;
        // PORT: a non-surrogate rune from `decode_js_string_rune` is always a
        // valid `char`; the Go body works on `rune` directly.
        let r = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
        if is_surrogate(code) {
            // A lone surrogate has no case mapping; preserve it verbatim, matching
            // String.prototype.toLowerCase.
            builder.push_str(&encode_js_string_rune(code));
        } else if let Some((lower, _upper)) = special_casing_mapping(r) {
            if r == FINAL_SIGMA.0 && is_final_sigma_context(cased_before, str, i) {
                builder.push(FINAL_SIGMA.1);
            } else {
                lower.push_to(&mut builder);
            }
        } else {
            // PORT: keeps the U+FDD0 escape (see GO_STRING_MARKER).
            push_js_string_rune(&mut builder, code);
        }
        if !is_unicode_case_ignorable(r) {
            cased_before = is_sigma_cased(r);
        }
    }
    builder
}

// Go: stringutil/js_case.go:44 ToUpperJS
pub fn to_upper_js(str: &str) -> String {
    if let Some(ascii) = to_upper_ascii(str) {
        return ascii;
    }

    let mut builder = String::with_capacity(str.len());
    let mut i = 0usize;
    while i < str.len() {
        let (code, size) = decode_js_string_rune(&str[i..]);
        let size = size as usize;
        // PORT: a non-surrogate rune is always a valid `char` (see to_lower_js).
        let r = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
        if is_surrogate(code) {
            // A lone surrogate has no case mapping; preserve it verbatim, matching
            // String.prototype.toUpperCase.
            builder.push_str(&str[i..i + size]);
        } else if let Some((_lower, upper)) = special_casing_mapping(r) {
            upper.push_to(&mut builder);
        } else {
            // PORT: keeps the U+FDD0 escape (see GO_STRING_MARKER).
            push_js_string_rune(&mut builder, code);
        }
        i += size;
    }

    builder
}

// Go: stringutil/js_case.go:69 toLowerASCII
fn to_lower_ascii(str: &str) -> Option<String> {
    let mut needs_mapping = false;
    for &ch in str.as_bytes() {
        if ch >= 0x80 {
            return None;
        }
        needs_mapping = needs_mapping || (b'A' <= ch && ch <= b'Z');
    }
    if !needs_mapping {
        return Some(str.to_string());
    }
    Some(str.to_ascii_lowercase())
}

// Go: stringutil/js_case.go:91 toUpperASCII
fn to_upper_ascii(str: &str) -> Option<String> {
    let mut needs_mapping = false;
    for &ch in str.as_bytes() {
        if ch >= 0x80 {
            return None;
        }
        needs_mapping = needs_mapping || (b'a' <= ch && ch <= b'z');
    }
    if !needs_mapping {
        return Some(str.to_string());
    }
    Some(str.to_ascii_uppercase())
}

// Go: stringutil/js_case.go:135 isFinalSigmaContext
// isFinalSigmaContext reports whether a sigma at the current position is in
// Final_Sigma context: it is preceded by a cased code point and not followed by
// one. casedBefore carries the backward half; afterOffset is the byte offset
// just past the sigma, from which we scan forward.
fn is_final_sigma_context(cased_before: bool, str: &str, after_offset: usize) -> bool {
    cased_before && !has_sigma_cased_after(str, after_offset)
}

// Go: stringutil/js_case.go:139 hasSigmaCasedAfter
fn has_sigma_cased_after(str: &str, start: usize) -> bool {
    let mut i = start;
    while i < str.len() {
        let (code, size) = decode_js_string_rune(&str[i..]);
        i += size as usize;
        // PORT: a lone surrogate becomes U+FFFD, which is neither case
        // ignorable nor cased, the same as the surrogate rune in Go.
        let r = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
        if is_unicode_case_ignorable(r) {
            continue;
        }
        return is_sigma_cased(r);
    }
    false
}

// Go: stringutil/js_case.go:151 isSigmaCased
fn is_sigma_cased(r: char) -> bool {
    unicode_is(&CODE_POINT_TABLES.cased, r)
}

// Go: stringutil/js_case.go:155 isUnicodeCaseIgnorable
fn is_unicode_case_ignorable(r: char) -> bool {
    unicode_is(&CODE_POINT_TABLES.case_ignorable, r)
}

// ---------------------------------------------------------------------------
// core/core.go
// ---------------------------------------------------------------------------

// Go: core/core.go:428 ComputeECMALineStarts
// PORT: Go `ECMALineStarts` ([]TextPos) -> `Vec<i32>`; `ComputeECMALineStartsSeq`
// is inlined.
pub fn compute_ecma_line_starts(text: &str) -> Vec<i32> {
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(memchr::memchr_iter(b'\n', bytes).count() + 1);
    let mut line_start = 0usize;
    // The `\n` of a `\r\n` pair, which the `\r` already counted.
    let mut skip_lf_at = usize::MAX;
    // Line breaks are `\n`, `\r`, U+2028 (E2 80 A8) and U+2029 (E2 80 A9).
    // 0xE2 is never a UTF-8 continuation byte, so each hit starts a char.
    for i in memchr::memchr3_iter(b'\n', b'\r', 0xE2, bytes) {
        let next = match bytes[i] {
            b'\n' if i == skip_lf_at => continue,
            b'\n' => i + 1,
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                skip_lf_at = i + 1;
                i + 2
            }
            b'\r' => i + 1,
            _ if bytes.get(i + 1) == Some(&0x80)
                && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9)) =>
            {
                i + 3
            }
            _ => continue,
        };
        result.push(line_start as i32);
        line_start = next;
    }
    result.push(line_start as i32);
    result
}

// Go: core/core.go:484 UTF16Len
// UTF16Len returns the number of UTF-16 code units needed to
// represent the given UTF-8 encoded string.
// PORT: `s` is the port form of a Go string. Each unit counts as its Go bytes
// do (see `GoUnit::go_utf16_len`).
pub fn utf16_len(s: &str) -> i32 {
    // Fast path: scan for non-ASCII bytes. For ASCII-only strings,
    // each byte is one UTF-16 code unit, so we can return len(s) directly.
    for (i, &b) in s.as_bytes().iter().enumerate() {
        if b >= 0x80 {
            // Found non-ASCII; count the ASCII prefix, then decode the rest.
            let mut n = i as i32;
            let rest = &s[i..];
            let mut chars = rest.char_indices();
            while let Some((j, r)) = chars.next() {
                if r != GO_STRING_MARKER {
                    n += r.len_utf16() as i32;
                    continue;
                }
                let (unit, size) = go_unit_at(rest, j);
                n += unit.go_utf16_len() as i32;
                if size > r.len_utf8() {
                    // Skip the second char of the unit.
                    chars.next();
                }
            }
            return n;
        }
    }
    s.len() as i32
}

/// Go `core.UTF16Len(s[start:end])`. Go slices bytes, so the range can cut a
/// char at either end. Go `range` reads each byte of a cut char as one
/// RuneError, which is one UTF-16 unit, and the whole chars count as
/// `utf16_len` counts them. So a range inside one char counts
/// `end - start`. `start` must be at most `end` and `s.len()`; a byte past
/// the end of `s` also counts 1.
// PORT: `s` is the port form (see `GO_STRING_MARKER`). An edge `k` bytes
// into a unit of `g` Go bytes is Go offset `min(k, g)` in the unit, as
// `go_byte_offset` maps it. So a cut start counts the `g - k` Go bytes
// that are left, and a cut end counts `k` bytes, or the whole unit when
// `k >= g`.
// PERF: source map ranges are mostly ASCII. `go_unit_cut_at` returns after
// one compare at an ASCII byte, `is_ascii` checks a word at a time, and for
// ASCII the result is the byte length.
pub fn utf16_len_of_range(s: &str, start: usize, end: usize) -> i32 {
    let past = end.saturating_sub(s.len());
    let end = end - past;
    let mut n = past;
    let mut head = start;
    if let Some((at, unit, size)) = go_unit_cut_at(s, start) {
        let (k, g) = (start - at, unit.go_len());
        if end < at + size {
            // The range is inside the unit, after its first Go byte: each
            // Go byte is one RuneError.
            return (n + (end - at).min(g).saturating_sub(k.min(g))) as i32;
        }
        n += g.saturating_sub(k);
        head = at + size;
    }
    let mut tail = end;
    if let Some((at, unit, _)) = go_unit_cut_at(s, end) {
        let (k, g) = (end - at, unit.go_len());
        n += if k < g { k } else { unit.go_utf16_len() };
        tail = at;
    }
    let whole = &s[head..tail];
    let n = n as i32;
    if whole.is_ascii() {
        n + whole.len() as i32
    } else {
        n + utf16_len(whole)
    }
}

// Go: core/core.go:582 GetSpellingSuggestion
// Given a name and a list of candidates, returns the candidate whose name is
// closest to `name`, or `T::default()` (Go zero value) when none is close
// enough.
// PORT: Go `iter.Seq[T]` -> `IntoIterator`; `getName(T)` -> `FnMut(&T)`.
// Names are port forms (see `GO_STRING_MARKER`). Go counts their bytes
// (`go_len`) and runes (`go_runes`, where each invalid byte is U+FFFD).
// PERF: `get_name` returns any string type (`S`), so a caller whose names are
// already stored (such as `&'static str`) makes no `String` per candidate.
pub fn get_spelling_suggestion<T: Clone + Default, S: AsRef<str>>(
    name: &str,
    candidates: impl IntoIterator<Item = T>,
    get_name: impl FnMut(&T) -> S,
    compare: impl FnMut(&T, &T) -> i32,
) -> T {
    get_spelling_suggestion_unexported(
        name, candidates, get_name, compare, 0, /*maxCandidates*/
    )
}

// Go: core/core.go:586 GetSpellingSuggestionWithMaxCandidateCount
pub fn get_spelling_suggestion_with_max_candidate_count<T: Clone + Default, S: AsRef<str>>(
    name: &str,
    candidates: impl IntoIterator<Item = T>,
    get_name: impl FnMut(&T) -> S,
    compare: impl FnMut(&T, &T) -> i32,
    max_candidates: i32,
) -> T {
    get_spelling_suggestion_unexported(name, candidates, get_name, compare, max_candidates)
}

// Go: core/core.go:590 getSpellingSuggestion
// PORT: Go `getSpellingSuggestion` has the same snake name as the exported
// `GetSpellingSuggestion`, which keeps the plain name because other packages
// call it; this private one gets the `_unexported` suffix.
fn get_spelling_suggestion_unexported<T: Clone + Default, S: AsRef<str>>(
    name: &str,
    candidates: impl IntoIterator<Item = T>,
    mut get_name: impl FnMut(&T) -> S,
    mut compare: impl FnMut(&T, &T) -> i32,
    max_candidates: i32,
) -> T {
    let rune_name: Vec<char> = go_runes(name);
    let maximum_length_difference = 2i64.max((rune_name.len() as f64 * 0.34) as i64);
    let mut best_distance = (rune_name.len() as f64 * 0.4).floor() + 0.9; // If the best result is worse than this, don't bother.
    let mut best_candidate = T::default();
    let mut has_best = false;
    let mut checked_candidates = 0;
    // PERF: one rune buffer and one Levenshtein buffer pair for the whole
    // call, as Go's `levenshteinBuffersPool`, not 3 `Vec`s per candidate.
    let mut candidate_runes: Vec<char> = Vec::new();
    let mut buffers = LevenshteinBuffers::default();
    for candidate in candidates {
        checked_candidates += 1;
        if max_candidates > 0 && checked_candidates > max_candidates {
            return T::default();
        }
        let candidate_name = get_name(&candidate);
        let candidate_name: &str = candidate_name.as_ref();
        // PORT: Go compares the candidate byte length with the name rune count.
        let candidate_len = go_len(candidate_name);
        let max_len = candidate_len.max(rune_name.len()) as i64;
        let min_len = candidate_len.min(rune_name.len()) as i64;
        if !candidate_name.is_empty() && max_len - min_len <= maximum_length_difference {
            if candidate_name == name {
                continue;
            }
            candidate_runes.clear();
            if contains_go_string_marker(candidate_name) {
                candidate_runes.extend(go_runes(candidate_name));
            } else {
                candidate_runes.extend(candidate_name.chars());
            }
            // Only consider candidates less than 3 characters long when they differ by case.
            // Otherwise, don't bother, since a user would usually notice differences of a 2-character name.
            if candidate_len < 3 && !equal_fold(&candidate_runes, &rune_name) {
                continue;
            }
            let distance =
                levenshtein_with_max(&mut buffers, &rune_name, &candidate_runes, best_distance);
            if distance < 0.0 {
                continue;
            }
            debug_assert!(distance <= best_distance); // Else `levenshteinWithMax` should return undefined
            if distance < best_distance {
                best_distance = distance;
                best_candidate = candidate;
                has_best = true;
            } else if !has_best || compare(&candidate, &best_candidate) < 0 {
                best_candidate = candidate;
                has_best = true;
            }
        }
    }
    best_candidate
}

// Go: core/core.go:635 GetSpellingSuggestionForStrings
// PORT: Go `strings.Compare` compares the Go bytes (`compare_go_strings`).
// The port form of an invalid byte sorts by its marker bytes, so `str`
// order can break a tie the other way.
pub fn get_spelling_suggestion_for_strings(
    name: &str,
    candidates: impl IntoIterator<Item = String>,
) -> String {
    get_spelling_suggestion(
        name,
        candidates,
        |s| s.clone(),
        |a, b| compare_go_strings(a, b) as i32,
    )
}

// Go: core/core.go:639 levenshteinBuffers
// PORT: Go keeps them in a `sync.Pool`; one `get_spelling_suggestion` call
// owns one.
#[derive(Default)]
struct LevenshteinBuffers {
    previous: Vec<f64>,
    current: Vec<f64>,
}

// Go: core/core.go:650 levenshteinWithMax
fn levenshtein_with_max(
    buffers: &mut LevenshteinBuffers,
    s1: &[char],
    s2: &[char],
    max_value: f64,
) -> f64 {
    let buffer_size = s2.len() + 1;
    // Each row writes every slot of `current`, so old values are never read.
    buffers.previous.resize(buffer_size, 0.0);
    buffers.current.resize(buffer_size, 0.0);
    let mut previous = &mut buffers.previous[..];
    let mut current = &mut buffers.current[..];

    let big = max_value + 0.01;
    for (i, slot) in previous.iter_mut().enumerate() {
        *slot = i as f64;
    }
    for i in 1..=s1.len() {
        let c1 = s1[i - 1];
        let c1_lower = unicode_to_lower(c1);
        let min_j = ((i as f64 - max_value).ceil() as i64).max(1) as usize;
        let max_j = ((max_value + i as f64).floor() as i64).min(s2.len() as i64);
        let mut col_min = i as f64;
        current[0] = col_min;
        for slot in current.iter_mut().take(min_j).skip(1) {
            *slot = big;
        }
        let mut j = min_j as i64;
        while j <= max_j {
            let ju = j as usize;
            let substitution_distance = if c1_lower == unicode_to_lower(s2[ju - 1]) {
                previous[ju - 1] + 0.1
            } else {
                previous[ju - 1] + 2.0
            };
            let dist = if c1 == s2[ju - 1] {
                previous[ju - 1]
            } else {
                (previous[ju] + 1.0).min((current[ju - 1] + 1.0).min(substitution_distance))
            };
            current[ju] = dist;
            col_min = col_min.min(dist);
            j += 1;
        }
        let mut j = (max_j + 1).max(0) as usize;
        while j <= s2.len() {
            current[j] = big;
            j += 1;
        }
        if col_min > max_value {
            // Give up -- everything in this column is > max and it can't get better in future columns.
            return -1.0;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let res = previous[s2.len()];
    if res > max_value {
        return -1.0;
    }
    res
}

// Go: core/core.go:829 Deduplicate
pub fn deduplicate<T: PartialEq + Clone>(slice: Vec<T>) -> Vec<T> {
    if slice.len() > 1 {
        for i in 0..slice.len() {
            if slice[..i].contains(&slice[i]) {
                let mut result: Vec<T> = slice[..i].to_vec();
                for value in &slice[i + 1..] {
                    if !result.contains(value) {
                        result.push(value.clone());
                    }
                }
                return result;
            }
        }
    }
    slice
}

// Go: core/core.go:867 CompareBooleans
// CompareBooleans treats true as greater than false.
pub fn compare_booleans(a: bool, b: bool) -> i32 {
    if a && !b {
        return 1;
    } else if !a && b {
        return -1;
    }
    0
}

// ---------------------------------------------------------------------------
// scanner/scanner.go
// ---------------------------------------------------------------------------

/// Go `textToKeyword` map, in Go source order.
static TEXT_TO_KEYWORD: &[(&str, SyntaxKind)] = &[
    ("abstract", SyntaxKind::AbstractKeyword),
    ("accessor", SyntaxKind::AccessorKeyword),
    ("any", SyntaxKind::AnyKeyword),
    ("as", SyntaxKind::AsKeyword),
    ("asserts", SyntaxKind::AssertsKeyword),
    ("assert", SyntaxKind::AssertKeyword),
    ("bigint", SyntaxKind::BigIntKeyword),
    ("boolean", SyntaxKind::BooleanKeyword),
    ("break", SyntaxKind::BreakKeyword),
    ("case", SyntaxKind::CaseKeyword),
    ("catch", SyntaxKind::CatchKeyword),
    ("class", SyntaxKind::ClassKeyword),
    ("continue", SyntaxKind::ContinueKeyword),
    ("const", SyntaxKind::ConstKeyword),
    ("constructor", SyntaxKind::ConstructorKeyword),
    ("debugger", SyntaxKind::DebuggerKeyword),
    ("declare", SyntaxKind::DeclareKeyword),
    ("default", SyntaxKind::DefaultKeyword),
    ("defer", SyntaxKind::DeferKeyword),
    ("delete", SyntaxKind::DeleteKeyword),
    ("do", SyntaxKind::DoKeyword),
    ("else", SyntaxKind::ElseKeyword),
    ("enum", SyntaxKind::EnumKeyword),
    ("export", SyntaxKind::ExportKeyword),
    ("extends", SyntaxKind::ExtendsKeyword),
    ("false", SyntaxKind::FalseKeyword),
    ("finally", SyntaxKind::FinallyKeyword),
    ("for", SyntaxKind::ForKeyword),
    ("from", SyntaxKind::FromKeyword),
    ("function", SyntaxKind::FunctionKeyword),
    ("get", SyntaxKind::GetKeyword),
    ("if", SyntaxKind::IfKeyword),
    ("immediate", SyntaxKind::ImmediateKeyword),
    ("implements", SyntaxKind::ImplementsKeyword),
    ("import", SyntaxKind::ImportKeyword),
    ("in", SyntaxKind::InKeyword),
    ("infer", SyntaxKind::InferKeyword),
    ("instanceof", SyntaxKind::InstanceOfKeyword),
    ("interface", SyntaxKind::InterfaceKeyword),
    ("intrinsic", SyntaxKind::IntrinsicKeyword),
    ("is", SyntaxKind::IsKeyword),
    ("keyof", SyntaxKind::KeyOfKeyword),
    ("let", SyntaxKind::LetKeyword),
    ("module", SyntaxKind::ModuleKeyword),
    ("namespace", SyntaxKind::NamespaceKeyword),
    ("never", SyntaxKind::NeverKeyword),
    ("new", SyntaxKind::NewKeyword),
    ("null", SyntaxKind::NullKeyword),
    ("number", SyntaxKind::NumberKeyword),
    ("object", SyntaxKind::ObjectKeyword),
    ("package", SyntaxKind::PackageKeyword),
    ("private", SyntaxKind::PrivateKeyword),
    ("protected", SyntaxKind::ProtectedKeyword),
    ("public", SyntaxKind::PublicKeyword),
    ("override", SyntaxKind::OverrideKeyword),
    ("out", SyntaxKind::OutKeyword),
    ("readonly", SyntaxKind::ReadonlyKeyword),
    ("require", SyntaxKind::RequireKeyword),
    ("global", SyntaxKind::GlobalKeyword),
    ("return", SyntaxKind::ReturnKeyword),
    ("satisfies", SyntaxKind::SatisfiesKeyword),
    ("set", SyntaxKind::SetKeyword),
    ("source", SyntaxKind::SourceKeyword),
    ("static", SyntaxKind::StaticKeyword),
    ("string", SyntaxKind::StringKeyword),
    ("super", SyntaxKind::SuperKeyword),
    ("switch", SyntaxKind::SwitchKeyword),
    ("symbol", SyntaxKind::SymbolKeyword),
    ("this", SyntaxKind::ThisKeyword),
    ("throw", SyntaxKind::ThrowKeyword),
    ("true", SyntaxKind::TrueKeyword),
    ("try", SyntaxKind::TryKeyword),
    ("type", SyntaxKind::TypeKeyword),
    ("typeof", SyntaxKind::TypeOfKeyword),
    ("undefined", SyntaxKind::UndefinedKeyword),
    ("unique", SyntaxKind::UniqueKeyword),
    ("unknown", SyntaxKind::UnknownKeyword),
    ("using", SyntaxKind::UsingKeyword),
    ("var", SyntaxKind::VarKeyword),
    ("void", SyntaxKind::VoidKeyword),
    ("while", SyntaxKind::WhileKeyword),
    ("with", SyntaxKind::WithKeyword),
    ("yield", SyntaxKind::YieldKeyword),
    ("async", SyntaxKind::AsyncKeyword),
    ("await", SyntaxKind::AwaitKeyword),
    ("of", SyntaxKind::OfKeyword),
];

/// Go `textToToken` punctuation entries. Go merges `textToKeyword` into the
/// same map; lookups here check both tables.
static TEXT_TO_PUNCTUATION: &[(&str, SyntaxKind)] = &[
    ("{", SyntaxKind::OpenBraceToken),
    ("}", SyntaxKind::CloseBraceToken),
    ("(", SyntaxKind::OpenParenToken),
    (")", SyntaxKind::CloseParenToken),
    ("[", SyntaxKind::OpenBracketToken),
    ("]", SyntaxKind::CloseBracketToken),
    (".", SyntaxKind::DotToken),
    ("...", SyntaxKind::DotDotDotToken),
    (";", SyntaxKind::SemicolonToken),
    (",", SyntaxKind::CommaToken),
    ("<", SyntaxKind::LessThanToken),
    (">", SyntaxKind::GreaterThanToken),
    ("<=", SyntaxKind::LessThanEqualsToken),
    (">=", SyntaxKind::GreaterThanEqualsToken),
    ("==", SyntaxKind::EqualsEqualsToken),
    ("!=", SyntaxKind::ExclamationEqualsToken),
    ("===", SyntaxKind::EqualsEqualsEqualsToken),
    ("!==", SyntaxKind::ExclamationEqualsEqualsToken),
    ("=>", SyntaxKind::EqualsGreaterThanToken),
    ("+", SyntaxKind::PlusToken),
    ("-", SyntaxKind::MinusToken),
    ("**", SyntaxKind::AsteriskAsteriskToken),
    ("*", SyntaxKind::AsteriskToken),
    ("/", SyntaxKind::SlashToken),
    ("%", SyntaxKind::PercentToken),
    ("++", SyntaxKind::PlusPlusToken),
    ("--", SyntaxKind::MinusMinusToken),
    ("<<", SyntaxKind::LessThanLessThanToken),
    ("</", SyntaxKind::LessThanSlashToken),
    (">>", SyntaxKind::GreaterThanGreaterThanToken),
    (">>>", SyntaxKind::GreaterThanGreaterThanGreaterThanToken),
    ("&", SyntaxKind::AmpersandToken),
    ("|", SyntaxKind::BarToken),
    ("^", SyntaxKind::CaretToken),
    ("!", SyntaxKind::ExclamationToken),
    ("~", SyntaxKind::TildeToken),
    ("&&", SyntaxKind::AmpersandAmpersandToken),
    ("||", SyntaxKind::BarBarToken),
    ("?", SyntaxKind::QuestionToken),
    ("??", SyntaxKind::QuestionQuestionToken),
    ("?.", SyntaxKind::QuestionDotToken),
    (":", SyntaxKind::ColonToken),
    ("=", SyntaxKind::EqualsToken),
    ("+=", SyntaxKind::PlusEqualsToken),
    ("-=", SyntaxKind::MinusEqualsToken),
    ("*=", SyntaxKind::AsteriskEqualsToken),
    ("**=", SyntaxKind::AsteriskAsteriskEqualsToken),
    ("/=", SyntaxKind::SlashEqualsToken),
    ("%=", SyntaxKind::PercentEqualsToken),
    ("<<=", SyntaxKind::LessThanLessThanEqualsToken),
    (">>=", SyntaxKind::GreaterThanGreaterThanEqualsToken),
    (
        ">>>=",
        SyntaxKind::GreaterThanGreaterThanGreaterThanEqualsToken,
    ),
    ("&=", SyntaxKind::AmpersandEqualsToken),
    ("|=", SyntaxKind::BarEqualsToken),
    ("^=", SyntaxKind::CaretEqualsToken),
    ("||=", SyntaxKind::BarBarEqualsToken),
    ("&&=", SyntaxKind::AmpersandAmpersandEqualsToken),
    ("??=", SyntaxKind::QuestionQuestionEqualsToken),
    ("@", SyntaxKind::AtToken),
    ("#", SyntaxKind::HashToken),
    ("`", SyntaxKind::BacktickToken),
];

/// Go `textToKeyword[text]`: returns `SyntaxKind::Unknown` (Go zero value)
/// on a miss.
// PERF: the ported scanner's copy is a match on the same table, which does
// not hash the text.
fn text_to_keyword(text: &str) -> SyntaxKind {
    crate::frontend::scanner::scanner_p1::text_to_keyword(text)
}

// Go: scanner/scanner.go:2213 GetIdentifierToken
pub fn get_identifier_token(str: &str) -> SyntaxKind {
    let bytes = str.as_bytes();
    if str.len() >= 2 && str.len() <= 12 && bytes[0] >= b'a' && bytes[0] <= b'z' {
        let keyword = text_to_keyword(str);
        if keyword != SyntaxKind::Unknown {
            return keyword;
        }
    }
    SyntaxKind::Identifier
}

// Go: scanner/scanner.go:2223 IsValidIdentifier
pub fn is_valid_identifier(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    for (i, ch) in s.char_indices() {
        if i == 0 && !is_identifier_start(ch) || i != 0 && !is_identifier_part(ch) {
            return false;
        }
    }
    true
}

// Go: scanner/scanner.go:2236 isWordCharacter
// Section 6.1.4
fn is_word_character(ch: char) -> bool {
    is_ascii_letter(ch) || is_digit(ch) || ch == '_'
}

// Go: scanner/scanner.go:2240 IsIdentifierStart
pub fn is_identifier_start(ch: char) -> bool {
    is_ascii_letter(ch)
        || ch == '_'
        || ch == '$'
        || (ch as u32) >= 0x80 && is_unicode_identifier_start(ch)
}

// Go: scanner/scanner.go:2244 IsIdentifierPart
pub fn is_identifier_part(ch: char) -> bool {
    is_identifier_part_ex(ch, LanguageVariant::STANDARD)
}

// Go: scanner/scanner.go:2248 IsIdentifierPartEx
pub fn is_identifier_part_ex(ch: char, language_variant: LanguageVariant) -> bool {
    is_word_character(ch)
        || ch == '$'
        || (ch as u32) >= 0x80 && is_unicode_identifier_part(ch)
        || language_variant == LanguageVariant::JSX && ch == '-' // ":" is part of JSXNamespacedName, but not JSXIdentifier.
}

// Go: scanner/scanner.go:2262 TokenToString
// PORT: returns `&'static str` (Go string from the `tokenToText` table);
// empty for kinds without fixed text.
pub fn token_to_string(token: SyntaxKind) -> &'static str {
    static TOKEN_TO_TEXT: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let table = TOKEN_TO_TEXT.get_or_init(|| {
        let mut result = vec![""; SyntaxKind::COUNT as usize];
        for &(text, kind) in TEXT_TO_PUNCTUATION.iter().chain(TEXT_TO_KEYWORD.iter()) {
            result[kind as u16 as usize] = text;
        }
        result
    });
    table[token as u16 as usize]
}

// Go: scanner/scanner.go:2266 StringToToken
pub fn string_to_token(s: &str) -> SyntaxKind {
    if let Some(&(_, kind)) = TEXT_TO_PUNCTUATION.iter().find(|(text, _)| *text == s) {
        return kind;
    }
    text_to_keyword(s)
}

const MAX_ASCII_CHARACTER: u8 = 127;

// Go: scanner/scanner.go:2284 couldStartTrivia
#[allow(dead_code)]
fn could_start_trivia(text: &str, pos: usize) -> bool {
    // Keep in sync with skipTrivia
    let ch = text.as_bytes()[pos];
    match ch {
        // Characters that could start normal trivia
        b'\r' | b'\n' | b'\t' | 0x0B | 0x0C | b' ' | b'/'
        // Characters that could start conflict marker trivia
        | b'<' | b'|' | b'=' | b'>' => true,
        // Only if its the beginning can we have #! trivia
        b'#' => pos == 0,
        _ => ch > MAX_ASCII_CHARACTER,
    }
}

/// Go `SkipTriviaOptions`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SkipTriviaOptions {
    pub stop_after_line_break: bool,
    pub stop_at_comments: bool,
    pub in_js_doc: bool,
}

// Go: scanner/scanner.go:2306 SkipTrivia
pub fn skip_trivia(text: &str, pos: i32) -> i32 {
    skip_trivia_ex(text, pos, None)
}

// Go: scanner/scanner.go:2310 SkipTriviaEx
pub fn skip_trivia_ex(text: &str, pos: i32, options: Option<&SkipTriviaOptions>) -> i32 {
    if position_is_synthesized(pos) {
        return pos;
    }
    let default_options = SkipTriviaOptions::default();
    let options = options.unwrap_or(&default_options);

    let bytes = text.as_bytes();
    let text_len = bytes.len();
    let mut pos = pos as usize;
    let mut can_consume_star = false;
    // Keep in sync with couldStartTrivia
    loop {
        if pos >= text_len {
            return pos as i32;
        }
        let (ch, size) = decode_rune_at(text, pos);
        match ch {
            '\r' | '\n' => {
                if ch == '\r' && pos + 1 < text_len && bytes[pos + 1] == b'\n' {
                    pos += 1;
                }
                pos += 1;
                if options.stop_after_line_break {
                    return pos as i32;
                }
                can_consume_star = options.in_js_doc;
                continue;
            }
            '\t' | '\u{000B}' | '\u{000C}' | ' ' => {
                pos += 1;
                continue;
            }
            '/' => {
                if !options.stop_at_comments && pos + 1 < text_len {
                    if bytes[pos + 1] == b'/' {
                        pos += 2;
                        while pos < text_len {
                            let (ch, size) = decode_rune_at(text, pos);
                            if is_line_break(ch) {
                                break;
                            }
                            pos += size;
                        }
                        can_consume_star = false;
                        continue;
                    }
                    if bytes[pos + 1] == b'*' {
                        pos += 2;
                        while pos < text_len {
                            if bytes[pos] == b'*' && (pos + 1 < text_len) && bytes[pos + 1] == b'/'
                            {
                                pos += 2;
                                break;
                            }
                            let (_, size) = decode_rune_at(text, pos);
                            pos += size;
                        }
                        can_consume_star = false;
                        continue;
                    }
                }
            }
            '<' | '|' | '=' | '>' => {
                if is_conflict_marker_trivia(text, pos) {
                    pos = scan_conflict_marker_trivia(text, pos, None);
                    can_consume_star = false;
                    continue;
                }
            }
            '#' => {
                if pos == 0 && is_shebang_trivia(text, pos) {
                    pos = scan_shebang_trivia(text, pos);
                    can_consume_star = false;
                    continue;
                }
            }
            '*' => {
                if can_consume_star {
                    pos += 1;
                    can_consume_star = false;
                    continue;
                }
            }
            _ => {
                if (ch as u32) > u32::from(MAX_ASCII_CHARACTER) && is_white_space_like(ch) {
                    pos += size;
                    continue;
                }
            }
        }
        return pos as i32;
    }
}

// All conflict markers consist of the same character repeated seven times.  If it is
// a <<<<<<< or >>>>>>> marker then it is also followed by a space.
const MERGE_CONFLICT_MARKER_LENGTH: usize = "<<<<<<<".len();

// Go: scanner/scanner.go:2408 isConflictMarkerTrivia
pub(crate) fn is_conflict_marker_trivia(text: &str, pos: usize) -> bool {
    let bytes = text.as_bytes();

    // Fast reject: a conflict marker is the same byte repeated seven times. If the
    // second byte differs (the overwhelmingly common case for `<`, `>`, `=`, `|`
    // tokens), it cannot be a marker, so skip the line-start check entirely.
    if pos + 1 >= bytes.len() || bytes[pos + 1] != bytes[pos] {
        return false;
    }

    // Conflict markers must be at the start of a line.
    let mut at_line_start = pos == 0 || is_line_break(char::from(bytes[pos - 1]));
    if !at_line_start && pos >= 2 {
        let (prev, _) = decode_last_rune_before(text, pos - 2);
        at_line_start = is_line_break(prev);
    }
    if at_line_start {
        let ch = bytes[pos];

        if (pos + MERGE_CONFLICT_MARKER_LENGTH) < bytes.len() {
            for i in 0..MERGE_CONFLICT_MARKER_LENGTH {
                if bytes[pos + i] != ch {
                    return false;
                }
            }

            return ch == b'=' || bytes[pos + MERGE_CONFLICT_MARKER_LENGTH] == b' ';
        }
    }

    false
}

// Go: scanner/scanner.go:2443 scanConflictMarkerTrivia
// PORT: `reportError` keeps the Go shape; only `SkipTriviaEx` calls this and
// it passes nil.
pub(crate) fn scan_conflict_marker_trivia(
    text: &str,
    pos: usize,
    report_error: Option<&mut dyn FnMut(&'static crate::diagnostics::Message, i32, i32)>,
) -> usize {
    if let Some(report_error) = report_error {
        report_error(
            diag::Merge_conflict_marker_encountered,
            pos as i32,
            MERGE_CONFLICT_MARKER_LENGTH as i32,
        );
    }
    let mut pos = pos;
    let (mut ch, mut size) = decode_rune_at(text, pos);
    let length = text.len();

    if ch == '<' || ch == '>' {
        while pos < length && !is_line_break(ch) {
            pos += size;
            (ch, size) = decode_rune_at(text, pos);
        }
    } else {
        assert!(
            ch == '|' || ch == '=',
            "Assertion failed: ch must be either '|' or '='"
        );
        // Consume everything from the start of a ||||||| or ======= marker to the start
        // of the next ======= or >>>>>>> marker.
        let bytes = text.as_bytes();
        while pos < length {
            let current_char = bytes[pos];
            if (current_char == b'=' || current_char == b'>')
                && char::from(current_char) != ch
                && is_conflict_marker_trivia(text, pos)
            {
                break;
            }

            pos += 1;
        }
    }

    pos
}

// Go: scanner/scanner.go:2474 isShebangTrivia
pub(crate) fn is_shebang_trivia(text: &str, pos: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    assert!(
        pos == 0,
        "Shebangs check must only be done at the start of the file"
    );
    bytes[0] == b'#' && bytes[1] == b'!'
}

// Go: scanner/scanner.go:2484 scanShebangTrivia
pub(crate) fn scan_shebang_trivia(text: &str, pos: usize) -> usize {
    let mut pos = pos + 2;
    while pos < text.len() {
        let (ch, size) = decode_rune_at(text, pos);
        if is_line_break(ch) {
            break;
        }
        pos += size;
    }
    pos
}

// Go: scanner/scanner.go:2496 GetShebang
pub fn get_shebang(text: &str) -> String {
    if !is_shebang_trivia(text, 0) {
        return String::new();
    }

    let end = scan_shebang_trivia(text, 0);
    text[..end].to_string()
}

// Go: scanner/scanner.go:2515 ScanTokenAtPosition
pub fn scan_token_at_position(source_file: Node, pos: i32) -> SyntaxKind {
    let sf_text = source_file_text(source_file);
    let s = get_scanner_for_source_file(source_file, &sf_text, pos);
    s.token()
}

// Go: scanner/scanner.go:2520 GetRangeOfTokenAtPosition
pub fn get_range_of_token_at_position(source_file: Node, pos: i32) -> TextRange {
    let sf_text = source_file_text(source_file);
    let s = get_scanner_for_source_file(source_file, &sf_text, pos);
    TextRange::new(s.token_start(), s.token_end())
}

// Go: scanner/scanner.go:2525 GetTokenPosOfNode
pub fn get_token_pos_of_node(node: Node, source_file: Node, include_js_doc: bool) -> i32 {
    // With nodes that have no width (i.e. 'Missing' nodes), we actually *don't*
    // want to skip trivia because this will launch us forward to the next token.
    if node_is_missing(node) {
        return node.pos();
    }
    if is_js_doc_node(node) || node.kind() == SyntaxKind::JsxText {
        // JsxText cannot actually contain comments, even though the scanner will think it sees comments
        return skip_trivia_ex(
            &source_file_text(source_file),
            node.pos(),
            Some(&SkipTriviaOptions {
                stop_at_comments: true,
                ..SkipTriviaOptions::default()
            }),
        );
    }
    if include_js_doc && !node.js_doc(source_file).is_empty() {
        return get_token_pos_of_node(
            node.js_doc(source_file).get(0),
            source_file,
            false, /*includeJSDoc*/
        );
    }
    skip_trivia_ex(
        &source_file_text(source_file),
        node.pos(),
        Some(&SkipTriviaOptions {
            in_js_doc: node.flags().intersects(NodeFlags::JS_DOC),
            ..SkipTriviaOptions::default()
        }),
    )
}

// Go: scanner/scanner.go:2541 getErrorRangeForArrowFunction
fn get_error_range_for_arrow_function(source_file: Node, node: Node) -> TextRange {
    let pos = skip_trivia(&source_file_text(source_file), node.pos());
    let body = node.body();
    if body.is_some() && body.kind() == SyntaxKind::Block {
        let start_line = get_ecma_line_of_position(source_file, body.pos());
        let end_line = get_ecma_line_of_position(source_file, body.end());
        if start_line < end_line {
            // The arrow function spans multiple lines, make the error span be the first line, inclusive.
            return TextRange::new(pos, get_ecma_end_line_position(source_file, start_line) + 1);
        }
    }
    TextRange::new(pos, node.end())
}

// Go: scanner/scanner.go:2555 findOriginatingJSDocSatisfiesTag
fn find_originating_js_doc_satisfies_tag(source_file: Node, node: Node) -> Node {
    let target_type = node.type_();
    if !target_type.flags().intersects(NodeFlags::REPARSED) {
        return Node::NIL;
    }
    let mut current = node.parent();
    while current.is_some() {
        if !current.flags().intersects(NodeFlags::HAS_JS_DOC) {
            current = current.parent();
            continue;
        }
        let mut first_satisfies_tag = Node::NIL;
        for js_doc in current.eager_js_doc(source_file).iter() {
            let tags = js_doc.tags();
            if !tags.is_nil() {
                for tag in tags.nodes().iter() {
                    if !is_js_doc_satisfies_tag(tag) {
                        continue;
                    }
                    if first_satisfies_tag.is_nil() {
                        first_satisfies_tag = tag;
                    }
                    let type_expr = tag.type_expression();
                    if type_expr.is_some() {
                        let t = type_expr.type_();
                        // PORT: Go compares `t.Loc == targetType.Loc` (TextRange equality).
                        if t.is_some()
                            && t.pos() == target_type.pos()
                            && t.end() == target_type.end()
                        {
                            return tag;
                        }
                    }
                }
            }
        }
        return first_satisfies_tag;
    }
    Node::NIL
}

// Go: scanner/scanner.go:2587 GetErrorRangeForNode
pub fn get_error_range_for_node(source_file: Node, node: Node) -> TextRange {
    let mut error_node = node;
    // PORT: the Go `fallthrough` from FunctionDeclaration/MethodDeclaration
    // into the declaration-name case is a flag here.
    let mut use_declaration_name = false;
    match node.kind() {
        SyntaxKind::SourceFile => {
            let pos = skip_trivia(&source_file_text(source_file), 0);
            if pos as usize == source_file_text(source_file).len() {
                return TextRange::new(0, 0);
            }
            return get_range_of_token_at_position(source_file, pos);
        }
        // This list is a work in progress. Add missing node kinds to improve their error spans
        SyntaxKind::FunctionDeclaration | SyntaxKind::MethodDeclaration => {
            if node.flags().intersects(NodeFlags::REPARSED) {
                error_node = node;
            } else {
                use_declaration_name = true;
            }
        }
        SyntaxKind::VariableDeclaration
        | SyntaxKind::BindingElement
        | SyntaxKind::ClassDeclaration
        | SyntaxKind::InterfaceDeclaration
        | SyntaxKind::ModuleDeclaration
        | SyntaxKind::EnumDeclaration
        | SyntaxKind::EnumMember
        | SyntaxKind::FunctionExpression
        | SyntaxKind::GetAccessor
        | SyntaxKind::SetAccessor
        | SyntaxKind::TypeAliasDeclaration
        | SyntaxKind::JsTypeAliasDeclaration
        | SyntaxKind::PropertyDeclaration
        | SyntaxKind::PropertySignature
        | SyntaxKind::NamespaceImport => {
            use_declaration_name = true;
        }
        SyntaxKind::ClassExpression => {
            error_node = node.name();
        }
        SyntaxKind::ArrowFunction => {
            return get_error_range_for_arrow_function(source_file, node);
        }
        SyntaxKind::CaseClause | SyntaxKind::DefaultClause => {
            let start = skip_trivia(&source_file_text(source_file), node.pos());
            let mut end = node.end();
            let statements = node.statements();
            if !statements.is_empty() {
                end = statements.get(0).pos();
            }
            return TextRange::new(start, end);
        }
        SyntaxKind::ReturnStatement | SyntaxKind::YieldExpression => {
            let pos = skip_trivia(&source_file_text(source_file), node.pos());
            return get_range_of_token_at_position(source_file, pos);
        }
        SyntaxKind::SatisfiesExpression => {
            let js_doc_satisfies_tag = find_originating_js_doc_satisfies_tag(source_file, node);
            if js_doc_satisfies_tag.is_some() {
                let pos = skip_trivia(
                    &source_file_text(source_file),
                    js_doc_satisfies_tag.tag_name().pos(),
                );
                return get_range_of_token_at_position(source_file, pos);
            }
            let pos = skip_trivia(&source_file_text(source_file), node.expression().end());
            return get_range_of_token_at_position(source_file, pos);
        }
        SyntaxKind::Constructor => {
            if node.flags().intersects(NodeFlags::REPARSED) {
                error_node = node;
            } else {
                let sf_text = source_file_text(source_file);
                let mut scanner = get_scanner_for_source_file(source_file, &sf_text, node.pos());
                let start = scanner.token_start();
                while scanner.token() != SyntaxKind::ConstructorKeyword
                    && scanner.token() != SyntaxKind::StringLiteral
                    && scanner.token() != SyntaxKind::EndOfFile
                {
                    scanner.scan();
                }
                return TextRange::new(start, scanner.token_end());
            }
        }
        _ => {}
    }
    if use_declaration_name {
        error_node = get_name_of_declaration(node);
    }
    if error_node.is_nil() {
        // If we don't have a better node, then just set the error on the first token of
        // construct.
        return get_range_of_token_at_position(source_file, node.pos());
    }
    let mut pos = error_node.pos();
    if !node_is_missing(error_node) && !is_jsx_text(error_node) {
        pos = skip_trivia(&source_file_text(source_file), pos);
    }
    TextRange::new(pos, error_node.end())
}

// Go: scanner/scanner.go:2655 ComputeLineOfPosition
pub fn compute_line_of_position(line_starts: &[i32], pos: i32) -> i32 {
    let mut low: i32 = 0;
    let mut high: i32 = line_starts.len() as i32 - 1;
    while low <= high {
        let middle = low + ((high - low) >> 1);
        let value = line_starts[middle as usize];
        if value < pos {
            low = middle + 1;
        } else if value > pos {
            high = middle - 1;
        } else {
            return middle;
        }
    }
    low - 1
}

thread_local! {
    /// Go `SourceFile.ECMALineMap()` cache for files without a frozen store,
    /// keyed by `Node::file_index`.
    static ECMA_LINE_MAPS: RefCell<FxHashMap<usize, &'static [i32]>> = RefCell::new(FxHashMap::default());
    /// The same cache for synthetic (transformed) source files, keyed by node.
    static SYNTHETIC_ECMA_LINE_MAPS: RefCell<FxHashMap<Node, &'static [i32]>> = RefCell::new(FxHashMap::default());
}

// Go: scanner/scanner.go:2672 GetECMALineStarts
// PORT: Go reads the lazily computed `sourceFile.ECMALineMap()`. A frozen
// store file has one shared map for all threads. Other files use a
// per-thread cache keyed by the file index. A synthetic (transformed) source
// file uses a per-thread cache keyed by its node. The map of a freeable file
// version is in its store, so the guard pins the version (lsshells M3b).
pub fn get_ecma_line_starts(source_file: Node) -> FileRef<[i32]> {
    // All synthetic nodes share one file index, so a transformed (synthetic)
    // source file must not use the file index cache.
    if is_synthetic_node(source_file) {
        if let Some(line_map) =
            SYNTHETIC_ECMA_LINE_MAPS.with(|maps| maps.borrow().get(&source_file).copied())
        {
            return FileRef::Static(line_map);
        }
        let line_map: &'static [i32] =
            Vec::leak(compute_ecma_line_starts(&source_file_text(source_file)));
        SYNTHETIC_ECMA_LINE_MAPS.with(|maps| maps.borrow_mut().insert(source_file, line_map));
        return FileRef::Static(line_map);
    }
    let file_index = source_file.file_index();
    if let Some(line_map) = crate::ast::store::frozen_file_ecma_line_starts(file_index) {
        return line_map;
    }
    if let Some(line_map) = ECMA_LINE_MAPS.with(|maps| maps.borrow().get(&file_index).copied()) {
        return FileRef::Static(line_map);
    }
    let line_map: &'static [i32] =
        Vec::leak(compute_ecma_line_starts(&source_file_text(source_file)));
    ECMA_LINE_MAPS.with(|maps| maps.borrow_mut().insert(file_index, line_map));
    FileRef::Static(line_map)
}

/// Runs `read` on `get_ecma_line_starts(source_file)` with no guard: a
/// freeable file version is pinned only while `read` runs.
// PERF: lsshells M3 repair. A `FileRef` guard of a freeable file version
// clones and drops its `Arc`; the position reads of the edited file are
// frequent.
fn with_ecma_line_starts<R>(source_file: Node, read: impl FnOnce(&[i32]) -> R) -> R {
    let mut read = Some(read);
    if !is_synthetic_node(source_file)
        && let Some(result) =
            crate::ast::store::with_frozen_file_ecma_line_starts(source_file.file_index(), |map| {
                (read.take().expect("the line map is read once"))(map)
            })
    {
        return result;
    }
    let read = read.take().expect("the line map is read once");
    read(&get_ecma_line_starts(source_file))
}

// Go: scanner/scanner.go:2676 GetECMALineOfPosition
pub fn get_ecma_line_of_position(source_file: Node, pos: i32) -> i32 {
    with_ecma_line_starts(source_file, |line_map| {
        compute_line_of_position(line_map, pos)
    })
}

// Go: scanner/scanner.go:2684 GetECMALineAndUTF16CharacterOfPosition
// GetECMALineAndUTF16CharacterOfPosition returns the 0-based line number and the
// UTF-16 code unit offset from the start of that line for the given byte position.
// Uses ECMAScript line separators (LF, CR, CRLF, LS, PS).
// PORT: `pos` can be inside a char. The regular expression scanner reads
// a real U+FFFD as three single bytes in a non-Unicode pattern, as Go does,
// and reports errors there. Go `range` reads each byte of the cut char as
// one RuneError, which is one UTF-16 unit.
pub fn get_ecma_line_and_utf16_character_of_position(source_file: Node, pos: i32) -> (i32, i32) {
    // The panics of a bad `pos` come after the read, outside the line map
    // pin (`with_ecma_line_starts`).
    let (line, line_start) = with_ecma_line_starts(source_file, |line_map| {
        let line = compute_line_of_position(line_map, pos);
        (line, usize::try_from(line).map_or(0, |line| line_map[line]))
    });
    ecma_utf16_character_of_line_position(&source_file_text(source_file), line, line_start, pos)
}

/// The Go panic of `text[i:pos]` (the slice in Go
/// `GetECMALineAndUTF16CharacterOfPosition`) for a Go int `go_pos` (a Go
/// byte offset, see `go_byte_offset`) past the end of `text`.
pub fn panic_past_text(text: &str, go_pos: i64) -> ! {
    let go_len = go_len(text);
    crate::core::go_panic(format!(
        "runtime error: slice bounds out of range [:{go_pos}] with length {go_len}"
    ))
}

/// Go `GetECMALineAndUTF16CharacterOfPosition` (scanner.go:2684) on a text
/// and its ECMA line map, for the port forms that have no file node.
pub fn ecma_line_and_utf16_character_of_text_position(
    line_map: &[i32],
    text: &str,
    pos: i32,
) -> (i32, i32) {
    let line = compute_line_of_position(line_map, pos);
    let line_start = usize::try_from(line).map_or(0, |line| line_map[line]);
    ecma_utf16_character_of_line_position(text, line, line_start, pos)
}

/// The end of Go `GetECMALineAndUTF16CharacterOfPosition`: `line` and
/// `core.UTF16Len(text[lineMap[line]:pos])`, where `line_start` is
/// `lineMap[line]` (any value for line -1). A `pos` inside a char counts
/// each byte of the cut char as one unit (see
/// `get_ecma_line_and_utf16_character_of_position`).
// A `pos` before the text (line -1) or past its end comes only from a bad
// position in the input (a diagnostic in a `.tsbuildinfo`). Go
// `lineMap[line]` and `text[lineMap[line]:pos]` panic there
// (`panic_past_text`).
fn ecma_utf16_character_of_line_position(
    text: &str,
    line: i32,
    line_start: i32,
    pos: i32,
) -> (i32, i32) {
    if line < 0 {
        crate::core::go_panic(format!("runtime error: index out of range [{line}]"));
    }
    let end = pos as usize;
    if end > text.len() {
        panic_past_text(text, i64::from(go_byte_offset(text, pos)));
    }
    let mut boundary = end;
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let character = utf16_len(&text[line_start as usize..boundary]) + (end - boundary) as i32;
    (line, character)
}

// Go: scanner/scanner.go:2695 GetECMALineAndByteOffsetOfPosition
// GetECMALineAndByteOffsetOfPosition returns the 0-based line number and the
// raw UTF-8 byte offset from the start of that line for the given byte position.
pub fn get_ecma_line_and_byte_offset_of_position(source_file: Node, pos: i32) -> (i32, i32) {
    with_ecma_line_starts(source_file, |line_map| {
        let line = compute_line_of_position(line_map, pos);
        let byte_offset = pos - line_map[line as usize];
        (line, byte_offset)
    })
}

// Go: scanner/scanner.go:2702 GetECMAEndLinePosition
pub fn get_ecma_end_line_position(source_file: Node, line: i32) -> i32 {
    let text = source_file_text(source_file);
    let mut pos = get_ecma_line_starts(source_file)[line as usize] as usize;
    loop {
        let (ch, size) = decode_rune_at(&text, pos);
        if size == 0 || is_line_break(ch) {
            return pos as i32 - 1;
        }
        pos += size;
    }
}

// Go: scanner/scanner.go:2730 ComputePositionOfLineAndByteOffset
// ComputePositionOfLineAndByteOffset computes a byte position from a line and
// raw byte offset from the line start. This is a simple addition with validation.
pub fn compute_position_of_line_and_byte_offset(
    line_starts: &[i32],
    line: i32,
    byte_offset: i32,
) -> i32 {
    if line < 0 || line as usize >= line_starts.len() {
        panic!(
            "Bad line number. Line: {}, lineStarts.length: {}.",
            line,
            line_starts.len()
        );
    }
    line_starts[line as usize] + byte_offset
}

// ---------------------------------------------------------------------------
// scanner/utilities.go
// ---------------------------------------------------------------------------

// Go: scanner/utilities.go:14 tokenIsIdentifierOrKeyword
#[allow(dead_code)]
fn token_is_identifier_or_keyword(token: SyntaxKind) -> bool {
    token as u16 >= SyntaxKind::Identifier as u16
}

// Go: scanner/utilities.go:18 IdentifierToKeywordKind
pub fn identifier_to_keyword_kind(node: Node) -> SyntaxKind {
    text_to_keyword(node.text())
}

// Go: scanner/utilities.go:22 GetSourceTextOfNodeFromSourceFile
pub fn get_source_text_of_node_from_source_file(
    source_file: Node,
    node: Node,
    include_trivia: bool,
) -> String {
    get_text_of_node_from_source_text(&source_file_text(source_file), node, include_trivia)
}

// Go: scanner/utilities.go:26 isJSDocTypeExpressionOrChild
fn is_js_doc_type_expression_or_child(node: Node) -> bool {
    if is_js_doc_type_expression(node) {
        return true;
    }
    if !node
        .flags()
        .intersects(NodeFlags::JS_DOC | NodeFlags::REPARSED)
    {
        return false;
    }
    let mut current = node;
    while current.is_some() {
        if is_type_node(current) {
            return true;
        }
        current = current.parent();
    }
    false
}

// Go: scanner/utilities.go:41 normalizeJSDocTypeSourceText
fn normalize_js_doc_type_source_text(text: &str) -> String {
    let line_starts = compute_ecma_line_starts(text);
    if line_starts.len() == 1 {
        return strip_leading_js_doc_comment(text).to_string();
    }

    let mut result = String::with_capacity(text.len());
    let new_line = NewLineKind::LF.get_new_line_character();
    for (i, &line_start) in line_starts.iter().enumerate() {
        if i > 0 {
            result.push_str(new_line);
        }
        let mut line_end = text.len();
        if i + 1 < line_starts.len() {
            line_end = line_starts[i + 1] as usize;
        }
        let line = text[line_start as usize..line_end].trim_end_matches(is_line_break);
        result.push_str(strip_leading_js_doc_comment(line));
    }
    result
}

// Go: scanner/utilities.go:64 stripLeadingJSDocComment
fn strip_leading_js_doc_comment(line: &str) -> &str {
    let mut line = line.trim_start_matches(is_white_space_like);
    if let Some(rest) = line.strip_prefix('*') {
        line = rest;
    }
    line.trim_start_matches(is_white_space_like)
}

// Go: scanner/utilities.go:72 GetTextOfNodeFromSourceText
pub fn get_text_of_node_from_source_text(
    source_text: &str,
    node: Node,
    include_trivia: bool,
) -> String {
    if node_is_missing(node) {
        return String::new();
    }
    let mut pos = node.pos();
    if !include_trivia {
        pos = skip_trivia(source_text, pos);
    }
    // PORT: a node of a JSDoc comment that ends the file inside a char can
    // start or end inside that char (parser `jsdoc_text_cut`). Go slices the
    // bytes there; `go_cut_slice` keeps the cut bytes as Go does.
    let mut text = go_cut_slice(source_text, pos as usize, node.end() as usize);
    if is_js_doc_type_expression_or_child(node) {
        text = Cow::Owned(normalize_js_doc_type_source_text(&text));
    }
    if node
        .flags()
        .intersects(NodeFlags::REPARSER_TRANSFORMED_LITERAL)
    {
        // This is similar to `getLiteralTextOfNode` in the printer, but without the context of an `emitContext` to provide overrides
        if is_string_literal(node) {
            if node.token_flags().intersects(TokenFlags::SINGLE_QUOTE) {
                return format!("'{text}'");
            }
            return format!("\"{text}\"");
        } else if is_identifier(node) {
            return node.text().to_string();
        }
        // Only the above node kinds are currently transformed into one another by the reparser, requiring the textual remapping.
        // (Any reamppings done by emit transforms are handled by `getLiteralTextOfNode` in the printer)
        // Fail on any other kinds.
        crate::gostd::debug::fail_bad_syntax_kind(
            node.kind(),
            Some("Unexpected reparser-transformed node kind"),
        );
    }
    text.into_owned()
}

// Go: scanner/utilities.go:102 GetTextOfNode
pub fn get_text_of_node(node: Node) -> String {
    get_source_text_of_node_from_source_file(
        get_source_file_of_node(node),
        node,
        false, /*includeTrivia*/
    )
}

// Go: scanner/utilities.go:106 GetTextOfJSDocComment
pub fn get_text_of_js_doc_comment(comment: NodeList) -> String {
    if comment.is_nil() {
        return String::new();
    }
    let mut b = String::new();
    for n in comment.nodes().iter() {
        match n.kind() {
            SyntaxKind::JsDocText => b.push_str(n.text()),
            SyntaxKind::JsDocLink | SyntaxKind::JsDocLinkCode | SyntaxKind::JsDocLinkPlain => {
                b.push_str(&get_text_of_node(n));
            }
            _ => {}
        }
    }
    // PORT: Go `unicode.IsSpace` matches Rust `char::is_whitespace` (White_Space).
    b.trim_end_matches(char::is_whitespace).to_string()
}

// Go: scanner/utilities.go:122 DeclarationNameToString
pub fn declaration_name_to_string(name: Node) -> String {
    if name.is_nil() || name.pos() == name.end() {
        return "(Missing)".to_string();
    }
    get_text_of_node(name)
}

// Go: scanner/utilities.go:129 IsIdentifierText
pub fn is_identifier_text(name: &str, language_variant: LanguageVariant) -> bool {
    let (mut ch, mut size) = decode_rune_at(name, 0);
    if !is_identifier_start(ch) {
        return false;
    }
    let mut i = size;
    while i < name.len() {
        (ch, size) = decode_rune_at(name, i);
        if !is_identifier_part_ex(ch, language_variant) {
            return false;
        }
        i += size;
    }
    true
}

// Go: scanner/utilities.go:144 IsIntrinsicJsxName
pub fn is_intrinsic_jsx_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !name.is_empty() && (bytes[0] >= b'a' && bytes[0] <= b'z' || name.contains('-'))
}

// Go: scanner/scanner_test.go tests of the private JSDoc type text helpers (tsgo#4839).
#[cfg(test)]
mod scanner_test;

#[cfg(test)]
mod tests {
    use super::{
        GoUnit, combine_surrogate_pairs, compare_go_strings, compute_ecma_line_starts,
        contains_go_string_marker, decode_js_string_rune, encode_js_string_rune,
        fuse_surrogate_bytes, go_byte_offset, go_has_suffix, go_len, go_map_runes, go_runes,
        go_slice, go_string_bytes, go_string_from_bytes, go_string_from_utf8, go_to_valid_utf8,
        go_unit_at, go_unit_before, go_unit_cut_at, go_value, go_value_from_bytes, is_line_break,
        port_byte_offset, utf16_len, utf16_len_of_range,
    };
    use super::{
        LevenshteinBuffers, get_spelling_suggestion_for_strings,
        get_spelling_suggestion_with_max_candidate_count, levenshtein_with_max, unicode_to_lower,
    };

    /// Go (WTF-8) bytes of a rune, as Go `EncodeJSStringRune` writes it.
    fn go_bytes(ch: u32) -> Vec<u8> {
        if (0xD800..0xE000).contains(&ch) {
            return vec![
                0xED,
                0x80 | ((ch >> 6) & 0x3F) as u8,
                0x80 | (ch & 0x3F) as u8,
            ];
        }
        char::from_u32(ch).unwrap().to_string().into_bytes()
    }

    // Runes near the lone surrogate escape form (see GO_STRING_MARKER).
    const RUNES: [u32; 10] = [
        0x61, 0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0xFDD0, 0xFFFD, 0x10F800, 0x10FFFF, 0x1F600,
    ];

    #[test]
    fn js_string_runes_round_trip_and_sort_as_go() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut values: Vec<(String, Vec<u32>)> = Vec::new();
        for _ in 0..2_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut bits = seed;
            let mut runes = Vec::new();
            for _ in 0..(bits % 5) {
                bits = bits.rotate_right(7) ^ seed;
                runes.push(RUNES[(bits % RUNES.len() as u64) as usize]);
            }
            let text: String = runes.iter().map(|&r| encode_js_string_rune(r)).collect();
            // Each value decodes back to the same runes.
            let mut decoded = Vec::new();
            let mut i = 0;
            while i < text.len() {
                let (r, size) = decode_js_string_rune(&text[i..]);
                decoded.push(r);
                i += size as usize;
            }
            assert_eq!(decoded, runes, "{text:?}");
            values.push((text, runes));
        }
        for pair in values.windows(2) {
            let (a, ra) = &pair[0];
            let (b, rb) = &pair[1];
            let ga: Vec<u8> = ra.iter().flat_map(|&r| go_bytes(r)).collect();
            let gb: Vec<u8> = rb.iter().flat_map(|&r| go_bytes(r)).collect();
            assert_eq!(compare_go_strings(a, b), ga.cmp(&gb), "{a:?} {b:?}");
        }
    }

    /// Long text (the `memchr` scan alone) and short text (core's
    /// `contains` first) give the same answer, also when the lead byte 0xEF
    /// starts a char that is not the marker.
    #[test]
    fn go_string_marker_found_in_long_and_short_text() {
        let lone = encode_js_string_rune(0xD800);
        for len in [0, 1, 254, 255, 256, 257, 300, 4096] {
            let plain = "a".repeat(len) + "\u{F000}";
            assert!(!contains_go_string_marker(&plain), "{len}");
            assert_eq!(go_value(&plain), plain, "{len}");
            let marked = plain.clone() + &lone;
            assert!(contains_go_string_marker(&marked), "{len}");
            assert!(contains_go_string_marker(&(lone.clone() + &plain)), "{len}");
        }
    }

    #[test]
    fn combine_surrogate_pairs_keeps_real_plane_16() {
        let pair = encode_js_string_rune(0xDBFF) + &encode_js_string_rune(0xDFFF);
        assert_eq!(combine_surrogate_pairs(&pair), "\u{10FFFF}");
        let real = encode_js_string_rune(0x10FFFF) + &encode_js_string_rune(0xFDD0);
        assert_eq!(decode_js_string_rune(&real), (0x10FFFF, 4));
        assert_eq!(combine_surrogate_pairs(&real), real);
    }

    /// Pieces of Go source bytes near the port form escapes (see
    /// GO_STRING_MARKER): chars that look like units, invalid bytes, a
    /// truncated sequence and the WTF-8 bytes of a surrogate.
    const GO_PIECES: [&[u8]; 16] = [
        b"a",
        "\u{EF80}".as_bytes(),
        "\u{EFFF}".as_bytes(),
        "\u{FDD0}".as_bytes(),
        "\u{FFFE}".as_bytes(),
        b"\xFE",
        "\u{10F780}".as_bytes(),
        "\u{10F7FF}".as_bytes(),
        "\u{10FFFF}".as_bytes(),
        "\u{FFFD}".as_bytes(),
        "\u{1F600}".as_bytes(),
        b"\x80",
        b"\xFF",
        b"\xE2\x82",
        b"\xED\xA0\x80",
        b"\xED\xBF\xBF",
    ];

    /// Go `core.UTF16Len` on Go bytes: each byte that is not valid UTF-8 is
    /// one RuneError, one UTF-16 unit.
    fn go_utf16_len(bytes: &[u8]) -> i32 {
        bytes
            .utf8_chunks()
            .map(|chunk| chunk.valid().encode_utf16().count() + chunk.invalid().len())
            .sum::<usize>() as i32
    }

    fn random_go_bytes(seed: &mut u64) -> Vec<u8> {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        let mut bits = *seed;
        let mut out = Vec::new();
        for _ in 0..(bits % 7) {
            bits = bits.rotate_right(5) ^ *seed;
            out.extend_from_slice(GO_PIECES[(bits % GO_PIECES.len() as u64) as usize]);
        }
        out
    }

    // Every Go byte string has one port form that gives the same bytes back,
    // counts the same UTF-16 units and offsets, and sorts as Go.
    #[test]
    fn go_string_port_form_is_injective() {
        let mut seed = 0x51_7CC1_B727_220Au64;
        let mut values: Vec<(Vec<u8>, String)> = Vec::new();
        for _ in 0..4_000 {
            let bytes = random_go_bytes(&mut seed);
            let text = go_string_from_bytes(bytes.clone());
            assert_eq!(&*go_string_bytes(&text), &bytes[..], "{text:?}");
            assert_eq!(utf16_len(&text), go_utf16_len(&bytes), "{text:?}");
            assert_eq!(go_byte_offset(&text, text.len() as i32), bytes.len() as i32);
            // Walk the units forward, check offsets and the backward read.
            let mut boundaries = vec![0usize];
            let mut i = 0;
            while i < text.len() {
                let (unit, size) = go_unit_at(&text, i);
                i += size;
                assert_eq!(go_unit_before(&text, i), (unit, size), "{text:?} at {i}");
                boundaries.push(i);
            }
            for &at in &boundaries {
                let go = go_byte_offset(&text, at as i32);
                assert_eq!(port_byte_offset(&text, go), at as i32, "{text:?} at {at}");
                assert_eq!(&*go_string_bytes(&text[..at]), &bytes[..go as usize]);
            }
            // An offset `k` bytes into a unit of `g` Go bytes is Go offset
            // `min(k, g)` in the unit, and each Go offset maps back.
            for pos in 0..=text.len() {
                let unit_start = *boundaries.iter().rfind(|&&b| b <= pos).unwrap();
                let base = go_byte_offset(&text, unit_start as i32) as usize;
                let cut = go_unit_cut_at(&text, pos);
                let go = if unit_start == pos {
                    assert_eq!(cut, None, "{text:?} at {pos}");
                    base
                } else {
                    let (unit, size) = go_unit_at(&text, unit_start);
                    assert_eq!(cut, Some((unit_start, unit, size)), "{text:?} at {pos}");
                    base + (pos - unit_start).min(unit.go_len())
                };
                assert_eq!(
                    go_byte_offset(&text, pos as i32),
                    go as i32,
                    "{text:?} at {pos}"
                );
            }
            for go in 0..=bytes.len() as i32 {
                let pos = port_byte_offset(&text, go);
                assert_eq!(go_byte_offset(&text, pos), go, "{text:?} at Go {go}");
            }
            values.push((bytes, text));
        }
        for pair in values.windows(2) {
            let (ga, a) = &pair[0];
            let (gb, b) = &pair[1];
            assert_eq!(compare_go_strings(a, b), ga.cmp(gb), "{a:?} {b:?}");
            assert_eq!(a == b, ga == gb, "{a:?} {b:?}");
        }
    }

    /// `utf16_len_of_range` is Go `core.UTF16Len(s[start:end])` when the
    /// range cuts a char. The 9 slices and their Go counts are from the Go
    /// model of the sweepN2 11133 panic (`utf16cut/main.go`, Go 1.27.1, the
    /// pin N `UTF16Len`): the source map line of `parserSkippedTokens16.ts`
    /// with its 2-byte char, and cuts of a 3-byte and a 4-byte char. Each
    /// other range of the two texts must also count as Go counts its bytes.
    #[test]
    fn utf16_len_of_range_counts_cut_chars_as_go() {
        let line = "function Foo      () \u{AC}   { }";
        let text = "x\u{20AC}y\u{1F600}z";
        let go_counts = [
            (line, 0, 22, 22),
            (line, 21, 22, 1),
            (line, 22, 25, 3),
            (line, 0, 25, 24),
            (text, 0, 3, 3),
            (text, 2, 4, 2),
            (text, 0, 7, 5),
            (text, 5, 9, 2),
            (text, 3, 6, 3),
        ];
        for (s, start, end, go) in go_counts {
            assert_eq!(
                utf16_len_of_range(s, start, end),
                go,
                "{s:?}[{start}:{end}]"
            );
        }
        for s in [line, text] {
            for start in 0..=s.len() {
                for end in start..=s.len() {
                    let go = go_utf16_len(&s.as_bytes()[start..end]);
                    assert_eq!(
                        utf16_len_of_range(s, start, end),
                        go,
                        "{s:?}[{start}:{end}]"
                    );
                }
            }
        }
        // Port forms with marker units: a range edge in a unit is Go offset
        // `go_byte_offset` there. The texts are the srcmap1 p3 repros
        // (`switch` with an invalid byte, a WTF-8 surrogate or U+FDD0 where
        // the printer writes a token) and random Go bytes.
        let mut texts: Vec<Vec<u8>> = vec![
            b"switch\xAC (e) {".to_vec(),
            b"switch\xED\xA0\x80 (e) {".to_vec(),
            "switch\u{FDD0} (e) { case 1: }".as_bytes().to_vec(),
            "\u{FDD0}\u{FDD0}\u{FDD0}\u{10F780}\u{FDD0}\u{10F780}"
                .as_bytes()
                .to_vec(),
        ];
        let mut seed = 0x2B99_D1E0_5A73_C4F1u64;
        texts.extend((0..1_000).map(|_| random_go_bytes(&mut seed)));
        for bytes in texts {
            let s = go_string_from_bytes(bytes.clone());
            for start in 0..=s.len() {
                let go_start = go_byte_offset(&s, start as i32) as usize;
                for end in start..=s.len() + 1 {
                    let go_end = go_byte_offset(&s, end as i32) as usize;
                    let go = go_utf16_len(&bytes[go_start..go_end.min(bytes.len())])
                        + go_end.saturating_sub(bytes.len()) as i32;
                    assert_eq!(
                        utf16_len_of_range(&s, start, end),
                        go,
                        "{s:?}[{start}:{end}]"
                    );
                }
            }
        }
        // The p3 repro split, as the printer cache counts it: `[6:7]` then
        // `[7:]` against Go `[6:7]` then `[7:]` (srcmap1 skeptic: Go source
        // column 13 on l1, tsgo 17).
        let s = go_string_from_bytes(b"switch\xAC (e) {".to_vec());
        assert_eq!(
            utf16_len_of_range(&s, 0, 7) + utf16_len_of_range(&s, 7, s.len()),
            go_utf16_len(b"switch\xAC (e) {")
        );
    }

    // A WTF-8 surrogate in source text is 3 invalid byte units. A string
    // value fuses them into the lone surrogate unit that an escape gives,
    // and `decode_js_string_rune` reads both as the surrogate, as Go.
    #[test]
    fn surrogate_bytes_fuse_into_one_unit() {
        let source = go_string_from_bytes(b"a\xED\xA0\x80\xED\xB0\x80\xEDb".to_vec());
        let (unit, _) = go_unit_at(&source, 1);
        assert_eq!(unit, GoUnit::InvalidByte(0xED));
        assert_eq!(decode_js_string_rune(&source[1..]).0, 0xD800);
        let value = fuse_surrogate_bytes(&source);
        let escaped = format!(
            "a{}{}{}b",
            encode_js_string_rune(0xD800),
            encode_js_string_rune(0xDC00),
            &source[source.len() - 8..source.len() - 1]
        );
        assert_eq!(value, escaped);
        assert_eq!(go_string_bytes(&value), go_string_bytes(&source));
        assert_eq!(
            combine_surrogate_pairs(&value),
            format!("a\u{10000}{}b", &source[source.len() - 8..source.len() - 1])
        );
        assert!(matches!(
            fuse_surrogate_bytes("a\u{FDD0}\u{FDD0}"),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    // Go `strings.ToValidUTF8` replaces each run of invalid bytes once and
    // keeps real U+FFFD and U+FDD0 chars.
    #[test]
    fn to_valid_utf8_replaces_runs() {
        let text = go_string_from_bytes(
            "a\u{FFFD}\u{FDD0}"
                .bytes()
                .chain(*b"\xFF\xED\xA0\x80b\x80")
                .collect(),
        );
        assert_eq!(
            go_to_valid_utf8(&text),
            "a\u{FFFD}\u{FDD0}\u{FDD0}\u{FFFD}b\u{FFFD}"
        );
        let fused = fuse_surrogate_bytes(&text);
        assert_eq!(go_to_valid_utf8(&fused), go_to_valid_utf8(&text));
    }

    // Go `strings.Map` passes each invalid byte as U+FFFD and writes the
    // result. A real U+FDD0 keeps its port form.
    #[test]
    fn map_runes_maps_invalid_bytes() {
        let text = go_string_from_bytes("A\u{FDD0}".bytes().chain(*b"\x80\xED\xA0\x80").collect());
        let lower = |ch: char| ch.to_ascii_lowercase();
        assert_eq!(
            go_map_runes(&text, lower),
            "a\u{FDD0}\u{FDD0}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}"
        );
        let fused = fuse_surrogate_bytes(&text);
        assert_eq!(go_map_runes(&fused, lower), go_map_runes(&text, lower));
    }

    // Go joins, searches and slices the bytes of strings. The Go byte helpers
    // do the same on port forms, and joins give the one value form.
    #[test]
    fn go_byte_helpers_follow_go_bytes() {
        let value = |bytes: &[u8]| go_value_from_bytes(bytes).into_owned();
        // A join of invalid bytes can be a valid char or a lone surrogate.
        let joined = format!("{}{}", value(b"\xC3"), value(b"\xA9"));
        assert_eq!(go_value(&joined), "\u{E9}");
        let joined = format!("{}{}", value(b"\xED"), value(b"\xA0\x80"));
        assert_eq!(go_value(&joined), encode_js_string_rune(0xD800));
        // A search never matches inside a unit, and can match inside a char.
        let a80 = value(b"a\x80");
        assert!(!go_has_suffix(&a80, "\u{10F780}"));
        assert!(go_has_suffix(&a80, &value(b"\x80")));
        assert!(go_has_suffix("\u{E9}", &value(b"\xA9")));
        assert_eq!(go_slice("\u{E9}", 0, 1), value(b"\xC3"));
        // Go `len` and `[]rune`.
        let fdd0 = value("\u{FDD0}".as_bytes());
        assert_eq!((go_len(&a80), go_len(&fdd0)), (2, 3));
        assert_eq!(go_runes(&a80), ['a', '\u{FFFD}']);
        assert_eq!(go_runes(&fdd0), ['\u{FDD0}']);
    }

    // Go's internal symbol name prefix is the byte 0xFE. Its port form is
    // the invalid byte unit, so source text with that byte names the same
    // symbols as in Go, and a real U+FFFE stays an ordinary char.
    #[test]
    fn internal_symbol_name_prefix_is_byte_fe() {
        let prefix = crate::ast::INTERNAL_SYMBOL_NAME_PREFIX;
        assert_eq!(go_string_from_bytes(b"\xFE".to_vec()), prefix);
        assert_eq!(
            go_unit_at(prefix, 0),
            (GoUnit::InvalidByte(0xFE), prefix.len())
        );
        assert_eq!(go_runes("\u{FFFE}"), ['\u{FFFE}']);
        // Go replaces each byte 0xFE, and a U+FDD0 unit before a real
        // U+10F7FE char holds no such byte.
        let escape = crate::ast::escape_all_internal_symbol_names;
        assert_eq!(escape(&format!("{prefix}type{prefix}")), "__type__");
        let fdd0_then_char = go_string_from_utf8("\u{FDD0}\u{10F7FE}".to_string());
        assert_eq!(escape(&fdd0_then_char), fdd0_then_char);
    }

    /// `compute_ecma_line_starts` written as a plain char scan.
    fn line_starts_by_char(text: &str) -> Vec<i32> {
        let mut starts = vec![0];
        let mut chars = text.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if !is_line_break(ch) {
                continue;
            }
            let crlf = ch == '\r' && chars.next_if(|&(_, next)| next == '\n').is_some();
            starts.push((i + ch.len_utf8() + usize::from(crlf)) as i32);
        }
        starts
    }

    #[test]
    fn ecma_line_starts_match_char_scan() {
        const PIECES: [&str; 8] = [
            "a",
            " ",
            "\n",
            "\r",
            "\r\n",
            "\u{2028}",
            "\u{2029}",
            "é\u{2000}",
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..20_000 {
            let mut text = String::new();
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut bits = seed;
            for _ in 0..(bits % 20) {
                bits = bits.rotate_right(3) ^ seed;
                text.push_str(PIECES[(bits % 8) as usize]);
            }
            assert_eq!(
                compute_ecma_line_starts(&text),
                line_starts_by_char(&text),
                "{text:?}"
            );
        }
    }

    /// One buffer pair used for many pairs, longer then shorter, gives the
    /// distances that new buffers give.
    #[test]
    fn levenshtein_reused_buffers_match_new_buffers() {
        let words = [
            "getSpellingSuggestion",
            "getSpelingSugestion",
            "GETSPELLINGSUGGESTION",
            "spelling",
            "Spellings",
            "x",
            "",
            "\u{c9}t\u{e9}",
            "\u{e9}t\u{c9}s",
        ];
        let mut reused = LevenshteinBuffers::default();
        for a in words {
            for b in words {
                let a: Vec<char> = a.chars().collect();
                let b: Vec<char> = b.chars().collect();
                for max_value in [0.9, 2.9, 8.9, 30.0] {
                    let fresh =
                        levenshtein_with_max(&mut LevenshteinBuffers::default(), &a, &b, max_value);
                    let again = levenshtein_with_max(&mut reused, &a, &b, max_value);
                    assert_eq!(fresh.to_bits(), again.to_bits(), "{a:?} {b:?} {max_value}");
                }
            }
        }
    }

    /// Go core.go:590 getSpellingSuggestion as written, with
    /// `strings.Compare`: a new rune slice and new Levenshtein buffers for
    /// each candidate. Only for valid UTF-8, where Go's `len` is `str::len`
    /// and `[]rune` is `chars`.
    fn go_get_spelling_suggestion(name: &str, candidates: &[&str], max_candidates: i32) -> String {
        let rune_name: Vec<char> = name.chars().collect();
        let maximum_length_difference = 2.max((rune_name.len() as f64 * 0.34) as usize);
        let mut best_distance = (rune_name.len() as f64 * 0.4).floor() + 0.9;
        let mut best_candidate = String::new();
        let mut has_best = false;
        let mut checked_candidates = 0;
        for &candidate_name in candidates {
            checked_candidates += 1;
            if max_candidates > 0 && checked_candidates > max_candidates {
                return String::new();
            }
            let max_len = candidate_name.len().max(rune_name.len());
            let min_len = candidate_name.len().min(rune_name.len());
            if !candidate_name.is_empty() && max_len - min_len <= maximum_length_difference {
                if candidate_name == name {
                    continue;
                }
                if candidate_name.len() < 3 && !go_equal_fold(candidate_name, name) {
                    continue;
                }
                let candidate_runes: Vec<char> = candidate_name.chars().collect();
                let distance = go_levenshtein_with_max(&rune_name, &candidate_runes, best_distance);
                if distance < 0.0 {
                    continue;
                }
                if distance < best_distance {
                    best_distance = distance;
                    best_candidate = candidate_name.to_string();
                    has_best = true;
                } else if !has_best || candidate_name < best_candidate.as_str() {
                    best_candidate = candidate_name.to_string();
                    has_best = true;
                }
            }
        }
        best_candidate
    }

    /// Go `strings.EqualFold` for the words of the test (no rune with a
    /// special fold).
    fn go_equal_fold(a: &str, b: &str) -> bool {
        a.chars().count() == b.chars().count()
            && a.chars()
                .zip(b.chars())
                .all(|(x, y)| x == y || x.to_lowercase().eq(y.to_lowercase()))
    }

    /// Go core.go:650 levenshteinWithMax as written, on new buffers.
    fn go_levenshtein_with_max(s1: &[char], s2: &[char], max_value: f64) -> f64 {
        let mut previous = vec![0.0; s2.len() + 1];
        let mut current = vec![0.0; s2.len() + 1];
        let big = max_value + 0.01;
        for (i, slot) in previous.iter_mut().enumerate() {
            *slot = i as f64;
        }
        for i in 1..=s1.len() {
            let c1 = s1[i - 1];
            let min_j = ((i as f64 - max_value).ceil() as usize).max(1);
            let max_j = ((max_value + i as f64).floor() as usize).min(s2.len());
            let mut col_min = i as f64;
            current[0] = col_min;
            for slot in &mut current[1..min_j] {
                *slot = big;
            }
            for j in min_j..=max_j {
                let substitution_distance =
                    if unicode_to_lower(s1[i - 1]) == unicode_to_lower(s2[j - 1]) {
                        previous[j - 1] + 0.1
                    } else {
                        previous[j - 1] + 2.0
                    };
                let dist = if c1 == s2[j - 1] {
                    previous[j - 1]
                } else {
                    (previous[j] + 1.0).min((current[j - 1] + 1.0).min(substitution_distance))
                };
                current[j] = dist;
                col_min = col_min.min(dist);
            }
            for slot in &mut current[max_j + 1..] {
                *slot = big;
            }
            if col_min > max_value {
                return -1.0;
            }
            std::mem::swap(&mut previous, &mut current);
        }
        let res = previous[s2.len()];
        if res > max_value { -1.0 } else { res }
    }

    /// One `get_spelling_suggestion` call reuses its rune buffer
    /// (`candidate_runes`, clear and extend) and its Levenshtein buffers for
    /// every candidate. With candidates of falling, rising and mixed length,
    /// each call picks the candidate of Go's code, which makes both anew per
    /// candidate.
    #[test]
    fn spelling_suggestion_with_reused_buffers_matches_go() {
        let falling = [
            "getSpellingSuggestionWithMaxCandidateCount",
            "getSpellingSuggestionForStrings",
            "getSpellingSuggestions",
            "GETSPELLINGSUGGESTION",
            "getSpellingSuggestion",
            "getSpelingSugestion",
            "spellingSuggestion",
            "assertNevers",
            "Spellings",
            "spelings",
            "Spelling",
            "\u{e9}t\u{e9}s",
            "\u{c9}T\u{c9}",
            "spel",
            "abd",
            "Abc",
            "ab",
            "\u{c9}",
            "X",
            "x",
        ];
        let rising: Vec<&str> = falling.iter().rev().copied().collect();
        // Long and short in turn: each candidate's runes and rows are
        // longer or shorter than the ones before.
        let mixed: Vec<&str> = (0..falling.len())
            .map(|i| {
                falling[if i % 2 == 0 {
                    i / 2
                } else {
                    falling.len() - 1 - i / 2
                }]
            })
            .collect();
        let names = [
            "getSpellingSuggestion",
            "getSpelingSuggestion",
            "getspellingsuggestions",
            "spelling",
            "Spellingz",
            "assertNever",
            "abc",
            "\u{e9}t\u{e9}",
            "\u{e9}",
            "x",
        ];
        let mut found = 0;
        for candidates in [&falling[..], &rising[..], &mixed[..]] {
            for name in names {
                // 5 stops at the 6th candidate (Go returns the zero value);
                // 20 checks them all, as 0 does.
                for max_candidates in [0, 5, 20] {
                    let go = go_get_spelling_suggestion(name, candidates, max_candidates);
                    let owned = candidates.iter().map(|c| c.to_string());
                    let port = if max_candidates == 0 {
                        get_spelling_suggestion_for_strings(name, owned)
                    } else {
                        get_spelling_suggestion_with_max_candidate_count(
                            name,
                            owned,
                            |c| c.clone(),
                            |a, b| a.cmp(b) as i32,
                            max_candidates,
                        )
                    };
                    assert_eq!(port, go, "{name:?} {max_candidates} {candidates:?}");
                    found += usize::from(!go.is_empty());
                }
            }
        }
        // Every call with no limit or a limit of 20 finds a candidate, so the
        // distances decide the answers.
        assert_eq!(found, 60);
    }

    /// A candidate with a Go string marker (an invalid byte, a lone
    /// surrogate's bytes or a real U+FDD0) is measured on its Go runes
    /// (`go_runes`: one U+FFFD per invalid byte), not on the chars of its
    /// port form, and ties sort by Go bytes. The answers come from Go
    /// core.go:590 getSpellingSuggestion at pin N, run on the same Go
    /// strings (`GetSpellingSuggestion` with `strings.Compare`, from the Go
    /// test `target/continuation-r97-goport/followups10/go/
    /// spelling_marker_test.go` run with `go test -overlay`).
    #[test]
    fn spelling_suggestion_reads_go_runes_of_marked_candidates() {
        let port = |bytes: &[u8]| go_string_from_bytes(bytes.to_vec());
        // (name, candidates, Go answer), all as Go bytes.
        let cases: [(&[u8], &[&[u8]], &[u8]); 9] = [
            // ab U+FFFD cd: equal runes, distance 0. On the port chars
            // (marker, unit char) the distance is 3, over the limit 2.9.
            ("ab\u{FFFD}cd".as_bytes(), &[b"ab\xffcd"], b"ab\xffcd"),
            // A real U+FDD0 is one rune (M + M in the port form).
            (
                "ab\u{FDD0}cd".as_bytes(),
                &["ab\u{FDD0}ce".as_bytes()],
                "ab\u{FDD0}ce".as_bytes(),
            ),
            // The 3 bytes of a lone surrogate are 3 runes U+FFFD.
            (
                "ab\u{FFFD}\u{FFFD}\u{FFFD}cd".as_bytes(),
                &[b"ab\xed\xa0\x80cd"],
                b"ab\xed\xa0\x80cd",
            ),
            // A tie (distance 1): Go bytes "X" < 0xFF.
            (b"abcd", &[b"ab\xffcd", b"abXcd"], b"abXcd"),
            // A marked name and a marked candidate.
            (b"ab\xffc", &[b"ab\xfec", b"abzc"], b"ab\xfec"),
            // Go `len` counts the 3 bytes of U+FFFD: 7 - 4 is over the
            // length limit 2, so only the invalid byte is a candidate.
            (
                b"abcd",
                &[b"ab\xffcd", "ab\u{FFFD}cd".as_bytes()],
                b"ab\xffcd",
            ),
            // A tie (distance 2) between U+FFFD (EF BF BD) and the byte FF:
            // Go bytes put U+FFFD first, in both orders. The port form of
            // FF starts with the marker (EF B7 90), which `str` order puts
            // first.
            (
                b"abcdZefg",
                &[b"abcd\xffefg", "abcd\u{FFFD}efg".as_bytes()],
                "abcd\u{FFFD}efg".as_bytes(),
            ),
            (
                b"abcdZefg",
                &["abcd\u{FFFD}efg".as_bytes(), b"abcd\xffefg"],
                "abcd\u{FFFD}efg".as_bytes(),
            ),
            // No candidate is close enough: the Go zero value.
            (b"abcdZefg", &[b"\xff\xfe\xfd\xfc\xfb\xfa\xf9"], b""),
        ];
        for (name, candidates, go) in cases {
            let answer = get_spelling_suggestion_for_strings(
                &port(name),
                candidates.iter().map(|candidate| port(candidate)),
            );
            assert_eq!(answer, port(go), "{name:?} {candidates:?}");
        }
    }

    /// In a string value, the 3 bytes of a lone surrogate are one fused unit
    /// (`GoUnit::Surrogate`, `go_value_from_bytes`), not 3 invalid byte units
    /// as in source text. Go reads the 3 bytes as 3 runes U+FFFD, counts 3
    /// bytes in `len` and compares them as bytes (80 < ED < FF). The answers
    /// come from Go core.go:635 GetSpellingSuggestionForStrings at pin N, run
    /// on the same Go strings (the Go test `target/continuation-r97-goport/
    /// followups11/go/spelling_fused_test.go`, run with `go test -overlay`).
    #[test]
    fn spelling_suggestion_reads_fused_surrogate_units() {
        let value = |bytes: &[u8]| go_value_from_bytes(bytes).into_owned();
        // The value form of "ab" U+D800 "cd" has a fused unit at byte 2.
        assert_eq!(
            go_unit_at(&value(b"ab\xed\xa0\x80cd"), 2).0,
            GoUnit::Surrogate(0xD800)
        );
        let fffd3 = "ab\u{FFFD}\u{FFFD}\u{FFFD}cd".as_bytes();
        // (name, candidates, Go answer), all as Go bytes.
        let cases: [(&[u8], &[&[u8]], &[u8]); 8] = [
            // 3 runes U+FFFD on each side: distance 0.
            (fffd3, &[b"ab\xed\xa0\x80cd"], b"ab\xed\xa0\x80cd"),
            // A tie with 3 invalid bytes. Go bytes put ED before FF, in both
            // orders. In `str` order the port form of the unit (marker,
            // U+10F800) comes after that of FF (marker, U+10F7FF).
            (
                fffd3,
                &[b"ab\xff\xfe\xfdcd", b"ab\xed\xa0\x80cd"],
                b"ab\xed\xa0\x80cd",
            ),
            (
                fffd3,
                &[b"ab\xed\xa0\x80cd", b"ab\xff\xfe\xfdcd"],
                b"ab\xed\xa0\x80cd",
            ),
            // Go bytes put 80 before ED.
            (
                fffd3,
                &[b"ab\x80\x81\x82cd", b"ab\xed\xa0\x80cd"],
                b"ab\x80\x81\x82cd",
            ),
            // Go `len` of the unit is 3, as the name has 3 runes. The port
            // form has 7 bytes, which is over the length limit 2.
            (
                "\u{FFFD}\u{FFFD}\u{FFFD}".as_bytes(),
                &[b"\xed\xa0\x80"],
                b"\xed\xa0\x80",
            ),
            // A fused name: U+DC00 is also 3 runes U+FFFD, distance 0.
            (
                b"ab\xed\xa0\x80cd",
                &[b"ab\xed\xb0\x80cd", b"abXcd"],
                b"ab\xed\xb0\x80cd",
            ),
            // The name itself is not a suggestion: the Go zero value.
            (b"ab\xed\xa0\x80cd", &[b"ab\xed\xa0\x80cd"], b""),
            // Go `len` 7 against 4 runes is over the length limit 2.
            (b"abcd", &[b"ab\xed\xa0\x80cd"], b""),
        ];
        for (name, candidates, go) in cases {
            let answer = get_spelling_suggestion_for_strings(
                &value(name),
                candidates.iter().map(|candidate| value(candidate)),
            );
            assert_eq!(answer, value(go), "{name:?} {candidates:?}");
        }
    }

    /// The tables of `special_casing_mapping` (js_case_tables.rs): the runs
    /// are sorted, do not overlap and map to chars, and the other entries
    /// are not in a run. go_baselines `test_js_casing` tests the casing.
    #[test]
    fn case_tables_hold_go_special_casing_mappings() {
        use super::CaseMapping::{Char, Str};
        use super::js_case_tables::{CASE_RANGES, SPECIAL_CASE_MAPPINGS, UPPER_LOWER};
        use super::special_casing_mapping;
        let mut next = 0;
        for &(lo, hi, lower, upper) in CASE_RANGES {
            assert!(next <= lo && lo <= hi, "{lo:X}");
            assert_eq!(lower == UPPER_LOWER, upper == UPPER_LOWER, "{lo:X}");
            next = hi + 1;
            for code in lo..=hi {
                // U+FFFD is the fallback of an invalid code point; it has no case.
                let mapping = special_casing_mapping(char::from_u32(code).unwrap());
                assert!(
                    matches!(mapping, Some((Char(l), Char(u)))
                        if l != char::REPLACEMENT_CHARACTER && u != char::REPLACEMENT_CHARACTER),
                    "{code:X} {mapping:?}"
                );
            }
        }
        for &(code, ..) in SPECIAL_CASE_MAPPINGS {
            let mapping = special_casing_mapping(char::from_u32(code).unwrap());
            assert!(matches!(mapping, Some((Str(_), Str(_)))), "{code:X}");
        }
        // A delta run, both ends of an alternating run, a string entry, none.
        let cases = [
            ('A', Some((Char('a'), Char('A')))),
            ('\u{100}', Some((Char('\u{101}'), Char('\u{100}')))),
            ('\u{12F}', Some((Char('\u{12F}'), Char('\u{12E}')))),
            ('\u{DF}', Some((Str("\u{DF}"), Str("SS")))),
            ('1', None),
        ];
        for (r, expected) in cases {
            assert_eq!(special_casing_mapping(r), expected, "{r:?}");
        }
    }

    /// Every kind from FirstKeyword to LastKeyword has its text in both
    /// keyword tables, as in Go `textToKeyword`. The LS keyword completions
    /// read each of these kinds through `token_to_string`, so a kind without
    /// text gives an item with an empty label.
    #[test]
    fn every_keyword_kind_has_its_text() {
        use super::{SyntaxKind, TEXT_TO_KEYWORD, string_to_token, token_to_string};
        assert_eq!(
            TEXT_TO_KEYWORD,
            crate::frontend::scanner::scanner_p1::TEXT_TO_KEYWORD
        );
        for i in SyntaxKind::FIRST_KEYWORD as u16..=SyntaxKind::LAST_KEYWORD as u16 {
            let kind = SyntaxKind::try_from(i).expect("keyword kind");
            let text = token_to_string(kind);
            assert!(!text.is_empty(), "{kind:?}");
            assert_eq!(string_to_token(text), kind, "{text}");
        }
    }
}

#[cfg(test)]
mod debug_site_tests {
    use super::get_text_of_node_from_source_text;
    use crate::core::go_panic_text;
    use crate::prelude::*;

    // Go `GetTextOfNodeFromSourceText` (scanner/utilities.go:97) runs
    // `debug.FailBadSyntaxKind(node, "Unexpected reparser-transformed node kind")`
    // for a reparser-transformed literal that is not a string literal or an
    // identifier. The reparser makes no such node, so the test sets the flag
    // on a synthetic numeric literal (the nodes of a parsed file are frozen).
    #[test]
    fn reparser_transformed_numeric_literal_is_a_go_debug_failure() {
        let literal = NodeFactory::new().new_numeric_literal("1", TokenFlags::NONE);
        set_node_loc(literal, TextRange::new(0, 1));
        set_node_flags(
            literal,
            literal.flags() | NodeFlags::REPARSER_TRANSFORMED_LITERAL,
        );
        let got = go_panic_text(|| {
            get_text_of_node_from_source_text("1;", literal, false);
        });
        assert_eq!(
            got,
            "Debug failure. Unexpected reparser-transformed node kind\nNode KindNumericLiteral was unexpected."
        );
    }
}

#[cfg(test)]
mod position_panic_tests {
    use super::{
        compute_ecma_line_starts, ecma_line_and_utf16_character_of_text_position,
        get_ecma_line_and_utf16_character_of_position,
    };
    use crate::core::go_panic_text;
    use crate::frontend::parser::{SourceFileParseOptions, parse_source_file};
    use crate::frontend::tspath::Path;
    use crate::prelude::*;

    // Go `GetECMALineAndUTF16CharacterOfPosition` (scanner.go:2684) on a
    // `pos` out of the text: `lineMap[-1]` and `text[lineMap[line]:pos]`
    // panic with these runtime texts (the pin N oracle gives the same for a
    // bad diagnostic pos in a `.tsbuildinfo`, tsctests::build_info_corrupt).
    // Both port forms (a file node, and a text with its line map) panic as
    // Go, not with a Rust index panic.
    #[test]
    fn a_position_out_of_the_text_panics_as_go() {
        let text = "let a = 1;\nlet é = 2;\n";
        let file = parse_source_file(
            &SourceFileParseOptions {
                file_name: "/a.ts".to_string(),
                path: Path("/a.ts".to_string()),
                ..Default::default()
            },
            text,
            ScriptKind::TS,
        )
        .root;
        let line_map = compute_ecma_line_starts(text);
        let both = |pos: i32| {
            let node = go_panic_text(move || {
                get_ecma_line_and_utf16_character_of_position(file, pos);
            });
            let line_map = line_map.clone();
            let plain = go_panic_text(move || {
                ecma_line_and_utf16_character_of_text_position(&line_map, text, pos);
            });
            assert_eq!(node, plain, "pos {pos}");
            node
        };
        assert_eq!(both(-1), "runtime error: index out of range [-1]");
        assert_eq!(
            both(30),
            "runtime error: slice bounds out of range [:30] with length 23"
        );
        assert_eq!(
            get_ecma_line_and_utf16_character_of_position(file, 23),
            (2, 0)
        );
        assert_eq!(
            ecma_line_and_utf16_character_of_text_position(&line_map, text, 17),
            (1, 5)
        );
    }
}
