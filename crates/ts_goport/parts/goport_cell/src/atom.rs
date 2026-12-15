//! Interned names. Each distinct text is stored once for the process, so two
//! names are equal when their handles are equal, and a symbol table compares
//! `u32`s. A name is never freed.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::heap::{self, Bump, NIL, raw};
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once, PoisonError};

/// An interned text: the handle of its hash, its length and its bytes. 0 is
/// the empty text.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct Atom(u32);

crate::word!(Atom);

/// The offset of the text in the object.
const TEXT: usize = 8;

impl Atom {
    pub const EMPTY: Self = Self(NIL);

    /// The name with this text.
    #[inline]
    #[must_use]
    pub fn new(text: &str) -> Self {
        Self::with_hash(text, hash_text(text.as_bytes()))
    }

    /// `new` with `hash_text` of the text.
    #[inline]
    #[must_use]
    pub fn with_hash(text: &str, hash: u32) -> Self {
        if text.is_empty() {
            return Self::EMPTY;
        }
        // PERF: a thread asks for the same names and paths again. A hit reads
        // no cache line that another thread writes.
        RECENT.with(|recent| {
            let recent = &recent[hash as usize % RECENT_NAMES];
            let entry = recent.get();
            let atom = Self(entry as u32);
            if (entry >> 32) as u32 == hash && entry != 0 && atom.as_str() == text {
                return atom;
            }
            let atom = find(shard(hash).1, hash, text).unwrap_or_else(|| add(hash, text));
            recent.set(entry_of(hash, atom.0));
            atom
        })
    }

    /// The name with this text when something interned it. No table has a
    /// text that nothing interned, so a lookup by text can start here.
    #[must_use]
    pub fn get(text: &str) -> Option<Self> {
        if text.is_empty() {
            return Some(Self::EMPTY);
        }
        add_known();
        let hash = hash_text(text.as_bytes());
        find(shard(hash).1, hash, text)
    }

    #[inline(always)]
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[inline(always)]
    #[must_use]
    pub const fn of(bits: u32) -> Self {
        Self(bits)
    }

    #[inline(always)]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == NIL
    }

    /// `hash_text` of the text, kept with it. 0 for the empty text.
    #[inline(always)]
    #[must_use]
    pub fn hash(self) -> u32 {
        raw::load32(self.0, 0)
    }

    #[inline(always)]
    #[must_use]
    pub fn len(self) -> usize {
        raw::load32(self.0, 4) as usize
    }

    #[inline]
    #[must_use]
    pub fn as_str(self) -> &'static str {
        let bytes = raw::bytes(self.0, TEXT, self.len());
        // SAFETY: the bytes are a copy of a `str` (`add_as` and
        // `KNOWN_DATA`), and they never change.
        #[allow(unsafe_code)]
        unsafe {
            std::str::from_utf8_unchecked(bytes)
        }
    }
}

impl std::fmt::Debug for Atom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}
impl std::fmt::Display for Atom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}

/// Hash of a text.
// PERF: it reads whole words, and the last 16 bytes overlap the ones before.
#[inline]
#[must_use]
pub fn hash_text(text: &[u8]) -> u32 {
    #[inline(always)]
    fn mix(a: u64, b: u64) -> u64 {
        let wide = u128::from(a) * u128::from(b);
        (wide as u64) ^ ((wide >> 64) as u64)
    }
    #[inline(always)]
    fn word(text: &[u8], at: usize) -> u64 {
        let mut b = [0; 8];
        b.copy_from_slice(&text[at..at + 8]);
        u64::from_le_bytes(b)
    }
    #[inline(always)]
    fn half(text: &[u8], at: usize) -> u64 {
        let mut b = [0; 4];
        b.copy_from_slice(&text[at..at + 4]);
        u64::from(u32::from_le_bytes(b))
    }
    const K1: u64 = 0x2d35_8dcc_aa6c_78a5;
    const K2: u64 = 0x8bb8_4b93_962e_acc9;
    let n = text.len();
    let mut h = K1 ^ n as u64;
    let (a, b) = if n > 16 {
        let mut at = 0;
        while at + 16 < n {
            h = mix(word(text, at) ^ h, word(text, at + 8) ^ K2);
            at += 16;
        }
        (word(text, n - 16), word(text, n - 8))
    } else if n >= 8 {
        (word(text, 0), word(text, n - 8))
    } else if n >= 4 {
        (half(text, 0), half(text, n - 4))
    } else if n > 0 {
        let byte = |i: usize| u64::from(text[i]);
        (byte(0) << 16 | byte(n / 2) << 8 | byte(n - 1), 0)
    } else {
        (0, 0)
    };
    let h = mix(a ^ h, b ^ K2);
    (h ^ (h >> 32)) as u32
}

