//! The object heap: one region of addresses with a fixed start. It holds the
//! AST nodes, symbols, types, signatures, lists and names of the process.
//!
//! A handle is a `u32`: the distance from `BASE` in units of 8 bytes. `BASE`
//! is a constant, so a field read of a handle is one machine instruction on
//! x86-64 (`mov eax, [h*8 + BASE + offset]`): no registry, no chunk table and
//! no bounds check. Handles are half the size of a pointer. On wasm32 a
//! handle is the address less 8, and a field read is one `i32.load`.
//!
//! Why the field functions are safe to call with any handle:
//! - every chunk that a `Bump` ever gave out is mapped readable and writable,
//!   and so are the 64 KiB after it (`TAIL`), so `BASE + h * 8 + offset` is
//!   mapped memory for each handle that comes from a `Bump`. A list element
//!   is inside its list. A stale list handle can give a wrong length, but
//!   nothing is mapped after the used part of the region up to 16 GiB after
//!   its end (`GUARD`), so the process stops. macOS maps the whole region at
//!   the start, so there it stops at the end of the region;
//! - handle 0 is a part of the region of its own (`NIL_BYTES`), which can only
//!   be read. A write through it stops the process with the text of Go's nil
//!   dereference (`check_nil_write`). wasm32 has no such memory: there the
//!   write changes what all later reads of nil give, and the run ends with an
//!   error (`nil_is_zero`). Debug builds test each write;
//! - memory of the region is never unmapped. A freed chunk (`Bump::drop`)
//!   reads as zeros and is then used again. A debug build fills it with
//!   `FREED`, and `Node::kind` stops there;
//! - no thread writes a field while another one reads or writes it, but for
//!   the fields that say so. That is the next rule.
//!
//! Who can write a field, and when: an object is complete before another
//! thread can find it (a slot, a table or the end of a parse or a bind makes it
//! public). After that only these change, with atomic operations:
//! - a slot (a field in brackets in `heap_struct!`, `fact.rs`);
//! - a word of bits (`bits`, `heap_bits!`, `raw::or32`);
//! - a field with the word `shared` or `max`.
//!
//! Every other field is a plain number, so LLVM can keep it in a register,
//! read it once for two uses and move the read out of a loop. A write that
//! breaks the rule is a data race: undefined behavior, and the compiler does
//! not find it. These do:
//! - a debug build of a store stops at a plain write to a public object, also
//!   with one thread (`writers.rs`);
//! - the thread sanitizer (`-Zsanitizer=thread -Zbuild-std`) reports each two
//!   accesses that have no order. It counts a compare-and-swap that fails as a
//!   write, which it is not.
//!
//! What the compiler does not check, also in code without `unsafe`. Who breaks
//! one of these rules has a wrong handle: a read gives the data of another
//! object, and a write changes it. When that is the text of a `&str` or an
//! element of a slice, it is undefined behavior.
//! - An owner lives longer than the handles of its objects: `Bump` and `Pages`
//!   free them on drop, and `Bump::rewind` and `clear` before.
//! - A number that becomes a handle was one of that type: `of`, `from_bits`,
//!   `FactIn::at` and `untyped`.
//! - A place is in the object: `raw`, `Scalar::load` and `store`,
//!   `lazy::load` and `store`, `Ids::give`. Of `Slots::get` and
//!   `NameMap::entry_at` debug builds check it.
//! - A map gets the `Bump` that made it: `NameMap::set`, `add`, `fill` and
//!   `clear`, `IndexTable::set`. Its blocks end with the `Bump` that gives
//!   them.
//! - `NameMap::column` is read before the map gets a new name or a `clear`:
//!   another map can have the memory after that.
//! - A `NameMap` or a `Grow` that other threads read does not change.
//! - The objects of `Ids::free` are gone: else two objects have one id.
//!
//! Handle 0 is Go `nil`. It reads as zeros: all flags 0, all handles nil.
//! `EMPTY` is the empty list and the empty string that is not nil.

// PERF: a field access is one instruction, so it is always inlined. A handle
// has 32 bits by design (`region::PAGES`).
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::reuse::{self, Reuse};
#[cfg(target_pointer_width = "64")]
use crate::{alloc::Shared, atom::KNOWN_DATA};
use std::cell::Cell;
#[cfg(target_pointer_width = "64")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

/// Each object starts at a multiple of this many bytes.
pub const ALIGN: usize = 8;
/// log2 of the bytes of one handle unit: `ALIGN`, so that 32 bits reach 32
/// GiB. On a 32-bit target a handle counts bytes.
#[cfg(target_pointer_width = "64")]
const UNIT_SHIFT: u32 = 3;
#[cfg(not(target_pointer_width = "64"))]
const UNIT_SHIFT: u32 = 0;
/// The smallest chunk that a `Bump` takes from the region.
// A small file takes two chunks: one for its nodes and one for its symbols.
// With 4 KiB on wasm, 24,000 files of one line take twice the memory.
const PAGE: usize = if cfg!(target_pointer_width = "64") {
    4096
} else {
    1024
};
pub(crate) const PAGE_UNITS: u32 = units(PAGE);
/// The largest chunk that a `Bump` takes when it does not need more: 128 KiB.
const MAX_CHUNK_PAGES: u32 = (128 << 10) / PAGE as u32;
/// The pages that a thread takes from the region in one step: 2 MiB, the
/// part of the memory that one page table (or one huge page) maps.
// PERF: threads that touch new pages of one page table wait for its lock.
// With the chunks of all threads side by side, this wait and the next note
// (`FILL`) were a third of the CPU time of a Sentry check with 16 threads.
#[cfg(all(target_pointer_width = "64", not(miri)))]
const RUN: u32 = (2 << 20) / PAGE as u32;
#[cfg(miri)]
const RUN: u32 = FILL;
/// The pages that a thread asks the system for in one step.
// PERF: one system call for 16 pages costs less than 16 page faults. A page
// that is read before it is written costs two faults, and the second one
// interrupts all other threads. With 64 pages, the zeros of the last ones
// have left the L2 cache before they are used: a parse with 16 threads took
// 1% to 5% more cycles.
#[cfg(target_pointer_width = "64")]
const FILL: u32 = 16;
/// The bytes of the nil object: a page of any system. Linux on arm64 can
/// have pages of 64 KiB.
#[cfg(target_pointer_width = "64")]
const NIL_BYTES: usize = 64 << 10;
/// The first page after the nil object that the region uses.
// PERF: a huge page has one access for all its pages, so the nil object is
// not in the first one.
#[cfg(target_pointer_width = "64")]
const FIRST: u32 = RUN;
/// Go `nil`.
pub const NIL: u32 = 0;
/// An empty list or string that is not nil: its length word is 0.
pub const EMPTY: u32 = units(ALIGN);

/// The handle units of an object of `bytes` bytes.
#[inline(always)]
#[must_use]
pub const fn units(bytes: usize) -> u32 {
    all_units(bytes) as u32
}

/// `units` of a size that can be too large for a handle. The last 7 numbers of
/// `usize` give 0.
#[inline(always)]
const fn all_units(bytes: usize) -> usize {
    bytes.next_multiple_of(ALIGN) >> UNIT_SHIFT
}

/// Stops for a number of elements of `size` bytes that is too large for one
/// object, as a difference below zero.
#[inline(always)]
pub(crate) fn check_len(n: usize, size: usize) {
    let most = (isize::MAX as usize / (2 * size)).min(i32::MAX as usize);
    assert!(n <= most, "too many elements");
}

/// The handle of the 8-byte word that is `bytes` bytes after `h`.
#[inline(always)]
#[must_use]
pub const fn after(h: u32, bytes: usize) -> u32 {
    h + (bytes >> UNIT_SHIFT) as u32
}

/// The address of a handle.
#[inline(always)]
fn address(h: u32) -> usize {
    region::base() + ((h as usize) << UNIT_SHIFT)
}

/// True while nil and `EMPTY` read as zeros. On wasm they are at the far end
/// of the stack: a stack that is full to its last KB writes over them, and
/// the run goes on with garbage in nil.
#[cfg(target_family = "wasm")]
#[must_use]
pub fn nil_is_zero() -> bool {
    (0..1024).step_by(4).all(|at| raw::load32(NIL, at) == 0)
}

/// The handle of an address.
#[cfg(not(target_pointer_width = "64"))]
#[inline(always)]
pub(crate) fn handle<T>(at: *const T) -> u32 {
    (at.expose_provenance() - region::base()) as u32
}

#[cfg(all(target_pointer_width = "64", not(miri)))]
pub(crate) mod region {
    use crate::sys;
    use std::ops::Range;

