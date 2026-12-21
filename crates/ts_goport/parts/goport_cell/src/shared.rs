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
//!
//! The arrays are objects of the heap, and each access is one atomic
//! operation, but for the writes to a new array. A table writes only to its own
//! arrays, which nothing else gets while the table lives (`arrays`). So a wrong
//! handle, a wrong hash or two threads in a private table give wrong answers,
//! but no undefined behavior.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::arrays::Arrays;
use crate::heap::{NIL, after, raw, units};
use crate::list::Word;
use crate::stress::{Place, pause_at};
use crate::writers;
use std::marker::PhantomData;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64};
use std::sync::{Mutex, PoisonError};

/// log2 of the shards. A thread that inserts into a shard waits while another
/// thread makes its larger array, so an array must be a small part of the
/// table. When 16 threads insert 3 million entries in 0.5 seconds, each one
/// waits about 11 ms with 16 shards and 4 ms with 64. Miri runs few entries,
/// so it has 2 shards, which grow more often.
const SHARD_BITS: u32 = if cfg!(miri) { 1 } else { 6 };
const SHARDS: usize = 1 << SHARD_BITS;

/// The home slots of the first array.
const FIRST_PRIVATE: u32 = 16;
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
    fn home_slot<const WIDE: bool>(self, m: u32) -> u32 {
        slot::<WIDE>(self.slots(), ((m << SHARD_BITS) >> self.shift()) as usize)
    }

    /// `32 - log2(home slots)`.
    #[inline(always)]
    fn shift(self) -> u32 {
        self.0 as u32 & 31
    }

    fn homes(self) -> u32 {
        if self.slots() == NIL {
            return 0;
        }
        1 << (32 - self.shift())
    }
}

/// An odd number with bits like random ones. Not the one of `hash_words`: a
/// second step with the same number spreads less.
const SPREAD: u64 = 0xD6E8_FEB8_6659_FD93;

/// Spreads the bits of a hash. The top bits are for the shard and the next
/// ones for the home slot.
// PERF: handles are often at equal distances, and after one multiply they
// still are. For some distances they then meet in few slots: with 400,000
// keys a search took up to 190 steps. The xor stops that.
#[inline(always)]
fn mix(hash: u32) -> u32 {
    (u64::from(hash ^ hash >> 15).wrapping_mul(SPREAD) >> 32) as u32
}

/// `mix` for a pair of handles.
#[inline(always)]
fn mix_pair(key: u64) -> u32 {
    let x = key.wrapping_mul(SPREAD);
    ((x ^ x >> 32).wrapping_mul(SPREAD) >> 32) as u32
}

#[inline(always)]
fn shard(m: u32) -> usize {
    (m >> (32 - SHARD_BITS)) as usize
}

/// Slot `i` of an array. `WIDE` is true for the two words of a `PairMap`
/// slot.
#[inline(always)]
fn slot<const WIDE: bool>(slots: u32, i: usize) -> u32 {
    after(slots, i * width::<WIDE>())
}

#[inline(always)]
const fn width<const WIDE: bool>() -> usize {
    if WIDE { 16 } else { 8 }
}

fn is_end<const WIDE: bool>(at: u32) -> bool {
    if WIDE {
        raw::load64_shared(at, 8) & CELL_END != 0
    } else {
        raw::load64_shared(at, 0) == END
    }
}

// ── Shards ────────────────────────────────────────────────────────────

/// What `HandleSet` and `PairMap` share.
///
/// A private table has one array, which all shards show to the reads. So it
/// seldom gets a larger one, and a small table is small.
// PERF: inserts write `room`, so it is not in the cache lines of `arrays`,
// which each read needs.
#[repr(C, align(64))]
struct Shards {
    /// An `Array` for each shard.
    arrays: [AtomicU64; SHARDS],
    /// How many entries each shard takes until its array is 3/4 full, about
    /// (`count`).
    room: [AtomicI32; SHARDS],
    shared: bool,
    memory: Mutex<Arrays>,
}

impl Shards {
    const fn new(shared: bool) -> Self {
        Self {
            arrays: [const { AtomicU64::new(NO_ARRAY.0) }; SHARDS],
            room: [const { AtomicI32::new(0) }; SHARDS],
            shared,
            memory: Mutex::new(Arrays::new()),
        }
    }

    /// The array for a read.
    #[inline(always)]
    fn array(&self, m: u32) -> Array {
        self.array_of(shard(m))
    }

