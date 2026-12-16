//! Port of the tests of `internal/execute/tsctests/tscbuild_test.go` that
//! cancel a build (37bcb0e907ba): `TestBuildCancellationAcrossReferencesAndRetry`
//! and `TestBuildStatusStopsOnCancellation`.
//!
//! PORT: Go wraps the `vfs.FS` of the test system (`cancellingBuildFS`,
//! `cancellingBuildStatusFS`). Here an observer of the shared file system
//! does the same for each thread of the compile (`SharedFs::observe`). The
//! file system is for the whole process, so each test runs in a child
//! process of its own.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use ts_goport::execute::build::command_line::parse_build_command_line;
use ts_goport::execute::build::orchestrator::{Options, Orchestrator, new_orchestrator};
use ts_goport::execute::tsc::ExitStatus;
use ts_goport::execute::tsc::compile::SystemParseConfigHost;
use ts_goport::gostd::context::{self, CancelFunc};

use crate::support::child::{command_line_in_process, new_in_process_test_sys, tests_in_child};
use crate::support::runner::{TscInput, args, file_map};
use crate::support::test_sys::{FsCall, TestSys, lock, tsc_default_lib_content};

// Go: tscbuild_test.go:32 cancellingBuildFS
/// Counts file system calls and cancels a build at the first read of a path.
pub(super) struct CancellingBuildFs {
    cancel: CancelFunc,
    /// The file whose read cancels the build. Empty: none.
    pub(super) cancel_path: Mutex<String>,
    once: Once,
    cancelled: AtomicBool,
    pub(super) config_reads: AtomicUsize,
    pub(super) post_cancel_directory_reads: AtomicUsize,
}

impl CancellingBuildFs {
    pub(super) fn observe(sys: &TestSys, cancel: CancelFunc, cancel_path: &str) -> Arc<Self> {
        let fs = Arc::new(CancellingBuildFs {
            cancel,
            cancel_path: Mutex::new(cancel_path.to_string()),
            once: Once::new(),
            cancelled: AtomicBool::new(false),
            config_reads: AtomicUsize::new(0),
            post_cancel_directory_reads: AtomicUsize::new(0),
        });
        let observer = fs.clone();
        sys.shared().observe(move |call| observer.on_call(call));
        fs
    }

