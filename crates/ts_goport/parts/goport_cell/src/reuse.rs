//! A test switch: what happens with memory and numbers that are free again.
//! Only a debug build and a build with the feature `stress` have it.
//!
//! A table that lives longer than its keys can still have the place or the
//! number of an object that is gone. In Go the table keeps the object alive.
//! Here a new object can get the place, and then the table gives it the answer
//! for the old one. That needs luck, so tests run each program with all values
//! of `GOPORT_REUSE`, and the output must be the same:
//!
//! - `never`: nothing is used again, and an object that is gone keeps its data:
//!   as with a garbage collector;
//! - `fill`: as `never`, but an object that is gone is full of `FREED`. It finds
//!   who reads one;
//! - `now`: the same, and the next object of that size gets the place. The
//!   objects of a new owner get the places of the last one in the same order, so
//!   that the same objects of two files meet;
//! - `last`: as `now`, but the place that was free last goes first.

/// The values of `GOPORT_REUSE`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(any(debug_assertions, feature = "stress")), allow(dead_code))]
pub(crate) enum Reuse {
    /// As a release build.
    Default,
    Never,
    Fill,
    Now,
    Last,
}

#[cfg(not(any(debug_assertions, feature = "stress")))]
#[inline(always)]
#[allow(clippy::inline_always)]
pub(crate) const fn mode() -> Reuse {
    Reuse::Default
}

#[cfg(any(debug_assertions, feature = "stress"))]
pub(crate) use on::{Places, chunk, give_chunk, is_file, mode};

#[cfg(any(debug_assertions, feature = "stress"))]
mod on {
    use super::Reuse;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    const MODES: [Reuse; 5] = [
        Reuse::Default,
        Reuse::Never,
        Reuse::Fill,
        Reuse::Now,
        Reuse::Last,
    ];
    /// The number in `MODES`, or `UNREAD`.
    static MODE: AtomicU8 = AtomicU8::new(UNREAD);
    const UNREAD: u8 = u8::MAX;

    #[inline]
    pub(crate) fn mode() -> Reuse {
        match MODE.load(Relaxed) {
            UNREAD => read(),
            mode => MODES[mode as usize],
        }
    }

    #[cold]
    fn read() -> Reuse {
        // Not `std::env`: it allocates, and the allocator asks for the mode.
        #[cfg(not(windows))]
        #[allow(unsafe_code)]
        let value = {
            unsafe extern "C" {
                fn getenv(name: *const std::ffi::c_char) -> *const std::ffi::c_char;
            }
            // SAFETY: the name ends with a zero byte, and so does the value.
            // Nothing changes the environment of a test.
            unsafe {
                let value = getenv(c"GOPORT_REUSE".as_ptr());
                (!value.is_null()).then(|| std::ffi::CStr::from_ptr(value).to_bytes())
            }
        };
        #[cfg(windows)]
        let value: Option<&[u8]> = None;
        let mode = match value {
            Some(b"never") => 1,
            Some(b"fill") => 2,
            Some(b"now") => 3,
            Some(b"last") => 4,
            _ => 0,
        };
        MODE.store(mode, Relaxed);
        MODES[mode as usize]
    }

    /// The objects of a `Bump`: the place and the units of each one.
    #[derive(Default)]
    pub(crate) struct Places(Mutex<Vec<(u32, u32)>>);

    /// True for the number of a parsed file. A program and a checker have 0, and
    /// the objects of one job `u32::MAX` (only a debug build knows them apart).
    pub(crate) const fn is_file(owner: u32) -> bool {
        owner != 0 && owner != u32::MAX
    }

    /// The places that no object has, for each owner that is no file and each
    /// number of units.
    static FREE: Mutex<BTreeMap<(u32, u32), Vec<u32>>> = Mutex::new(BTreeMap::new());

    /// The chunks of files that are gone: the first page and the pages.
    static CHUNKS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    impl Places {
        pub(crate) const fn new() -> Self {
            Self(Mutex::new(Vec::new()))
        }

        pub(crate) fn len(&self) -> usize {
            lock(&self.0).len()
        }

        /// The place that an object of `units` units left.
        pub(crate) fn again(&self, owner: u32, units: u32) -> Option<u32> {
            if !matches!(mode(), Reuse::Now | Reuse::Last) || units == 0 {
                return None;
            }
            let h = lock(&FREE).get_mut(&(owner, units))?.pop()?;
            self.note(h, units);
            Some(h)
        }

        /// A new object.
        pub(crate) fn note(&self, h: u32, units: u32) {
            if mode() != Reuse::Default && units != 0 {
                lock(&self.0).push((h, units));
            }
        }

        /// True when `h` is the start of an object after the first `n`.
        pub(crate) fn has_after(&self, n: usize, h: u32) -> bool {
            lock(&self.0)[n..].iter().rev().any(|&(at, _)| at == h)
        }

        /// The objects after the first `n` are gone.
        pub(crate) fn free(&self, owner: u32, n: usize, wipe: fn(u32, u32)) {
            let mut gone = lock(&self.0).split_off(n);
            if mode() == Reuse::Never {
                return;
            }
            for &(h, units) in &gone {
                wipe(h, h + units);
            }
            match mode() {
                Reuse::Now => gone.reverse(),
                Reuse::Last => {}
                _ => return,
            }
            let mut free = lock(&FREE);
            for (h, units) in gone {
                free.entry((owner, units)).or_default().push(h);
            }
        }

        pub(crate) fn take(&self) -> Self {
            Self(Mutex::new(std::mem::take(&mut *lock(&self.0))))
        }
    }

    /// For a new chunk of a file: the last chunk of a file that is gone with at
    /// least `pages` pages, and how many it has.
    pub(crate) fn chunk(owner: u32, pages: u32) -> Option<(u32, u32)> {
        if !is_file(owner) {
            return None;
        }
        let mut chunks = lock(&CHUNKS);
        let i = chunks.iter().rposition(|&(_, n)| n >= pages)?;
        Some(chunks.remove(i))
    }

    /// Nothing uses this chunk of a file.
    pub(crate) fn give_chunk(page: u32, pages: u32) {
        lock(&CHUNKS).push((page, pages));
    }
}