    /// The bytes that a `u32` handle can reach.
    pub const SIZE: usize = 1 << (32 + super::UNIT_SHIFT);
    /// Nothing is mapped here after the region: a list of 2^32 elements of 4
    /// bytes that starts at the last handle ends in it.
    const GUARD: usize = 16 << 30;

    /// Linux: 1.5 GiB. The static, non-PIE tsc is below it, and its `brk`
    /// heap starts at most 1 GiB after it (32 MiB before Linux 6.9). A signed
    /// 32-bit displacement holds it, so it costs no instruction on x86-64.
    /// The start must be free: `rr` has a page at 1.75 GiB, and valgrind has
    /// its code at 1.375 GiB.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const BASE: usize = 3 << 29;
    /// Windows and macOS: 16 TiB and 16 GiB. High-entropy ASLR of Windows puts
    /// stacks, heaps and mapped files at a random place in the first TiB, and
    /// images near 128 TiB. macOS on arm64 fills the first 64 GiB, then goes on
    /// at 448 GiB. (The malloc of macOS 26 keeps 24 GiB at a random place below
    /// 64 GiB.) Without a bit that a handle also has, the compiler takes more
    /// instructions for a field on arm64.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const BASE: usize = (16 << 40) + (16 << 30);

    #[inline(always)]
    pub fn base() -> usize {
        BASE
    }

    /// Maps the nil object. Returns false when something else is there.
    pub fn start() -> bool {
        sys::reserve(BASE, SIZE, GUARD);
        sys::map_zeros(BASE, super::NIL_BYTES)
    }

    /// Maps `len` bytes of zeros at `at`, or with `later`, a number of steps
    /// after it when something else is there. Returns the address.
    pub fn map(at: usize, len: usize, later: bool) -> Option<usize> {
        // Not `SIZE`: the largest handles are numbers of costs, and `len` is
        // more than the caller needs.
        let last = BASE + super::LAST as usize * super::PAGE;
        let end = if later { last } else { last.min(at + len) };
        let step = super::STEP as usize * super::PAGE;
        sys::map(at, len, step, end)
    }

    /// The first use of `len` bytes at `at` comes soon.
    pub fn fill(at: usize, len: usize) {
        // Linux 5.14 and later. Without it, the first use of each page asks.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: the range is mapped writable, and nothing uses it yet. The
        // call gives it zeroed pages and changes no data.
        #[allow(unsafe_code)]
        unsafe {
            libc::madvise(
                std::ptr::with_exposed_provenance_mut(at),
                len,
                libc::MADV_POPULATE_WRITE,
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = (at, len);
    }

    /// Makes `len` bytes at `at` zeros. Without `keep`, the system gets the
    /// memory.
    pub fn release(at: usize, len: usize, keep: bool) {
        let zeros = if keep {
            at..at
        } else {
            // SAFETY: the range is one chunk inside the region, and the
            // `Bump` that owned it is being dropped.
            #[allow(unsafe_code)]
            unsafe {
                sys::purge(at, len)
            }
        };
        clear(at..zeros.start);
        clear(zeros.end..at + len);
    }

    fn clear(range: Range<usize>) {
        // SAFETY: as in `release`.
        #[allow(unsafe_code)]
        unsafe {
            std::ptr::with_exposed_provenance_mut::<u8>(range.start).write_bytes(0, range.len());
        }
    }

    pub const PAGES: u32 = (SIZE / super::PAGE) as u32;
}

// wasm32 and other 32-bit targets: the region is a set of blocks of the
// global allocator (`take_pages`). The nil page is the unused end of the
// stack, which is first in the memory of the module: zeros. The base is not
// 0: nil would be a null pointer, and LLVM removes code that reads one
// (`List::NIL.all()`).
#[cfg(not(target_pointer_width = "64"))]
pub(crate) mod region {
    #[inline(always)]
    pub fn base() -> usize {
        super::ALIGN
    }
}

// Miri: the region is one block of the global allocator.
#[cfg(all(target_pointer_width = "64", miri))]
pub(crate) mod region {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static BLOCK: AtomicUsize = AtomicUsize::new(0);
    pub const PAGES: u32 = 4096;

    #[inline(always)]
    pub fn base() -> usize {
        BLOCK.load(Ordering::Relaxed)
    }

    pub fn start() -> bool {
        let layout = std::alloc::Layout::from_size_align(PAGES as usize * super::PAGE, super::PAGE)
            .expect("layout");
        // SAFETY: the layout has a nonzero size.
        #[allow(unsafe_code)]
        let block = unsafe { std::alloc::alloc_zeroed(layout) };
        BLOCK.store(block.expose_provenance(), Ordering::Relaxed);
        true
    }

    pub fn map(at: usize, len: usize, _later: bool) -> Option<usize> {
        (at + len <= base() + PAGES as usize * super::PAGE).then_some(at)
    }
    pub fn fill(_at: usize, _len: usize) {}

    pub fn release(at: usize, len: usize, _keep: bool) {
        // SAFETY: `at..at + len` is a chunk that `take_pages` gave out, so it
        // is live memory, and its `Bump` is being dropped.
        #[allow(unsafe_code)]
        unsafe {
            std::ptr::with_exposed_provenance_mut::<u8>(at).write_bytes(0, len);
        }
    }
}

/// Go ends with this exit code too when it gets no more memory.
#[cold]
#[inline(never)]
pub(crate) fn fail(message: &dyn std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    std::process::exit(2)
}

/// Ends the process when the system gives no more memory. Names the limit
/// when there is one.
#[cold]
#[inline(never)]
pub(crate) fn out_of_memory() -> ! {
    // Many threads can come here at the same time. The first one tells it.
    static TOLD: AtomicU32 = AtomicU32::new(0);
    if TOLD.swap(1, Ordering::Relaxed) != 0 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::process::exit(2);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::io::Read;
        let mut mode = [0];
        let file = std::fs::File::open("/proc/sys/vm/overcommit_memory");
        if file.is_ok_and(|mut file| file.read_exact(&mut mode).is_ok()) && mode == *b"2" {
            fail(&"out of memory: the system gives no more (vm.overcommit_memory is 2)");
        }
    }
    #[cfg(unix)]
    for (kind, option) in [(libc::RLIMIT_AS, 'v'), (libc::RLIMIT_DATA, 'd')] {
        let mut limit = libc::rlimit {
            rlim_cur: libc::RLIM_INFINITY,
            rlim_max: libc::RLIM_INFINITY,
        };
        // SAFETY: a plain system call. It writes to `limit`.
        #[allow(unsafe_code)]
        unsafe {
            libc::getrlimit(kind, &raw mut limit);
        }
        if limit.rlim_cur != libc::RLIM_INFINITY {
            let mib = limit.rlim_cur >> 20;
            fail(&format_args!(
                "out of memory: the limit is {mib} MiB (ulimit -{option})"
            ));
        }
    }
    fail(&"out of memory")
}

// ── Region setup ──────────────────────────────────────────────────────

/// Something could not write to `address`. When it is in the nil object,
/// this ends the process as Go does, with the lines of
/// `goport_util::gopanic::print_go_panic`.
#[cfg(all(target_pointer_width = "64", not(miri)))]
pub(crate) fn check_nil_write(address: usize) {
    use std::io::Write;
    let offset = address.wrapping_sub(region::BASE);
    if offset < NIL_BYTES {
        let _ = writeln!(
            std::io::stderr(),
            "panic: runtime error: invalid memory address or nil pointer dereference\n\
             [signal SIGSEGV: segmentation violation code=0x1 addr={offset:#x} pc=0x0]"
        );
        std::process::exit(2);
    }
}

/// Maps the region and its nil object. It runs before `main` (`INIT`), so a
/// nil handle can be read at any time. A 32-bit target needs no start.
#[cfg(target_pointer_width = "64")]
extern "C" fn init() {
    #[cfg(target_os = "linux")]
    crate::thp::before_main();
    if !region::start() || region_pages(OWNER_PAGES + KNOWN_PAGES) != FIRST {
        fail(&format_args!(
            "the compiler heap must start at address {:#x}, and something else is there",
            region::base()
        ));
    }
    for (i, word) in KNOWN_DATA.iter().enumerate() {
        raw::store64(after(KNOWN_AT, i * 8), 0, word.load(Ordering::Relaxed));
    }
}

/// The known names (`atom::KNOWN_DATA`), after the owner table.
#[cfg(target_pointer_width = "64")]
pub(crate) const KNOWN_AT: u32 = (FIRST + OWNER_PAGES) * PAGE_UNITS;
#[cfg(target_pointer_width = "64")]
const KNOWN_PAGES: u32 = size_of_val(&KNOWN_DATA).div_ceil(PAGE) as u32;

// A static initializer: the loader calls it before `main`, on one thread.
#[cfg(target_pointer_width = "64")]
#[used]
#[cfg_attr(
    any(target_os = "linux", target_os = "android"),
    allow(unsafe_code),
    unsafe(link_section = ".init_array")
)]
#[cfg_attr(
    target_vendor = "apple",
    allow(unsafe_code),
    unsafe(link_section = "__DATA,__mod_init_func")
)]
#[cfg_attr(windows, allow(unsafe_code), unsafe(link_section = ".CRT$XCU"))]
static INIT: extern "C" fn() = init;

