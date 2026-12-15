//! `OnceLock` and `LazyLock` of std with one machine code copy of the slow
//! path.
//!
//! std makes two functions and a table for each place that initializes a
//! cell. Here it is one function: `fill`. `run` gets it as a pointer. The
//! behavior is the one of std, but a `LazyLock` whose initializer panicked
//! runs it again at the next use.

// As in `heap.rs`.
#![allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]

use std::cell::UnsafeCell;
use std::fmt;
use std::mem::MaybeUninit;
use std::ops::Deref;
use std::panic::{RefUnwindSafe, UnwindSafe};
use std::sync::Once;

/// A cell that gets its value once, from any thread.
pub struct OnceLock<T> {
    once: Once,
    /// Initialized when `once` is completed.
    value: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: as in std. A value can be made on one thread and dropped on another
// one, and all threads read it.
#[allow(unsafe_code)]
unsafe impl<T: Sync + Send> Sync for OnceLock<T> {}
impl<T: RefUnwindSafe + UnwindSafe> RefUnwindSafe for OnceLock<T> {}
impl<T: UnwindSafe> UnwindSafe for OnceLock<T> {}

/// The initializer, and where its value goes.
struct Fill<T, F> {
    init: Option<F>,
    value: *mut T,
}

/// Runs the initializer of a `Fill<T, F>`.
///
/// # Safety
///
/// `data` is a `Fill<T, F>`, and no other thread uses its value place.
#[allow(unsafe_code)]
unsafe fn fill<T, F: FnOnce() -> T>(data: *mut ()) {
    // SAFETY: the contract of this function.
    unsafe {
        let data = &mut *data.cast::<Fill<T, F>>();
        if let Some(init) = data.init.take() {
            data.value.write(init());
        }
    }
}

/// Runs `fill(data)`, or waits for the thread that does it for this cell.
///
/// # Safety
///
/// As `fill`, when no other thread uses `once`.
#[cold]
#[inline(never)]
#[allow(unsafe_code)]
unsafe fn run(once: &Once, fill: unsafe fn(*mut ()), data: *mut ()) {
    // SAFETY: the contract of this function. `once` keeps other threads out.
    once.call_once_force(|_| unsafe { fill(data) });
}

impl<T> OnceLock<T> {
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            once: Once::new(),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    #[inline]
    pub fn get(&self) -> Option<&T> {
        self.once.is_completed().then(|| {
            // SAFETY: the value is initialized and does not change again.
            #[allow(unsafe_code)]
            unsafe {
                (*self.value.get()).assume_init_ref()
            }
        })
    }

    #[inline]
    pub fn get_or_init<F: FnOnce() -> T>(&self, init: F) -> &T {
        if !self.once.is_completed() {
            let mut data = Fill::<T, F> {
                init: Some(init),
                value: self.value.get().cast(),
            };
            // SAFETY: `data` has the types of `fill`, and its value belongs
            // to `once`.
            #[allow(unsafe_code)]
            unsafe {
                run(&self.once, fill::<T, F>, (&raw mut data).cast());
            }
        }
        // SAFETY: the first thread that ran `fill` wrote the value.
        #[allow(unsafe_code)]
        unsafe {
            (*self.value.get()).assume_init_ref()
        }
    }

    /// Gives the value back when the cell has one.
    pub fn set(&self, value: T) -> Result<(), T> {
        let mut value = Some(value);
        self.get_or_init(|| value.take().expect("one call"));
        value.map_or(Ok(()), Err)
    }

    pub fn take(&mut self) -> Option<T> {
        let old = std::mem::take(self);
        old.once.is_completed().then(|| {
            // SAFETY: the value is initialized. `old` does not drop it.
            #[allow(unsafe_code)]
            unsafe {
                std::mem::ManuallyDrop::new(old)
                    .value
                    .get()
                    .cast::<T>()
                    .read()
            }
        })
    }
}

impl<T> Drop for OnceLock<T> {
    #[inline]
    fn drop(&mut self) {
        if self.once.is_completed() {
            // SAFETY: the value is initialized, and nothing reads it later.
            #[allow(unsafe_code)]
            unsafe {
                self.value.get_mut().assume_init_drop();
            }
        }
    }
}

impl<T> Default for OnceLock<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> From<T> for OnceLock<T> {
    fn from(value: T) -> Self {
        let cell = Self::new();
        cell.get_or_init(|| value);
        cell
    }
}

impl<T: Clone> Clone for OnceLock<T> {
    fn clone(&self) -> Self {
        self.get().cloned().map_or_else(Self::new, Self::from)
    }
}

impl<T: fmt::Debug> fmt::Debug for OnceLock<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OnceLock").field(&self.get()).finish()
    }
}

/// A value that its first use makes.
pub struct LazyLock<T> {
    cell: OnceLock<T>,
    init: fn() -> T,
}

impl<T> LazyLock<T> {
    #[inline]
    pub const fn new(init: fn() -> T) -> Self {
        Self {
            cell: OnceLock::new(),
            init,
        }
    }

    /// Makes the value now.
    #[inline]
    pub fn force(this: &Self) -> &T {
        this.cell.get_or_init(this.init)
    }
}

impl<T> Deref for LazyLock<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        Self::force(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn one_value_for_all_threads() {
        static RUNS: AtomicUsize = AtomicUsize::new(0);
        static TEXT: LazyLock<String> = LazyLock::new(|| {
            RUNS.fetch_add(1, Ordering::Relaxed);
            std::thread::yield_now();
            "made once".to_string()
        });
        let threads: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| TEXT.as_ptr() as usize))
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), TEXT.as_ptr() as usize);
        }
        assert_eq!(
            (TEXT.as_str(), RUNS.load(Ordering::Relaxed)),
            ("made once", 1)
        );
    }

    #[test]
    fn values_and_initializers_are_dropped_once() {
        let value = Arc::new(());
        let mut cell = OnceLock::new();
        assert!(cell.get().is_none() && cell.take().is_none());
        let panics = || cell.get_or_init(|| panic!("no value"));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(panics)).is_err());
        cell.set(value.clone()).unwrap();
        assert_eq!(cell.set(value.clone()), Err(value.clone()));
        assert!(Arc::ptr_eq(cell.get_or_init(Arc::default), &value));
        let copy = cell.clone();
        assert_eq!(Arc::strong_count(&value), 3);
        assert_eq!(cell.take(), Some(value.clone()));
        assert!(cell.get().is_none());
        drop(copy);
        assert_eq!(Arc::strong_count(&value), 1);
    }
}
