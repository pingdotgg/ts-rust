//! `StoreOnly`: a field that only the checkers of a shared store fill.

/// False on wasm: it has no threads, so it has no store.
pub const HAS_STORE: bool = !cfg!(target_family = "wasm");

#[cfg(not(target_family = "wasm"))]
type Value<T> = Option<T>;
#[cfg(target_family = "wasm")]
type Value<T> = std::marker::PhantomData<T>;

/// What a table has only when many threads use it.
///
/// On wasm it has no size, and `get` is the constant `None`. So the code for a
/// store, which each table and each kind of fact has a copy of, is not in the
/// module.
#[derive(Clone, Debug)]
pub struct StoreOnly<T>(Value<T>);

impl<T> Default for StoreOnly<T> {
    fn default() -> Self {
        Self(Value::default())
    }
}

#[cfg(not(target_family = "wasm"))]
impl<T> StoreOnly<T> {
    /// The value of `make` in a store, else nothing.
    #[must_use]
    pub fn new(store: bool, make: impl FnOnce() -> T) -> Self {
        Self(store.then(make))
    }

    #[expect(clippy::inline_always, reason = "it is on the hottest reads")]
    #[inline(always)]
    #[must_use]
    pub fn get(&self) -> Option<&T> {
        self.0.as_ref()
    }

    #[inline]
    #[must_use]
    pub fn get_mut(&mut self) -> Option<&mut T> {
        self.0.as_mut()
    }

    /// Takes the value out.
    pub fn take(&mut self) -> Option<T> {
        self.0.take()
    }
}

#[cfg(target_family = "wasm")]
impl<T> StoreOnly<T> {
    #[must_use]
    pub fn new(_: bool, _: impl FnOnce() -> T) -> Self {
        Self::default()
    }

    #[inline]
    #[must_use]
    pub fn get(&self) -> Option<&T> {
        None
    }

    #[inline]
    #[must_use]
    pub fn get_mut(&mut self) -> Option<&mut T> {
        None
    }

    pub fn take(&mut self) -> Option<T> {
        None
    }
}

impl<T> StoreOnly<T> {
    #[expect(clippy::inline_always, reason = "it is on the hottest reads")]
    #[inline(always)]
    #[must_use]
    pub fn is_some(&self) -> bool {
        self.get().is_some()
    }
}