/// The owner of each page (`Bump::with_owner`): one `u32` for each page of
/// the region. The system gives memory only to the part that is written.
#[cfg(target_pointer_width = "64")]
const OWNERS: u32 = FIRST * PAGE_UNITS;
#[cfg(target_pointer_width = "64")]
const OWNER_PAGES: u32 = (region::PAGES as usize * 4).div_ceil(PAGE) as u32;

#[cfg(target_pointer_width = "64")]
#[inline(always)]
fn owner_slot(page: u32) -> (u32, usize) {
    (OWNERS, page as usize * 4)
}
/// 32-bit targets: tables of 1024 pages, made on first use.
#[cfg(not(target_pointer_width = "64"))]
static OWNERS: [AtomicU32; (4 << 20) / PAGE] = [const { AtomicU32::new(NIL) }; (4 << 20) / PAGE];

#[cfg(not(target_pointer_width = "64"))]
#[inline(always)]
fn owner_slot(page: u32) -> (u32, usize) {
    let table = OWNERS[(page >> 10) as usize].load(Ordering::Relaxed);
    (table, (page & 1023) as usize * 4)
}

/// The owner that the `Bump` of object `h` was made with (`with_owner`), or
/// 0. A parsed file is the owner of its nodes, so this finds the file of a
/// node without the walk to the root.
#[inline(always)]
#[must_use]
pub fn owner(h: u32) -> u32 {
    let owner = page_owner(h);
    if cfg!(debug_assertions) && owner == JOB {
        0
    } else {
        owner
    }
}

#[inline(always)]
fn page_owner(h: u32) -> u32 {
    let (at, offset) = owner_slot(h / PAGE_UNITS);
    raw::load32(at, offset)
}

/// The owner of the objects of a `Bump::of_job`, in a debug build.
const JOB: u32 = u32::MAX;

/// True for an object of a `Bump::of_job`. Only a debug build knows it.
#[inline(always)]
#[must_use]
pub fn is_of_job(h: u32) -> bool {
    cfg!(debug_assertions) && h != NIL && page_owner(h) == JOB
}

fn set_owner(first_page: u32, pages: u32, owner: u32) {
    for page in first_page..first_page + pages {
        #[cfg(not(target_pointer_width = "64"))]
        if OWNERS[(page >> 10) as usize].load(Ordering::Relaxed) == NIL {
            OWNERS[(page >> 10) as usize].store(take_pages(4096 / PAGE as u32), Ordering::Relaxed);
        }
        let (at, offset) = owner_slot(page);
        // The table is older than the store, but only the thread that has the
        // page writes here.
        crate::writers::allow(|| raw::store32(at, offset, owner));
    }
}

/// The part of the region that the program has from the system.
#[cfg(target_pointer_width = "64")]
struct Region {
    /// The next page that no thread has taken.
    next: u32,
    /// The pages from `next` to here are mapped.
    mapped: u32,
}

#[cfg(target_pointer_width = "64")]
static REGION: Shared<Region> = Shared::new(Region {
    next: FIRST,
    mapped: FIRST,
});
/// The pages of all living chunks.
static LIVE_PAGES: AtomicU32 = AtomicU32::new(0);
/// Zeroed pages that no `Bump` has, from dropped `Bump`s and from the ends
/// of runs: (first page, pages) of each range, in the order of the pages. No
/// two ranges touch.
#[cfg(target_pointer_width = "64")]
static FREE: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

/// Adds a range of pages to `FREE`.
#[cfg(target_pointer_width = "64")]
fn add_range(free: &mut Vec<(u32, u32)>, page: u32, pages: u32) {
    let i = free.partition_point(|&(first, _)| first < page);
    let after = i < free.len() && free[i].0 == page + pages;
    let before = i > 0 && free[i - 1].0 + free[i - 1].1 == page;
    match (before, after) {
        (true, true) => {
            free[i - 1].1 += pages + free[i].1;
            free.remove(i);
        }
        (true, false) => free[i - 1].1 += pages,
        (false, true) => free[i] = (page, pages + free[i].1),
        (false, false) => free.insert(i, (page, pages)),
    }
}

/// The pages of `FREE` that kept their memory (`free_chunk`).
#[cfg(target_pointer_width = "64")]
static KEPT: AtomicU32 = AtomicU32::new(0);
/// At most so many pages (32 MiB). The system gets the rest.
// PERF: `tsc -b` drops a program and its checkers for each project. A page
// that goes to the system and comes back costs more than its zeros, and all
// threads stop for it. 40 small projects: half the page faults.
#[cfg(target_pointer_width = "64")]
const KEEP: u32 = (32 << 20) / PAGE as u32;

/// The pages that this thread took from the region and that no `Bump` has.
#[cfg(target_pointer_width = "64")]
struct Run {
    next: Cell<u32>,
    end: Cell<u32>,
    /// The first page that `region::fill` did not see.
    fill: Cell<u32>,
}

#[cfg(target_pointer_width = "64")]
thread_local! {
    static THREAD_RUN: Run = const {
        Run {
            next: Cell::new(0),
            end: Cell::new(0),
            fill: Cell::new(0),
        }
    };
}

#[cfg(target_pointer_width = "64")]
impl Run {
    /// `n` pages, at most `RUN`.
    fn take(&self, n: u32) -> u32 {
        if self.end.get() - self.next.get() < n {
            self.give_back();
            // PERF: a whole range, and not only `n` pages of it. The threads
            // of a check start with the ranges that the load left, and they
            // took their pages side by side.
            let (first, pages) = free_pages(n, RUN).unwrap_or_else(|| (region_pages(RUN), RUN));
            self.next.set(first);
            self.fill.set(first);
            self.end.set(first + pages);
        }
        let page = self.next.get();
        let next = page + n;
        self.next.set(next);
        let fill = self.fill.get();
        if next > fill {
            let to = next.next_multiple_of(FILL).min(self.end.get());
            region::fill(page_address(fill), (to - fill) as usize * PAGE);
            self.fill.set(to);
        }
        page
    }

    /// Takes the last `n` pages of a chunk back when they are the last ones
    /// that this run gave out. They are zero.
    fn take_back(&self, page: u32, n: u32) -> bool {
        let last = page + n == self.next.get();
        if last {
            self.next.set(page);
        }
        last
    }

    fn give_back(&self) {
        let (next, end) = (self.next.replace(0), self.end.replace(0));
        give_pages(next, end - next);
    }
}

#[cfg(target_pointer_width = "64")]
impl Drop for Run {
    fn drop(&mut self) {
        self.give_back();
    }
}

#[cfg(target_pointer_width = "64")]
fn page_address(page: u32) -> usize {
    region::base() + page as usize * PAGE
}

/// Adds `n` zeroed pages to `FREE`.
#[cfg(target_pointer_width = "64")]
fn give_pages(page: u32, n: u32) {
    if n != 0
        && let Ok(mut free) = FREE.lock()
    {
        add_range(&mut free, page, n);
    }
}

/// `n` pages of `FREE` that are side by side, and those after them, `most` in
/// all: the first one and how many.
#[cfg(target_pointer_width = "64")]
fn free_pages(n: u32, most: u32) -> Option<(u32, u32)> {
    let mut free = FREE.lock().ok()?;
    let i = free.iter().position(|&(_, pages)| pages >= n)?;
    let (page, pages) = free[i];
    let taken = pages.min(most);
    if pages == taken {
        free.remove(i);
    } else {
        free[i] = (page + taken, pages - taken);
    }
    // They can be pages without memory. So `KEPT` can be too small, by as
    // much as the living owners and the runs have. Only the thread that has
    // the lock makes it smaller.
    let kept = KEPT.load(Ordering::Relaxed);
    KEPT.fetch_sub(kept.min(taken), Ordering::Relaxed);
    Some((page, taken))
}

