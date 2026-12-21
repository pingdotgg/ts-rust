//! `IndexTable`: a `u32` for each id, for the links of a checker.

use crate::fact::Fact;
use crate::heap::{Bump, NIL, raw};
use crate::list::Word;
use crate::store_only::StoreOnly;
use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// log2 of the entries of a page.
const PAGE_SHIFT: u32 = 6;
const PAGE_LEN: u32 = 1 << PAGE_SHIFT;
/// The pages of the first directory: 4 KiB.
const FIRST_LEN: u32 = 1024;

/// A map from an id (`ids::Ids`) or another index to a handle or a small
/// value. Each entry is a field, as a `Fact`. An entry that was not set reads
/// as nil. The entries are in pages, which exist only where one was made.
///
/// A table is for one thread, or for all that got it with `share`. The pages
/// come from the `Bump`s of the threads, which must live as long as the table.
///
/// Index 0 is an object without an id. It has no entry: nobody finds what is
/// written to it.
pub struct IndexTable<T = u32> {
    directory: Directory,
    types: PhantomData<fn() -> T>,
}

/// The pages of a table.
// PERF: the directory is a heap object too. The system gives memory only to
// the parts of a large one that are used, so a large index costs nothing. In
// a language server the ids grow with each edit.
#[derive(Default)]
struct Directory {
    /// The page of each `PAGE_LEN` indexes, or `NIL`.
    pages: Cell<u32>,
    /// The entries of `pages`.
    len: Cell<u32>,
    /// When other threads can have the table too.
    // PERF: `pages` and `len` are copies of the newest directory that this
    // thread knows, so a read is the same for a table of one thread.
    shared: StoreOnly<Arc<Shared>>,
}

/// What the threads that share a table have together.
struct Shared {
    /// The newest directory, and its length in the low half.
    newest: AtomicU64,
    writer: Mutex<Writer>,
}

/// Makes the pages, one at a time. So no page gets lost when the directory
/// gets a larger place.
#[derive(Default)]
struct Writer {
    /// All directories and their lengths. Each page is in all that are long
    /// enough: a thread can still have an old one.
    directories: Vec<(u32, u32)>,
    /// The memory of the directories.
    heap: Bump,
}

/// A table for one thread.
impl<T> Default for IndexTable<T> {
    fn default() -> Self {
        Self {
            directory: Directory::default(),
            types: PhantomData,
        }
    }
}

impl<T: Word> IndexTable<T> {
    /// A table for many threads.
    #[must_use]
    pub fn shared() -> Self {
        let shared = Shared {
            newest: AtomicU64::new(0),
            writer: Mutex::default(),
        };
        Self {
            directory: Directory {
                shared: StoreOnly::new(true, || Arc::new(shared)),
                ..Directory::default()
            },
            types: PhantomData,
        }
    }

    /// The same table, for another thread.
    ///
    /// # Panics
    ///
    /// When the table is not a `shared` one.
    #[must_use]
    pub fn share(&self) -> Self {
        assert!(self.is_shared(), "the table is for one thread");
        Self {
            directory: Directory {
                shared: self.directory.shared.clone(),
                ..Directory::default()
            },
            types: PhantomData,
        }
    }

    #[inline]
    #[must_use]
    pub fn is_shared(&self) -> bool {
        self.directory.shared.is_some()
    }

    /// The entry of `index`, to read it.
    #[inline]
    #[must_use]
    pub fn find(&self, index: u32) -> Fact<T> {
        let directory = &self.directory;
        let number = index >> PAGE_SHIFT;
        // PERF: a page that does not exist is the nil page, which reads as
        // zeros, so only the length needs a test.
        let page = if number < directory.len.get() {
            directory.page(number)
        } else {
            directory.later_page(number)
        };
        entry(page, index)
    }

    /// As `find`, but it reads as nil when this thread has no place for the
    /// index yet. For a fast path that has `find` on its slow path.
    // PERF: no call, so a small function gets no stack frame.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    #[must_use]
    pub fn find_near(&self, index: u32) -> Fact<T> {
        let directory = &self.directory;
        let number = index >> PAGE_SHIFT;
        let page = if number < directory.len.get() {
            directory.page(number)
        } else {
            NIL
        };
        entry(page, index)
    }

    /// The entry of `index`, to write it.
    #[inline]
    #[must_use]
    pub fn make(&self, heap: &Bump, index: u32) -> Fact<T> {
        entry(self.directory.make(heap, index), index)
    }
}

impl Directory {
    /// The page with this number, which is less than `len`.
    #[inline]
    fn page(&self, number: u32) -> u32 {
        raw::load32_acquire(self.pages.get(), number as usize * 4)
    }

    /// Has no thread made a larger directory than that of this thread?
    #[inline]
    fn is_newest(&self) -> bool {
        self.shared.get().is_none_or(|shared| {
            (shared.newest.load(Ordering::Acquire) >> 32) as u32 == self.pages.get()
        })
    }

    /// The page with a number that this thread has no place for.
    #[cold]
    #[inline(never)]
    #[allow(clippy::cast_possible_truncation)]
    fn later_page(&self, number: u32) -> u32 {
        if let Some(shared) = self.shared.get() {
            let newest = shared.newest.load(Ordering::Acquire);
            self.pages.set((newest >> 32) as u32);
            self.len.set(newest as u32);
        }
        if number < self.len.get() {
            self.page(number)
        } else {
            NIL
        }
    }

