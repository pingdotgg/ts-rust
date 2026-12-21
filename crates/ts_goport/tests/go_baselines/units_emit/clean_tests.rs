//! Port of internal/execute/build/clean_test.go (ts#64158, ts#64085): the
//! API clean of the build orchestrator (`Orchestrator::clean_exported`), and
//! a clean that is cancelled.
//!
//! PORT: Go `cleanTestSystem` embeds `*tsctests.TestSys` and sends its
//! `Writer` and `ErrorWriter` to its own `strings.Builder`. Here the test
//! system writes to its own buffer. The clean makes no program, so the tests
//! run in this process, as the graph tests do (execute_tests.rs).

use super::{Subtests, assert_equal};
use crate::support::runner::FileMap;
use crate::support::test_sys::{FsCall, TestSys, new_tsc_system};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use ts_goport::execute::build::command_line::parse_build_command_line;
use ts_goport::execute::build::orchestrator::{Options, Orchestrator, new_orchestrator};
use ts_goport::execute::tsc::compile::{ExitStatus, System, SystemParseConfigHost};
use ts_goport::gostd::context;

/// Go `assert.Assert(t, cond)` inside a subtest.
fn check(cond: bool, what: &str) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(format!("assertion failed: {what}"))
    }
}

/// Go `sys.FS().FileExists(path)`.
fn file_exists(sys: &Rc<TestSys>, path: &str) -> bool {
    System::fs(&**sys).file_exists(path)
}

// Go: execute/build/clean_test.go:18 TestClean
#[test]
fn test_clean() {
    let mut t = Subtests::new("TestClean");
    let ctx = context::background();

    t.run("cleans selected project and references", || {
        let sys = new_clean_test_system();
        let mut orchestrator = new_clean_test_orchestrator(&sys, &["a", "c"]);

        let result = orchestrator.clean_exported(&ctx, "a");
        assert_equal(
            result.result.status,
            ExitStatus::Success,
            "result.Result.Status",
        )?;
        assert_equal(result.statistics.projects, 2, "result.Statistics.Projects")?;
        check(
            !file_exists(&sys, "/project/a/dist/index.js"),
            "!sys.FS().FileExists(\"/project/a/dist/index.js\")",
        )?;
        check(
            !file_exists(&sys, "/project/b/dist/index.js"),
            "!sys.FS().FileExists(\"/project/b/dist/index.js\")",
        )?;
        check(
            file_exists(&sys, "/project/c/dist/index.js"),
            "sys.FS().FileExists(\"/project/c/dist/index.js\")",
        )
    });

    t.run("dry run preserves outputs", || {
        let sys = new_clean_test_system();
        let mut orchestrator = new_clean_test_orchestrator(&sys, &["--dry", "a"]);

        let result = orchestrator.clean_exported(&ctx, "a");
        assert_equal(
            result.result.status,
            ExitStatus::Success,
            "result.Result.Status",
        )?;
        assert_equal(result.statistics.projects, 2, "result.Statistics.Projects")?;
        check(
            !result.files_to_delete.is_empty(),
            "len(result.FilesToDelete) > 0",
        )?;
        check(
            file_exists(&sys, "/project/a/dist/index.js"),
            "sys.FS().FileExists(\"/project/a/dist/index.js\")",
        )?;
        check(
            file_exists(&sys, "/project/b/dist/index.js"),
            "sys.FS().FileExists(\"/project/b/dist/index.js\")",
        )
    });

    t.run("rejects project outside build", || {
        let sys = new_clean_test_system();
        let mut orchestrator = new_clean_test_orchestrator(&sys, &["a"]);

        let result = orchestrator.clean_exported(&ctx, "c");
        assert_equal(
            result.result.status,
            ExitStatus::InvalidProjectOutputsSkipped,
            "result.Result.Status",
        )?;
        check(
            file_exists(&sys, "/project/a/dist/index.js"),
            "sys.FS().FileExists(\"/project/a/dist/index.js\")",
        )?;
        check(
            file_exists(&sys, "/project/b/dist/index.js"),
            "sys.FS().FileExists(\"/project/b/dist/index.js\")",
        )?;
        check(
            file_exists(&sys, "/project/c/dist/index.js"),
            "sys.FS().FileExists(\"/project/c/dist/index.js\")",
        )
    });

    t.run("rejects circular build", || {
        let sys = new_clean_test_system();
        let mut orchestrator = new_clean_test_orchestrator(&sys, &["cycle1"]);

        let result = orchestrator.clean_exported(&ctx, "cycle1");
        assert_equal(
            result.result.status,
            ExitStatus::ProjectReferenceCycleOutputsSkipped,
            "result.Result.Status",
        )?;
        check(!result.errors.is_empty(), "len(result.Errors) > 0")?;
        check(
            file_exists(&sys, "/project/cycle1/dist/index.js"),
            "sys.FS().FileExists(\"/project/cycle1/dist/index.js\")",
        )?;
        check(
            file_exists(&sys, "/project/cycle2/dist/index.js"),
            "sys.FS().FileExists(\"/project/cycle2/dist/index.js\")",
        )
    });

    t.finish();
}

