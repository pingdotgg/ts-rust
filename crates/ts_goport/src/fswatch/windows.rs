//! Go: internal/fswatch/windows.go (the Windows ReadDirectoryChangesW
//! backend).
//!
//! PORT: D-W1 (no `unsafe` in ts_goport). Go's overlapped
//! ReadDirectoryChangesW needs raw pointers (the OVERLAPPED struct, the
//! buffer the kernel fills, the FILE_NOTIFY_INFORMATION chain). They are in
//! `goport_cell::windows::FolderChanges`, which does one read at a time and
//! gives each record as its action and its name.
//!
//! PORT: Windows cancels a read when the thread that started it ends. A Go
//! goroutine starts the first read in subscribe, because Go keeps its
//! threads. Here the thread of `run` starts it, and subscribe waits for that.
//!
//! PORT: the open error text is Rust's Windows message for the error code (the
//! "(os error N)" suffix removed), as Go's `windows.Errno` text.

use crate::fswatch::prelude::*;

use goport_cell::channel::{Sender, channel};
use goport_cell::once::LazyLock;
use goport_cell::windows::{FolderChange, FolderChanges, cancel_reads};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::sync::{Arc, Mutex, Weak};

use crate::frontend::vfs::osvfs::{go_string_from_os, os_path};
use crate::fswatch::syscall;
use crate::gostd::errors;

// ---------------------------------------------------------------------------
// windows.go: Windows ReadDirectoryChangesW backend
//
// Uses the Win32 ReadDirectoryChangesW API with overlapped (asynchronous)
// I/O to monitor directory trees. Unlike the Unix backends, there is no
// shared event loop; each watch owns its own goroutine that
// independently polls for directory changes.
//
// Goroutines and threading:
//   - One goroutine per watch (run). It blocks in GetOverlappedResult
//     waiting for ReadDirectoryChangesW completions. processCompletion and
//     processOne execute on this goroutine. There is no shared event loop.
//   - subscribe runs on the caller's goroutine. It opens the directory handle,
//     spawns run(), and waits until run() has armed the first
//     ReadDirectoryChangesW.
//   - closeWatch runs on the caller's goroutine. It calls CancelIoEx, waking
//     the run goroutine so it can exit cleanly.
//   - fatal() spawns a separate goroutine for handleWatcherError to avoid
//     deadlock: handleWatcherError → closeWatch → wait(doneCh), but doneCh
//     is only closed when run() returns. The indirection lets run() exit first.
//
// Callback delivery:
//   dirWatch.notify() posts to the shared process-wide debouncer. After a
//   coalescing window (50 ms min / 500 ms max), the debouncer invokes all
//   registered WatchCallbacks on its own dedicated goroutine; never on
//   the caller's goroutine or the per-watch goroutine.
//
// Event dispatch (processCompletion / processOne, on run goroutine):
//  1. Wait for the overlapped read to complete (GetOverlappedResult), and
//     walk its FILE_NOTIFY_INFORMATION list.
//  2. Arm the next ReadDirectoryChangesW immediately.
//  3. For each record:
//     - FILE_ACTION_ADDED / RENAMED_NEW_NAME  → events.create (→ EventUpdate)
//     - FILE_ACTION_MODIFIED                  → events.update (→ EventUpdate)
//     - FILE_ACTION_REMOVED / RENAMED_OLD_NAME → events.remove + tree.remove
//  4. Call dirWatch.notify() to trigger the debouncer.
//
// Error recovery:
//   - ERROR_OPERATION_ABORTED → normal shutdown (CancelIoEx was called).
//   - ERROR_INVALID_PARAMETER → shrink buffer to 64 KB (network share limit).
//   - ERROR_NOTIFY_ENUM_DIR  → ErrOverflow (too many changes queued).
//   - ERROR_ACCESS_DENIED    → check if the watched dir was deleted.
//
// Shutdown:
//   CancelIoEx cancels in-flight IO → run() goroutine exits → the directory
//   handle closes → doneCh closed.
// ---------------------------------------------------------------------------

// Go: windows.go:106 errGetFileInfo
pub static ERR_GET_FILE_INFO: LazyLock<GoError> =
    LazyLock::new(|| errors::new("could not get file information"));
