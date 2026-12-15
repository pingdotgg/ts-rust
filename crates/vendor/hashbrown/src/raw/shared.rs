//! One machine code copy of the table code for all key and value types.
//!
//! Upstream makes a copy of the probe, insert, grow, erase, clone and drop code for each key and
//! value type. A program with 500 map types pays about 1.7 KB for each. A map with the marker
//! [`Shared`](crate::Shared) in its `A` parameter calls the functions of this module instead.
//! They know an element by an [`Elem`] (its size, the offset of its key and its drop function),
//! a key by its hash and equality functions, and a query by a pointer. Only the lookup of a small
//! key (an id) has a copy for each key type.
//!
//! The functions run the code of [`RawTableInner`] that the typed maps run: the same layout, probe
//! order, growth and tombstones. So a shared map and a typed map with the same history have the
//! same iteration order.
//!
//! There are three layers:
//! - methods of `RawTableInner` that are not generic: one copy in the program,
//! - functions generic over the key, the query and the hasher (`find_key`, ...): one copy for each
//!   key type. The value type is not in their type,
//! - methods of `RawTable<(K, V), A>` that turn the pointers back into references.

use super::{
    Bucket, Fallibility, RawIterRange, RawTable, RawTableInner, SizedTypeProperties, TableLayout,
};
use crate::Equivalent;
use crate::alloc::{Allocator, Shared};
use crate::control::{Group, Tag, TagSliceExt};
use crate::scopeguard::{ScopeGuard, guard};
use core::hash::{BuildHasher, Hash};
use core::mem::{self, ManuallyDrop, MaybeUninit, offset_of, transmute};
use core::ptr::{self, NonNull};

/// What the shared code must know about the elements of a table.
pub(super) struct Elem {
    layout: TableLayout,
    /// The offset of the key in the element. 0 in a table without keys.
    key: usize,
    /// Drops an element. `None` when that does nothing.
    drop: Option<unsafe fn(*mut u8)>,
}

/// What the shared code must know, with `Elem`, about the key and the value of an element.
struct Pair {
    key_size: usize,
    /// The offset of the value.
    value: usize,
    value_size: usize,
}

/// The hash of the key at the pointer.
type HashFn = unsafe fn(*const u8) -> u64;
/// Whether the query at the first pointer is equal to the key at the second one.
type EqFn = unsafe fn(*const u8, *const u8) -> bool;

impl Elem {
    const fn new<T>(key: usize) -> Self {
        Self {
            layout: TableLayout::new::<T>(),
            key,
            // Pointers to all sized types have the same ABI.
            drop: if T::NEEDS_DROP {
                Some(unsafe {
                    transmute::<unsafe fn(*mut T), unsafe fn(*mut u8)>(ptr::drop_in_place::<T>)
                })
            } else {
                None
            },
        }
    }
}

/// # Safety
///
/// For all methods: `elem` describes the type of the elements in the table, and `hash`, `eq` and
/// `query` belong to its key type.
impl RawTableInner {
    /// The element at `index`.
    #[inline]
    unsafe fn elem_ptr(&self, index: usize, elem: &Elem) -> *mut u8 {
        unsafe { self.bucket_ptr(index, elem.layout.size) }
    }

    /// The element whose key is `eq`, or null.
    #[inline(always)]
    unsafe fn probe(&self, hash: u64, elem: &Elem, eq: impl Fn(*const u8) -> bool) -> *mut u8 {
        unsafe {
            match self.find_inner(hash, &mut |index| {
                eq(self.elem_ptr(index, elem).add(elem.key))
            }) {
                Some(index) => self.elem_ptr(index, elem),
                None => ptr::null_mut(),
            }
        }
    }

    /// The element whose key is equal to the query, or null.
    unsafe fn find_elem(&self, hash: u64, query: *const u8, eq: EqFn, elem: &Elem) -> *mut u8 {
        unsafe { self.probe(hash, elem, |key| eq(query, key)) }
    }

    /// Makes room for `additional` elements.
    #[inline]
    unsafe fn reserve_elems(&mut self, additional: usize, rehash: HashFn, elem: &Elem) {
        if additional > self.growth_left {
            unsafe { self.grow_elems(additional, rehash, elem) }
        }
    }

