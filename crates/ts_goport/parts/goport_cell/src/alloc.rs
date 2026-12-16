//! The global allocator: `Vec`, `String`, `HashMap`, `Box` and all other
//! memory that is not in the object heap (`heap.rs`).
//!
//! All memory is in one region of address space, cut in granules of 4 KiB.
//! `KIND` has one byte for each granule and tells what is in it, so `free`
//! needs only the pointer. The size of the object is not an argument: that
//! makes each of the 36,000 free calls in the native binary shorter (240 KB
//! in all), and the lookup is one load, less work than the size class of a
//! size.
//!
//! - Small objects, up to 32 KiB, have 40 sizes: 16 to 128 in steps of 16,
//!   then 4 for each doubling. A span is 16 to 128 KiB with objects of one
//!   size. Each thread has two lists of free objects for each size
//!   (`Cache`), so most calls take no lock. The other free objects are bits
//!   of a table (`Entry`), so a thread that needs a list gets objects that
//!   are beside each other. wasm has one thread, so it has only one list for
//!   each size.
//! - Large blocks are whole granules. `Pages` finds them in lists of free
//!   runs of about the same length. A freed block joins the free runs beside
//!   it.
//! - A span stays with its size. The memory of long free runs goes back to
//!   the system when there is much of it (`Pages::purge`), and all free
//!   memory when the program waits (`trim`).
//!
//! Nothing here allocates, and no lock is held while another function than
//! a system call runs.

// PERF: a big check calls `malloc` and `free` about 100 million times, so
// their parts are always inlined into them. A granule number has at most 25
// bits. All addresses here are multiples of 16.
#![allow(
    unsafe_code,
    clippy::inline_always,
    clippy::cast_possible_truncation,
    clippy::cast_ptr_alignment
)]

use std::alloc::{GlobalAlloc, Layout};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, AtomicU8, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The allocator. Use it as `#[global_allocator]`.
pub struct Alloc;

/// log2 of the bytes of a granule.
// PERF: with 16 KiB, large blocks had 95 MB of rounding at the end of a VS
// Code check, 22 MB with 4 KiB. Huge pages give memory to the rounding too.
// Miri is 8 times slower with 4 KiB.
const SHIFT: u32 = if cfg!(miri) { 14 } else { 12 };
const GRANULE: usize = 1 << SHIFT;
/// The largest small object.
const SMALL: usize = 32 << 10;
/// The number of small sizes. Their bins are 1 to `BINS`.
const BINS: usize = 40;

/// What is in each granule: the bin of a span of small objects, `LARGE` for
/// the first granule of a large block, `TAIL` for its other granules, `FREE`
/// for the first and last granule of a free run, or 0 for all others. The
/// last entry stays 0, so the scan of a tail ends.
static KIND: [AtomicU8; GRANULES + 1] = [const { AtomicU8::new(0) }; GRANULES + 1];
const LARGE: usize = BINS + 1;
const TAIL: usize = BINS + 2;
const FREE: usize = BINS + 3;
const KINDS: usize = BINS + 3;

/// The granules of the region: 128 GiB. The used part of `KIND` is 1 byte
/// for 4 KiB, the rest costs nothing.
#[cfg(all(target_pointer_width = "64", not(miri)))]
const GRANULES: usize = 1 << (37 - SHIFT);
#[cfg(all(target_pointer_width = "32", not(miri)))]
const GRANULES: usize = 1 << (32 - SHIFT);
#[cfg(miri)]
const GRANULES: usize = 1 << (26 - SHIFT);

/// A span is 1 to 8 times this many granules: 16 to 128 KiB.
const SPAN: usize = (16 << 10) >> SHIFT;

/// The most objects in a full list.
const BATCH: usize = 64;

/// The size of a bin and how it moves.
#[derive(Clone, Copy)]
#[allow(dead_code)] // `batch` is only for `Cache`.
struct Bin {
    /// Bytes of an object.
    size: u16,
    /// Objects in a full list.
    batch: u8,
    /// Granules of a span. A size is this number times a power of 2, or
    /// divided by one, so a span holds `batch` objects a whole number of
    /// times.
    granules: u8,
}

static BIN: [Bin; BINS + 1] = {
    let mut bins = [Bin {
        size: 0,
        batch: 0,
        granules: 0,
    }; BINS + 1];
    let mut bin = 1;
    while bin <= BINS {
        let (granules, shift) = if bin <= 4 {
            (bin, 4)
        } else {
            ((bin - 1) % 4 + 5, (bin - 1) / 4 + 3)
        };
        let batch = if shift < 10 { 1024 >> shift } else { 1 };
        assert!(batch <= BATCH);
        bins[bin] = Bin {
            size: (granules << shift) as u16,
            batch: batch as u8,
            granules: (granules * SPAN) as u8,
        };
        bin += 1;
    }
    bins
};

/// The bin of an object of `size` bytes, 1 to `SMALL`.
#[inline(always)]
const fn bin_of(size: usize) -> usize {
    let last = size - 1;
    let top = (last | 64).ilog2() as usize;
    top * 4 - 23 + ((last * 4) >> top)
}

#[inline(always)]
fn bin(bin: usize) -> Bin {
    debug_assert!((1..=BINS).contains(&bin));
    // SAFETY: each caller has a bin from `bin_of` or `KIND`.
    unsafe { *BIN.get_unchecked(bin) }
}

#[inline(always)]
fn kind(granule: usize) -> &'static AtomicU8 {
    debug_assert!(granule <= GRANULES);
    // SAFETY: a granule of the region, or the one after the last.
    unsafe { KIND.get_unchecked(granule) }
}

/// The granule of a pointer into the region.
#[inline(always)]
fn granule_of(p: *mut u8) -> usize {
    (p.addr() >> SHIFT).wrapping_sub(sys::base() >> SHIFT)
}

/// The pointer to the whole object at `p`. The one of a caller can be valid
/// for the bytes of its layout only (from a `Box`), and the next owner of the
/// object can use more.
// `expose`: when a `Box` is an argument of `drop`, only its own pointer can
// write to it until that call ends.
#[inline(always)]
fn whole(p: *mut u8) -> *mut u8 {
    std::ptr::with_exposed_provenance_mut(p.expose_provenance())
}

#[inline(always)]
fn address(granule: usize) -> *mut u8 {
    std::ptr::with_exposed_provenance_mut(sys::base() + (granule << SHIFT))
}

/// A free object in a list.
struct Free {
    next: *mut Free,
}

/// The free objects that start in a granule of a span and that no thread
/// has. The lock of their bin guards it.
// PERF: with linked lists here, an edit in a language server needed 17% more
// cycles (tRPC): the objects of a list were everywhere in memory, and each
// step in a list was a cache miss.
#[allow(dead_code)] // It is only for `Cache`.
struct Entry {
    /// One bit for each 16 bytes.
    bits: [u64; GRANULE / 1024],
    /// The next granule with free objects of this bin: its number plus 1, or
    /// `END`. 0 when this granule has none.
    next: u32,
}

/// The entries of `PART` granules each. They are in the region, and
/// `new_span` makes them.
static TABLE: [AtomicPtr<Entry>; GRANULES / PART] =
    [const { AtomicPtr::new(null_mut()) }; GRANULES / PART];
const PART: usize = 1024;

// ── Large blocks ──────────────────────────────────────────────────────

/// A free run of granules. This is in its first bytes, and its length is
/// also in its last 8 bytes. Its first and its last granule have the kind
/// `FREE`, so the block after it and the block before it find it.
struct Run {
    next: *mut Run,
    prev: *mut Run,
    len: usize,
    /// False when the system has no memory for it: it was never used, or
    /// `purge` gave it back.
    dirty: bool,
}

/// Runs of about the same length are in one list: 1 to 7 granules, then 4
/// lists for each doubling. The last list has all runs of 448 MiB or more.
const LISTS: usize = 64;