// Go: windows.go:107 errReadChanges
pub static ERR_READ_CHANGES: LazyLock<GoError> =
    LazyLock::new(|| errors::new("failed to read changes"));
// Go: windows.go:109 errUnknown
pub static ERR_UNKNOWN: LazyLock<GoError> = LazyLock::new(|| errors::new("unknown error"));

const DEFAULT_BUF_SIZE: usize = 1024 * 1024;
const NETWORK_BUF_SIZE: usize = 64 * 1024;

/// Go: `FILE_NOTIFY_CHANGE_FILE_NAME`, `_DIR_NAME`, `_SIZE` and `_LAST_WRITE`.
const NOTIFY_CHANGE_FILTER: u32 = 0x1 | 0x2 | 0x8 | 0x10;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// Opens a folder too.
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

// Go: windows.go:123 windowsBackend
/// windowsBackend.
///
/// PORT: `self_` is the backend's own `Arc`, for fatal's goroutine.
pub struct WindowsBackend {
    pub base: WatcherBase,
    self_: Weak<WindowsBackend>,
}

// Go: windows.go:127 init
// PORT: Go's `init()` sets the factory on the package var `windowsWatcher`;
// the port's package var calls this when it is built.
pub fn init(windows_watcher: &mut WatcherStruct) {
    let factory: WatcherFactory = || -> Arc<dyn WatcherImpl> { new_windows_backend() };
    windows_watcher.factory = Some(factory);
}

// Go: windows.go:131 newWindowsBackend
pub fn new_windows_backend() -> Arc<WindowsBackend> {
    Arc::new_cyclic(|self_: &Weak<WindowsBackend>| {
        let b = WindowsBackend {
            base: WatcherBase::default(),
            self_: self_.clone(),
        };
        let self_impl: Weak<dyn WatcherImpl> = self_.clone();
        b.base.init(self_impl);
        b
    })
}

impl WatcherImpl for WindowsBackend {
    // Go: windows.go:139 windowsBackend.start
    /// start notifies that the watcherImpl is ready. Each watch owns
    /// its own goroutine, so there's no shared event loop to start.
    fn start(&self) -> Result<(), GoError> {
        self.base.notify_started();
        Ok(())
    }

    // Go: windows.go:443 windowsBackend.subscribe
    /// subscribe mirrors `windowsBackend::subscribe`.
    fn subscribe(&self, w: &Arc<DirWatch>) -> Result<(), GoError> {
        let sub = new_windows_subscription(self, w)?;
        // Arm the first ReadDirectoryChangesW synchronously so that any file
        // operation a caller performs after subscribe returns is guaranteed
        // to be observed. Doing this in run() would race the spawning
        // goroutine with the caller's first filesystem op, occasionally
        // missing the initial create event or seeing it as a stray modify.
        // PORT: run() does it, and this waits for the answer.
        let (armed, first_read) = channel();
        let running = sub.clone();
        crate::core::GoThread::new().spawn(move || running.run(armed));
        first_read
            .recv()
            .unwrap_or_else(|_| Err(sub.error(ERR_READ_CHANGES.clone())))?;
        *w.state.lock().unwrap() = Some(Box::new(sub));
        Ok(())
    }

    // Go: windows.go:469 windowsBackend.closeWatch
    /// closeWatch mirrors `windowsBackend::closeWatch`. Signals the watch
    /// goroutine to stop and waits for it to finish; that way the directory
    /// handle is guaranteed to be closed before this returns, so a follow-on
    /// operation (e.g. immediately re-watching, deleting the directory) sees
    /// a clean slate.
    fn close_watch(&self, w: &Arc<DirWatch>) -> Result<(), GoError> {
        let state = w.state.lock().unwrap().take();
        let Some(sub) = state.and_then(|s| s.downcast::<Arc<WindowsSubscription>>().ok()) else {
            return Ok(());
        };
        sub.stop();
        sub.done_ch.wait();
        Ok(())
    }

    // Go: windows.go:481 windowsBackend.shutdown
    /// shutdown mirrors `windowsBackend::~windowsBackend`.
    fn shutdown(&self) {
        // Nothing to do; each watch owns its goroutine and is stopped
        // by closeWatch.
    }

    fn base(&self) -> &WatcherBase {
        &self.base
    }
}

