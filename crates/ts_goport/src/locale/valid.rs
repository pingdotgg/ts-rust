//! Whether a text is a locale, for the wasm build. It has no messages in other
//! languages, so there a locale is only right or wrong (TS6048), and nothing
//! reads its tag.
//!
//! `is_valid` reads the subtags as Go's parser does and says whether that
//! parser has an error. The tests compare it with the port of the parser
//! (`internal_language::parse`), which makes the tag.
// PORT: Go always makes the tag.

use crate::packed::{KNOWN_SUBTAGS, Reader, unpack_bytes};
use goport_cell::once::LazyLock;
use std::ops::Range;

/// The subtags of the generated tables of Go. A code is a number (`number`).
struct Known {
    languages: Vec<(u32, u32)>,
    scripts: Vec<(u32, u32)>,
    regions: Vec<(u32, u32)>,
    /// In the order that Go gives them in a tag.
    variants: Vec<&'static str>,
}

static KNOWN: LazyLock<Known> = LazyLock::new(|| {
    let mut reader = Reader(unpack_bytes(KNOWN_SUBTAGS).leak());
    Known {
        languages: reader.ranges(),
        scripts: reader.ranges(),
        regions: reader.ranges(),
        variants: reader.text().split(' ').collect(),
    }
});

/// The keys of Go `grandfatheredMap`.
const OLD_TAGS: &str = "art-lojban i-ami i-bnn i-hak i-klingon i-lux i-navajo i-pwn i-tao i-tay \
    i-tsu no-bok no-nyn sgn-be-fr sgn-be-nl sgn-ch-de zh-guoyu zh-hakka zh-min-nan zh-xiang \
    cel-gaulish en-gb-oed i-default i-enochian i-mingo zh-min root en-us-posix";

/// Whether Go's `language.Parse` has no error for `locale`.
// Go: internal/language/parse.go:229 Parse
#[must_use]
pub fn is_valid(locale: &str) -> bool {
    let locale = locale.to_ascii_lowercase().replace('_', "-");
    // Go compares the low byte of each character.
    let mut old = [0; "en-us-posix".len()];
    if locale.len() <= old.len() {
        for (at, letter) in locale.char_indices() {
            old[at] = u32::from(letter) as u8;
        }
    }
    let is_old = |tag: &str| {
        let rest = old.strip_prefix(tag.as_bytes());
        rest.is_some_and(|rest| rest.iter().all(|&byte| byte == 0))
    };
    OLD_TAGS.split(' ').any(is_old) || Subtags::new(&locale).locale().is_some()
}

/// A language, script or region of letters as a number in base 26 after a 2, or
/// a region of three digits as its number.
fn number(code: &str) -> Option<u32> {
    let digit = |byte: u8| byte.is_ascii_lowercase().then(|| u32::from(byte - b'a'));
    let letters = code
        .bytes()
        .try_fold(2, |n, byte| Some(n * 26 + digit(byte)?));
    letters.or_else(|| code.parse().ok().filter(|_| code.len() == 3))
}

/// Reads the subtags of a locale. Its functions give `None` at an error.
///
/// Go changes its text while it reads: it takes out a variant or a key that
/// comes twice, and its current subtag then has the bytes that move there. The
/// last three fields are for this.
struct Subtags {
    /// The locale in lower case after a `-`.
    text: String,
    /// The current subtag. It is empty at the end of the text.
    start: usize,
    end: usize,
    /// How many bytes Go took out before the current subtag.
    removed: usize,
    /// Go reads the current subtag again as the next one.
    again: bool,
    /// Go takes the variants before the current subtag as a part of it.
    with_variants: bool,
}

impl Subtags {
    fn new(locale: &str) -> Self {
        Self {
            text: format!("-{locale}"),
            start: 0,
            end: 0,
            removed: 0,
            again: false,
            with_variants: false,
        }
    }

    fn subtag(&self) -> &str {
        &self.text[self.start..self.end]
    }

