//! Go `unicode` functions (go1.27.1 `src/unicode/letter.go`) over the
//! Unicode 17.0.0 tables of `unicode_tables.rs`. The Rust `char` methods use
//! the tables of the Rust version, which can be newer or older.
//!
//! PORT: few runs read the tables, so the binary has them packed. Only
//! `parts/goport_util/build.rs` compiles `unicode_tables.rs` (62 KB of ranges).
//! It packs the category of each code point and its script, not a table for
//! each category and script: `category` and `script` give the code points of a
//! Go table.

use crate::packed::{Reader, unpack_bytes};
use goport_cell::once::LazyLock;

// Go: unicode/letter.go:10 MaxRune
const MAX_RUNE: i32 = 0x10FFFF;

// Go: unicode/letter.go:12 MaxASCII
const MAX_ASCII: u32 = 0x7F;

// Go: unicode/letter.go:13 MaxLatin1
const MAX_LATIN1: u32 = 0xFF;

// Go: unicode/letter.go:71 UpperCase
/// Index into the Delta arrays inside CaseRanges for case mapping.
const UPPER_CASE: usize = 0;

// Go: unicode/letter.go:72 LowerCase
const LOWER_CASE: usize = 1;

/// The code points of a Go `RangeTable`: sorted ranges (first, last).
pub type Ranges = Vec<(u32, u32)>;

/// Named sets that hold each code point once.
struct Partition {
    names: Vec<&'static str>,
    /// The first code point of each run and the index of its set in `names`.
    runs: Vec<(u32, u8)>,
}

impl Partition {
    fn read(reader: &mut Reader) -> Self {
        let names = (0..reader.int()).map(|_| reader.text()).collect();
        let sets: Vec<u8> = (0..reader.int()).map(|_| reader.int() as u8).collect();
        let mut start = 0;
        let run = |set| {
            let run = (start, set);
            start += reader.int();
            run
        };
        let runs = sets.into_iter().map(run).collect();
        Self { names, runs }
    }

    /// The index of the set that has `r`.
    fn set_of(&self, r: char) -> usize {
        let next = self
            .runs
            .partition_point(|&(start, _)| start <= u32::from(r));
        self.runs[next - 1].1.into()
    }

    /// The code points of the sets that `includes` takes, or `None` when it
    /// takes none.
    fn ranges(&self, includes: impl Fn(&str) -> bool) -> Option<Ranges> {
        let mut ranges = Ranges::new();
        for (i, &(start, set)) in self.runs.iter().enumerate() {
            if !includes(self.names[usize::from(set)]) {
                continue;
            }
            let next = self.runs.get(i + 1);
            let end = next.map_or(MAX_RUNE as u32, |&(start, _)| start - 1);
            match ranges.last_mut() {
                Some(last) if last.1 + 1 == start => last.1 = end,
                _ => ranges.push((start, end)),
            }
        }
        (!ranges.is_empty()).then_some(ranges)
    }
}

struct CategoryTables {
    /// The 30 categories with a two-letter name.
    categories: Partition,
    /// In the order of `Property`: the sorted bounds of each one. The code
    /// points from an odd bound to the next bound have the property.
    properties: Vec<Vec<u32>>,
}

static CATEGORIES: LazyLock<CategoryTables> = LazyLock::new(|| {
    let packed = include_bytes!(concat!(env!("OUT_DIR"), "/unicode.bin"));
    let mut reader = Reader(unpack_bytes(packed).leak());
    let categories = Partition::read(&mut reader);
    let properties = (0..reader.int()).map(|_| read_property(&mut reader, &categories));
    CategoryTables {
        properties: properties.collect(),
        categories,
    }
});

/// The bounds of a property that the code points of some categories have, with
/// exceptions.
// PERF: one table for `has_property`. A search in the categories and one in the
// exceptions cost 4% of a program with only non-ASCII names.
fn read_property(reader: &mut Reader, categories: &Partition) -> Vec<u32> {
    // Bit n is set for category n.
    let sets = reader.int();
    let (mut bounds, mut has_property) = (Vec::new(), false);
    for &(start, set) in &categories.runs {
        if has_property != (sets >> set & 1 != 0) {
            has_property = !has_property;
            bounds.push(start);
        }
    }
    for (first, last) in reader.ranges() {
        for bound in [first, last + 1] {
            let next = bounds.partition_point(|&other| other < bound);
            bounds.insert(next, bound);
        }
    }
    bounds
}

