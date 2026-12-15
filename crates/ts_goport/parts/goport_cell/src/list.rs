//! Lists and strings in the object heap, and the `heap_struct!` macro.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::heap::{self, Bump, raw};
use std::marker::PhantomData;

/// A value that a heap field can hold: a plain number, a flags type, an enum
/// that is stored as a number, or a handle.
pub trait Scalar: Copy + 'static {
    /// Bytes of the field: 1, 2, 4 or 8.
    const SIZE: usize;
    fn load(h: u32, offset: usize) -> Self;
    fn store(h: u32, offset: usize, value: Self);
}

macro_rules! scalar_int {
    ($($int:ty, $load:ident, $store:ident;)*) => {$(
        impl Scalar for $int {
            const SIZE: usize = size_of::<$int>();
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                raw::$load(h, offset)
            }
            #[inline(always)]
            fn store(h: u32, offset: usize, value: Self) {
                raw::$store(h, offset, value);
            }
        }
    )*};
}
scalar_int! {
    u8, load8, store8;
    u16, load16, store16;
    u32, load32, store32;
    u64, load64, store64;
}

impl Scalar for i32 {
    const SIZE: usize = 4;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        raw::load32(h, offset).cast_signed()
    }
    #[inline(always)]
    fn store(h: u32, offset: usize, value: Self) {
        raw::store32(h, offset, value.cast_unsigned());
    }
}

impl Scalar for bool {
    const SIZE: usize = 1;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        raw::load8(h, offset) != 0
    }
    #[inline(always)]
    fn store(h: u32, offset: usize, value: Self) {
        raw::store8(h, offset, u8::from(value));
    }
}

/// A `Scalar` of 4 bytes: a handle or another `u32` newtype. Lists hold them.
pub trait Word: Copy + 'static {
    fn to_bits(self) -> u32;
    fn from_bits(bits: u32) -> Self;
}

impl Word for u32 {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        bits
    }
}

/// Makes `Scalar` and `Word` for a `u32` newtype whose field is visible.
#[macro_export]
macro_rules! word {
    ($($ty:ident)*) => {$(
        impl $crate::list::Word for $ty {
            #[inline(always)]
            fn to_bits(self) -> u32 {
                self.0
            }
            #[inline(always)]
            fn from_bits(bits: u32) -> Self {
                Self(bits)
            }
        }
        $crate::word_scalar!($ty);
    )*};
}

/// Makes `Scalar` for a type that has `Word`.
#[macro_export]
macro_rules! word_scalar {
    ($ty:ty) => {
        impl $crate::list::Scalar for $ty {
            const SIZE: usize = 4;
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                $crate::list::Word::from_bits($crate::heap::raw::load32(h, offset))
            }
            #[inline(always)]
            fn store(h: u32, offset: usize, value: Self) {
                $crate::heap::raw::store32(h, offset, $crate::list::Word::to_bits(value));
            }
        }
    };
}

