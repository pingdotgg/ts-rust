//! Go `internal/core/workgroup.go`.
//!
//! PORT: work groups in the language service run over dispatch-thread state
//! (`Rc`, `RefCell`), so both groups run serially (PORTING "Go runtime";
//! `project/dirty/interfaces.rs`, decision 1). The compiler, the emitter and
//! the incremental build have their own threads, not these groups. The trait
//! has a lifetime so queued functions can borrow the caller's locals, as Go
//! closures do.

use crate::frontend::prelude::*;
use crate::gostd::{Context, GoError};
use goport_cell::channel::{Receiver, SyncSender, TrySendError};
use std::cell::Cell;
use std::collections::VecDeque;

// Go: core/workgroup.go:11 WorkGroup
pub trait WorkGroup<'a> {
    // Queue queues a function to run. It may be invoked immediately, or deferred until RunAndWait.
    // It is not safe to call Queue after RunAndWait has returned.
    fn queue(&self, fn_: Box<dyn FnOnce() + 'a>);

    // RunAndWait runs all queued functions, blocking until they have all completed.
    fn run_and_wait(&self);
}

// Go: core/workgroup.go:21 NewWorkGroup
// A concurrency of 1 runs the functions on the goroutine that calls RunAndWait; 0 means no limit.
// PORT: a higher limit has no effect, because the functions run one by one.
pub fn new_work_group<'a>(concurrency: i32) -> Rc<dyn WorkGroup<'a> + 'a> {
    if concurrency == 1 {
        Rc::new(SingleThreadedWorkGroup {
            done: Cell::new(false),
            fns: RefCell::new(Vec::new()),
        })
    } else {
        Rc::new(ParallelWorkGroup {
            done: Cell::new(false),
            wg: RefCell::new(VecDeque::new()),
        })
    }
}

// PORT: Go `defer w.done.Store(true)` in RunAndWait.
struct DoneOnDrop<'g>(&'g Cell<bool>);

impl Drop for DoneOnDrop<'_> {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

// Go: core/workgroup.go:38 parallelWorkGroup
// PORT: Go `wg.Go(fn)` starts a goroutine; here the function waits in a
// first-in first-out list, and RunAndWait (Go `wg.Wait()`) runs the list in
// start order.
struct ParallelWorkGroup<'a> {
    done: Cell<bool>,
    wg: RefCell<VecDeque<Box<dyn FnOnce() + 'a>>>,
}

impl<'a> WorkGroup<'a> for ParallelWorkGroup<'a> {
    // Go: core/workgroup.go:46 Queue
    fn queue(&self, fn_: Box<dyn FnOnce() + 'a>) {
        if self.done.get() {
            panic!("Queue called after RunAndWait returned");
        }

        // Go: w.wg.Go(func() { fn() })
        self.wg.borrow_mut().push_back(fn_);
    }

    // Go: core/workgroup.go:58 RunAndWait
    fn run_and_wait(&self) {
        let _done = DoneOnDrop(&self.done);
        // Go: w.wg.Wait()
        loop {
            let fn_ = self.wg.borrow_mut().pop_front();
            let Some(fn_) = fn_ else {
                return;
            };
            fn_();
        }
    }
}

// Go: core/workgroup.go:63 singleThreadedWorkGroup
// PORT: `fnsMu` is dropped (one thread).
struct SingleThreadedWorkGroup<'a> {
    done: Cell<bool>,
    fns: RefCell<Vec<Box<dyn FnOnce() + 'a>>>,
}

impl<'a> WorkGroup<'a> for SingleThreadedWorkGroup<'a> {
    // Go: core/workgroup.go:71 Queue
    fn queue(&self, fn_: Box<dyn FnOnce() + 'a>) {
        if self.done.get() {
            panic!("Queue called after RunAndWait returned");
        }

        self.fns.borrow_mut().push(fn_);
    }

    // Go: core/workgroup.go:81 RunAndWait
    fn run_and_wait(&self) {
        let _done = DoneOnDrop(&self.done);
        loop {
            let Some(fn_) = self.pop() else {
                return;
            };
            fn_();
        }
    }
}

impl<'a> SingleThreadedWorkGroup<'a> {
    // Go: core/workgroup.go:92 pop
    fn pop(&self) -> Option<Box<dyn FnOnce() + 'a>> {
        // Go: take the last function and clear its slot (Allow GC).
        self.fns.borrow_mut().pop()
    }
}

// Go: core/workgroup.go:106 ThrottleGroup
// ThrottleGroup is like errgroup.Group but with global concurrency limiting via a semaphore.
// PORT: serial. Go `semaphore chan struct{}` is the `sync_channel` pair
// (PORTING "Go runtime"); Go `group *errgroup.Group` is its first error,
// because the functions run on the dispatch thread and `gostd::errgroup`
// runs threads.
pub struct ThrottleGroup<'s> {
    pub semaphore: &'s (SyncSender<()>, Receiver<()>),
    pub err: RefCell<Option<GoError>>,
}

// Go: core/workgroup.go:112 NewThrottleGroup
// NewThrottleGroup creates a new ThrottleGroup with the given context and semaphore for concurrency limiting.
// PORT: Go `errgroup.WithContext(ctx)` makes a child context that the
// ThrottleGroup drops unread (`g, _ :=`) and only cancels in Wait. Nothing
// observes it, so the port does not make it.
pub fn new_throttle_group<'s>(
    ctx: &Context,
    semaphore: &'s (SyncSender<()>, Receiver<()>),
) -> ThrottleGroup<'s> {
    let _ = ctx;
    ThrottleGroup {
        semaphore,
        err: RefCell::new(None),
    }
}

impl ThrottleGroup<'_> {
    // Go: core/workgroup.go:122 Go
    // Go runs the given function in a new goroutine, but first acquires a slot from the semaphore.
    // The semaphore slot is released when the function completes.
    // PORT: the goroutine body runs now, in call order.
    pub fn go(&self, fn_: impl FnOnce() -> Result<(), GoError>) {
        // Go: tg.group.Go(func() error { ... })
        let result = {
            // Acquire semaphore slot - this will block until a slot is available
            match self.semaphore.0.try_send(()) {
                Ok(()) => {}
                // PORT: on one thread nothing can free a slot while this
                // waits; Go would block here forever.
                Err(TrySendError::Full(())) => {
                    std::panic!("ThrottleGroup: semaphore full on the dispatch thread")
                }
                Err(TrySendError::Disconnected(())) => {
                    std::panic!("ThrottleGroup: semaphore closed")
                }
            }
            let result = fn_();
            // Release semaphore slot when done
            let _ = self.semaphore.1.try_recv();
            result
        };
        // Go: errgroup keeps the first error (errOnce).
        if let Err(err) = result {
            let mut first = self.err.borrow_mut();
            if first.is_none() {
                *first = Some(err);
            }
        }
    }

    // Go: core/workgroup.go:135 Wait
    // Wait waits for all goroutines to complete and returns the first error encountered, if any.
    pub fn wait(&self) -> Result<(), GoError> {
        match self.err.borrow().clone() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}
