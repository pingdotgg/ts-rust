//! Huge pages (2 MiB) for the memory of `heap.rs` and `alloc.rs` on Linux.
//!
//! With enough free memory in blocks of 2 MiB, a run is 7% to 22% faster on
//! huge pages (perf12). But when the free memory is in small blocks (for
//! example after a build), a page fault that wants a huge page can wait
//! until the kernel has moved other memory, and a run took 50% to 85% longer
//! (2,600 such waits in one effect emit). So `start` and, for each new part
//! of the memory, `grow` look at the free memory first. Below `LIMIT` they
//! turn huge pages off for the process. The huge pages that it has stay.
//!
//! The limit is low, because a run that finds enough free blocks is faster
//! with huge pages: with 223 to 284 MiB free at the start, query and hono
//! were 6% to 16% slower without them. With 10 to 148 MiB free, effect was
//! 41% to 49% slower with them (perf13).
//!
//! In a VM that reports its free memory to the host (`virtio_balloon`,
//! `hv_balloon`), the host takes free blocks of 2 MiB back after 2 s, and
//! gives them again at the first touch. There, a run after a pause of 10 s
//! took 4.6% to 12.3% less time without huge pages (thpguard3), so `start`
//! turns them off.
//!
//! All of this was measured on x86-64. Other processors, and a run with
//! `GOPORT_THP_GUARD=0`, use huge pages without a look at the free memory.
//! `GOPORT_THP_GUARD=force` turns them off.
//!
//! With pages of 16 KiB, which arm64 can have, a huge page has 32 MiB. Two of
//! them are more than all the memory of `tsc --version` or of an idle
//! language server. There, huge pages are off before the first use of the
//! memory (`before_main`) and start later (`LATER`).

#![allow(unsafe_code)]

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering::Relaxed};

/// Huge pages go off when less than this many bytes are free in blocks of
/// 2 MiB or more.
const LIMIT: u64 = 64 << 20;

/// What `grow` does: `MARK`, `CHECK`, both or nothing.
static MODE: AtomicU8 = AtomicU8::new(0);
/// Ask for huge pages: the kernel gives them only to memory that asks
/// (`enabled` is `madvise`).
const MARK: u8 = 1;
/// Look at the free memory: a page fault can wait for a huge page.
const CHECK: u8 = 2;
/// Huge pages are off until the memory has `LATER_AT` bytes.
const LATER: u8 = 4;
const LATER_AT: usize = 256 << 20;
/// The bytes that `grow` saw, with `LATER`.
static GROWN: AtomicUsize = AtomicUsize::new(0);

/// Called before the first use of the memory: the first byte of each region
/// would take a huge page.
pub(crate) fn before_main() {
    // SAFETY: a plain call.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page != 4096 && !is_off() {
        off();
        MODE.store(LATER, Relaxed);
    }
}

/// Whether huge pages are off for this process.
fn is_off() -> bool {
    // SAFETY: a plain system call.
    unsafe { libc::prctl(libc::PR_GET_THP_DISABLE, 0, 0, 0, 0) == 1 }
}

/// Chooses huge pages or pages of 4 KiB for this process (`alloc::start`).
/// Returns false when the run will have pages of 4 KiB. A file that cannot
/// be read keeps the choice of the kernel.
pub(crate) fn start() -> bool {
    let guard = std::env::var_os("GOPORT_THP_GUARD");
    if guard.as_ref().is_some_and(|mode| mode == "force") {
        return !off();
    }
    let later = MODE.load(Relaxed);
    // The parent can have set the flag.
    if later == 0 && is_off() {
        return false;
    }
    let (mut enabled, mut defrag, mut order) = ([0; 128], [0; 128], [0; 128]);
    let enabled = read("/sys/kernel/mm/transparent_hugepage/enabled", &mut enabled);
    let defrag = read("/sys/kernel/mm/transparent_hugepage/defrag", &mut defrag);
    let order = read(
        "/sys/module/page_reporting/parameters/page_reporting_order",
        &mut order,
    );
    let (Some(enabled), Some(defrag)) = (enabled, defrag) else {
        return true;
    };
    let unguarded = cfg!(not(target_arch = "x86_64")) || guard.is_some_and(|mode| mode == "0");
    let free = free_now().unwrap_or(u64::MAX);
    let mode = if unguarded {
        choose(enabled, "", false, free)
    } else {
        choose(enabled, defrag, order.is_some_and(reported), free)
    };
    let Some(mode) = mode else {
        return !off();
    };
    MODE.store(mode | later, Relaxed);
    // `started` counts the memory from before `main` again.
    GROWN.store(0, Relaxed);
    crate::heap::started();
    crate::alloc::started();
    selected(enabled) != Some("never") && (unguarded || free >= LIMIT)
}

