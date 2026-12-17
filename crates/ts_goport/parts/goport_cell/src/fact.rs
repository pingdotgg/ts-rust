//! Facts: fields of shared objects that get their value once.
//!
//! A fact is nil until a thread publishes a value, and that value then never
//! changes: the type of a symbol, the members of a type, the signature of a
//! call. `heap_struct!` makes them for the fields in brackets, and each
//! entry of a `RecordTable` is one.
//!
//! The order of the writes: `publish` stores the value with release order
//! and `published` loads it with acquire order. So a thread that gets the
//! handle of an object sees all that was written to it, and to the objects
//! that it refers to, before the handle was published. Fields of a new object
//! need no order of their own.
//!
//! [`commit`] publishes a group of facts as one step.

// As in `heap.rs`.
#![allow(clippy::inline_always)]

use crate::cost::{self, CostId, value_of};
pub(crate) use crate::heap::NIL;
use crate::heap::{EMPTY, raw, units};
use crate::list::Word;
use crate::shared::pause;
use crate::stress::{Place, pause_at};
use crate::writers::{self, Shared};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How often a thread had to wait for a fact that another one committed.
pub static WAITS: AtomicU64 = AtomicU64::new(0);

/// The value of a fact while a thread commits a group that has it. No object
/// has this handle. As a signed number it is -1, so a read has one test for it
/// and for nil.
pub(crate) const BUSY: u32 = u32::MAX;

/// True when a fact can have this value.
pub(crate) fn is_value(bits: u32) -> bool {
    bits != NIL && bits != BUSY
}

/// A field that gets its value once, in memory that lives for `'a`: an entry
/// of a table, which nobody can drop while the fact is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FactIn<'a, T = u32> {
    object: u32,
    offset: u16,
    memory: PhantomData<&'a ()>,
    types: PhantomData<fn() -> T>,
}

/// A fact in an object. For it the rule of all handles counts, which the
/// compiler does not check: the `Bump` of the object lives longer.
pub type Fact<T = u32> = FactIn<'static, T>;

/// A fact and its value in a group (`Fact::with`).
#[derive(Clone, Copy, Debug)]
pub struct Write<'a> {
    pub fact: FactIn<'a>,
    pub value: u32,
    /// Not even an equal value may be there before (`Fact::with_first`).
    first: bool,
}

