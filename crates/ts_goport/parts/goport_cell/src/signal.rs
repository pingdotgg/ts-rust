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