/// The granules of the region.
struct Pages {
    lists: [*mut Run; LISTS],
    /// Bit `i`: `lists[i]` is not empty.
    filled: u64,
    /// The granules from here to `mapped` were never used: they read as
    /// zeros.
    fresh: usize,
    mapped: usize,
    /// Granules in dirty runs, and how many of them start a `purge`.
    unused: usize,
    purge_at: usize,
    /// When the last `purge` was.
    purged: Option<Instant>,
    /// The granules without memory that came in use since then.
    refilled: usize,
    /// Granules in large blocks (without `CACHES` also in spans), and the
    /// blocks that were ever asked for.
    large: usize,
    requests: u64,
}

static PAGES: Shared<Pages> = Shared::new(Pages {
    lists: [null_mut(); LISTS],
    filled: 0,
    fresh: 0,
    mapped: 0,
    unused: 0,
    purge_at: KEEP,
    purged: None,
    refilled: 0,
    large: 0,
    requests: 0,
});

/// `purge` starts when more than 16 MiB are unused.
const KEEP: usize = (16 << 20) >> SHIFT;
/// wasm cannot give memory back.
const PURGES: bool = !cfg!(target_family = "wasm");

/// The list of a run of `n` granules.
const fn list_of(n: usize) -> usize {
    let top = (n | 4).ilog2() as usize;
    let list = top * 4 - 8 + ((n * 4) >> top);
    if list < LISTS { list } else { LISTS - 1 }
}

fn is_free(granule: usize) -> bool {
    kind(granule).load(Relaxed) as usize == FREE
}

impl Pages {
    /// Makes the entries of these granules.
    fn add_entries(&mut self, span: std::ops::Range<usize>) -> Option<()> {
        for part in &TABLE[span.start / PART..=(span.end - 1) / PART] {
            if part.load(Relaxed).is_null() {
                let n = size_of::<[Entry; PART]>().div_ceil(GRANULE);
                let (start, zeros) = self.take(n)?;
                set_kinds(start..start + n, 0);
                if !zeros {
                    // SAFETY: `take` gave these granules to this call.
                    unsafe { address(start).write_bytes(0, n << SHIFT) };
                }
                part.store(address(start).cast(), Relaxed);
            }
        }
        Some(())
    }

    /// `n` free granules that touch, and true when they read as zeros.
    fn take(&mut self, n: usize) -> Option<(usize, bool)> {
        let list = list_of(n);
        // The runs of this list can be too short: look at some of them.
        let mut run = self.lists[list];
        for _ in 0..8 {
            // SAFETY: a run in a list is free memory.
            unsafe {
                if run.is_null() || (*run).len >= n {
                    break;
                }
                run = (*run).next;
            }
        }
        // SAFETY: as above.
        if run.is_null() || unsafe { (*run).len } < n {
            // The shortest of the longer ones.
            let longer = self.filled & (!1 << list);
            if longer == 0 {
                if self.mapped - self.fresh < n {
                    self.grow(n)?;
                }
                self.fresh += n;
                return Some((self.fresh - n, true));
            }
            run = self.lists[longer.trailing_zeros() as usize];
        }
        let start = granule_of(run.cast());
        self.cut(start, n);
        Some((start, false))
    }

    /// Takes the first `n` granules of the run at `start`. The rest stays
    /// free.
    fn cut(&mut self, start: usize, n: usize) {
        let (len, dirty) = self.unlink(start);
        if len > n {
            self.link(start + n, len - n, dirty);
        }
        if PURGES && !dirty {
            self.refilled += n;
        }
    }

    /// Frees `n` granules. They join the free runs beside them.
    fn give(&mut self, mut start: usize, mut n: usize, mut dirty: bool) {
        if n == 0 {
            return;
        }
        if start > 0 && is_free(start - 1) {
            // SAFETY: the last bytes of a free run are its length.
            start -= unsafe { *address(start).cast::<usize>().sub(1) };
            let (len, before) = self.unlink(start);
            n += len;
            dirty |= before;
        }
        if is_free(start + n) {
            let (len, after) = self.unlink(start + n);
            n += len;
            dirty |= after;
        }
        self.link(start, n, dirty);
        if PURGES && self.unused > self.purge_at {
            // Not again and again for large blocks that live for a moment:
            // each of them would get new pages from the system.
            let soon = |last: Instant| last.elapsed() < PAUSE;
            let wait = self.refilled >= PURGE
                && self.unused < 4 * self.purge_at
                && self.purged.is_some_and(soon);
            if !wait {
                self.purge(PURGE, &|| false);
            }
        }
    }

    fn link(&mut self, start: usize, len: usize, dirty: bool) {
        let list = list_of(len);
        let run = address(start).cast::<Run>();
        let next = self.lists[list];
        // SAFETY: these granules are free. A run in a list is free memory.
        unsafe {
            run.write(Run {
                next,
                prev: null_mut(),
                len,
                dirty,
            });
            *address(start + len).cast::<usize>().sub(1) = len;
            if !next.is_null() {
                (*next).prev = run;
            }
        }
        kind(start).store(FREE as u8, Relaxed);
        kind(start + len - 1).store(FREE as u8, Relaxed);
        self.lists[list] = run;
        self.filled |= 1 << list;
        if PURGES && dirty {
            self.unused += len;
        }
    }

    /// Takes the run at `start` out of its list. Returns its length and
    /// whether it was dirty.
    fn unlink(&mut self, start: usize) -> (usize, bool) {
        // SAFETY: a free run starts at `start`. The runs beside it in the
        // list are free memory.
        unsafe {
            let Run {
                next,
                prev,
                len,
                dirty,
            } = address(start).cast::<Run>().read();
            if !next.is_null() {
                (*next).prev = prev;
            }
            if prev.is_null() {
                let list = list_of(len);
                self.lists[list] = next;
                if next.is_null() {
                    self.filled &= !(1 << list);
                }
            } else {
                (*prev).next = next;
            }
            if PURGES && dirty {
                self.unused -= len;
            }
            kind(start).store(0, Relaxed);
            kind(start + len - 1).store(0, Relaxed);
            (len, dirty)
        }
    }

    /// Maps room for `n` granules after `fresh`.
    #[cold]
    #[inline(never)]
    fn grow(&mut self, n: usize) -> Option<()> {
        // Large steps, so that a big program makes few system calls. They
        // cost only address space. Near a memory limit, only what is needed.
        let big = n.max((self.mapped / 8).clamp(sys::STEP, 8 * sys::STEP));
        let (start, len) = [big, n]
            .into_iter()
            .map(|n| n.next_multiple_of(sys::ALIGN))
            .find_map(|n| Some((sys::map(self.mapped, n)?, n)))?;
        if start != self.mapped {
            // Something else is in the way: go on after it.
            let (fresh, rest) = (self.fresh, self.mapped - self.fresh);
            self.give(fresh, rest, false);
            self.fresh = start;
        }
        self.mapped = start + len;
        crate::thp::grow(address(start), len << SHIFT);
        Some(())
    }

    /// Gives the memory of dirty runs of `least` or more granules back to the
    /// system, so that a language server does not keep the memory of its
    /// largest moment. The next call is after another 16 MiB, or a sixteenth
    /// of the region.
    // PERF: a check of a project makes at most 3 calls. A language server
    // makes about 2 for each edit, which costs no measurable time. With 64
    // MiB and an eighth, it held 45 MiB more.
    #[cold]
    #[inline(never)]
    fn purge(&mut self, least: usize, busy: &dyn Fn() -> bool) -> bool {
        for list in list_of(least)..LISTS {
            let mut run = self.lists[list];
            while !run.is_null() {
                // SAFETY: a run in a list is free memory. Its first bytes
                // are the links and its last 8 bytes the length: they stay.
                unsafe {
                    if (*run).dirty {
                        let ends = size_of::<Run>() + size_of::<usize>();
                        let first = run.add(1).expose_provenance();
                        for part in parts(first, ((*run).len << SHIFT) - ends) {
                            if busy() {
                                return false;
                            }
                            sys::purge(part);
                        }
                        (*run).dirty = false;
                        self.unused -= (*run).len;
                    }
                    run = (*run).next;
                }
            }
        }
        self.purge_at = self.unused + KEEP.max(self.fresh / 16);
        self.purged = Some(Instant::now());
        self.refilled = 0;
        true
    }

