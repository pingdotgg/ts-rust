//! Port of internal/execute/tsctests/watch_shallow_test.go (ts#64366):
//! `tsc --watch` and `tsc -b --watch` on a project close to the file system
//! root.
//!
//! The tests of the changes that a watch ignores or must see (the
//! `test_watch_wildcard_*` tests and their neighbors) are of 37bcb0e907ba.
//!
//! PORT: the compiler runs in this process with the OS override for the
//! test system, which is for the whole process. So each test runs in a
//! child process of its own (`run_test_in_child`), as in watcher_race.rs.

use std::rc::Rc;
use std::time::SystemTime;

use ts_goport::execute;
use ts_goport::execute::tsc::{ExitStatus, Watcher};
use ts_goport::fswatch::{Event, EventKind};
use ts_goport::gostd::context;

use crate::support::child::{
    command_line_in_process, in_process_test_sys, new_in_process_test_sys, run_command_in_child,
    run_test_in_child, tests_in_child,
};
use crate::support::runner::{self, FileMap, TscInput};
use crate::support::test_sys::{TestSys, new_test_sys};

/// Go `FileMap{...}` literal.
fn file_map<const N: usize>(entries: [(&str, String); N]) -> FileMap {
    entries
        .into_iter()
        .map(|(path, text)| (path.to_string(), text.into()))
        .collect()
}

// Go: watch_shallow_test.go:477 shallowProjectFiles
/// shallowProjectFiles is a project close to the filesystem root (a common Docker WORKDIR) that imports a file from a
/// sibling directory which is not part of "include", plus a bare import whose failed lookups walk up to /node_modules.
fn shallow_project_files(compiler_options: &str) -> FileMap {
    file_map([
        (
            "/app/tsconfig.json",
            format!(
                r#"{{"compilerOptions":{{{compiler_options}"rootDir":"..","outDir":"out","noLib":true}},"include":["*.ts"]}}"#
            ),
        ),
        (
            "/app/index.ts",
            "import { s } from \"../shared/s\";\n// @ts-ignore\nimport \"missing-package\";\nexport const x = s;"
                .to_string(),
        ),
        ("/shared/s.ts", "export const s = 1;".to_string()),
    ])
}

// Go: watch_shallow_test.go:489 isWatched
/// isWatched reports whether dir has an open watch. The mock keeps closed watches in Dirs, so a nil check is not enough.
fn is_watched(sys: &TestSys, dir: &str) -> bool {
    sys.mock_watch_backend()
        .dirs
        .lock()
        .unwrap()
        .get(dir)
        .is_some_and(|w| !w.is_closed())
}

// Go: watch_shallow_test.go:494 assertShallowProjectWatches
fn assert_shallow_project_watches(sys: &TestSys) {
    assert!(
        is_watched(sys, "/app"),
        "the tsconfig directory /app must be watched"
    );
    assert!(
        is_watched(sys, "/shared"),
        "the directory of the imported program file /shared/s.ts must be watched"
    );
    // Failed lookups of "missing-package" reach /node_modules. They must not turn into a watch on /.
    assert!(!is_watched(sys, "/"), "/ must never be watched");
}

/// Go `sys.mockWatchBackend.SendEvents([]fswatch.Event{{Kind: kind, Path: path}})`.
fn send_event(sys: &TestSys, kind: EventKind, path: &str) {
    sys.mock_watch_backend().send_events(vec![Event {
        kind,
        path: path.to_string(),
    }]);
}

// Go: watch_shallow_test.go:502 editShallowProjectFiles
fn edit_shallow_project_files(sys: &TestSys, w: &mut dyn Watcher) {
    let fs = sys.fs_from_file_map();

    sys.write_file_no_error("/shared/s.ts", "export const s = 2;");
    send_event(sys, EventKind::Update, "/shared/s.ts");
    w.do_cycle(&context::background());
    let (out, _) = fs.read_file("/app/out/shared/s.js");
    assert!(
        out.contains("s = 2"),
        "editing /shared/s.ts must rebuild, got:\n{out}"
    );

    sys.write_file_no_error(
        "/app/index.ts",
        "import { s } from \"../shared/s\"; export const y = s;",
    );
    send_event(sys, EventKind::Update, "/app/index.ts");
    w.do_cycle(&context::background());
    let (out, _) = fs.read_file("/app/out/app/index.js");
    assert!(
        out.contains("y = "),
        "editing /app/index.ts must rebuild, got:\n{out}"
    );
}

