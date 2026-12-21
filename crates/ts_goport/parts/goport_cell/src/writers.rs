//! Finds a wrong write, in a debug build of a store. Not in Go.
//!
//! The workers of a store share their objects. A new object belongs to the
//! worker that makes it until it is public: a fact, a group or a table has it.
//! From then on others can read it at any time, so only facts, single bits and
//! `shared` fields change it (the rule is in `heap.rs`). A plain write (a setter
//! of `heap_struct!`, `Fact::init`, `raw::store32`) to an object of another
//! worker, or to a public one, is a data race, and this module stops the
//! program there.
//!
//! It does not know that an object is public because a public one refers to
//! it. There it finds only the writes of other workers.
//!
//! Each page has the number of the thread that took it, and each object has a
//! bit that says that it is public. The check needs no race: a write to a
//! public object is found with one thread, too.

#![allow(clippy::inline_always, clippy::large_stack_arrays)]

/// A step that writes to the objects of all workers, as long as this lives.
pub(crate) struct Shared(());

/// Writes that are right, and the check does not know why: a lock keeps the
/// other threads away, none of them can find the object yet, or the write is
/// atomic (`Fact::init`) and each thread writes an equal value. A plain field
/// that two threads write is wrong also when the values are equal: it needs the
/// word `shared`.
#[inline(always)]
pub fn allow<T>(write: impl FnOnce() -> T) -> T {
    let _all = Shared::new();
    write()
}

#[cfg(all(debug_assertions, target_pointer_width = "64"))]
mod on {
    use super::Shared;
    use crate::heap::{PAGE_UNITS, region};
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::panic::Location;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

    /// The pages of a block.
    const PAGES: usize = 512;

    struct Block {
        threads: [AtomicU32; PAGES],
        /// A bit for each unit.
        public: [AtomicU32; PAGES * PAGE_UNITS as usize / 32],
    }

    static BLOCKS: [OnceLock<Box<Block>>; (region::PAGES as usize).div_ceil(PAGES)] =
        [const { OnceLock::new() }; (region::PAGES as usize).div_ceil(PAGES)];
    static IS_ON: AtomicBool = AtomicBool::new(false);
    static THREADS: AtomicU32 = AtomicU32::new(0);

    thread_local! {
        /// The number of this thread, or 0 when it has no page yet.
        static NOW: Cell<u32> = const { Cell::new(0) };
        /// It runs a worker, or some that take turns.
        static IS_WORKER: Cell<bool> = const { Cell::new(false) };
        /// How many `Shared` there are.
        static SHARED: Cell<u32> = const { Cell::new(0) };
    }

    /// The block of a unit, and its place there.
    fn place(h: u32) -> (&'static Block, usize) {
        let units = PAGES * PAGE_UNITS as usize;
        let block = BLOCKS[h as usize / units].get_or_init(|| {
            Box::new(Block {
                threads: [const { AtomicU32::new(0) }; PAGES],
                public: [const { AtomicU32::new(0) }; PAGES * PAGE_UNITS as usize / 32],
            })
        });
        (block, h as usize % units)
    }

    /// The thread that has the page of `h`, or 0.
    fn thread(h: u32) -> u32 {
        let (block, at) = place(h);
        block.threads[at / PAGE_UNITS as usize].load(Relaxed)
    }

    /// A new worker starts on this thread.
    pub fn begin() {
        // An object that gets the place of another one can be in the page of
        // another thread.
        use crate::reuse::{Reuse, mode};
        IS_ON.store(!matches!(mode(), Reuse::Now | Reuse::Last), Relaxed);
        IS_WORKER.set(true);
    }

    /// This thread runs no worker any more.
    pub fn end() {
        IS_WORKER.set(false);
    }

    /// True between `begin` and `end`.
    #[must_use]
    pub fn is_worker() -> bool {
        IS_WORKER.get()
    }

    /// The store has ended.
    pub fn stop() {
        IS_ON.store(false, Relaxed);
    }

    /// This thread takes `pages` pages.
    pub(crate) fn take(first_page: u32, pages: u32) {
        if NOW.get() == 0 {
            NOW.set(THREADS.fetch_add(1, Relaxed) + 1);
        }
        set(first_page, pages, NOW.get());
    }

    /// All objects of these pages are public.
    pub(crate) fn give(first_page: u32, pages: u32) {
        set(first_page, pages, 0);
    }

    fn set(first_page: u32, pages: u32, thread: u32) {
        for page in first_page..first_page + pages {
            let (block, at) = place(page * PAGE_UNITS);
            block.threads[at / PAGE_UNITS as usize].store(thread, Relaxed);
            for word in &block.public[at / 32..(at + PAGE_UNITS as usize) / 32] {
                word.store(0, Relaxed);
            }
        }
    }

    /// Other workers can find the object `h` of the running worker from now
    /// on. When `h` is a number and no object, nothing is wrong: only a new
    /// object with this handle could be, and that is seldom.
    #[inline]
    pub(crate) fn note(h: u32) {
        if IS_ON.load(Relaxed) && IS_WORKER.get() && thread(h) == NOW.get() {
            let (block, at) = place(h);
            block.public[at / 32].fetch_or(1 << (at % 32), Relaxed);
        }
    }