    /// Makes the block of `old` granules at `start` `new` granules long, if
    /// that needs no move.
    fn resize(&mut self, start: usize, old: usize, new: usize) -> bool {
        let end = start + old;
        if new <= old {
            set_kinds(start + new..end, 0);
            self.give(start + new, old - new, true);
        } else {
            let more = new - old;
            if end == self.fresh && self.mapped - end >= more {
                self.fresh += more;
            // SAFETY: a free run starts at `end`.
            } else if is_free(end) && unsafe { (*address(end).cast::<Run>()).len } >= more {
                self.cut(end, more);
            } else {
                return false;
            }
            set_kinds(end..start + new, TAIL);
        }
        self.large = self.large + new - old;
        true
    }
}

/// Runs of at least this many granules (1 MiB) go back to the system while
/// the program works.
const PURGE: usize = (1 << 20) >> SHIFT;
/// The least time between two purges when the memory was in use again.
const PAUSE: Duration = Duration::from_millis(50);

fn set_kinds(granules: std::ops::Range<usize>, value: usize) {
    for granule in granules {
        kind(granule).store(value as u8, Relaxed);
    }
}

/// The granules of the large block that starts at `start`.
fn large_len(start: usize) -> usize {
    let mut end = start + 1;
    while kind(end).load(Relaxed) as usize == TAIL {
        end += 1;
    }
    end - start
}

/// A block of at least `size` bytes. With `zero`, it reads as zeros.
#[cold]
#[inline(never)]
fn alloc_large(size: usize, align: usize, zero: bool) -> *mut u8 {
    // Room to move the start to a multiple of `align` granules.
    let shift = align.div_ceil(GRANULE) - 1;
    let n = size.div_ceil(GRANULE).max(1);
    let block = PAGES.with(|pages| {
        let (mut start, zeros) = pages.take(n + shift)?;
        if shift != 0 {
            let first = granule_of(address(start).map_addr(|a| a.next_multiple_of(align)));
            pages.give(start, first - start, !zeros);
            pages.give(first + n, start + shift - first, !zeros);
            start = first;
        }
        pages.large += n;
        pages.requests += 1;
        Some((start, zeros))
    });
    let Some((start, zeros)) = block else {
        crate::heap::out_of_memory();
    };
    kind(start).store(LARGE as u8, Relaxed);
    set_kinds(start + 1..start + n, TAIL);
    let p = address(start);
    if zero && !zeros {
        // SAFETY: the block has `n` granules, and only this call has it.
        unsafe { p.write_bytes(0, size) };
    }
    p
}

#[cold]
#[inline(never)]
fn free_large(p: *mut u8) {
    let start = granule_of(p);
    let n = large_len(start);
    set_kinds(start..start + n, 0);
    PAGES.with(|pages| {
        pages.large -= n;
        pages.give(start, n, true);
    });
}

// ── The entry points ──────────────────────────────────────────────────

/// Memory of `size` bytes at a multiple of 16.
#[inline(never)]
fn malloc(size: usize) -> *mut u8 {
    if size.wrapping_sub(1) < SMALL {
        small::alloc(bin_of(size))
    } else {
        alloc_large(size, 1, false)
    }
}

/// # Safety
///
/// `p` came from this allocator and was not freed. Nothing uses it again.
// `extern "C"`: a call cannot unwind, so its 36,000 callers have no tables for
// that (54 KB). The compiler does not find it out: `Instant::now` can panic.
#[inline(never)]
unsafe extern "C" fn free(p: *mut u8) {
    // SAFETY: as this function.
    unsafe { small::free(whole(p), kind(granule_of(p)).load(Relaxed) as usize) }
}

#[inline(never)]
fn calloc(size: usize) -> *mut u8 {
    if size > SMALL {
        return alloc_large(size, 1, true);
    }
    let p = malloc(size);
    if !p.is_null() {
        // SAFETY: `p` has `size` bytes, and only this call has it.
        unsafe { p.write_bytes(0, size) };
    }
    p
}

/// Memory of `new` bytes with the first bytes of `p`, which has `old`.
///
/// # Safety
///
/// As `free`, unless the result is null.
#[inline(never)]
unsafe fn realloc(p: *mut u8, old: usize, new: usize) -> *mut u8 {
    let start = granule_of(p);
    let bin = kind(start).load(Relaxed) as usize;
    if new <= SMALL {
        if bin == bin_of(new) {
            return whole(p);
        }
    } else if bin == LARGE {
        let (len, need) = (large_len(start), new.div_ceil(GRANULE));
        if len == need || PAGES.with(|pages| pages.resize(start, len, need)) {
            return whole(p);
        }
    }
    let to = malloc(new);
    if !to.is_null() {
        // PERF: `mremap` would move the pages of a large block. It is not
        // faster with small pages, and slower with huge pages: it splits
        // them.
        // SAFETY: both have at least the bytes that are copied, and `to` is
        // new memory. The caller gave `p` up.
        unsafe {
            to.copy_from_nonoverlapping(p, old.min(new));
            free(p);
        }
    }
    to
}

/// The bytes to ask for, so that an object of this layout is aligned: the
/// objects of a bin are at multiples of each power of 2 that divides their
/// size.
#[inline(always)]
fn padded(size: usize, align: usize) -> usize {
    if align <= 16 {
        size
    } else {
        size.next_multiple_of(align)
    }
}

// SAFETY: memory from `malloc` is not in use by any other object, has at
// least the size of the layout and its alignment (`padded`; `alloc_large`
// for more than a granule), and stays until `free`. Nothing here unwinds.
unsafe impl GlobalAlloc for Alloc {
    #[inline(always)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > GRANULE {
            return alloc_large(layout.size(), layout.align(), false);
        }
        malloc(padded(layout.size(), layout.align()))
    }

    #[inline(always)]
    unsafe fn dealloc(&self, p: *mut u8, _: Layout) {
        // SAFETY: the caller keeps the contract of `GlobalAlloc::dealloc`.
        unsafe { free(p) }
    }

    #[inline(always)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if layout.align() > GRANULE {
            return alloc_large(layout.size(), layout.align(), true);
        }
        calloc(padded(layout.size(), layout.align()))
    }

    #[inline(always)]
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        // SAFETY: the caller keeps the contract of `GlobalAlloc::realloc`,
        // so `new` with the alignment is a layout.
        unsafe {
            if layout.align() > GRANULE {
                let to = alloc_large(new, layout.align(), false);
                if !to.is_null() {
                    to.copy_from_nonoverlapping(p, layout.size().min(new));
                    free(p);
                }
                return to;
            }
            realloc(p, layout.size(), padded(new, layout.align()))
        }
    }
}

/// `Alloc` in which a drop frees nothing: the allocator of the wasm module that
/// npm/wasm ships.
///
/// Each run of `tsc` has its own instance of the module, and all its memory
/// goes away with it. So all code that only frees goes out of the module (with
/// scripts/wasm/std.patch, 8% of it). What a run must have back earlier goes
/// through `give_back` or `Frees`, and a list that grows frees its old block.
pub struct KeepAlloc;

// SAFETY: as `Alloc`. `dealloc` does not have to free.
unsafe impl GlobalAlloc for KeepAlloc {
    #[inline(always)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as this function.
        unsafe { Alloc.alloc(layout) }
    }

    #[inline(always)]
    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}

    #[inline(always)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as this function.
        unsafe { Alloc.alloc_zeroed(layout) }
    }

    #[inline(always)]
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        // SAFETY: as this function.
        unsafe { Alloc.realloc(p, layout, new) }
    }
}

