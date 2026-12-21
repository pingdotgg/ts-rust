//! Tests of 16 bytes of a text in one step, for the scanner.

// PERF: a step is a few instructions, so it is always inlined.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

/// The bytes that one step reads.
pub const WINDOW: usize = 16;

/// The 16 bytes from `at` on, when the text has them.
#[inline(always)]
#[must_use]
pub fn read(bytes: &[u8], at: usize) -> Option<u128> {
    let window = bytes.get(at..)?.first_chunk::<WINDOW>()?;
    Some(u128::from_le_bytes(*window))
}

/// The 32 bytes from `at` on, when the text has them.
#[inline(always)]
#[must_use]
pub fn read_two(bytes: &[u8], at: u32) -> Option<&[u8; 2 * WINDOW]> {
    // PERF: one compare: the sum of a `u32` and 32 does not overflow.
    let at = at as usize;
    bytes.get(at..at + 2 * WINDOW)?.first_chunk()
}

/// The window at `at`, which is 0 or 1, of 32 bytes.
#[inline(always)]
#[must_use]
pub fn at(two: &[u8; 2 * WINDOW], at: usize) -> u128 {
    read(two, at & 1).unwrap_or(0)
}

/// The number of bytes at the start of `window` that continue an ASCII
/// identifier: letters, digits, `_` and `$`.
#[inline(always)]
#[must_use]
pub fn name_len(window: u128) -> usize {
    step::name(window)
}

/// One bit for each byte of `window` that is in `set`, from the low end.
#[inline(always)]
#[must_use]
pub fn find<const N: usize>(window: u128, set: [u8; N]) -> u32 {
    step::find(window, set)
}

/// One bit for each byte of `window` that is not ASCII, from the low end.
#[inline(always)]
#[must_use]
pub fn non_ascii(window: u128) -> u32 {
    step::non_ascii(window)
}

/// The position of the first byte at or after `pos` that is no ASCII white
/// space or line break.
#[inline(always)]
#[must_use]
pub fn skip_blanks(bytes: &[u8], mut pos: usize) -> usize {
    while let Some(window) = read(bytes, pos) {
        let len = step::blanks(window);
        pos += len;
        if len < WINDOW {
            return pos;
        }
    }
    let is_blank = |b: &u8| *b == b' ' || (b'\t'..=b'\r').contains(b);
    pos + bytes.get(pos..).map_or(0, |rest| {
        rest.iter().position(|b| !is_blank(b)).unwrap_or(rest.len())
    })
}

/// SSE2 is in every x86-64 target.
#[cfg(target_arch = "x86_64")]
mod step {
    use std::arch::x86_64::{
        __m128i, _mm_cmpeq_epi8, _mm_min_epu8, _mm_movemask_epi8, _mm_or_si128, _mm_set_epi64x,
        _mm_set1_epi8, _mm_setzero_si128, _mm_sub_epi8,
    };

    #[inline]
    #[target_feature(enable = "sse2")]
    fn vector(window: u128) -> __m128i {
        _mm_set_epi64x(
            ((window >> 64) as u64).cast_signed(),
            (window as u64).cast_signed(),
        )
    }

    /// The bytes from `low` to `low + count`.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn range(v: __m128i, low: u8, count: u8) -> __m128i {
        let from_low = _mm_sub_epi8(v, _mm_set1_epi8(low.cast_signed()));
        let limit = _mm_set1_epi8(count.cast_signed());
        _mm_cmpeq_epi8(_mm_min_epu8(from_low, limit), from_low)
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn equal(v: __m128i, byte: u8) -> __m128i {
        _mm_cmpeq_epi8(v, _mm_set1_epi8(byte.cast_signed()))
    }