    fn len(&self) -> usize {
        self.end - self.start
    }

    /// Byte `index` of the current subtag, as Go sees it.
    fn byte(&self, index: usize) -> u8 {
        let text = self.text.as_bytes();
        let at = self.start + index;
        *text.get(at + self.removed).unwrap_or(&text[at])
    }

    // Go: internal/language/parse.go:182 (*scanner).scan
    fn next(&mut self) -> Option<()> {
        let is_last = self.end == self.text.len();
        self.removed = 0;
        self.with_variants = false;
        if std::mem::take(&mut self.again) {
            // The text of a last subtag now starts with its `-`.
            return (!is_last).then_some(());
        }
        self.start = self.text.len().min(self.end + 1);
        let rest = &self.text[self.start..];
        self.end = self.start + rest.find('-').unwrap_or(rest.len());
        let subtag = self.subtag();
        let is_right = matches!(subtag.len(), 1..=8)
            && subtag.bytes().all(|byte| byte.is_ascii_alphanumeric());
        (is_last || is_right).then_some(())
    }

    /// The next subtag after the ones that have `min` bytes, and whether there
    /// were some.
    // Go: internal/language/parse.go:212 (*scanner).acceptMinSize
    fn skip(&mut self, min: usize) -> Option<bool> {
        let mut some = false;
        while self.len() >= min {
            self.next()?;
            some = true;
        }
        Some(some)
    }

    // Go: internal/language/parse.go:257 parse
    fn locale(&mut self) -> Option<()> {
        self.next()?;
        match self.len() {
            1 if self.byte(0) == b'x' => {}
            2 | 3 => self.tag(true)?,
            _ => return None,
        }
        if self.len() > 1 {
            let is_part = self.with_variants && !self.again && self.end == self.text.len();
            return is_part.then_some(());
        }
        self.extensions()
    }

    /// `extended`: Go reads the languages after the first one too.
    // Go: internal/language/parse.go:293 parseTag
    fn tag(&mut self, extended: bool) -> Option<()> {
        self.code(&KNOWN.languages)?;
        while self.len() == 3 && self.byte(0) > b'9' {
            if extended {
                self.code(&KNOWN.languages)?;
            } else {
                self.next()?;
            }
        }
        if self.len() == 4 && self.byte(0) > b'9' {
            self.code(&KNOWN.scripts)?;
        }
        if matches!(self.len(), 2 | 3) {
            self.code(&KNOWN.regions)?;
        }
        self.variants()
    }

    /// Reads a code that must be in `known`.
    // Go: internal/language/lookup.go:38 getLangID, :187 getRegionID, :312 getScriptID
    fn code(&mut self, known: &[(u32, u32)]) -> Option<()> {
        let code = number(self.subtag())?;
        let range = known.partition_point(|&(_, last)| last < code);
        known.get(range).filter(|range| range.0 <= code)?;
        self.next()
    }

    // Go: internal/language/parse.go:348 parseVariants
    fn variants(&mut self) -> Option<()> {
        const MAX_VARIANTS: usize = 8;
        let mut found: Vec<usize> = Vec::new();
        let mut is_sorted = true;
        let mut removed = 0;
        let mut again = false;
        while self.len() >= 4 {
            let mut known = KNOWN.variants.iter();
            let variant = known.position(|&known| known == self.subtag())?;
            let is_second = found.contains(&variant);
            let was_sorted = is_sorted;
            is_sorted &= found.last().is_none_or(|&last| last < variant);
            found.push(variant);
            if was_sorted && !is_sorted && found.len() > MAX_VARIANTS {
                again = !is_second;
                break;
            }
            if is_second {
                removed += self.len() + 1;
            }
            self.next()?;
        }
        if !is_sorted {
            // Go sorts the variants and takes out each second one.
            self.removed = removed;
            self.again = again || removed != 0;
            self.with_variants = true;
        }
        Some(())
    }