// Go: windows.go:145 windowsSubscription
/// windowsSubscription.
///
/// PORT: Go's `first` and `bufBytes` are in `run`. Go's `stopCh` woke the
/// helper goroutine that cancels a read which starts after stop; here no read
/// starts after it (`begin_read`).
pub struct WindowsSubscription {
    pub mu: Mutex<WindowsSubscriptionLocked>,
    pub watcher_impl: Weak<WindowsBackend>,
    pub dir_watch: Arc<DirWatch>,
    pub done_ch: SignalChan,
}

/// PORT: the `windowsSubscription` fields that Go `s.mu` guards.
#[derive(Default)]
pub struct WindowsSubscriptionLocked {
    pub stopped: bool,
    /// None when run has ended.
    pub handle: Option<Arc<File>>,
}

// PORT: Go `windows.Errno.Error()` is the system message. Rust's text is the
// same message followed by " (os error N)".
fn win_error_text(err: &std::io::Error) -> String {
    let text = err.to_string();
    match (err.raw_os_error(), text.rfind(" (os error ")) {
        (Some(_), Some(i)) => text[..i].to_string(),
        _ => text,
    }
}

// PORT: Go `fmt.Errorf("%w: watched directory removed", ErrWatchTerminated)`.
fn watched_directory_removed() -> GoError {
    errors::errorf(
        format!(
            "{}: watched directory removed",
            ERR_WATCH_TERMINATED.error()
        ),
        vec![ERR_WATCH_TERMINATED.clone()],
    )
}

/// PORT: Go `windows.GetFileAttributes`, which does not follow a link. None
/// when there is nothing at `path`, and for what is marked for deletion: its
/// name stays until the last handle closes. `std::fs::symlink_metadata` finds
/// that name in the parent folder, so this opens `path` itself.
fn is_directory(path: &str) -> Option<bool> {
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(os_path(path))
        .ok()?;
    let attributes = file.metadata().ok()?.file_attributes();
    Some(attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
}

// Go: windows.go:163 newWindowsSubscription
pub fn new_windows_subscription(
    watcher_impl: &WindowsBackend,
    w: &Arc<DirWatch>,
) -> Result<Arc<WindowsSubscription>, GoError> {
    const FILE_LIST_DIRECTORY: u32 = 0x1;
    const FILE_SHARE_READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    let sub = |handle| WindowsSubscription {
        mu: Mutex::new(WindowsSubscriptionLocked {
            stopped: false,
            handle,
        }),
        watcher_impl: watcher_impl.self_.clone(),
        dir_watch: w.clone(),
        done_ch: SignalChan::new(),
    };
    let handle = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ_WRITE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED)
        .open(os_path(&w.physical_dir))
        .map_err(|err| {
            let err = errors::new(win_error_text(&err));
            sub(None).error(errors::errorf(
                format!("invalid handle: {}", err.error()),
                vec![err],
            ))
        })?;
    let info = handle
        .metadata()
        .map_err(|_| sub(None).error(ERR_GET_FILE_INFO.clone()))?;
    if info.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(sub(None).error(errors::from_value(syscall::ENOTDIR)));
    }
    Ok(Arc::new(sub(Some(Arc::new(handle)))))
}

// PORT: Go `defer close(s.doneCh)` and, before it, the defer of run that
// closes the handle.
struct DoneGuard<'a>(&'a WindowsSubscription);

impl Drop for DoneGuard<'_> {
    fn drop(&mut self) {
        self.0.mu.lock().unwrap().handle = None;
        self.0.done_ch.close();
    }
}

impl WindowsSubscription {
    /// PORT: Go `&dirWatchError{err: err, dirWatch: s.dirWatch}`.
    fn error(&self, err: GoError) -> GoError {
        DirWatchError {
            err,
            dir_watch: self.dir_watch.clone(),
        }
        .to_go_error()
    }

    // Go: windows.go:200 windowsSubscription.beginRead
    /// PORT: false where Go returns a nil request (stopped). The lock stays
    /// until the read is armed, so that stop cancels it or it does not start.
    fn begin_read(&self, changes: &mut FolderChanges) -> Result<bool, GoError> {
        let l = self.mu.lock().unwrap();
        if l.stopped {
            return Ok(false);
        }
        changes
            .begin(NOTIFY_CHANGE_FILTER, self.dir_watch.recursive)
            .map_err(|_| self.error(ERR_READ_CHANGES.clone()))?;
        Ok(true)
    }