// ── Tables ────────────────────────────────────────────────────────────

const SHARD_BITS: u32 = 6;
/// The slots of the first table of a shard.
const FIRST_SLOTS: u32 = 64;
const RECENT_NAMES: usize = 1024;

thread_local! {
    /// The last names that this thread asked for, by the low bits of the
    /// hash, as table entries.
    static RECENT: [Cell<u64>; RECENT_NAMES] = const { [const { Cell::new(0) }; RECENT_NAMES] };
}

/// An entry of a table: the hash and the atom.
#[inline(always)]
fn entry_of(hash: u32, atom: u32) -> u64 {
    u64::from(hash) << 32 | u64::from(atom)
}

/// For each shard, the table of the names whose hash has the same low bits:
/// the slot count less 1, then from byte 8 on one `u64` for each slot
/// (`entry_of`), or 0. Threads read it without the lock. A larger table
/// replaces a full one, which is not freed, so such a read is always of a
/// table. When it misses, the lock decides.
static TABLES: Line<[AtomicU32; 1 << SHARD_BITS]> =
    Line([const { AtomicU32::new(NIL) }; 1 << SHARD_BITS]);

/// For each shard, the memory of its names and tables.
static LOCKS: [Line<Mutex<ShardHeap>>; 1 << SHARD_BITS] = [const {
    Line(Mutex::new(ShardHeap {
        heap: Bump::new(),
        len: 0,
    }))
}; 1 << SHARD_BITS];

/// A value with cache lines of its own.
// PERF: a lookup reads only `TABLES`, so it does not wait for a thread that
// takes a lock to add a name.
#[repr(align(64))]
struct Line<T>(T);

struct ShardHeap {
    heap: Bump,
    len: u32,
}

/// The shard of a hash, and its table.
#[inline(always)]
fn shard(hash: u32) -> (usize, u32) {
    let shard = hash as usize % TABLES.0.len();
    (shard, TABLES.0[shard].load(Ordering::Acquire))
}

/// The handle of slot `i` of a table with `mask`.
#[inline(always)]
fn slot(table: u32, mask: u32, i: u32) -> u32 {
    heap::after(table, 8 + (i & mask) as usize * 8)
}

#[inline(always)]
fn find(table: u32, hash: u32, text: &str) -> Option<Atom> {
    if table == NIL {
        return None;
    }
    let mask = raw::load32(table, 0);
    let mut i = hash >> SHARD_BITS;
    loop {
        let entry = raw::load64_acquire(slot(table, mask, i), 0);
        if entry == 0 {
            return None;
        }
        let atom = Atom(entry as u32);
        if (entry >> 32) as u32 == hash && atom.as_str() == text {
            return Some(atom);
        }
        i += 1;
    }
}

#[cold]
#[inline(never)]
fn add(hash: u32, text: &str) -> Atom {
    add_known();
    add_as(hash, text, NIL)
}