    #[cold]
    #[inline(never)]
    unsafe fn grow_elems(&mut self, additional: usize, rehash: HashFn, elem: &Elem) {
        unsafe {
            // It does not return an error when it is infallible.
            let _ = self.reserve_rehash_inner(
                &Shared,
                additional,
                &|table, index| rehash(table.elem_ptr(index, elem).add(elem.key)),
                Fallibility::Infallible,
                elem.layout,
                elem.drop,
            );
        }
    }

    /// The element whose key is equal to the query and `true`, or a free place and `false`. The
    /// table then counts the place as full: the caller must write the element at once.
    unsafe fn find_or_take(
        &mut self,
        hash: u64,
        query: *const u8,
        eq: EqFn,
        rehash: HashFn,
        elem: &Elem,
    ) -> (*mut u8, bool) {
        unsafe {
            self.reserve_elems(1, rehash, elem);
            match self.find_or_find_insert_index_inner(hash, &mut |index| {
                eq(query, self.elem_ptr(index, elem).add(elem.key))
            }) {
                Ok(index) => (self.elem_ptr(index, elem), true),
                Err(index) => {
                    let old = *self.ctrl(index);
                    self.record_item_insert_at(index, old, Tag::full(hash));
                    (self.elem_ptr(index, elem), false)
                }
            }
        }
    }

    /// Puts a key and a value in the table. When the table has the key, the old value is now at
    /// `value`, and the result is null. Else the result is the place of the key: the caller must
    /// write it at once. A panic in `hash` or `eq` drops the key and the value.
    #[inline(never)]
    unsafe fn insert_elem(
        &mut self,
        key: *const u8,
        value: *mut u8,
        pair: &Pair,
        hash: HashFn,
        eq: EqFn,
        elem: &Elem,
    ) -> *mut u8 {
        unsafe {
            let parts = guard((), |()| drop_parts(key, value, pair, elem));
            let query = (&raw const key).cast();
            let (ptr, found) = self.find_or_take(hash(key), query, eq, hash, elem);
            mem::forget(parts);
            let place = ptr.add(pair.value);
            if found {
                ptr::swap_nonoverlapping(place, value, pair.value_size);
                return ptr::null_mut();
            }
            copy_elem(value, place, pair.value_size);
            ptr.add(elem.key)
        }
    }

    /// A free place for an element with this hash. The table has room (`reserve_elems`) and
    /// counts the place as full: the caller must write the element at once.
    unsafe fn take(&mut self, hash: u64, size: usize) -> *mut u8 {
        unsafe {
            let (index, old) = self.prepare_insert_index(hash);
            self.growth_left -= old.special_is_empty() as usize;
            self.items += 1;
            self.bucket_ptr(index, size)
        }
    }

    /// Takes the element at `ptr` out of the table. Its bytes stay: the caller reads or drops it.
    unsafe fn erase_elem(&mut self, ptr: *mut u8, size: usize) {
        unsafe {
            // The element of index 0 ends where the control bytes start.
            let index = (self.ctrl.as_ptr() as usize - ptr as usize) / size - 1;
            self.erase(index);
        }
    }

    /// Drops the elements and frees the memory.
    unsafe fn drop_elems(&mut self, elem: &Elem) {
        unsafe {
            if let Some(drop) = elem.drop
                && self.items != 0
            {
                for index in self.full_buckets_indices() {
                    drop(self.elem_ptr(index, elem));
                }
            }
            self.free_buckets(&Shared, elem.layout);
        }
    }

    /// Drops the elements and keeps the memory. The table is empty also when a drop panics.
    unsafe fn clear_elems(&mut self, elem: &Elem) {
        unsafe {
            let table = guard(self, |table| table.clear_no_drop());
            if let Some(drop) = elem.drop
                && table.items != 0
            {
                for index in table.full_buckets_indices() {
                    drop(table.elem_ptr(index, elem));
                }
            }
        }
    }

