//! `StoreOnly`: a field that only the checkers of a shared store fill.

/// False on wasm: it has no threads, so it has no store.
pub const HAS_STORE: bool = !cfg!(target_family = "wasm");

/// What a table has only when many threads use it.
///
/// On wasm `get` is the constant `None`. So the code for a store, which each
/// table and each kind of fact has a copy of, is not in the module.
#[derive(Clone, Debug)]
pub struct StoreOnly<T>(Option<T>);

impl<T> Default for StoreOnly<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> StoreOnly<T> {
    /// The value of `make` in a store, else nothing.
    #[must_use]
    pub fn new(store: bool, make: impl FnOnce() -> T) -> Self {
        Self((HAS_STORE && store).then(make))
    }

    #[expect(clippy::inline_always, reason = "it is on the hottest reads")]
    #[inline(always)]
    #[must_use]
    pub fn get(&self) -> Option<&T> {
        if HAS_STORE { self.0.as_ref() } else { None }
    }

    #[expect(clippy::inline_always, reason = "it is on the hottest reads")]
    #[inline(always)]
    #[must_use]
    pub fn is_some(&self) -> bool {
        self.get().is_some()
    }
}
