//! What a wasm module does not have, so that its code is not in the module:
//! - the debug switches of the port: environment variables with a name that
//!   starts with `GOPORT_`. On wasm each switch is a constant;
//! - threads (`OfThreads`).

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
            static VALUE: std::sync::OnceLock<$type> = std::sync::OnceLock::new();
            *VALUE.get_or_init(|| $value)
        }
    };
}

/// An `Arc` of what the threads of a pool share. Nothing can start a thread
/// on wasm, so the type has no value there: the compiler knows that no code
/// for the pool can run.
#[cfg(not(target_family = "wasm"))]
pub type OfThreads<T> = std::sync::Arc<T>;

#[cfg(target_family = "wasm")]
pub struct OfThreads<T> {
    never: std::convert::Infallible,
    data: std::marker::PhantomData<T>,
}

#[cfg(target_family = "wasm")]
impl<T> OfThreads<T> {
    /// # Panics
    ///
    /// Always.
    pub fn new(_: T) -> Self {
        unreachable!("wasm has no threads")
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
