//! The jemalloc layout: puts the jemalloc memory of a run where the kernel
//! can give it 2 MiB pages. Not a Go port (jemlayout1, jemlayout2).
//!
//! Two behaviors of jemalloc 5.3.1 (tikv-jemalloc-sys 0.7.1) put memory on
//! 4 KiB pages:
//! - A. Purge when an arena loses its last thread. When the last thread
//!   bound to an arena exits (tcache.c `tcache_destroy`) or moves to another
//!   arena (jemalloc.c `arena_migrate`), and there is no background thread,
//!   jemalloc purges every free page of that arena at once ("Force purging
//!   when no threads assigned to the arena anymore"). `dirty_decay_ms:-1`
//!   does not stop it. The parse workers end that way. The purge is one
//!   `MADV_DONTNEED` per free extent (4 KiB to 200 KiB). Each one splits
//!   the huge page under it, and the next use faults 4 KiB pages.
//! - B. Unaligned grows. An arena maps more memory in steps of 2, 2.5, 3,
//!   3.5, 4, 5, 6, 7, 8, 10, 12 MiB and on (exp_grow.h
//!   `exp_grow_size_prepare`, extent.c `extent_grow_retained`). Linux (6.7
//!   and later) puts an anonymous mapping at a 2 MiB boundary only when its
//!   length is a multiple of 2 MiB. So the 2.5 to 7 MiB steps land at
//!   unaligned addresses, and the blocks at their ends take 4 KiB pages.
//!
//! `jemalloc_layout` runs once in `main` (bin/tsgo.rs, bin/goport.rs):
//! - For B: in each arena, one allocation of 4 MiB with 4 MiB alignment,
//!   freed at once. It needs 8 MiB - 4 KiB in one piece, so the arena skips
//!   to its 8 MiB step. Its later steps (10, 12, 14 MiB and on) are all
//!   multiples of 2 MiB.
//! - For A: a parked thread bound to the last arena (`HOLDER_NAME`). With
//!   the THP watcher (the default CLI path), main, the watcher, the work
//!   thread and this thread each keep one of the 4 arenas (`narenas:4`)
//!   while the watcher runs. The watcher stops after 60 s
//!   (`thp_guard::WATCH_FOR`), or sooner when it turns THP off or cannot
//!   read `/proc/buddyinfo`; then its arena can lose its last thread, as
//!   without the watcher. Without the watcher (LSP, API, watch mode,
//!   `GOPORT_THP_GUARD=0` or `start`), one arena can still lose its last
//!   parse worker; jemlayout1 measured the same faults there as with the
//!   watcher. Before this, only the watcher kept the fourth arena, by
//!   chance.
//! - At most the first 4 arenas (`MAX_ARENAS`, the `narenas` of
//!   `JEMALLOC_CONF`). A run without that conf has 4 arenas per CPU: a
//!   `_RJEM_MALLOC_CONF` of the user without `narenas`, or a failed exec in
//!   `set_malloc_tunables` of a build without the conf built in. To make
//!   every arena on main would then cost some ms. The holder keeps arena 3,
//!   and the later arenas grow as they did before the layout.
//!
//! jemlayout1, query check: 5.0k to 6.2k minor faults became 1.2k to 1.6k on
//! alvin, cup2 (THP `always`) and mini-743d (THP `madvise`). Max RSS within
//! 1%. It costs up to 0.3 ms at start (three arenas made on this thread).
//! `GOPORT_JEMALLOC_LAYOUT=0` turns it off (for A/B timing). Under an address
//! space or data limit it does nothing: such a run counts its address space.
//!
//! After a jemalloc update, check both behaviors again:
//! - A: `tcache_destroy` and `arena_migrate` still purge all when
//!   `arena_nthreads_get` is 0. `strace -f -e trace=madvise` of a query
//!   check with `GOPORT_THP_GUARD=start GOPORT_LAUNCH=0` (no watcher):
//!   jemlayout1 saw 80 `MADV_DONTNEED` calls below 4 MiB without the
//!   layout and 11 with it.
//! - B: exp_grow.h still grows in these steps. `strace -f -e trace=mmap` of
//!   the same run: with the layout, every jemalloc grow has a length that is
//!   a multiple of 2 MiB and a 2 MiB aligned address (jemlayout1: 11 to 13
//!   grows were not, without it).
//! - `cargo test --test jemalloc_layout` checks the layout from inside.
//! - Minor faults (`GOPORT_LAUNCH=0 /usr/bin/time -f %R`) of a query check
//!   with `GOPORT_JEMALLOC_LAYOUT=0` and without it.
//!
//! When jemalloc no longer does A or B, remove that part. In the worst case
//! the code costs one 4 MiB allocation and free per arena and one parked
//! thread.
//!
//! `ArenaClaims` (arenabind1) keeps two checkers of one pool out of one
//! arena: program.rs `start_checkers`.

