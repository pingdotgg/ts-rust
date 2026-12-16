//! What a wasm module does not have, so that its code is not in the module:
//! - the debug switches of the port: environment variables with a name that
//!   starts with `GOPORT_`. On wasm each switch is a constant;
//! - threads. Nothing can start one, so `Threads` and `OfThreads` have no
//!   value on wasm: the compiler knows that no code that has one can run.

/// True when the process can have more than one thread.
pub const THREADS: bool = !cfg!(target_family = "wasm");

/// The value of the switch `name`. `None` on wasm.
#[inline]
#[must_use]
pub fn var(name: &str) -> Option<String> {
    if cfg!(target_family = "wasm") {
        return None;
    }
    std::env::var(name).ok()
}

/// `read_once!(Type, value)`: the `value` of the first read in the process,
/// for a value that switches decide. On wasm it is `value` each time, which
/// is a constant there (see `switch::var`).
#[macro_export]
macro_rules! read_once {
    ($type:ty, $value:expr) => {
        if cfg!(target_family = "wasm") {
            $value
        } else {
            static VALUE: goport_cell::once::OnceLock<$type> = goport_cell::once::OnceLock::new();
            *VALUE.get_or_init(|| $value)
        }
    };
}

/// A field of a struct that only a program with threads makes.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Default)]
pub struct Threads;

#[cfg(target_family = "wasm")]
#[derive(Clone, Copy)]
pub enum Threads {}

#[cfg(target_family = "wasm")]
impl Default for Threads {
    fn default() -> Self {
        unreachable!("wasm has no threads")
    }
}

/// An `Arc` of what the threads of a pool share.
#[cfg(not(target_family = "wasm"))]
pub type OfThreads<T> = std::sync::Arc<T>;

#[cfg(target_family = "wasm")]
pub struct OfThreads<T> {
    never: Threads,
    data: std::marker::PhantomData<T>,
}

#[cfg(target_family = "wasm")]
impl<T> OfThreads<T> {
    pub fn new(_: T) -> Self {
        Self::default()
    }

    pub fn ptr_eq(this: &Self, _: &Self) -> bool {
        match this.never {}
    }
}

#[cfg(target_family = "wasm")]
impl<T> Default for OfThreads<T> {
    fn default() -> Self {
        let never = Threads::default();
        match never {}
    }
}

#[cfg(target_family = "wasm")]
impl<T> Clone for OfThreads<T> {
    fn clone(&self) -> Self {
        match self.never {}
    }
}

#[cfg(target_family = "wasm")]
impl<T> std::ops::Deref for OfThreads<T> {
    type Target = T;
    fn deref(&self) -> &T {
        match self.never {}
    }
}
