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
/// it right before the exit. When it fails, the exit takes as long as before.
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
    if crate::alloc::stats().bytes < SMALL {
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
