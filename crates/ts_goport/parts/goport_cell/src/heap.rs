//! The object heap: one region of addresses with a fixed start. It holds the
//! AST nodes, symbols, types, signatures, lists and names of the process.
//!
//! A handle is a `u32`: the distance from `BASE` in units of 8 bytes. `BASE`
//! is a constant, so a field read of a handle is one machine instruction on
//! x86-64 (`mov eax, [h*8 + BASE + offset]`): no registry, no chunk table and
//! no bounds check. Handles are half the size of a pointer. On wasm32 a
//! handle is the address itself, and a field read is one `i32.load`.
//!
//! Why the field functions are safe to call with any handle:
//! - every chunk that a `Bump` ever gave out is mapped readable and writable,
//!   and so are the 64 KiB after it (`TAIL`), so `BASE + h * 8 + offset` is
//!   mapped memory for each handle that comes from a `Bump`, and for 0. A
//!   list element is inside its list. A stale list handle can give a wrong
//!   length, but nothing is mapped after the used part of the region up to
//!   16 GiB after its end (`GUARD`), so the process stops;
//! - memory of the region is never unmapped. A freed chunk (`Bump::drop`)
//!   reads as zeros and is then used again, so a stale handle reads zeros or
//!   the data of another object: a logic error, not undefined behavior;
//! - each field access is one atomic operation of the field's size, so two
//!   threads never race. `Relaxed` is a plain `mov` or `ldr`.
//!
//! Handle 0 is Go `nil`. It reads as zeros: all flags 0, all handles nil.
//! `EMPTY` is the empty list and the empty string that is not nil.

// PERF: a field access is one instruction, so it is always inlined. A handle
// has 32 bits by design (`region::PAGES`).
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

#[cfg(target_pointer_width = "64")]
use crate::{alloc::Shared, atom::KNOWN_DATA};
use std::cell::Cell;
#[cfg(target_pointer_width = "64")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

/// Each object starts at a multiple of this many bytes.
pub const ALIGN: usize = 8;
/// log2 of the bytes of one handle unit: `ALIGN`, so that 32 bits reach 32
/// GiB. On a 32-bit target a handle is the address itself.
#[cfg(target_pointer_width = "64")]
const UNIT_SHIFT: u32 = 3;
#[cfg(not(target_pointer_width = "64"))]
const UNIT_SHIFT: u32 = 0;
/// The smallest chunk that a `Bump` takes from the region.
const PAGE: usize = 4096;
const PAGE_UNITS: u32 = units(PAGE);
/// The largest chunk that a `Bump` takes when it does not need more.
const MAX_CHUNK_PAGES: u32 = 32;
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
// PERF: one system call for 64 pages costs less than 64 page faults. A page
// that is read before it is written costs two faults, and the second one
// interrupts all other threads.
#[cfg(target_pointer_width = "64")]
const FILL: u32 = 64;
/// Go `nil`.
pub const NIL: u32 = 0;
/// An empty list or string that is not nil: its length word is 0.
pub const EMPTY: u32 = units(ALIGN);

