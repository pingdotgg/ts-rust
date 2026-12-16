//! Calls of Windows that std does not have.

#![allow(unsafe_code)]

use std::ffi::{OsString, c_void};
use std::fs::File;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::{Arc, OnceLock};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CancelIoEx(file: RawHandle, read: *mut Overlapped) -> i32;
    fn CreateEventW(
        security: *const c_void,
        manual_reset: i32,
        set: i32,
        name: *const u16,
    ) -> RawHandle;
    fn FileTimeToLocalFileTime(utc: *const i64, local: *mut i64) -> i32;
    fn GetConsoleMode(console: RawHandle, mode: *mut u32) -> i32;
    fn GetConsoleScreenBufferInfo(console: RawHandle, info: *mut [i16; 11]) -> i32;
    fn GetOverlappedResult(
        file: RawHandle,
        read: *mut Overlapped,
        bytes: *mut u32,
        wait: i32,
    ) -> i32;
    fn OpenProcess(access: u32, inherit: i32, id: u32) -> RawHandle;
    fn ReadDirectoryChangesW(
        folder: RawHandle,
        buffer: *mut u32,
        size: u32,
        subtree: i32,
        filter: u32,
        bytes: *mut u32,
        read: *mut Overlapped,
        done: *const c_void,
    ) -> i32;
    fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    fn SetConsoleMode(console: RawHandle, mode: u32) -> i32;
    fn WaitForSingleObject(object: RawHandle, milliseconds: u32) -> u32;
}

/// The seconds east of UTC of the current time zone now, with daylight saving
/// time. 0 when Windows does not know it.
#[must_use]
pub fn local_offset() -> i64 {
    const TICKS_PER_SECOND: i64 = 10_000_000;
    // The function adds the offset of now to each time, also to this one.
    let utc = 1 << 60;
    let mut local = utc;
    // SAFETY: a `FILETIME` has 64 bits.
    unsafe { FileTimeToLocalFileTime(&raw const utc, &raw mut local) };
    (local - utc) / TICKS_PER_SECOND
}

/// The mode of the console of stdout. `None` when stdout is no console.
fn console_mode() -> Option<u32> {
    let mut mode = 0;
    // SAFETY: a mode has 32 bits.
    let found = unsafe { GetConsoleMode(std::io::stdout().as_raw_handle(), &raw mut mode) };
    (found != 0).then_some(mode)
}

/// Whether stdout is a console. `is_terminal` of std also says yes for the
/// pipe of a Git Bash window.
#[must_use]
pub fn is_console() -> bool {
    console_mode().is_some()
}

/// Makes the console of stdout read escape codes. The console window of
/// Windows shows them as text until a program asks for this.
pub fn enable_escape_codes() {
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 4;
    if let Some(mode) = console_mode() {
        let mode = mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        // SAFETY: a plain call.
        unsafe { SetConsoleMode(std::io::stdout().as_raw_handle(), mode) };
    }
}

/// The columns that the console of stdout shows. 0 when stdout is no console.
#[must_use]
pub fn console_width() -> i32 {
    /// `srWindow.Left` and `srWindow.Right` of `CONSOLE_SCREEN_BUFFER_INFO`.
    const LEFT: usize = 5;
    const RIGHT: usize = 7;
    let mut info = [0; 11];
    // SAFETY: the structure is 11 numbers of 16 bits.
    if unsafe { GetConsoleScreenBufferInfo(std::io::stdout().as_raw_handle(), &raw mut info) } == 0
    {
        return 0;
    }
    i32::from(info[RIGHT]) - i32::from(info[LEFT]) + 1
}

/// Whether the process with this number runs.
#[must_use]
pub fn is_process_alive(id: u32) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 258;
    // SAFETY: a new handle, which `process` closes.
    unsafe {
        let process = OpenProcess(SYNCHRONIZE, 0, id);
        if process.is_null() {
            return false;
        }
        let process = OwnedHandle::from_raw_handle(process);
        WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT
    }
}

/// `OVERLAPPED`: the state of a read that runs.
#[repr(C)]
struct Overlapped {
    /// The status first.
    internal: [usize; 2],
    offset: [u32; 2],
    event: RawHandle,
}