/// Drops a value that owns one block of memory, and frees the block now.
///
/// A plain drop does the same, but not in the wasm module (`KeepAlloc`).
#[inline]
pub fn give_back<B: Block>(value: B) {
    if cfg!(target_family = "wasm") {
        value.free();
    } else {
        drop(value);
    }
}

/// A type for `give_back` and `Frees`.
pub trait Block {
    /// Drops the value and frees its block.
    fn free(self);
}

impl<T> Block for Vec<T> {
    #[inline]
    fn free(self) {
        let mut list = std::mem::ManuallyDrop::new(self);
        list.clear();
        let block = list.spare_capacity_mut();
        if size_of_val(block) != 0 {
            // SAFETY: this is the block of the list, and nothing uses the
            // list again.
            unsafe { free_now(block.as_mut_ptr().cast(), Layout::for_value(block)) };
        }
    }
}

impl<T> Block for Box<[T]> {
    #[inline]
    fn free(self) {
        self.into_vec().free();
    }
}

impl<T> Block for Box<T> {
    #[inline]
    fn free(self) {
        let value = Box::into_raw(self);
        // SAFETY: the box owned the value and its block, and nothing uses
        // them again.
        unsafe {
            value.drop_in_place();
            if size_of::<T>() != 0 {
                free_now(value.cast(), Layout::new::<T>());
            }
        }
    }
}

impl Block for String {
    #[inline]
    fn free(self) {
        self.into_bytes().free();
    }
}

/// Frees a block of the global allocator now, also of `KeepAlloc`.
///
/// # Safety
///
/// As `GlobalAlloc::dealloc`.
#[inline(always)]
pub(crate) unsafe fn free_now(p: *mut u8, layout: Layout) {
    if cfg!(target_family = "wasm") {
        // SAFETY: as this function. The block is from `Alloc`, which is the
        // allocator of each wasm program.
        unsafe { free(p) }
    } else {
        // SAFETY: as this function.
        unsafe { std::alloc::dealloc(p, layout) }
    }
}

/// The same allocator for the C library of a static binary. Without these
/// names, the linker adds the one of musl (8 KB) or of wasi-libc (11 KB).
/// Not in the tests: they count what they use.
#[cfg(all(
    not(test),
    any(
        target_family = "wasm",
        all(target_env = "musl", target_feature = "crt-static")
    )
))]
mod c {
    use super::{BINS, GRANULE, bin, granule_of, kind, large_len};
    use std::alloc::{GlobalAlloc, Layout};
    use std::ptr::null_mut;
    use std::sync::atomic::Ordering::Relaxed;

    #[unsafe(no_mangle)]
    extern "C" fn malloc(size: usize) -> *mut u8 {
        super::malloc(size.max(1))
    }

    #[unsafe(no_mangle)]
    extern "C" fn calloc(n: usize, size: usize) -> *mut u8 {
        n.checked_mul(size)
            .map_or(null_mut(), |size| super::calloc(size.max(1)))
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn free(p: *mut u8) {
        if !p.is_null() {
            // SAFETY: the caller has the memory from this module.
            unsafe { super::free(p) }
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn realloc(p: *mut u8, size: usize) -> *mut u8 {
        if p.is_null() {
            return malloc(size);
        }
        let start = granule_of(p);
        let index = kind(start).load(Relaxed) as usize;
        let old = if index <= BINS {
            bin(index).size as usize
        } else {
            large_len(start) * GRANULE
        };
        // SAFETY: as in `free`. The object has `old` bytes.
        unsafe { super::realloc(p, old, size.max(1)) }
    }

    #[unsafe(no_mangle)]
    extern "C" fn aligned_alloc(align: usize, size: usize) -> *mut u8 {
        // SAFETY: the size is not 0.
        Layout::from_size_align(size.max(1), align)
            .map_or(null_mut(), |layout| unsafe { super::Alloc.alloc(layout) })
    }

    // Files of musl that start a process or read the time zone use these
    // names.

    #[cfg(target_env = "musl")]
    #[unsafe(no_mangle)]
    extern "C" fn __libc_malloc(size: usize) -> *mut u8 {
        malloc(size)
    }

    #[cfg(target_env = "musl")]
    #[unsafe(no_mangle)]
    extern "C" fn __libc_calloc(n: usize, size: usize) -> *mut u8 {
        calloc(n, size)
    }

    #[cfg(target_env = "musl")]
    #[unsafe(no_mangle)]
    unsafe extern "C" fn __libc_free(p: *mut u8) {
        // SAFETY: as in `free`.
        unsafe { free(p) }
    }

    /// musl makes it from `aligned_alloc`. wasi-libc has it in the file of
    /// its `malloc`.
    #[cfg(target_family = "wasm")]
    #[unsafe(no_mangle)]
    unsafe extern "C" fn posix_memalign(to: *mut *mut u8, align: usize, size: usize) -> i32 {
        const ENOMEM: i32 = 48;
        let p = aligned_alloc(align, size);
        if p.is_null() {
            return ENOMEM;
        }
        // SAFETY: the caller gives a place for the pointer.
        unsafe { to.write(p) };
        0
    }
}

/// Call it first in `main`, before threads start. Returns false when the run
/// will have pages of 4 KiB (`thp.rs`): `launch` in `bin/tsgo.rs` then does
/// the work in a second process, so that the caller does not wait until they
/// are unmapped.
#[must_use]
pub fn start() -> bool {
    // Only glibc itself still uses its malloc. One arena is enough for it:
    // else each thread reserves 64 MiB of address space, which `ulimit -v`
    // counts.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: no other thread runs.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
    #[cfg(all(target_pointer_width = "64", not(miri)))]
    crate::sys::catch_nil_writes();
    crate::thp::start()
}

/// Gives all free memory back to the system, as far as it has whole pages.
/// For a program that has nothing to do and can wait long: a page that is
/// used again costs a page fault. It stops less than 1 ms after `busy` is
/// true, and returns false then. `busy` must not allocate. It also stops for
/// a thread that needs pages: the reader of a large message needs them
/// before it can make `busy` true.
pub fn trim(busy: &dyn Fn() -> bool) -> bool {
    #[cfg(target_pointer_width = "64")]
    if !crate::heap::trim(busy) {
        return false;
    }
    #[cfg(not(target_family = "wasm"))]
    let busy = &|| busy() || PAGES.is_wanted();
    !PURGES || small::trim(busy) && PAGES.with(|pages| pages.purge(1, busy))
}

/// Cuts a range into parts of 4 MiB, which the system takes back in much less
/// than 1 ms each.
pub(crate) fn parts(at: usize, len: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    const PART: usize = 4 << 20;
    let end = at + len;
    (at & !(PART - 1)..end)
        .step_by(PART)
        .map(move |part| part.max(at)..end.min(part + PART))
}

#[cfg(target_os = "linux")]
pub use crate::exit::{can_unmap_after_exit, orphans_are_reaped, unmap_after_exit};
#[cfg(all(target_os = "linux", target_pointer_width = "64", not(miri)))]
pub use crate::sys::can_map;

/// `thp::start` made its choice: asks for the part that is mapped already.
#[cfg(target_os = "linux")]
pub(crate) fn started() {
    PAGES.with(|pages| crate::thp::grow(address(0), pages.mapped << SHIFT));
}

/// What the program holds, for `--extendedDiagnostics`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Bytes in objects that are not free. A free object in the lists of a
    /// thread counts as used.
    pub bytes: u64,
    /// Objects that were ever asked for. Other threads count the ones since
    /// their last visit to the shared lists later. 0 without `CACHES`.
    pub requests: u64,
}

/// The state of the allocator and the object heap. Only the object heap when
/// `Alloc` is not the global allocator.
#[must_use]
pub fn stats() -> Stats {
    let mut stats = own_stats();
    // On other targets the object heap uses this allocator.
    if cfg!(target_pointer_width = "64") {
        stats.bytes += crate::heap::live_bytes() as u64;
    }
    stats
}

fn own_stats() -> Stats {
    let mut stats = small::stats();
    PAGES.with(|pages| {
        stats.bytes += (pages.large << SHIFT) as u64;
        if small::CACHES {
            stats.requests += pages.requests;
        }
    });
    stats
}

// ── Small objects ─────────────────────────────────────────────────────

/// A new span of small objects: its first byte and the byte after it.
fn new_span(index: usize) -> Option<(*mut u8, *mut u8)> {
    let n = bin(index).granules as usize;
    let start = PAGES.with(|pages| {
        let (start, _) = pages.take(n)?;
        if small::CACHES {
            pages.add_entries(start..start + n)?;
        } else {
            pages.large += n;
        }
        Some(start)
    })?;
    set_kinds(start..start + n, index);
    Some((address(start), address(start + n)))
}

// wasm has one thread. On windows-gnu, which is not shipped, std allocates
// each thread local, so an allocator cannot have one.
#[cfg(any(
    target_family = "wasm",
    all(windows, target_env = "gnu", not(target_abi = "llvm"))
))]
mod small {
    use super::{Free, KINDS, LARGE, Shared, Stats, bin, free_large, new_span, null_mut};