/// Go `newTestSys(&tscInput{files: files, cwd: "/app"}, false)`.
fn new_shallow_test_sys(files: FileMap) -> Rc<TestSys> {
    new_in_process_test_sys(&TscInput {
        files,
        cwd: "/app".to_string(),
        ..Default::default()
    })
}

fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

// Go: watch_shallow_test.go:521 TestWatchShallowProjectWithImportedFile
/// TestWatchShallowProjectWithImportedFile verifies that tsc --watch rebuilds a project that lives close to the
/// filesystem root, both for its own files and for a file it imports from outside "include".
#[test]
fn test_watch_shallow_project_with_imported_file() {
    run_test_in_child(
        "tsctests::watch_shallow::test_watch_shallow_project_with_imported_file",
        || {
            let sys = new_shallow_test_sys(shallow_project_files(""));
            let result = command_line_in_process(&context::background(), &sys, &args(&["--watch"]));
            let mut w = result.watcher.expect("result.Watcher != nil");

            assert_shallow_project_watches(&sys);
            edit_shallow_project_files(&sys, &mut *w);
        },
    );
}

// Go: watch_shallow_test.go:533 TestBuildWatchShallowProjectWithImportedFile
/// TestBuildWatchShallowProjectWithImportedFile is the tsc -b --watch variant of
/// TestWatchShallowProjectWithImportedFile.
#[test]
fn test_build_watch_shallow_project_with_imported_file() {
    run_test_in_child(
        "tsctests::watch_shallow::test_build_watch_shallow_project_with_imported_file",
        || {
            let sys = new_shallow_test_sys(shallow_project_files(r#""composite":true,"#));
            let (ctx, cancel) = context::with_cancel(&context::background());
            let result = command_line_in_process(&ctx, &sys, &args(&["--build", "--watch"]));
            let mut w = result.watcher.expect("result.Watcher != nil");

            assert_shallow_project_watches(&sys);
            edit_shallow_project_files(&sys, &mut *w);
            cancel();
        },
    );
}

// Go: watch_shallow_test.go:546 shallowRootFileProjectFiles
/// shallowRootFileProjectFiles is a project in /app whose "files" list a root file in the sibling directory /shared.
fn shallow_root_file_project_files(compiler_options: &str) -> FileMap {
    file_map([
        (
            "/app/tsconfig.json",
            format!(
                r#"{{"compilerOptions":{{{compiler_options}"rootDir":"..","outDir":"out","noLib":true}},"files":["index.ts","../shared/root.ts"]}}"#
            ),
        ),
        ("/app/index.ts", "export const x = 1;".to_string()),
        ("/shared/root.ts", "export const r = 1;".to_string()),
    ])
}

// Go: watch_shallow_test.go:556 deleteAndRecreateShallowRootFile
/// deleteAndRecreateShallowRootFile deletes /shared/root.ts and writes it back. While the file is missing it is not
/// part of the program, but it is still a root file, so /shared must stay watched for the rebuild on recreation.
fn delete_and_recreate_shallow_root_file(sys: &TestSys, w: &mut dyn Watcher) {
    let fs = sys.fs_from_file_map();
    assert!(
        is_watched(sys, "/shared"),
        "the directory of the root file /shared/root.ts must be watched"
    );

    sys.remove_no_error("/shared/root.ts");
    send_event(sys, EventKind::Delete, "/shared/root.ts");
    w.do_cycle(&context::background());
    assert!(
        is_watched(sys, "/shared"),
        "/shared must stay watched while the root file /shared/root.ts is missing"
    );
    assert!(!is_watched(sys, "/"), "/ must never be watched");

    sys.write_file_no_error("/shared/root.ts", "export const r = 2;");
    send_event(sys, EventKind::Update, "/shared/root.ts");
    w.do_cycle(&context::background());
    let (out, _) = fs.read_file("/app/out/shared/root.js");
    assert!(
        out.contains("r = 2"),
        "recreating /shared/root.ts must rebuild, got:\n{out}"
    );
}

// Go: watch_shallow_test.go:576 TestWatchShallowProjectRecreatedRootFile
/// TestWatchShallowProjectRecreatedRootFile verifies that tsc --watch rebuilds when a root file near the filesystem
/// root is deleted and created again.
#[test]
fn test_watch_shallow_project_recreated_root_file() {
    run_test_in_child(
        "tsctests::watch_shallow::test_watch_shallow_project_recreated_root_file",
        || {
            let sys = new_shallow_test_sys(shallow_root_file_project_files(""));
            let result = command_line_in_process(&context::background(), &sys, &args(&["--watch"]));
            let mut w = result.watcher.expect("result.Watcher != nil");

            delete_and_recreate_shallow_root_file(&sys, &mut *w);
        },
    );
}

// Go: watch_shallow_test.go:587 TestBuildWatchShallowProjectRecreatedRootFile
/// TestBuildWatchShallowProjectRecreatedRootFile is the tsc -b --watch variant of
/// TestWatchShallowProjectRecreatedRootFile.
#[test]
fn test_build_watch_shallow_project_recreated_root_file() {
    run_test_in_child(
        "tsctests::watch_shallow::test_build_watch_shallow_project_recreated_root_file",
        || {
            let sys = new_shallow_test_sys(shallow_root_file_project_files(r#""composite":true,"#));
            let (ctx, cancel) = context::with_cancel(&context::background());
            let result = command_line_in_process(&ctx, &sys, &args(&["--build", "--watch"]));
            let mut w = result.watcher.expect("result.Watcher != nil");

            delete_and_recreate_shallow_root_file(&sys, &mut *w);
            cancel();
        },
    );
}

/// A `tsc --watch` of the project `/app` in this process, and its test
/// system.
struct Watch {
    sys: Rc<TestSys>,
    watcher: Box<dyn Watcher>,
}

const UPDATE: EventKind = EventKind::Update;
const DELETE: EventKind = EventKind::Delete;

/// Go `sys.FS().Stat(path).ModTime()`.
fn mod_time(sys: &TestSys, path: &str) -> Option<SystemTime> {
    sys.fs().stat(path).expect("the file").mod_time
}

/// Runs `tsc` with these files in a process of its own and checks its
/// status. A plain `tsc` installs one program for its process, and a watch
/// cannot start in such a process.
fn prebuild(files: FileMap, status: ExitStatus) -> TestSys {
    let sys = new_test_sys(
        &TscInput {
            files,
            cwd: "/app".to_string(),
            ..Default::default()
        },
        false,
    );
    let result = run_command_in_child(&sys, &[]).unwrap_or_else(|err| panic!("tsc: {err}"));
    assert_eq!(result.status, status, "{}", sys.output_text());
    sys
}

impl Watch {
    /// Go `execute.CommandLine(t.Context(), sys, []string{"--watch"}, sys)`.
    fn start(sys: Rc<TestSys>) -> Watch {
        let result = command_line_in_process(&context::background(), &sys, &args(&["--watch"]));
        let watcher = result.watcher.expect("result.Watcher != nil");
        Watch { sys, watcher }
    }

    fn of_files(files: FileMap) -> Watch {
        Watch::start(new_shallow_test_sys(files))
    }

    /// Go `result.Watcher.(*execute.Watcher)`.
    fn watcher(&self) -> &execute::watcher::Watcher {
        self.watcher
            .as_any()
            .downcast_ref()
            .expect("the watcher is an *execute.Watcher")
    }

    fn full_builds(&self) -> i32 {
        self.watcher().full_builds()
    }

    fn fast_path_builds(&self) -> i32 {
        self.watcher().fast_path_builds()
    }

    fn builds(&self) -> i32 {
        self.full_builds() + self.fast_path_builds()
    }

    fn write(&self, path: &str, text: &str) {
        self.sys.write_file_no_error(path, text);
    }

    fn remove(&self, path: &str) {
        self.sys.remove_no_error(path);
    }

    fn read(&self, path: &str) -> String {
        self.sys.read_file_no_error(path)
    }

    fn exists(&self, path: &str) -> bool {
        self.sys.fs_from_file_map().file_exists(path)
    }

    fn mod_time(&self, path: &str) -> Option<SystemTime> {
        mod_time(&self.sys, path)
    }

    fn output(&self) -> String {
        self.sys.get_output(false)
    }

    /// Go `sys.mockWatchBackend.SendEvents(events)` and `w.DoCycle(ctx)`.
    fn cycle(&mut self, events: &[(EventKind, &str)]) {
        self.sys.mock_watch_backend().send_events(
            events
                .iter()
                .map(|(kind, path)| Event {
                    kind: *kind,
                    path: (*path).to_string(),
                })
                .collect(),
        );
        self.watcher.do_cycle(&context::background());
    }

    /// A cycle with these events makes no program and prints no status.
    fn check_ignored(&mut self, events: &[(EventKind, &str)]) {
        let builds = self.builds();
        self.sys.clear_output();
        self.cycle(events);
        assert_eq!(self.builds(), builds, "unexpected rebuild for {events:?}");
        assert!(
            !self.output().contains("File change detected"),
            "unexpected compilation for {events:?}"
        );
    }
}

// Go: watch_shallow_test.go:15 TestWatchWildcardFiltersFiles
fn watch_wildcard_filters_files(allow_js: bool) {
    let mut w = Watch::of_files(file_map([
        (
            "/app/tsconfig.json",
            format!(
                r#"{{"compilerOptions":{{"allowJs":{allow_js},"declaration":true,"sourceMap":true,"outDir":"out","noLib":true}},"include":["**/*"]}}"#
            ),
        ),
        ("/app/index.ts", "export const x = 1;".to_string()),
    ]));
    for name in ["index.js", "index.d.ts", "index.js.map"] {
        assert!(w.exists(&format!("/app/out/{name}")), "{name}");
    }
    for path in [
        "/app/build.log",
        "/app/out/index.js",
        "/app/out/index.d.ts",
        "/app/out/index.js.map",
    ] {
        w.write(path, "unrelated");
        w.check_ignored(&[(UPDATE, path)]);
        w.remove(path);
        w.check_ignored(&[(DELETE, path)]);
    }
    if !allow_js {
        w.write("/app/unrelated.js", "const unrelated = 1;");
        w.check_ignored(&[(UPDATE, "/app/unrelated.js")]);
    }

    let path = if allow_js {
        "/app/new.js"
    } else {
        "/app/new.ts"
    };
    w.write(path, "export const added = 2;");
    w.cycle(&[(UPDATE, path)]);
    assert!(w.read("/app/out/new.js").contains("added = 2"));

    w.write("/app/index.ts", "export const x = 3;");
    w.cycle(&[(UPDATE, "/app/index.ts")]);
    assert!(w.read("/app/out/index.js").contains("x = 3"));
}

// Go: watch_shallow_test.go:74 TestWatchWildcardDirectoryEvents
fn watch_wildcard_directory_events() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{"compilerOptions":{"outDir":"out","noLib":true,"listFiles":true},"include":["**/*"]}"#,
        "/app/index.ts" => "export const x = 1;",
    });

    // Deliver only the directory event, as when a populated directory is moved into the project.
    w.write("/app/generated.log/added.ts", "export const added = 2;");
    w.cycle(&[(UPDATE, "/app/generated.log")]);
    assert!(
        w.read("/app/out/generated.log/added.js")
            .contains("added = 2")
    );
    assert!(w.output().contains("/app/generated.log/added.ts"));

    w.remove("/app/generated.log/added.ts");
    w.remove("/app/generated.log");
    let builds = w.full_builds();
    w.sys.clear_output();
    w.cycle(&[(DELETE, "/app/generated.log")]);
    assert_eq!(w.full_builds(), builds + 1);
    assert!(
        !w.output().contains("/app/generated.log/added.ts"),
        "the removed directory's source must no longer belong to the program"
    );
}

// Go: watch_shallow_test.go:104 TestWatchWildcardFiltersSameDirectoryOutputs
fn watch_wildcard_filters_same_directory_outputs() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{"compilerOptions":{"allowJs":true,"declaration":true},"include":["**/*"]}"#,
        "/app/index.ts" => "export const value = 1;",
    });
    for path in ["/app/index.js", "/app/index.d.ts"] {
        assert!(w.exists(path), "{path}");
        w.check_ignored(&[(UPDATE, path)]);
        w.remove(path);
        w.check_ignored(&[(DELETE, path)]);
    }
}