/// Reads the changes in a folder with `ReadDirectoryChangesW`, one read at a
/// time. Between two reads Windows keeps the changes. It cancels a read when
/// the thread that started it ends, so only that thread has this (the
/// pointers make it not `Send`).
pub struct FolderChanges {
    folder: Arc<File>,
    /// Windows sets it when a read ends.
    event: OwnedHandle,
    /// Windows writes to these two while a read runs (`runs`).
    read: *mut Overlapped,
    buffer: *mut [u32],
}

/// What Windows tells about a file: `FILE_ACTION_*` and the name in the folder.
pub type FolderChange = (u32, OsString);

impl FolderChanges {
    /// `folder` is open with `FILE_LIST_DIRECTORY` and `FILE_FLAG_OVERLAPPED`.
    /// `size` is the number of bytes for the changes of one read.
    ///
    /// # Errors
    ///
    /// The code of Windows when it does not make an event.
    pub fn new(folder: Arc<File>, size: usize) -> Result<FolderChanges, i32> {
        // SAFETY: a new handle, which `event` closes.
        let event = unsafe {
            let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if event.is_null() {
                return Err(last_error());
            }
            OwnedHandle::from_raw_handle(event)
        };
        Ok(FolderChanges {
            folder,
            read: Box::into_raw(Box::new(Self::no_read(&event))),
            buffer: Box::into_raw(vec![0; size / 4].into_boxed_slice()),
            event,
        })
    }

    fn no_read(event: &OwnedHandle) -> Overlapped {
        Overlapped {
            internal: [0; 2],
            offset: [0; 2],
            event: event.as_raw_handle(),
        }
    }

    /// Whether Windows still can write to `read` and `buffer`.
    fn runs(&self) -> bool {
        const STATUS_PENDING: usize = 0x103;
        // SAFETY: `read` lives until `drop`. Windows can write to it now.
        unsafe { (&raw const (*self.read).internal[0]).read_volatile() == STATUS_PENDING }
    }

    /// Starts a read of the changes that `filter` (`FILE_NOTIFY_CHANGE_*`)
    /// names, with `subtree` also in the folders below.
    ///
    /// # Errors
    ///
    /// The code of Windows when it does not start the read.
    ///
    /// # Panics
    ///
    /// When a read runs.
    pub fn begin(&mut self, filter: u32, subtree: bool) -> Result<(), i32> {
        assert!(!self.runs(), "one read at a time");
        let size = u32::try_from(self.buffer.len() * 4).unwrap_or(u32::MAX);
        let mut bytes = 0;
        // SAFETY: no read runs, so nothing else uses `read` and `buffer`. Both
        // live until this read ends: only `drop` frees them, when none runs.
        let started = unsafe {
            *self.read = Self::no_read(&self.event);
            ReadDirectoryChangesW(
                self.folder.as_raw_handle(),
                self.buffer.cast(),
                size,
                i32::from(subtree),
                filter,
                &raw mut bytes,
                self.read,
                std::ptr::null(),
            )
        };
        if started == 0 {
            let error = last_error();
            // SAFETY: no read runs. Windows can leave the status of one here.
            unsafe { *self.read = Self::no_read(&self.event) };
            return Err(error);
        }
        Ok(())
    }

    /// Waits for the end of the read that `begin` started, and gives its
    /// changes. No change means that Windows had more changes than the buffer
    /// can hold, and dropped them.
    ///
    /// # Errors
    ///
    /// The code of Windows when the read failed.
    pub fn wait(&mut self) -> Result<Vec<FolderChange>, i32> {
        let mut bytes = 0;
        // SAFETY: `read` lives until `drop`.
        let ended = unsafe {
            GetOverlappedResult(self.folder.as_raw_handle(), self.read, &raw mut bytes, 1)
        };
        if ended == 0 {
            return Err(last_error());
        }
        // SAFETY: the read has ended, so nothing else uses the buffer. Windows
        // filled this many bytes of it.
        let records =
            unsafe { std::slice::from_raw_parts(self.buffer.cast::<u8>(), bytes as usize) };
        Ok(changes_of(records))
    }
}

