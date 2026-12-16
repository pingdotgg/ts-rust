//! The end of a process that holds much memory, on Linux.

#![allow(unsafe_code)]
// The child gets the number of a file as a pointer.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use libc::{c_int, c_uint, c_void};

/// Below this many bytes of objects the exit takes less than 1 ms.
const SMALL: u64 = 16 << 20;

/// Starts a child that shares the memory of this process and ends after it.
///
/// The kernel unmaps the memory of a process when its last user ends, and who
/// waits for the process waits for that too: 5 ms for 150 MB, up to 100 ms for
/// 3 GB. Now the child is the last user, and nobody waits for it: 2 ms. Call
/// it right before the exit. When it fails, the exit takes as long as before,
/// and also where nothing would reap the child (`orphans_are_reaped`).
pub fn unmap_after_exit() {
    /// Closes every file but `pipe`, so that who reads the output gets its
    /// end, and waits until the last thread of the process has ended.
    extern "C" fn child(pipe: *mut c_void) -> c_int {
        let pipe = c_uint::try_from(pipe.addr()).unwrap_or_default();
        let mut byte = 0u8;
        // SAFETY: system calls on numbers and on a local byte.
        unsafe {
            let below = pipe == 0 || libc::syscall(libc::SYS_close_range, 0, pipe - 1, 0) == 0;
            if below && libc::syscall(libc::SYS_close_range, pipe + 1, c_uint::MAX, 0) == 0 {
                libc::syscall(libc::SYS_read, pipe, &raw mut byte, 1);
            }
        }
        0
    }
    const STACK: usize = 16 << 10;
    if crate::alloc::stats().bytes < SMALL || !orphans_are_reaped() {
        return;
    }
    // valgrind does not know this kind of `clone` and would end the process
    // with its own exit code. It has a library in each process that it runs.
    let libraries = std::env::var_os("LD_PRELOAD").unwrap_or_default();
    if libraries.to_string_lossy().contains("vgpreload") {
        return;
    }
    let stack = Box::leak(vec![0u128; STACK / 16].into_boxed_slice());
    let mut pipe = [0; 2];
    // SAFETY: the child runs on a stack of its own that is never freed. It
    // only makes system calls: it uses no thread-local data and no lock. All
    // signals are blocked in it, so no handler runs there.
    unsafe {
        let mut signals = std::mem::zeroed();
        libc::sigfillset(&raw mut signals);
        libc::pthread_sigmask(libc::SIG_BLOCK, &raw const signals, std::ptr::null_mut());
        if libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) == 0 {
            libc::clone(
                child,
                stack.as_mut_ptr_range().end.cast(),
                libc::CLONE_VM,
                std::ptr::without_provenance_mut(usize::try_from(pipe[0]).unwrap_or_default()),
            );
        }
    }
}

/// Whether the kernel has the calls that `unmap_after_exit` needs (Linux 5.9).
#[must_use]
pub fn can_unmap_after_exit() -> bool {
    // SAFETY: a system call on numbers. No file has this number.
    unsafe { libc::syscall(libc::SYS_close_range, c_uint::MAX, c_uint::MAX, 0) == 0 }
}

/// Whether process 1 reaps a process that outlives its parent. In a container
/// it is often an application that does not, and then each such process is a
/// zombie until the container ends. An init catches SIGCHLD, or blocks it to
/// wait for it, and has one thread. A `tail` does not catch it. A server on
/// Node, Go or .NET does, but it waits only for its own children, and it has
/// more threads. True when that is not known.
#[must_use]
pub fn orphans_are_reaped() -> bool {
    let Ok(status) = std::fs::read_to_string("/proc/1/status") else {
        return true;
    };
    let (mut one_thread, mut has_sigchld) = (false, false);
    for (name, value) in status.lines().filter_map(|line| line.split_once(':')) {
        match name {
            "Threads" => one_thread = value.trim() == "1",
            // The signals that it blocks, ignores and catches.
            "SigBlk" | "SigIgn" | "SigCgt" => {
                let signals = u64::from_str_radix(value.trim(), 16).unwrap_or(0);
                has_sigchld |= signals >> (libc::SIGCHLD - 1) & 1 != 0;
            }
            _ => {}
        }
    }
    one_thread && has_sigchld
}