/// The pages of a chunk that nothing uses go to `FREE`, as zeros.
#[cfg(target_pointer_width = "64")]
fn free_chunk(page: u32, n: u32) {
    // Threads that do this at the same time can keep a bit more. On macOS, a
    // new mapping for each chunk costs more than the zeros.
    let keep = cfg!(target_vendor = "apple") || KEPT.load(Ordering::Relaxed) + n <= KEEP;
    if keep {
        KEPT.fetch_add(n, Ordering::Relaxed);
    }
    region::release(page_address(page), n as usize * PAGE, keep);
    give_pages(page, n);
}

/// Gives the memory of all pages in `FREE` back to the system
/// (`alloc::trim`).
#[cfg(target_pointer_width = "64")]
pub(crate) fn trim(busy: &dyn Fn() -> bool) -> bool {
    if let Ok(free) = FREE.lock() {
        for &(page, n) in free.iter() {
            for part in crate::alloc::parts(page_address(page), n as usize * PAGE) {
                if busy() {
                    return false;
                }
                region::release(part.start, part.len(), false);
            }
        }
        KEPT.store(0, Ordering::Relaxed);
    }
    true
}

/// The region grows by this many pages (32 MiB). Windows counts them as
/// memory in use.
#[cfg(target_pointer_width = "64")]
const STEP: u32 = if cfg!(windows) { RUN } else { 16 * RUN };
/// The region has pages below this one. The largest handles are numbers of
/// costs.
#[cfg(target_pointer_width = "64")]
const LAST: u32 = {
    let costs = crate::cost::FIRST / units(PAGE);
    if costs < region::PAGES {
        costs
    } else {
        region::PAGES
    }
};
/// The pages (64 KiB) after the last one that a thread took are mapped too.
/// So an object can be read as a larger kind, which gives a wrong value.
#[cfg(target_pointer_width = "64")]
const TAIL: u32 = 16;

/// `n` new pages of the region. The first one is at a multiple of `RUN`, and
/// the rest of the last run goes to `FREE`: with huge pages it has memory.
#[cfg(target_pointer_width = "64")]
fn region_pages(n: u32) -> u32 {
    let all = n.next_multiple_of(RUN);
    let page = REGION.with(|region| {
        if region.mapped - region.next < all + TAIL {
            region.grow(all + TAIL);
        }
        region.next += all;
        region.next - all
    });
    give_pages(page + n, all - n);
    page
}

#[cfg(target_pointer_width = "64")]
impl Region {
    /// Maps at least `n` more pages.
    fn grow(&mut self, n: u32) {
        if n > LAST - self.mapped {
            fail(&"the program needs more than 32 GiB of compiler heap");
        }
        // Near a memory limit, and when something else is in the way, only
        // what is needed.
        for (n, later) in [
            (n.next_multiple_of(STEP), false),
            (n.next_multiple_of(RUN), true),
        ] {
            let size = n as usize * PAGE;
            let Some(at) = region::map(page_address(self.mapped), size, later) else {
                continue;
            };
            let first = ((at - region::base()) / PAGE) as u32;
            if first != self.mapped {
                // Go on after it. The pages before it keep their `TAIL`.
                let left = self.mapped - self.next;
                give_pages(self.next, left.saturating_sub(TAIL));
                self.next = first;
            }
            self.mapped = first + n;
            crate::thp::grow(std::ptr::with_exposed_provenance_mut(at), size);
            return;
        }
        out_of_memory();
    }
}

/// `thp::start` made its choice: asks for the part that is mapped already.
#[cfg(target_os = "linux")]
pub(crate) fn started() {
    #[cfg(target_pointer_width = "64")]
    REGION.with(|region| {
        let first = std::ptr::with_exposed_provenance_mut(page_address(FIRST));
        crate::thp::grow(first, (region.mapped - FIRST) as usize * PAGE);
    });
}

/// `n` pages of zeros. Returns the handle of the first unit.
#[cold]
#[inline(never)]
fn take_pages(n: u32) -> u32 {
    LIVE_PAGES.fetch_add(n, Ordering::Relaxed);
    #[cfg(not(target_pointer_width = "64"))]
    {
        let layout =
            std::alloc::Layout::from_size_align(n as usize * PAGE, PAGE).expect("chunk layout");
        // SAFETY: the layout has a nonzero size.
        #[allow(unsafe_code)]
        let p = unsafe { std::alloc::alloc_zeroed(layout) };
        if p.is_null() {
            out_of_memory();
        }
        handle(p)
    }
    #[cfg(target_pointer_width = "64")]
    {
        // `INIT` must be linked wherever a `Bump` is used.
        std::hint::black_box(&INIT);
        let page = if n <= RUN {
            // A thread that ends has no `THREAD_RUN`.
            THREAD_RUN.try_with(|run| run.take(n)).ok()
        } else {
            None
        };
        let page = page
            .or_else(|| free_pages(n, n).map(|(page, _)| page))
            .unwrap_or_else(|| region_pages(n));
        page * PAGE_UNITS
    }
}

/// The first use of these bytes comes soon. Only for objects of many pages:
/// the pages of small ones are ready (`FILL`).
#[cfg_attr(not(target_pointer_width = "64"), allow(unused_variables))]
pub(crate) fn fill(h: u32, bytes: usize) {
    #[cfg(target_pointer_width = "64")]
    {
        let at = address(h) & !(PAGE - 1);
        let end = (address(h) + bytes).next_multiple_of(PAGE);
        region::fill(at, end - at);
    }
}

/// No more use of these bytes comes, but their `Bump` lives on. Linux takes
/// the memory back, and they then read as zeros. The address range is still
/// theirs, so a late write harms no other object.
#[cfg_attr(
    any(miri, not(any(target_os = "linux", target_os = "android"))),
    allow(unused_variables)
)]
pub(crate) fn discard(h: u32, bytes: usize) {
    #[cfg(all(any(target_os = "linux", target_os = "android"), not(miri)))]
    {
        let at = address(h).next_multiple_of(PAGE);
        let end = (address(h) + bytes) & !(PAGE - 1);
        if at < end {
            region::release(at, end - at, false);
        }
    }
}

// ── Field access ──────────────────────────────────────────────────────