// Go: watch_shallow_test.go:135 TestWatchWildcardUnwrittenDeclarationIsInput
fn watch_wildcard_unwritten_declaration_is_input() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{
				"compilerOptions":{"declaration":true,"declarationDir":"types","rootDir":"src","noEmitOnError":true,"listFiles":true},
				"include":["src","types"],"exclude":[]
			}"#,
        "/app/src/a.ts" => r#"export const value: number = "error";"#,
        "/app/types/keep.txt" => "",
    });
    assert!(w.output().contains("TS2322"));
    assert!(!w.exists("/app/types/a.d.ts"));

    w.write(
        "/app/types/a.d.ts",
        "declare const suppliedExternally: true;",
    );
    w.sys.clear_output();
    let builds = w.full_builds();
    w.cycle(&[(UPDATE, "/app/types/a.d.ts")]);
    assert_eq!(
        w.full_builds(),
        builds + 1,
        "an unwritten potential output must be accepted as a new input"
    );
    assert!(w.output().contains("/app/types/a.d.ts"));
}

// Go: watch_shallow_test.go:162 TestWatchWildcardTracksFirstFastPathOutputs
fn watch_wildcard_tracks_first_fast_path_outputs() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{"compilerOptions":{"allowJs":true,"declaration":true,"noEmitOnError":true},"include":["**/*"]}"#,
        "/app/index.ts" => r#"export const value: number = "error";"#,
    });
    assert!(w.output().contains("TS2322"));
    assert!(!w.exists("/app/index.js"));
    assert!(!w.exists("/app/index.d.ts"));

    w.write("/app/index.ts", "export const value: number = 2;");
    w.cycle(&[(UPDATE, "/app/index.ts")]);
    assert_eq!(w.fast_path_builds(), 1);
    assert!(w.read("/app/index.js").contains("value = 2"));
    assert!(w.read("/app/index.d.ts").contains("value: number"));
    for path in ["/app/index.js", "/app/index.d.ts"] {
        w.check_ignored(&[(UPDATE, path)]);
    }
}