    #[inline(always)]
    fn array_of(&self, s: usize) -> Array {
        Array(self.arrays[s].load(Acquire))
    }

    /// The shard for a write.
    #[inline(always)]
    fn shard(&self, m: u32) -> usize {
        if self.shared { shard(m) } else { 0 }
    }

    /// Changes a word of a slot from `old` to `new`. Returns the value before:
    /// `old`, or the value of another thread, and then the word keeps that.
    /// Both forms have release order, so that two threads in a private table
    /// do not see parts of an object.
    #[inline(always)]
    fn put(&self, at: u32, offset: usize, old: u64, new: u64) -> u64 {
        if self.shared {
            return raw::swap64(at, offset, old, new);
        }
        raw::store64_release(at, offset, new);
        old
    }

    /// The slot for an entry that a private table does not have. `None`: it
    /// can have the entry (`other` is false for that one and for an empty
    /// slot), it needs a larger array, or it is not private.
    // PERF: this is all that most inserts of a private table do. It calls
    // nothing, so they need no stack frame.
    #[inline(always)]
    fn new_slot<const WIDE: bool>(&self, m: u32, other: impl Fn(u64) -> bool) -> Option<u32> {
        let array = self.array_of(0);
        // By mistake another thread can make the first array now, and `room`
        // is then the one of that array. No write may go to the nil page.
        if self.shared || array.slots() == NIL {
            return None;
        }
        let mut at = array.home_slot::<WIDE>(m);
        let mut word = raw::load64_shared(at, 0);
        while other(word) {
            at = slot::<WIDE>(at, 1);
            word = raw::load64_shared(at, 0);
        }
        let room = self.room[0].load(Relaxed);
        // The end slot of a `PairMap` has only a cell.
        if word != 0 || room <= 0 || WIDE && raw::load64_shared(at, 8) != 0 {
            return None;
        }
        self.room[0].store(room - 1, Relaxed);
        Some(at)
    }

