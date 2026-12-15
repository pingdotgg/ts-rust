//! Tables that many threads read and fill at the same time: the base of one
//! store of types and facts for all checker threads.
//!
//! - [`HandleSet`] finds an object by its content.
//! - [`PairMap`] maps a pair of handles, or another `u64`, to a `u32`.
//!
//! A read takes no lock and writes nothing. A private table, which one
//! thread uses at a time, has the same reads, and its writes are plain
//! stores.
//!
//! The arrays are in the object heap, so a wrong handle or a wrong use of a
//! private table can give a wrong answer, but no undefined behavior.
//!
//! # Why it is correct
//!
//! A table has `SHARDS` shards. The top bits of the mixed hash pick the
//! shard and the next bits the home slot in its array. An entry goes into
//! the first empty slot from its home on. After the home slots comes a tail
//! for the entries that the last homes push out, and then an `END` slot that
//! never takes an entry. So a search ends at the latest there.
//!
//! 1. A slot changes from empty to one entry (or `FROZEN`) by one
//!    compare-and-swap and never again. All inserts of equal content look at
//!    the same slots in the same order. An insert takes a slot only when all
//!    slots before it hold other content for good, and it is the first empty
//!    one. So two equal entries cannot both get in, and the insert that
//!    loses the slot finds the winner in it.
//! 2. To give a shard a larger array, one thread claims it (`GROWING`) and
//!    visits each slot of the old array: it copies an entry and freezes an
//!    empty slot. After its visit a slot never changes, so the new array has
//!    every entry of the old one before other threads see it. An insert that
//!    meets a frozen slot knows that its content is not in the old array (by
//!    1), waits for the new one and starts again there.
//! 3. A shared table keeps its old arrays until it is dropped. A thread that
//!    still reads an old array finds each entry that was there. An entry
//!    that is only in the new array came after the read began.
//! 4. A slot is written with release order and read with acquire order, and
//!    so is the place of the array. So all that a thread wrote to an object
//!    before it inserted the object is visible to each thread that finds it,
//!    also after the entry moved to other arrays.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::heap::{Bump, NIL, after, raw};
use crate::list::Word;
use std::marker::PhantomData;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::{Mutex, PoisonError};

/// log2 of the shards. A thread that needs a shard while another one makes
/// its larger array waits, so an array must be a small part of the table.
/// Miri runs few entries, so it has 2 shards, which grow more often.
const SHARD_BITS: u32 = if cfg!(miri) { 1 } else { 4 };
const SHARDS: usize = 1 << SHARD_BITS;

/// The home slots of the first array of a shard.
const FIRST_PRIVATE: u32 = 8;
const FIRST_SHARED: u32 = if cfg!(miri) { 2 } else { 64 };

/// A slot of `HandleSet` is `hash << 32 | handle`, and 0 when it is empty.
/// Its other values have no handle.
const FROZEN: u64 = 1 << 32;
const END: u64 = 2 << 32;

/// A slot of `PairMap` is a key and then a cell: a value with these bits. An
/// empty slot has the key 0. A thread takes the slot for its key first, and
/// the cell then gets its value. The marks of rule 2 are in the cell.
const PRESENT: u64 = 1 << 32;
const CELL_FROZEN: u64 = 1 << 33;
const CELL_END: u64 = 1 << 34;

/// The array of a shard in one word: the handle of its first slot in the
/// high half and `32 - log2(home slots)` in the low 5 bits.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Array(u64);

/// A thread is copying this array to a larger one.
const GROWING: u64 = 1 << 5;
/// The array of a new shard. Its two home slots are zeros of the nil page.
const NO_ARRAY: Array = Array(31);

impl Array {
    #[inline(always)]
    fn slots(self) -> u32 {
        (self.0 >> 32) as u32
    }

    /// The home slot of the mixed hash `m`.
    #[inline(always)]
    fn home(self, m: u32) -> usize {
        ((m << SHARD_BITS) >> (self.0 as u32 & 31)) as usize
    }

    fn homes(self) -> u32 {
        if self.slots() == NIL {
            return 0;
        }
        1 << (32 - (self.0 as u32 & 31))
    }
}

/// Spreads the bits of a hash. Its top bits are used.
// PERF: one multiply, so that a weak hash (a handle) is not a trap.
#[inline(always)]
fn mix(hash: u32) -> u32 {
    hash.wrapping_mul(0x9E37_79B1)
}