/// Field access by handle and byte offset. Use it only through the types
/// that `heap_struct!` makes. The module doc says why it is safe.
#[doc(hidden)]
pub mod raw {
    use super::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, EMPTY, Ordering, address};
    use crate::writers;

    /// The number in a field. Any bytes are a value of it, and the atomic form
    /// has the same bytes.
    pub trait Int: Copy + 'static {
        #[must_use]
        fn load(h: u32, offset: usize) -> Self;
        #[cfg_attr(debug_assertions, track_caller)]
        fn store(h: u32, offset: usize, value: Self);
        #[must_use]
        fn load_shared(h: u32, offset: usize) -> Self;
        fn store_shared(h: u32, offset: usize, value: Self);
    }

    /// The place of a field.
    #[inline(always)]
    fn field<T>(h: u32, offset: usize) -> *mut T {
        debug_assert!(
            offset.is_multiple_of(size_of::<T>()) && u32::try_from(offset).is_ok(),
            "no field has the offset {offset}"
        );
        std::ptr::with_exposed_provenance_mut(address(h) + offset)
    }

    /// The read of all fields that are not shared.
    #[inline(always)]
    fn read<T: Int>(h: u32, offset: usize) -> T {
        // SAFETY: the address is mapped (the module doc), and aligned: an
        // object starts at a multiple of 8 bytes, and each caller passes a
        // multiple of the field size (`heap_struct!` checks it). No other
        // thread writes the field now: its last write is before another
        // thread can find the object. All callers together keep this rule
        // (the module doc says what finds a wrong one).
        #[allow(unsafe_code)]
        unsafe {
            field::<T>(h, offset).read()
        }
    }

    /// The write of all fields that are not shared.
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    fn write<T: Int>(h: u32, offset: usize, value: T) {
        debug_assert!(h > EMPTY, "write to a nil object");
        writers::check(h);
        // SAFETY: as in `read`. No other thread can find the object yet, or a
        // lock keeps the other threads away.
        #[allow(unsafe_code)]
        unsafe {
            field::<T>(h, offset).write(value);
        }
    }

    macro_rules! access {
        ($($int:ident, $atomic:ident: $at:ident, $load:ident, $store:ident, $load_shared:ident,
            $store_shared:ident;)*) => {$(
            /// A field that other threads can write now.
            #[inline(always)]
            fn $at(h: u32, offset: usize) -> &'static $atomic {
                // SAFETY: as in `read`, and an atomic access races with no
                // other atomic one.
                #[allow(unsafe_code)]
                unsafe {
                    &*field::<$atomic>(h, offset)
                }
            }
            #[inline(always)]
            #[must_use]
            pub fn $load(h: u32, offset: usize) -> $int {
                read(h, offset)
            }
            #[inline(always)]
            #[cfg_attr(debug_assertions, track_caller)]
            pub fn $store(h: u32, offset: usize, value: $int) {
                write(h, offset, value);
            }
            /// The value of a shared field: one that some thread wrote. It
            /// tells nothing about other fields.
            // PERF: wasm has one thread. LLVM would make the atomic read a
            // plain one there, but only after its optimizer has run.
            #[inline(always)]
            #[must_use]
            pub fn $load_shared(h: u32, offset: usize) -> $int {
                if cfg!(target_family = "wasm") {
                    return read(h, offset);
                }
                $at(h, offset).load(Ordering::Relaxed)
            }
            #[inline(always)]
            pub fn $store_shared(h: u32, offset: usize, value: $int) {
                debug_assert!(h > EMPTY, "write to a nil object");
                $at(h, offset).store(value, Ordering::Relaxed);
            }
            impl Int for $int {
                #[inline(always)]
                fn load(h: u32, offset: usize) -> Self {
                    read(h, offset)
                }
                #[inline(always)]
                #[cfg_attr(debug_assertions, track_caller)]
                fn store(h: u32, offset: usize, value: Self) {
                    write(h, offset, value);
                }
                #[inline(always)]
                fn load_shared(h: u32, offset: usize) -> Self {
                    $load_shared(h, offset)
                }
                #[inline(always)]
                fn store_shared(h: u32, offset: usize, value: Self) {
                    $store_shared(h, offset, value);
                }
            }
        )*};
    }
    access! {
        u8, AtomicU8: at8, load8, store8, load8_shared, store8_shared;
        u16, AtomicU16: at16, load16, store16, load16_shared, store16_shared;
        u32, AtomicU32: at32, load32, store32, load32_shared, store32_shared;
        u64, AtomicU64: at64, load64, store64, load64_shared, store64_shared;
    }

    /// The value of a field that another thread can publish (`publish32`):
    /// when it is not 0, everything it refers to is visible.
    #[inline(always)]
    #[must_use]
    pub fn load32_acquire(h: u32, offset: usize) -> u32 {
        at32(h, offset).load(Ordering::Acquire)
    }

    #[inline(always)]
    pub(crate) fn store32_release(h: u32, offset: usize, value: u32) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at32(h, offset).store(value, Ordering::Release);
    }

    #[inline(always)]
    pub(crate) fn load64_acquire(h: u32, offset: usize) -> u64 {
        at64(h, offset).load(Ordering::Acquire)
    }

    #[inline(always)]
    pub(crate) fn store64_release(h: u32, offset: usize, value: u64) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at64(h, offset).store(value, Ordering::Release);
    }

    /// Sets a field that is still 0. Returns the value it then has: `value`,
    /// or the value that another thread published first.
    #[inline]
    #[must_use]
    pub fn publish32(h: u32, offset: usize, value: u32) -> u32 {
        debug_assert!(h > EMPTY, "write to a nil object");
        match at32(h, offset).compare_exchange(0, value, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => value,
            Err(first) => first,
        }
    }

    /// Changes a field from `old` to `new`. Returns the value before: `old`,
    /// or the value of another thread, and then the field keeps that. It
    /// publishes and sees objects as `publish32`.
    #[inline(always)]
    pub(crate) fn swap32(h: u32, offset: usize, old: u32, new: u32) -> u32 {
        debug_assert!(h > EMPTY, "write to a nil object");
        at32(h, offset)
            .compare_exchange(old, new, Ordering::AcqRel, Ordering::Acquire)
            .unwrap_or_else(|now| now)
    }

    #[inline(always)]
    pub(crate) fn swap64(h: u32, offset: usize, old: u64, new: u64) -> u64 {
        debug_assert!(h > EMPTY, "write to a nil object");
        at64(h, offset)
            .compare_exchange(old, new, Ordering::AcqRel, Ordering::Acquire)
            .unwrap_or_else(|now| now)
    }

    /// Sets `bits` in a word that other threads can change too. A thread that
    /// sees them with `load32_acquire` sees all that was written before. No
    /// `store32` may write the word: it could drop bits of another thread.
    #[inline(always)]
    pub fn or32(h: u32, offset: usize, bits: u32) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at32(h, offset).fetch_or(bits, Ordering::Release);
    }

    /// `or32` for a field of 16 bits.
    #[inline(always)]
    pub fn or16(h: u32, offset: usize, bits: u16) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at16(h, offset).fetch_or(bits, Ordering::Release);
    }

    /// Raises a number that other threads can raise too. A thread that sees what
    /// this one writes later sees at least `value`.
    #[inline(always)]
    pub fn max8(h: u32, offset: usize, value: u8) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at8(h, offset).fetch_max(value, Ordering::Release);
    }

    /// Clears `bits` in a word of `or32`.
    #[inline(always)]
    pub fn clear32(h: u32, offset: usize, bits: u32) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at32(h, offset).fetch_and(!bits, Ordering::Release);
    }

    /// The bytes of a string object. Its writer (`Bump::str`) returned the
    /// handle after it wrote them, and nothing writes them again.
    #[inline(always)]
    pub(crate) fn bytes(h: u32, offset: usize, len: usize) -> &'static [u8] {
        // SAFETY: a string object has `len` bytes after its header, and they
        // do not change while its owner lives (see `Str`).
        #[allow(unsafe_code)]
        unsafe {
            std::slice::from_raw_parts(
                std::ptr::with_exposed_provenance::<u8>(address(h) + offset),
                len,
            )
        }
    }

    /// The `n` elements of a list object, from `offset` on.
    #[inline(always)]
    pub(crate) fn elements<T: crate::list::Scalar>(
        h: u32,
        offset: usize,
        n: usize,
    ) -> &'static [T] {
        const {
            assert!(T::PLAIN && size_of::<T>() == T::SIZE && T::SIZE % align_of::<T>() == 0);
        }
        // SAFETY: a list object has `n` elements from `offset` on, each the
        // bytes of a `T` (`PLAIN`), and `offset` is a multiple of the
        // alignment. `List::build` wrote them before it returned the handle.
        // They do not change while the owner lives: `Grow::push` writes only
        // after the end. The handles tie the slice to themselves (`Deref`),
        // and the memory stays mapped after the owner is gone, so a handle
        // that is kept too long reads other data (as in Go, a wrong program,
        // which the owners prevent: a file, a checker or a program frees its
        // objects only when nothing uses it).
        #[allow(unsafe_code)]
        unsafe {
            std::slice::from_raw_parts(
                std::ptr::with_exposed_provenance::<T>(address(h) + offset),
                n,
            )
        }
    }

    /// Makes the first `len` bytes of an object zero, before its handle is
    /// known.
    #[inline]
    pub(crate) fn clear(h: u32, len: usize) {
        debug_assert!(h > EMPTY, "write to a nil object");
        // SAFETY: the caller has `len` bytes at `h`, and no other code has
        // the handle.
        #[allow(unsafe_code)]
        unsafe {
            std::ptr::with_exposed_provenance_mut::<u8>(address(h)).write_bytes(0, len);
        }
    }

    /// Copies `data` into a new object, before its handle is known.
    #[inline]
    pub(crate) fn write_bytes(h: u32, offset: usize, data: &[u8]) {
        debug_assert!(h > EMPTY, "write to a nil object");
        // SAFETY: the caller allocated room for `offset + data.len()` bytes
        // at `h`, and no other code has the handle yet.
        #[allow(unsafe_code)]
        unsafe {
            std::ptr::with_exposed_provenance_mut::<u8>(address(h) + offset)
                .copy_from_nonoverlapping(data.as_ptr(), data.len());
        }
    }
}

// ── Bump allocation ───────────────────────────────────────────────────

/// The start of a chunk: the handle of the chunk before it, and its pages.
/// On a 32-bit target only a handle after it is in the page `h / PAGE_UNITS`.
const HEAD: u32 = units(8);

fn chunk_end(chunk: u32) -> u32 {
    chunk + raw::load32(chunk, 4) * PAGE_UNITS
}

/// Tells `writers` the pages of `chunk` and of the chunks before it. A
/// release build has no check.
fn each_chunk(mut chunk: u32, tell: fn(u32, u32)) {
    while cfg!(debug_assertions) && chunk != NIL {
        tell(chunk / PAGE_UNITS, raw::load32(chunk, 4));
        chunk = raw::load32(chunk, 0);
    }
}

