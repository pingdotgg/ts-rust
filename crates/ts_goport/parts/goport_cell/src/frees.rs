//! `Frees`: a list, a text or a box whose memory goes back also in the wasm
//! module.

/// A `Vec`, `String` or `Box` that frees its memory when it drops.
///
/// Each of them does that already, but not in the module that npm/wasm ships
/// (`KeepAlloc`). So a large table there, or a list that each file or each
/// project of a build makes again, is a `Frees`. Native: the type itself.
#[cfg(not(target_family = "wasm"))]
pub type Frees<T> = T;

/// `value` as a `Frees`.
#[cfg(not(target_family = "wasm"))]
#[inline]
pub const fn frees<T>(value: T) -> Frees<T> {
    value
}

#[cfg(target_family = "wasm")]
pub use wasm::{Frees, frees};

#[cfg(target_family = "wasm")]
mod wasm {
    use crate::alloc::{Block, give_back};
    use std::mem::ManuallyDrop;
    use std::ops::{Deref, DerefMut};

    #[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Frees<T: Block>(ManuallyDrop<T>);

    #[inline]
    pub const fn frees<T: Block>(value: T) -> Frees<T> {
        Frees(ManuallyDrop::new(value))
    }

    impl<T: Block> Deref for Frees<T> {
        type Target = T;
        #[inline]
        fn deref(&self) -> &T {
            &self.0
        }
    }

    impl<T: Block> DerefMut for Frees<T> {
        #[inline]
        fn deref_mut(&mut self) -> &mut T {
            &mut self.0
        }
    }

    // `iter` and `iter_mut` come through `Deref`.
    #[allow(clippy::into_iter_without_iter)]
    impl<'a, T: Block> IntoIterator for &'a Frees<T>
    where
        &'a T: IntoIterator,
    {
        type Item = <&'a T as IntoIterator>::Item;
        type IntoIter = <&'a T as IntoIterator>::IntoIter;
        #[inline]
        fn into_iter(self) -> Self::IntoIter {
            (**self).into_iter()
        }
    }

    #[allow(clippy::into_iter_without_iter)]
    impl<'a, T: Block> IntoIterator for &'a mut Frees<T>
    where
        &'a mut T: IntoIterator,
    {
        type Item = <&'a mut T as IntoIterator>::Item;
        type IntoIter = <&'a mut T as IntoIterator>::IntoIter;
        #[inline]
        fn into_iter(self) -> Self::IntoIter {
            (**self).into_iter()
        }
    }

    impl<T: Block> Drop for Frees<T> {
        #[inline]
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            // SAFETY: nothing uses the value after this.
            give_back(unsafe { ManuallyDrop::take(&mut self.0) });
        }
    }
}