    /// The length of the run of set bytes at the start.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn run(set: __m128i) -> usize {
        (!_mm_movemask_epi8(set)).trailing_zeros() as usize
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn name_sse2(window: u128) -> usize {
        let v = vector(window);
        let letters = range(_mm_or_si128(v, _mm_set1_epi8(0x20)), b'a', 25);
        let digits = range(v, b'0', 9);
        let other = _mm_or_si128(equal(v, b'_'), equal(v, b'$'));
        run(_mm_or_si128(_mm_or_si128(letters, digits), other))
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn blanks_sse2(window: u128) -> usize {
        let v = vector(window);
        run(_mm_or_si128(equal(v, b' '), range(v, b'\t', 4)))
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn find_sse2<const N: usize>(window: u128, set: [u8; N]) -> u32 {
        let v = vector(window);
        let mut found = _mm_setzero_si128();
        for byte in set {
            found = _mm_or_si128(found, equal(v, byte));
        }
        _mm_movemask_epi8(found).cast_unsigned()
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn non_ascii_sse2(window: u128) -> u32 {
        _mm_movemask_epi8(vector(window)).cast_unsigned()
    }

    #[inline(always)]
    pub fn find<const N: usize>(window: u128, set: [u8; N]) -> u32 {
        // SAFETY: the process runs on x86-64, so it has SSE2.
        #[allow(unsafe_code)]
        unsafe {
            find_sse2(window, set)
        }
    }

    #[inline(always)]
    pub fn non_ascii(window: u128) -> u32 {
        // SAFETY: as above.
        #[allow(unsafe_code)]
        unsafe {
            non_ascii_sse2(window)
        }
    }

    #[inline(always)]
    pub fn name(window: u128) -> usize {
        // SAFETY: as above.
        #[allow(unsafe_code)]
        unsafe {
            name_sse2(window)
        }
    }

    #[inline(always)]
    pub fn blanks(window: u128) -> usize {
        // SAFETY: as above.
        #[allow(unsafe_code)]
        unsafe {
            blanks_sse2(window)
        }
    }
}

/// 8 bytes in one word. The high bit of a byte is the result for it.
#[cfg(not(target_arch = "x86_64"))]
use words as step;
#[cfg(any(test, not(target_arch = "x86_64")))]
mod words {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = 0x80 * ONES;

    /// The bytes of `low7` (all below 0x80) from `low` to `low + count`.
    #[inline(always)]
    fn range(low7: u64, low: u8, count: u8) -> u64 {
        let from = low7 + ONES * u64::from(0x80 - low);
        let after = low7 + ONES * u64::from(0x7f - (low + count));
        from & !after
    }

    /// The length of the run of bytes at the start that `set` marks.
    #[inline(always)]
    fn run(window: u128, set: impl Fn(u64) -> u64) -> usize {
        let stop = |word: u64| (!set(word & !HIGH) | word) & HIGH;
        let first = stop(window as u64);
        if first != 0 {
            return first.trailing_zeros() as usize / 8;
        }
        8 + stop((window >> 64) as u64).trailing_zeros() as usize / 8
    }

    /// The high bits of the bytes of both words as one bit each.
    #[inline(always)]
    fn bits(window: u128, set: impl Fn(u64) -> u64) -> u32 {
        let pack = |word: u64| ((set(word) & HIGH) >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56;
        (pack(window as u64) | pack((window >> 64) as u64) << 8) as u32
    }

    #[inline(always)]
    pub fn find<const N: usize>(window: u128, set: [u8; N]) -> u32 {
        bits(window, |w| {
            set.iter().fold(0, |found, &byte| {
                let other = w ^ (ONES * u64::from(byte));
                found | !(((other & !HIGH) + !HIGH) | other)
            })
        })
    }

    #[inline(always)]
    pub fn non_ascii(window: u128) -> u32 {
        bits(window, |w| w)
    }

    #[inline(always)]
    pub fn name(window: u128) -> usize {
        run(window, |w| {
            range(w | (0x20 * ONES), b'a', 25)
                | range(w, b'0', 9)
                | range(w, b'_', 0)
                | range(w, b'$', 0)
        })
    }

    #[inline(always)]
    pub fn blanks(window: u128) -> usize {
        run(window, |w| range(w, b' ', 0) | range(w, b'\t', 4))
    }
}

/// The text of `bytes` when they are all ASCII.
///
/// # Errors
///
/// Gives `bytes` back when one of them is not ASCII.
pub fn ascii_text(bytes: Vec<u8>) -> Result<String, Vec<u8>> {
    if !bytes.is_ascii() {
        return Err(bytes);
    }
    // SAFETY: ASCII is UTF-8.
    #[allow(unsafe_code)]
    Ok(unsafe { String::from_utf8_unchecked(bytes) })
}

#[cfg(test)]
mod tests {
    use super::{WINDOW, skip_blanks, step, words};

    /// Every byte at every place of the window, with both forms of the steps.
    #[test]
    fn steps_match_the_tests_of_one_byte() {
        let is_name = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
        let is_blank = |b: u8| b == b' ' || (b'\t'..=b'\r').contains(&b);
        for b in 0..=255u8 {
            for at in 0..WINDOW {
                let mut bytes = [b'x'; WINDOW];
                bytes[at] = b;
                let len = bytes.iter().position(|&b| !is_name(b)).unwrap_or(WINDOW);
                let window = u128::from_le_bytes(bytes);
                assert_eq!(step::name(window), len, "{b} at {at}");
                assert_eq!(words::name(window), len, "{b} at {at}");
                let found = |is: fn(u8) -> bool| {
                    let bit = |(i, &b): (usize, &u8)| u32::from(is(b)) << i;
                    bytes.iter().enumerate().map(bit).sum::<u32>()
                };
                let quotes = found(|b| matches!(b, b'"' | b'\\' | 0x80 | 0));
                assert_eq!(step::find(window, [b'"', b'\\', 0x80, 0]), quotes);
                assert_eq!(words::find(window, [b'"', b'\\', 0x80, 0]), quotes);
                assert_eq!(step::non_ascii(window), found(|b| b >= 0x80));
                assert_eq!(words::non_ascii(window), found(|b| b >= 0x80));
                let blanks = u128::from_le_bytes(bytes.map(|x| if x == b'x' { b' ' } else { x }));
                assert_eq!(words::blanks(blanks), step::blanks(blanks), "{b} at {at}");
                let mut bytes = [b' '; WINDOW + 5];
                bytes[at] = b;
                let len = bytes.iter().position(|&b| !is_blank(b));
                assert_eq!(
                    skip_blanks(&bytes, 0),
                    len.unwrap_or(WINDOW + 5),
                    "{b} at {at}"
                );
            }
        }
    }
}
