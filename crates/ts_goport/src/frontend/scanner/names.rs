//! The first step of the scanner, and the names that the last identifiers of
//! a thread had. Not in Go.

use crate::frontend::prelude::*;
use goport_cell::atom::{Atom, hash_text};
use goport_cell::window::WINDOW;
use std::cell::Cell;

/// What `Scanner::scan_short` does with the first byte of a token.
pub(super) mod first {
    /// The start of an ASCII identifier or keyword.
    pub const NAME: u8 = 1;
    /// `.`: one token when no `.` and no digit follows.
    pub const DOT: u8 = 2;
    /// `scan_any` reads the token.
    pub const OTHER: u8 = 0;
}

/// What `Scanner::scan_first` found.
#[derive(Clone, Copy)]
pub(crate) enum Step {
    Token(SyntaxKind),
    /// `scan_name` reads the name at this position.
    Name(u32),
    /// `scan_any` reads the token.
    Other,
}

/// `first::*`, or the kind of the token that is this one byte in every
/// context.
pub(super) static FIRST: [u8; 256] = {
    let mut table = [first::OTHER; 256];
    let mut b = 0;
    while b < 128 {
        let c = b as u8;
        if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            table[b] = first::NAME;
        }
        b += 1;
    }
    table[b'.' as usize] = first::DOT;
    let single = [
        (b'(', SyntaxKind::OpenParenToken),
        (b')', SyntaxKind::CloseParenToken),
        (b',', SyntaxKind::CommaToken),
        (b':', SyntaxKind::ColonToken),
        (b';', SyntaxKind::SemicolonToken),
        (b'[', SyntaxKind::OpenBracketToken),
        (b']', SyntaxKind::CloseBracketToken),
        (b'{', SyntaxKind::OpenBraceToken),
        (b'}', SyntaxKind::CloseBraceToken),
        (b'~', SyntaxKind::TildeToken),
        (b'@', SyntaxKind::AtToken),
    ];
    let mut i = 0;
    while i < single.len() {
        assert!(single[i].1.0 > 2 && single[i].1.0 < 256);
        table[single[i].0 as usize] = single[i].1.0 as u8;
        i += 1;
    }
    table
};

/// The masks that keep the first `len` bytes of the two words of a window.
pub(super) static WORD_MASKS: [(u64, u64); WINDOW + 1] = {
    let mut masks = [(0u64, 0u64); WINDOW + 1];
    let mut len = 1;
    while len <= WINDOW {
        let all = u128::MAX >> (8 * (WINDOW - len));
        masks[len] = (all as u64, (all >> 64) as u64);
        len += 1;
    }
    masks
};

/// `log2` of the slots of `NameCache` for the short and for the long names.
const SHORT_BITS: u32 = 12;
const LONG_BITS: u32 = 11;

/// The names that the identifiers of a thread had last, by their text. A hit
/// needs no look at the shared name table and says which texts are keywords.
// PERF: the table of all names is large, so each look at it is a cache miss.
// The identifiers of one directory repeat the same few thousand texts.
pub struct NameCache {
    short: Box<[NameSlot; 1 << SHORT_BITS]>,
    long: Box<[LongSlot; 1 << LONG_BITS]>,
}

/// A name and the kind of its token.
#[derive(Clone, Copy)]
pub(super) struct NameToken {
    pub name: Name,
    pub kind: SyntaxKind,
}

/// A name of less than 16 bytes. The text is in `lo` and `hi`, with zeros
/// after it.
#[derive(Clone, Copy)]
struct NameSlot {
    lo: u64,
    hi: u64,
    token: NameToken,
}

/// A longer name. A text of less than 32 bytes is in `words`, with zeros
/// after it. A longer text has its hash in the first word, with the high bit
/// set, which no ASCII text has.
#[derive(Clone, Copy)]
struct LongSlot {
    words: [u64; 4],
    token: NameToken,
}

/// The token of the longer names: no keyword is as long.
fn identifier(name: Name) -> NameToken {
    NameToken {
        name,
        kind: SyntaxKind::Identifier,
    }
}

thread_local! {
    /// The cache of this thread, when no parser has it.
    static NAMES: Cell<Option<NameCache>> = const { Cell::new(None) };
}