    // Go: windows.go:261 windowsSubscription.run
    /// run is the per-watch goroutine. It loops on ReadDirectoryChangesW
    /// until the watch is stopped or an unrecoverable error occurs.
    ///
    /// We close the directory handle here in a defer (not in stop()) to
    /// guarantee that any in-flight ReadDirectoryChangesW has completed and
    /// GetOverlappedResult has returned before the handle becomes invalid.
    ///
    /// PORT: `armed` gets the result of the first beginRead.
    fn run(&self, armed: Sender<Result<(), GoError>>) {
        let _done = DoneGuard(self);
        let handle = self.mu.lock().unwrap().handle.clone();
        let Some(handle) = handle else {
            return;
        };
        let first = self.new_changes(&handle, DEFAULT_BUF_SIZE);
        let first = first.and_then(|mut changes| {
            let runs = self.begin_read(&mut changes)?;
            Ok(runs.then_some(changes))
        });
        let (changes, first) = match first {
            Ok(changes) => (changes, Ok(())),
            Err(err) => (None, Err(err)),
        };
        let _ = armed.send(first);
        if let Some(changes) = changes
            && let Err(err) = self.read_changes(&handle, changes)
        {
            self.fatal(err);
        }
    }

    fn new_changes(&self, handle: &Arc<File>, size: usize) -> Result<FolderChanges, GoError> {
        FolderChanges::new(handle.clone(), size).map_err(|_| self.error(ERR_READ_CHANGES.clone()))
    }

    // Go: windows.go:261 windowsSubscription.run, its loop
    /// PORT: an error is one that Go gives to fatal.
    fn read_changes(&self, handle: &Arc<File>, mut changes: FolderChanges) -> Result<(), GoError> {
        const ERROR_INVALID_PARAMETER: i32 = 87;
        loop {
            let read = changes.wait();
            if self.mu.lock().unwrap().stopped {
                return Ok(());
            }
            let read = match read {
                Ok(read) => Some(read),
                Err(ERROR_INVALID_PARAMETER) => {
                    changes = self.new_changes(handle, NETWORK_BUF_SIZE)?;
                    None
                }
                Err(code) => {
                    if self.process_error(code)? {
                        return Ok(());
                    }
                    None
                }
            };
            if !self.begin_read(&mut changes)? {
                return Ok(());
            }
            if let Some(read) = read {
                self.process_completion(&read);
            }
        }
    }

    // Go: windows.go:320 windowsSubscription.processCompletion, the errors
    /// PORT: true when the watch ends.
    fn process_error(&self, code: i32) -> Result<bool, GoError> {
        const ERROR_ACCESS_DENIED: i32 = 5;
        const ERROR_OPERATION_ABORTED: i32 = 995;
        const ERROR_NOTIFY_ENUM_DIR: i32 = 1022;
        match code {
            ERROR_OPERATION_ABORTED => Ok(true),
            ERROR_NOTIFY_ENUM_DIR => {
                self.dir_watch.events.set_error(ERR_OVERFLOW.clone());
                self.dir_watch.notify();
                Ok(false)
            }
            // Possibly the watched dir was deleted; check and handle.
            ERROR_ACCESS_DENIED if is_directory(&self.dir_watch.physical_dir) != Some(true) => {
                self.dir_watch.events.remove(&self.dir_watch.dir);
                self.dir_watch.events.set_error(watched_directory_removed());
                self.dir_watch.notify();
                self.stop();
                Ok(true)
            }
            _ => Err(self.error(ERR_UNKNOWN.clone())),
        }
    }

    // Go: windows.go:320 windowsSubscription.processCompletion
    /// processCompletion mirrors the body of `Watch::processEvents` for
    /// the cases that translate cleanly to Go's overlapped wrapper.
    pub fn process_completion(&self, changes: &[FolderChange]) {
        // A successful read of 0 bytes means the buffer was too small
        // to hold all the events
        if changes.is_empty() {
            self.dir_watch.events.set_error(ERR_OVERFLOW.clone());
        }
        for (action, name) in changes {
            self.process_one(*action, &go_string_from_os(name));
        }
        self.dir_watch.notify();
    }