/// The properties in Go's stringutil tables, which are of Unicode 15.1.0.
#[derive(Clone, Copy)]
pub enum Property {
    /// Go `unicodeESNextIdentifierStart`.
    IdentifierStart,
    /// Go `unicodeESNextIdentifierPart`.
    IdentifierPart,
    /// Go `unicodeCasedRanges`.
    Cased,
    /// Go `unicodeCaseIgnorableRanges`.
    CaseIgnorable,
}

/// Go `unicode.Is(table, r)` for the table of `property`.
#[must_use]
pub fn has_property(property: Property, r: char) -> bool {
    let bounds = &CATEGORIES.properties[property as usize];
    bounds.partition_point(|&bound| bound <= u32::from(r)) % 2 != 0
}

/// Whether `r` is in one of the sorted `ranges`.
#[must_use]
pub fn contains(ranges: &[(u32, u32)], r: char) -> bool {
    let next = ranges.partition_point(|&(first, _)| first <= u32::from(r));
    next > 0 && u32::from(r) <= ranges[next - 1].1
}

/// What only `\p{...}` in a Go regular expression reads.
struct ScriptTables {
    /// The scripts, and "" for the code points that have none.
    scripts: Partition,
    /// Go `FoldCategory` and `FoldScript`. No name is in both.
    folds: Vec<(&'static str, Ranges)>,
    /// Go `CategoryAliases`.
    category_aliases: Vec<(&'static str, &'static str)>,
}

static SCRIPTS: LazyLock<ScriptTables> = LazyLock::new(|| {
    let packed = include_bytes!(concat!(env!("OUT_DIR"), "/scripts.bin"));
    let mut reader = Reader(unpack_bytes(packed).leak());
    let reader = &mut reader;
    ScriptTables {
        scripts: Partition::read(reader),
        folds: (0..reader.int())
            .map(|_| (reader.text(), reader.ranges()))
            .collect(),
        category_aliases: (0..reader.int())
            .map(|_| (reader.text(), reader.text()))
            .collect(),
    }
});

/// The two-letter general category of `r`, such as "Lu".
#[must_use]
pub fn general_category(r: char) -> &'static str {
    let categories = &CATEGORIES.categories;
    categories.names[categories.set_of(r)]
}

/// Go `Categories[name]`.
#[must_use]
pub fn category(name: &str) -> Option<Ranges> {
    CATEGORIES.categories.ranges(|category| match name {
        "" => false,
        // Go: the cased letters.
        "LC" => matches!(category, "Lu" | "Ll" | "Lt"),
        name => category.starts_with(name),
    })
}

/// Go `Scripts[name]`.
#[must_use]
pub fn script(name: &str) -> Option<Ranges> {
    if name.is_empty() {
        return None;
    }
    SCRIPTS.scripts.ranges(|script| script == name)
}

/// The keys of Go `Scripts`.
pub fn script_names() -> impl Iterator<Item = &'static str> {
    SCRIPTS
        .scripts
        .names
        .iter()
        .copied()
        .filter(|name| !name.is_empty())
}

/// Go `FoldCategory[name]` for a category and `FoldScript[name]` for a script.
#[must_use]
pub fn fold(name: &str) -> Option<&'static Ranges> {
    let fold = SCRIPTS.folds.iter().find(|(key, _)| *key == name);
    fold.map(|(_, ranges)| ranges)
}

/// Go `CategoryAliases`: (alias, category).
#[must_use]
pub fn category_aliases() -> &'static [(&'static str, &'static str)] {
    &SCRIPTS.category_aliases
}

// Go: unicode/letter.go:184 IsUpper
/// IsUpper reports whether the rune is an upper case letter.
// PORT: Go reads the Latin-1 `properties` table (go1.27.1
// unicode/tables.go). Its `pLu` entries are A-Z, U+00C0-U+00D6 and
// U+00D8-U+00DE.
pub fn is_upper(r: char) -> bool {
    if u32::from(r) <= MAX_LATIN1 {
        return matches!(u32::from(r), 0x41..=0x5A | 0xC0..=0xD6 | 0xD8..=0xDE);
    }
    general_category(r) == "Lu"
}

// Go: unicode/letter.go:193 IsLower
/// IsLower reports whether the rune is a lower case letter.
// PORT: Go reads the Latin-1 `properties` table (go1.27.1
// unicode/tables.go). Its `pLl` entries are a-z, U+00B5, U+00DF-U+00F6 and
// U+00F8-U+00FF.
pub fn is_lower(r: char) -> bool {
    if u32::from(r) <= MAX_LATIN1 {
        return matches!(u32::from(r), 0x61..=0x7A | 0xB5 | 0xDF..=0xF6 | 0xF8..=0xFF);
    }
    general_category(r) == "Ll"
}

