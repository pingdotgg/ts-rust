//! The LZMA decoder for the data that `parts/goport_util/build.rs` packs
//! into the wasm module. The output buffer is the dictionary, and the module
//! needs one set of properties only, so it is small: about 1.5 KB of wasm,
//! where the decoder of lzma-rust2 had 12.6 KB.
// PORT: not in Go.

/// `build.rs` packs with these properties: the high 3 bits of the byte
/// before choose the contexts of a literal, and the position chooses none
/// (lc 3, lp 0, pb 0).
const LITERAL_CONTEXT_SHIFT: usize = 8 - 3;

// Where the contexts start in `Decoder::contexts`. The first six have one
// context for each of the 12 states.
const IS_MATCH: usize = 0;
const IS_REPEAT: usize = 12;
const IS_NOT_REPEAT_0: usize = 24;
const IS_NOT_REPEAT_1: usize = 36;
const IS_REPEAT_3: usize = 48;
const IS_LONG_REPEAT_0: usize = 60;
const MATCH_LENGTH: usize = 72;
const REPEAT_LENGTH: usize = MATCH_LENGTH + 274;
const DISTANCE_SLOT: usize = REPEAT_LENGTH + 274;
const DISTANCE: usize = DISTANCE_SLOT + 4 * 64;
const DISTANCE_ALIGN: usize = DISTANCE + 115;
const LITERAL: usize = DISTANCE_ALIGN + 16;
const CONTEXTS: usize = LITERAL + (0x300 << 3);

struct Decoder<'a> {
    packed: std::slice::Iter<'a, u8>,
    range: u32,
    code: u32,
    /// The probability of a 0 bit in each context, of 2048.
    contexts: Vec<u16>,
}

impl Decoder<'_> {
    fn next_byte(&mut self) {
        self.code = self.code << 8 | u32::from(*self.packed.next().unwrap_or(&0));
    }

    fn fill(&mut self) {
        if self.range < 1 << 24 {
            self.range <<= 8;
            self.next_byte();
        }
    }

    fn bit(&mut self, context: usize) -> usize {
        let zero = &mut self.contexts[context];
        let bound = (self.range >> 11) * u32::from(*zero);
        let one = self.code >= bound;
        if one {
            self.range -= bound;
            self.code -= bound;
            *zero -= *zero >> 5;
        } else {
            self.range = bound;
            *zero += (2048 - *zero) >> 5;
        }
        self.fill();
        usize::from(one)
    }

    /// A number of `bits` bits, the highest first.
    fn number(&mut self, contexts: usize, bits: usize) -> usize {
        let mut node = 1;
        for _ in 0..bits {
            node = node << 1 | self.bit(contexts + node);
        }
        node - (1 << bits)
    }

    /// A number of `bits` bits, the lowest first.
    fn reversed_number(&mut self, contexts: usize, bits: usize) -> usize {
        let (mut node, mut number) = (1, 0);
        for i in 0..bits {
            let bit = self.bit(contexts + node);
            node = node << 1 | bit;
            number |= bit << i;
        }
        number
    }

    /// A number of `bits` bits that have no context.
    fn direct_number(&mut self, bits: usize) -> usize {
        let mut number = 0;
        for _ in 0..bits {
            self.range >>= 1;
            let one = self.code >= self.range;
            if one {
                self.code -= self.range;
            }
            number = number << 1 | usize::from(one);
            self.fill();
        }
        number
    }

    fn length(&mut self, contexts: usize) -> usize {
        if self.bit(contexts) == 0 {
            2 + self.number(contexts + 2, 3)
        } else if self.bit(contexts + 1) == 0 {
            10 + self.number(contexts + 10, 3)
        } else {
            18 + self.number(contexts + 18, 8)
        }
    }

    /// The distance of a match of `length` bytes, less 1.
    fn distance(&mut self, length: usize) -> usize {
        let slot = self.number(DISTANCE_SLOT + 64 * (length - 2).min(3), 6);
        if slot < 4 {
            return slot;
        }
        let bits = slot / 2 - 1;
        let base = (2 | slot & 1) << bits;
        if slot < 14 {
            base + self.reversed_number(DISTANCE + base - slot, bits)
        } else {
            base + (self.direct_number(bits - 4) << 4) + self.reversed_number(DISTANCE_ALIGN, 4)
        }
    }

    /// `like`: the byte at the last distance, when a match ended just now.
    /// Its bits are contexts up to the first one that differs.
    fn literal(&mut self, before: u8, like: Option<u8>) -> u8 {
        let contexts = LITERAL + 0x300 * (usize::from(before) >> LITERAL_CONTEXT_SHIFT);
        let mut node = 1;
        if let Some(like) = like {
            for i in (0..8).rev() {
                let like = usize::from(like >> i & 1);
                let bit = self.bit(contexts + 0x100 + (like << 8) + node);
                node = node << 1 | bit;
                if bit != like {
                    break;
                }
            }
        }
        while node < 0x100 {
            node = node << 1 | self.bit(contexts + node);
        }
        // Without the 1 in front.
        node.to_le_bytes()[0]
    }
}

/// The data that `pack` of `build.rs` packed: its size (4 bytes, little
/// endian) and a raw LZMA stream.
#[must_use]
pub fn unlzma(packed: &[u8]) -> Vec<u8> {
    let (size, stream) = packed.split_first_chunk().expect("a size");
    let mut out = vec![0; u32::from_le_bytes(*size) as usize];
    let mut decoder = Decoder {
        packed: stream.iter(),
        range: u32::MAX,
        code: 0,
        contexts: vec![1024; CONTEXTS],
    };
    for _ in 0..5 {
        decoder.next_byte();
    }
    let mut at = 0;
    // The distances of the last 4 matches, the newest first.
    let mut distances = [1; 4];
    // The kinds of the last steps. 0 to 6: the last one was a literal.
    let mut state = 0;
    while at < out.len() {
        let after_match = state >= 7;
        if decoder.bit(IS_MATCH + state) == 0 {
            let before = if at == 0 { 0 } else { out[at - 1] };
            let like = after_match.then(|| out[at - distances[0]]);
            out[at] = decoder.literal(before, like);
            at += 1;
            state = match state {
                0..=3 => 0,
                4..=9 => state - 3,
                _ => state - 6,
            };
            continue;
        }
        let length;
        if decoder.bit(IS_REPEAT + state) == 0 {
            length = decoder.length(MATCH_LENGTH);
            distances.rotate_right(1);
            distances[0] = decoder.distance(length) + 1;
            state = if after_match { 10 } else { 7 };
        } else {
            let mut long = true;
            let which = if decoder.bit(IS_NOT_REPEAT_0 + state) == 0 {
                long = decoder.bit(IS_LONG_REPEAT_0 + state) == 1;
                0
            } else if decoder.bit(IS_NOT_REPEAT_1 + state) == 0 {
                1
            } else {
                2 + decoder.bit(IS_REPEAT_3 + state)
            };
            distances[..=which].rotate_right(1);
            length = if long {
                decoder.length(REPEAT_LENGTH)
            } else {
                1
            };
            state = match (after_match, long) {
                (true, _) => 11,
                (false, true) => 8,
                (false, false) => 9,
            };
        }
        for i in at..at + length {
            out[i] = out[i - distances[0]];
        }
        at += length;
    }
    out
}
