//! Lists and strings in the object heap, and the `heap_struct!` macro.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::heap::{self, Bump, raw};
use std::marker::PhantomData;

/// A value that a heap field can hold: a plain number, a flags type, an enum
/// that is stored as a number, or a handle. Another crate implements it with
/// the macros of this one: they are correct for each type that they accept.
///
/// # Safety
///
/// `load` and `store` access only the `SIZE` bytes at the offset. With
/// `PLAIN`, any bytes there are a valid value.
#[allow(unsafe_code)]
pub unsafe trait Scalar: Copy + 'static {
    /// The stored bytes are the bytes of the value in memory, so a `List`
    /// gives its elements as a slice.
    const PLAIN: bool = false;
    /// Bytes of the field: 1, 2, 4 or 8.
    const SIZE: usize;
    fn load(h: u32, offset: usize) -> Self;
    #[cfg_attr(debug_assertions, track_caller)]
    fn store(h: u32, offset: usize, value: Self);
}

macro_rules! scalar_int {
    ($($int:ty, $load:ident, $store:ident;)*) => {$(
        // SAFETY: the field has the size of the number.
        #[allow(unsafe_code)]
        unsafe impl Scalar for $int {
            const SIZE: usize = size_of::<$int>();
            const PLAIN: bool = true;
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                raw::$load(h, offset)
            }
            #[inline(always)]
            #[cfg_attr(debug_assertions, track_caller)]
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

macro_rules! scalar_signed {
    ($($int:ty: $unsigned:ty;)*) => {$(
        // SAFETY: as for the unsigned number, which has the same size.
        #[allow(unsafe_code)]
        unsafe impl Scalar for $int {
            const SIZE: usize = size_of::<$int>();
            const PLAIN: bool = true;
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                <$unsigned>::load(h, offset).cast_signed()
            }
            #[inline(always)]
            #[cfg_attr(debug_assertions, track_caller)]
            fn store(h: u32, offset: usize, value: Self) {
                <$unsigned>::store(h, offset, value.cast_unsigned());
            }
        }
    )*};
}
scalar_signed! { i8: u8; i16: u16; i32: u32; i64: u64; }

// SAFETY: as for `u64`. Any bits are an `f64`.
#[allow(unsafe_code)]
unsafe impl Scalar for f64 {
    const SIZE: usize = 8;
    const PLAIN: bool = true;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        Self::from_bits(raw::load64(h, offset))
    }
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    fn store(h: u32, offset: usize, value: Self) {
        raw::store64(h, offset, value.to_bits());
    }
}

// SAFETY: as for `u8`, and not `PLAIN`.
#[allow(unsafe_code)]
unsafe impl Scalar for bool {
    const SIZE: usize = 1;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        raw::load8(h, offset) != 0
    }
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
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
        $crate::scalar_newtype!($ty: u32;);
    )*};
}

/// Makes `Scalar` for a type that has `Word` and is no newtype.
#[macro_export]
macro_rules! word_scalar {
    ($ty:ty) => {
        // SAFETY: as for `u32`, and not `PLAIN`.
        unsafe impl $crate::list::Scalar for $ty {
            const SIZE: usize = 4;
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                $crate::list::Word::from_bits($crate::heap::raw::load32(h, offset))
            }
            #[inline(always)]
            #[cfg_attr(debug_assertions, track_caller)]
            fn store(h: u32, offset: usize, value: Self) {
                $crate::heap::raw::store32(h, offset, $crate::list::Word::to_bits(value));
            }
        }
    };
}

