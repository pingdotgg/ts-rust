//! The object heap: one reserved region of address space that holds the AST
//! nodes, symbols, types, signatures, lists and names of the process.
//!
//! A handle is a `u32`: the distance from `BASE` in units of 8 bytes. `BASE`
//! is a constant, so a field read of a handle is one machine instruction on
//! x86-64 (`mov eax, [h*8 + BASE + offset]`): no registry, no chunk table and
//! no bounds check. Handles are half the size of a pointer. On wasm32 a
//! handle is the distance in bytes from the nil page, which is a static.
//!
//! Why the field functions are safe to call with any handle:
//! - the whole region is mapped readable and writable (or, where the system
//!   has no lazy commit, every chunk that a `Bump` ever gave out is), and a
//!   guard area follows it, so `BASE + h * 8 + offset` is mapped memory for
//!   each handle that comes from a `Bump`, and for 0. A list element is
//!   inside its list. A stale list handle can give a wrong length, but the
//!   16 GiB after the region have no memory (`GUARD`), so the process stops;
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
use crate::atom::KNOWN_DATA;
use std::cell::Cell;
#[cfg(target_pointer_width = "64")]
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

/// Each object starts at a multiple of this many bytes.
pub const ALIGN: usize = 8;
/// log2 of the bytes of one handle unit: `ALIGN`, so that 32 bits reach 32
/// GiB. On a 32-bit target a handle is a distance in bytes.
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
// PERF: one system call for 16 pages costs less than 16 page faults. A page
// that is read before it is written costs two faults, and the second one
// interrupts all other threads. With 64 pages, the zeros of the last ones
// have left the L2 cache before they are used: a parse with 16 threads took
// 1% to 5% more cycles.
#[cfg(target_pointer_width = "64")]
const FILL: u32 = 16;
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
    region::base().wrapping_add((h as usize) << UNIT_SHIFT)
}

/// The handle of an address. On a 32-bit target it can wrap: the statics
/// have no order.
#[cfg(not(target_pointer_width = "64"))]
pub(crate) fn handle<T>(at: *const T) -> u32 {
    at.expose_provenance().wrapping_sub(region::base()) as u32
}

#[cfg(all(target_pointer_width = "64", not(miri)))]
mod region {
    /// The bytes that a `u32` handle can reach.
    pub const SIZE: usize = 1 << (32 + super::UNIT_SHIFT);
    /// Mapped after the region, so that the last handle plus a field offset
    /// (at most 64 KiB) is mapped too.
    const TAIL: usize = 1 << 16;
    /// Reserved with no access after the tail: a list of 2^32 words that
    /// starts at the last handle ends in it.
    const GUARD: usize = 16 << 30;
    /// The compiler does not start with a smaller region than this.
    const SMALLEST: usize = 256 << 20;

    /// Linux: 1.75 GiB. The static, non-PIE tsc is below it, and its `brk`
    /// heap starts at most 1 GiB after it (32 MiB before Linux 6.9). A signed
    /// 32-bit displacement holds it, so it costs no instruction on x86-64.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const BASE: usize = 7 << 28;
    /// macOS keeps the low 4 GiB for `__PAGEZERO` and the dyld shared cache
    /// from 6 GiB on; Windows has its shared user data below 2 GiB.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const BASE: usize = 16 << 30;

    #[inline(always)]
    pub fn base() -> usize {
        BASE
    }

    /// The pages that `reserve` got.
    static LIMIT: super::AtomicU32 = super::AtomicU32::new(0);

    /// Maps the region: all that a handle can reach, or half of what the
    /// process may map (`ulimit -v`) when that is less.
    pub fn reserve() {
        let mut size = SIZE;
        while size > super::sys::address_limit() / 2
            || !super::sys::reserve(BASE, size + TAIL, GUARD)
        {
            size /= 2;
            if size < SMALLEST {
                super::fail("cannot reserve address space for the compiler heap");
            }
        }
        LIMIT.store((size / super::PAGE) as u32 - 1, super::Ordering::Relaxed);
    }

    /// The pages of the region that a `Bump` can use.
    pub fn pages() -> u32 {
        LIMIT.load(super::Ordering::Relaxed)
    }

    /// Makes `len` bytes at `at` readable and writable zeros.
    pub fn commit(at: usize, len: usize) {
        super::sys::commit(at, len);
    }

    /// The first use of `len` bytes at `at` comes soon.
    pub fn fill(at: usize, len: usize) {
        super::sys::fill(at, len);
    }

    /// Gives the memory of `len` bytes at `at` back. It then reads as zeros.
    pub fn release(at: usize, len: usize) {
        super::sys::release(at, len);
    }

