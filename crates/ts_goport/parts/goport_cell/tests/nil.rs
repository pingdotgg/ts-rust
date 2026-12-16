//! A write through a nil handle ends the process.
#![cfg(target_pointer_width = "64")]

use goport_cell::heap::{Bump, NIL, raw};

#[test]
fn a_write_through_nil_ends_the_process() {
    const CHILD: &str = "GOPORT_TEST_WRITE_NIL";
    if std::env::var_os(CHILD).is_some() {
        let _ = goport_cell::alloc::start();
        let object = Bump::new().alloc_bytes(16);
        raw::store32(object, 12, 1);
        assert_eq!(raw::load32(NIL, 12), 0);
        raw::store32(NIL, 12, 1);
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().expect("the test"))
        .args(["--exact", "a_write_through_nil_ends_the_process"])
        .arg("--nocapture")
        .env(CHILD, "1")
        .output()
        .expect("run the test again");
    let stderr = String::from_utf8_lossy(&child.stderr);
    // Debug builds test each write (`raw`).
    let (code, text) = if cfg!(debug_assertions) {
        (101, "write to a nil object")
    } else {
        (
            2,
            "panic: runtime error: invalid memory address or nil pointer dereference\n\
             [signal SIGSEGV: segmentation violation code=0x1 addr=0xc pc=0x0]\n",
        )
    };
    assert_eq!(child.status.code(), Some(code), "{stderr}");
    assert!(stderr.contains(text), "{stderr}");
}