/// Writes `word` to the units from `from` to `to`.
fn write_all(from: u32, to: u32, word: u64) {
    // Also the objects that were public.
    let _all = crate::writers::Shared::new();
    for h in (from..to).step_by(units(ALIGN) as usize) {
        raw::store64(h, 0, word);
    }
}

/// Freed memory has this in a debug build, until a `Bump` gives it out
/// again as zeros. So a read through a stale handle is found.
pub const FREED: u64 = u64::from_ne_bytes([0xdd; 8]);

/// Clears the units from `from` to `to`: nothing uses them.
fn wipe(from: u32, to: u32) {
    let fill = cfg!(debug_assertions) || reuse::mode() != Reuse::Default;
    write_all(from, to, if fill { FREED } else { 0 });
    crate::writers::forget(from, to);
}

/// The memory of an owner that allocates no more (`Bump::freeze`). Threads
/// can share it. Dropping it frees the objects, as with `Bump`.
#[derive(Default)]
pub struct Pages {
    /// The newest chunk (see `HEAD`).
    chunks: u32,
    owner: u32,
    #[cfg(any(debug_assertions, feature = "stress"))]
    places: reuse::Places,
}

/// Allocates objects of one owner: a parsed file, a program or a checker.
/// The memory is zero. Dropping the `Bump` frees all its objects at once, so
/// the owner must live as long as any handle to them is used. `leak` keeps
/// them until the process ends (the command line compiler does that).
pub struct Bump {
    next: Cell<u32>,
    end: Cell<u32>,
    /// The newest chunk (see `HEAD`).
    chunks: Cell<u32>,
    /// Chunks of zeros that `rewind` took back, for the next `grow`.
    spare: Cell<u32>,
    /// The pages of all chunks.
    pages: Cell<u32>,
    /// The blocks that maps left when they grew: for each size, `8 << i`
    /// bytes, the first of a chain (`block`).
    old_blocks: [Cell<u32>; BLOCK_SIZES],
    owner: u32,
    #[cfg(any(debug_assertions, feature = "stress"))]
    places: reuse::Places,
}

const BLOCK_SIZES: usize = 16;

/// A point in the allocation of a `Bump` (`Bump::mark`).
#[derive(Clone, Copy)]
pub struct Mark {
    next: u32,
    end: u32,
    chunks: u32,
    /// The objects that the `Bump` has made (`reuse`).
    #[cfg(any(debug_assertions, feature = "stress"))]
    places: usize,
}

impl Default for Bump {
    fn default() -> Self {
        Self::new()
    }
}

impl Bump {
    #[must_use]
    pub const fn new() -> Self {
        Self::with_owner(0)
    }

    /// `owner(h)` gives `owner` for each object `h` of this `Bump`.
    #[must_use]
    pub const fn with_owner(owner: u32) -> Self {
        Self {
            next: Cell::new(0),
            end: Cell::new(0),
            chunks: Cell::new(NIL),
            spare: Cell::new(NIL),
            pages: Cell::new(0),
            old_blocks: [const { Cell::new(NIL) }; BLOCK_SIZES],
            owner,
            #[cfg(any(debug_assertions, feature = "stress"))]
            places: reuse::Places::new(),
        }
    }

    /// For the objects of one job. Later jobs use their places again, so no
    /// table that lives longer may have one as a key. `is_of_job` finds them.
    #[must_use]
    pub const fn of_job() -> Self {
        Self::with_owner(if cfg!(debug_assertions) { JOB } else { 0 })
    }

    /// The owner of the objects (`with_owner`), or 0.
    #[inline(always)]
    #[must_use]
    pub const fn owner(&self) -> u32 {
        self.owner
    }

    /// An object of `bytes` bytes, all zero. Returns its handle. The process
    /// ends when there is no room, or for more than `isize::MAX` bytes.
    #[inline(always)]
    pub fn alloc_bytes(&self, bytes: usize) -> u32 {
        let units = all_units(bytes);
        #[cfg(any(debug_assertions, feature = "stress"))]
        if !reuse::is_file(self.owner)
            && let Some(h) = self.places.again(self.owner, units as u32)
        {
            write_all(h, h + units as u32, 0);
            return h;
        }
        let h = self.next.get();
        let h = if units > (self.end.get() - h) as usize {
            self.grow(units)
        } else {
            self.next.set(h + units as u32);
            h
        };
        #[cfg(any(debug_assertions, feature = "stress"))]
        self.places.note(h, units as u32);
        if cfg!(debug_assertions) {
            write_all(h, h + units as u32, 0);
        }
        h
    }

    /// Clears the object `h` of `bytes` bytes (`FREED` in a debug build):
    /// nothing uses it. True when the caller can give its memory to `reuse`:
    /// always, but not with some values of `GOPORT_REUSE`.
    #[inline]
    #[must_use]
    pub fn free_bytes(&self, h: u32, bytes: usize) -> bool {
        if reuse::mode() != Reuse::Never {
            wipe(h, h + all_units(bytes) as u32);
        }
        !matches!(reuse::mode(), Reuse::Never | Reuse::Fill)
    }

    /// The memory that `free_bytes` cleared for an object of `bytes` bytes, as
    /// a new object: all zero.
    #[must_use]
    pub fn reuse(&self, h: u32, bytes: usize) -> u32 {
        if cfg!(debug_assertions) || reuse::mode() != Reuse::Default {
            write_all(h, h + all_units(bytes) as u32, 0);
        }
        h
    }

    #[cold]
    #[inline(never)]
    fn grow(&self, units: usize) -> u32 {
        let (first, end) = self.add_chunk(units);
        let next = first + units as u32;
        // Keep the chunk that has more room left.
        if end - next >= self.end.get() - self.next.get() {
            self.next.set(next);
            self.end.set(end);
        }
        first
    }

    /// Takes a chunk with room for `units`. Returns its first free unit and
    /// its end.
    fn add_chunk(&self, units: usize) -> (u32, u32) {
        let need = if units > i32::MAX as usize {
            // More than there are: `take_pages` ends the process.
            u32::MAX / PAGE_UNITS
        } else {
            (units as u32 + HEAD).div_ceil(PAGE_UNITS)
        };
        let chunk = self.take_spare(need).unwrap_or_else(|| {
            // A new chunk is a quarter of what the owner has, so a small file
            // takes one page and a checker takes large chunks.
            let pages = need.max((self.pages.get() / 4).min(MAX_CHUNK_PAGES));
            #[cfg(any(debug_assertions, feature = "stress"))]
            let (chunk, pages) = match reuse::chunk(self.owner, pages) {
                Some((page, pages)) => {
                    write_all(page * PAGE_UNITS, (page + pages) * PAGE_UNITS, 0);
                    LIVE_PAGES.fetch_add(pages, Ordering::Relaxed);
                    (page * PAGE_UNITS, pages)
                }
                None => (take_pages(pages), pages),
            };
            #[cfg(not(any(debug_assertions, feature = "stress")))]
            let chunk = take_pages(pages);
            if self.owner != 0 {
                set_owner((chunk + HEAD) / PAGE_UNITS, pages, self.owner);
            }
            crate::writers::take(chunk / PAGE_UNITS, pages);
            raw::store32(chunk, 4, pages);
            self.pages.set(self.pages.get() + pages);
            chunk
        });
        raw::store32(chunk, 0, self.chunks.get());
        self.chunks.set(chunk);
        (chunk + HEAD, chunk_end(chunk))
    }

    /// Other threads can find each object from now on (`writers`).
    pub fn give_to_all(&self) {
        each_chunk(self.chunks.get(), crate::writers::give);
    }

    /// This thread has the memory of another one from now on (`writers`).
    pub fn give_to_thread(&self) {
        each_chunk(self.chunks.get(), crate::writers::take);
        each_chunk(self.spare.get(), crate::writers::take);
    }

    /// Removes a chunk of at least `need` pages from `spare`.
    fn take_spare(&self, need: u32) -> Option<u32> {
        let (mut before, mut chunk) = (NIL, self.spare.get());
        while chunk != NIL {
            let next = raw::load32(chunk, 0);
            if raw::load32(chunk, 4) >= need {
                if before == NIL {
                    self.spare.set(next);
                } else {
                    raw::store32(before, 0, next);
                }
                return Some(chunk);
            }
            (before, chunk) = (chunk, next);
        }
        None
    }

    /// Makes room for `bytes` bytes in one chunk, for an owner whose size is
    /// about known (a file: from the length of its text).
    pub fn reserve(&self, bytes: usize) {
        let units = all_units(bytes);
        if units > (self.end.get() - self.next.get()) as usize {
            let (first, end) = self.add_chunk(units);
            self.next.set(first);
            self.end.set(end);
        }
    }