    /// A copy with the same places. `clone` writes a copy of the first element to the second place.
    unsafe fn clone_elems(&self, elem: &Elem, clone: unsafe fn(*const u8, *mut u8)) -> Self {
        unsafe {
            let result = Self::new_uninitialized(
                &Shared,
                elem.layout,
                self.num_buckets(),
                Fallibility::Infallible,
            );
            let mut new = result.unwrap_unchecked();
            // The new table is empty until the end. A panic in `clone` drops the copies of before
            // it and then frees the memory.
            new.ctrl_slice().fill_empty();
            let mut new = guard(new, |new| new.drop_elems(elem));
            for index in self.full_buckets_indices() {
                clone(self.elem_ptr(index, elem), new.elem_ptr(index, elem));
                new.set_ctrl(index, *self.ctrl(index));
                new.items += 1;
            }
            // The tombstones too.
            self.ctrl(0)
                .copy_to_nonoverlapping(new.ctrl(0), self.num_ctrl_bytes());
            new.growth_left = self.growth_left;
            ScopeGuard::into_inner(new)
        }
    }
}

/// Copies the bytes of an element. Most elements have 8 to 32: a call of `memcpy` costs more.
#[inline(always)]
pub(super) unsafe fn copy_elem(from: *const u8, to: *mut u8, size: usize) {
    unsafe {
        // The first and the last 16 or 8 bytes. They can overlap.
        match size {
            16..=32 => {
                ptr::copy_nonoverlapping(from, to, 16);
                ptr::copy_nonoverlapping(from.add(size - 16), to.add(size - 16), 16);
            }
            8..16 => {
                ptr::copy_nonoverlapping(from, to, 8);
                ptr::copy_nonoverlapping(from.add(size - 8), to.add(size - 8), 8);
            }
            _ => ptr::copy_nonoverlapping(from, to, size),
        }
    }
}

/// Drops a key and a value that are in no table. `Elem` drops only whole elements, so this makes a
/// table of one element.
#[cold]
#[inline(never)]
unsafe fn drop_parts(key: *const u8, value: *const u8, pair: &Pair, elem: &Elem) {
    unsafe {
        let mut one = RawTableInner::with_capacity(&Shared, elem.layout, 1);
        let ptr = one.take(0, elem.layout.size);
        ptr::copy_nonoverlapping(key, ptr.add(elem.key), pair.key_size);
        ptr::copy_nonoverlapping(value, ptr.add(pair.value), pair.value_size);
        one.drop_elems(elem);
    }
}

/// The hasher of a shared map. It has no state (`HashMap::SHARED`), so each address is right.
#[inline]
unsafe fn hasher<'a, S>() -> &'a S {
    debug_assert_eq!(size_of::<S>(), 0);
    unsafe { NonNull::<S>::dangling().as_ref() }
}

#[inline]
fn hash_of<S: BuildHasher, Q: Hash + ?Sized>(query: &Q) -> u64 {
    crate::map::make_hash::<Q, S>(unsafe { hasher::<S>() }, query)
}

unsafe fn rehash<K: Hash, S: BuildHasher>(key: *const u8) -> u64 {
    hash_of::<S, K>(unsafe { &*key.cast::<K>() })
}

/// The query is a pointer to the reference `&Q`: a `Q` can be unsized.
unsafe fn equal<K, Q: Equivalent<K> + ?Sized>(query: *const u8, key: *const u8) -> bool {
    unsafe { (*query.cast::<&Q>()).equivalent(&*key.cast::<K>()) }
}

unsafe fn find_key<K, Q, S>(table: &RawTableInner, query: &Q, elem: &Elem) -> *mut u8
where
    Q: Hash + Equivalent<K> + ?Sized,
    S: BuildHasher,
{
    if table.items == 0 {
        return ptr::null_mut();
    }
    let hash = hash_of::<S, Q>(query);
    unsafe {
        if size_of::<K>() <= 8 && !K::NEEDS_DROP {
            // Most lookups have such a key, an id. They compare it here, without a call.
            return table.probe(hash, elem, |key| query.equivalent(&*key.cast::<K>()));
        }
        table.find_elem(hash, (&raw const query).cast(), equal::<K, Q>, elem)
    }
}