// Go: unicode/digit.go:8 IsDigit
/// IsDigit reports whether the rune is a decimal digit (Go `Digit` is
/// `_Nd`).
pub fn is_digit(r: char) -> bool {
    if u32::from(r) <= MAX_LATIN1 {
        return matches!(u32::from(r), 0x30..=0x39);
    }
    general_category(r) == "Nd"
}

/// Go `CaseRange`: the first and the last code point, and the deltas to upper
/// and to lower case.
// PORT: no caller maps to title case, so the third Go delta is not here.
type CaseRange = (u32, u32, [i32; 2]);

struct CaseTables {
    // Go: unicode/tables.go:9087 CaseRanges
    ranges: Vec<CaseRange>,
    // Go: unicode/tables.go:9816 caseOrbit
    orbit: Vec<(u32, u32)>,
}

static CASE_TABLES: LazyLock<CaseTables> = LazyLock::new(|| {
    let packed = include_bytes!(concat!(env!("OUT_DIR"), "/case_tables.bin"));
    let mut reader = Reader(packed);
    let ranges = reader.ranges().into_iter();
    CaseTables {
        ranges: ranges
            .map(|(lo, hi)| (lo, hi, [reader.signed(), reader.signed()]))
            .collect(),
        orbit: (0..reader.int())
            .map(|_| (reader.int(), reader.int()))
            .collect(),
    }
});

// Go: unicode/letter.go:211 lookupCaseRange
/// lookupCaseRange returns the CaseRange mapping for rune r or nil if no
/// mapping exists for r.
fn lookup_case_range(r: u32, case_range: &[CaseRange]) -> Option<&CaseRange> {
    let next = case_range.partition_point(|range| range.1 < r);
    case_range.get(next).filter(|range| range.0 <= r)
}

// Go: unicode/letter.go:231 convertCase
/// convertCase converts r to _case using CaseRange cr.
fn convert_case(case: usize, r: u32, cr: &CaseRange) -> u32 {
    let delta = cr.2[case];
    if delta > MAX_RUNE {
        // In an Upper-Lower sequence, which always starts with
        // an UpperCase letter, the real deltas always look like:
        //     {0, 1, 0}    UpperCase (Lower is next)
        //     {-1, 0, -1}  LowerCase (Upper, Title are previous)
        // The characters at even offsets from the beginning of the
        // sequence are upper case; the ones at odd offsets are lower.
        // The correct mapping can be done by clearing or setting the low
        // bit in the sequence offset.
        // The constants UpperCase and TitleCase are even while LowerCase
        // is odd so we take the low bit from _case.
        return cr.0 + (((r - cr.0) & !1) | (case as u32 & 1));
    }
    r.wrapping_add_signed(delta)
}

// Go: unicode/letter.go:251 to
/// to maps the rune using the specified case mapping.
// PORT: the callers pass UpperCase or LowerCase, so the `_case` range check
// is not ported. Go also reports whether caseRange had a mapping; Go `To`
// drops that result, so the port does not return it.
fn to(case: usize, r: u32, case_range: &[CaseRange]) -> u32 {
    match lookup_case_range(r, case_range) {
        Some(cr) => convert_case(case, r, cr),
        None => r,
    }
}

// Go: unicode/letter.go:262 To
/// To maps the rune to the specified case: UpperCase or LowerCase.
// PORT: CaseRanges maps each char to a char (the test checks every char),
// so the `unwrap_or` never applies.
fn to_case(case: usize, r: char) -> char {
    char::from_u32(to(case, u32::from(r), &CASE_TABLES.ranges)).unwrap_or(r)
}

// Go: unicode/letter.go:268 ToUpper
/// ToUpper maps the rune to upper case.
// PORT: Go's simple mapping (one rune to one rune) over the Unicode 17.0.0
// CaseRanges. Rust `char::to_uppercase` is the full mapping of the Rust
// Unicode version.
pub fn to_upper(r: char) -> char {
    if u32::from(r) <= MAX_ASCII {
        return r.to_ascii_uppercase();
    }
    to_case(UPPER_CASE, r)
}

// Go: unicode/letter.go:279 ToLower
/// ToLower maps the rune to lower case.
// PORT: Go's simple mapping (one rune to one rune) over the Unicode 17.0.0
// CaseRanges. Rust `char::to_lowercase` is the full mapping of the Rust
// Unicode version.
pub fn to_lower(r: char) -> char {
    if u32::from(r) <= MAX_ASCII {
        return r.to_ascii_lowercase();
    }
    to_case(LOWER_CASE, r)
}