    /// A number that each allocation changes.
    #[inline]
    #[must_use]
    pub fn place(&self) -> u64 {
        u64::from(self.pages.get()) << 32 | u64::from(self.next.get())
    }

    /// The point that `rewind` goes back to.
    #[must_use]
    pub fn mark(&self) -> Mark {
        Mark {
            next: self.next.get(),
            end: self.end.get(),
            chunks: self.chunks.get(),
            #[cfg(any(debug_assertions, feature = "stress"))]
            places: self.places.len(),
        }
    }

    /// True when object `h` was made in this `Bump` after `mark`.
    ///
    /// # Panics
    ///
    /// When `mark` is of another `Bump`.
    #[must_use]
    pub fn made_after(&self, mark: Mark, h: u32) -> bool {
        #[cfg(any(debug_assertions, feature = "stress"))]
        if reuse::mode() != Reuse::Default {
            return self.places.has_after(mark.places, h);
        }
        let mut chunk = self.chunks.get();
        while chunk != mark.chunks {
            assert!(chunk != NIL, "the mark is of another `Bump`");
            if (chunk..chunk_end(chunk)).contains(&h) {
                return true;
            }
            chunk = raw::load32(chunk, 0);
        }
        (mark.next..mark.end).contains(&h)
    }

    /// Frees the objects made after `mark`. Nothing may use them: their
    /// memory is zero again (`FREED` in a debug build), and the next objects
    /// take it. The marks after `mark` end too.
    ///
    /// # Panics
    ///
    /// When `mark` is of another `Bump`.
    pub fn rewind(&self, mark: Mark) {
        #[cfg(any(debug_assertions, feature = "stress"))]
        if reuse::mode() != Reuse::Default {
            for first in &self.old_blocks {
                first.set(NIL);
            }
            return self.places.free(self.owner, mark.places, wipe);
        }
        // No current chunk and no old blocks until the end: after the panic
        // below, the freed memory must not be in use.
        let (next, end) = (self.next.take(), self.end.take());
        for first in &self.old_blocks {
            first.set(NIL);
        }
        // The part of a chunk that can have objects. Only the current chunk
        // knows where they end.
        let used_end = |of: u32| if of == end { next } else { of };
        while self.chunks.get() != mark.chunks {
            let chunk = self.chunks.get();
            assert!(chunk != NIL, "the mark is of another `Bump`");
            wipe(chunk + HEAD, used_end(chunk_end(chunk)));
            self.chunks.set(raw::load32(chunk, 0));
            raw::store32(chunk, 0, self.spare.get());
            self.spare.set(chunk);
        }
        // The mark of a dropped `Bump` can have the number of this chunk.
        let mut chunk = mark.chunks;
        while chunk_end(chunk) != mark.end || chunk > mark.next {
            assert!(chunk != NIL, "the mark is of another `Bump`");
            chunk = raw::load32(chunk, 0);
        }
        wipe(mark.next, used_end(mark.end));
        self.next.set(mark.next);
        self.end.set(mark.end);
    }

    /// A block of `8 << size` bytes for a map. It is not zero: it can be the
    /// old block of another map.
    pub(crate) fn block(&self, size: u32) -> u32 {
        if let Some(first) = self.old_blocks.get(size as usize)
            && first.get() != NIL
        {
            let block = first.get();
            first.set(raw::load32(block, 0));
            return block;
        }
        self.alloc_bytes(8 << size)
    }

    /// Takes a block of `8 << size` bytes back that no map uses. A block of
    /// another owner stays with it: other threads can read it.
    pub(crate) fn leave_block(&self, block: u32, size: u32) {
        if let Some(first) = self.old_blocks.get(size as usize)
            && block > EMPTY
            && owner(block) == self.owner
            && !matches!(reuse::mode(), Reuse::Never | Reuse::Fill)
        {
            // All checkers have the owner number 0.
            debug_assert!(
                reuse::mode() != Reuse::Default || self.made_after(Self::new().mark(), block),
                "a map must grow in its own `Bump`"
            );
            if reuse::mode() != Reuse::Default {
                wipe(block, block + units(8 << size));
            }
            raw::store32(block, 0, first.get());
            first.set(block);
        }
    }

    /// `rewind` of all objects.
    pub fn clear(&self) {
        self.rewind(Bump::new().mark());
    }

    /// The bytes that this owner holds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.pages.get() as usize * PAGE
    }

    /// Moves the objects to a new `Bump`. This one is empty then.
    #[must_use]
    pub fn take(&self) -> Self {
        Self {
            next: Cell::new(self.next.take()),
            end: Cell::new(self.end.take()),
            chunks: Cell::new(self.chunks.replace(NIL)),
            spare: Cell::new(self.spare.replace(NIL)),
            pages: Cell::new(self.pages.take()),
            old_blocks: std::array::from_fn(|i| Cell::new(self.old_blocks[i].replace(NIL))),
            owner: self.owner,
            #[cfg(any(debug_assertions, feature = "stress"))]
            places: self.places.take(),
        }
    }

    /// Keeps the objects until the process ends.
    pub fn leak(self) {
        std::mem::forget(self);
    }

    /// Gives the pages at the end of the newest chunk back that have no
    /// object.
    // PERF: they are 8% of the memory of the files of a parse, and the next
    // file takes them while they are in the cache.
    #[cfg(target_pointer_width = "64")]
    fn give_end_back(&self) {
        let chunk = self.chunks.get();
        if chunk == NIL
            || chunk_end(chunk) != self.end.get()
            // The next version of the file needs as many pages again.
            || reuse::mode() != Reuse::Default
        {
            return;
        }
        let pages = raw::load32(chunk, 4);
        let used = (self.next.get() - chunk).div_ceil(PAGE_UNITS);
        let unused = pages - used;
        if unused == 0 {
            return;
        }
        raw::store32(chunk, 4, used);
        self.end.set(chunk_end(chunk));
        self.pages.set(self.pages.get() - unused);
        LIVE_PAGES.fetch_sub(unused, Ordering::Relaxed);
        let page = chunk / PAGE_UNITS + used;
        if self.owner != 0 {
            set_owner(page, unused, 0);
        }
        let taken = THREAD_RUN.try_with(|run| run.take_back(page, unused));
        if taken != Ok(true) {
            give_pages(page, unused);
        }
    }

    /// Ends the allocation. The result owns the objects.
    #[must_use]
    pub fn freeze(self) -> Pages {
        #[cfg(target_pointer_width = "64")]
        self.give_end_back();
        Pages {
            chunks: self.chunks.replace(NIL),
            owner: self.owner,
            #[cfg(any(debug_assertions, feature = "stress"))]
            places: self.places.take(),
        }
    }

    /// A string object with the text of `s`.
    ///
    /// # Panics
    ///
    /// When `s` is 4 GiB or longer.
    pub fn str(&self, s: &str) -> crate::list::Str {
        if s.is_empty() {
            return crate::list::Str::EMPTY;
        }
        let h = self.alloc_bytes(4 + s.len());
        raw::store32(
            h,
            0,
            u32::try_from(s.len()).expect("a string is below 4 GiB"),
        );
        raw::write_bytes(h, 4, s.as_bytes());
        crate::list::Str::from_bits(h)
    }
}

impl Drop for Bump {
    fn drop(&mut self) {
        for chunks in [self.chunks.get(), self.spare.get()] {
            drop(Pages {
                chunks,
                owner: self.owner,
                #[cfg(any(debug_assertions, feature = "stress"))]
                places: self.places.take(),
            });
        }
    }
}

impl std::fmt::Debug for Pages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pages({})", self.owner)
    }
}