/// `mix` for a pair of handles. The halves of the constant are the two
/// numbers that spread the points of a grid most evenly.
#[inline(always)]
fn mix_pair(key: u64) -> u32 {
    (key.wrapping_mul(0x91E1_0DA5_C13F_A9A9) >> 32) as u32
}

#[inline(always)]
fn shard(m: u32) -> usize {
    (m >> (32 - SHARD_BITS)) as usize
}

// ── Shards ────────────────────────────────────────────────────────────

/// What `HandleSet` and `PairMap` share. `WIDE` is true for the two words of
/// a `PairMap` slot.
// The counters change with the inserts, so they are not in the cache lines
// of `arrays`, which each read needs.
#[repr(C, align(64))]
struct Shards {
    /// An `Array` for each shard.
    arrays: [AtomicU64; SHARDS],
    /// The entries of each shard, about (`count`).
    used: [AtomicU32; SHARDS],
    shared: bool,
    memory: Mutex<Memory>,
}

/// The arrays from this size on have their own `Bump`.
const LARGE: usize = 64 << 10;

struct Memory {
    small: Bump,
    /// The shard and the memory of each large array.
    large: Vec<(usize, Bump)>,
}

impl Shards {
    const fn new(shared: bool) -> Self {
        Self {
            arrays: [const { AtomicU64::new(NO_ARRAY.0) }; SHARDS],
            used: [const { AtomicU32::new(0) }; SHARDS],
            shared,
            memory: Mutex::new(Memory {
                small: Bump::new(),
                large: Vec::new(),
            }),
        }
    }

    #[inline(always)]
    fn array(&self, m: u32) -> Array {
        Array(self.arrays[shard(m)].load(Acquire))
    }

    /// Changes a word of a slot that is still `old`, or returns the value
    /// that another thread gave it.
    #[inline(always)]
    fn put(&self, at: u32, offset: usize, old: u64, new: u64) -> Result<u64, u64> {
        if self.shared {
            return raw::cas64(at, offset, old, new);
        }
        raw::store64_release(at, offset, new);
        Ok(old)
    }

    /// Counts a new entry in slot `i` of `array`, and makes a larger array
    /// when this one is 3/4 full.
    // PERF: in a large array only the entries in each 16th slot count, for 16
    // each. So the threads do not wait for each other at the counter.
    #[inline]
    fn count<const WIDE: bool>(&self, s: usize, array: Array, i: u32) {
        let homes = array.homes();
        let step = if homes < 4096 { 1 } else { 16 };
        if !i.is_multiple_of(step) {
            return;
        }
        let used = if self.shared {
            self.used[s].fetch_add(step, Relaxed)
        } else {
            let used = self.used[s].load(Relaxed);
            self.used[s].store(used + step, Relaxed);
            used
        };
        if used + step > homes / 4 * 3 {
            self.grow::<WIDE>(s, array);
        }
    }