// Go: watch_shallow_test.go:193 TestWatchWildcardRetiresRemovedSourceOutputs
fn watch_wildcard_retires_removed_source_outputs() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{"compilerOptions":{"composite":true,"emitDeclarationOnly":true,"listFiles":true},"include":["**/*"]}"#,
        "/app/a.ts" => "export const a = 1;",
        "/app/b.ts" => "export const b = 2;",
    });
    assert!(w.exists("/app/a.d.ts"));
    let b_mod_time = w.mod_time("/app/b.d.ts");

    w.remove("/app/a.ts");
    w.remove("/app/a.d.ts");
    w.sys.clear_output();
    w.cycle(&[(DELETE, "/app/a.ts"), (DELETE, "/app/a.d.ts")]);
    assert!(!w.output().contains("/app/a.ts"));
    assert_eq!(
        w.mod_time("/app/b.d.ts"),
        b_mod_time,
        "unchanged declarations must not be rewritten"
    );

    // A skipped but still active output must remain ignored.
    w.check_ignored(&[(UPDATE, "/app/b.d.ts")]);

    w.write("/app/a.d.ts", "declare const suppliedExternally: true;");
    w.sys.clear_output();
    let builds = w.full_builds();
    w.cycle(&[(UPDATE, "/app/a.d.ts")]);
    assert_eq!(
        w.full_builds(),
        builds + 1,
        "an old output must become discoverable after its source is removed"
    );
    assert!(w.output().contains("/app/a.d.ts"));
}