    // Go: windows.go:385 windowsSubscription.processOne
    fn process_one(&self, action: u32, name: &str) {
        const FILE_ACTION_ADDED: u32 = 1;
        const FILE_ACTION_REMOVED: u32 = 2;
        const FILE_ACTION_MODIFIED: u32 = 3;
        const FILE_ACTION_RENAMED_OLD_NAME: u32 = 4;
        const FILE_ACTION_RENAMED_NEW_NAME: u32 = 5;
        let path = format!("{}\\{name}", self.dir_watch.dir);
        let watch_path = format!("{}\\{name}", self.dir_watch.physical_dir);
        match action {
            FILE_ACTION_ADDED | FILE_ACTION_RENAMED_NEW_NAME => {
                // Always emit the event, even if the file is already gone by the
                // time we look it up. The kernel told us it was added, and a
                // subsequent REMOVED needs to find this entry in the eventList so
                // the create+delete pair coalesces away.
                self.dir_watch.events.create(&path);
            }
            FILE_ACTION_MODIFIED => {
                if is_directory(&watch_path) == Some(false) {
                    self.dir_watch.events.update(&path);
                }
            }
            FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME => {
                let seq = self.dir_watch.events.remove_and_get_sequence(&path);
                if self.dir_watch.terminate_callbacks_for_deleted_root(
                    &path,
                    seq,
                    watched_directory_removed(),
                ) {
                    self.dir_watch.notify();
                }
            }
            _ => {}
        }
    }

    // Go: windows.go:418 windowsSubscription.fatal
    /// fatal is invoked when the run goroutine hits an unrecoverable error.
    /// handleWatcherError eventually calls closeWatch which waits on doneCh,
    /// but doneCh isn't closed until run() returns. Calling handleWatcherError
    /// synchronously from inside run() would deadlock. Spawn a goroutine to do
    /// the cleanup so run() can exit and unblock the wait.
    fn fatal(&self, err: GoError) {
        let werr = DirWatchError {
            err,
            dir_watch: self.dir_watch.clone(),
        };
        if let Some(watcher_impl) = self.watcher_impl.upgrade() {
            crate::core::GoThread::new().spawn(move || watcher_impl.handle_watcher_error(werr));
        }
        self.stop();
    }

    // Go: windows.go:424 windowsSubscription.stopLocked, :436 stop
    fn stop(&self) {
        let mut l = self.mu.lock().unwrap();
        if !l.stopped {
            l.stopped = true;
            // Cancel any in-flight IO so the wait returns; the run goroutine
            // closes the handle in its deferred cleanup once the IO has fully
            // finished and GetOverlappedResult has returned.
            if let Some(handle) = &l.handle {
                cancel_reads(handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fswatch::pathcompare::PathComparer;

    // Go: windows_test.go:10 TestWindowsZeroByteCompletionReportsOverflow
    #[test]
    fn test_windows_zero_byte_completion_reports_overflow() {
        let dir = r"C:\watch";
        let comparer = PathComparer::default();
        let sub = WindowsSubscription {
            mu: Mutex::default(),
            watcher_impl: Weak::new(),
            dir_watch: new_dir_watch(dir, dir, new_debounce(), false, comparer),
            done_ch: SignalChan::new(),
        };
        sub.process_completion(&[]);
        let err = sub.dir_watch.events.get_error();
        assert!(err.is_some_and(|err| errors::is(&err, &ERR_OVERFLOW)));
    }

    /// Windows tells the watch of a folder about the deletion before the name
    /// is gone, and the handle of the watch can keep the name.
    #[test]
    fn a_folder_that_is_marked_for_deletion_is_gone() {
        const DELETE: u32 = 0x1_0000;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        let dir = format!("goport-fswatch-gone-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        std::fs::create_dir(&dir).unwrap();
        let open = |access, flags| {
            OpenOptions::new()
                .access_mode(access)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | flags)
                .open(&dir)
                .unwrap()
        };
        let path = dir.to_str().unwrap();
        assert_eq!(is_directory(path), Some(true));
        let watch = open(0, 0);
        drop(open(DELETE, FILE_FLAG_DELETE_ON_CLOSE));
        assert_eq!(is_directory(path), None);
        drop(watch);
    }
}