    /// Each thread has its own lists.
    pub const CACHES: bool = false;

    /// The free objects of each bin.
    static LISTS: Shared<[*mut Free; KINDS]> = Shared::new([null_mut(); KINDS]);

    #[inline(always)]
    pub fn alloc(index: usize) -> *mut u8 {
        LISTS.with(|lists| {
            // SAFETY: `index` is a bin. An object in a list is free memory
            // of at least 16 bytes.
            unsafe {
                let list = lists.get_unchecked_mut(index);
                if list.is_null() {
                    let Some((start, mut end)) = new_span(index) else {
                        return null_mut();
                    };
                    while end != start {
                        end = end.sub(bin(index).size as usize);
                        (*end.cast::<Free>()).next = *list;
                        *list = end.cast();
                    }
                }
                let p = *list;
                *list = (*p).next;
                p.cast()
            }
        })
    }

    /// # Safety
    ///
    /// As `super::free`. `index` is the kind of its granule.
    #[inline(always)]
    pub unsafe fn free(p: *mut u8, index: usize) {
        if index == LARGE {
            return free_large(p);
        }
        LISTS.with(|lists| {
            // SAFETY: `index` is a bin, and the caller gave the object up.
            unsafe {
                let list = lists.get_unchecked_mut(index);
                let p = p.cast::<Free>();
                (*p).next = *list;
                *list = p;
            }
        });
    }

    /// `new_span` counts the spans, and nothing counts the requests: that
    /// would make each call longer.
    pub fn stats() -> Stats {
        Stats::default()
    }

    /// A thread that ends has nothing to give back.
    #[cfg(not(target_family = "wasm"))]
    pub fn flush() {}

    /// The free objects are in no order here.
    pub fn trim(_: &dyn Fn() -> bool) -> bool {
        true
    }
}

#[cfg(not(any(
    target_family = "wasm",
    all(windows, target_env = "gnu", not(target_abi = "llvm"))
)))]
mod small {
    use super::{
        BATCH, BINS, Entry, Free, GRANULE, KINDS, LARGE, PAGES, PART, Relaxed, SHIFT, Shared,
        Stats, TABLE, address, bin, free_large, kind, new_span, sys,
    };
    use std::cell::Cell;
    use std::ptr::null_mut;

    /// Each thread has its own lists.
    pub const CACHES: bool = true;

    /// The free objects of one thread.
    ///
    /// A thread takes from and adds to `list`. When it is empty or full, it
    /// changes places with `spare`, which is empty or full. So a thread that
    /// allocates and frees around a border does not visit the shared lists
    /// each time, and no list is walked to cut it.
    struct Cache {
        list: [Cell<*mut Free>; KINDS],
        spare: [Cell<*mut Free>; KINDS],
        /// Low half: the objects that `list` still has room for. It starts
        /// at 0, also for `LARGE`, so the first `free` goes to `free_slow`.
        /// High half: the calls of `alloc` that no `Central` counted yet.
        count: [Cell<u64>; KINDS],
        /// The system calls `flush` when this thread ends.
        known: Cell<bool>,
    }

    /// One call of `alloc`: one more object asked for, room for one more.
    const ONE: u64 = (1 << 32) + 1;

    thread_local! {
        static CACHE: Cache = const {
            Cache {
                list: [const { Cell::new(null_mut()) }; KINDS],
                spare: [const { Cell::new(null_mut()) }; KINDS],
                count: [const { Cell::new(0) }; KINDS],
                known: Cell::new(false),
            }
        };
    }

    /// The entry of `index` in an array of `Cache`.
    #[inline(always)]
    fn at<T>(array: &[Cell<T>; KINDS], index: usize) -> &Cell<T> {
        debug_assert!(index < KINDS);
        // SAFETY: a bin or a value of `KIND`.
        unsafe { array.get_unchecked(index) }
    }

    /// The free objects of one bin that no thread has.
    #[repr(align(64))]
    struct Central(Shared<Stock>);

    struct Stock {
        /// The first granule with free objects, as in `Entry::next`.
        first: u32,
        /// The part of the newest span that no thread got yet.
        fresh: *mut u8,
        end: *mut u8,
        /// Objects that are in use or in a list of a thread.
        out: usize,
        requests: u64,
    }

    const END: u32 = u32::MAX;

    static CENTRAL: [Central; BINS + 1] = [const {
        Central(Shared::new(Stock {
            first: END,
            fresh: null_mut(),
            end: null_mut(),
            out: 0,
            requests: 0,
        }))
    }; BINS + 1];