    // Go: internal/language/parse.go:452 parseExtensions
    fn extensions(&mut self) -> Option<()> {
        while self.len() == 1 {
            let with_variants = self.with_variants;
            let has_value = self.extension()?;
            (has_value || with_variants).then_some(())?;
        }
        Some(())
    }

    /// Whether the extension has a value.
    // Go: internal/language/parse.go:494 parseExtension
    fn extension(&mut self) -> Option<bool> {
        let kind = self.byte(0);
        self.next()?;
        match kind {
            b'u' => {
                let has_attributes = self.skip(3)?;
                let mut keys: Vec<Range<usize>> = Vec::new();
                while self.len() == 2 {
                    let start = self.start;
                    let mut end = self.end;
                    self.next()?;
                    while self.len() > 2 {
                        end = self.end;
                        self.next()?;
                    }
                    keys.push(start..end);
                }
                // The same key a second time must have the same value.
                let mut removed = 0;
                for (i, key) in keys.iter().enumerate() {
                    let name = |key: &Range<usize>| &self.text[key.start..key.start + 2];
                    let first = keys[..i].iter().find(|first| name(first) == name(key));
                    if let Some(first) = first {
                        (self.text[first.clone()] == self.text[key.clone()]).then_some(())?;
                        removed += key.len() + 1;
                    }
                }
                self.removed = removed;
                Some(has_attributes || !keys.is_empty())
            }
            b't' => {
                let has_tag = matches!(self.len(), 2 | 3) && self.byte(1) > b'9';
                if has_tag {
                    self.tag(false)?;
                }
                let mut has_fields = false;
                while self.len() == 2 && self.byte(1) <= b'9' {
                    self.next()?;
                    self.skip(3)?;
                    has_fields = true;
                }
                Some(has_tag || has_fields)
            }
            b'x' => self.skip(1),
            _ => self.skip(2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::internal_language::{GRANDFATHERED_MAP, parse};
    use super::{KNOWN, OLD_TAGS, is_valid};

    fn check(locale: &str) {
        assert_eq!(is_valid(locale), parse(locale).1.is_none(), "{locale}");
    }

    #[test]
    fn the_same_codes_are_known() {
        let old_tags = GRANDFATHERED_MAP.iter().map(|&(tag, _)| tag);
        assert!(old_tags.eq(OLD_TAGS.split(' ')));
        for a in 'a'..='z' {
            for b in 'a'..='z' {
                check(&format!("{a}{b}"));
                check(&format!("en-{a}{b}"));
                for c in 'a'..='z' {
                    check(&format!("{a}{b}{c}"));
                    check(&format!("en-Latn-{a}{b}{c}"));
                    check(&format!("en-{a}{b}{c}n"));
                }
            }
        }
        for n in 0..1000 {
            check(&format!("en-{n:03}"));
            check(&format!("en-{n}"));
        }
        for locale in [
            "",
            "roo\u{174}",
            "root\u{100}",
            "root\u{100}x",
            "i-am\u{169}",
            "en-\u{e9}",
        ] {
            check(locale);
        }
    }

    /// Random locales. Many have the same variant or key two times, where Go
    /// reads bytes that moved (`Subtags`).
    #[test]
    fn random_locales_have_the_same_answer() {
        let words: Vec<&str> = "en zh und yue xx qqq latn abcd us usa 419 999 12 scotland fonipa \
            1994 1996 biske boont simple u-co-phonebk co-x-u co-standard t-de m0-abc m0 a1 x a u t \
            n-foo root posix i-ami 123456789 ab! foo-bar"
            .split_whitespace()
            .collect();
        let mut seed = 1_u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        for _ in 0..200_000 {
            let mut locale = ["en", "zh-yue", "x", "de-t", "", "i"][random(6)].to_string();
            for _ in 0..random(9) {
                locale.push(if random(30) == 0 { '_' } else { '-' });
                locale += match random(12) {
                    0..=3 => KNOWN.variants[random(KNOWN.variants.len())],
                    _ => words[random(words.len())],
                };
            }
            check(&locale);
        }
    }
}