/// `to_lower(r)` and `to_upper(r)`, with one search.
pub fn to_lower_and_upper(r: char) -> (char, char) {
    let Some(range) = lookup_case_range(u32::from(r), &CASE_TABLES.ranges) else {
        return (r, r);
    };
    let to = |case| char::from_u32(convert_case(case, u32::from(r), range)).unwrap_or(r);
    (to(LOWER_CASE), to(UPPER_CASE))
}

// Go: unicode/letter.go:354 SimpleFold
/// SimpleFold iterates over Unicode code points equivalent under
/// the Unicode-defined simple case folding. Among the code points
/// equivalent to rune (including rune itself), SimpleFold returns the
/// smallest rune > r if one exists, or else the smallest rune >= 0.
/// If r is not a valid Unicode code point, SimpleFold(r) returns r.
pub fn simple_fold(r: i32) -> i32 {
    if !(0..=MAX_RUNE).contains(&r) {
        return r;
    }
    let r = r as u32;
    // PORT: Go reads its table `asciiFold`.
    let folded = match r as u8 {
        _ if r > MAX_ASCII => fold_rune(r),
        b'k' => 0x212A, // Kelvin K
        b's' => 0x017F, // Old English long s
        c if c.is_ascii_alphabetic() => r ^ 0x20,
        _ => r,
    };
    folded as i32
}

/// `simple_fold` of a rune that is not ASCII.
fn fold_rune(r: u32) -> u32 {
    // Consult caseOrbit table for special cases.
    let CaseTables { ranges, orbit } = &*CASE_TABLES;
    if let Ok(i) = orbit.binary_search_by_key(&r, |&(from, _)| from) {
        return orbit[i].1;
    }

    // No folding specified. This is a one- or two-element
    // equivalence class containing rune and ToLower(rune)
    // and ToUpper(rune) if they are different from rune.
    let lower = to(LOWER_CASE, r, ranges);
    if lower != r {
        return lower;
    }
    to(UPPER_CASE, r, ranges)
}

/// Whether `a` and `b` are the same or in one orbit of `simple_fold`: the
/// test that Go `strings.EqualFold` does for each rune.
pub fn equal_fold(a: char, b: char) -> bool {
    if a.eq_ignore_ascii_case(&b) {
        return true;
    }
    if a.is_ascii() && b.is_ascii() {
        return false;
    }
    let (a, b) = (a as i32, b as i32);
    let mut r = simple_fold(a);
    while r != a && r != b {
        r = simple_fold(r);
    }
    r == b
}

#[cfg(test)]
mod tests {
    use super::*;

    // The values are go1.27.1 (Unicode 17.0.0), the toolchain of the pin N
    // oracle.

    // U+A7C0, U+A7C9 and U+A7D0 are Lu. U+A7CB and the Garay capitals
    // (U+10D50) are Lu from Unicode 16.0, so go1.27.1 says true for them
    // (go1.26.8 said false). Roman numerals (U+2160) and circled letters
    // (U+24B6) are `Other_Uppercase`, not Lu.
    #[test]
    fn is_upper_uses_unicode_17() {
        assert_eq!(crate::gostd::unicode_tables::VERSION, "17.0.0");
        for c in "AZ\u{C0}\u{DE}\u{100}\u{A7C0}\u{A7C9}\u{A7D0}\u{A7CB}\u{10D50}".chars() {
            assert!(is_upper(c), "{c:?}");
        }
        for c in "a_\u{D7}\u{DF}\u{FF}\u{2160}\u{24B6}".chars() {
            assert!(!is_upper(c), "{c:?}");
        }
        // go1.27.1: the count and the sum of the runes with IsUpper true
        // (go1.26.8: 1831 and 85_228_200).
        let upper = || (0..=0x10FFFF).filter(|&r| char::from_u32(r).is_some_and(is_upper));
        assert_eq!(upper().count(), 1886);
        assert_eq!(upper().map(u64::from).sum::<u64>(), 89_399_941);
    }

