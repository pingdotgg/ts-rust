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
    /// `scan_any` reads the token.
    pub const OTHER: u8 = 0;
}

/// `first::NAME`, `first::OTHER`, or the kind of the token that is this one
/// byte in every context.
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
        assert!(single[i].1.0 > 1 && single[i].1.0 < 256);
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

/// `log2` of the slots of `NameCache`.
const SLOT_BITS: u32 = 12;

/// The names that the identifiers of a thread had last, by their text. A hit
/// needs no look at the shared name table and says which texts are keywords.
// PERF: the table of all names is large, so each look at it is a cache miss.
// The identifiers of one directory repeat the same few thousand texts.
pub struct NameCache {
    slots: Box<[NameSlot; 1 << SLOT_BITS]>,
}

/// A name of at most 16 bytes has its text in `lo` and `hi`, with zeros after
/// it. A longer name has the hash of its text in `lo`, with the high bit set,
/// which no ASCII text has.
#[derive(Clone, Copy)]
pub(super) struct NameSlot {
    lo: u64,
    hi: u64,
    pub name: Name,
    pub kind: SyntaxKind,
}

thread_local! {
    /// The cache of this thread, when no parser has it.
    static NAMES: Cell<Option<Box<NameCache>>> = const { Cell::new(None) };
}

impl NameCache {
    /// The cache of this thread. `give_back` returns it.
    pub fn take() -> Box<Self> {
        NAMES.take().unwrap_or_else(|| {
            let empty = NameSlot {
                lo: 0,
                hi: 0,
                name: Name::EMPTY,
                kind: SyntaxKind::Identifier,
            };
            let slots: Box<[NameSlot]> = vec![empty; 1 << SLOT_BITS].into();
            Box::new(Self {
                slots: slots.try_into().ok().expect("the size of the slots"),
            })
        })
    }

    pub fn give_back(self: Box<Self>) {
        NAMES.set(Some(self));
    }

    #[inline(always)]
    fn slot(&mut self, lo: u64, hi: u64) -> &mut NameSlot {
        const K1: u64 = 0x9e37_79b9_7f4a_7c15;
        const K2: u64 = 0xc2b2_ae3d_27d4_eb4f;
        let hash = (lo ^ hi.wrapping_mul(K2)).wrapping_mul(K1);
        &mut self.slots[(hash >> (64 - SLOT_BITS)) as usize]
    }

    /// The name and the token kind of a text of at most 16 bytes, which are
    /// `lo` and `hi`. `text` gives it as a `str`.
    #[inline(always)]
    pub(super) fn short<'t>(
        &mut self,
        lo: u64,
        hi: u64,
        text: impl FnOnce() -> &'t str,
    ) -> NameSlot {
        let slot = self.slot(lo, hi);
        if (slot.lo ^ lo) | (slot.hi ^ hi) != 0 {
            fill(slot, lo, hi, text());
        }
        *slot
    }

    /// The name of a text of more than 16 bytes.
    pub(super) fn long(&mut self, text: &str) -> Name {
        let hash = hash_text(text.as_bytes());
        let key = u64::from(hash) | 1 << 63;
        let slot = self.slot(key, 0);
        if slot.lo != key || slot.name.as_str() != text {
            *slot = NameSlot {
                lo: key,
                hi: 0,
                name: Name(Atom::with_hash(text, hash)),
                kind: SyntaxKind::Identifier,
            };
        }
        slot.name
    }
}

#[inline(never)]
fn fill(slot: &mut NameSlot, lo: u64, hi: u64, text: &str) {
    *slot = NameSlot {
        lo,
        hi,
        name: Name::from(text),
        kind: get_identifier_token(text),
    };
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
                let slot = names.short(word as u64, (word >> 64) as u64, || &text);
                assert_eq!(slot.name.as_str(), text);
                assert_eq!(slot.kind, SyntaxKind::Identifier);
                let text = format!("a_long_name_that_fills_more_than_16_bytes_{i}");
                assert_eq!(names.long(&text).as_str(), text);
            }
        }
        let word = u128::from_le_bytes(*b"instanceof\0\0\0\0\0\0");
        let slot = names.short(word as u64, (word >> 64) as u64, || "instanceof");
        assert_eq!(slot.kind, SyntaxKind::InstanceOfKeyword);
        names.give_back();
    }
}