/// `drop` of `Pages` with a value of `GOPORT_REUSE`.
#[cfg(any(debug_assertions, feature = "stress"))]
fn drop_pages(pages: &Pages) {
    let mode = reuse::mode();
    let mut chunk = pages.chunks;
    while chunk != NIL {
        let (before, n) = (raw::load32(chunk, 0), raw::load32(chunk, 4));
        LIVE_PAGES.fetch_sub(n, Ordering::Relaxed);
        if reuse::is_file(pages.owner) && mode != Reuse::Never {
            set_owner((chunk + HEAD) / PAGE_UNITS, n, 0);
            wipe(chunk, chunk + n * PAGE_UNITS);
            if mode != Reuse::Fill {
                reuse::give_chunk(chunk / PAGE_UNITS, n);
            }
        }
        chunk = before;
    }
    if !reuse::is_file(pages.owner) {
        pages.places.free(pages.owner, 0, wipe);
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        #[cfg(any(debug_assertions, feature = "stress"))]
        if reuse::mode() != Reuse::Default {
            return drop_pages(self);
        }
        let mut chunk = self.chunks;
        while chunk != NIL {
            let (before, pages) = (raw::load32(chunk, 0), raw::load32(chunk, 4));
            if self.owner != 0 {
                set_owner((chunk + HEAD) / PAGE_UNITS, pages, 0);
            }
            LIVE_PAGES.fetch_sub(pages, Ordering::Relaxed);
            #[cfg(not(target_pointer_width = "64"))]
            {
                let at = address(chunk);
                let layout = std::alloc::Layout::from_size_align(pages as usize * PAGE, PAGE)
                    .expect("chunk layout");
                let block = std::ptr::with_exposed_provenance_mut::<u8>(at);
                // SAFETY: `take_pages` allocated the chunk with this layout.
                // wasm32 is single-threaded, and the owner is dead.
                #[allow(unsafe_code)]
                unsafe {
                    block.write_bytes(0, layout.size());
                    std::alloc::dealloc(block, layout);
                }
            }
            #[cfg(target_pointer_width = "64")]
            {
                let page = chunk / PAGE_UNITS;
                // PERF: a release interrupts all threads of the process, and
                // the next use of the pages costs faults. The small memory of
                // one step (the nodes that the emit of a file makes) is
                // cleared by hand, and the next step takes it again. With 16
                // checkers the releases were a third of the CPU time of
                // TypeORM.
                if self.owner == 0 && pages <= FILL || cfg!(debug_assertions) {
                    wipe(chunk, chunk + pages * PAGE_UNITS);
                    if THREAD_RUN.try_with(|run| run.take_back(page, pages)) != Ok(true) {
                        give_pages(page, pages);
                    }
                } else {
                    free_chunk(page, pages);
                }
            }
            chunk = before;
        }
    }
}

/// The bytes that the living owners hold. Tests compare it before and after
/// an owner dies.
#[must_use]
pub fn live_bytes() -> usize {
    LIVE_PAGES.load(Ordering::Relaxed) as usize * PAGE
}

/// For the tests that take many MiB of the region: one at a time.
#[cfg(test)]
pub(crate) static ONE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    /// Objects of 16 bytes that fill more than one chunk (fewer for Miri,
    /// which is slow).
    const MANY: u32 = if cfg!(miri) { 600 } else { 5_000 };

    /// Allocates `n` objects of 16 bytes and writes them full.
    fn fill(heap: &Bump, n: u32) -> Vec<u32> {
        (0..n)
            .map(|i| {
                let h = heap.alloc_bytes(16);
                assert_eq!((raw::load64(h, 0), raw::load64(h, 8)), (0, 0));
                raw::store64(h, 0, u64::from(i) + 1);
                raw::store64(h, 8, u64::MAX);
                h
            })
            .collect()
    }

    /// The size of a step goes over the end of the region, also where the
    /// system keeps all of it for us (macOS).
    #[cfg(all(target_pointer_width = "64", not(miri)))]
    #[test]
    fn the_region_ends_before_the_numbers_of_costs() {
        let last = page_address(LAST - 1);
        for later in [false, true] {
            assert_eq!(region::map(last, 2 * PAGE, later), None);
        }
    }

    #[test]
    fn rewind_gives_the_same_zeroed_memory_again() {
        let heap = Bump::with_owner(7);
        let kept = fill(&heap, 10);
        let mark = heap.mark();
        // In the current chunk, over many chunks, and with a large object.
        let large_bytes = MAX_CHUNK_PAGES as usize * PAGE + 8;
        for n in [3, 3, MANY, MANY, 3] {
            let some = fill(&heap, n);
            let large = heap.alloc_bytes(large_bytes);
            raw::store64(large, large_bytes - 8, 1);
            assert_eq!(owner(large), 7);
            assert!(some.iter().all(|&h| heap.made_after(mark, h)));
            assert!(heap.made_after(mark, large));
            assert!(!kept.iter().any(|&h| heap.made_after(mark, h)));
            heap.rewind(mark);
            let freed = if cfg!(debug_assertions) { FREED } else { 0 };
            assert_eq!(raw::load64(some[0], 0), freed);
            assert_eq!(raw::load64(large, large_bytes - 8), freed);
        }
        // The second time takes the chunks of the first.
        let bytes = heap.bytes();
        fill(&heap, MANY);
        assert_eq!(heap.bytes(), bytes);
        for (i, &h) in kept.iter().enumerate() {
            assert_eq!(raw::load64(h, 0), i as u64 + 1);
        }
    }

    #[test]
    fn a_freed_object_is_zero_when_it_is_used_again() {
        let heap = Bump::new();
        let all = fill(&heap, 3);
        assert!(heap.free_bytes(all[1], 16));
        let freed = if cfg!(debug_assertions) { FREED } else { 0 };
        assert_eq!(raw::load64(all[1], 8), freed);
        let again = heap.reuse(all[1], 16);
        assert_eq!((raw::load64(again, 0), raw::load64(again, 8)), (0, 0));
        // The objects beside it stay.
        for i in [0, 2] {
            assert_eq!(raw::load64(all[i], 0), i as u64 + 1);
        }
    }

    #[test]
    fn rewind_to_an_empty_heap() {
        let heap = Bump::new();
        let mark = heap.mark();
        let first = fill(&heap, MANY);
        heap.rewind(mark);
        assert!(!heap.made_after(mark, first[0]));
        fill(&heap, MANY);
        drop(heap.freeze());
    }

    #[test]
    fn reserve_gives_one_chunk() {
        let heap = Bump::new();
        fill(&heap, 3);
        heap.reserve(16 * MANY as usize);
        let all = fill(&heap, MANY);
        let last = MANY as usize - 1;
        assert_eq!(all[last] - all[0], units(16 * last));
        let bytes = heap.bytes();
        heap.reserve(8);
        assert_eq!(heap.bytes(), bytes);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn freeze_gives_the_unused_pages_back() {
        // The first chunks can be pages that other tests gave back.
        let heap = loop {
            let heap = Bump::with_owner(7);
            heap.reserve(9 * PAGE);
            let end = heap.end.get() / PAGE_UNITS;
            if THREAD_RUN.with(|run| run.next.get()) == end {
                break heap;
            }
            heap.leak();
        };
        let page = fill(&heap, 10)[0] / PAGE_UNITS;
        assert_eq!(owner((page + 1) * PAGE_UNITS), 7);
        let kept = heap.freeze();
        assert_eq!(owner((page + 1) * PAGE_UNITS), 0);
        // The next owner takes the page after the objects, which is zero.
        let next = Bump::with_owner(8);
        assert_eq!(fill(&next, MANY)[0] / PAGE_UNITS, page + 1);
        assert_eq!(owner(page * PAGE_UNITS), 7);
        assert_eq!(raw::load64(page * PAGE_UNITS + HEAD, 0), 1);
        drop(kept);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn freed_neighbors_become_one_range() {
        let mut free = Vec::new();
        for (page, pages) in [(10, 2), (14, 2), (18, 1), (40, 1), (12, 2), (16, 2)] {
            add_range(&mut free, page, pages);
        }
        assert_eq!(free, [(10, 9), (40, 1)]);
    }
}

#[cfg(all(test, target_os = "linux", target_pointer_width = "64", not(miri)))]
mod region_tests {
    use super::*;
    use crate::list::List;

    /// Something else is where the region grows to. The region uses the
    /// space before it, goes on after it, and does not change it. (macOS and
    /// Windows reserve the region, so nothing else can be in it.)
    #[test]
    fn the_region_goes_on_after_other_memory() {
        let _one = ONE_TEST.lock();
        let mapped = REGION.with(|region| region.mapped);
        let other = mapped + STEP + 3 * RUN;
        let at = page_address(other);
        assert_eq!(region::map(at, RUN as usize * PAGE, false), Some(at));
        raw::store64(other * PAGE_UNITS, 0, 7);
        let heap = Bump::new();
        // Each list takes 2 MiB of the region, or pages that another test
        // gave back.
        let items: Vec<u32> = (0..300_000).collect();
        let mut lists: Vec<List<u32>> = Vec::new();
        while REGION.with(|region| region.next) <= other + RUN {
            assert!(lists.len() < 1024, "the region does not go on");
            lists.push(List::new(&heap, &items));
        }
        assert!(lists.iter().all(|list| **list == *items));
        assert_eq!(raw::load64(other * PAGE_UNITS, 0), 7);
        assert_eq!(raw::load64(other * PAGE_UNITS, 8), 0);
    }
}
