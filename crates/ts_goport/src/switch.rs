//! The debug switches of the port: environment variables with a name that
//! starts with `GOPORT_`. A wasm module has none. There each switch is a
//! constant, so the code of its other side is not in the module.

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