    /// Returns when shard `s` has another array than `array`, which has no
    /// room or is frozen.
    #[cold]
    #[inline(never)]
    fn make_room<const WIDE: bool>(&self, s: usize, array: Array) {
        if self.grow::<WIDE>(s, array) {
            return;
        }
        let mut turns = 0;
        while Array(self.arrays[s].load(Acquire)).slots() == array.slots() {
            turns += 1;
            if turns < 100 && !cfg!(miri) {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }

    /// Gives shard `s` a larger array than `array`. Returns false when
    /// another thread does it or did it.
    #[cold]
    #[inline(never)]
    fn grow<const WIDE: bool>(&self, s: usize, array: Array) -> bool {
        let free = array.0 & !GROWING;
        let claim = self.arrays[s].compare_exchange(free, free | GROWING, Relaxed, Relaxed);
        if claim.is_err() {
            return false;
        }
        let old = array.slots();
        let mut homes = array.homes();
        let mut end = homes;
        let mut tail = 0;
        if homes == 0 {
            homes = if self.shared {
                FIRST_SHARED
            } else {
                FIRST_PRIVATE
            };
        } else {
            while !is_end::<WIDE>(slot::<WIDE>(old, end as usize)) {
                end += 1;
            }
            tail = end - homes;
            if self.used[s].load(Relaxed) >= homes / 2 {
                homes *= 2;
            } else {
                // Few entries, but one run of them is at the end: the hashes
                // are equal or weak. More home slots would not help.
                tail *= 2;
            }
        }
        tail = tail.max((homes / 4).clamp(4, 64));
        let new = loop {
            let slots = self.allocate::<WIDE>(s, homes + tail);
            let new = Array(u64::from(slots) << 32 | u64::from(homes.leading_zeros() + 1));
            if self.fill::<WIDE>(s, old, end, new) {
                break new;
            }
            tail *= 2;
        };
        self.arrays[s].store(new.0, Release);
        if !self.shared {
            // The last one is the new array.
            let large = &mut self.memory().large;
            let n = large.len();
            let mut i = 0;
            large.retain(|&(of, _)| {
                i += 1;
                i == n || of != s
            });
        }
        true
    }

    /// Copies the entries of the `end` slots from `old` on to the empty array
    /// `new`, and freezes them. Returns false when `new` has no room.
    fn fill<const WIDE: bool>(&self, s: usize, old: u32, end: u32, new: Array) -> bool {
        let end = if old == NIL { 0 } else { end };
        let mut used = 0;
        for i in 0..end as usize {
            let from = slot::<WIDE>(old, i);
            let (first, cell) = if WIDE {
                let cell = self.freeze_cell(from);
                if cell & PRESENT == 0 {
                    continue;
                }
                (raw::load64(from, 0), cell & !CELL_FROZEN)
            } else {
                let entry = self.freeze_handle(from);
                if entry as u32 == NIL {
                    continue;
                }
                (entry, 0)
            };
            let m = if WIDE {
                mix_pair(first)
            } else {
                mix((first >> 32) as u32)
            };
            let mut at = slot::<WIDE>(new.slots(), new.home(m));
            while !is_free::<WIDE>(raw::load64(at, 0)) {
                at = slot::<WIDE>(at, 1);
            }
            if is_end::<WIDE>(at) {
                return false;
            }
            raw::store64(at, 0, first);
            if WIDE {
                raw::store64(at, 8, cell);
            }
            used += 1;
        }
        self.used[s].store(used, Relaxed);
        true
    }

    /// The entry of a slot, which now never changes.
    fn freeze_handle(&self, at: u32) -> u64 {
        let entry = raw::load64_acquire(at, 0);
        if entry != 0 || !self.shared {
            return entry;
        }
        raw::cas64(at, 0, 0, FROZEN).unwrap_or_else(|entry| entry)
    }

    /// The cell of a slot, which now never changes.
    fn freeze_cell(&self, at: u32) -> u64 {
        let mut cell = raw::load64_acquire(at, 8);
        while self.shared && cell & CELL_FROZEN == 0 {
            match raw::cas64(at, 8, cell, cell | CELL_FROZEN) {
                Ok(_) => break,
                Err(now) => cell = now,
            }
        }
        cell
    }

    /// An array of `n` empty slots and the end slot.
    fn allocate<const WIDE: bool>(&self, s: usize, n: u32) -> u32 {
        let width = if WIDE { 16 } else { 8 };
        let bytes = (n as usize + 1) * width;
        let mut memory = self.memory();
        let slots = if bytes < LARGE {
            memory.small.alloc_bytes(bytes)
        } else {
            let own = Bump::new();
            let slots = own.alloc_bytes(bytes);
            memory.large.push((s, own));
            slots
        };
        drop(memory);
        // PERF: the first access of a page must be a write. A search reads,
        // which maps the zero page, and then the insert faults again and
        // interrupts all threads.
        for at in (0..bytes).step_by(4096) {
            raw::store64(after(slots, at), 0, 0);
        }
        let end = slot::<WIDE>(slots, n as usize);
        if WIDE {
            raw::store64(end, 8, CELL_END);
        } else {
            raw::store64(end, 0, END);
        }
        slots
    }

    fn memory(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bytes of the arrays, old ones too.
    fn bytes(&self) -> usize {
        let memory = self.memory();
        let large: usize = memory.large.iter().map(|(_, own)| own.bytes()).sum();
        memory.small.bytes() + large
    }
}

/// Slot `i` of an array.
#[inline(always)]
fn slot<const WIDE: bool>(slots: u32, i: usize) -> u32 {
    after(slots, i * if WIDE { 16 } else { 8 })
}

/// True when the first word of a slot has no entry.
#[inline(always)]
fn is_free<const WIDE: bool>(first: u64) -> bool {
    if WIDE {
        first == 0
    } else {
        first as u32 == NIL
    }
}

fn is_end<const WIDE: bool>(at: u32) -> bool {
    if WIDE {
        raw::load64(at, 8) & CELL_END != 0
    } else {
        raw::load64(at, 0) == END
    }
}

// ── HandleSet ─────────────────────────────────────────────────────────

/// A set of objects that are found by their content: one object for each
/// union, tuple, type reference, literal type and mapper of the program.
///
/// `hash` is `hash_words` of the content. `same` compares the content of an
/// entry, and it runs only for entries with an equal hash.
pub struct HandleSet<T = u32> {
    shards: Shards,
    types: PhantomData<fn() -> T>,
}

impl<T: Word> HandleSet<T> {
    /// A set that one thread uses at a time.
    #[must_use]
    pub const fn private() -> Self {
        Self {
            shards: Shards::new(false),
            types: PhantomData,
        }
    }

    /// A set for many threads.
    #[must_use]
    pub const fn shared() -> Self {
        Self {
            shards: Shards::new(true),
            types: PhantomData,
        }
    }

    /// The entry for which `same` is true, or nil. It finds each entry that
    /// was inserted before the call.
    // PERF: the hash in the slot is all of the hash, so `same` nearly always
    // runs once. The loop is small, so it is inlined with it.
    #[inline]
    #[must_use]
    pub fn find(&self, hash: u32, mut same: impl FnMut(T) -> bool) -> T {
        let m = mix(hash);
        let array = self.shards.array(m);
        let mut at = slot::<false>(array.slots(), array.home(m));
        loop {
            let entry = raw::load64_acquire(at, 0);
            let handle = entry as u32;
            if handle == NIL {
                return T::from_bits(NIL);
            }
            if (entry >> 32) as u32 == hash && same(T::from_bits(handle)) {
                return T::from_bits(handle);
            }
            at = slot::<false>(at, 1);
        }
    }

    /// Adds `candidate`, when the set has no entry for which `same` is true.
    /// Returns the entry that the set then has. All threads get the same one
    /// for equal content. When it is not `candidate`, drop that object: no
    /// other thread knows it.
    ///
    /// The object of `candidate` must be complete: other threads can find it
    /// at once.
    ///
    /// # Panics
    ///
    /// When `candidate` is nil.
    #[inline]
    pub fn insert(&self, hash: u32, mut same: impl FnMut(T) -> bool, candidate: T) -> T {
        T::from_bits(self.shards.insert(
            hash,
            &mut |handle| same(T::from_bits(handle)),
            candidate.to_bits(),
        ))
    }

    /// The bytes of the set.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.shards.bytes()
    }
}

impl Shards {
    /// `HandleSet::insert`, one copy for all sets.
    #[inline(never)]
    fn insert(&self, hash: u32, same: &mut dyn FnMut(u32) -> bool, candidate: u32) -> u32 {
        assert!(candidate != NIL, "a set entry is nil");
        let new = u64::from(hash) << 32 | u64::from(candidate);
        let m = mix(hash);
        loop {
            let array = self.array(m);
            let mut i = array.home(m);
            while array != NO_ARRAY {
                let at = slot::<false>(array.slots(), i);
                let mut entry = raw::load64_acquire(at, 0);
                if entry == 0 {
                    match self.put(at, 0, 0, new) {
                        Ok(_) => {
                            self.count::<false>(shard(m), array, i as u32);
                            return candidate;
                        }
                        Err(now) => entry = now,
                    }
                }
                let handle = entry as u32;
                if handle == NIL {
                    // The end of the array, or another thread copies it.
                    break;
                }
                if (entry >> 32) as u32 == hash && same(handle) {
                    return handle;
                }
                i += 1;
            }
            self.make_room::<false>(shard(m), array);
        }
    }
}

// ── PairMap ───────────────────────────────────────────────────────────

/// A map from a `u64` that is not 0 to a value of 4 bytes, for facts of two
/// objects: relation results, properties by name, instantiations by mapper.
/// The value can be nil.
pub struct PairMap<V = u32> {
    shards: Shards,
    types: PhantomData<fn() -> V>,
}

/// The key for two handles, or for a handle and a small number. They are not
/// both 0.
#[inline(always)]
#[must_use]
pub fn pair(a: impl Word, b: impl Word) -> u64 {
    u64::from(a.to_bits()) << 32 | u64::from(b.to_bits())
}

/// What a write does when the key has a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Write {
    /// It keeps the value.
    First,
    /// It adds the new bits to the value.
    Or,
    /// It replaces the value.
    Last,
}

impl<V: Word> PairMap<V> {
    /// A map that one thread uses at a time.
    #[must_use]
    pub const fn private() -> Self {
        Self {
            shards: Shards::new(false),
            types: PhantomData,
        }
    }

