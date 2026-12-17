//! The stack size of a thread that runs Go code: the work threads of the
//! binaries, the parse, bind, checker, emit, search and goroutine threads,
//! the `tsc -b` config and build info threads, the file watcher thread and
//! the LSP read thread.
//!
//! Go: a goroutine stack starts small and doubles while it stays below the
//! maximum (runtime `maxstacksize`, 1e9 bytes on 64-bit systems), so the
//! largest stack is 512 MiB. Past it, Go stops with "goroutine stack exceeds
//! 1000000000-byte limit".
//! PORT: a Rust thread stack does not grow, so each thread reserves the
//! largest stack of Go when it starts. The frames are smaller here: nested
//! code goes 2 to 7 times deeper than in Go. The reservation is only address
//! space, but an address space or data limit (`ulimit -v`, `ulimit -d`)
//! counts all of it: ten stacks need 5 GiB, where Go checks Query core in
//! less than 2 GiB. Under such a limit, a stack gets 1/64 of the limit. The
//! rules of Linux for a machine with little memory are limits too
//! (`commit_limit`, `mapping_limit`). A deep input can then overflow the stack
//! sooner than in Go, and the port stops with the Rust stack overflow message.

use goport_cell::once::OnceLock;
use std::cell::Cell;

/// The stack size with no limit: the largest stack of Go. With a larger one, a
/// recursion that has no end takes longer until it stops, some with the square
/// of the depth (`Checker::find_contextual_node`).
const MAX_STACK_SIZE: usize = 1 << 29;

/// The smallest stack under a limit: the Linux default for a main thread.
const MIN_STACK_SIZE: usize = 8 << 20;

/// Under a limit, each stack gets 1/64 of it. The share does not count the
/// threads: 32 stacks take half of the limit and 64 take all of it. Query
/// core, where Go exits 0 in each case: `--checkers 16` and `--checkers 32`
/// give Go's output at `ulimit -v 1G` and `2G`. `--checkers 48` does at 2G,
/// but exits 70 ("cannot start a checker thread") at 1G. `--checkers 64`
/// exits 70 at both.
const LIMIT_SHARE: u64 = 64;

/// The stack size of a thread that runs Go code: 512 MiB, or 1/64 of the
/// address space limit (`address_space_limit`), at least 8 MiB. It is the
/// same for the whole process.
pub fn max_stack_size() -> usize {
    static SIZE: OnceLock<usize> = OnceLock::new();
    *SIZE.get_or_init(|| stack_size_for(address_space_limit()))
}

/// How much of the stack a job of the shared store can use (`begin_depth`). No
/// real program comes near this. A circle that has no end comes here in some
/// tenths of a second, and to half of the stack much later.
pub const DEPTH_OF_JOB: usize = 32 << 20;

thread_local! {
    /// The place in the stack of this thread where `is_deep` begins. Zero before
    /// `begin_depth`.
    static DEEP: Cell<usize> = const { Cell::new(0) };
}

/// A place in the frame of the caller.
#[inline(always)]
fn here() -> usize {
    let local = 0u8;
    std::ptr::from_ref(std::hint::black_box(&local)).addr()
}

/// `is_deep` counts from here. `most` is at most half of the stack.
pub fn begin_depth(most: usize) {
    DEEP.set(here().saturating_sub(most.min(max_stack_size() / 2)));
}

/// Do the calls since `begin_depth` use more of the stack than its `most`?
pub fn is_deep() -> bool {
    here() < DEEP.get()
}

/// The stack size under the address space limit `limit` (`None`: no limit).
fn stack_size_for(limit: Option<u64>) -> usize {
    limit.map_or(MAX_STACK_SIZE, |limit| {
        usize::try_from(limit / LIMIT_SHARE)
            .unwrap_or(MAX_STACK_SIZE)
            .clamp(MIN_STACK_SIZE, MAX_STACK_SIZE)
    })
}

/// The smallest of `memory_limit`, `mapping_limit` and the address space of a
/// 32-bit pointer. `None` when there is no limit.
fn address_space_limit() -> Option<u64> {
    // `None` on a 64-bit system.
    let pointer = 1u64.checked_shl(usize::BITS);
    let limits = [memory_limit(), mapping_limit(), pointer];
    limits.into_iter().flatten().min()
}

/// The smallest of the soft address space limit (RLIMIT_AS), the soft data
/// limit (RLIMIT_DATA, which counts thread stacks too) and `commit_limit`.
/// `None` when there is none, and off Unix.
pub fn memory_limit() -> Option<u64> {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, getrlimit};
        static LIMIT: OnceLock<Option<u64>> = OnceLock::new();
        *LIMIT.get_or_init(|| {
            let limits = [Resource::As, Resource::Data];
            let limits = limits.map(|resource| getrlimit(resource).current);
            limits.into_iter().flatten().chain(commit_limit()).min()
        })
    }
    #[cfg(not(unix))]
    None
}

/// With `vm.overcommit_memory=2`, Linux counts a whole thread stack when the
/// thread starts, and all processes together get no more than the commit
/// limit. A few stacks of 512 MiB reach it, and then no thread can start.
#[cfg(unix)]
fn commit_limit() -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mode = std::fs::read("/proc/sys/vm/overcommit_memory").ok()?;
    if !mode.starts_with(b"2") {
        return None;
    }
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kib = info.lines().find_map(|line| {
        let value = line.strip_prefix("CommitLimit:")?.strip_suffix("kB")?;
        value.trim().parse::<u64>().ok()
    })?;
    Some(kib << 10)
}

/// Linux refuses one mapping that is larger than all memory of the machine
/// (before 5.2: than the memory that is free now). So with 512 MB of memory, no
/// thread with a stack of 512 MiB starts. When the system does not give 2 GiB,
/// a stack gets 1/8 of what it gives, at least 8 MiB. 64 MiB is enough for
/// 15,000 calls in each other.
fn mapping_limit() -> Option<u64> {
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        use goport_cell::alloc::can_map;
        let mut size = 2 << 30;
        if can_map(size) {
            return None;
        }
        while size > 64 << 20 && !can_map(size) {
            size /= 2;
        }
        Some(size as u64 / 8 * LIMIT_SHARE)
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_size_follows_the_limit() {
        const GIB: u64 = 1 << 30;
        assert_eq!(stack_size_for(None), 512 << 20);
        assert_eq!(stack_size_for(Some(128 * GIB)), 512 << 20);
        assert_eq!(stack_size_for(Some(8 * GIB)), 128 << 20);
        assert_eq!(stack_size_for(Some(2 * GIB)), 32 << 20);
        assert_eq!(stack_size_for(Some(GIB / 4)), 8 << 20);
    }
}