/// Makes `Scalar` for a newtype of a `Scalar` whose field is visible.
// The lint `unsafe_code` of the other crates does not see what a macro of this
// crate makes, and `forbid` refuses an `allow` there.
#[macro_export]
macro_rules! scalar_newtype {
    ($($ty:ty: $inner:ty;)*) => {$(
        // SAFETY: as for the inner type. `Self(..)` compiles only for a type
        // with this one field, so with the same size it has the same bytes.
        unsafe impl $crate::list::Scalar for $ty {
            const SIZE: usize = <$inner as $crate::list::Scalar>::SIZE;
            const PLAIN: bool = <$inner as $crate::list::Scalar>::PLAIN
                && size_of::<$ty>() == size_of::<$inner>();
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                Self(<$inner as $crate::list::Scalar>::load(h, offset))
            }
            #[inline(always)]
            #[cfg_attr(debug_assertions, track_caller)]
            fn store(h: u32, offset: usize, value: Self) {
                <$inner as $crate::list::Scalar>::store(h, offset, value.0);
            }
        }
    )*};
}

/// Makes `Scalar` for a `u8` enum. `(Kind: A B; C)` names the variants in the
/// order of their numbers, the last one after the `;`: for a field that is
/// written before the handle is known and never again. `(Kind, [..])` is for
/// a field that can change; a number that no variant has is the first one.
#[macro_export]
macro_rules! scalar_enum {
    ($ty:ident: $($variant:ident)*; $last:ident) => {
        // SAFETY: as for `u8`, and not `PLAIN`.
        unsafe impl $crate::list::Scalar for $ty {
            const SIZE: usize = 1;
            // PERF: the tests of the caller become tests of the number.
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                const { assert!([$(Self::$variant),*].len() == Self::$last as usize) };
                let n = $crate::heap::raw::constant8(h, offset);
                $(if n == Self::$variant as u8 {
                    return Self::$variant;
                })*
                Self::$last
            }
            #[inline(always)]
            fn store(h: u32, offset: usize, value: Self) {
                <u8 as $crate::list::Scalar>::store(h, offset, value as u8);
            }
        }
    };
    ($ty:ty, $all:expr) => {
        // SAFETY: as for `u8`, and not `PLAIN`.
        unsafe impl $crate::list::Scalar for $ty {
            const SIZE: usize = 1;
            #[inline(always)]
            fn load(h: u32, offset: usize) -> Self {
                let n = <u8 as $crate::list::Scalar>::load(h, offset) as usize;
                const ALL: &[$ty] = &$all;
                if n < ALL.len() { ALL[n] } else { ALL[0] }
            }
            #[inline(always)]
            fn store(h: u32, offset: usize, value: Self) {
                <u8 as $crate::list::Scalar>::store(h, offset, value as u8);
            }
        }
    };
}