impl Drop for FolderChanges {
    fn drop(&mut self) {
        if self.runs() {
            cancel_reads(&self.folder);
            let _ = self.wait();
        }
        if !self.runs() {
            // SAFETY: `new` made both with `into_raw`, and no read runs.
            unsafe {
                drop(Box::from_raw(self.read));
                drop(Box::from_raw(self.buffer));
            }
        }
    }
}

/// The records of a buffer (`FILE_NOTIFY_INFORMATION`): the bytes to the next
/// one or 0, the action, the bytes of the name, the name in UTF-16.
fn changes_of(mut records: &[u8]) -> Vec<FolderChange> {
    let mut changes = Vec::new();
    while let Some((head, name)) = records.split_first_chunk::<12>() {
        let numbers = head.as_chunks::<4>().0;
        let [next, action, length] = [0, 1, 2].map(|i| u32::from_le_bytes(numbers[i]));
        let name = name.as_chunks::<2>().0.iter().take(length as usize / 2);
        let name: Vec<u16> = name.map(|&c| u16::from_le_bytes(c)).collect();
        changes.push((action, OsString::from_wide(&name)));
        if next == 0 {
            break;
        }
        records = records.get(next as usize..).unwrap_or_default();
    }
    changes
}

/// Ends the read of this folder that runs, from any thread. Its `wait` then
/// gives the error `ERROR_OPERATION_ABORTED`.
pub fn cancel_reads(folder: &File) {
    // SAFETY: a plain call.
    unsafe { CancelIoEx(folder.as_raw_handle(), std::ptr::null_mut()) };
}

fn last_error() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

type OnEnd = Box<dyn Fn() + Send + Sync>;

static ON_END: OnceLock<OnEnd> = OnceLock::new();

/// Calls `f` each time that the console or the system tells the process to
/// end: for Ctrl+C and Ctrl+Break, and when the window closes or the session
/// ends. After this call no event ends the process. Windows makes a thread for
/// each event, so `f` runs on a thread of its own. Only the first call has an
/// effect.
pub fn on_end(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_END.set(Box::new(f));
    // SAFETY: the function lives as long as the process. As in Go, a failure
    // is no error: then Windows handles the events itself.
    unsafe { SetConsoleCtrlHandler(on_console_event, 1) };
}

/// The answer 1 tells Windows that the event has an effect here, so it does
/// not end the process.
// Go: runtime/os_windows.go:1041 ctrlHandler (go1.27.1)
extern "system" fn on_console_event(event: u32) -> i32 {
    const CTRL_C: u32 = 0;
    const CTRL_BREAK: u32 = 1;
    if let Some(f) = ON_END.get() {
        f();
    }
    if !matches!(event, CTRL_C | CTRL_BREAK) {
        // Windows ends the process when this function returns.
        loop {
            std::thread::park();
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    #[test]
    fn local_offset_is_that_of_the_system() {
        let offset = "[DateTimeOffset]::Now.Offset.TotalSeconds";
        let shell = Command::new("powershell")
            .args(["-NoProfile", "-Command", offset])
            .output()
            .expect("run PowerShell");
        let expected = String::from_utf8_lossy(&shell.stdout);
        assert_eq!(expected.trim(), super::local_offset().to_string());
    }

    #[test]
    fn a_process_is_alive_until_it_ends() {
        assert!(super::is_process_alive(std::process::id()));
        let mut child = Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        child.wait().unwrap();
        // The handle of `child` keeps the number, so no other process has it.
        assert!(!super::is_process_alive(child.id()));
    }

    #[test]
    fn a_buffer_gives_the_action_and_the_name_of_each_change() {
        // `ab` was added. `c` was removed.
        let records = b"\x10\0\0\0\x01\0\0\0\x04\0\0\0a\0b\0\
                        \0\0\0\0\x02\0\0\0\x02\0\0\0c\0";
        let changes = super::changes_of(records);
        assert_eq!(changes, [(1, "ab".into()), (2, "c".into())]);
        assert!(super::changes_of(&[]).is_empty());
    }
}