/// The handle units of an object of `bytes` bytes.
#[inline(always)]
#[must_use]
pub const fn units(bytes: usize) -> u32 {
    (bytes.next_multiple_of(ALIGN) >> UNIT_SHIFT) as u32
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

#[cfg(all(target_pointer_width = "64", not(miri)))]
mod region {
    use crate::sys;
    use std::ops::Range;

    /// The bytes that a `u32` handle can reach.
    pub const SIZE: usize = 1 << (32 + super::UNIT_SHIFT);
    /// Nothing is mapped here after the region: a list of 2^32 words that
    /// starts at the last handle ends in it. macOS on arm64 keeps the last
    /// GiB before 64 GiB for its commpage, which nothing can write.
    const GUARD: usize = if cfg!(target_vendor = "apple") {
        15 << 30
    } else {
        16 << 30
    };

    /// Linux: 1 GiB. The static, non-PIE tsc is below it, and nothing uses
    /// the `brk` heap after it. A 32-bit displacement holds it, so it costs
    /// no instruction on x86-64.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const BASE: usize = 1 << 30;
    /// Windows: 16 TiB and 16 GiB. High-entropy ASLR puts stacks, heaps and
    /// mapped files at a random place in the first TiB, and images near 128
    /// TiB. Without a bit that a handle also has, the compiler takes more
    /// instructions for a field on arm64.
    #[cfg(windows)]
    pub const BASE: usize = (16 << 40) + (16 << 30);
    /// macOS: 16 GiB. The low 4 GiB are `__PAGEZERO`, and on arm64 the dyld
    /// shared cache has 6 to 12 GiB.
    #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
    pub const BASE: usize = 16 << 30;

    #[inline(always)]
    pub fn base() -> usize {
        BASE
    }

    pub fn reserve() {
        sys::reserve(BASE, SIZE, GUARD);
    }

    /// Maps `len` bytes of zeros at `at`, or with `later`, a number of steps
    /// after it when something else is there. Returns the address.
    pub fn map(at: usize, len: usize, later: bool) -> Option<usize> {
        let end = if later { usize::MAX } else { at + len };
        let step = super::STEP as usize * super::PAGE;
        sys::map(at, len, step, end.min(BASE + SIZE))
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
        // On macOS, a new mapping for each chunk costs more than the zeros.
        let zeros = if keep || cfg!(target_vendor = "apple") {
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

// wasm32, other 32-bit targets and Miri: the region is a set of blocks of
// the global allocator. Handles stay `address / 8` from a base of 0 (Miri:
// from the start of one block).
#[cfg(any(not(target_pointer_width = "64"), miri))]
mod region {
    #[cfg(miri)]
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(miri)]
    static BLOCK: AtomicUsize = AtomicUsize::new(0);
    #[cfg(miri)]
    pub const PAGES: u32 = 4096;

    #[cfg(miri)]
    #[inline(always)]
    pub fn base() -> usize {
        BLOCK.load(Ordering::Relaxed)
    }
    #[cfg(not(miri))]
    #[inline(always)]
    pub fn base() -> usize {
        0
    }

    #[cfg(miri)]
    pub fn reserve() {
        let layout = std::alloc::Layout::from_size_align(PAGES as usize * super::PAGE, super::PAGE)
            .expect("layout");
        // SAFETY: the layout has a nonzero size.
        #[allow(unsafe_code)]
        let block = unsafe { std::alloc::alloc_zeroed(layout) };
        BLOCK.store(block.expose_provenance(), Ordering::Relaxed);
    }

    #[cfg(miri)]
    pub fn map(at: usize, len: usize, _later: bool) -> Option<usize> {
        (at + len <= base() + PAGES as usize * super::PAGE).then_some(at)
    }
    #[cfg(miri)]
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

#[cold]
#[inline(never)]
fn fail(message: &dyn std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    std::process::abort()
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
        std::process::abort();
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

/// Maps the region and its nil page. It runs before `main` (`INIT`), so a
/// nil handle can be read at any time. A 32-bit target needs no start: the
/// address 0 is memory that nothing uses.
#[cfg(target_pointer_width = "64")]
extern "C" fn init() {
    #[cfg(target_os = "linux")]
    crate::thp::before_main();
    region::reserve();
    if region_pages(1 + OWNER_PAGES + KNOWN_PAGES) != 0 {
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
pub(crate) const KNOWN_AT: u32 = (1 + OWNER_PAGES) * PAGE_UNITS;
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
/// the region, after the nil page. The system gives memory only to the part
/// that is written.
#[cfg(target_pointer_width = "64")]
const OWNERS: u32 = PAGE_UNITS;
#[cfg(target_pointer_width = "64")]
const OWNER_PAGES: u32 = (region::PAGES as usize * 4).div_ceil(PAGE) as u32;

#[cfg(target_pointer_width = "64")]
#[inline(always)]
fn owner_slot(page: u32) -> (u32, usize) {
    (OWNERS, page as usize * 4)
}
/// 32-bit targets: tables of 1024 pages, made on first use.
#[cfg(not(target_pointer_width = "64"))]
static OWNERS: [AtomicU32; 1024] = [const { AtomicU32::new(NIL) }; 1024];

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
    let (at, offset) = owner_slot(h / PAGE_UNITS);
    raw::load32(at, offset)
}

fn set_owner(first_page: u32, pages: u32, owner: u32) {
    for page in first_page..first_page + pages {
        #[cfg(not(target_pointer_width = "64"))]
        if OWNERS[(page >> 10) as usize].load(Ordering::Relaxed) == NIL {
            OWNERS[(page >> 10) as usize].store(take_pages(1), Ordering::Relaxed);
        }
        let (at, offset) = owner_slot(page);
        raw::store32(at, offset, owner);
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
static REGION: Shared<Region> = Shared::new(Region { next: 0, mapped: 0 });
/// The pages of all living chunks.
static LIVE_PAGES: AtomicU32 = AtomicU32::new(0);
/// Zeroed pages that no `Bump` has: (first page, pages). They come from
/// dropped `Bump`s and from the ends of runs.
#[cfg(target_pointer_width = "64")]
static FREE: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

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
    /// `n` pages, at most `MAX_CHUNK_PAGES`.
    fn take(&self, n: u32) -> u32 {
        if self.end.get() - self.next.get() < n {
            if let Some(page) = free_pages(n) {
                return page;
            }
            self.give_back();
            let first = region_pages(RUN);
            self.next.set(first);
            self.fill.set(first);
            self.end.set(first + RUN);
        }
        let page = self.next.get();
        let next = page + n;
        self.next.set(next);
        let fill = self.fill.get();
        if next > fill {
            // `fill` and `end` are multiples of `FILL`.
            let to = next.next_multiple_of(FILL);
            region::fill(page_address(fill), (to - fill) as usize * PAGE);
            self.fill.set(to);
        }
        page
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
        free.push((page, n));
    }
}

/// `n` pages of `FREE`.
#[cfg(target_pointer_width = "64")]
fn free_pages(n: u32) -> Option<u32> {
    let mut free = FREE.lock().ok()?;
    let i = free.iter().rposition(|&(_, pages)| pages >= n)?;
    let (page, pages) = free[i];
    if pages == n {
        free.swap_remove(i);
    } else {
        free[i] = (page + n, pages - n);
    }
    // They can be pages without memory. So `KEPT` can be too small, by as
    // much as the living owners have. Only this makes it smaller, and only
    // one thread has the lock.
    let kept = KEPT.load(Ordering::Relaxed);
    KEPT.fetch_sub(kept.min(n), Ordering::Relaxed);
    Some(page)
}

/// The pages of a chunk that nothing uses go to `FREE`, as zeros.
#[cfg(target_pointer_width = "64")]
fn free_chunk(page: u32, n: u32) {
    // Threads that do this at the same time can keep a bit more.
    let keep = KEPT.load(Ordering::Relaxed) + n <= KEEP;
    if keep {
        KEPT.fetch_add(n, Ordering::Relaxed);
    }
    region::release(page_address(page), n as usize * PAGE, keep);
    give_pages(page, n);
}

/// The region grows by this many pages (32 MiB). Windows counts them as
/// memory in use.
#[cfg(target_pointer_width = "64")]
const STEP: u32 = if cfg!(windows) { RUN } else { 16 * RUN };
/// The pages (64 KiB) after the last one that a thread took are mapped too.
/// So an object can be read as a larger kind, which gives a wrong value.
#[cfg(target_pointer_width = "64")]
const TAIL: u32 = 16;

/// `n` new pages of the region. The first one is at a multiple of `RUN`.
#[cfg(target_pointer_width = "64")]
fn region_pages(n: u32) -> u32 {
    let n = n.next_multiple_of(RUN);
    REGION.with(|region| {
        if region.mapped - region.next < n + TAIL {
            region.grow(n + TAIL);
        }
        region.next += n;
        region.next - n
    })
}

#[cfg(target_pointer_width = "64")]
impl Region {
    /// Maps at least `n` more pages.
    fn grow(&mut self, n: u32) {
        if n > region::PAGES - self.mapped {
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
                // Go on after it.
                give_pages(self.next, self.mapped - self.next);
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
        let first = std::ptr::with_exposed_provenance_mut(page_address(0));
        crate::thp::grow(first, region.mapped as usize * PAGE);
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
        (p.expose_provenance() >> UNIT_SHIFT) as u32
    }
    #[cfg(target_pointer_width = "64")]
    {
        // `INIT` must be linked wherever a `Bump` is used.
        std::hint::black_box(&INIT);
        let page = if n <= MAX_CHUNK_PAGES {
            // A thread that ends has no `THREAD_RUN`.
            THREAD_RUN
                .try_with(|run| run.take(n))
                .unwrap_or_else(|_| free_pages(n).unwrap_or_else(|| region_pages(n)))
        } else {
            region_pages(n)
        };
        page * PAGE_UNITS
    }
}

// ── Field access ──────────────────────────────────────────────────────

/// Field access by handle and byte offset. Use it only through the types
/// that `heap_struct!` makes. The module doc says why it is safe.
#[doc(hidden)]
pub mod raw {
    use super::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, EMPTY, Ordering, address};

    macro_rules! access {
        ($atomic:ty, $int:ty, $at:ident, $load:ident, $store:ident) => {
            #[inline(always)]
            fn $at(h: u32, offset: usize) -> &'static $atomic {
                debug_assert!(offset.is_multiple_of(size_of::<$int>()));
                // SAFETY: the module doc. The address is aligned: an object
                // is at a multiple of 8 bytes, and each caller passes a
                // multiple of the field size (`heap_struct!` checks it).
                #[allow(unsafe_code)]
                unsafe {
                    &*std::ptr::with_exposed_provenance::<$atomic>(address(h) + offset)
                }
            }
            #[inline(always)]
            #[must_use]
            pub fn $load(h: u32, offset: usize) -> $int {
                $at(h, offset).load(Ordering::Relaxed)
            }
            #[inline(always)]
            pub fn $store(h: u32, offset: usize, value: $int) {
                debug_assert!(h > EMPTY, "write to a nil object");
                $at(h, offset).store(value, Ordering::Relaxed);
            }
        };
    }
    access!(AtomicU8, u8, at8, load8, store8);
    access!(AtomicU16, u16, at16, load16, store16);
    access!(AtomicU32, u32, at32, load32, store32);
    access!(AtomicU64, u64, at64, load64, store64);

    /// The value of a field that another thread can publish (`publish32`):
    /// when it is not 0, everything it refers to is visible.
    #[inline(always)]
    #[must_use]
    pub fn load32_acquire(h: u32, offset: usize) -> u32 {
        at32(h, offset).load(Ordering::Acquire)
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

    /// Sets `bits` in a word that other threads can change too.
    #[inline(always)]
    pub fn or32(h: u32, offset: usize, bits: u32) {
        debug_assert!(h > EMPTY, "write to a nil object");
        at32(h, offset).fetch_or(bits, Ordering::Relaxed);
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
        // They do not change while the owner lives: `List::push` writes only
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
const HEAD: u32 = units(8);

/// The memory of an owner that allocates no more (`Bump::freeze`). Threads
/// can share it. Dropping it frees the objects, as with `Bump`.
#[derive(Default)]
pub struct Pages {
    /// The newest chunk (see `HEAD`).
    chunks: u32,
    owner: u32,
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
    /// The pages of all chunks.
    pages: Cell<u32>,
    owner: u32,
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
            pages: Cell::new(0),
            owner,
        }
    }

    /// `units` units of zeros. Returns their handle.
    #[inline(always)]
    pub fn alloc(&self, units: u32) -> u32 {
        let h = self.next.get();
        if units > self.end.get() - h {
            return self.grow(units);
        }
        self.next.set(h + units);
        h
    }

    /// `alloc` for an object of `bytes` bytes.
    #[inline(always)]
    pub fn alloc_bytes(&self, bytes: usize) -> u32 {
        self.alloc(units(bytes))
    }

    #[cold]
    #[inline(never)]
    fn grow(&self, units: u32) -> u32 {
        let need = (units + HEAD).div_ceil(PAGE_UNITS);
        // A new chunk is a quarter of what the owner has, so a small file
        // takes one page and a checker takes large chunks.
        let pages = need.max((self.pages.get() / 4).min(MAX_CHUNK_PAGES));
        let chunk = take_pages(pages);
        if self.owner != 0 {
            set_owner(chunk / PAGE_UNITS, pages, self.owner);
        }
        raw::store32(chunk, 0, self.chunks.get());
        raw::store32(chunk, 4, pages);
        self.chunks.set(chunk);
        self.pages.set(self.pages.get() + pages);
        let first = chunk + HEAD;
        let end = chunk + pages * PAGE_UNITS;
        // Keep the chunk that has more room left.
        if end - (first + units) >= self.end.get() - self.next.get() {
            self.next.set(first + units);
            self.end.set(end);
        }
        first
    }

    /// The bytes that this owner holds.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.pages.get() as usize * PAGE
    }

    /// Keeps the objects until the process ends.
    pub fn leak(self) {
        std::mem::forget(self);
    }

    /// Ends the allocation. The result owns the objects.
    #[must_use]
    pub fn freeze(self) -> Pages {
        Pages {
            chunks: self.chunks.replace(NIL),
            owner: self.owner,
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
        drop(Pages {
            chunks: self.chunks.get(),
            owner: self.owner,
        });
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        let mut chunk = self.chunks;
        while chunk != NIL {
            let (before, pages) = (raw::load32(chunk, 0), raw::load32(chunk, 4));
            if self.owner != 0 {
                set_owner(chunk / PAGE_UNITS, pages, 0);
            }
            LIVE_PAGES.fetch_sub(pages, Ordering::Relaxed);
            #[cfg(not(target_pointer_width = "64"))]
            {
                let at = address(chunk);
                region::release(at, pages as usize * PAGE, true);
                let layout = std::alloc::Layout::from_size_align(pages as usize * PAGE, PAGE)
                    .expect("chunk layout");
                // SAFETY: `take_pages` allocated the chunk with this layout.
                // wasm32 is single-threaded, and the owner is dead.
                #[allow(unsafe_code)]
                unsafe {
                    std::alloc::dealloc(std::ptr::with_exposed_provenance_mut(at), layout);
                }
            }
            #[cfg(target_pointer_width = "64")]
            free_chunk(chunk / PAGE_UNITS, pages);
            chunk = before;
        }
    }
}

/// The bytes that the living owners hold.
#[must_use]
pub fn live_bytes() -> usize {
    LIVE_PAGES.load(Ordering::Relaxed) as usize * PAGE
}

/// A test that looks at freed memory runs alone: another one could use it.
#[cfg(test)]
pub(crate) static ONE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, target_os = "linux", target_pointer_width = "64", not(miri)))]
mod tests {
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
        // Each list takes 2 MiB of the region.
        let items: Vec<u32> = (0..300_000).collect();
        let lists: Vec<_> = (0..64).map(|_| List::new(&heap, &items)).collect();
        assert!(lists.iter().all(|list| **list == *items));
        assert!(REGION.with(|region| region.next) > other + RUN);
        assert_eq!(raw::load64(other * PAGE_UNITS, 0), 7);
        assert_eq!(raw::load64(other * PAGE_UNITS, 8), 0);
    }
}