/// Defines a handle type and its fields:
///
/// ```ignore
/// heap_struct! {
///     /// Go `*ast.FlowNode`.
///     pub struct FlowNode: (16) {
///         flags, set_flags: FlowFlags = 0;
///         node, set_node: Node = 4;
///         antecedent, set_antecedent: FlowNode = 8;
///     }
/// }
/// ```
///
/// The number after the name is the size in bytes and the number after a
/// field its byte offset. Both can be constant expressions. The type is
/// `Copy`, 4 bytes, `NIL` by default, and compares by identity, as a Go
/// pointer. It has no order: Go orders such objects by an id field. A getter of `NIL` returns zero (nil,
/// false, no flags). Fields in brackets before the braces
/// (`[ name, publish_name: Type = 16; ]`) are filled while other threads
/// read them: `name()` sees all that the value refers to, and
/// `publish_name` keeps the first value. A third name
/// (`[ name, publish_name, name_fact: Type = 16; ]`) gives the field as a
/// `Fact`, which can be in a group (`fact::commit`). A field with `lazy`
/// after its offset (`t, set_t: Type = 8, lazy;`) is nil until its value is
/// computed: see `lazy.rs`.
#[macro_export]
macro_rules! heap_struct {
    ($($(#[$meta:meta])* $vis:vis struct $name:ident : ($size:expr)
        $([ $($(#[$lmeta:meta])* $lget:ident $(, $publish:ident $(, $fact:ident)?)? : $lty:ty = $loffset:expr;)* ])?
        { $($(#[$fmeta:meta])* $get:ident, $set:ident : $ty:ty = $offset:expr $(, $lazy:ident)?;)* }
    )*) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
        #[repr(transparent)]
        $vis struct $name(u32);

        $crate::word!($name);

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
                    $crate::load_field!($ty, self.0, $offset $(, $lazy)?)
                }
                #[inline(always)]
                #[cfg_attr(debug_assertions, track_caller)]
                pub fn $set(self, value: $ty) {
                    const { $crate::list::check_field::<$ty>($offset, $size) };
                    $crate::store_field!($ty, self.0, $offset, value $(, $lazy)?);
                }
            )*
            $($(
                $crate::fact_field! {
                    $size; $(#[$lmeta])* $lget $(, $publish $(, $fact)?)? : $lty = $loffset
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

/// The read of a field of `heap_struct!`.
#[doc(hidden)]
#[macro_export]
macro_rules! load_field {
    ($ty:ty, $h:expr, $offset:expr) => {
        <$ty as $crate::list::Scalar>::load($h, $offset)
    };
    ($ty:ty, $h:expr, $offset:expr, lazy) => {
        $crate::lazy::load::<$ty>($h, $offset)
    };
}

/// The write of a field of `heap_struct!`.
#[doc(hidden)]
#[macro_export]
macro_rules! store_field {
    ($ty:ty, $h:expr, $offset:expr, $value:expr) => {
        <$ty as $crate::list::Scalar>::store($h, $offset, $value)
    };
    ($ty:ty, $h:expr, $offset:expr, $value:expr, lazy) => {
        $crate::lazy::store::<$ty>($h, $offset, $value)
    };
}

/// The methods of a field in brackets of `heap_struct!`.
#[doc(hidden)]
#[macro_export]
macro_rules! fact_field {
    ($size:expr; $(#[$meta:meta])* $get:ident : $ty:ty = $offset:expr) => {
        $(#[$meta])*
        #[inline(always)]
        pub fn $get(self) -> $crate::fact::Fact<$ty> {
            const { $crate::list::check_field::<$ty>($offset, $size) };
            $crate::fact::Fact::at(self.0, $offset)
        }
    };
    ($size:expr; $(#[$meta:meta])* $get:ident, $publish:ident : $ty:ty = $offset:expr) => {
        $(#[$meta])*
        #[inline(always)]
        pub fn $get(self) -> $ty {
            const { $crate::list::check_field::<$ty>($offset, $size) };
            $crate::list::Word::from_bits($crate::heap::raw::load32_acquire(self.0, $offset))
        }
        /// Sets the field when it is still nil, and returns its value.
        #[inline]
        pub fn $publish(self, value: $ty) -> $ty {
            $crate::list::Word::from_bits($crate::heap::raw::publish32(
                self.0, $offset, $crate::list::Word::to_bits(value),
            ))
        }
    };
    ($size:expr; $(#[$meta:meta])* $get:ident, $publish:ident, $fact:ident : $ty:ty = $offset:expr) => {
        $(#[$meta])*
        #[inline(always)]
        pub fn $get(self) -> $ty {
            self.$fact().published()
        }
        /// Sets the field when it is still nil, and returns its value.
        #[inline]
        pub fn $publish(self, value: $ty) -> $ty {
            self.$fact().publish(value)
        }
        /// The field as a fact, for `commit`.
        #[inline(always)]
        pub fn $fact(self) -> $crate::fact::Fact<$ty> {
            const { $crate::list::check_field::<$ty>($offset, $size) };
            $crate::fact::Fact::at(self.0, $offset)
        }
    };
}

/// Defines `bool` fields that share one `u16` of a `heap_struct!` type:
///
/// ```ignore
/// heap_bits! { TypeId at 22: is_this_type, set_is_this_type = 0; }
/// ```
///
/// The number after a field is its bit.
#[macro_export]
macro_rules! heap_bits {
    ($name:ident at $offset:literal: $(
        $(#[$meta:meta])* $get:ident, $set:ident $(, $put:ident)? = $bit:literal;
    )*) => {
        #[allow(dead_code)]
        impl $name {
            $(
                $(#[$meta])*
                #[inline(always)]
                pub fn $get(self) -> bool {
                    $crate::heap::raw::load16(self.bits(), $offset) & (1 << $bit) != 0
                }
                #[inline]
                #[cfg_attr(debug_assertions, track_caller)]
                pub fn $set(self, value: bool) {
                    const { $crate::list::check_field::<u16>($offset, $name::BYTES) };
                    let bits = $crate::heap::raw::load16(self.bits(), $offset);
                    $crate::heap::raw::store16(
                        self.bits(),
                        $offset,
                        if value { bits | 1 << $bit } else { bits & !(1 << $bit) },
                    );
                }
                $(
                    /// Sets the bit when `value` is true. `shared`: other
                    /// threads can set the other bits of the object now.
                    #[inline]
                    #[cfg_attr(debug_assertions, track_caller)]
                    pub fn $put(self, value: bool, shared: bool) {
                        if !value {
                        } else if shared {
                            $crate::heap::raw::or16(self.bits(), $offset, 1 << $bit);
                        } else {
                            self.$set(true);
                        }
                    }
                )?
            )*
        }
    };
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

// ── Column ────────────────────────────────────────────────────────────

/// The elements of a `List`, or the values of a `NameMap` from which nothing
/// is removed, in order.
// PERF: a loop over it reads one word for each value, for both.
#[derive(Clone, Copy)]
pub struct Column<T> {
    object: u32,
    len: u32,
    /// The bytes before the first value, and from one value to the next.
    // PERF: with `u16` a column and a handle are 16 bytes, so a function
    // returns the two in registers.
    first: u16,
    step: u16,
    value: PhantomData<fn() -> T>,
}

impl<T: Word> Column<T> {
    #[inline(always)]
    pub(crate) fn new(object: u32, first: usize, step: usize, len: usize) -> Self {
        Self {
            object,
            len: len as u32,
            first: first as u16,
            step: step as u16,
            value: PhantomData,
        }
    }

    #[inline(always)]
    #[must_use]
    pub fn len(self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    /// The handle of the memory of the values.
    #[inline(always)]
    #[must_use]
    pub fn object(self) -> u32 {
        self.object
    }

    /// Value `i`.
    ///
    /// # Panics
    ///
    /// When there is no value `i`.
    #[inline(always)]
    #[must_use]
    pub fn get(self, i: usize) -> T {
        assert!(i < self.len(), "no value {i} in a column of {}", self.len);
        self.load(i)
    }

    #[inline(always)]
    fn load(self, i: usize) -> T {
        let offset = self.first as usize + i * self.step as usize;
        T::from_bits(raw::load32(self.object, offset))
    }

    #[inline(always)]
    pub fn iter(self) -> impl Iterator<Item = T> + Clone {
        (0..self.len()).map(move |i| self.load(i))
    }
}

// ── List ──────────────────────────────────────────────────────────────

/// Go `[]T` that is not written again after it is made, for a `T` that a
/// heap field can hold. 4 bytes: the handle of a length word and the
/// elements after it. A copy shares the elements, as a Go slice does. `NIL`
/// is Go's nil slice and `EMPTY` an empty slice that is not nil. Both have
/// length 0.
///
/// It derefs to `[T]`, so `list[i]`, `list.iter()` and `&list` work as for a
/// slice, and `for item in list` gives the items by value. Two lists are the
/// same Go slice when `same` is true. There is no `==`: compare `a[..]` with
/// `b[..]` for equal elements.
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
// SAFETY: as for `u32`.
#[allow(unsafe_code)]
unsafe impl<T: 'static> Scalar for List<T> {
    const SIZE: usize = 4;
    const PLAIN: bool = true;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        Self::from_bits(raw::load32(h, offset))
    }
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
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

    /// Go `s != nil`.
    #[inline(always)]
    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0 != heap::NIL
    }

    /// The identity of the list (Go: the address of its first element).
    #[inline(always)]
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Go `core.Same`: both are one list.
    #[inline(always)]
    #[must_use]
    pub const fn same(self, other: Self) -> bool {
        self.0 == other.0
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
    pub const FIRST: usize = if T::SIZE > 4 { T::SIZE } else { 4 };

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
    #[must_use]
    pub fn column(self) -> Column<T>
    where
        T: Word,
    {
        Column::new(self.0, Self::FIRST, T::SIZE, self.len())
    }

    /// The elements. Private, as the slice must not outlive the owner of the
    /// list: `Deref` ties it to the handle.
    #[inline(always)]
    fn slice(self) -> &'static [T] {
        const { assert!(T::PLAIN, "the element is stored in another form") };
        raw::elements(self.0, Self::FIRST, self.len())
    }

    /// A new list of these elements and then `item`.
    #[must_use]
    pub fn with(self, heap: &Bump, item: T) -> Self {
        let n = self.len();
        Self::build(heap, n + 1, |i| if i < n { self[i] } else { item })
    }

    /// Go `s = append(s, item)` for a list that grows while it is made: it
    /// writes in place when there is room.
    ///
    /// Only for a list that every `push` made and that nothing else holds:
    /// its room is 1, 3, 7, 15, ..., and a copy of the handle would see the
    /// new element.
    ///
    /// # Panics
    ///
    /// When another object is where the room must be.
    #[inline]
    #[must_use]
    pub fn push(self, heap: &Bump, item: T) -> Self
    where
        T: Word,
    {
        let n = self.len();
        let at = Self::FIRST + n * T::SIZE;
        let mut list = self;
        // An empty list of `push` (`clear`) has room.
        if (n + 1).is_power_of_two() && (n > 0 || self.0 <= heap::EMPTY) {
            list = Self(
                heap.alloc_bytes(Self::FIRST + (n * 2 + 1) * T::SIZE),
                PhantomData,
            );
            for (i, &old) in self.iter().enumerate() {
                T::store(list.0, Self::FIRST + i * T::SIZE, old);
            }
        } else {
            // New memory is zero.
            assert!(raw::load32(self.0, at) == 0, "the list has no room");
        }
        T::store(list.0, at, item);
        raw::store32(list.0, 0, n as u32 + 1);
        list
    }

    /// Go `s = s[:0]` for a list that `push` made and that nothing else
    /// holds: the next `push` uses its room.
    pub fn clear(self)
    where
        T: Word,
    {
        for i in 0..self.len() {
            raw::store32(self.0, Self::FIRST + i * T::SIZE, 0);
        }
        if !self.is_empty() {
            raw::store32(self.0, 0, 0);
        }
    }

    /// Go `s[:]`.
    #[inline]
    #[must_use]
    pub fn all(self) -> Span<T> {
        Span {
            list: self,
            from: 0,
            to: self.len() as u32,
        }
    }

    /// Go `s[from:to]`.
    ///
    /// # Panics
    ///
    /// When the range is not in the list.
    #[inline]
    #[must_use]
    pub fn span(self, from: usize, to: usize) -> Span<T> {
        assert!(
            from <= to && to <= self.len(),
            "runtime error: slice bounds out of range [{from}:{to}] with length {}",
            self.len()
        );
        Span {
            list: self,
            from: from as u32,
            to: to as u32,
        }
    }
}

impl<T: Scalar> std::ops::Deref for List<T> {
    type Target = [T];
    #[inline(always)]
    fn deref(&self) -> &[T] {
        self.slice()
    }
}

impl<T: Scalar> IntoIterator for List<T> {
    type Item = T;
    type IntoIter = std::iter::Copied<std::slice::Iter<'static, T>>;
    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.slice().iter().copied()
    }
}

impl<'a, T: Scalar> IntoIterator for &'a List<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.slice().iter()
    }
}

/// Go `s[from:to]` of a `List`. It derefs to `[T]`, and a copy shares the
/// elements.
pub struct Span<T> {
    list: List<T>,
    from: u32,
    to: u32,
}

impl<T> Clone for Span<T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Span<T> {}

impl<T: Scalar> Span<T> {
    #[inline(always)]
    fn slice(self) -> &'static [T] {
        &self.list.slice()[self.from as usize..self.to as usize]
    }
}

impl<T: Scalar> std::ops::Deref for Span<T> {
    type Target = [T];
    #[inline(always)]
    fn deref(&self) -> &[T] {
        self.slice()
    }
}

impl<T: Scalar> IntoIterator for Span<T> {
    type Item = T;
    type IntoIter = std::iter::Copied<std::slice::Iter<'static, T>>;
    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.slice().iter().copied()
    }
}

impl<'a, T: Scalar> IntoIterator for &'a Span<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.slice().iter()
    }
}

// ── Slots ─────────────────────────────────────────────────────────────

/// Go `make([]T, n)` whose elements are written later, each one once, from
/// nil to its value, also by many threads (`publish`). 4 bytes, and in memory
/// a `List` of the same elements.
/// It gives no slice, as a slice of memory that changes is not sound.
#[repr(transparent)]
pub struct Slots<T>(List<T>);

impl<T> Clone for Slots<T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Slots<T> {}
impl<T: 'static> Word for Slots<T> {
    #[inline(always)]
    fn to_bits(self) -> u32 {
        self.0.0
    }
    #[inline(always)]
    fn from_bits(bits: u32) -> Self {
        Self(List::from_bits(bits))
    }
}
// SAFETY: as for `List`.
#[allow(unsafe_code)]
unsafe impl<T: 'static> Scalar for Slots<T> {
    const SIZE: usize = 4;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        Self(List::load(h, offset))
    }
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    fn store(h: u32, offset: usize, value: Self) {
        List::store(h, offset, value.0);
    }
}

impl<T: Word + Scalar> Slots<T> {
    /// `n` nil elements.
    #[must_use]
    pub fn new(heap: &Bump, n: usize) -> Self {
        Self(List::build(heap, n, |_| T::from_bits(heap::NIL)))
    }

    #[inline(always)]
    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0.is_nil()
    }
    #[inline(always)]
    #[must_use]
    pub const fn is_some(self) -> bool {
        self.0.is_some()
    }

    /// The element, or nil when it is not set.
    #[inline(always)]
    #[must_use]
    pub fn get(self, i: usize) -> T {
        T::from_bits(raw::load32_acquire(self.0.0, self.offset(i)))
    }

    /// Sets an element that is nil.
    ///
    /// # Panics
    ///
    /// When there is no element `i`.
    #[inline]
    pub fn set(self, i: usize, value: T) {
        assert!(i < self.0.len(), "no such slot");
        debug_assert!(self.get(i).to_bits() == heap::NIL, "slot {i} is set");
        T::store(self.0.0, self.offset(i), value);
    }

    /// Sets an element when it is still nil. Returns the value that it then
    /// has: all threads get the first one.
    #[inline]
    #[must_use]
    pub fn publish(self, i: usize, value: T) -> T {
        T::from_bits(raw::publish32(self.0.0, self.offset(i), value.to_bits()))
    }

    #[inline(always)]
    fn offset(self, i: usize) -> usize {
        debug_assert!(i < self.0.len(), "no slot {i} in {}", self.0.len());
        List::<T>::FIRST + i * 4
    }

    /// The elements as a list. Only when each one is set.
    #[must_use]
    pub fn as_list(self) -> List<T> {
        debug_assert!((0..self.0.len()).all(|i| self.get(i).to_bits() != heap::NIL));
        self.0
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

// SAFETY: as for `u32`.
#[allow(unsafe_code)]
unsafe impl Scalar for Str {
    const SIZE: usize = 4;
    #[inline(always)]
    fn load(h: u32, offset: usize) -> Self {
        Self(raw::load32(h, offset))
    }
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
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
#[allow(unsafe_code)] // `heap_struct!`
mod tests {
    use super::*;

    heap_struct! {
        /// A test object.
        struct Pair: (32) [ first, publish_first: Pair = 20; ] {
            flags, set_flags: u32 = 0;
            small, set_small: u16 = 4;
            on, set_on: bool = 6;
            other, set_other: Pair = 8;
            items, set_items: List<Pair> = 12;
            text, set_text: Str = 16;
        }
    }

    heap_bits! { Pair at 24: old, set_old = 0; big, set_big = 15; }

    /// Many threads set the elements of one list. Each element keeps the first
    /// value.
    #[test]
    fn threads_fill_one_list() {
        const COUNT: usize = if cfg!(miri) { 20 } else { 3000 };
        let _one = crate::heap::ONE_TEST.lock();
        let heap = Bump::new();
        let slots = Slots::<u32>::new(&heap, COUNT);
        let fill = |thread: usize| {
            let set = |i: usize| match slots.get(i) {
                0 => slots.publish(i, (i * 8 + thread) as u32 + 1),
                known => known,
            };
            (0..COUNT).map(set).collect::<Vec<_>>()
        };
        let found: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|t| scope.spawn(move || fill(t))).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for list in &found {
            assert_eq!(list[..], slots.as_list()[..]);
        }
        assert!((0..COUNT).all(|i| (slots.get(i) as usize - 1) / 8 == i));
    }

    #[test]
    fn fields_lists_and_strings() {
        assert_eq!(size_of::<Pair>(), 4);
        assert!(Pair::NIL.is_nil() && Pair::NIL.other().is_nil() && Pair::NIL.items().is_empty());
        assert_eq!(Pair::NIL.text().as_str(), "");
        let _one = crate::heap::ONE_TEST.lock();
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
        assert_eq!(a.items().into_iter().collect::<Vec<_>>(), [b, a, b]);
        assert_eq!(a.items().iter().rev().nth(1), Some(&a));
        assert!(a.items().contains(&a) && !b.items().contains(&a));
        assert_eq!(
            (a.publish_first(b), a.publish_first(a), a.first()),
            (b, b, b)
        );
        assert!(List::<Pair>::NIL.is_nil() && !List::<Pair>::EMPTY.is_nil());
        assert!(List::<Pair>::EMPTY.is_empty());
        let big = List::build(&heap, 100_000, |i| Pair::of(i as u32));
        assert_eq!(big[99_999].bits(), 99_999);
        let wide = List::new(&heap, &[1u64 << 40, 7]);
        assert_eq!((wide[0], wide.last()), (1 << 40, Some(&7)));
        assert_eq!(
            big.iter().map(|p| u64::from(p.bits())).sum::<u64>(),
            99_999 * 50_000
        );
        let slots = Slots::new(&heap, 2);
        slots.set(1, a);
        assert_eq!((slots.get(0), slots.get(1)), (Pair::NIL, a));
        slots.set(0, b);
        assert_eq!(slots.as_list()[..], [b, a]);
    }

    #[test]
    #[should_panic(expected = "the len is 3 but the index is 3")]
    fn index_past_the_end_panics() {
        let _one = crate::heap::ONE_TEST.lock();
        let heap = Bump::new();
        let _ = List::new(&heap, &[1u32, 2, 3])[3];
    }

    /// Of 64 MiB, one half keeps its memory (`KEEP` in `heap.rs`), and the
    /// system gets the other half. Both read as zeros (`FREED` in a debug
    /// build).
    #[test]
    fn a_dropped_owner_gives_its_chunks_back_as_zeros() {
        const N: u32 = if cfg!(miri) { 10_000 } else { 2_000_000 };
        let _one = crate::heap::ONE_TEST.lock();
        let heap = Bump::new();
        let first = Pair::alloc(&heap);
        let mut last = first;
        for i in 0..N {
            last.set_flags(i + 1);
            last = Pair::alloc(&heap);
            assert_eq!((last.flags(), last.other()), (0, Pair::NIL));
        }
        last.set_flags(1);
        assert!(heap.bytes() >= 32 * N as usize);
        drop(heap);
        let freed = if cfg!(debug_assertions) {
            crate::heap::FREED as u32
        } else {
            0
        };
        // 0: another test has the page by now.
        for old in [first, last] {
            assert!([freed, 0].contains(&old.flags()));
        }
        let again = Bump::new();
        for _ in 0..N {
            assert_eq!(Pair::alloc(&again).flags(), 0);
        }
    }
}