// Go: watch_shallow_test.go:235 TestWatchWildcardRetiresReconfiguredOutputs
fn watch_wildcard_retires_reconfigured_outputs(options: &str) {
    let config = |options: &str| {
        format!(
            r#"{{"compilerOptions":{{"declaration":true,"emitDeclarationOnly":true,"rootDir":"src","listFiles":true,{options}}},"include":["src","types"],"exclude":[]}}"#
        )
    };
    let mut w = Watch::of_files(file_map([
        ("/app/tsconfig.json", config(r#""declarationDir":"types""#)),
        ("/app/src/a.ts", "export const a = 1;".to_string()),
    ]));
    assert!(w.exists("/app/types/a.d.ts"));

    w.remove("/app/types/a.d.ts");
    w.write("/app/tsconfig.json", &config(options));
    w.cycle(&[(UPDATE, "/app/tsconfig.json")]);

    w.write(
        "/app/types/a.d.ts",
        "declare const suppliedExternally: true;",
    );
    w.sys.clear_output();
    let builds = w.full_builds();
    w.cycle(&[(UPDATE, "/app/types/a.d.ts")]);
    assert_eq!(
        w.full_builds(),
        builds + 1,
        "a retired output must become discoverable after reconfiguration"
    );
    assert!(w.output().contains("/app/types/a.d.ts"));
}

// Go: watch_shallow_test.go:276 TestWatchReplacedDirectoryMixedUpdate
fn watch_replaced_directory_mixed_update() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{"compilerOptions":{"outDir":"out"},"include":["**/*"]}"#,
        "/app/main.ts" => r#"import { value } from "./lib/value"; export const main = value;"#,
        "/app/lib/value.ts" => "export const value = 1;",
    });
    let mod_time = w.mod_time("/app/lib/value.ts");
    w.remove("/app/lib/value.ts");
    w.remove("/app/lib");
    w.write("/app/lib/value.ts", "export const value = 2;");
    w.sys
        .fs()
        .chtimes("/app/lib/value.ts", mod_time, mod_time)
        .expect("Chtimes");
    w.write(
        "/app/main.ts",
        r#"import { value } from "./lib/value"; export const updated = value;"#,
    );
    let builds = w.full_builds();
    w.cycle(&[(UPDATE, "/app/lib"), (UPDATE, "/app/main.ts")]);
    assert!(
        w.read("/app/out/lib/value.js").contains("value = 2"),
        "replacing a directory with preserved timestamps must invalidate its cached sources"
    );
    assert_eq!(w.full_builds(), builds + 1);
}

