//! Port-only test of `tsc -b --watch` for a file that is saved while a build
//! runs (microsoft/TypeScript#66130).
//!
//! PORT: Go's `getUpToDateStatus` (build/buildtask.go:387) only compares the
//! times of the inputs with those of the outputs. The outputs of the running
//! build are newer than the saved file, so Go says that the project is up to
//! date, and the change is never built. The port also compares with the start
//! of the cycle that wrote the outputs (`BuildTask::inputs_read_from`).

use std::sync::atomic::{AtomicBool, Ordering};

use ts_goport::fswatch::{Event, EventKind};
use ts_goport::gostd::context;

use crate::support::child::{command_line_in_process, new_in_process_test_sys, tests_in_child};
use crate::support::runner::TscInput;
use crate::support::test_sys::FsCall;

const PROJECT: &str = "/home/src/workspaces/project";
const CONFIG: &str = r#"{"compilerOptions":{"composite":true,"outDir":"out"}}"#;

/// Changes `a.ts`, and saves `text` as `file` when the build for that change
/// writes `a.js`: then it has read all files. The next build finds `error`.
fn saved_during_build(config: &str, file: &'static str, text: &'static str, error: &str) {
    let sys = new_in_process_test_sys(&TscInput {
        files: [
            ("tsconfig.json", config),
            ("a.ts", "export const a = 1;"),
            ("b.ts", "export const b: number = 1;\nfunction unused() {}"),
        ]
        .into_iter()
        .map(|(name, text)| (format!("{PROJECT}/{name}"), text.into()))
        .collect(),
        ..Default::default()
    });
    let args = ["--build", "--watch", "--verbose"].map(String::from);
    let mut w = command_line_in_process(&context::background(), &sys, &args)
        .watcher
        .expect("expected Watcher to be non-nil in watch mode");
    let mut cycle = |name: &str| {
        sys.clear_output();
        sys.mock_watch_backend().send_events(vec![Event {
            kind: EventKind::Update,
            path: format!("{PROJECT}/{name}"),
        }]);
        w.do_cycle(&context::background());
        sys.output_text()
    };

    let is_saved = AtomicBool::new(false);
    let map_fs = sys.map_fs().clone();
    sys.shared().observe(move |call| {
        if matches!(call, FsCall::WriteFile(path) if path.ends_with("/a.js"))
            && !is_saved.swap(true, Ordering::SeqCst)
        {
            map_fs
                .fs()
                .write_file(&format!("{PROJECT}/{file}"), text)
                .expect("save the file");
        }
    });
    sys.write_file_no_error(&format!("{PROJECT}/a.ts"), "export const a = 2;");
    let output = cycle("a.ts");
    assert!(output.contains("Found 0 errors."), "{output}");

    let output = cycle(file);
    assert!(output.contains(error), "{output}");
    assert!(output.contains("Found 1 error."), "{output}");

    // The build has seen it now. Without an error, the project is up to date after that.
    sys.write_file_no_error(&format!("{PROJECT}/b.ts"), "export const b: number = 2;");
    let output = cycle("b.ts");
    assert!(output.contains("Found 0 errors."), "{output}");
    let output = cycle("b.ts");
    assert!(output.contains("is up to date"), "{output}");
}

/// `p2` refers to `p1`, which only passes on what `p0` exports, and the type of
/// that changes. The declarations of `p1` stay the same, so `p2` only gets new
/// output times (microsoft/TypeScript#66133). The new `p0/a.d.ts` starts
/// another cycle, and there `p2` finds that it has not read it.
fn change_through_another_project() {
    let project = |name: &str, reference: &str, text: &str| {
        let config =
            format!(r#"{{"compilerOptions":{{"composite":true}},"references":[{reference}]}}"#);
        [
            (format!("{PROJECT}/{name}/tsconfig.json"), config.into()),
            (format!("{PROJECT}/{name}/a.ts"), text.into()),
        ]
    };
    let sys = new_in_process_test_sys(&TscInput {
        files: [
            project("p0", "", "export const x: number = 1;"),
            project(
                "p1",
                r#"{"path":"../p0"}"#,
                "export { x } from \"../p0/a\";",
            ),
            project(
                "p2",
                r#"{"path":"../p1"}"#,
                "import { x } from \"../p1/a\";\nexport const n: number = x;",
            ),
        ]
        .into_iter()
        .flatten()
        .collect(),
        ..Default::default()
    });
    let args = ["--build", "--watch", "p2"].map(String::from);
    let mut w = command_line_in_process(&context::background(), &sys, &args)
        .watcher
        .expect("expected Watcher to be non-nil in watch mode");
    let mut cycle = |name: &str| {
        sys.clear_output();
        sys.mock_watch_backend().send_events(vec![Event {
            kind: EventKind::Update,
            path: format!("{PROJECT}/{name}"),
        }]);
        w.do_cycle(&context::background());
        sys.output_text()
    };
    sys.write_file_no_error(
        &format!("{PROJECT}/p0/a.ts"),
        "export const x: string = \"\";",
    );
    let output = cycle("p0/a.ts");
    assert!(output.contains("Found 0 errors."), "{output}");
    let output = cycle("p0/a.d.ts");
    assert!(output.contains("TS2322"), "{output}");
}

tests_in_child! {
    declarations_change_through_another_project => change_through_another_project(),
    source_saved_during_build => saved_during_build(
        CONFIG,
        "b.ts",
        "export const b: number = \"wrong\";",
        "TS2322",
    ),
    config_saved_during_build => saved_during_build(
        CONFIG,
        "tsconfig.json",
        r#"{"compilerOptions":{"composite":true,"outDir":"out","noUnusedLocals":true}}"#,
        "TS6133",
    ),
    source_saved_during_build_not_incremental => saved_during_build(
        r#"{"compilerOptions":{"outDir":"out"}}"#,
        "b.ts",
        "export const b: number = \"wrong\";",
        "TS2322",
    ),
}
