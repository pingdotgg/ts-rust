//! Memory of the system for the object heap (`heap.rs`) and the global
//! allocator (`alloc.rs`). Each has one range of addresses with a fixed
//! start.
//!
//! A range grows in steps, when the program needs them (`map`). So the
//! process has no address space that it does not use: it runs under
//! `ulimit -v` and with `vm.overcommit_memory = 2`, and a core file is as
//! large as the memory in use. When something else is in a range (a debugger,
//! a library), the range goes on after it. `AddressSanitizer` cannot run: its
//! shadow memory has all addresses of the allocator.
//!
//! Linux puts other mappings near the stack, far from both ranges. macOS and
//! Windows use low addresses first. There both ranges are at 1 TiB or more,
//! and the object heap reserves its range at the start (`reserve`).

#![allow(unsafe_code)]

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[cfg(target_os = "linux")]
pub use os::can_map;
#[cfg(windows)]
pub use os::is_ending;
pub use os::{map, purge, reserve};

/// The start and the end of the range that `reserve` got.
static RESERVED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

fn is_reserved(at: usize, len: usize) -> bool {
    let [start, end] = &RESERVED;
    start.load(Relaxed) <= at && at + len <= end.load(Relaxed)
}

fn set_reserved(at: usize, len: usize) {
    let [start, end] = &RESERVED;
    start.store(at, Relaxed);
    end.store(at + len, Relaxed);
}

#[cfg(unix)]
mod os {
    use super::{is_reserved, set_reserved};
    use std::ops::Range;

    const READ_WRITE: libc::c_int = libc::PROT_READ | libc::PROT_WRITE;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    const FLAGS: libc::c_int =
        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_FIXED_NOREPLACE;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const FLAGS: libc::c_int = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;

    fn mmap(at: usize, len: usize, access: libc::c_int, flags: libc::c_int) -> *mut libc::c_void {
        // SAFETY: a new private mapping. The flags do not let it replace one
        // (NOREPLACE; before Linux 4.17, without it and elsewhere, the address
        // is only a wish, and the mapping can be at another place).
        unsafe {
            libc::mmap(
                std::ptr::without_provenance_mut(at),
                len,
                access,
                flags,
                -1,
                0,
            )
        }
    }

    /// Maps new pages at `at`. Returns false when something else is there,
    /// and `None` when the system gives no memory.
    fn map_at(at: usize, len: usize, access: libc::c_int) -> Option<bool> {
        let p = mmap(at, len, access, FLAGS);
        // A sandbox or an emulator can refuse a flag that it does not know.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let p = if p == libc::MAP_FAILED && !matches!(error(), Some(libc::EEXIST | libc::ENOMEM)) {
            mmap(at, len, access, FLAGS & !libc::MAP_FIXED_NOREPLACE)
        } else {
            p
        };
        if p == libc::MAP_FAILED {
            return (error() == Some(libc::EEXIST)).then_some(false);
        }
        if p.expose_provenance() != at {
            // SAFETY: the mapping made just now. Nothing uses it.
            unsafe { libc::munmap(p, len) };
            return Some(false);
        }
        Some(true)
    }

    fn error() -> Option<i32> {
        std::io::Error::last_os_error().raw_os_error()
    }

    /// Whether the system gives one mapping of `len` bytes that it counts as
    /// used, as it does with a thread stack.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn can_map(len: usize) -> bool {
        let p = mmap(0, len, READ_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS);
        // SAFETY: the mapping made just now. Nothing uses it.
        p != libc::MAP_FAILED && unsafe { libc::munmap(p, len) } == 0
    }

    /// Maps `len` bytes of zeros at `at`, or when something else is there, a
    /// multiple of `step` bytes later, but before `end`. Returns the address.
    /// `None` when there is no memory.
    pub fn map(mut at: usize, len: usize, step: usize, end: usize) -> Option<usize> {
        if is_reserved(at, len) {
            return Some(at);
        }
        while at + len <= end {
            if map_at(at, len, READ_WRITE)? {
                return Some(at);
            }
            at += step;
        }
        None
    }

    /// Keeps `len` bytes at `at` for `map`, and `guard` bytes after them that
    /// nothing can use. When it fails, `map` still works.
    pub fn reserve(at: usize, len: usize, guard: usize) {
        if cfg!(target_vendor = "apple") && map_at(at, len, READ_WRITE) == Some(true) {
            set_reserved(at, len);
            map_at(at + len, guard, libc::PROT_NONE);
        }
    }

    /// Gives the memory of a range back to the system, as far as it has whole
    /// pages. Returns the part that now reads as zeros.
    ///
    /// # Safety
    ///
    /// The range is from `map`, and nothing needs what is in it.
    pub unsafe fn purge(at: usize, len: usize) -> Range<usize> {
        // SAFETY: a plain call.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        // Linux on arm64 also has pages of 16 and 64 KiB. (No division: it
        // can panic, and `free` must not.)
        let mask = usize::try_from(page).unwrap_or(64 << 10) - 1;
        let (first, end) = ((at + mask) & !mask, (at + len) & !mask);
        // SAFETY: whole pages of the range.
        if first < end && unsafe { give_back(first, end - first) } {
            first..end
        } else {
            at..at
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe fn give_back(at: usize, len: usize) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        /// It gave zeros before.
        static WORKS: AtomicBool = AtomicBool::new(false);
        let first = std::ptr::with_exposed_provenance_mut::<u8>(at);
        // PERF: only until it works once. The look at the first page costs a
        // page fault.
        let check = !WORKS.load(Relaxed);
        // SAFETY: as `purge`.
        unsafe {
            if check {
                first.write_volatile(1);
            }
            if libc::madvise(first.cast(), len, libc::MADV_DONTNEED) != 0 {
                return false;
            }
            // User mode QEMU before 7.1 says yes and does nothing.
            if check && first.read_volatile() != 0 {
                return false;
            }
        }
        WORKS.store(true, Relaxed);
        true
    }

    /// Here `madvise` can keep the memory, so map the pages again.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    unsafe fn give_back(at: usize, len: usize) -> bool {
        let p = std::ptr::with_exposed_provenance_mut(at);
        let flags = FLAGS | libc::MAP_FIXED;
        // SAFETY: as `purge`.
        unsafe { libc::mmap(p, len, READ_WRITE, flags, -1, 0) != libc::MAP_FAILED }
    }
}