unsafe fn find_or_take_key<K, S>(table: &mut RawTableInner, key: &K, elem: &Elem) -> (*mut u8, bool)
where
    K: Hash + Eq,
    S: BuildHasher,
{
    let hash = hash_of::<S, K>(key);
    unsafe {
        table.find_or_take(
            hash,
            (&raw const key).cast(),
            equal::<K, K>,
            rehash::<K, S>,
            elem,
        )
    }
}

/// Puts a key and a value in the table. `true` when the table had the key: it keeps its own key, and
/// the old value is now at `value`. The caller must not drop the key, nor the value after `false`.
unsafe fn insert_key<K, S>(
    table: &mut RawTableInner,
    key: *mut K,
    value: *mut u8,
    pair: &Pair,
    elem: &Elem,
) -> bool
where
    K: Hash + Eq,
    S: BuildHasher,
{
    unsafe {
        let (hash, eq) = (rehash::<K, S>, equal::<K, K>);
        let place = table.insert_elem(key.cast(), value, pair, hash, eq, elem);
        if place.is_null() {
            key.drop_in_place();
        } else {
            place.cast::<K>().write(key.read());
        }
        place.is_null()
    }
}

/// The hash of the key and its element. When that is null, the table has room for one element.
unsafe fn entry_of_key<K, S>(table: &mut RawTableInner, key: &K, elem: &Elem) -> (u64, *mut u8)
where
    K: Hash + Eq,
    S: BuildHasher,
{
    let hash = hash_of::<S, K>(key);
    unsafe {
        let ptr = table.find_elem(hash, (&raw const key).cast(), equal::<K, K>, elem);
        if ptr.is_null() {
            table.reserve_elems(1, rehash::<K, S>, elem);
        }
        (hash, ptr)
    }
}

/// Takes the element with this key out of the table: the bytes at the pointer are the element.
unsafe fn remove_key<K, Q, S>(table: &mut RawTableInner, query: &Q, elem: &Elem) -> *mut u8
where
    Q: Hash + Equivalent<K> + ?Sized,
    S: BuildHasher,
{
    unsafe {
        let ptr = find_key::<K, Q, S>(table, query, elem);
        if !ptr.is_null() {
            table.erase_elem(ptr, elem.layout.size);
        }
        ptr
    }
}

/// The methods of a shared map (`HashMap::SHARED`). The small ones are always inlined: a function
/// for each value type would be larger than its body.
impl<K, V, A: Allocator> RawTable<(K, V), A> {
    const ELEM: &'static Elem = &Elem::new::<(K, V)>(offset_of!((K, V), 0));
    const PAIR: &'static Pair = &Pair {
        key_size: size_of::<K>(),
        value: offset_of!((K, V), 1),
        value_size: size_of::<V>(),
    };

    /// The element of a key.
    #[inline(always)]
    pub(crate) fn find_key<Q, S>(&self, query: &Q) -> Option<NonNull<(K, V)>>
    where
        Q: Hash + Equivalent<K> + ?Sized,
        S: BuildHasher,
    {
        NonNull::new(unsafe { find_key::<K, Q, S>(&self.table, query, Self::ELEM) }.cast())
    }

    #[inline]
    pub(crate) fn remove_key<Q, S>(&mut self, query: &Q) -> Option<(K, V)>
    where
        Q: Hash + Equivalent<K> + ?Sized,
        S: BuildHasher,
    {
        unsafe {
            let ptr = remove_key::<K, Q, S>(&mut self.table, query, Self::ELEM);
            (!ptr.is_null()).then(|| ptr.cast::<(K, V)>().read())
        }
    }

    #[inline]
    pub(crate) fn insert_key<S>(&mut self, key: K, value: V) -> Option<V>
    where
        K: Hash + Eq,
        S: BuildHasher,
    {
        if size_of::<(K, V)>() <= 32 && !<(K, V)>::NEEDS_DROP {
            // The hot maps have such elements. A typed write is faster, and a panic leaks nothing.
            return unsafe {
                let (ptr, found) = find_or_take_key::<K, S>(&mut self.table, &key, Self::ELEM);
                let ptr = ptr.cast::<(K, V)>();
                if found {
                    return Some(mem::replace(&mut (*ptr).1, value));
                }
                ptr.write((key, value));
                None
            };
        }
        let mut key = ManuallyDrop::new(key);
        let mut value = MaybeUninit::new(value);
        unsafe {
            insert_key::<K, S>(
                &mut self.table,
                &raw mut *key,
                value.as_mut_ptr().cast(),
                Self::PAIR,
                Self::ELEM,
            )
            .then(|| value.assume_init())
        }
    }

    /// The hash of the key and its element. When that is `None`, the table has room for it.
    #[inline]
    pub(crate) fn entry_of_key<S>(&mut self, key: &K) -> (u64, Option<Bucket<(K, V)>>)
    where
        K: Hash + Eq,
        S: BuildHasher,
    {
        unsafe {
            let (hash, ptr) = entry_of_key::<K, S>(&mut self.table, key, Self::ELEM);
            // `Bucket` points to the end of an element.
            let end = NonNull::new(ptr.cast::<(K, V)>()).map(|ptr| Bucket { ptr: ptr.add(1) });
            (hash, end)
        }
    }

    #[inline(always)]
    pub(crate) fn reserve_keys<S>(&mut self, additional: usize)
    where
        K: Hash,
        S: BuildHasher,
    {
        unsafe {
            self.table
                .reserve_elems(additional, rehash::<K, S>, Self::ELEM);
        }
    }
}

