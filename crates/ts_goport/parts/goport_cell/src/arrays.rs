//! The memory of the arrays of `HandleSet` and `PairMap` (`shared`).
//!
//! A table keeps each array that it ever had until it is dropped, because
//! another thread can still read an old one. In a private table that is a
//! mistake of the caller, which must give no more than wrong answers. After
//! the drop no thread reads them. The next tables then take the small arrays,
//! so a new table needs no system call and no new page. A large array has
//! pages of its own, which go back to the heap.

use crate::heap::{self, Bump, NIL, raw, units};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// An array of this many bytes is large. Miri has only small tables.
// PERF: with 128 KiB, a private map of 5,000 pairs has 61 bytes for each
// entry and not 44, and an insert takes the same time.
const LARGE: usize = if cfg!(miri) { 1 << 10 } else { 64 << 10 };

/// Before a small array: the next one in its list, its bytes, and its place in
/// `SPARE`. So the slots are still at a multiple of 16 bytes.
const HEAD: u32 = units(16);

/// The arrays of a table.
pub(crate) struct Arrays {
    /// The list of the small ones.
    small: u32,
    /// One for each large array. One for all would take more pages than the
    /// arrays need.
    large: Vec<Bump>,
}

/// The small arrays that no table has. A thread uses its own place in `SPARE`,
/// and an array goes back to the place that it came from. When it went to the
/// place of the thread that drops the table, the threads that make the tables
/// never got it again.
struct Spare {
    /// A size in bytes, and the list of the arrays of that size.
    lists: Vec<(u32, u32)>,
    /// Where new ones come from.
    heap: Bump,
}

// PERF: the threads of a check start with hundreds of tables, whose arrays all
// grow in the first milliseconds. With one place for all threads, and 16 of
// them, a check of TypeORM waited 15,000 times. Now it is 1,800.
static SPARE: [Mutex<Spare>; PLACES] = [const {
    Mutex::new(Spare {
        lists: Vec::new(),
        heap: Bump::new(),
    })
}; PLACES];
/// wasm has one thread.
const PLACES: usize = if cfg!(target_family = "wasm") { 1 } else { 32 };

/// The place of this thread.
fn place() -> u32 {
    static THREADS: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static THREAD: usize = THREADS.fetch_add(1, Relaxed);
    }
    // A thread that ends has no number.
    let thread = THREAD.try_with(|thread| *thread).unwrap_or(0);
    #[cfg_attr(target_family = "wasm", expect(clippy::modulo_one))]
    let place = thread % PLACES;
    u32::try_from(place).unwrap_or(0)
}

fn spare(place: u32) -> MutexGuard<'static, Spare> {
    let spare = &SPARE[place as usize];
    spare.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Spare {
    fn list(&mut self, bytes: u32) -> &mut u32 {
        let known = self.lists.iter().position(|&(size, _)| size == bytes);
        let i = known.unwrap_or_else(|| {
            self.lists.push((bytes, NIL));
            self.lists.len() - 1
        });
        &mut self.lists[i].1
    }
}

/// An object of zeros at a multiple of 16 bytes: no slot is in two cache
/// lines.
fn aligned(heap: &Bump, bytes: usize) -> u32 {
    heap.alloc_bytes(bytes + 8).next_multiple_of(units(16))
}

impl Arrays {
    pub(crate) const fn new() -> Self {
        Self {
            small: NIL,
            large: Vec::new(),
        }
    }

    /// `bytes` bytes of zeros.
    pub(crate) fn take(&mut self, bytes: usize) -> u32 {
        if bytes >= LARGE {
            let pages = Bump::new();
            let array = aligned(&pages, bytes);
            self.large.push(pages);
            // PERF: without it, 100,000 inserts take 1.2 to 1.3 times as
            // long, and a million 1.4 times.
            heap::fill(array, bytes);
            return array;
        }
        #[allow(clippy::cast_possible_truncation)]
        let size = bytes as u32;
        let place = place();
        let mut spare = spare(place);
        let list = spare.list(size);
        let mut array = *list;
        if array == NIL {
            array = aligned(&spare.heap, bytes + 16) + HEAD;
            raw::store32(array - HEAD, 4, size);
            raw::store32(array - HEAD, 8, place);
        } else {
            *list = raw::load32(array - HEAD, 0);
            drop(spare);
            raw::clear(array, bytes);
        }
        raw::store32(array - HEAD, 0, self.small);
        self.small = array;
        array
    }

    /// The owner of this array has a larger one and needs it no more. The
    /// memory of a large one goes back to the system (only on Linux).
    pub(crate) fn retire(array: u32, bytes: usize) {
        if bytes >= LARGE {
            heap::discard(array, bytes);
        }
    }
}

impl Drop for Arrays {
    fn drop(&mut self) {
        if self.small == NIL {
            return;
        }
        // Another thread can have made these arrays.
        let _all = crate::writers::Shared::new();
        let mut last = raw::load32(self.small - HEAD, 8);
        let mut spare = spare(last);
        while self.small != NIL {
            let array = self.small;
            let place = raw::load32(array - HEAD, 8);
            if place != last {
                drop(spare);
                spare = self::spare(place);
                last = place;
            }
            self.small = raw::load32(array - HEAD, 0);
            let first = spare.list(raw::load32(array - HEAD, 4));
            raw::store32(array - HEAD, 0, *first);
            *first = array;
        }
    }
}
