//! What a wasm module does not have, so that its code is not in the module:
//! - the debug switches of the port: environment variables with a name that
//!   starts with `GOPORT_`. On wasm each switch is a constant;
//! - threads (`NoThreads`).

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

/// Nothing can start a thread on wasm. A type that works with threads has a
/// field of this type there, so it has no value, and the compiler knows that
/// no code for it can run.
#[cfg(target_family = "wasm")]
pub struct NoThreads(std::convert::Infallible);

#[cfg(target_family = "wasm")]
impl NoThreads {
    /// # Panics
    ///
    /// Always.
    #[must_use]
    pub fn new() -> Self {
        unreachable!("wasm has no threads")
    }
}
