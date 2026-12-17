//! Lists and strings in the object heap, and the `heap_struct!` macro.

// As in `heap.rs`.
#![allow(clippy::inline_always, clippy::cast_possible_truncation)]

use crate::heap::raw::{self, Int};
use crate::heap::{self, Bump};
use std::marker::PhantomData;

/// A value that a heap field can hold: a plain number, a flags type, an enum
/// that is stored as a number, or a handle. Another crate implements it with
/// the macros of this one: they are correct for each type that they accept.
///
/// # Safety
///
/// With `PLAIN`, any `SIZE` bytes are a valid value.
#[allow(unsafe_code)]
pub unsafe trait Scalar: Copy + 'static {
    /// The stored bytes are the bytes of the value in memory, so a `List`
    /// gives its elements as a slice.
    const PLAIN: bool = false;
    /// The number that the field holds.
    type Bits: Int;
    /// Bytes of the field: 1, 2, 4 or 8.
    const SIZE: usize = size_of::<Self::Bits>();
    fn to_field(self) -> Self::Bits;
    fn from_field(bits: Self::Bits) -> Self;

    /// The value of a field that does not change now.
    #[inline(always)]
    #[must_use]
    fn load(h: u32, offset: usize) -> Self {
        Self::from_field(Self::Bits::load(h, offset))
    }
    /// Only while no other thread can find the object.
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    fn store(h: u32, offset: usize, value: Self) {
        Self::Bits::store(h, offset, value.to_field());
    }
    /// The value of a field that other threads can write now (`shared` and
    /// `bits` in `heap_struct!`).
    #[inline(always)]
    #[must_use]
    fn load_shared(h: u32, offset: usize) -> Self {
        Self::from_field(Self::Bits::load_shared(h, offset))
    }
    #[inline(always)]
    fn store_shared(h: u32, offset: usize, value: Self) {
        Self::Bits::store_shared(h, offset, value.to_field());
    }
}

/// `Scalar` for the type `$ty`, stored as a `$bits`.
macro_rules! scalar {
    ($ty:ty: $bits:ty $([$t:ident])?, $plain:literal, |$value:ident| $to:expr, |$number:ident| $from:expr) => {
        // SAFETY: only numbers and handles are `PLAIN`: any bits are one.
        #[allow(unsafe_code)]
        unsafe impl $(<$t: 'static>)? Scalar for $ty {
            const PLAIN: bool = $plain;
            type Bits = $bits;
            #[inline(always)]
            fn to_field(self) -> $bits {
                let $value = self;
                $to
            }
            #[inline(always)]
            fn from_field($number: $bits) -> Self {
                $from
            }
        }
    };
}
scalar! { u8: u8, true, |n| n, |n| n }
scalar! { u16: u16, true, |n| n, |n| n }
scalar! { u32: u32, true, |n| n, |n| n }
scalar! { u64: u64, true, |n| n, |n| n }
scalar! { i8: u8, true, |n| n.cast_unsigned(), |n| n.cast_signed() }
scalar! { i16: u16, true, |n| n.cast_unsigned(), |n| n.cast_signed() }
scalar! { i32: u32, true, |n| n.cast_unsigned(), |n| n.cast_signed() }
scalar! { i64: u64, true, |n| n.cast_unsigned(), |n| n.cast_signed() }
scalar! { f64: u64, true, |x| x.to_bits(), |bits| Self::from_bits(bits) }
scalar! { bool: u8, false, |b| u8::from(b), |n| n != 0 }
pub(crate) use scalar;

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
        // SAFETY: not `PLAIN`.
        unsafe impl $crate::list::Scalar for $ty {
            type Bits = u32;
            #[inline(always)]
            fn to_field(self) -> u32 {
                $crate::list::Word::to_bits(self)
            }
            #[inline(always)]
            fn from_field(bits: u32) -> Self {
                $crate::list::Word::from_bits(bits)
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
            const PLAIN: bool = <$inner as $crate::list::Scalar>::PLAIN
                && size_of::<$ty>() == size_of::<$inner>();
            type Bits = <$inner as $crate::list::Scalar>::Bits;
            #[inline(always)]
            fn to_field(self) -> Self::Bits {
                <$inner as $crate::list::Scalar>::to_field(self.0)
            }
            #[inline(always)]
            fn from_field(bits: Self::Bits) -> Self {
                Self(<$inner as $crate::list::Scalar>::from_field(bits))
            }
        }
    )*};
}