    pub const PAGES: u32 = (SIZE / super::PAGE) as u32 - 1;
}

// wasm32 and other 32-bit targets: the region is a set of blocks of the
// global allocator (`take_pages`), and the base is the nil page.
#[cfg(not(target_pointer_width = "64"))]
mod region {
    use super::{AtomicU64, PAGE};

    #[repr(align(4096))]
    struct NilPage([AtomicU64; PAGE / 8]);

    /// A read of the address 0 is undefined behavior, also on wasm32.
    static NIL_PAGE: NilPage = NilPage([const { AtomicU64::new(0) }; PAGE / 8]);

    #[inline(always)]
    pub fn base() -> usize {
        NIL_PAGE.0.as_ptr().expose_provenance()
    }
}

// Miri: the region is one block of the global allocator.
#[cfg(all(target_pointer_width = "64", miri))]
mod region {
    #[cfg(miri)]
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(miri)]
    static BLOCK: AtomicUsize = AtomicUsize::new(0);
    pub const PAGES: u32 = 4096;

    pub fn pages() -> u32 {
        PAGES
    }

    #[inline(always)]
    pub fn base() -> usize {
        BLOCK.load(Ordering::Relaxed)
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

    pub fn commit(_at: usize, _len: usize) {}

    pub fn fill(_at: usize, _len: usize) {}

    pub fn release(at: usize, len: usize) {
        // SAFETY: `at..at + len` is a chunk that `take_pages` gave out, so it
        // is live memory, and its `Bump` is being dropped.
        #[allow(unsafe_code)]
        unsafe {
            std::ptr::with_exposed_provenance_mut::<u8>(at).write_bytes(0, len);
        }
    }
}

#[cfg(all(unix, all(target_pointer_width = "64", not(miri))))]
mod sys {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const FLAGS: libc::c_int =
        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_FIXED_NOREPLACE;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const FLAGS: libc::c_int = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;

    /// True when the region is mapped without access, so chunks need `commit`.
    static LAZY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    fn map(at: usize, len: usize, prot: libc::c_int) -> bool {
        // SAFETY: a new anonymous private mapping at a free address. The
        // flags do not let it replace a mapping (Linux: NOREPLACE; else the
        // address is only a hint, and the result is checked).
        #[allow(unsafe_code)]
        let p = unsafe {
            libc::mmap(
                std::ptr::without_provenance_mut(at),
                len,
                prot,
                FLAGS,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return false;
        }
        if p.expose_provenance() != at {
            // SAFETY: `p` is the mapping made just now, which nothing uses.
            #[allow(unsafe_code)]
            unsafe {
                libc::munmap(p, len);
            }
            return false;
        }
        true
    }

    /// The address space that the process may map (`ulimit -v`).
    pub fn address_limit() -> usize {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a valid place for the result.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::getrlimit(libc::RLIMIT_AS, &raw mut limit) };
        if rc != 0 || limit.rlim_cur == libc::RLIM_INFINITY {
            return usize::MAX;
        }
        usize::try_from(limit.rlim_cur).unwrap_or(usize::MAX)
    }