// Go: execute/build/clean_test.go:72 TestCleanCancellation (ts#64085)
#[test]
fn test_clean_cancellation() {
    let mut t = Subtests::new("TestCleanCancellation");
    for entrypoint in ["CLI", "Clean", "CleanReferences"] {
        for phase in ["before clean", "before remove", "after remove"] {
            t.run(&format!("{entrypoint}/{phase}"), || {
                clean_cancellation(entrypoint, phase)
            });
        }
    }
    t.finish();
}

fn clean_cancellation(entrypoint: &str, phase: &str) -> Result<(), String> {
    let sys = new_clean_test_system();
    let (ctx, cancel) = context::with_cancel(&context::background());
    if phase == "before clean" {
        cancel();
    }
    // Go: cancellingCleanFS
    let removals = Arc::new(AtomicUsize::new(0));
    sys.shared().observe({
        let removals = removals.clone();
        let before_remove = phase == "before remove";
        move |call| match call {
            FsCall::FileExists(path) if before_remove && path.contains("/dist/") => cancel(),
            FsCall::Remove(_) => {
                removals.fetch_add(1, Ordering::SeqCst);
                cancel();
            }
            _ => {}
        }
    });
    let mut orchestrator = new_clean_test_orchestrator(
        &sys,
        &["--clean", "--singleThreaded", "--extendedDiagnostics", "a"],
    );

    let result = match entrypoint {
        "CLI" => Box::new(orchestrator).start_exported(&ctx),
        "Clean" => orchestrator.clean_exported(&ctx, "a").result,
        _ => orchestrator.clean_references(&ctx, "a").result,
    };

    assert_equal(result.status, ExitStatus::Cancelled, "result.Status")?;
    assert_equal(
        removals.load(Ordering::SeqCst),
        usize::from(phase == "after remove"),
        "fs.removals",
    )?;
    check(
        !sys.output_text().contains("Total time:"),
        "!strings.Contains(sys.output.String(), \"Total time:\")",
    )?;
    for path in [
        "/project/a/dist/index.js",
        "/project/a/dist/index.d.ts",
        "/project/a/dist/tsconfig.tsbuildinfo",
        "/project/b/dist/tsconfig.tsbuildinfo",
    ] {
        check(
            file_exists(&sys, path),
            &format!("sys.FS().FileExists({path:?})"),
        )?;
    }
    Ok(())
}

// Go: execute/build/clean_test.go:156 newCleanTestSystem
fn new_clean_test_system() -> Rc<TestSys> {
    let files: FileMap = [
        (
            "/project/a/tsconfig.json",
            r#"{
			"compilerOptions": { "composite": true, "noLib": true, "outDir": "dist" },
			"files": ["index.ts"],
			"references": [{ "path": "../b" }]
		}"#,
        ),
        ("/project/a/index.ts", "export const a = 1;"),
        ("/project/a/dist/index.js", "export const a = 1;"),
        ("/project/a/dist/index.d.ts", "export declare const a = 1;"),
        ("/project/a/dist/tsconfig.tsbuildinfo", "{}"),
        (
            "/project/b/tsconfig.json",
            r#"{ "compilerOptions": { "composite": true, "noLib": true, "outDir": "dist" }, "files": ["index.ts"] }"#,
        ),
        ("/project/b/index.ts", "export const b = 1;"),
        ("/project/b/dist/index.js", "export const b = 1;"),
        ("/project/b/dist/index.d.ts", "export declare const b = 1;"),
        ("/project/b/dist/tsconfig.tsbuildinfo", "{}"),
        (
            "/project/c/tsconfig.json",
            r#"{ "compilerOptions": { "composite": true, "noLib": true, "outDir": "dist" }, "files": ["index.ts"] }"#,
        ),
        ("/project/c/index.ts", "export const c = 1;"),
        ("/project/c/dist/index.js", "export const c = 1;"),
        ("/project/c/dist/index.d.ts", "export declare const c = 1;"),
        (
            "/project/cycle1/tsconfig.json",
            r#"{
			"compilerOptions": { "composite": true, "noLib": true, "outDir": "dist" },
			"files": ["index.ts"],
			"references": [{ "path": "../cycle2" }]
		}"#,
        ),
        ("/project/cycle1/index.ts", "export const cycle1 = 1;"),
        ("/project/cycle1/dist/index.js", "export const cycle1 = 1;"),
        (
            "/project/cycle2/tsconfig.json",
            r#"{
			"compilerOptions": { "composite": true, "noLib": true, "outDir": "dist" },
			"files": ["index.ts"],
			"references": [{ "path": "../cycle1" }]
		}"#,
        ),
        ("/project/cycle2/index.ts", "export const cycle2 = 1;"),
        ("/project/cycle2/dist/index.js", "export const cycle2 = 1;"),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_string(), text.into()))
    .collect();
    Rc::new(new_tsc_system(files, true, "/project"))
}

// Go: execute/build/clean_test.go:195 newCleanTestOrchestrator
fn new_clean_test_orchestrator(sys: &Rc<TestSys>, args: &[&str]) -> Orchestrator {
    let mut command_line_args = vec!["--build".to_string()];
    command_line_args.extend(args.iter().map(|arg| arg.to_string()));
    let command = parse_build_command_line(&command_line_args, &SystemParseConfigHost(&**sys));
    new_orchestrator(Options {
        sys: sys.clone() as Rc<dyn System>,
        command: Rc::new(command),
        testing: None,
    })
}