    // U+0295 is Ll in Unicode 15.0.0 and Lo from Unicode 16.0, so go1.27.1
    // says false for it. U+A7CD and the Garay small letters (U+10D70) are Ll
    // from Unicode 16.0. U+00AA and U+2170 are `Other_Lowercase`, not Ll.
    #[test]
    fn is_lower_uses_unicode_17() {
        for c in "az\u{B5}\u{DF}\u{F8}\u{FF}\u{101}\u{A7CD}\u{10D70}".chars() {
            assert!(is_lower(c), "{c:?}");
        }
        for c in "A_\u{AA}\u{BA}\u{F7}\u{2170}\u{295}".chars() {
            assert!(!is_lower(c), "{c:?}");
        }
        // go1.27.1: the count and the sum of the runes with IsLower true
        // (go1.26.8: 2233 and 103_102_186).
        let lower = || (0..=0x10FFFF).filter(|&r| char::from_u32(r).is_some_and(is_lower));
        assert_eq!(lower().count(), 2283);
        assert_eq!(lower().map(u64::from).sum::<u64>(), 107_102_796);
    }

    // Go IsDigit at go1.27.1 (Unicode 17.0.0): U+10D40 (Garay) and U+1CCF0
    // (outlined digits) are Nd from Unicode 16.0. U+00B2 is No and U+2160
    // is Nl. The count and the sum are Go's;
    // the old Unicode 15.0.0 hand table in ls/completions_p2.rs had 680.
    #[test]
    fn is_digit_uses_unicode_17() {
        for c in "09\u{660}\u{FF10}\u{10D40}\u{10D49}\u{1CCF0}\u{1CCF9}\u{1D7CE}".chars() {
            assert!(is_digit(c), "{c:?}");
        }
        for c in "a\u{B2}\u{B9}\u{2160}\u{FFFD}\u{1D7CD}".chars() {
            assert!(!is_digit(c), "{c:?}");
        }
        let digits = || (0..=0x10FFFF).filter(|&r| char::from_u32(r).is_some_and(is_digit));
        assert_eq!(digits().count(), 770);
        assert_eq!(digits().map(u64::from).sum::<u64>(), 40_623_335);
    }

    // Go uses the simple mapping of Unicode 17.0.0: U+0130 lowers to 'i',
    // U+00DF has no upper case, U+1FB3 uppers to U+1FBC, and the Unicode 16.0
    // and 17.0 pairs (U+A7CB and U+0264, U+A7DC and U+019B, U+1C89 and
    // U+1C8A, U+10D50 and U+10D70, U+16EA0 and U+16EBB) map to each other.
    #[test]
    fn case_mapping_uses_unicode_17() {
        let lower = [
            ('A', 'a'),
            ('\u{C0}', '\u{E0}'),
            ('\u{100}', '\u{101}'),
            ('\u{101}', '\u{101}'),
            ('\u{130}', 'i'),
            ('\u{1E9E}', '\u{DF}'),
            ('\u{212A}', 'k'),
            ('\u{A7CB}', '\u{264}'),
            ('\u{A7DC}', '\u{19B}'),
            ('\u{1C89}', '\u{1C8A}'),
            ('\u{10D50}', '\u{10D70}'),
            ('\u{16EA0}', '\u{16EBB}'),
        ];
        for (c, want) in lower {
            assert_eq!(to_lower(c), want, "{c:?}");
        }
        let upper = [
            ('a', 'A'),
            ('\u{DF}', '\u{DF}'),
            ('\u{FF}', '\u{178}'),
            ('\u{101}', '\u{100}'),
            ('\u{131}', 'I'),
            ('\u{17F}', 'S'),
            ('\u{1FB3}', '\u{1FBC}'),
            ('\u{264}', '\u{A7CB}'),
            ('\u{19B}', '\u{A7DC}'),
            ('\u{1C8A}', '\u{1C89}'),
            ('\u{10D70}', '\u{10D50}'),
            ('\u{16EBB}', '\u{16EA0}'),
        ];
        for (c, want) in upper {
            assert_eq!(to_upper(c), want, "{c:?}");
        }
        // CaseRanges maps each char to a char.
        let chars = || (0..=0x10FFFF).filter_map(char::from_u32);
        for c in chars() {
            for case in [UPPER_CASE, LOWER_CASE] {
                let m = to(case, u32::from(c), &CASE_TABLES.ranges);
                assert!(char::from_u32(m).is_some(), "{c:?}");
            }
        }
        // go1.27.1: the count of the runes that ToLower (ToUpper) changes,
        // and the sum of the results (go1.26.8: (1433, 34_914_171) and
        // (1450, 32_256_850)).
        let changed = |f: fn(char) -> char| {
            let mapped = || chars().filter_map(|c| Some(f(c)).filter(|&m| m != c));
            (mapped().count(), mapped().map(u64::from).sum::<u64>())
        };
        assert_eq!(changed(to_lower), (1488, 39_002_393));
        assert_eq!(changed(to_upper), (1505, 36_428_591));
    }
}
