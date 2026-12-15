//! tsgo under a memory limit (`ulimit -v`, `ulimit -d`). Its object heap and
//! its allocator each have a range of addresses (`goport_cell`: `sys.rs`), but
//! they take only what the run needs, so a limit that is far smaller than
//! the ranges changes nothing.
#![cfg(target_os = "linux")]

use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Output};

#[test]
fn a_check_runs_under_a_memory_limit() {
    let dir = std::env::temp_dir().join(format!("tsgo_limits-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.ts"), "export const a: string = 1;\n").unwrap();
    // `kib` is a limit for `ulimit`, or nothing.
    let check = |option: &str, kib: &str| -> Output {
        Command::new("sh")
            .arg("-c")
            .arg(format!(
                "ulimit {option} {kib}; exec \"$0\" --noEmit --pretty false a.ts"
            ))
            .arg(env!("CARGO_BIN_EXE_tsgo"))
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let free = check("-c", "0");
    let text = String::from_utf8_lossy(&free.stdout);
    assert!(text.starts_with("a.ts(1,14): error TS2322"), "{free:?}");
    for option in ["-v", "-d"] {
        let limited = check(option, "1048576");
        assert_eq!(limited, free, "ulimit {option}");
    }
    // Too small for the first part of the object heap.
    let small = check("-c 0; ulimit -d", "40960");
    assert_eq!(
        small.status.signal(),
        Some(rustix::process::Signal::ABORT.as_raw())
    );
    assert_eq!(
        String::from_utf8_lossy(&small.stderr),
        "error: out of memory: the limit is 40 MiB (ulimit -d)\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