/// Makes `Scalar` for a `u8` enum. `(Kind: A B; C)` names all variants in the
/// order of their numbers, the last one after the `;`.
#[macro_export]
macro_rules! scalar_enum {
    ($ty:ident: $($variant:ident)*; $last:ident) => {
        // SAFETY: not `PLAIN`.
        unsafe impl $crate::list::Scalar for $ty {
            type Bits = u8;
            #[inline(always)]
            fn to_field(self) -> u8 {
                self as u8
            }
            // PERF: the tests of the caller become tests of the number.
            #[inline(always)]
            fn from_field(n: u8) -> Self {
                const { assert!([$(Self::$variant),*].len() == Self::$last as usize) };
                $(if n == Self::$variant as u8 {
                    return Self::$variant;
                })*
                Self::$last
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
/// `Fact`, which can be in a group (`fact::commit`).
///
/// Every other field gets its last write before another thread can find the
/// object, so its getter is a plain read (`heap.rs`). A word after the offset
/// (`depth, set_depth: u8 = 21, shared;`) says that a field is not like that:
/// - `shared`: each thread can write it at any time. They write equal values, or
///   each value is right. It is no handle of a new object: who reads it does
///   not see what the other thread wrote before (a slot does that);
/// - `bits`: other threads add bits to the word (`raw::or32`). The setter
///   writes the whole word, so only the maker of the object calls it;
/// - `max`: each thread can raise the number at any time (`raw::max8`);
/// - `lazy`: nil until its value is computed, for objects of one thread
///   (`lazy.rs`).
#[macro_export]
macro_rules! heap_struct {
    ($($(#[$meta:meta])* $vis:vis struct $name:ident : ($size:expr)
        $([ $($(#[$lmeta:meta])* $lget:ident $(, $publish:ident $(, $fact:ident)?)? : $lty:ty = $loffset:expr;)* ])?
        { $($(#[$fmeta:meta])* $get:ident, $set:ident : $ty:ty = $offset:expr $(, $word:ident)?;)* }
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
                    $crate::load_field!($ty, self.0, $offset $(, $word)?)
                }
                #[inline(always)]
                #[cfg_attr(debug_assertions, track_caller)]
                pub fn $set(self, value: $ty) {
                    const { $crate::list::check_field::<$ty>($offset, $size) };
                    $crate::store_field!($ty, self.0, $offset, value $(, $word)?);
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
    ($ty:ty, $h:expr, $offset:expr, $shared_or_bits:ident) => {
        <$ty as $crate::list::Scalar>::load_shared($h, $offset)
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
    ($ty:ty, $h:expr, $offset:expr, $value:expr, shared) => {
        <$ty as $crate::list::Scalar>::store_shared($h, $offset, $value)
    };
    ($ty:ty, $h:expr, $offset:expr, $value:expr, bits) => {
        $crate::list::store_bits::<$ty>($h, $offset, $value)
    };
    ($ty:ty, $h:expr, $offset:expr, $value:expr, max) => {
        $crate::heap::raw::max8($h, $offset, $value)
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
                    $crate::heap::raw::load16_shared(self.bits(), $offset) & (1 << $bit) != 0
                }
                #[inline]
                #[cfg_attr(debug_assertions, track_caller)]
                pub fn $set(self, value: bool) {
                    const { $crate::list::check_field::<u16>($offset, $name::BYTES) };
                    let bits = $crate::heap::raw::load16_shared(self.bits(), $offset);
                    $crate::list::store_bits::<u16>(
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

/// The write of a word of `bits` in `heap_struct!`: only while no other thread
/// can find the object.
#[doc(hidden)]
#[inline(always)]
#[cfg_attr(debug_assertions, track_caller)]
pub fn store_bits<T: Scalar>(h: u32, offset: usize, value: T) {
    crate::writers::check(h);
    T::store_shared(h, offset, value);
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
pub struct List<T, const GROWS: bool = false>(u32, PhantomData<fn() -> T>);

/// A `List` with `push`: each one is made with room for 1, 3, 7, 15, ...
/// elements, which its length tells.
pub type Grow<T> = List<T, true>;

impl<T, const G: bool> Clone for List<T, G> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, const G: bool> Copy for List<T, G> {}
impl<T, const G: bool> Default for List<T, G> {
    #[inline(always)]
    fn default() -> Self {
        Self::NIL
    }
}
impl<T, const G: bool> std::fmt::Debug for List<T, G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        debug_handle("List", self.0, f)
    }
}
impl<T: 'static, const G: bool> Word for List<T, G> {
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
unsafe impl<T: 'static, const G: bool> Scalar for List<T, G> {
    const PLAIN: bool = true;
    type Bits = u32;
    #[inline(always)]
    fn to_field(self) -> u32 {
        self.0
    }
    #[inline(always)]
    fn from_field(bits: u32) -> Self {
        Self(bits, PhantomData)
    }
}

impl<T, const G: bool> List<T, G> {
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

    /// The same list, for a reader.
    #[inline(always)]
    #[must_use]
    pub const fn list(self) -> List<T> {
        List(self.0, PhantomData)
    }
}

impl<T: Scalar, const G: bool> List<T, G> {
    /// The offset of element 0.
    pub const FIRST: usize = if T::SIZE > 4 { T::SIZE } else { 4 };

    /// A list of the elements of `items`; `EMPTY` when there are none.
    pub fn new(heap: &Bump, items: &[T]) -> Self {
        Self::of_len(heap, items.len(), |i| items[i])
    }

    /// A list of `n` elements made by `make`; `EMPTY` when `n` is 0.
    #[inline]
    pub fn build(heap: &Bump, n: usize, make: impl FnMut(usize) -> T) -> Self {
        heap::check_len(n, T::SIZE);
        Self::of_len(heap, n, make)
    }

    /// `build` for the length of a slice or of a list.
    // PERF: it needs no check, which would be 0.04% of all instructions.
    #[inline]
    fn of_len(heap: &Bump, n: usize, mut make: impl FnMut(usize) -> T) -> Self {
        if n == 0 {
            return Self::EMPTY;
        }
        // Of a `Grow`: 1, 3, 7, 15, ...
        let room = if G {
            (n + 1).next_power_of_two() - 1
        } else {
            n
        };
        let h = heap.alloc_bytes(Self::FIRST + room * T::SIZE);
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
        Self::of_len(heap, n + 1, |i| if i < n { self[i] } else { item })
    }
}

impl<T: Scalar> List<T> {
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

impl<T: Scalar> Grow<T> {
    /// Go `s = append(s, item)`. While there is room, it writes in place: then
    /// each copy of the handle sees the new element, and not only the result.
    /// The elements before it never change.
    #[inline]
    #[must_use]
    pub fn push(self, heap: &Bump, item: T) -> Self {
        let n = self.len();
        let mut list = self;
        if (n + 1).is_power_of_two() {
            let room = heap.alloc_bytes(Self::FIRST + (n * 2 + 1) * T::SIZE);
            list = Self(room, PhantomData);
            for (i, &old) in self.iter().enumerate() {
                T::store(list.0, Self::FIRST + i * T::SIZE, old);
            }
        }
        T::store(list.0, Self::FIRST + n * T::SIZE, item);
        raw::store32(list.0, 0, n as u32 + 1);
        list
    }
}

impl<T: Scalar, const G: bool> std::ops::Deref for List<T, G> {
    type Target = [T];
    #[inline(always)]
    fn deref(&self) -> &[T] {
        self.slice()
    }
}

impl<T: Scalar, const G: bool> IntoIterator for List<T, G> {
    type Item = T;
    type IntoIter = std::iter::Copied<std::slice::Iter<'static, T>>;
    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.slice().iter().copied()
    }
}

impl<'a, T: Scalar, const G: bool> IntoIterator for &'a List<T, G> {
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
scalar! { Slots<T>: u32 [T], false, |slots| slots.0.0, |bits| Self(List::from_bits(bits)) }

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

    /// Element `i`, or nil when it is not set. Only debug builds check `i`.
    #[inline(always)]
    #[must_use]
    pub fn get(self, i: usize) -> T {
        T::from_bits(raw::load32_acquire(self.0.0, self.offset(i)))
    }

    /// Sets element `i`.
    ///
    /// # Panics
    ///
    /// When it is set, or when there is none.
    #[inline]
    pub fn set(self, i: usize, value: T) {
        let is_free = i < self.0.len() && self.get(i).to_bits() == heap::NIL;
        assert!(is_free, "a slot is set twice, or there is none");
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

    /// The elements as a list: they do not change any more.
    ///
    /// # Panics
    ///
    /// When one is not set.
    #[must_use]
    pub fn as_list(self) -> List<T> {
        let is_set = |i| self.get(i).to_bits() != heap::NIL;
        assert!((0..self.0.len()).all(is_set), "a slot is not set");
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

scalar! { Str: u32, false, |s| s.0, |bits| Self(bits) }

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
        let big: List<Pair> = List::build(&heap, 100_000, |i| Pair::of(i as u32));
        assert_eq!(big[99_999].bits(), 99_999);
        let wide: List<u64> = List::new(&heap, &[1 << 40, 7]);
        assert_eq!((wide[0], wide.last()), (1 << 40, Some(&7)));
        assert_eq!(
            big.iter().map(|p| u64::from(p.bits())).sum::<u64>(),
            99_999 * 50_000
        );
        // A list that grows has room, also when `new` made it.
        let some: Grow<u32> = List::new(&heap, &[1, 2, 3, 4, 5]);
        let next: List<u32> = List::new(&heap, &[0, 8]);
        let grown = (6..=20).fold(some, |list, i| list.push(&heap, i));
        assert!(grown.iter().copied().eq(1..=20));
        assert_eq!((some.len(), &next[..]), (7, &[0, 8][..]));
        let slots = Slots::new(&heap, 2);
        slots.set(1, a);
        assert_eq!((slots.get(0), slots.get(1)), (Pair::NIL, a));
        slots.set(0, b);
        assert_eq!(slots.as_list()[..], [b, a]);
    }

    #[test]
    #[should_panic(expected = "the len is 3 but the index is 3")]
    fn index_past_the_end_panics() {
        let heap = Bump::new();
        let list: List<u32> = List::new(&heap, &[1, 2, 3]);
        let _ = list[3];
    }

    /// Of 64 MiB, one half keeps its memory (`KEEP` in `heap.rs`), and the
    /// system gets the other half. The next owner gets both as zeros.
    #[test]
    fn a_dropped_owner_gives_its_chunks_back_as_zeros() {
        const N: u32 = if cfg!(miri) { 10_000 } else { 2_000_000 };
        let _one = crate::heap::ONE_TEST.lock();
        for _ in 0..2 {
            let heap = Bump::new();
            for _ in 0..N {
                let pair = Pair::alloc(&heap);
                assert_eq!((pair.flags(), pair.other()), (0, Pair::NIL));
                pair.set_flags(1);
                pair.set_other(pair);
            }
            assert!(heap.bytes() >= 32 * N as usize);
        }
    }
}
