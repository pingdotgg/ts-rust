//! A large array of a fixed length whose memory goes back also in the wasm
//! module.

use std::ops::{Deref, DerefMut};

/// The slots of a hash table, which makes them new when it grows.
///
/// It is a `Box<[T]>`. Only its drop is different, and only on wasm: in the
/// module that npm/wasm ships, a `Box` frees nothing (`KeepAlloc`). This does.
#[derive(Clone, Debug)]
pub struct Slots<T>(Box<[T]>);

impl<T> From<Vec<T>> for Slots<T> {
    #[inline]
    fn from(list: Vec<T>) -> Self {
        Self(list.into_boxed_slice())
    }
}

// Not derived: that needs `T: Default`.
impl<T> Default for Slots<T> {
    #[inline]
    fn default() -> Self {
        Self(Box::default())
    }
}

impl<T> Deref for Slots<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> DerefMut for Slots<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

#[cfg(target_family = "wasm")]
impl<T> Drop for Slots<T> {
    fn drop(&mut self) {
        crate::alloc::give_back(std::mem::take(&mut self.0).into_vec());
    }
}
