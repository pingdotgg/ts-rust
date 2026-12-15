//! `SmallVec` and `smallvec!`: a list with room for its first elements in
//! place, for the short lists that hot code makes and drops.
//!
//! On wasm it is a `Vec` with the same name. `smallvec` has its own code to
//! grow and to drop for each element type and each length, which is 25 KB of
//! the module. A `Vec` shares that code with the other lists, and takes the
//! same number of instructions there.

#[cfg(not(target_family = "wasm"))]
pub use smallvec::{SmallVec, smallvec};

#[cfg(target_family = "wasm")]
pub use {crate::smallvec, wasm::SmallVec};

#[cfg(target_family = "wasm")]
mod wasm {
    use crate::alloc::give_back;
    use std::borrow::Borrow;
    use std::fmt;
    use std::hash::{Hash, Hasher};
    use std::ops::{Deref, DerefMut};

    /// `[T; N]`, as the parameter of `SmallVec`.
    pub trait Array {
        type Item;
        const LEN: usize;
    }

    impl<T, const N: usize> Array for [T; N] {
        type Item = T;
        const LEN: usize = N;
    }

    /// The part of `smallvec::SmallVec` that the port uses. The rest is `Vec`.
    pub struct SmallVec<A: Array>(Vec<A::Item>);

    impl<A: Array> SmallVec<A> {
        #[must_use]
        pub const fn new() -> Self {
            Self(Vec::new())
        }

        #[must_use]
        pub fn with_capacity(n: usize) -> Self {
            Self(Vec::with_capacity(n))
        }

        #[must_use]
        pub const fn from_vec(list: Vec<A::Item>) -> Self {
            Self(list)
        }

        #[must_use]
        pub fn from_slice(list: &[A::Item]) -> Self
        where
            A::Item: Copy,
        {
            Self(list.to_vec())
        }

        #[must_use]
        pub fn from_elem(value: A::Item, n: usize) -> Self
        where
            A::Item: Clone,
        {
            Self(vec![value; n])
        }

        #[must_use]
        pub fn into_vec(mut self) -> Vec<A::Item> {
            std::mem::take(&mut self.0)
        }

        /// The number of elements that a native list has in place.
        #[must_use]
        pub const fn inline_size(&self) -> usize {
            A::LEN
        }
    }

    /// The memory of these lists goes back at once: there are many of them.
    impl<A: Array> Drop for SmallVec<A> {
        fn drop(&mut self) {
            give_back(std::mem::take(&mut self.0));
        }
    }

    impl<A: Array> Deref for SmallVec<A> {
        type Target = Vec<A::Item>;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl<A: Array> DerefMut for SmallVec<A> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.0
        }
    }

    impl<A: Array> Default for SmallVec<A> {
        fn default() -> Self {
            Self::new()
        }
    }

    impl<A: Array<Item: Clone>> Clone for SmallVec<A> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<A: Array<Item: fmt::Debug>> fmt::Debug for SmallVec<A> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl<A: Array<Item: PartialEq>> PartialEq for SmallVec<A> {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl<A: Array<Item: Eq>> Eq for SmallVec<A> {}

    impl<A: Array<Item: Hash>> Hash for SmallVec<A> {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.0.hash(state);
        }
    }

    impl<A: Array> Borrow<[A::Item]> for SmallVec<A> {
        fn borrow(&self) -> &[A::Item] {
            &self.0
        }
    }

    impl<A: Array> FromIterator<A::Item> for SmallVec<A> {
        fn from_iter<I: IntoIterator<Item = A::Item>>(items: I) -> Self {
            Self(items.into_iter().collect())
        }
    }

    impl<'a, A: Array> IntoIterator for &'a SmallVec<A> {
        type Item = &'a A::Item;
        type IntoIter = std::slice::Iter<'a, A::Item>;

        fn into_iter(self) -> Self::IntoIter {
            self.0.iter()
        }
    }

    impl<'a, A: Array> IntoIterator for &'a mut SmallVec<A> {
        type Item = &'a mut A::Item;
        type IntoIter = std::slice::IterMut<'a, A::Item>;

        fn into_iter(self) -> Self::IntoIter {
            self.0.iter_mut()
        }
    }

    impl<A: Array<Item: Copy>> IntoIterator for SmallVec<A> {
        type Item = A::Item;
        type IntoIter = IntoIter<A>;

        fn into_iter(self) -> IntoIter<A> {
            IntoIter {
                list: self,
                next: 0,
            }
        }
    }

    /// The elements of a list. The memory of the list goes back at the end.
    pub struct IntoIter<A: Array> {
        list: SmallVec<A>,
        next: usize,
    }

    impl<A: Array<Item: Copy>> Iterator for IntoIter<A> {
        type Item = A::Item;

        fn next(&mut self) -> Option<A::Item> {
            let item = self.list.get(self.next).copied();
            self.next += 1;
            item
        }
    }
}

/// `smallvec::smallvec!` for the list of wasm.
#[cfg(target_family = "wasm")]
#[macro_export]
macro_rules! smallvec {
    ($($list:tt)*) => {
        $crate::small::SmallVec::from_vec(vec![$($list)*])
    };
}
