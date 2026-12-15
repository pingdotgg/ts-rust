//! Facts: fields of shared objects that get their value once.
//!
//! A fact is nil until a thread publishes a value, and that value then never
//! changes: the type of a symbol, the members of a type, the signature of a
//! call. `heap_struct!` makes them for the fields in brackets, and each
//! entry of a `RecordTable` is one.
//!
//! The order of the writes: `publish` stores the value with release order
//! and `get` loads it with acquire order. So a thread that gets the handle
//! of an object sees all that was written to it, and to the objects that it
//! refers to, before the handle was published. Fields of a new object need no
//! order of their own.
//!
//! [`commit`] publishes a group of facts as one step.

// As in `heap.rs`.
#![allow(clippy::inline_always)]

use crate::heap::{EMPTY, NIL, raw};
use crate::list::Word;
use crate::shared::pause;
use std::marker::PhantomData;

/// The value of a fact while a thread commits a group that has it. No object
/// has this handle.
const BUSY: u32 = u32::MAX;

/// True when a fact can have this value.
pub(crate) fn is_value(bits: u32) -> bool {
    bits != NIL && bits != BUSY
}

/// A field that gets its value once.
#[derive(Clone, Copy)]
pub struct Fact<T> {
    place: Place,
    types: PhantomData<fn() -> T>,
}

#[derive(Clone, Copy)]
struct Place {
    object: u32,
    offset: u16,
}

impl<T: Word> Fact<T> {
    /// The field of `object` at `offset`, for `heap_struct!`.
    #[doc(hidden)]
    #[inline(always)]
    #[must_use]
    pub const fn at(object: u32, offset: usize) -> Self {
        assert!(
            offset.is_multiple_of(4) && offset <= u16::MAX as usize,
            "the place of a fact is wrong"
        );
        #[allow(clippy::cast_possible_truncation)]
        let offset = offset as u16;
        Self {
            place: Place { object, offset },
            types: PhantomData,
        }
    }

    /// The value, or nil.
    #[inline(always)]
    #[must_use]
    pub fn get(self) -> T {
        let value = self.place.load();
        T::from_bits(if value == BUSY {
            self.place.wait()
        } else {
            value
        })
    }

    /// Sets the value when it is still nil. Returns the value that the fact
    /// then has: all threads get the first one.
    ///
    /// # Panics
    ///
    /// When `value` or the object is nil. `commit` too.
    #[inline]
    #[must_use]
    pub fn publish(self, value: T) -> T {
        T::from_bits(self.place.publish(value.to_bits()))
    }

    /// Sets the value with a plain store, also to nil or when there is one.
    /// Only while no other thread can reach the object: in a new object, and
    /// in each object when the threads share none.
    #[inline(always)]
    pub fn set(self, value: T) {
        debug_assert!(value.to_bits() != BUSY, "the value of a fact is wrong");
        self.place.store(value.to_bits());
    }

    /// A number that no other fact has, as a key for a `PairMap` of values
    /// that a thread keeps for itself.
    #[inline]
    #[must_use]
    pub fn key(self) -> u64 {
        self.place.address()
    }

    /// This fact and a value for it, for `commit`.
    #[inline]
    #[must_use]
    pub fn with(self, value: T) -> Write {
        Write {
            place: self.place,
            value: value.to_bits(),
        }
    }
}

impl Place {
    #[inline(always)]
    fn load(self) -> u32 {
        raw::load32_acquire(self.object, usize::from(self.offset))
    }

    /// The value after the commit of another thread.
    #[cold]
    #[inline(never)]
    fn wait(self) -> u32 {
        let mut turn = 0;
        loop {
            let value = self.load();
            if value != BUSY {
                return value;
            }
            pause(&mut turn);
        }
    }

    #[inline(never)]
    fn publish(self, value: u32) -> u32 {
        self.check(value);
        let first = self.take(value);
        if first == NIL { value } else { first }
    }

    /// Changes a nil fact to `value`. Returns the value before: nil, or the
    /// value that the fact keeps.
    fn take(self, value: u32) -> u32 {
        loop {
            let before = raw::swap32(self.object, usize::from(self.offset), NIL, value);
            if before != BUSY {
                return before;
            }
            self.wait();
        }
    }

    fn check(self, value: u32) {
        assert!(self.object > EMPTY, "a fact of a nil object");
        assert!(is_value(value), "the value of a fact is nil");
    }

    #[inline(always)]
    fn store(self, value: u32) {
        raw::store32_release(self.object, usize::from(self.offset), value);
    }

    /// The byte address of the field.
    #[inline]
    fn address(self) -> u64 {
        // `after` adds 8 bytes to a handle at each `units(8)`.
        u64::from(self.object) * (8 / u64::from(crate::heap::units(8))) + u64::from(self.offset)
    }
}

/// A fact and its value in a group (`Fact::with`).
#[derive(Clone, Copy)]
pub struct Write {
    place: Place,
    value: u32,
}

/// Publishes all values of `group`, or none of them when one of the facts has
/// another value. Returns true when the facts have the values of `group`.
///
/// It is one step for the other threads: a thread that sees one of the new
/// values sees all of them. For two writes of one fact, the last one counts.
/// The order of `group` is not kept.
///
/// It takes each fact with `BUSY`, in the order of their places, so two
/// commits never wait for each other. A reader waits while a fact is `BUSY`.
/// That is a few stores long, as no other code runs in it. The first value
/// comes after the last `BUSY`, so who sees a value finds no fact of the
/// group in its old state.
pub fn commit(group: &mut [Write]) -> bool {
    for write in &*group {
        write.place.check(write.value);
    }
    // Stable: the last write of a fact stays the last.
    group.sort_by_key(|write| write.place.address());
    let mut taken = 0;
    for i in 0..group.len() {
        let write = group[i];
        let next = group.get(i + 1);
        if next.is_some_and(|next| next.place.address() == write.place.address()) {
            continue;
        }
        let before = write.place.take(BUSY);
        if before == NIL {
            group[taken] = write;
            taken += 1;
        } else if before != write.value {
            for write in &group[..taken] {
                write.place.store(NIL);
            }
            return false;
        }
    }
    for write in &group[..taken] {
        write.place.store(write.value);
    }
    true
}
