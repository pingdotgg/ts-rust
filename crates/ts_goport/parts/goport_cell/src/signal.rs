//! Facts about Unix signals that std and the safe crates do not give.

#![allow(unsafe_code)]

/// Whether this process ignores the signal now (`SIG_IGN`).
#[must_use]
pub fn is_ignored(signal: i32) -> bool {
    let mut action = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    // SAFETY: with no new action the call only writes the present one, which
    // is a plain structure.
    unsafe {
        libc::sigaction(signal, std::ptr::null(), action.as_mut_ptr()) == 0
            && action.assume_init().sa_sigaction == libc::SIG_IGN
    }
}

/// The process that sent a signal. 0 for one of the kernel, such as the
/// SIGINT of Ctrl+C in a terminal.
#[cfg(target_os = "linux")]
#[must_use]
pub fn sender(info: &libc::siginfo_t) -> i32 {
    // The other codes have other data at this place.
    const SENT_BY_A_PROCESS: i32 = 0;
    if info.si_code > SENT_BY_A_PROCESS {
        return 0;
    }
    // SAFETY: a field with a number.
    unsafe { info.si_pid() }
}

/// Takes those of `signals` that have come to this process and that no thread
/// has taken yet: their handlers run in this thread. The system gives a signal
/// to one thread, and its handler runs only when that thread runs again.
pub fn take_waiting(signals: &[i32]) {
    let mut set = std::mem::MaybeUninit::<libc::sigset_t>::zeroed();
    let mut before = std::mem::MaybeUninit::<libc::sigset_t>::zeroed();
    // SAFETY: the sets are plain structures of this frame. When a call changes
    // the signals that this thread blocks, and one that it does not block is
    // waiting, the thread takes it before the call returns.
    unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        for &signal in signals {
            libc::sigaddset(set.as_mut_ptr(), signal);
        }
        if libc::pthread_sigmask(libc::SIG_BLOCK, set.as_ptr(), before.as_mut_ptr()) == 0 {
            libc::pthread_sigmask(libc::SIG_SETMASK, before.as_ptr(), std::ptr::null_mut());
        }
    }
}