/// Defines a handle type and its fields:
///
/// ```ignore
/// heap_struct! {
///     /// Go `*ast.FlowNode`.
///     pub struct FlowNode: 16 {
///         flags, set_flags: FlowFlags = 0;
///         node, set_node: Node = 4;
///         antecedent, set_antecedent: FlowNode = 8;
///     }
/// }
/// ```
///
/// The number after the name is the size in bytes and the number after a
/// field its byte offset. The type is `Copy`, 4 bytes, `NIL` by default, and
/// compares by identity, as a Go pointer. A getter of `NIL` returns zero (nil,
/// false, no flags). Fields in brackets before the braces
/// (`[ name, publish_name: Type = 16; ]`) are filled while other threads
/// read them: `name()` sees all that the value refers to, and
/// `publish_name` keeps the first value.
#[macro_export]
macro_rules! heap_struct {
    ($($(#[$meta:meta])* $vis:vis struct $name:ident : $size:literal
        $([ $($(#[$lmeta:meta])* $lget:ident, $publish:ident : $lty:ty = $loffset:expr;)* ])?
        { $($(#[$fmeta:meta])* $get:ident, $set:ident : $ty:ty = $offset:expr;)* }
    )*) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        #[repr(transparent)]
        $vis struct $name(u32);

        impl $crate::list::Word for $name {
            #[inline(always)]
            fn to_bits(self) -> u32 {
                self.0
            }
            #[inline(always)]
            fn from_bits(bits: u32) -> Self {
                Self(bits)
            }
        }
        $crate::word_scalar!($name);

        #[allow(dead_code)]
        impl $name {
            /// Go `nil`.
            pub const NIL: Self = Self(0);
            /// The bytes of one object.
            pub const BYTES: usize = $size;

            #[inline(always)]
            pub const fn is_nil(self) -> bool {
                self.0 == 0
            }
            #[inline(always)]
            pub const fn is_some(self) -> bool {
                self.0 != 0
            }
            /// The handle, for keys, hashes and packed words.
            #[inline(always)]
            pub const fn bits(self) -> u32 {
                self.0
            }
            /// The handle with these bits (`bits`).
            #[inline(always)]
            pub const fn of(bits: u32) -> Self {
                Self(bits)
            }
            /// A new object of zeros.
            #[inline(always)]
            pub fn alloc(heap: &$crate::heap::Bump) -> Self {
                Self(heap.alloc_bytes(Self::BYTES))
            }
            $(
                $(#[$fmeta])*
                #[inline(always)]
                pub fn $get(self) -> $ty {
                    const { $crate::list::check_field::<$ty>($offset, $size) };
                    <$ty as $crate::list::Scalar>::load(self.0, $offset)
                }
                #[inline(always)]
                pub fn $set(self, value: $ty) {
                    const { $crate::list::check_field::<$ty>($offset, $size) };
                    <$ty as $crate::list::Scalar>::store(self.0, $offset, value);
                }
            )*
            $($(
                $(#[$lmeta])*
                #[inline(always)]
                pub fn $lget(self) -> $lty {
                    const { $crate::list::check_field::<$lty>($loffset, $size) };
                    $crate::list::Word::from_bits($crate::heap::raw::load32_acquire(self.0, $loffset))
                }
                /// Sets the field when it is still nil, and returns its value.
                #[inline]
                pub fn $publish(self, value: $lty) -> $lty {
                    $crate::list::Word::from_bits($crate::heap::raw::publish32(
                        self.0, $loffset, $crate::list::Word::to_bits(value),
                    ))
                }
            )*)?
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                $crate::list::debug_handle(stringify!($name), self.0, f)
            }
        }
    )*};
}

/// Compile-time check of a field of `heap_struct!`.
#[doc(hidden)]
pub const fn check_field<T: Scalar>(offset: usize, size: usize) {
    assert!(
        offset.is_multiple_of(T::SIZE),
        "a heap field is not aligned"
    );
    assert!(
        offset + T::SIZE <= size,
        "a heap field is outside its object"
    );
}

/// One `Debug` for all handle types: `Name#bits`.
#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn debug_handle(name: &str, bits: u32, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(f, "{name}#{bits}")
}

// ── List ──────────────────────────────────────────────────────────────

/// Go `[]T` that is not written again after it is made, for a `T` that a
/// heap field can hold. 4 bytes: the handle of a length word and the
/// elements after it. A copy shares the elements, as a Go slice does. `NIL`
/// is Go's nil slice and `EMPTY` an empty slice that is not nil. Both have
/// length 0.
#[repr(transparent)]
pub struct List<T>(u32, PhantomData<fn() -> T>);

impl<T> Clone for List<T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for List<T> {}
impl<T> Default for List<T> {
    #[inline(always)]
    fn default() -> Self {
        Self::NIL
    }
}
impl<T> std::fmt::Debug for List<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        debug_handle("List", self.0, f)
    }
}
impl<T: 'static> Word for List<T> {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self.0
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        Self(bits, PhantomData)
    }
}
impl<T: 'static> Scalar for List<T> {
    const SIZE: usize = 4;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        Self::from_bits(raw::load32(h, offset))
    }
    #[inline(always)]
    fn store(h: u32, offset: usize, value: Self) {
        raw::store32(h, offset, value.0);
    }
}

impl<T> List<T> {
    pub const NIL: Self = Self(heap::NIL, PhantomData);
    pub const EMPTY: Self = Self(heap::EMPTY, PhantomData);

    /// Go `s == nil`.
    #[inline(always)]
    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0 == heap::NIL
    }

    /// The identity of the list (Go: the address of its first element).
    #[inline(always)]
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[inline(always)]
    #[must_use]
    pub fn len(self) -> usize {
        raw::load32(self.0, 0) as usize
    }

    #[inline(always)]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
}