#[cfg(windows)]
mod os {
    use super::{is_reserved, set_reserved};
    use std::ops::Range;

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_DECOMMIT: u32 = 0x4000;
    const PAGE_READWRITE: u32 = 4;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(at: *mut u8, len: usize, kind: u32, protect: u32) -> *mut u8;
        fn VirtualFree(at: *mut u8, len: usize, kind: u32) -> i32;
    }

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn RtlDllShutdownInProgress() -> u8;
    }

    /// Whether the process ends. The system then stopped all other threads.
    pub fn is_ending() -> bool {
        // SAFETY: a plain call.
        unsafe { RtlDllShutdownInProgress() != 0 }
    }

    fn alloc(at: usize, len: usize, kind: u32) -> bool {
        let p = std::ptr::without_provenance_mut(at);
        // SAFETY: it gives new memory, or memory of a range that `reserve`
        // got, or null.
        let p = unsafe { VirtualAlloc(p, len, kind, PAGE_READWRITE) };
        p.expose_provenance() == at
    }

    /// Commits `len` bytes of zeros at `at`, or when something else is there,
    /// a multiple of `step` bytes later, but before `end`. Returns the
    /// address. `None` when there is no memory.
    pub fn map(mut at: usize, len: usize, step: usize, end: usize) -> Option<usize> {
        const ERROR_INVALID_ADDRESS: i32 = 487;
        let kind = if is_reserved(at, len) {
            MEM_COMMIT
        } else {
            MEM_COMMIT | MEM_RESERVE
        };
        while at + len <= end {
            if alloc(at, len, kind) {
                return Some(at);
            }
            if std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_ADDRESS) {
                return None;
            }
            at += step;
        }
        None
    }

    /// Keeps `len` bytes at `at` for `map`, and `guard` bytes after them that
    /// nothing can use. When it fails, `map` still works.
    pub fn reserve(at: usize, len: usize, guard: usize) {
        if alloc(at, len + guard, MEM_RESERVE) {
            set_reserved(at, len);
        }
    }

    /// Gives the memory of a range back to the system, as far as it has whole
    /// pages. The range is committed again at once. Returns the part that now
    /// reads as zeros.
    ///
    /// # Safety
    ///
    /// The range is from `map`, and nothing needs what is in it.
    pub unsafe fn purge(at: usize, len: usize) -> Range<usize> {
        const PAGE: usize = 4096;
        let (first, end) = (at.next_multiple_of(PAGE), (at + len) & !(PAGE - 1));
        if first >= end {
            return at..at;
        }
        let mut done = first;
        while done < end {
            // `VirtualFree` takes only memory that came from one call of
            // `VirtualAlloc`. Each call gave a multiple of 2 MiB.
            let next = (done + 1).next_multiple_of(2 << 20).min(end);
            let p = std::ptr::with_exposed_provenance_mut(done);
            // SAFETY: as this function.
            if unsafe { VirtualFree(p, next - done, MEM_DECOMMIT) } == 0 {
                break;
            }
            if !alloc(done, next - done, MEM_COMMIT) {
                crate::heap::out_of_memory();
            }
            done = next;
        }
        first..done
    }
}