/// The two forms of the root files in `watch_directory_replaced_by_file`.
const WILDCARD: &str = r#""include":["**/*"]"#;
const EXPLICIT: &str = r#""files":["main.ts"]"#;

// Go: watch_shallow_test.go:305 TestWatchDirectoryReplacedByFile
fn watch_directory_replaced_by_file(directory: &str, roots: &str, mixed: bool) {
    let source = format!("/app/{directory}/nested/value.ts");
    let main = format!(
        r#"import {{ value }} from "./{directory}/nested/value"; export const main = value;"#
    );
    let mut w = Watch::of_files(file_map([
        (
            "/app/tsconfig.json",
            format!(r#"{{"compilerOptions":{{"outDir":"out","listFiles":true}},{roots}}}"#),
        ),
        ("/app/main.ts", main.clone()),
        (&source, "export const value = 1;".to_string()),
        (
            &format!("/app/{directory}/nested/package.json"),
            r#"{"type":"commonjs"}"#.to_string(),
        ),
    ]));
    assert!(w.output().contains(&source));
    assert!(w.output().contains("Found 0 errors"), "{}", w.output());

    let replaced = format!("/app/{directory}");
    w.remove(&source);
    w.remove(&format!("{replaced}/nested/package.json"));
    w.remove(&format!("{replaced}/nested"));
    w.remove(&replaced);
    w.write(&replaced, "export const replacement = 2;");
    let mut events = vec![(UPDATE, replaced.as_str())];
    if mixed {
        w.write(
            "/app/main.ts",
            &format!("{main}\nexport const updated = true;"),
        );
        events.push((UPDATE, "/app/main.ts"));
    }
    w.sys.clear_output();
    w.cycle(&events);
    assert!(
        w.output().contains("TS2307"),
        "replacing an imported directory with a file must invalidate module resolution"
    );
    assert!(
        !w.output().contains(&source),
        "the removed directory's source must no longer belong to the program"
    );
    if directory == "lib.ts" && roots == WILDCARD {
        assert!(
            w.output().contains("/app/lib.ts\n"),
            "the replacement source file must be discovered"
        );
    }
}

// Go: watch_shallow_test.go:361 TestWatchExcludedBuildDirectoryEvents
fn watch_excluded_build_directory_events(exclude: &str) {
    let mut w = Watch::of_files(file_map([
        (
            "/app/tsconfig.json",
            format!(
                r#"{{
				"compilerOptions":{{"incremental":true,"outDir":"out","tsBuildInfoFile":"./build/tsconfig.tsbuildinfo"}},
				"include":["**/*"],"exclude":["{exclude}","out"]
			}}"#
            ),
        ),
        ("/app/main.ts", "export const main = 1;".to_string()),
    ]));
    assert!(w.exists("/app/build/tsconfig.tsbuildinfo"));
    w.check_ignored(&[
        (UPDATE, "/app/build"),
        (UPDATE, "/app/build/tsconfig.tsbuildinfo"),
    ]);

    w.write("/app/build-other/new.ts", "export const added = 2;");
    w.cycle(&[(UPDATE, "/app/build-other")]);
    assert!(w.read("/app/out/build-other/new.js").contains("added = 2"));
}