/// Adds the name `text`, which is at `atom` when that is not nil.
fn add_as(hash: u32, text: &str, mut atom: u32) -> Atom {
    let lock = &LOCKS[shard(hash).0];
    let mut state = lock.0.lock().unwrap_or_else(PoisonError::into_inner);
    // Another thread can have added it before this one got the lock.
    let (shard, mut table) = shard(hash);
    if let Some(found) = find(table, hash, text) {
        return found;
    }
    if table == NIL || state.len * 2 > raw::load32(table, 0) {
        table = grow(&state.heap, table);
        TABLES.0[shard].store(table, Ordering::Release);
    }
    if atom == NIL {
        atom = state.heap.alloc_bytes(TEXT + text.len());
        raw::store32(atom, 0, hash);
        raw::store32(
            atom,
            4,
            u32::try_from(text.len()).expect("a name is below 4 GiB"),
        );
        raw::write_bytes(atom, TEXT, text.as_bytes());
    }
    put(table, entry_of(hash, atom));
    state.len += 1;
    Atom(atom)
}

fn grow(heap: &Bump, old: u32) -> u32 {
    let slots = if old == NIL {
        FIRST_SLOTS
    } else {
        (raw::load32(old, 0) + 1) * 2
    };
    let table = heap.alloc_bytes(8 + slots as usize * 8);
    raw::store32(table, 0, slots - 1);
    if old != NIL {
        for i in 0..slots / 2 {
            let entry = raw::load64_acquire(slot(old, slots / 2 - 1, i), 0);
            if entry != 0 {
                put(table, entry);
            }
        }
    }
    table
}

fn put(table: u32, entry: u64) {
    let mask = raw::load32(table, 0);
    let mut i = (entry >> 32) as u32 >> SHARD_BITS;
    while raw::load64_acquire(slot(table, mask, i), 0) != 0 {
        i += 1;
    }
    raw::store64_release(slot(table, mask, i), 0, entry);
}

// ── Known names ───────────────────────────────────────────────────────

/// The names that the compiler compares with. `known!("length")` is the name
/// "length", so the test is one compare with a constant.
const KNOWN: &[&str] = &include!("known_names.in");

const KNOWN_OFFSETS: [u32; KNOWN.len()] = {
    let mut offsets = [0; KNOWN.len()];
    let mut at = 0;
    let mut i = 0;
    while i < KNOWN.len() {
        offsets[i] = at;
        at += (TEXT + KNOWN[i].len()).next_multiple_of(8) as u32;
        i += 1;
    }
    offsets
};
const KNOWN_WORDS: usize = {
    let last = KNOWN.len() - 1;
    KNOWN_OFFSETS[last] as usize / 8 + (TEXT + KNOWN[last].len()).div_ceil(8)
};
/// The objects of the known names. The hash is set when they are added.
/// They are read here on a 32-bit target. On a 64-bit target the start of
/// the process copies them to `heap::KNOWN_AT`.
pub(crate) static KNOWN_DATA: [AtomicU64; KNOWN_WORDS] = {
    let mut words = [0u64; KNOWN_WORDS];
    let mut i = 0;
    while i < KNOWN.len() {
        let text = KNOWN[i].as_bytes();
        let at = KNOWN_OFFSETS[i] as usize / 8;
        words[at] = (text.len() as u64) << 32;
        let mut k = 0;
        while k < text.len() {
            words[at + 1 + k / 8] |= (text[k] as u64) << (k % 8 * 8);
            k += 1;
        }
        i += 1;
    }
    let mut data = [const { AtomicU64::new(0) }; KNOWN_WORDS];
    let mut i = 0;
    while i < KNOWN_WORDS {
        data[i] = AtomicU64::new(words[i]);
        i += 1;
    }
    data
};

/// The place of `text` in the known names. An unknown text does not compile:
/// add it to `known_names.in`.
#[doc(hidden)]
#[must_use]
pub const fn known_index(text: &str) -> usize {
    let mut i = 0;
    while i < KNOWN.len() {
        let (a, b) = (KNOWN[i].as_bytes(), text.as_bytes());
        if a.len() == b.len() {
            let mut k = 0;
            while k < a.len() && a[k] == b[k] {
                k += 1;
            }
            if k == a.len() {
                return i;
            }
        }
        i += 1;
    }
    panic!("the name is not in known_names.in")
}