/// The parts of `RawTable` that a shared table runs without a typed copy.
impl<T, A: Allocator> RawTable<T, A> {
    const ANY: &'static Elem = &Elem::new::<T>(0);

    /// Writes a new element. The table has room for it.
    #[inline]
    pub(super) unsafe fn shared_insert(&mut self, hash: u64, value: T) -> Bucket<T> {
        unsafe {
            let ptr = NonNull::new_unchecked(self.table.take(hash, size_of::<T>()).cast::<T>());
            ptr.write(value);
            Bucket { ptr: ptr.add(1) }
        }
    }

    #[inline(always)]
    pub(super) unsafe fn shared_erase(&mut self, ptr: *mut T) {
        unsafe { self.table.erase_elem(ptr.cast(), size_of::<T>()) }
    }

    #[inline(always)]
    pub(super) unsafe fn shared_drop(&mut self) {
        unsafe { self.table.drop_elems(Self::ANY) }
    }

    #[inline(always)]
    pub(super) unsafe fn shared_clear(&mut self) {
        unsafe { self.table.clear_elems(Self::ANY) }
    }

    #[inline]
    pub(super) unsafe fn shared_clone(&self) -> RawTableInner
    where
        T: Clone,
    {
        unsafe {
            self.table.clone_elems(Self::ANY, |from, to| {
                to.cast::<T>().write((*from.cast::<T>()).clone());
            })
        }
    }
}

/// The next element of a range that has one more.
unsafe fn next_elem(range: &mut RawIterRange<u8>, size: usize) -> NonNull<u8> {
    unsafe {
        loop {
            if let Some(index) = range.current_group.next() {
                return range.data.ptr.sub(index * size);
            }
            let group = Group::load_aligned(range.next_ctrl.cast());
            range.current_group = group.match_full().into_iter();
            range.data.ptr = range.data.ptr.sub(Group::WIDTH * size);
            range.next_ctrl = range.next_ctrl.add(Group::WIDTH);
        }
    }
}

impl<T> RawIterRange<T> {
    /// `next_impl::<false>`, with one copy of its code for all element types. All maps use it.
    #[inline(always)]
    pub(super) unsafe fn next_elem(&mut self) -> Bucket<T> {
        unsafe {
            if T::IS_ZERO_SIZED {
                return self.next_impl::<false>().unwrap_unchecked();
            }
            // The two types have the same layout: `T` is only behind a pointer.
            let range = (&raw mut *self).cast::<RawIterRange<u8>>();
            let ptr = next_elem(&mut *range, size_of::<T>()).cast();
            Bucket { ptr }
        }
    }
}