    fn on_call(&self, call: FsCall) {
        match call {
            FsCall::ReadFile(path) => {
                if path.ends_with("/tsconfig.json") {
                    self.config_reads.fetch_add(1, Ordering::SeqCst);
                }
                if path == *lock(&self.cancel_path) {
                    self.once.call_once(|| {
                        (self.cancel)();
                        self.cancelled.store(true, Ordering::SeqCst);
                    });
                }
            }
            FsCall::DirectoryExists(_) if self.cancelled.load(Ordering::SeqCst) => {
                self.post_cancel_directory_reads
                    .fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

/// Go `build.NewOrchestrator(build.Options{Sys: sys, Command: ..., Testing: sys})`.
pub(super) fn orchestrator_for(sys: &Rc<TestSys>, args: &[String]) -> Orchestrator {
    new_orchestrator(Options {
        sys: sys.clone(),
        command: Rc::new(parse_build_command_line(
            args,
            &SystemParseConfigHost(&**sys),
        )),
        testing: Some(sys.clone()),
    })
}

const PROJECT: &str = "/home/src/workspaces/project";

// Go: tscbuild_test.go:71 TestBuildCancellationAcrossReferencesAndRetry
/// Cancels a build at the read of `cancel_path` (empty: before the build),
/// and then builds again.
fn build_cancellation_across_references_and_retry(
    cancel_path: &str,
    config_reads: usize,
    single_threaded: bool,
) {
    let sys = new_in_process_test_sys(&TscInput {
        files: file_map! {
            "/home/src/workspaces/project/tsconfig.json" => r#"{"files":[],"references":[{"path":"./middle"}]}"#,
            "/home/src/workspaces/project/middle/tsconfig.json" => r#"{"compilerOptions":{"composite":true},"references":[{"path":"../leaf"}]}"#,
            "/home/src/workspaces/project/middle/b.ts" => r#"import { a } from "../leaf/a"; export const b = a;"#,
            "/home/src/workspaces/project/leaf/tsconfig.json" => r#"{"compilerOptions":{"composite":true}}"#,
            "/home/src/workspaces/project/leaf/a.ts" => "export const a = 1;",
        },
        command_line_args: args!["--build", "--extendedDiagnostics"],
        ..Default::default()
    });
    let (ctx, cancel) = context::with_cancel(&context::background());
    let cancel_path = if cancel_path.is_empty() {
        cancel();
        String::new()
    } else {
        format!("{PROJECT}/{cancel_path}")
    };
    let fs = CancellingBuildFs::observe(&sys, cancel, &cancel_path);
    let mut args = args!["--extendedDiagnostics"];
    if single_threaded {
        args.push("--singleThreaded".to_string());
    }
    let mut orchestrator = orchestrator_for(&sys, &args);
    let exists = |file: &str| sys.fs().file_exists(&format!("{PROJECT}/{file}"));

    let result = orchestrator.build(&ctx, "");
    assert_eq!(result.result.status, ExitStatus::Cancelled);
    assert_eq!(result.errors.len(), 0);
    assert_eq!(fs.config_reads.load(Ordering::SeqCst), config_reads);
    if config_reads < 3 {
        assert_eq!(orchestrator.order().len(), 0);
    }
    assert!(!sys.output_text().contains("Total time:"));
    assert!(!exists("leaf/a.js"));
    assert!(!exists("middle/b.js"));

    let result = orchestrator.build(&context::background(), "");
    assert_eq!(result.result.status, ExitStatus::Success);
    assert_eq!(result.errors.len(), 0);
    assert!(exists("leaf/a.js"));
    assert!(exists("middle/b.js"));
}

/// The call whose first use for a source file cancels the build in
/// `build_status_stops_on_cancellation`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Stat,
    Hash,
}

// Go: tscbuild_test.go:168 TestBuildStatusStopsOnCancellation
fn build_status_stops_on_cancellation(phase: Phase) {
    let sys = new_in_process_test_sys(&TscInput {
        files: file_map! {
            "/home/src/workspaces/project/tsconfig.json" => r#"{"compilerOptions":{"composite":true,"noCheck":true,"noLib":true},"files":["a.ts","b.ts","globals.d.ts"]}"#,
            "/home/src/workspaces/project/a.ts" => "export const a = 1;",
            "/home/src/workspaces/project/b.ts" => "export const b = 2;",
            "/home/src/workspaces/project/globals.d.ts" => tsc_default_lib_content(),
        },
        ..Default::default()
    });
    let args = args![
        "--build",
        "--singleThreaded",
        "--verbose",
        "--extendedDiagnostics"
    ];
    let result = command_line_in_process(&context::background(), &sys, &args);
    assert_eq!(result.status, ExitStatus::Success);
    for file in ["a.ts", "b.ts"] {
        let later = sys.now() + Duration::from_secs(60 * 60);
        sys.fs()
            .chtimes(&format!("{PROJECT}/{file}"), None, Some(later))
            .expect("Chtimes");
    }

    // Go: tscbuild_test.go:133 cancellingBuildStatusFS
    let (ctx, cancel) = context::with_cancel(&context::background());
    let [stats, reads, timestamps] = [(); 3].map(|()| Arc::new(AtomicUsize::new(0)));
    let counts = [stats.clone(), reads.clone(), timestamps.clone()];
    sys.shared().observe(move |call| {
        let [stats, reads, timestamps] = &counts;
        let (count, cancels) = match call {
            FsCall::Stat(path) if path.ends_with(".ts") => (stats, phase == Phase::Stat),
            FsCall::ReadFile(path) if path.ends_with(".ts") => (reads, phase == Phase::Hash),
            FsCall::Chtimes(_) => (timestamps, false),
            _ => return,
        };
        count.fetch_add(1, Ordering::SeqCst);
        if cancels {
            cancel();
        }
    });
    sys.clear_output();

    let result = command_line_in_process(&ctx, &sys, &args);

    assert_eq!(result.status, ExitStatus::Cancelled);
    assert_eq!(stats.load(Ordering::SeqCst), 1);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        usize::from(phase == Phase::Hash)
    );
    assert_eq!(timestamps.load(Ordering::SeqCst), 0);
    let output = sys.output_text();
    assert!(!output.contains("Updating output timestamps"), "{output}");
    assert!(!output.contains("Total time:"), "{output}");
}

tests_in_child! {
    build_cancellation_before_the_build => build_cancellation_across_references_and_retry("", 0, false),
    build_cancellation_before_the_build_single_threaded => build_cancellation_across_references_and_retry("", 0, true),
    build_cancellation_at_the_root_config => build_cancellation_across_references_and_retry("tsconfig.json", 1, false),
    build_cancellation_at_the_root_config_single_threaded => build_cancellation_across_references_and_retry("tsconfig.json", 1, true),
    build_cancellation_at_a_referenced_config => build_cancellation_across_references_and_retry("middle/tsconfig.json", 2, false),
    build_cancellation_at_a_referenced_config_single_threaded => build_cancellation_across_references_and_retry("middle/tsconfig.json", 2, true),
    build_cancellation_at_a_source_file => build_cancellation_across_references_and_retry("leaf/a.ts", 3, false),
    build_cancellation_at_a_source_file_single_threaded => build_cancellation_across_references_and_retry("leaf/a.ts", 3, true),
    build_status_stops_on_cancellation_stat => build_status_stops_on_cancellation(Phase::Stat),
    build_status_stops_on_cancellation_hash => build_status_stops_on_cancellation(Phase::Hash),
}
