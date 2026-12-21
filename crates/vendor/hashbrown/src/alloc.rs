//! The allocator of a table: the third variant of upstream's `alloc.rs`, the one for a build
//! without the features `nightly` and `allocator-api2`. Upstream takes the trait of `alloc` or of
//! `allocator-api2` with these features. Their trait has no `SHARED`.

#[cfg(any(feature = "nightly", feature = "allocator-api2"))]
compile_error!("this copy of hashbrown has no `nightly` and no `allocator-api2` feature");

use core::ptr::NonNull;
use stdalloc::alloc::{Layout, alloc, dealloc};

#[derive(Debug)]
pub struct AllocError;

#[expect(clippy::missing_safety_doc)] // not exposed outside of this crate
pub unsafe trait Allocator {
    /// Whether a table of this allocator runs the shared code of `raw/shared.rs`.
    const SHARED: bool = false;

    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError>;
    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout);
}

/// The global allocator. A map with it has its own machine code, as upstream. The hot caches of
/// the checker are such maps (`FlatMap`), and the tests compare the shared code with one.
#[derive(Copy, Clone, Default)]
pub struct Global;

unsafe impl Allocator for Global {
    #[inline]
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        match unsafe { NonNull::new(alloc(layout)) } {
            Some(data) => Ok(NonNull::slice_from_raw_parts(data, layout.size())),
            None => Err(AllocError),
        }
    }
    #[inline]
    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
        unsafe {
            dealloc(ptr.as_ptr(), layout);
        }
    }
}

/// The global allocator for a map that shares its machine code with all other maps: see
/// `raw/shared.rs`. It is the `A` parameter of `rustc_hash::FxHashMap`.
#[derive(Copy, Clone, Default)]
pub struct Shared;

unsafe impl Allocator for Shared {
    const SHARED: bool = true;

    #[inline]
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        Global.allocate(layout)
    }
    #[inline]
    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
        unsafe { Global.deallocate(ptr, layout) }
    }
}

pub(crate) fn do_alloc<A: Allocator>(alloc: &A, layout: Layout) -> Result<NonNull<[u8]>, ()> {
    alloc.allocate(layout).map_err(|_| ())
}
