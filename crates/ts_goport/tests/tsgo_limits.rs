//! tsgo under a memory limit (`ulimit -v`, `ulimit -d`). Its object heap and
//! its allocator each have a range of addresses (`goport_cell`: `sys.rs`), but
//! they take only what the run needs, so a limit that is far smaller than
//! the ranges changes nothing. And tsgo with a limit of open files.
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

/// tsgo waits for its signals on a pipe. Where no file is left for the pipe,
/// it runs without: Go needs no file for its signals. The loader of the
/// system opens the libraries of tsgo, so tsgo starts from some limit on.
#[test]
fn a_run_needs_no_file_for_its_signals() {
    let version = |limit: u32| {
        Command::new("sh")
            .args(["-c", "ulimit -n \"$1\" && exec \"$0\" --version"])
            .arg(env!("CARGO_BIN_EXE_tsgo"))
            .arg(limit.to_string())
            .env("GOPORT_LAUNCH", "0")
            .output()
            .unwrap()
    };
    let is_started = |run: &Output| {
        !String::from_utf8_lossy(&run.stderr).contains("error while loading shared libraries")
    };
    let first = (3..=32).map(version).find(is_started).unwrap();
    let text = String::from_utf8_lossy(&first.stdout);
    assert!(first.status.success(), "{first:?}");
    assert!(text.starts_with("Version "), "{first:?}");
}

/// Each thread has a stack of 1/64 of the limit, so the limit also counts the
/// threads. `tsc -b` works on 4 projects at the same time, and each of them
/// had its own threads for the emit: with 16 cores, no limit was enough.
#[test]
fn a_build_of_some_projects_runs_under_a_memory_limit() {
    let dir = std::env::temp_dir().join(format!("tsgo_limits_build-{}", std::process::id()));
    let projects: Vec<_> = (0..8).map(|i| format!("p{i}")).collect();
    for project in &projects {
        let project = dir.join(project);
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("tsconfig.json"),
            r#"{"compilerOptions":{"composite":true}}"#,
        )
        .unwrap();
        for i in 0..32 {
            std::fs::write(
                project.join(format!("a{i}.ts")),
                format!("export const a = {i};\n"),
            )
            .unwrap();
        }
    }
    let build = Command::new("sh")
        .args([
            "-c",
            "ulimit -v 2097152; exec \"$0\" -b \"$@\"",
            env!("CARGO_BIN_EXE_tsgo"),
        ])
        .args(&projects)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        build.status.success() && build.stderr.is_empty(),
        "{build:?}"
    );
    for project in &projects {
        assert!(dir.join(project).join("a31.d.ts").exists(), "{project}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