    /// Counts the new entry in slot `at` of `array`, and makes a larger array
    /// when this one had no room for it.
    #[inline(always)]
    fn count<const WIDE: bool>(&self, s: usize, array: Array, at: u32) {
        let room = if self.shared {
            // PERF: from 1024 home slots on, only the entries in each 16th
            // slot count, for 16 each. So the threads do not wait for each
            // other at the counter.
            let step = if array.homes() < 1024 { 1 } else { 16 };
            let i = (at - array.slots()) / units(width::<WIDE>());
            if !i.is_multiple_of(step) {
                return;
            }
            self.room[s].fetch_sub(step.cast_signed(), Relaxed)
        } else {
            let room = self.room[s].load(Relaxed);
            self.room[s].store(room - 1, Relaxed);
            room
        };
        if room <= 0 {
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
        let mut turn = 0;
        while Array(self.arrays[s].load(Relaxed)).slots() == array.slots() {
            pause(&mut turn);
        }
    }

    /// Gives shard `s` a larger array than `array`. Returns false when
    /// another thread does it or did it.
    #[cold]
    #[inline(never)]
    fn grow<const WIDE: bool>(&self, s: usize, array: Array) -> bool {
        let free = array.0 & !GROWING;
        // Relaxed: who loads the claimed word still sees all that was written
        // before the store of this array (a release sequence).
        let claim = self.arrays[s].compare_exchange(free, free | GROWING, Relaxed, Relaxed);
        if claim.is_err() {
            return false;
        }
        let old = array.slots();
        let mut homes = array.homes();
        let mut end = homes;
        let mut tail = 0;
        if old == NIL {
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
            if self.room[s].load(Relaxed) <= (homes / 4).cast_signed() {
                // PERF: most tables are small, so they skip some sizes. A
                // shared table has many arrays, so it uses more memory then:
                // at most 8 KB for each.
                let skips = if self.shared {
                    homes < 1024
                } else {
                    homes < 256
                };
                homes *= if skips { 4 } else { 2 };
            } else {
                // Few entries, but one run of them is at the end: the hashes
                // are equal or weak. More home slots would not help.
                tail *= 2;
            }
        }
        tail = tail.max((homes / 4).clamp(4, 64));
        let slots = self.allocate::<WIDE>(homes + tail);
        let new = Array(u64::from(slots) << 32 | u64::from(homes.leading_zeros() + 1));
        self.copy::<WIDE>(s, old, end, new);
        if self.shared {
            self.arrays[s].store(new.0, Release);
            return true;
        }
        for array in &self.arrays {
            array.store(new.0, Release);
        }
        // Not the end slot: a search in the old array must still end there.
        Arrays::retire(old, end as usize * width::<WIDE>());
        true
    }

    /// Copies the entries of the first `end` slots of `old` to the empty
    /// array `new`, and freezes these slots.
    ///
    /// They have room. Each entry has a slot of its own that is not before
    /// its home, so the homes from `k` on have at most `end - k` entries. The
    /// new homes are the old ones, or 2 or 4 for each old one, and the tail is
    /// not shorter. So also in `new` these entries end before the `END` slot.
    fn copy<const WIDE: bool>(&self, s: usize, old: u32, end: u32, new: Array) {
        let _all = writers::Shared::new();
        let shared = self.shared;
        // Miri has arrays with 2 home slots: both count.
        let mut room = (new.homes() - new.homes() / 4).cast_signed();
        let mut from = old;
        while from != slot::<WIDE>(old, end as usize) {
            let at = from;
            from = slot::<WIDE>(from, 1);
            let (first, cell, m) = if WIDE {
                let cell = freeze_cell(at, shared);
                if cell & PRESENT == 0 {
                    continue;
                }
                let key = raw::load64_shared(at, 0);
                (key, cell & !CELL_FROZEN, mix_pair(key))
            } else {
                let entry = freeze_entry(at, shared);
                if entry as u32 == NIL {
                    continue;
                }
                (entry, 0, mix((entry >> 32) as u32))
            };
            let mut to = new.home_slot::<WIDE>(m);
            while raw::load64(to, 0) != 0 {
                to = slot::<WIDE>(to, 1);
            }
            debug_assert!(!is_end::<WIDE>(to), "an entry has no room");
            raw::store64(to, 0, first);
            if WIDE {
                raw::store64(to, 8, cell);
            }
            room -= 1;
        }
        self.room[s].store(room, Relaxed);
    }

    /// An array of `n` empty slots and the end slot.
    fn allocate<const WIDE: bool>(&self, n: u32) -> u32 {
        let _all = writers::Shared::new();
        let bytes = (n as usize + 1) * width::<WIDE>();
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let slots = memory.take(bytes);
        drop(memory);
        let end = slot::<WIDE>(slots, n as usize);
        if WIDE {
            raw::store64(end, 8, CELL_END);
        } else {
            raw::store64(end, 0, END);
        }
        slots
    }
}

/// The entry of a `HandleSet` slot, or 0. The slot then never changes.
#[inline(always)]
fn freeze_entry(at: u32, shared: bool) -> u64 {
    let entry = raw::load64_acquire(at, 0);
    if entry != 0 || !shared {
        return entry;
    }
    raw::swap64(at, 0, 0, FROZEN)
}

/// The cell of a `PairMap` slot, which then never changes.
#[inline(always)]
fn freeze_cell(at: u32, shared: bool) -> u64 {
    let mut cell = raw::load64_shared(at, 8);
    if shared {
        loop {
            let before = raw::swap64(at, 8, cell, cell | CELL_FROZEN);
            if before == cell {
                break;
            }
            cell = before;
        }
    }
    cell
}

/// A thread has ended with a panic.
static GIVES_UP: AtomicBool = AtomicBool::new(false);

/// This thread has ended its work with a panic. It can have a fact, a table or
/// the members of a type in the middle of a step. So who waits for another
/// thread panics, too, from now on. Else it waits without an end.
pub fn give_up() {
    GIVES_UP.store(true, Relaxed);
}

/// Waits a moment for another thread that is in a short step without a lock.
#[inline(never)]
pub(crate) fn pause(turn: &mut u32) {
    *turn += 1;
    if *turn < 100 && !cfg!(miri) {
        std::hint::spin_loop();
    } else {
        assert!(!GIVES_UP.load(Relaxed), "another thread had a panic");
        std::thread::yield_now();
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
    /// was inserted before the call. In a private set `same` must not add to
    /// the set: the set clears its old array when it grows.
    // PERF: the slot has all bits of the hash, so `same` nearly always runs
    // once. The loop is small, so it is inlined with it.
    #[inline]
    #[must_use]
    pub fn find(&self, hash: u32, mut same: impl FnMut(T) -> bool) -> T {
        let m = mix(hash);
        let array = self.shards.array(m);
        let mut at = array.home_slot::<false>(m);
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

    /// The entry for which `same` is true, or a new one of `make`, whose object
    /// is complete. As `find` and then `insert`, for a set that is shared, with
    /// one search. `make` can run and its object is not used, when another
    /// thread adds the same entry now. `make` does not add to this set.
    #[inline]
    #[must_use]
    pub fn find_or_make(
        &self,
        hash: u32,
        mut same: impl FnMut(T) -> bool,
        make: impl FnOnce() -> T,
    ) -> T {
        let m = mix(hash);
        let array = self.shards.array(m);
        let mut at = array.home_slot::<false>(m);
        let mut entry = raw::load64_acquire(at, 0);
        while entry as u32 != NIL {
            if (entry >> 32) as u32 == hash && same(T::from_bits(entry as u32)) {
                return T::from_bits(entry as u32);
            }
            at = slot::<false>(at, 1);
            entry = raw::load64_acquire(at, 0);
        }
        let candidate = make();
        // Not 0: the end of the array, or another thread copies it.
        if entry == 0 && array.slots() != NIL && self.shards.shared {
            let new = u64::from(hash) << 32 | u64::from(candidate.to_bits());
            writers::note(candidate.to_bits());
            if raw::swap64(at, 0, 0, new) == 0 {
                self.shards.count::<false>(shard(m), array, at);
                pause_at(Place::Insert);
                return candidate;
            }
        }
        self.insert(hash, same, candidate)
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
}

impl Shards {
    /// `HandleSet::insert`, one copy for all sets.
    #[inline(never)]
    fn insert(&self, hash: u32, same: &mut dyn FnMut(u32) -> bool, candidate: u32) -> u32 {
        assert!(candidate != NIL, "a set entry is nil");
        writers::note(candidate);
        let m = mix(hash);
        let other = |entry: u64| entry as u32 != NIL && (entry >> 32) as u32 != hash;
        if let Some(at) = self.new_slot::<false>(m, other) {
            raw::store64_release(at, 0, u64::from(hash) << 32 | u64::from(candidate));
            return candidate;
        }
        let entry = self.insert_slowly(m, hash, same, candidate);
        pause_at(Place::Insert);
        entry
    }

    /// `insert` in all other cases.
    #[inline(never)]
    fn insert_slowly(
        &self,
        m: u32,
        hash: u32,
        same: &mut dyn FnMut(u32) -> bool,
        candidate: u32,
    ) -> u32 {
        let s = self.shard(m);
        'array: loop {
            let array = self.array_of(s);
            let mut at = array.home_slot::<false>(m);
            while array.slots() != NIL {
                let entry = raw::load64_acquire(at, 0);
                let handle = entry as u32;
                if handle == NIL {
                    if entry != 0 {
                        // The end of the array, or another thread copies it.
                        break;
                    }
                    let new = u64::from(hash) << 32 | u64::from(candidate);
                    if self.put(at, 0, 0, new) == 0 {
                        self.count::<false>(s, array, at);
                        return candidate;
                    }
                    // Another thread has the slot now: look at its entry.
                    continue;
                }
                if (entry >> 32) as u32 == hash {
                    if same(handle) {
                        return handle;
                    }
                    // `same` can have added to this set.
                    if self.array_of(s) != array {
                        continue 'array;
                    }
                }
                at = slot::<false>(at, 1);
            }
            self.make_room::<false>(s, array);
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
#[derive(Clone, Copy)]
enum Rule {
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
        let mut at = array.home_slot::<true>(m);
        loop {
            let found = raw::load64_shared(at, 0);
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
        V::from_bits(self.shards.write(key, value.to_bits(), Rule::First))
    }

    /// Adds `bits` to the value of `key`, which is 0 when the key has none.
    /// Returns the new value. No bit is lost, in whatever order threads do
    /// this.
    #[inline]
    pub fn or(&self, key: u64, bits: V) -> V {
        V::from_bits(self.shards.write(key, bits.to_bits(), Rule::Or))
    }

    /// Sets the value of `key`, also when it has one. When two threads do
    /// this at the same time, chance picks the value that stays.
    #[inline]
    pub fn set(&self, key: u64, value: V) {
        self.shards.write(key, value.to_bits(), Rule::Last);
    }
}

impl Shards {
    /// The writes of `PairMap`. Returns the value that `key` then has.
    #[inline(never)]
    fn write(&self, key: u64, value: u32, rule: Rule) -> u32 {
        assert!(key != 0, "a map key is nil");
        let m = mix_pair(key);
        if let Some(at) = self.new_slot::<true>(m, |other| other != 0 && other != key) {
            raw::store64_shared(at, 0, key);
            raw::store64_release(at, 8, PRESENT | u64::from(value));
            return value;
        }
        self.write_slowly(m, key, value, rule)
    }

    /// `write` in all other cases.
    #[inline(never)]
    fn write_slowly(&self, m: u32, key: u64, value: u32, rule: Rule) -> u32 {
        let s = self.shard(m);
        loop {
            let array = self.array_of(s);
            let mut at = array.home_slot::<true>(m);
            while array.slots() != NIL {
                let mut found = raw::load64_shared(at, 0);
                if found == 0 {
                    if raw::load64_shared(at, 8) & (CELL_FROZEN | CELL_END) != 0 {
                        break;
                    }
                    found = self.put(at, 0, 0, key);
                }
                // 0: this call took the slot.
                if found == key || found == 0 {
                    let Some(value) = self.write_cell(at, value, rule) else {
                        break;
                    };
                    if found == 0 {
                        self.count::<true>(s, array, at);
                    }
                    return value;
                }
                at = slot::<true>(at, 1);
            }
            self.make_room::<true>(s, array);
        }
    }

    /// Writes the value of a slot. `None`: the slot is frozen.
    #[inline]
    fn write_cell(&self, at: u32, value: u32, rule: Rule) -> Option<u32> {
        let mut cell = raw::load64_acquire(at, 8);
        loop {
            if cell & CELL_FROZEN != 0 {
                return None;
            }
            let mut new = PRESENT | u64::from(value);
            match rule {
                Rule::First if cell != 0 => new = cell,
                Rule::Or => new |= cell,
                _ => {}
            }
            if new == cell {
                return Some(cell as u32);
            }
            let before = self.put(at, 8, cell, new);
            if before == cell {
                return Some(new as u32);
            }
            cell = before;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entries before the end slot of each array.
    fn entries<const WIDE: bool>(shards: &Shards) -> usize {
        let mut arrays: Vec<u32> = (0..SHARDS).map(|s| shards.array_of(s).slots()).collect();
        // A private table has one array.
        arrays.dedup();
        arrays.retain(|&slots| slots != NIL);
        let mut count = 0;
        for mut at in arrays {
            while !is_end::<WIDE>(at) {
                count += usize::from(raw::load64(at, 0) != 0);
                at = slot::<WIDE>(at, 1);
            }
        }
        count
    }

    /// Keys with a home near the end of an array fill its tail up to the end
    /// slot, long before the array is 3/4 full. No entry takes the end slot.
    #[test]
    fn many_keys_at_the_end_of_an_array() {
        let n = if cfg!(miri) { 24 } else { 1000 };
        let near_end = |m: u32| m << SHARD_BITS >= 0xF800_0000;
        let keys: Vec<u64> = (1..)
            .filter(|&key| near_end(mix_pair(key)))
            .take(n)
            .collect();
        let hashes: Vec<u32> = (1..).filter(|&hash| near_end(mix(hash))).take(n).collect();
        for (threads, map, set) in [
            (1, PairMap::<u32>::private(), HandleSet::<u32>::private()),
            (3, PairMap::shared(), HandleSet::shared()),
        ] {
            let fill = || {
                for (i, (&key, &hash)) in keys.iter().zip(&hashes).enumerate() {
                    let value = key as u32 | 1;
                    assert_eq!(map.insert(key, value), value);
                    assert_eq!(set.insert(hash, |other| other == value, value), value);
                    assert_eq!(map.get(key), Some(value));
                    if threads == 1 {
                        assert_eq!(entries::<true>(&map.shards), i + 1);
                        assert_eq!(entries::<false>(&set.shards), i + 1);
                    }
                }
            };
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(fill);
                }
            });
            for (&key, &hash) in keys.iter().zip(&hashes) {
                let value = key as u32 | 1;
                assert_eq!(map.get(key), Some(value));
                assert_eq!(set.find(hash, |other| other == value), value);
            }
            assert_eq!(entries::<true>(&map.shards), n);
            assert_eq!(entries::<false>(&set.shards), n);
        }
    }
}