    fn central(index: usize) -> &'static Shared<Stock> {
        debug_assert!((1..=BINS).contains(&index));
        // SAFETY: as in `bin`.
        unsafe { &CENTRAL.get_unchecked(index).0 }
    }

    #[inline(always)]
    pub fn alloc(index: usize) -> *mut u8 {
        CACHE.with(|cache| {
            let list = at(&cache.list, index);
            let p = list.get();
            if p.is_null() {
                return alloc_slow(index);
            }
            // SAFETY: an object in a list is free memory of this thread.
            list.set(unsafe { (*p).next });
            let count = at(&cache.count, index);
            count.set(count.get().wrapping_add(ONE));
            p.cast()
        })
    }

    /// # Safety
    ///
    /// As `super::free`. `index` is the kind of its granule.
    #[inline(always)]
    pub unsafe fn free(p: *mut u8, index: usize) {
        CACHE.with(|cache| {
            let count = at(&cache.count, index);
            if count.get() as u32 == 0 {
                // SAFETY: as this function.
                return unsafe { free_slow(p, index) };
            }
            count.set(count.get() - 1);
            let p = p.cast::<Free>();
            // SAFETY: the caller gave the object up.
            unsafe { (*p).next = at(&cache.list, index).replace(p) };
        });
    }

    /// `alloc` with an empty `list`.
    #[cold]
    #[inline(never)]
    fn alloc_slow(index: usize) -> *mut u8 {
        CACHE.with(|cache| {
            let batch = bin(index).batch as usize;
            let count = at(&cache.count, index);
            let mut used = count.get() >> 32;
            let mut list = at(&cache.spare, index).replace(null_mut());
            let mut len = batch;
            if list.is_null() {
                know(cache);
                let mut found = [null_mut::<Free>(); BATCH];
                len = central(index).with(|stock| {
                    stock.requests += std::mem::take(&mut used);
                    stock.take(index, &mut found)
                });
                if len == 0 {
                    crate::heap::out_of_memory();
                }
                // Not with the lock: a write to an object can be a page
                // fault.
                for &p in found[..len].iter().rev() {
                    // SAFETY: `take` gave the object to this thread.
                    unsafe { (*p).next = list };
                    list = p;
                }
            }
            // SAFETY: as in `alloc`.
            at(&cache.list, index).set(unsafe { (*list).next });
            count.set((used << 32) + (batch - len) as u64 + ONE);
            list.cast()
        })
    }

    /// `free` of a large block, or with a full `list`, or the first one of a
    /// thread.
    // `extern "C"`: as `super::free`, which then needs no stack.
    #[cold]
    #[inline(never)]
    unsafe extern "C" fn free_slow(p: *mut u8, index: usize) {
        if index == LARGE {
            return free_large(p);
        }
        CACHE.with(|cache| {
            let count = at(&cache.count, index);
            let mut used = count.get() >> 32;
            let list = at(&cache.list, index).replace(p.cast());
            // SAFETY: the caller gave the object up.
            unsafe { (*p.cast::<Free>()).next = null_mut() };
            if list.is_null() {
                know(cache);
            } else {
                let full = at(&cache.spare, index).replace(list);
                if !full.is_null() {
                    central(index).with(|stock| {
                        stock.requests += std::mem::take(&mut used);
                        stock.put(full);
                    });
                }
            }
            count.set((used << 32) + u64::from(bin(index).batch) - 1);
        });
    }

    /// The entry of a granule of a span.
    fn entry(granule: usize) -> *mut Entry {
        // SAFETY: `new_span` made it.
        unsafe {
            let part = TABLE.get_unchecked(granule / PART).load(Relaxed);
            part.add(granule % PART)
        }
    }

    impl Stock {
        /// Puts free objects for a thread in `found`: what the first
        /// granules have, or a new part of a span. Returns their number, 0
        /// when there is no memory.
        fn take(&mut self, index: usize, found: &mut [*mut Free; BATCH]) -> usize {
            let bin = bin(index);
            let batch = bin.batch as usize;
            let mut len = 0;
            while len < batch && self.first != END {
                let granule = self.first as usize - 1;
                // SAFETY: the lock of the bin of this granule is held.
                let entry = unsafe { &mut *entry(granule) };
                for (i, bits) in entry.bits.iter_mut().enumerate() {
                    while *bits != 0 && len < batch {
                        let at = i * 1024 + bits.trailing_zeros() as usize * 16;
                        found[len] = address(granule).wrapping_add(at).cast();
                        len += 1;
                        *bits &= *bits - 1;
                    }
                }
                if entry.bits.iter().all(|&bits| bits == 0) {
                    self.first = std::mem::take(&mut entry.next);
                }
            }
            if len == 0 {
                if self.fresh == self.end {
                    let Some(span) = new_span(index) else {
                        return 0;
                    };
                    (self.fresh, self.end) = span;
                }
                while len < batch {
                    found[len] = self.fresh.cast();
                    len += 1;
                    // SAFETY: a span holds full lists a whole number of
                    // times, so this is not after its end.
                    self.fresh = unsafe { self.fresh.add(bin.size as usize) };
                }
            }
            self.out += len;
            len
        }

        /// Takes a list back.
        fn put(&mut self, mut list: *mut Free) {
            while !list.is_null() {
                let at = list.expose_provenance() - sys::base();
                let granule = at >> SHIFT;
                // SAFETY: as in `take`.
                let entry = unsafe { &mut *entry(granule) };
                entry.bits[at % GRANULE / 1024] |= 1 << (at / 16 % 64);
                if entry.next == 0 {
                    entry.next = self.first;
                    self.first = granule as u32 + 1;
                }
                self.out -= 1;
                // SAFETY: the thread gave its free objects up.
                list = unsafe { (*list).next };
            }
        }
    }

    /// `trim` leaves shorter parts of a span: a system call for each would
    /// take longer than it is worth.
    const TRIM: usize = 16 << 10;

    /// Gives whole free pages in all spans back to the system. Their objects
    /// stay in the table.
    pub fn trim(busy: &dyn Fn() -> bool) -> bool {
        flush();
        let end = PAGES.with(|pages| pages.fresh);
        // The end of the last span, and the granule to look at.
        let (mut last, mut at) = (0, 0);
        while at < end {
            let index = kind(at).load(Relaxed) as usize;
            if !(1..=BINS).contains(&index) {
                at += 1;
                continue;
            }
            if busy() {
                return false;
            }
            central(index).with(|_| {
                // Another thread can have made the span after the look at its
                // first granules.
                while at > last && kind(at - 1).load(Relaxed) as usize == index {
                    at -= 1;
                }
                trim_span(index, at);
            });
            at += bin(index).granules as usize;
            last = at;
        }
        true
    }

    /// `trim` for the span that starts at the granule `start`. The caller has
    /// the lock of its bin.
    fn trim_span(index: usize, start: usize) {
        let size = bin(index).size as usize;
        let len = bin(index).granules as usize * GRANULE;
        let mut free = 0;
        for at in (0..=len).step_by(size) {
            // SAFETY: as in `take`.
            let is_free = at < len
                && unsafe {
                    let bits = (*entry(start + at / GRANULE)).bits[at % GRANULE / 1024];
                    bits >> (at / 16 % 64) & 1 != 0
                };
            if is_free {
                continue;
            }
            // The objects from `free` to `at` are free.
            if at - free >= TRIM {
                let first = address(start).expose_provenance();
                // SAFETY: no thread gets one of them without the lock.
                unsafe { sys::purge(first + free..first + at) };
            }
            free = at + size;
            if free + TRIM > len {
                break;
            }
        }
    }

    /// Asks the system to call `flush` when this thread ends.
    #[inline]
    fn know(cache: &Cache) {
        if !cache.known.replace(true) {
            sys::at_thread_end();
        }
    }

    /// Gives all free objects of this thread to the others. A destructor
    /// that runs after it can still allocate: `know` then asks for another
    /// call.
    pub fn flush() {
        CACHE.with(|cache| {
            for (index, central) in CENTRAL.iter().enumerate().skip(1) {
                let list = at(&cache.list, index).replace(null_mut());
                let full = at(&cache.spare, index).replace(null_mut());
                let used = at(&cache.count, index).replace(0) >> 32;
                if list.is_null() && full.is_null() && used == 0 {
                    continue;
                }
                central.0.with(|stock| {
                    stock.requests += used;
                    stock.put(full);
                    stock.put(list);
                });
            }
            cache.known.set(false);
        });
    }

    pub fn stats() -> Stats {
        let mut stats = Stats::default();
        for (index, central) in CENTRAL.iter().enumerate().skip(1) {
            central.0.with(|stock| {
                stats.bytes += (stock.out * bin(index).size as usize) as u64;
                stats.requests += stock.requests;
            });
            stats.requests += CACHE.with(|cache| at(&cache.count, index).get() >> 32);
        }
        stats
    }
}

// ── A value that one thread at a time uses ────────────────────────────

/// A lock that never allocates, for a value that is used for a very short
/// time. std's `Mutex` allocates on macOS.
pub(crate) struct Shared<T> {
    /// 0: free, 1: in use, 2: in use and another thread waits.
    #[cfg(not(target_family = "wasm"))]
    busy: std::sync::atomic::AtomicU8,
    value: UnsafeCell<T>,
}

// SAFETY: `with` gives the value to one thread at a time. The pointers in
// the values are to memory that belongs to the lists, not to a thread.
unsafe impl<T> Sync for Shared<T> {}