use std::sync::{Mutex, PoisonError};

use tikv_jemalloc_ctl::{Access, AsName};

/// The name of the thread that keeps the last arena (A).
/// tests/jemalloc_layout.rs looks for it.
pub const HOLDER_NAME: &str = "arena-hold";

/// The most arenas that `jemalloc_layout` lays out: `narenas:4` of
/// `JEMALLOC_CONF` (see the module comment).
const MAX_ARENAS: u32 = 4;

/// The free allocation that makes an arena skip to its 8 MiB step (B).
#[repr(C, align(4194304))]
struct Grow([u8; 4 << 20]);

/// Lays out the jemalloc arenas (see the module comment). Call once in
/// `main`, after `set_malloc_tunables` (it can exec the binary again) and
/// before the work threads start (tsgo: also before `go_runtime_start`,
/// see the comment at the call). It does not wait for the holder thread.
pub fn jemalloc_layout() {
    if !layout_enabled() {
        return;
    }
    let Ok(arenas) = Access::<u32>::read(b"opt.narenas\0".name()) else {
        return;
    };
    let arenas = arenas.min(MAX_ARENAS);
    let Ok(own) = Access::<u32>::read(b"thread.arena\0".name()) else {
        return;
    };
    for arena in 0..arenas {
        if b"thread.arena\0".name().write(arena).is_ok() {
            skip_to_aligned_grow();
        }
    }
    let _ = b"thread.arena\0".name().write(own);
    let Some(last) = arenas.checked_sub(1) else {
        return;
    };
    // The stack holds glibc's static TLS and a park loop. A thread that
    // cannot start, or a write that fails, leaves A as it was.
    let _ = std::thread::Builder::new()
        .name(HOLDER_NAME.into())
        .stack_size(256 << 10)
        .spawn(crate::core::thread_main(move || {
            if b"thread.arena\0".name().write(last).is_ok() {
                loop {
                    std::thread::park();
                }
            }
        }));
}

/// False with `GOPORT_JEMALLOC_LAYOUT=0` and under an address space or data
/// limit (see the module comment).
fn layout_enabled() -> bool {
    std::env::var_os("GOPORT_JEMALLOC_LAYOUT").is_none_or(|v| v != "0")
        && crate::gostd::stack::memory_limit().is_none()
}

/// B for the arena of this thread: one free allocation of 4 MiB with 4 MiB
/// alignment, so the arena skips to its 8 MiB grow step.
fn skip_to_aligned_grow() {
    // Fallible, so a run that is out of address space goes on. `black_box`
    // keeps the compiler from removing the pair.
    let mut grow = Vec::<Grow>::new();
    let _ = grow.try_reserve_exact(1);
    std::hint::black_box(&mut grow);
}

/// fastmode2: the manual arenas (`arenas.create`) of the process, with true
/// while a checker holds one. A checker gives its arena back when its thread
/// ends (`ManualArena`), so the pools of watch mode and `tsc -b` reuse the
/// arenas: jemalloc keeps an arena until the process ends.
static MANUAL_ARENAS: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());

/// A manual arena that a checker thread holds (`ArenaClaims::claim`). The
/// drop gives it back to `MANUAL_ARENAS`: keep it until the thread ends.
pub struct ManualArena(u32);

impl Drop for ManualArena {
    fn drop(&mut self) {
        let mut arenas = MANUAL_ARENAS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, held)) = arenas.iter_mut().find(|(arena, _)| *arena == self.0) {
            *held = false;
        }
    }
}