#[doc(hidden)]
#[inline(always)]
#[must_use]
pub fn known_atom(index: usize) -> Atom {
    #[cfg(target_pointer_width = "64")]
    let first = heap::KNOWN_AT;
    #[cfg(not(target_pointer_width = "64"))]
    let first = heap::handle(KNOWN_DATA.as_ptr());
    Atom(heap::after(first, KNOWN_OFFSETS[index] as usize))
}

/// A name of `known_names.in`, as a constant: `const X: Known =
/// Known::new("default")`. `atom` needs no table lookup.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Known(u16);

impl Known {
    /// Fails in the compiler when `text` is not in `known_names.in`.
    #[must_use]
    pub const fn new(text: &str) -> Self {
        Self(known_index(text) as u16)
    }

    #[inline(always)]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        KNOWN[self.0 as usize]
    }

    #[inline(always)]
    #[must_use]
    pub fn atom(self) -> Atom {
        known_atom(self.0 as usize)
    }
}

impl std::ops::Deref for Known {
    type Target = str;
    #[inline(always)]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Debug for Known {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl std::fmt::Display for Known {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.as_str(), f)
    }
}

/// The name with this text. The text must be a constant that is in
/// `known_names.in`. No table lookup: it compiles to a constant.
#[macro_export]
macro_rules! known {
    ($text:expr) => {
        $crate::atom::known_atom(const { $crate::atom::known_index($text) })
    };
}

/// Puts the known names in the tables, once.
#[inline]
fn add_known() {
    static ADDED: Once = Once::new();
    ADDED.call_once(|| {
        for (i, text) in KNOWN.iter().enumerate() {
            let hash = hash_text(text.as_bytes());
            let atom = known_atom(i);
            raw::store32(atom.0, 0, hash);
            let added = add_as(hash, text, atom.0);
            assert!(added == atom, "known name {text:?} is there twice");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_known_names_are_constants() {
        const LENGTH: Known = Known::new("length");
        let _one = crate::heap::ONE_TEST.lock();
        assert_eq!(Atom::new(""), Atom::EMPTY);
        assert_eq!(Atom::EMPTY.as_str(), "");
        assert_eq!(Atom::get("nothing interned this"), None);
        assert_eq!(Atom::get("default"), Some(known!("default")));
        assert_eq!((LENGTH.atom(), &*LENGTH), (Atom::new("length"), "length"));
        let default = known!("default");
        assert_eq!(Atom::new("default"), default);
        assert_eq!(default.as_str(), "default");
        assert_eq!(default.hash(), hash_text(b"default"));
        let n = if cfg!(miri) { 300 } else { 50_000 };
        let names = || -> Vec<Atom> {
            (0..n)
                .map(|i| Atom::new(&format!("{}{i}", "é".repeat(i % 12))))
                .collect()
        };
        let all: Vec<Vec<Atom>> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..4).map(|_| s.spawn(names)).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(all.iter().all(|one| *one == all[0]));
        for (i, a) in all[0].iter().enumerate() {
            assert_eq!(a.as_str(), format!("{}{i}", "é".repeat(i % 12)));
        }
    }

    /// Each known name is in the table at its own place, once.
    #[test]
    fn known_names_find_themselves() {
        for (index, text) in KNOWN.iter().enumerate() {
            let atom = known_atom(index);
            assert_eq!((atom.as_str(), Atom::get(text)), (*text, Some(atom)));
        }
    }

    /// Texts of each length class that differ in one byte have other hashes.
    #[test]
    fn hash_reads_every_byte() {
        for n in 1..60 {
            let text = vec![b'a'; n];
            for i in 0..n {
                let mut other = text.clone();
                other[i] = b'b';
                assert_ne!(hash_text(&text), hash_text(&other), "{n} {i}");
            }
        }
    }
}