    /// A map for many threads.
    #[must_use]
    pub const fn shared() -> Self {
        Self {
            shards: Shards::new(true),
            types: PhantomData,
        }
    }

    /// The value of `key`. It finds each value that was written before the
    /// call.
    #[inline]
    #[must_use]
    pub fn get(&self, key: u64) -> Option<V> {
        let m = mix_pair(key);
        let array = self.shards.array(m);
        let mut at = slot::<true>(array.slots(), array.home(m));
        loop {
            let found = raw::load64(at, 0);
            if found == key {
                let cell = raw::load64_acquire(at, 8);
                return (cell & PRESENT != 0).then(|| V::from_bits(cell as u32));
            }
            if found == 0 {
                return None;
            }
            at = slot::<true>(at, 1);
        }
    }

    /// Sets the value of a key that has none. Returns the value that the key
    /// then has: all threads get the first one.
    ///
    /// # Panics
    ///
    /// When `key` is 0. The other writes too.
    #[inline]
    pub fn insert(&self, key: u64, value: V) -> V {
        V::from_bits(self.shards.write(key, value.to_bits(), Write::First))
    }

    /// Adds `bits` to the value of `key`, which is 0 when the key has none.
    /// Returns the new value. No bit is lost, in whatever order threads do
    /// this.
    #[inline]
    pub fn or(&self, key: u64, bits: V) -> V {
        V::from_bits(self.shards.write(key, bits.to_bits(), Write::Or))
    }