    /// The objects in the units `from..to` are gone, so a new object there is
    /// not public.
    pub(crate) fn forget(from: u32, to: u32) {
        if IS_ON.load(Relaxed) {
            for h in from..to {
                let (block, at) = place(h);
                block.public[at / 32].fetch_and(!(1 << (at % 32)), Relaxed);
            }
        }
    }

    /// Before a plain write to the object `h`.
    #[inline(always)]
    #[track_caller]
    pub(crate) fn check(h: u32) {
        if IS_ON.load(Relaxed) {
            check_now(h);
        }
    }

    #[inline(never)]
    #[track_caller]
    fn check_now(h: u32) {
        if !IS_WORKER.get() || SHARED.get() != 0 || std::thread::panicking() {
            return;
        }
        let (block, at) = place(h);
        let fault = match thread(h) {
            0 => "an object of the start",
            thread if thread != NOW.get() => "an object of another thread",
            _ if block.public[at / 32].load(Relaxed) >> (at % 32) & 1 != 0 => "a public object",
            _ => return,
        };
        let place = Location::caller();
        let stop = match &*MODE {
            Mode::Stop => true,
            Mode::Print => false,
            Mode::StopAt(at) => place.to_string().contains(at.as_str()),
        };
        assert!(!stop, "a plain write to {fault}, at {place}");
        let mut known = FAULTS.lock().unwrap_or_else(PoisonError::into_inner);
        if known.insert((fault, place)) {
            eprintln!("writers: {fault}, at {place}");
        }
    }

    /// What happens at a fault: `GOPORT_WRITERS`.
    enum Mode {
        /// The program stops.
        Stop,
        /// `print`: each place is printed once, and the program goes on.
        Print,
        /// `at:<text>`: it stops only at a place with this text.
        StopAt(String),
    }
    static MODE: LazyLock<Mode> =
        LazyLock::new(|| match std::env::var("GOPORT_WRITERS").as_deref() {
            Ok("print") => Mode::Print,
            Ok(at) => match at.strip_prefix("at:") {
                Some(at) => Mode::StopAt(at.to_owned()),
                None => Mode::Stop,
            },
            Err(_) => Mode::Stop,
        });
    static FAULTS: Mutex<BTreeSet<(&str, &Location)>> = Mutex::new(BTreeSet::new());

    impl Shared {
        pub fn new() -> Self {
            SHARED.set(SHARED.get() + 1);
            Self(())
        }
    }

    impl Drop for Shared {
        fn drop(&mut self) {
            SHARED.set(SHARED.get() - 1);
        }
    }
}

/// A release build has no check.
#[cfg(not(all(debug_assertions, target_pointer_width = "64")))]
mod on {
    use super::Shared;

    #[inline(always)]
    pub fn begin() {}
    #[inline(always)]
    pub fn end() {}
    #[inline(always)]
    #[must_use]
    pub fn is_worker() -> bool {
        false
    }
    #[inline(always)]
    pub fn stop() {}
    #[inline(always)]
    pub(crate) fn take(_first_page: u32, _pages: u32) {}
    #[inline(always)]
    pub(crate) fn give(_first_page: u32, _pages: u32) {}
    #[inline(always)]
    pub(crate) fn note(_h: u32) {}
    #[inline(always)]
    pub(crate) fn forget(_from: u32, _to: u32) {}
    #[inline(always)]
    pub(crate) fn check(_h: u32) {}

    impl Shared {
        #[inline(always)]
        pub fn new() -> Self {
            Self(())
        }
    }
}

pub use on::{begin, end, is_worker, stop};
pub(crate) use on::{check, forget, give, note, take};

#[cfg(all(test, debug_assertions, target_pointer_width = "64"))]
#[allow(unsafe_code)] // `heap_struct!`
mod tests {
    use super::*;
    use crate::heap::Bump;
    use std::panic::catch_unwind;

    crate::heap_struct! {
        struct Thing: (8) [ fact: Thing = 0; ] {
            number, set_number: u32 = 4;
        }
    }

    #[test]
    fn a_plain_write_to_a_shared_object_stops() {
        let _one = crate::heap::ONE_TEST.lock();
        let heap = Bump::new();
        let other = Thing::alloc(&heap);
        let worker = move || {
            begin();
            let heap = Bump::new();
            let (holder, thing) = (Thing::alloc(&heap), Thing::alloc(&heap));
            thing.set_number(1);
            assert_eq!(holder.fact().publish(thing), thing);
            assert!(catch_unwind(|| thing.set_number(2)).is_err());
            assert!(catch_unwind(|| other.set_number(2)).is_err());
            allow(|| other.set_number(2));
            assert_eq!((thing.number(), other.number()), (1, 2));
        };
        std::thread::spawn(worker).join().unwrap();
    }

    #[test]
    fn a_new_object_in_the_place_of_a_public_one_is_not_public() {
        let _one = crate::heap::ONE_TEST.lock();
        let worker = || {
            begin();
            let heap = Bump::new();
            let holder = Thing::alloc(&heap);
            let mark = heap.mark();
            let old = Thing::alloc(&heap);
            assert_eq!(holder.fact().publish(old), old);
            heap.rewind(mark);
            let new = Thing::alloc(&heap);
            assert_eq!(new, old);
            new.set_number(1);
        };
        std::thread::spawn(worker).join().unwrap();
    }
}