/// Moves this thread to a manual arena that no checker holds, made with
/// `arenas.create` (and laid out for B) when there is none. None when
/// jemalloc refuses.
fn take_manual_arena() -> Option<ManualArena> {
    let mut arenas = MANUAL_ARENAS.lock().unwrap_or_else(PoisonError::into_inner);
    let slot = match arenas.iter().position(|&(_, held)| !held) {
        Some(slot) => {
            b"thread.arena\0".name().write(arenas[slot].0).ok()?;
            slot
        }
        None => {
            let arena = Access::<u32>::read(b"arenas.create\0".name()).ok()?;
            arenas.push((arena, false));
            b"thread.arena\0".name().write(arena).ok()?;
            if layout_enabled() {
                skip_to_aligned_grow();
            }
            arenas.len() - 1
        }
    };
    arenas[slot].1 = true;
    Some(ManualArena(arenas[slot].0))
}

/// The auto arenas that the checkers of one pool hold. Not a Go port
/// (arenabind0, arenabind1).
///
/// jemalloc gives a new thread the auto arena (`< opt.narenas`) with the
/// fewest threads, the lowest index on a tie. With `narenas:4` the threads
/// that hold arenas when the checkers start (main, the THP watcher, the
/// work and signal threads, the holder, a `tsc -b` free thread) can tie so
/// that two checkers get one arena while another arena has no checker:
/// after the THP watcher ends in every run, in the third project of
/// `tsc -b`, and in 1 run of 16 to 70 with the watcher alive. Two checkers
/// in one arena cost 17% more page allocations on zod (both fault the same
/// new 2 MiB ranges) and 0.65% wall.
///
/// With many arenas (a user `_RJEM_MALLOC_CONF` without `narenas`) or one
/// thread per arena (no watcher), jemalloc already gives each checker an
/// arena of its own, and `claim` moves none.
///
/// fastmode1: fast mode can start more checkers than auto arenas. Then a
/// checker that finds no free auto arena gets a manual arena of its own
/// (`crate::fast_mode::own_arenas`, `take_manual_arena`).
pub struct ArenaClaims {
    /// Bit i: arena i is an auto arena below 64.
    auto: u64,
    /// Bit i: a checker of the pool is in arena i. The lock also keeps one
    /// claim, with its move, from running between the steps of another.
    held: Mutex<u64>,
}

impl Default for ArenaClaims {
    /// No arena held. Reads `opt.narenas`; when it cannot, `claim` does
    /// nothing.
    fn default() -> Self {
        let arenas = Access::<u32>::read(b"opt.narenas\0".name()).map_or(0, |n| n.min(64));
        ArenaClaims {
            auto: u64::MAX.checked_shr(64 - arenas).unwrap_or(0),
            held: Mutex::new(0),
        }
    }
}

impl ArenaClaims {
    /// Call first on each checker thread of the pool. Keeps this thread's
    /// arena when no other checker of the pool is in it. Else moves the
    /// thread to the lowest auto arena that has no checker of the pool.
    /// The arena it leaves keeps that other checker, so a claim never
    /// empties an arena (jemalloc purges every free page of an arena that
    /// loses its last thread). Keeps jemalloc's choice when every auto arena
    /// has a checker, when the arena is not an auto arena below 64, and when
    /// jemalloc refuses the move (`percpu_arena`). In fast mode, when every
    /// auto arena has a checker, moves the thread to a manual arena and
    /// returns it: keep it until the thread ends.
    pub fn claim(&self) -> Option<ManualArena> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let own = Access::<u32>::read(b"thread.arena\0".name()).ok()?;
        let own = 1u64.checked_shl(own).unwrap_or(0) & self.auto;
        if *held & own == 0 {
            *held |= own;
            return None;
        }
        let free = self.auto & !*held;
        if free == 0 {
            return crate::fast_mode::own_arenas()
                .then(take_manual_arena)
                .flatten();
        }
        let arena = free.trailing_zeros();
        if b"thread.arena\0".name().write(arena).is_ok() {
            *held |= 1 << arena;
        }
        None
    }
}