    /// Sets the value of `key`, also when it has one. When two threads do
    /// this at the same time, chance picks the value that stays.
    #[inline]
    pub fn set(&self, key: u64, value: V) {
        self.shards.write(key, value.to_bits(), Write::Last);
    }

    /// The bytes of the map.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.shards.bytes()
    }
}

impl Shards {
    /// The writes of `PairMap`. Returns the value that `key` then has.
    #[inline(never)]
    fn write(&self, key: u64, value: u32, write: Write) -> u32 {
        assert!(key != 0, "a map key is nil");
        let m = mix_pair(key);
        loop {
            let array = self.array(m);
            let mut i = array.home(m);
            while array != NO_ARRAY {
                let at = slot::<true>(array.slots(), i);
                let mut found = raw::load64(at, 0);
                let mut new = false;
                if found == 0 {
                    if raw::load64(at, 8) & (CELL_FROZEN | CELL_END) != 0 {
                        break;
                    }
                    match self.put(at, 0, 0, key) {
                        Ok(_) => (found, new) = (key, true),
                        Err(now) => found = now,
                    }
                }
                if found == key {
                    let Some(value) = self.write_cell(at, value, write) else {
                        break;
                    };
                    if new {
                        self.count::<true>(shard(m), array, i as u32);
                    }
                    return value;
                }
                i += 1;
            }
            self.make_room::<true>(shard(m), array);
        }
    }

    /// Writes the value of a slot. `None`: the slot is frozen.
    #[inline]
    fn write_cell(&self, at: u32, value: u32, write: Write) -> Option<u32> {
        let mut cell = raw::load64_acquire(at, 8);
        loop {
            if cell & CELL_FROZEN != 0 {
                return None;
            }
            let mut new = PRESENT | u64::from(value);
            match write {
                Write::First if cell != 0 => new = cell,
                Write::Or => new |= cell,
                _ => {}
            }
            if new == cell {
                return Some(cell as u32);
            }
            match self.put(at, 8, cell, new) {
                Ok(_) => return Some(new as u32),
                Err(now) => cell = now,
            }
        }
    }
}