impl<T: Scalar> List<T> {
    /// The offset of element 0.
    const FIRST: usize = if T::SIZE > 4 { T::SIZE } else { 4 };

    /// A list of the elements of `items`; `EMPTY` when there are none.
    pub fn new(heap: &Bump, items: &[T]) -> Self {
        Self::build(heap, items.len(), |i| items[i])
    }

    /// A list of `n` elements made by `make`; `EMPTY` when `n` is 0.
    #[inline]
    pub fn build(heap: &Bump, n: usize, mut make: impl FnMut(usize) -> T) -> Self {
        if n == 0 {
            return Self::EMPTY;
        }
        let h = heap.alloc_bytes(Self::FIRST + n * T::SIZE);
        for i in 0..n {
            T::store(h, Self::FIRST + i * T::SIZE, make(i));
        }
        raw::store32(h, 0, n as u32);
        Self(h, PhantomData)
    }

    #[inline(always)]
    fn element(self, i: usize) -> T {
        T::load(self.0, Self::FIRST + i * T::SIZE)
    }

    /// Element `i`.
    ///
    /// # Panics
    ///
    /// At the end of the list, as Go does.
    #[inline(always)]
    #[must_use]
    #[track_caller]
    pub fn at(self, i: usize) -> T {
        if i >= self.len() {
            index_panic(i, self.len());
        }
        self.element(i)
    }

    #[inline(always)]
    #[must_use]
    pub fn get(self, i: usize) -> Option<T> {
        (i < self.len()).then(|| self.element(i))
    }

    #[inline(always)]
    #[must_use]
    pub fn first(self) -> Option<T> {
        self.get(0)
    }

    #[inline(always)]
    #[must_use]
    pub fn last(self) -> Option<T> {
        self.len().checked_sub(1).map(|i| self.element(i))
    }

    #[inline(always)]
    #[must_use]
    pub fn iter(self) -> ListIter<T> {
        ListIter {
            list: self,
            next: 0,
            end: self.len(),
        }
    }

    #[must_use]
    pub fn to_vec(self) -> Vec<T> {
        self.iter().collect()
    }
}

impl<T: Word + Scalar> List<T> {
    #[inline]
    #[must_use]
    pub fn contains(self, item: T) -> bool {
        words_contain(List::from_bits(self.0), item.to_bits())
    }

    /// True when both lists have the same elements in the same order.
    #[inline]
    #[must_use]
    pub fn same_elements(self, other: Self) -> bool {
        self.0 == other.0 || words_equal(List::from_bits(self.0), List::from_bits(other.0))
    }
}

/// One copy for all element types.
#[inline(never)]
fn words_contain(list: List<u32>, bits: u32) -> bool {
    list.iter().any(|b| b == bits)
}

#[inline(never)]
fn words_equal(a: List<u32>, b: List<u32>) -> bool {
    a.len() == b.len() && a.iter().eq(b.iter())
}

#[cold]
#[inline(never)]
#[track_caller]
fn index_panic(i: usize, len: usize) -> ! {
    panic!("runtime error: index out of range [{i}] with length {len}")
}

/// The elements of a `List`, in order.
pub struct ListIter<T> {
    list: List<T>,
    next: usize,
    end: usize,
}

impl<T> Clone for ListIter<T> {
    fn clone(&self) -> Self {
        Self { ..*self }
    }
}

impl<T: Scalar> Iterator for ListIter<T> {
    type Item = T;
    #[inline(always)]
    fn next(&mut self) -> Option<T> {
        if self.next == self.end {
            return None;
        }
        let i = self.next;
        self.next += 1;
        Some(self.list.element(i))
    }
    #[inline(always)]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.end - self.next;
        (left, Some(left))
    }
}
impl<T: Scalar> ExactSizeIterator for ListIter<T> {}
impl<T: Scalar> DoubleEndedIterator for ListIter<T> {
    #[inline(always)]
    fn next_back(&mut self) -> Option<T> {
        if self.next == self.end {
            return None;
        }
        self.end -= 1;
        Some(self.list.element(self.end))
    }
}
impl<T: Scalar> IntoIterator for List<T> {
    type Item = T;
    type IntoIter = ListIter<T>;
    #[inline(always)]
    fn into_iter(self) -> ListIter<T> {
        self.iter()
    }
}

// ── Str ───────────────────────────────────────────────────────────────