// Go: watch_shallow_test.go:397 TestWatchExcludedDirectoryKeepsImportedDependencies
fn watch_excluded_directory_keeps_imported_dependencies() {
    let mut w = Watch::of_files(runner::file_map! {
        "/app/tsconfig.json" => r#"{
				"compilerOptions":{"incremental":true,"outDir":"out","tsBuildInfoFile":"./build/tsconfig.tsbuildinfo"},
				"include":["**/*"],"exclude":["build","out"]
			}"#,
        "/app/main.ts" => r#"export { value } from "./build/dependency";"#,
        "/app/build/dependency.ts" => "export const value = 1;",
    });
    w.write("/app/build/dependency.ts", "export const value = 2;");
    w.cycle(&[
        (UPDATE, "/app/build"),
        (UPDATE, "/app/build/tsconfig.tsbuildinfo"),
    ]);
    assert!(w.read("/app/out/build/dependency.js").contains("value = 2"));
}

// Go: watch_shallow_test.go:421 TestWatchRestoredDeclarationOutputEvents
fn watch_restored_declaration_output_events() {
    let sys = prebuild(
        runner::file_map! {
            "/app/tsconfig.json" => r#"{"compilerOptions":{"composite":true,"emitDeclarationOnly":true}}"#,
            "/app/main.ts" => "export const main = 1;",
        },
        ExitStatus::Success,
    );
    let before = mod_time(&sys, "/app/main.d.ts");
    let mut w = Watch::start(in_process_test_sys(&sys));
    assert!(w.exists("/app/tsconfig.tsbuildinfo"));
    assert_eq!(
        w.mod_time("/app/main.d.ts"),
        before,
        "restart must skip unchanged declaration writes"
    );
    w.check_ignored(&[(UPDATE, "/app/main.d.ts")]);
}

