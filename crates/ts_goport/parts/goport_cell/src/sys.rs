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
pub use os::{catch_nil_writes, map, map_zeros, purge, reserve};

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
    use std::sync::OnceLock;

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
        if at + len <= end && is_reserved(at, len) {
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

    /// Maps `len` bytes at `at` that read as zeros and that nothing can
    /// write. Returns false when something else is there.
    pub fn map_zeros(at: usize, len: usize) -> bool {
        if is_reserved(at, len) {
            let p = std::ptr::with_exposed_provenance_mut(at);
            // SAFETY: a part of the range of `reserve`. Nothing uses it yet.
            return unsafe { libc::mprotect(p, len, libc::PROT_READ) == 0 };
        }
        map_at(at, len, libc::PROT_READ) == Some(true)
    }

    type Handler = extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void);
    /// The handler of `SIGNAL` before `catch_nil_writes`.
    static BEFORE: OnceLock<libc::sigaction> = OnceLock::new();
    /// What a write to memory of `map_zeros` raises.
    const SIGNAL: libc::c_int = if cfg!(target_vendor = "apple") {
        libc::SIGBUS
    } else {
        libc::SIGSEGV
    };

    /// From now on, a write to the nil object ends the process with a text.
    /// Call it in `main`: std must have its handler (for a stack overflow),
    /// which gets all other faults.
    pub fn catch_nil_writes() {
        // SAFETY: all zeros is a valid `sigaction`, with the default action.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        let mut before = action;
        action.sa_sigaction = on_fault as *const () as usize;
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        // SAFETY: a plain system call. The handler has the right type.
        unsafe { libc::sigaction(SIGNAL, &raw const action, &raw mut before) };
        let _ = BEFORE.set(before);
    }

    /// The code of this crate made the fault, not the allocator and not the
    /// system, so the handler can call any function.
    extern "C" fn on_fault(
        signal: libc::c_int,
        info: *mut libc::siginfo_t,
        context: *mut libc::c_void,
    ) {
        // SAFETY: the system gives a valid `info`.
        crate::heap::check_nil_write(unsafe { (*info).si_addr() }.addr());
        match BEFORE.get() {
            // SAFETY: a handler with `SA_SIGINFO` has this type.
            Some(before) if before.sa_flags & libc::SA_SIGINFO != 0 => unsafe {
                std::mem::transmute::<usize, Handler>(before.sa_sigaction)(signal, info, context);
            },
            // The access runs again and ends the process.
            // SAFETY: a plain system call.
            _ => unsafe {
                libc::signal(signal, libc::SIG_DFL);
            },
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
    const PAGE_READONLY: u32 = 2;
    const PAGE_READWRITE: u32 = 4;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(at: *mut u8, len: usize, kind: u32, protect: u32) -> *mut u8;
        fn VirtualFree(at: *mut u8, len: usize, kind: u32) -> i32;
        fn AddVectoredExceptionHandler(first: u32, handler: Handler) -> *mut u8;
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

    fn alloc(at: usize, len: usize, kind: u32, access: u32) -> bool {
        let p = std::ptr::without_provenance_mut(at);
        // SAFETY: it gives new memory, or memory of a range that `reserve`
        // got, or null.
        let p = unsafe { VirtualAlloc(p, len, kind, access) };
        p.expose_provenance() == at
    }

    fn commit(at: usize, len: usize) -> u32 {
        if is_reserved(at, len) {
            MEM_COMMIT
        } else {
            MEM_COMMIT | MEM_RESERVE
        }
    }

    /// Maps `len` bytes at `at` that read as zeros and that nothing can
    /// write. Returns false when something else is there.
    pub fn map_zeros(at: usize, len: usize) -> bool {
        alloc(at, len, commit(at, len), PAGE_READONLY)
    }

    /// `EXCEPTION_RECORD`.
    #[repr(C)]
    struct Exception {
        code: u32,
        flags: u32,
        cause: *const Exception,
        instruction: *const u8,
        count: u32,
        /// Of an access violation: 0 for a read or 1 for a write, and the
        /// address.
        parameters: [usize; 15],
    }
    type Handler = unsafe extern "system" fn(*const *const Exception) -> i32;

    /// From now on, a write to the nil object ends the process with a text.
    pub fn catch_nil_writes() {
        // SAFETY: the handler has the right type.
        unsafe { AddVectoredExceptionHandler(0, on_fault) };
    }

    unsafe extern "system" fn on_fault(pointers: *const *const Exception) -> i32 {
        const ACCESS_VIOLATION: u32 = 0xC000_0005;
        const CONTINUE_SEARCH: i32 = 0;
        // SAFETY: the system gives a valid record.
        let exception = unsafe { &**pointers };
        if exception.code == ACCESS_VIOLATION {
            crate::heap::check_nil_write(exception.parameters[1]);
        }
        CONTINUE_SEARCH
    }

    /// Commits `len` bytes of zeros at `at`, or when something else is there,
    /// a multiple of `step` bytes later, but before `end`. Returns the
    /// address. `None` when there is no memory.
    pub fn map(mut at: usize, len: usize, step: usize, end: usize) -> Option<usize> {
        const ERROR_INVALID_ADDRESS: i32 = 487;
        let kind = commit(at, len);
        while at + len <= end {
            if alloc(at, len, kind, PAGE_READWRITE) {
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
        if alloc(at, len + guard, MEM_RESERVE, PAGE_READWRITE) {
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
            if !alloc(done, next - done, MEM_COMMIT, PAGE_READWRITE) {
                crate::heap::out_of_memory();
            }
            done = next;
        }
        first..done
    }
}
