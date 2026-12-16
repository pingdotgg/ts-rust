//! Calls of Windows that std does not have.

#![allow(unsafe_code)]

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToLocalFileTime(utc: *const i64, local: *mut i64) -> i32;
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
}