impl<'a, T: Word> FactIn<'a, T> {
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
            object,
            offset,
            memory: PhantomData,
            types: PhantomData,
        }
    }

    /// The value that all threads see, or nil. A thread can also have a value
    /// of its own for a fact.
    #[inline(always)]
    #[must_use]
    pub fn published(self) -> T {
        let value = self.load();
        // PERF: a caller that asks for nil next needs no second test.
        T::from_bits(if value.cast_signed() > 0 {
            value
        } else if value == NIL {
            NIL
        } else {
            self.untyped().wait()
        })
    }

    /// The value that all threads see, without a wait: `None` when it is nil
    /// or when it needs more than a look (`is_held`). A fast path reads it, and
    /// `published` after it.
    // PERF: `published` has a call for the wait, so a small function gets a
    // stack frame. This has none.
    #[inline(always)]
    #[must_use]
    pub fn ready(self) -> Option<T> {
        let value = self.load();
        // One test for all: `NIL` is 0, and `BUSY` and the costs are the
        // largest numbers.
        (value.wrapping_sub(1) < cost::FIRST - 1).then(|| T::from_bits(value))
    }

    /// True when `ready` has given nothing, but not because the fact is nil. A
    /// thread commits a group with this fact, and other facts of the group can
    /// have their values already. Or the value has a cost.
    ///
    /// Also when the commit has ended since `ready`: this is a second look, so
    /// who asks `ready` first and gets false here knows that the fact was nil.
    #[inline(always)]
    #[must_use]
    pub fn is_held(self) -> bool {
        self.load() != NIL
    }

    /// The cost of the value, when it took many steps.
    #[inline]
    #[must_use]
    pub fn cost(self) -> Option<CostId> {
        CostId::of(self.load())
    }

    /// `published`, but the word of the fact when the value has a cost.
    #[inline(always)]
    #[must_use]
    pub fn published_word(self) -> u32 {
        let word = self.load();
        if word == BUSY {
            self.untyped().wait_for_word()
        } else {
            word
        }
    }

    /// The value of a field that is in no `commit`: a read without a test.
    #[inline(always)]
    #[must_use]
    pub fn plain(self) -> T {
        T::from_bits(self.load())
    }

    /// Sets the bits of `value` too, for a word of flags. Other threads can
    /// set other bits at the same time. It is in no `commit`.
    #[inline]
    pub fn add_bits(self, value: T) {
        raw::or32(self.object, usize::from(self.offset), value.to_bits());
    }

    /// Changes `old` to `new`. Returns the value before: `old`, or the value
    /// of another thread, which the field then keeps. For a field that is no
    /// fact, as the first record of a list that grows. It is in no `commit`.
    #[inline]
    pub fn replace(self, old: T, new: T) -> T {
        T::from_bits(raw::swap32(
            self.object,
            usize::from(self.offset),
            old.to_bits(),
            new.to_bits(),
        ))
    }

    /// Sets the value when it is still nil. Returns the value that the fact
    /// then has: all threads get the first one. `value` can be the word of a
    /// cost, and it then gives back this word.
    ///
    /// # Panics
    ///
    /// When `value` or the object is nil. `commit` too.
    #[inline]
    #[must_use]
    pub fn publish(self, value: T) -> T {
        T::from_bits(self.untyped().publish_first(value.to_bits()))
    }

    /// `publish` when other threads can write this field now, else `init`.
    // PERF: a locked instruction waits for all stores before it: about 80
    // cycles in the checker.
    #[inline]
    #[must_use]
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn put(self, value: T, shared: bool) -> T {
        if shared {
            return self.publish(value);
        }
        self.init(value);
        value
    }

    /// Sets the value with one store, also to nil or when there is one, but
    /// not to `u32::MAX`. Only while no other thread can reach the object: in
    /// a new object, and in each object when the threads share none.
    #[inline(always)]
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn init(self, value: T) {
        debug_assert!(value.to_bits() != BUSY, "the value of a fact is wrong");
        writers::check(self.object);
        self.store(value.to_bits());
    }

    /// The byte address of the field: a number that no other fact has, as a
    /// key for a `PairMap` of the values that a thread keeps for itself.
    #[inline]
    #[must_use]
    pub fn key(self) -> u64 {
        // `after` adds `units(8)` to a handle for 8 bytes.
        u64::from(self.object) * (8 / u64::from(units(8))) + u64::from(self.offset)
    }

    /// This fact and a value for it, for `commit`.
    #[inline]
    #[must_use]
    pub fn with(self, value: T) -> Write<'a> {
        Write {
            fact: self.untyped(),
            value: value.to_bits(),
            first: false,
        }
    }

    /// As `with`, for a fact that says which thread writes other words. The
    /// group is lost when the fact has a value, also an equal one, because the
    /// other words can differ. The winner writes them in `fill`, and after the
    /// commit a flag with `or32`. Readers test only the flag. Who finds this
    /// fact with a value and no flag calls `wait_for`.
    #[inline]
    #[must_use]
    pub fn with_first(self, value: T) -> Write<'a> {
        Write {
            first: true,
            ..self.with(value)
        }
    }

    /// The offset of the field in its object.
    #[must_use]
    pub fn offset(self) -> usize {
        usize::from(self.offset)
    }

    /// The place alone.
    #[inline(always)]
    #[must_use]
    pub fn untyped(self) -> FactIn<'a> {
        FactIn {
            object: self.object,
            offset: self.offset,
            memory: PhantomData,
            types: PhantomData,
        }
    }

    #[inline(always)]
    fn load(self) -> u32 {
        raw::load32_acquire(self.object, usize::from(self.offset))
    }

    #[inline(always)]
    fn store(self, value: u32) {
        raw::store32_release(self.object, usize::from(self.offset), value);
    }
}