// Go: watch_shallow_test.go:446 TestWatchRestoredUnwrittenDeclarationIsInput
fn watch_restored_unwritten_declaration_is_input() {
    let sys = prebuild(
        runner::file_map! {
            "/app/tsconfig.json" => r#"{
				"compilerOptions":{"composite":true,"noEmitOnError":true,"rootDir":"src","declarationDir":"types","listFiles":true},
				"include":["src","types"],"exclude":[]
			}"#,
            "/app/src/a.ts" => r#"export const value: number = "error";"#,
            "/app/types/keep.txt" => "",
        },
        ExitStatus::DiagnosticsPresentOutputsSkipped,
    );
    let mut w = Watch::start(in_process_test_sys(&sys));
    assert!(w.exists("/app/tsconfig.tsbuildinfo"));
    assert!(!w.exists("/app/types/a.d.ts"));

    w.write(
        "/app/types/a.d.ts",
        "declare const suppliedExternally: true;",
    );
    w.sys.clear_output();
    let builds = w.full_builds();
    w.cycle(&[(UPDATE, "/app/types/a.d.ts")]);
    assert_eq!(w.full_builds(), builds + 1);
    assert!(w.output().contains("/app/types/a.d.ts"));
}

tests_in_child! {
    test_watch_wildcard_filters_files_allow_js_false => watch_wildcard_filters_files(false),
    test_watch_wildcard_filters_files_allow_js_true => watch_wildcard_filters_files(true),
    test_watch_wildcard_directory_events => watch_wildcard_directory_events(),
    test_watch_wildcard_filters_same_directory_outputs => watch_wildcard_filters_same_directory_outputs(),
    test_watch_wildcard_unwritten_declaration_is_input => watch_wildcard_unwritten_declaration_is_input(),
    test_watch_wildcard_tracks_first_fast_path_outputs => watch_wildcard_tracks_first_fast_path_outputs(),
    test_watch_wildcard_retires_removed_source_outputs => watch_wildcard_retires_removed_source_outputs(),
    test_watch_wildcard_retires_reconfigured_outputs_moved_declaration_directory =>
        watch_wildcard_retires_reconfigured_outputs(r#""declarationDir":"next""#),
    test_watch_wildcard_retires_reconfigured_outputs_disabled_emission =>
        watch_wildcard_retires_reconfigured_outputs(r#""declarationDir":"types","noEmit":true"#),
    test_watch_replaced_directory_mixed_update => watch_replaced_directory_mixed_update(),
    test_watch_directory_replaced_by_file_lib_wildcard => watch_directory_replaced_by_file("lib", WILDCARD, false),
    test_watch_directory_replaced_by_file_lib_wildcard_mixed => watch_directory_replaced_by_file("lib", WILDCARD, true),
    test_watch_directory_replaced_by_file_lib_explicit => watch_directory_replaced_by_file("lib", EXPLICIT, false),
    test_watch_directory_replaced_by_file_lib_explicit_mixed => watch_directory_replaced_by_file("lib", EXPLICIT, true),
    test_watch_directory_replaced_by_file_lib_ts_wildcard => watch_directory_replaced_by_file("lib.ts", WILDCARD, false),
    test_watch_directory_replaced_by_file_lib_ts_wildcard_mixed => watch_directory_replaced_by_file("lib.ts", WILDCARD, true),
    test_watch_directory_replaced_by_file_lib_ts_explicit => watch_directory_replaced_by_file("lib.ts", EXPLICIT, false),
    test_watch_directory_replaced_by_file_lib_ts_explicit_mixed => watch_directory_replaced_by_file("lib.ts", EXPLICIT, true),
    test_watch_excluded_build_directory_events_directory => watch_excluded_build_directory_events("build"),
    test_watch_excluded_build_directory_events_all => watch_excluded_build_directory_events("build/**"),
    test_watch_excluded_build_directory_events_all_files => watch_excluded_build_directory_events("build/**/*"),
    test_watch_excluded_directory_keeps_imported_dependencies => watch_excluded_directory_keeps_imported_dependencies(),
    test_watch_restored_declaration_output_events => watch_restored_declaration_output_events(),
    test_watch_restored_unwritten_declaration_is_input => watch_restored_unwritten_declaration_is_input(),
}
