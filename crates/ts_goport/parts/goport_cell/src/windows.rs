//! Calls of Windows that std does not have.

#![allow(unsafe_code)]

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::{Mutex, PoisonError};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToLocalFileTime(utc: *const i64, local: *mut i64) -> i32;
    fn GetConsoleMode(console: RawHandle, mode: *mut u32) -> i32;
    fn GetConsoleScreenBufferInfo(console: RawHandle, info: *mut [i16; 11]) -> i32;
    fn OpenProcess(access: u32, inherit: i32, id: u32) -> RawHandle;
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

type OnSignal = Box<dyn FnOnce(i32) + Send>;

static ON_SIGNAL: Mutex<Option<OnSignal>> = Mutex::new(None);

/// Calls `f` when the console or the system tells the process to end the first
/// time: with SIGINT for Ctrl+C and Ctrl+Break, with SIGTERM when the window
/// closes or the session ends. After this call no event ends the process.
/// Windows makes a thread for each event, so `f` runs on a thread of its own.
pub fn on_signal(f: impl FnOnce(i32) + Send + 'static) {
    *ON_SIGNAL.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(f));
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
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    let ends = !matches!(event, CTRL_C | CTRL_BREAK);
    let f = ON_SIGNAL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(f) = f {
        f(if ends { SIGTERM } else { SIGINT });
    }
    if ends {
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
}