impl<T> Shared<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            #[cfg(not(target_family = "wasm"))]
            busy: std::sync::atomic::AtomicU8::new(0),
            value: UnsafeCell::new(value),
        }
    }

    /// Runs `f` with the value. `f` must not panic, and must not use the
    /// same `Shared` again. It does not run when `wait` returns false.
    #[inline(always)]
    pub(crate) fn with<R: Default>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        #[cfg(not(target_family = "wasm"))]
        if self.busy.swap(1, std::sync::atomic::Ordering::Acquire) != 0
            && !self.wait()
            && cfg!(windows)
        {
            return R::default();
        }
        // SAFETY: only the thread that set `busy` is here. wasm has one
        // thread. `f` does not come back here.
        let result = f(unsafe { &mut *self.value.get() });
        #[cfg(not(target_family = "wasm"))]
        self.busy.store(0, std::sync::atomic::Ordering::Release);
        result
    }

    /// Whether another thread waits for the value.
    #[cfg(not(target_family = "wasm"))]
    fn is_wanted(&self) -> bool {
        self.busy.load(Relaxed) == 2
    }

    /// Waits until this thread has the value. Returns false on Windows when
    /// the process ends: the system stopped the other threads, one of them
    /// has the value, and a destructor on the last thread frees memory. That
    /// memory then stays.
    #[cfg(not(target_family = "wasm"))]
    #[cold]
    #[inline(never)]
    fn wait(&self) -> bool {
        let mut spins = 0;
        while self.busy.load(Relaxed) != 0
            || self.busy.swap(1, std::sync::atomic::Ordering::Acquire) != 0
        {
            let _ = self.busy.compare_exchange(1, 2, Relaxed, Relaxed);
            // The other thread can have lost its core.
            if spins < 100 {
                spins += 1;
                std::hint::spin_loop();
            } else {
                #[cfg(windows)]
                if crate::sys::is_ending() {
                    return false;
                }
                std::thread::yield_now();
            }
        }
        true
    }
}

// ── The system ────────────────────────────────────────────────────────

#[cfg(all(target_pointer_width = "64", not(miri)))]
mod sys {
    use super::{GRANULES, SHIFT, small};

    /// The region starts after the object heap (`heap.rs` tells what else
    /// has addresses). macOS on arm64 keeps 64 to 448 GiB for the GPU.
    #[inline(always)]
    pub const fn base() -> usize {
        if cfg!(target_vendor = "apple") {
            1 << 40
        } else if cfg!(windows) {
            32 << 40
        } else {
            64 << 30
        }
    }

    /// The region grows by a multiple of 2 MiB, the size of a huge page.
    pub const ALIGN: usize = (2 << 20) >> SHIFT;
    /// It grows by at least 32 MiB. Windows counts this as memory in use.
    pub const STEP: usize = (if cfg!(windows) { 4 << 20 } else { 32 << 20 }) >> SHIFT;

    /// Maps `n` granules of zeros at `first`, or after it when something else
    /// is there. Returns the first one. `None` when there is no memory.
    pub fn map(first: usize, n: usize) -> Option<usize> {
        const END: usize = base() + (GRANULES << SHIFT);
        let at = base() + (first << SHIFT);
        let at = crate::sys::map(at, n << SHIFT, STEP << SHIFT, END)?;
        Some((at - base()) >> SHIFT)
    }

    /// Gives the memory of a range back. The range stays mapped.
    ///
    /// # Safety
    ///
    /// The range is mapped, and nothing needs what is in it.
    pub unsafe fn purge(range: std::ops::Range<usize>) {
        // SAFETY: as this function.
        unsafe { crate::sys::purge(range.start, range.len()) };
    }

    /// Makes the system call `small::flush` at the end of this thread. The
    /// destructors that std adds later run before it.
    #[cfg(target_vendor = "apple")]
    pub fn at_thread_end() {
        unsafe extern "C" {
            fn _tlv_atexit(end: extern "C" fn(*mut u8), arg: *mut u8);
        }
        extern "C" fn end(_: *mut u8) {
            small::flush();
        }
        // SAFETY: as std's destructors of thread locals. A pthread key is
        // too late: the system can free the thread locals before it.
        unsafe { _tlv_atexit(end, std::ptr::null_mut()) };
    }

    /// Makes the system call `small::flush` at the end of this thread.
    #[cfg(all(unix, not(target_vendor = "apple")))]
    pub fn at_thread_end() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        /// The key, plus 1.
        static KEY: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn end(_: *mut libc::c_void) {
            small::flush();
        }
        let mut key = KEY.load(Ordering::Relaxed);
        // SAFETY: plain calls of the C library, which does not allocate with
        // this allocator. A value that is not null makes it call `end`.
        unsafe {
            if key == 0 {
                let mut new = 0;
                if libc::pthread_key_create(&raw mut new, Some(end)) != 0 {
                    return;
                }
                key = new as usize + 1;
                if let Err(first) =
                    KEY.compare_exchange(0, key, Ordering::Relaxed, Ordering::Relaxed)
                {
                    libc::pthread_key_delete(new);
                    key = first;
                }
            }
            let value = std::ptr::without_provenance(1);
            libc::pthread_setspecific((key - 1) as libc::pthread_key_t, value);
        }
    }

    #[cfg(windows)]
    #[allow(dead_code)] // Only `Cache` needs it.
    pub fn at_thread_end() {
        /// The loader calls this list of functions when a thread ends. std's
        /// destructors of thread locals are in `.CRT$XLB`, so they run before.
        #[used]
        #[unsafe(link_section = ".CRT$XLC")]
        static END: extern "system" fn(*mut u8, u32, *mut u8) = end;

        extern "system" fn end(_: *mut u8, reason: u32, _: *mut u8) {
            // Not at the end of the process: a thread that the system stopped
            // can still have a lock.
            const DLL_THREAD_DETACH: u32 = 3;
            if reason == DLL_THREAD_DETACH {
                small::flush();
            }
        }
        std::hint::black_box(&END);
    }
}

#[cfg(all(target_family = "wasm", not(miri)))]
mod sys {
    use super::SHIFT;

    #[inline(always)]
    pub const fn base() -> usize {
        0
    }

    /// A page of wasm is 64 KiB.
    pub const ALIGN: usize = (64 << 10) >> SHIFT;
    pub const STEP: usize = (1 << 20) >> SHIFT;

    pub fn map(_: usize, n: usize) -> Option<usize> {
        let old = core::arch::wasm32::memory_grow(0, n / ALIGN);
        (old != usize::MAX).then_some(old * ALIGN)
    }

    pub unsafe fn purge(_: std::ops::Range<usize>) {}
}

/// Miri: one block of the system allocator.
#[cfg(miri)]
mod sys {
    use super::{GRANULES, SHIFT, small};
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static BASE: AtomicUsize = AtomicUsize::new(0);

    #[inline(always)]
    pub fn base() -> usize {
        BASE.load(Ordering::Relaxed)
    }

    pub const ALIGN: usize = 16;
    pub const STEP: usize = 64;

    pub fn map(first: usize, n: usize) -> Option<usize> {
        if base() == 0 {
            let layout = Layout::from_size_align(GRANULES << SHIFT, 2 << 20).ok()?;
            // SAFETY: the size is not 0. The lock of `PAGES` is held.
            let p = unsafe { System.alloc_zeroed(layout) };
            BASE.store(p.expose_provenance(), Ordering::Relaxed);
        }
        (first + n <= GRANULES).then_some(first)
    }

    pub unsafe fn purge(range: std::ops::Range<usize>) {
        let p = std::ptr::with_exposed_provenance_mut::<u8>(range.start);
        // SAFETY: the caller does not need what is in the range.
        unsafe { p.write_bytes(0xAA, range.len()) };
    }

