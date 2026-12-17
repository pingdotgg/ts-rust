//! The kernel of the compiler: all of its code with `unsafe`.
//!
//! - The object heap (`heap`): nodes, symbols, types and signatures are 4-byte
//!   handles. `list` has their lists and strings and `heap_struct!`, `atom`
//!   the names, and `table`, `index`, `ids`, `record`, `fact` and `lazy` the
//!   tables and the memos of the checker.
//! - The global allocator (`alloc`), and the memory of both from the system
//!   (`sys`, `thp`).
//! - Containers with one copy of the code for all types: `map`, `index_map`,
//!   `sorted_map`, `once` and `channel`. `shape` is the layout of a type as
//!   data.
//! - Tables that many threads fill at the same time (`shared`).

pub mod alloc;
mod arrays;
pub mod atom;
pub mod channel;
pub mod cost;
#[cfg(target_os = "linux")]
mod exit;
pub mod fact;
pub mod frames;
pub mod heap;
pub mod ids;
pub mod index;
pub mod index_map;
pub mod lazy;
pub mod list;
pub mod map;
pub mod once;
pub mod record;
mod reuse;
pub mod shape;
pub mod shared;
#[cfg(unix)]
pub mod signal;
pub mod small;
pub mod sorted_map;
pub mod store_only;
pub mod stress;
#[cfg(all(target_pointer_width = "64", not(miri)))]
mod sys;
pub mod table;
#[cfg(target_os = "linux")]
mod thp;
pub mod window;
#[cfg(windows)]
pub mod windows;
pub mod writers;
/// Only Linux has settings for huge pages.
#[cfg(not(target_os = "linux"))]
mod thp {
    pub(crate) fn start() -> bool {
        true
    }
    pub(crate) fn grow(_: *mut u8, _: usize) {}
}

#[cfg(test)]
mod shared_map_test;