/// The slow parts, one copy for all types.
impl FactIn<'_> {
    /// The value, after the commit of another thread when there is one.
    #[cold]
    #[inline(never)]
    fn wait(self) -> u32 {
        value_of(self.wait_for_word())
    }

    #[cold]
    #[inline(never)]
    fn wait_for_word(self) -> u32 {
        let word = self.load();
        if word != BUSY {
            return word;
        }
        WAITS.fetch_add(1, Relaxed);
        wait_for(|| Some(self.load()).filter(|&word| word != BUSY))
    }

    // PERF: no call but at its end, so the caller saves no registers for it.
    #[inline(always)]
    fn publish_first(self, value: u32) -> u32 {
        self.check(value);
        writers::note(value);
        pause_at(Place::Publish);
        match raw::swap32(self.object, usize::from(self.offset), NIL, value) {
            NIL => value,
            BUSY => self.publish_after_wait(value),
            before => value_of(before),
        }
    }

    #[cold]
    #[inline(never)]
    fn publish_after_wait(self, value: u32) -> u32 {
        self.wait();
        match self.take(value) {
            NIL => value,
            before => value_of(before),
        }
    }

    /// Changes a nil fact to `value`. Returns the word before: nil, or the
    /// one that the fact keeps.
    fn take(self, value: u32) -> u32 {
        loop {
            let before = raw::swap32(self.object, usize::from(self.offset), NIL, value);
            if before != BUSY {
                return before;
            }
            self.wait();
        }
    }

    #[inline(always)]
    fn check(self, value: u32) {
        assert!(self.object > EMPTY, "a fact of a nil object");
        assert!(is_value(value), "the value of a fact is nil");
    }
}

/// Publishes all values of `group`, or none of them when one of the facts has
/// another value. Returns true when the facts have the values of `group`.
///
/// It is one step for the other threads: a thread that sees one of the new
/// values sees all of them. For two writes of one fact, the last one counts.
/// The order of `group` is not kept.
///
/// It takes each fact with `BUSY`, in the order of their places, so commits
/// cannot wait for each other in a circle. Then `fill` writes what belongs to
/// the group and is no fact: the other words of a place whose guard is in the
/// group (`with_first`), and single bits. It runs only when the group is not
/// lost. Then the facts get their values. A reader waits while a fact is
/// `BUSY`. So who sees a value, a word or a bit of the group with an acquire
/// load finds no fact of it in its old state.
///
/// Others wait for `fill`. So it only stores: it takes no lock, waits for
/// nobody, reads no fact and makes no object.
pub fn commit(group: &mut [Write<'_>], fill: impl FnOnce()) -> bool {
    for write in &*group {
        write.fact.check(write.value);
    }
    // Stable: the last write of a fact stays the last.
    group.sort_by_key(|write| write.fact.key());
    pause_at(Place::Commit);
    let mut taken = 0;
    for i in 0..group.len() {
        let write = group[i];
        let next = group.get(i + 1);
        if next.is_some_and(|next| next.fact.key() == write.fact.key()) {
            continue;
        }
        let before = write.fact.take(BUSY);
        if before == NIL {
            group[taken] = write;
            taken += 1;
        } else if write.first || value_of(before) != value_of(write.value) {
            for write in &group[..taken] {
                write.fact.store(NIL);
            }
            return false;
        }
    }
    // Not before: nobody has seen the values of a lost group, so its job can
    // still take back what it has changed in them.
    for write in &group[..taken] {
        writers::note(write.value);
    }
    pause_at(Place::Taken);
    {
        let _all = Shared::new();
        fill();
    }
    for write in &group[..taken] {
        write.fact.store(write.value);
        pause_at(Place::Values);
    }
    true
}

/// Waits for a short step of another thread, until `ready` gives a value. It
/// panics when that can never come (`shared::give_up`).
pub fn wait_for<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let mut turn = 0;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        pause(&mut turn);
    }
}