    /// Maps `len` bytes at `at`, or returns false.
    pub fn reserve(at: usize, len: usize, guard: usize) -> bool {
        if !map(at, len, libc::PROT_READ | libc::PROT_WRITE) {
            // `vm.overcommit_memory = 2` counts writable private memory.
            if !map(at, len, libc::PROT_NONE) {
                return false;
            }
            LAZY.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // Without the guard only a stale handle is worse, so it can fail.
        // It does not take address space that the process may need.
        if address_limit() == usize::MAX {
            map(at + len, guard, libc::PROT_NONE);
        }
        true
    }

    pub fn commit(at: usize, len: usize) {
        if !LAZY.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // SAFETY: the range is inside the region that `reserve` mapped.
        #[allow(unsafe_code)]
        let rc = unsafe {
            libc::mprotect(
                std::ptr::with_exposed_provenance_mut(at),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
            )
        };
        if rc != 0 {
            super::fail("out of memory");
        }
    }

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

    pub fn release(at: usize, len: usize) {
        // Linux: MADV_DONTNEED drops the pages of a private mapping, and the
        // next read gives zeros. Elsewhere it is only a hint, so write zeros.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: the range is one chunk inside the region, and the `Bump`
        // that owned it is being dropped.
        #[allow(unsafe_code)]
        let done = unsafe {
            libc::madvise(
                std::ptr::with_exposed_provenance_mut(at),
                len,
                libc::MADV_DONTNEED,
            ) == 0
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let done = false;
        if !done {
            // SAFETY: as above.
            #[allow(unsafe_code)]
            unsafe {
                std::ptr::with_exposed_provenance_mut::<u8>(at).write_bytes(0, len);
            }
        }
    }
}

#[cfg(all(windows, all(target_pointer_width = "64", not(miri))))]
mod sys {
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_DECOMMIT: u32 = 0x4000;
    const PAGE_READWRITE: u32 = 4;

    #[allow(unsafe_code)]
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(at: *mut u8, len: usize, kind: u32, protect: u32) -> *mut u8;
        fn VirtualFree(at: *mut u8, len: usize, kind: u32) -> i32;
    }

    pub fn address_limit() -> usize {
        usize::MAX
    }

    /// Reserves `len` bytes at `at`, or returns false.
    pub fn reserve(at: usize, len: usize, guard: usize) -> bool {
        // SAFETY: reserves free address space at `at`, or fails.
        #[allow(unsafe_code)]
        let p = unsafe {
            VirtualAlloc(
                std::ptr::without_provenance_mut(at),
                len + guard,
                MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        p.expose_provenance() == at
    }

    pub fn commit(at: usize, len: usize) {
        // SAFETY: the range is inside the region that `reserve` reserved.
        #[allow(unsafe_code)]
        let p = unsafe {
            VirtualAlloc(
                std::ptr::with_exposed_provenance_mut(at),
                len,
                MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        if p.is_null() {
            super::fail("out of memory");
        }
    }

    pub fn fill(_at: usize, _len: usize) {}

    pub fn release(at: usize, len: usize) {
        // SAFETY: the range is one chunk inside the region, and the `Bump`
        // that owned it is being dropped. It is committed again at once, so
        // a stale handle still reads zeros.
        #[allow(unsafe_code)]
        unsafe {
            VirtualFree(std::ptr::with_exposed_provenance_mut(at), len, MEM_DECOMMIT);
        }
        commit(at, len);
    }
}

#[cold]
#[inline(never)]
fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::abort()
}

// ── Region setup ──────────────────────────────────────────────────────

/// Maps the region and its nil page. It runs before `main` (`INIT`), so a
/// nil handle can be read at any time. A 32-bit target needs no start: the
/// nil page is a static.
#[cfg(target_pointer_width = "64")]
extern "C" fn init() {
    region::reserve();
    let nil = region_pages(1 + OWNER_PAGES + KNOWN_PAGES);
    debug_assert_eq!(nil, 0, "the nil page is the first page");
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

/// The next page of the region that no thread has taken.
#[cfg(target_pointer_width = "64")]
static NEXT_PAGE: AtomicU32 = AtomicU32::new(0);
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
        let (next, end) = (self.next.get(), self.end.replace(0));
        self.next.set(0);
        if next < end
            && let Ok(mut free) = FREE.lock()
        {
            add_range(&mut free, next, end - next);
        }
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

/// `n` pages of `FREE`.
#[cfg(target_pointer_width = "64")]
fn free_pages(n: u32) -> Option<u32> {
    let mut free = FREE.lock().ok()?;
    let i = free.iter().position(|&(_, pages)| pages >= n)?;
    let (page, pages) = free[i];
    if pages == n {
        free.remove(i);
    } else {
        free[i] = (page + n, pages - n);
    }
    Some(page)
}

/// `n` new pages of the region. The first one is at a multiple of `RUN`.
#[cfg(target_pointer_width = "64")]
fn region_pages(n: u32) -> u32 {
    let page = NEXT_PAGE.fetch_add(n.next_multiple_of(RUN), Ordering::Relaxed);
    if page.checked_add(n).is_none_or(|end| end > region::pages()) {
        fail("out of memory: the compiler heap is full");
    }
    region::commit(page_address(page), n as usize * PAGE);
    let steps = page.div_ceil(STEP)..(page + n).div_ceil(STEP);
    if !steps.is_empty() {
        ask_huge_pages(steps);
    }
    page
}

/// The region asks for huge pages in steps of this many pages (32 MiB).
#[cfg(target_pointer_width = "64")]
const STEP: u32 = 16 * RUN;

#[cfg(target_pointer_width = "64")]
fn ask_huge_pages(steps: std::ops::Range<u32>) {
    let first = page_address(steps.start * STEP);
    crate::thp::grow(
        std::ptr::with_exposed_provenance_mut(first),
        steps.len() * STEP as usize * PAGE,
    );
}

/// `thp::start` made its choice: asks for the part that is in use already.
#[cfg(target_os = "linux")]
pub(crate) fn started() {
    #[cfg(target_pointer_width = "64")]
    ask_huge_pages(0..NEXT_PAGE.load(Ordering::Relaxed).div_ceil(STEP));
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
            fail("out of memory");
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
            .or_else(|| free_pages(n))
            .unwrap_or_else(|| region_pages(n));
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

fn chunk_end(chunk: u32) -> u32 {
    chunk + raw::load32(chunk, 4) * PAGE_UNITS
}

/// Writes zeros to the units from `from` to `to`.
fn zero(from: u32, to: u32) {
    for h in (from..to).step_by(units(ALIGN) as usize) {
        raw::store64(h, 0, 0);
    }
}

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
    /// Chunks of zeros that `rewind` took back, for the next `grow`.
    spare: Cell<u32>,
    /// The pages of all chunks.
    pages: Cell<u32>,
    owner: u32,
}

/// A point in the allocation of a `Bump` (`Bump::mark`).
#[derive(Clone, Copy)]
pub struct Mark {
    next: u32,
    end: u32,
    chunks: u32,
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
            owner,
        }
    }

    /// The owner of the objects (`with_owner`), or 0.
    #[inline(always)]
    #[must_use]
    pub const fn owner(&self) -> u32 {
        self.owner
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
        let (first, end) = self.add_chunk(units);
        // Keep the chunk that has more room left.
        if end - (first + units) >= self.end.get() - self.next.get() {
            self.next.set(first + units);
            self.end.set(end);
        }
        first
    }

    /// Takes a chunk with room for `units`. Returns its first free unit and
    /// its end.
    fn add_chunk(&self, units: u32) -> (u32, u32) {
        let need = (units + HEAD).div_ceil(PAGE_UNITS);
        let chunk = self.take_spare(need).unwrap_or_else(|| {
            // A new chunk is a quarter of what the owner has, so a small file
            // takes one page and a checker takes large chunks.
            let pages = need.max((self.pages.get() / 4).min(MAX_CHUNK_PAGES));
            let chunk = take_pages(pages);
            if self.owner != 0 {
                set_owner(chunk / PAGE_UNITS, pages, self.owner);
            }
            raw::store32(chunk, 4, pages);
            self.pages.set(self.pages.get() + pages);
            chunk
        });
        raw::store32(chunk, 0, self.chunks.get());
        self.chunks.set(chunk);
        (chunk + HEAD, chunk_end(chunk))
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
        let units = units(bytes);
        if units > self.end.get() - self.next.get() {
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
        }
    }

    /// True when object `h` was made in this `Bump` after `mark`.
    #[must_use]
    pub fn made_after(&self, mark: Mark, h: u32) -> bool {
        let mut chunk = self.chunks.get();
        while chunk != mark.chunks {
            if (chunk..chunk_end(chunk)).contains(&h) {
                return true;
            }
            chunk = raw::load32(chunk, 0);
        }
        (mark.next..mark.end).contains(&h)
    }

    /// Frees the objects made after `mark`. Nothing may use them: their
    /// memory is zero again, and the next objects take it. The marks after
    /// `mark` end too.
    pub fn rewind(&self, mark: Mark) {
        // The part of a chunk that can have objects. Only the current chunk
        // knows where they end.
        let used_end = |end: u32| {
            if end == self.end.get() {
                self.next.get()
            } else {
                end
            }
        };
        while self.chunks.get() != mark.chunks {
            let chunk = self.chunks.get();
            zero(chunk + HEAD, used_end(chunk_end(chunk)));
            self.chunks.set(raw::load32(chunk, 0));
            raw::store32(chunk, 0, self.spare.get());
            self.spare.set(chunk);
        }
        zero(mark.next, used_end(mark.end));
        self.next.set(mark.next);
        self.end.set(mark.end);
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
            owner: self.owner,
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
        if chunk == NIL || chunk_end(chunk) != self.end.get() {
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
        if taken != Ok(true)
            && let Ok(mut free) = FREE.lock()
        {
            add_range(&mut free, page, unused);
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
            });
        }
    }
}

impl std::fmt::Debug for Pages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pages({})", self.owner)
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        let mut chunk = self.chunks;
        while chunk != NIL {
            let (before, pages) = (raw::load32(chunk, 0), raw::load32(chunk, 4));
            let at = address(chunk);
            if self.owner != 0 {
                set_owner(chunk / PAGE_UNITS, pages, 0);
            }
            LIVE_PAGES.fetch_sub(pages, Ordering::Relaxed);
            #[cfg(not(target_pointer_width = "64"))]
            {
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
                region::release(at, pages as usize * PAGE);
                if let Ok(mut free) = FREE.lock() {
                    add_range(&mut free, chunk / PAGE_UNITS, pages);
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
            assert_eq!(raw::load64(some[0], 0), 0);
            assert_eq!(raw::load64(large, large_bytes - 8), 0);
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