    /// The page of `index`, made when it does not exist.
    // PERF: one copy for all tables. A checker sets an entry once and reads
    // it about 5 times.
    #[inline(never)]
    fn make(&self, heap: &Bump, index: u32) -> u32 {
        if index == 0 {
            return heap.alloc_bytes(4);
        }
        let number = index >> PAGE_SHIFT;
        if number < self.len.get() {
            let page = self.page(number);
            // A page goes to the newest directory last. So a page that is only
            // in an older one is not there for all threads yet, and they would
            // not find a value in it. The lock waits for its maker.
            if page != NIL && self.is_newest() {
                return page;
            }
        }
        if let Some(shared) = self.shared.get() {
            return self.make_shared(shared, heap, number);
        }
        if number >= self.len.get() {
            self.grow(heap, number + 1);
        }
        let page = heap.alloc_bytes(PAGE_LEN as usize * 4);
        raw::store32(self.pages.get(), number as usize * 4, page);
        page
    }

    #[cold]
    #[inline(never)]
    fn make_shared(&self, shared: &Shared, heap: &Bump, number: u32) -> u32 {
        let mut writer = shared.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let page = self.later_page(number);
        if page != NIL {
            return page;
        }
        if number >= self.len.get() {
            self.grow(&writer.heap, number + 1);
            let (pages, len) = (self.pages.get(), self.len.get());
            writer.directories.push((pages, len));
            let newest = u64::from(pages) << 32 | u64::from(len);
            shared.newest.store(newest, Ordering::Release);
        }
        let page = heap.alloc_bytes(PAGE_LEN as usize * 4);
        for &(pages, len) in &writer.directories {
            if number < len {
                let _ = raw::publish32(pages, number as usize * 4, page);
            }
        }
        page
    }

    #[cold]
    fn grow(&self, heap: &Bump, need: u32) {
        let len = need.next_power_of_two().max(FIRST_LEN);
        let pages = heap.alloc_bytes(len as usize * 4);
        for i in 0..self.len.get() as usize {
            let page = raw::load32(self.pages.get(), i * 4);
            if page != NIL {
                raw::store32(pages, i * 4, page);
            }
        }
        self.pages.set(pages);
        self.len.set(len);
    }
}

#[inline(always)]
#[allow(clippy::inline_always)] // As in `heap.rs`.
fn entry<T: Word>(page: u32, index: u32) -> Fact<T> {
    Fact::at(page, (index % PAGE_LEN) as usize * 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_that_was_not_set_is_zero() {
        let heap = Bump::new();
        let mut table = IndexTable::<u32>::default();
        for large in [1 << 20, 1 << 21] {
            let get = |i| table.find(i).published();
            let set = |i, value| table.make(&heap, i).init(value);
            assert_eq!([0, 200, u32::MAX].map(get), [0; 3]);
            set(200, 7);
            assert_eq!(
                [199, 200, 201, 200 - 64, 200 + 64, large].map(get),
                [0, 7, 0, 0, 0, 0]
            );
            // A larger directory keeps the pages.
            set(large, 8);
            set(201, 9);
            assert_eq!([200, 201, large].map(get), [7, 9, 8]);
            set(200, 0);
            assert_eq!([200, 201, large + 1].map(get), [0, 9, 0]);
            table = IndexTable::shared();
        }
    }

    #[test]
    fn an_object_without_an_id_has_no_entry() {
        let heap = Bump::new();
        let table = IndexTable::<u32>::default();
        table.make(&heap, 5).init(6);
        table.make(&heap, 0).init(7);
        assert_eq!([0, 5].map(|i| table.find(i).published()), [0, 6]);
    }

    /// Threads fill the same pages. All find the first value of each entry,
    /// and the entries of a list that all put at the front of `LIST`.
    #[test]
    fn threads_have_one_table() {
        const THREADS: u32 = 4;
        const KEYS: u32 = if cfg!(miri) { 30 } else { 5000 };
        const LIST: u32 = KEYS + 1;
        let table = IndexTable::<u32>::shared();
        let start = std::sync::Barrier::new(THREADS as usize);
        let results: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS)
                .map(|thread| {
                    let (table, start) = (table.share(), &start);
                    scope.spawn(move || {
                        let heap = Bump::new();
                        start.wait();
                        let values: Vec<u32> = (1..=KEYS)
                            .map(|key| {
                                let mine = key * THREADS + thread;
                                let first = table.make(&heap, key).publish(mine);
                                let record = heap.alloc_bytes(8);
                                raw::store32(record, 4, mine);
                                let list = table.make(&heap, LIST);
                                let mut next = list.plain();
                                loop {
                                    raw::store32(record, 0, next);
                                    let newest = list.replace(next, record);
                                    if newest == next {
                                        break;
                                    }
                                    next = newest;
                                }
                                first
                            })
                            .collect();
                        (values, heap)
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for (values, _) in &results {
            assert_eq!(values, &results[0].0);
        }
        for (key, &value) in (1..).zip(&results[0].0) {
            assert_eq!(table.find(key).published(), value);
            assert_eq!(value / THREADS, key);
        }
        let mut record = table.find(LIST).plain();
        let mut found = Vec::new();
        while record != NIL {
            found.push(raw::load32(record, 4));
            record = raw::load32(record, 0);
        }
        found.sort_unstable();
        let all: Vec<u32> = (THREADS..(KEYS + 1) * THREADS).collect();
        assert_eq!(found, all);
    }
}