    pub fn at_thread_end() {
        struct End;
        impl Drop for End {
            fn drop(&mut self) {
                small::flush();
            }
        }
        thread_local!(static END: End = const { End });
        let _ = END.try_with(|_| ());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Runs one test at a time: they all use the same allocator.
    static ONE_TEST: Mutex<()> = Mutex::new(());

    #[test]
    fn bins() {
        for size in 1..=SMALL {
            let index = bin_of(size);
            let Bin {
                size: object,
                batch,
                granules,
            } = bin(index);
            assert!(size <= object as usize && object % 16 == 0, "{size}");
            assert!(index == 1 || size > bin(index - 1).size as usize, "{size}");
            let list = batch as usize * object as usize;
            assert!((granules as usize * GRANULE).is_multiple_of(list), "{size}");
        }
        assert_eq!(bin_of(SMALL), BINS);
    }

    /// A small random number generator (xorshift).
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as usize % n
        }

        /// Mostly small, sometimes large.
        fn size(&mut self) -> usize {
            let most = if self.below(8) == 0 { 19 } else { 9 };
            let bits = self.below(most);
            1 + self.below(1 << bits)
        }
    }

    /// A block whose bytes are all `seed`.
    struct Block {
        p: *mut u8,
        layout: Layout,
        seed: u8,
    }

    // SAFETY: the memory has one owner, this value.
    unsafe impl Send for Block {}

    impl Block {
        fn new(size: usize, align: usize, random: &mut Random) -> Self {
            let layout = Layout::from_size_align(size, align).unwrap();
            let seed = random.below(256) as u8;
            // SAFETY: the size is not 0.
            let p = unsafe {
                if seed.is_multiple_of(4) {
                    Alloc.alloc_zeroed(layout)
                } else {
                    Alloc.alloc(layout)
                }
            };
            let block = Self { p, layout, seed };
            block.check_place();
            if seed.is_multiple_of(4) {
                block.check(size, 0);
            }
            block.fill();
            block
        }

        fn check_place(&self) {
            assert!(!self.p.is_null() && self.p.addr().is_multiple_of(self.layout.align()));
        }

        fn fill(&self) {
            // SAFETY: the block has this many bytes.
            unsafe { self.p.write_bytes(self.seed, self.layout.size()) };
        }

        /// The first `len` bytes are all `byte`: the first one is, and each
        /// is as the one before it. `==` is also fast in Miri.
        fn check(&self, len: usize, byte: u8) {
            // SAFETY: the block has them, and they were written.
            let bytes = unsafe { std::slice::from_raw_parts(self.p, len) };
            assert!(bytes[0] == byte && bytes[1..] == bytes[..len - 1]);
        }

        fn realloc(&mut self, size: usize) {
            let old = self.layout.size();
            // SAFETY: the block came from `Alloc` with this layout.
            self.p = unsafe { Alloc.realloc(self.p, self.layout, size) };
            self.layout = Layout::from_size_align(size, self.layout.align()).unwrap();
            self.check_place();
            self.check(old.min(size), self.seed);
            self.fill();
        }
    }

    impl Drop for Block {
        fn drop(&mut self) {
            self.check(self.layout.size(), self.seed);
            // SAFETY: as in `realloc`. The block ends here.
            unsafe { Alloc.dealloc(self.p, self.layout) };
        }
    }

    /// Threads that start and end, allocate, resize, and free blocks of each
    /// other, and `trim`. At the end, all memory is free again.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn threads() {
        const THREADS: usize = 8;
        const STEPS: usize = if cfg!(miri) { 300 } else { 50_000 };
        let _one = ONE_TEST.lock();
        let before = own_stats();
        let shared: [Mutex<Vec<Block>>; 4] = Default::default();
        let work = |seed: usize| {
            let mut random = Random(seed as u64 * 0x9E37_79B9);
            let mut own = Vec::new();
            for step in 1..=STEPS {
                if step % (STEPS / 3) == 0 {
                    trim(&|| false);
                }
                match random.below(8) {
                    0..=3 => {
                        let most = if random.below(50) == 0 { 17 } else { 5 };
                        let align = 1 << random.below(most);
                        own.push(Block::new(random.size(), align, &mut random));
                    }
                    4 | 5 if !own.is_empty() => {
                        own.swap_remove(random.below(own.len()));
                    }
                    6 if !own.is_empty() => {
                        let i = random.below(own.len());
                        let size = random.size();
                        own[i].realloc(size);
                    }
                    _ => {
                        let mut list = shared[random.below(4)].lock().unwrap();
                        std::mem::swap(&mut *list, &mut own);
                        list.truncate(1000);
                    }
                }
            }
        };
        let work = &work;
        for round in 0..if cfg!(miri) { 2 } else { 4 } {
            std::thread::scope(|scope| {
                let threads: Vec<_> = (1..=THREADS)
                    .map(|thread| scope.spawn(move || work(round * THREADS + thread)))
                    .collect();
                // `scope` alone does not wait until they gave their free
                // objects back.
                for thread in threads {
                    thread.join().unwrap();
                }
            });
        }
        drop(shared);
        small::flush();
        let after = own_stats();
        if small::CACHES {
            assert_eq!(after.bytes, before.bytes);
            assert!(after.requests > before.requests);
        }
    }

    /// Memory of large blocks is used again, also in other sizes: the free
    /// neighbors of a free block join it.
    #[test]
    fn large() {
        let _one = ONE_TEST.lock();
        let mut random = Random(7);
        let before = PAGES.with(|pages| pages.large);
        let mut round = || {
            let mut blocks = Vec::new();
            for _ in 0..if cfg!(miri) { 50 } else { 2000 } {
                let size = SMALL + 1 + random.below(20 * GRANULE);
                blocks.push(Block::new(size, 8, &mut random));
                if blocks.len() > 8 {
                    blocks.swap_remove(random.below(8));
                }
            }
            drop(blocks);
            PAGES.with(|pages| (pages.fresh, pages.large))
        };
        let (first, _) = round();
        for _ in 0..5 {
            let (fresh, large) = round();
            assert_eq!(large, before);
            assert!(fresh <= first + 16 * 21, "{fresh} {first}");
        }
    }

    /// A very large block keeps its bytes when it moves, and the memory of
    /// free ones goes back to the system.
    #[test]
    #[cfg_attr(miri, ignore = "the region is too small")]
    fn very_large() {
        const MIB: usize = 1 << 20;
        let _one = ONE_TEST.lock();
        let mut random = Random(3);
        let mut blocks: Vec<_> = (1..=8)
            .map(|i| Block::new(i * 5 * MIB + i, 1 << (2 * i), &mut random))
            .collect();
        for block in &mut blocks {
            block.realloc(block.layout.size() * 2);
        }
        std::thread::sleep(PAUSE);
        drop(blocks);
        // They had 360 MiB. Short runs stay, and `purge` waits for `KEEP`.
        let (unused, fresh) = PAGES.with(|pages| (pages.unused, pages.fresh));
        assert!(!PURGES || unused < 2 * KEEP.max(fresh / 16), "{unused}");
        Block::new(100 * MIB, 8, &mut Random(1));
    }

    /// Something else is where the region grows to. The region goes on after
    /// it and does not change it.
    #[test]
    #[cfg(not(any(miri, target_family = "wasm")))]
    fn the_region_goes_on_after_other_memory() {
        let _one = ONE_TEST.lock();
        let other = PAGES.with(|pages| pages.mapped) + sys::STEP + 5 * sys::ALIGN;
        assert_eq!(sys::map(other, sys::ALIGN), Some(other));
        let other = address(other);
        // SAFETY: the memory was mapped just now.
        unsafe { other.write(7) };
        // More than the other tests gave back, so the region has to grow.
        let layout = Layout::from_size_align(1 << 30, 8).unwrap();
        // SAFETY: the size is not zero.
        let block = unsafe { Alloc.alloc(layout) };
        assert!(block > other);
        // SAFETY: from `alloc` with this layout.
        unsafe { Alloc.dealloc(block, layout) };
        // SAFETY: as above.
        assert_eq!(unsafe { other.read() }, 7);
    }
}