/// Called with each new part of the memory before its first use.
#[inline]
pub(crate) fn grow(at: *mut u8, len: usize) {
    let mode = MODE.load(Relaxed);
    if mode & LATER != 0 {
        if GROWN.fetch_add(len, Relaxed) < LATER_AT {
            return;
        }
        // SAFETY: as in `off`.
        unsafe { libc::prctl(libc::PR_SET_THP_DISABLE, 0, 0, 0, 0) };
    }
    if mode & CHECK != 0 && free_now().is_some_and(|free| free < LIMIT + len as u64) {
        off();
    } else if mode & MARK != 0 {
        // SAFETY: the range is mapped. This changes only the size of the
        // pages that the kernel gives it.
        unsafe { libc::madvise(at.cast(), len, libc::MADV_HUGEPAGE) };
    }
}

/// Turns huge pages off for this process and the ones that it starts.
fn off() -> bool {
    MODE.store(0, Relaxed);
    // SAFETY: a plain system call that changes later page faults only.
    unsafe { libc::prctl(libc::PR_SET_THP_DISABLE, 1, 0, 0, 0) == 0 }
}

/// The value of `MODE` for these texts of the files in
/// `/sys/kernel/mm/transparent_hugepage` and `free` bytes in blocks of
/// 2 MiB, or None to turn huge pages off. A fault can wait only with the
/// `defrag` modes `always`, `madvise` and `defer+madvise`. (`always` with
/// `madvise` does not wait, but it was slower without the check in
/// thpguard2.) In the other modes, a fault takes a page of 4 KiB when no
/// block is free.
fn choose(enabled: &str, defrag: &str, reported: bool, free: u64) -> Option<u8> {
    let mark = match selected(enabled) {
        Some("madvise") => MARK,
        Some("always") => 0,
        _ => return Some(0),
    };
    let check = matches!(
        selected(defrag),
        Some("always" | "madvise" | "defer+madvise")
    );
    if reported || check && free < LIMIT {
        None
    } else {
        Some(if check { mark | CHECK } else { mark })
    }
}

/// The mode in brackets: `madvise` in `always [madvise] never`.
fn selected(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once('[')?;
    rest.split_once(']').map(|(mode, _)| mode)
}

/// Whether the kernel reports free blocks of 2 MiB (order 9): the text of
/// `page_reporting_order` is 0 to 9. Without a device it is -1, or 11 before
/// Linux 6.2.
fn reported(order: &str) -> bool {
    order.trim().parse().is_ok_and(|order: u32| order <= 9)
}

/// The free bytes in blocks of 2 MiB or more.
fn free_now() -> Option<u64> {
    let mut text = [0; 16 << 10];
    free_huge_bytes(read("/proc/buddyinfo", &mut text)?)
}

/// The sum of a `/proc/buddyinfo`. Each line is `Node 0, zone Normal` and
/// the number of free blocks of 1, 2, 4, ... pages.
fn free_huge_bytes(text: &str) -> Option<u64> {
    let mut total = None;
    for line in text.lines() {
        let counts = line.split_whitespace().skip(4).enumerate();
        for (order, count) in counts.skip(9) {
            let count: u64 = count.parse().ok()?;
            total = Some(total.unwrap_or(0) + (count << (order + 12)));
        }
    }
    total
}

/// The text of a small file. It allocates nothing: `grow` runs in the
/// allocator. None when the text does not fit.
fn read<'a>(path: &str, buffer: &'a mut [u8]) -> Option<&'a str> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut len = 0;
    while len < buffer.len() {
        match file.read(&mut buffer[len..]).ok()? {
            0 => return std::str::from_utf8(&buffer[..len]).ok(),
            n => len += n,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each mode of `enabled` and `defrag`, below and at the limit, and with
    /// reported memory.
    #[test]
    fn choose_turns_huge_pages_off_where_a_fault_can_wait() {
        for enabled in ["always", "madvise", "never"] {
            for defrag in ["always", "defer", "defer+madvise", "madvise", "never"] {
                let choose = |reported, free| {
                    let text = |mode| format!("a [{mode}] b\n");
                    choose(&text(enabled), &text(defrag), reported, free)
                };
                let mark = if enabled == "madvise" { MARK } else { 0 };
                let waits = enabled != "never" && !matches!(defrag, "defer" | "never");
                let (low, high) = if waits {
                    (None, Some(mark | CHECK))
                } else {
                    (Some(mark), Some(mark))
                };
                assert_eq!(choose(false, LIMIT - 1), low, "{enabled} {defrag}");
                assert_eq!(choose(false, LIMIT), high, "{enabled} {defrag}");
                let on = (enabled == "never").then_some(0);
                assert_eq!(choose(true, u64::MAX), on, "{enabled} {defrag}");
            }
        }
        assert!(reported("9\n") && reported("0\n"));
        assert!(!reported("-1\n") && !reported("11\n") && !reported(""));
    }

    #[test]
    fn free_huge_bytes_sums_orders_9_and_up() {
        let text = "\
Node 0, zone      DMA      0      1      0      0      1      1      1      1      0      1      2
Node 0, zone   Normal 616681 607866 455781 337376 229283 129647  50350  16747   2527    477     10
Node 1, zone   Normal      5      0      0      0      0      0      0      0      0      0      0
";
        assert_eq!(free_huge_bytes(text), Some((478 * 2 + 12 * 4) << 20));
        assert_eq!(free_huge_bytes(""), None);
    }
}
