//! Reads of files by many threads at the same time.

pub use os::{own_table, read};

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod os {
    use std::cell::RefCell;
    use std::ffi::{CString, c_int};
    use std::fs::File;
    use std::io::{Error, ErrorKind, Read, Result};
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// Gives this thread a table of open files of its own. Only for a thread
    /// that shares no open file with others after this.
    // PERF: all threads of a process share one table, and each `open` and
    // `close` locks it. 16 threads that read the 3,000 files of TypeORM waited
    // 50 ms. Where the call is not allowed (Docker), they wait as before.
    pub fn own_table() {
        // SAFETY: a system call on a number. The files of the process that are
        // open now are open in the new table, too.
        unsafe { libc::unshare(libc::CLONE_FILES) };
    }

    /// `std::fs::read`.
    // PERF: with musl, that makes two more system calls for each file: `fcntl`
    // after `open`, and `fstat` for the size.
    pub fn read(path: &Path) -> Result<Vec<u8>> {
        thread_local!(static START: RefCell<Vec<u8>> = RefCell::new(vec![0; 64 << 10]));
        let path = CString::new(path.as_os_str().as_bytes())?;
        let flags = libc::O_RDONLY | libc::O_CLOEXEC;
        // SAFETY: `path` ends with a zero byte.
        let file = unsafe { libc::syscall(libc::SYS_openat, libc::AT_FDCWD, path.as_ptr(), flags) };
        let Some(file) = c_int::try_from(file).ok().filter(|&file| file >= 0) else {
            return Err(Error::last_os_error());
        };
        // SAFETY: a new open file that nothing else has.
        let mut file = unsafe { File::from_raw_fd(file) };
        START.with_borrow_mut(|start| {
            let mut len = 0;
            while len < start.len() {
                match file.read(&mut start[len..]) {
                    Ok(0) => return Ok(start[..len].to_vec()),
                    Ok(count) => len += count,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            let mut bytes = start.clone();
            file.read_to_end(&mut bytes)?;
            Ok(bytes)
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    pub fn own_table() {}

    pub fn read(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
}