/// Go `string` that lives in the heap: the handle of a length word and the
/// UTF-8 bytes after it. `==` compares the text. An interned name has its
/// own type, which compares handles.
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
pub struct Str(u32);

impl Str {
    pub const NIL: Self = Self(heap::NIL);
    pub const EMPTY: Self = Self(heap::EMPTY);

    pub(crate) fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    #[inline(always)]
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The text. It lives as long as the owner of the string.
    #[inline]
    #[must_use]
    pub fn as_str(self) -> &'static str {
        let bytes = raw::bytes(self.0, 4, raw::load32(self.0, 0) as usize);
        // SAFETY: only `Bump::str` makes a `Str` that is not empty, from a
        // `str`, and its bytes never change.
        #[allow(unsafe_code)]
        unsafe {
            std::str::from_utf8_unchecked(bytes)
        }
    }
}

impl Scalar for Str {
    const SIZE: usize = 4;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        Self(raw::load32(h, offset))
    }
    #[inline(always)]
    fn store(h: u32, offset: usize, value: Self) {
        raw::store32(h, offset, value.0);
    }
}

impl std::ops::Deref for Str {
    type Target = str;
    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl PartialEq for Str {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || self.as_str() == other.as_str()
    }
}
impl Eq for Str {}
impl std::fmt::Debug for Str {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}
impl std::fmt::Display for Str {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    heap_struct! {
        /// A test object.
        struct Pair: 24 [ first, publish_first: Pair = 20; ] {
            flags, set_flags: u32 = 0;
            small, set_small: u16 = 4;
            on, set_on: bool = 6;
            other, set_other: Pair = 8;
            items, set_items: List<Pair> = 12;
            text, set_text: Str = 16;
        }
    }

    #[test]
    fn fields_lists_and_strings() {
        assert_eq!(size_of::<Pair>(), 4);
        assert!(Pair::NIL.is_nil() && Pair::NIL.other().is_nil() && Pair::NIL.items().is_empty());
        assert_eq!(Pair::NIL.text().as_str(), "");
        let heap = Bump::new();
        let a = Pair::alloc(&heap);
        let b = Pair::alloc(&heap);
        a.set_flags(7);
        a.set_small(300);
        a.set_on(true);
        a.set_other(b);
        a.set_text(heap.str("héllo"));
        a.set_items(List::new(&heap, &[b, a, b]));
        assert_eq!((a.flags(), a.small(), a.on(), a.other()), (7, 300, true, b));
        assert_eq!(b.flags(), 0);
        assert_eq!(a.text().as_str(), "héllo");
        assert_eq!(a.items().iter().collect::<Vec<_>>(), [b, a, b]);
        assert_eq!(a.items().iter().rev().nth(1), Some(a));
        assert!(a.items().contains(a) && !b.items().contains(a));
        assert_eq!(
            (a.publish_first(b), a.publish_first(a), a.first()),
            (b, b, b)
        );
        assert!(List::<Pair>::NIL.is_nil() && !List::<Pair>::EMPTY.is_nil());
        assert!(List::<Pair>::EMPTY.is_empty());
        let big = List::build(&heap, 100_000, |i| Pair::of(i as u32));
        assert_eq!(big.at(99_999).bits(), 99_999);
        let wide = List::new(&heap, &[1u64 << 40, 7]);
        assert_eq!((wide.at(0), wide.last()), (1 << 40, Some(7)));
        assert_eq!(
            big.iter().map(|p| u64::from(p.bits())).sum::<u64>(),
            99_999 * 50_000
        );
    }

    #[test]
    #[should_panic(expected = "index out of range [3] with length 3")]
    fn index_past_the_end_panics() {
        let heap = Bump::new();
        let _ = List::new(&heap, &[1u32, 2, 3]).at(3);
    }

    #[test]
    fn a_dropped_owner_gives_its_chunks_back_as_zeros() {
        let heap = Bump::new();
        let mut last = Pair::NIL;
        for i in 0..10_000 {
            last = Pair::alloc(&heap);
            assert_eq!((last.flags(), last.other()), (0, Pair::NIL));
            last.set_flags(i + 1);
        }
        assert!(heap.bytes() >= 240_000);
        drop(heap);
        assert_eq!(last.flags(), 0);
        let again = Bump::new();
        for _ in 0..10_000 {
            assert_eq!(Pair::alloc(&again).flags(), 0);
        }
    }
}