impl NameCache {
    /// The cache of this thread. `give_back` returns it.
    pub fn take() -> Self {
        NAMES.take().unwrap_or_else(|| {
            let short = NameSlot {
                lo: 0,
                hi: 0,
                token: identifier(Name::EMPTY),
            };
            let long = LongSlot {
                words: [0; 4],
                token: identifier(Name::EMPTY),
            };
            let short: Box<[NameSlot]> = vec![short; 1 << SHORT_BITS].into();
            let long: Box<[LongSlot]> = vec![long; 1 << LONG_BITS].into();
            Self {
                short: short.try_into().ok().expect("the size of the slots"),
                long: long.try_into().ok().expect("the size of the slots"),
            }
        })
    }

    pub fn give_back(self) {
        NAMES.set(Some(self));
    }

    /// The name whose text of less than 16 bytes is `lo` and `hi`, when it is
    /// in the cache.
    #[inline(always)]
    pub(super) fn short(&self, lo: u64, hi: u64) -> Option<NameToken> {
        let slot = &self.short[index(lo, hi, SHORT_BITS)];
        ((slot.lo ^ lo) | (slot.hi ^ hi) == 0).then_some(slot.token)
    }

    /// Puts the name `text`, which is `lo` and `hi`, in the cache.
    pub(super) fn add_short(&mut self, lo: u64, hi: u64, text: &str) -> NameToken {
        let token = NameToken {
            name: Name::from(text),
            kind: get_identifier_token(text),
        };
        self.short[index(lo, hi, SHORT_BITS)] = NameSlot { lo, hi, token };
        token
    }

    /// The name of a text of 16 to 31 bytes, which are `words`.
    pub(super) fn long(&mut self, words: [u64; 4], text: &str) -> NameToken {
        let [a, b, c, d] = words;
        let mixed = (a ^ c.rotate_left(32), b ^ d.rotate_left(32));
        let slot = &mut self.long[index(mixed.0, mixed.1, LONG_BITS)];
        if (slot.words[0] ^ a) | (slot.words[1] ^ b) | (slot.words[2] ^ c) | (slot.words[3] ^ d)
            != 0
        {
            let token = identifier(Name::from(text));
            *slot = LongSlot { words, token };
        }
        slot.token
    }

    /// The name of a text of 32 bytes or more.
    #[inline(never)]
    pub(super) fn very_long(&mut self, text: &str) -> NameToken {
        let hash = hash_text(text.as_bytes());
        let key = u64::from(hash) | 1 << 63;
        let slot = &mut self.long[index(key, 0, LONG_BITS)];
        if slot.words[0] != key || slot.token.name.as_str() != text {
            *slot = LongSlot {
                words: [key, 0, 0, 0],
                token: identifier(Name(Atom::with_hash(text, hash))),
            };
        }
        slot.token
    }
}

#[inline(always)]
fn index(lo: u64, hi: u64, bits: u32) -> usize {
    const K1: u64 = 0x9e37_79b9_7f4a_7c15;
    const K2: u64 = 0xc2b2_ae3d_27d4_eb4f;
    let hash = (lo ^ hi.wrapping_mul(K2)).wrapping_mul(K1);
    (hash >> (64 - bits)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_gives_the_name_and_the_kind_of_a_text() {
        let mut names = NameCache::take();
        for _ in 0..2 {
            for i in 0..20_000 {
                let text = format!("name{i}");
                let mut bytes = [0; WINDOW];
                bytes[..text.len()].copy_from_slice(text.as_bytes());
                let word = u128::from_le_bytes(bytes);
                let (lo, hi) = (word as u64, (word >> 64) as u64);
                let token = names.short(lo, hi);
                let token = token.unwrap_or_else(|| names.add_short(lo, hi, &text));
                assert_eq!(token.name.as_str(), text);
                assert_eq!(token.kind, SyntaxKind::Identifier);
                assert_eq!(names.short(lo, hi).map(|t| t.name), Some(token.name));
                let text = format!("a_name_of_{i:010}");
                let mut bytes = [0; 2 * WINDOW];
                bytes[..text.len()].copy_from_slice(text.as_bytes());
                let word = |i: usize| u64::from_le_bytes(*bytes[8 * i..].first_chunk().unwrap());
                let words = [word(0), word(1), word(2), word(3)];
                assert_eq!(names.long(words, &text).name.as_str(), text);
                let text = format!("a_long_name_that_fills_more_than_32_bytes_{i}");
                assert_eq!(names.very_long(&text).name.as_str(), text);
            }
        }
        assert_eq!(
            names.add_short(1, 0, "instanceof").kind,
            SyntaxKind::InstanceOfKeyword
        );
        names.give_back();
    }
}
