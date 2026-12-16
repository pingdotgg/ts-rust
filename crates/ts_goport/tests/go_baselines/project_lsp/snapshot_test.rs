//! Port of Go `internal/project/snapshot_test.go` (`TestSnapshot`; the
//! benchmark is not ported).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use goport_cell::index_map::IndexMap;
use rustc_hash::FxHashSet;
use ts_goport::core::{Diagnostic, live_bytes};
use ts_goport::frontend::compiler::{self, NewProgram};
use ts_goport::frontend::tspath::Path;
use ts_goport::frontend::vfs::Fs;
use ts_goport::lsp::lsproto;
use ts_goport::options::{CompilerOptions, Tristate};
use ts_goport::program::ls_program;
use ts_goport::project::{
    APICreateProgramRequest, APISnapshotRequest, CompilerHost, ConfiguredProjectID, FileChange,
    FileChangeKind, FileChangeSummary, FileSource, ID, INFERRED_PROJECT_NAME, ProgramUpdateKind,
    Project, Session, SnapshotChange, UpdateReason, inferred_project_id, new_synthetic_project_id,
    parse_cache_key_for_file, parse_configured_project_id,
};

use super::projecttestutil::{FileMap, files, with_request_id};
use super::util::*;

// Go: snapshot_test.go:21 setup
fn setup(files: FileMap) -> Rc<Session> {
    bare_session(files)
}

// ts#64204 removed TestSnapshot/temporary file can be added to an empty root snapshot;
// the synthetic program tests that replace it are ported in their ts#64319 form.

child_test! {
    // Go: snapshot_test.go:40 TestSnapshot/creates and removes synthetic programs (ts#64204, ts#64319, ts#64391)
    fn creates_and_removes_synthetic_programs() {
        let session = setup(files(&[
            ("/a.ts", "export const a = 1;"),
            ("/b.ts", "export const b = 1;"),
        ]));

        let ctx = bg();
        let options = std::sync::Arc::new(CompilerOptions {
            no_lib: Tristate::True,
            ..Default::default()
        });
        let create_request = APISnapshotRequest {
            create_programs: vec![
                APICreateProgramRequest {
                    root_file_names: vec!["/a.ts".to_string()],
                    compiler_options: options.clone(),
                    ..Default::default()
                },
                APICreateProgramRequest {
                    root_file_names: vec!["/b.ts".to_string()],
                    compiler_options: options.clone(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (created_snapshot, err) = session.clone_snapshot(
            &ctx,
            &session.snapshot(),
            FileChangeSummary::default(),
            Some(&create_request),
        );
        assert!(err.is_none());
        let created_programs = created_snapshot.created_programs();
        assert_eq!(created_programs.len(), 2);
        let first_project = created_programs[0].clone();
        let second_project = created_programs[1].clone();
        assert_eq!(first_project.borrow().config_file_path, Path::default());
        assert_eq!(second_project.borrow().config_file_path, Path::default());

        let (first_program_id, ok) = first_project.borrow().id().synthetic();
        assert!(ok);
        assert_eq!(first_program_id.0, "/dev/null/synthetic/1");
        let remove_request = APISnapshotRequest {
            remove_programs: Some(FxHashSet::from_iter([first_program_id])),
            ..Default::default()
        };
        let (removed_snapshot, err) = session.clone_snapshot(
            &ctx,
            &created_snapshot,
            FileChangeSummary::default(),
            Some(&remove_request),
        );
        assert!(err.is_none());

        let first_id = first_project.borrow().id();
        let second_id = second_project.borrow().id();
        assert_ne!(first_id, second_id);
        assert_eq!(
            first_project.borrow().command_line.as_ref().expect("command line").file_names(),
            ["/a.ts"]
        );
        assert_eq!(
            second_project.borrow().command_line.as_ref().expect("command line").file_names(),
            ["/b.ts"]
        );
        assert!(created_snapshot.project_collection.inferred_project().is_none());
        assert_eq!(created_snapshot.project_collection.synthetic_projects().len(), 2);
        assert_eq!(created_snapshot.project_collection.language_service_projects().len(), 0);
        assert_eq!(
            created_snapshot
                .get_language_service_projects_containing_file(&uri("file:///a.ts"))
                .len(),
            0
        );
        assert!(created_snapshot
            .project_collection
            .get_default_project(&created_snapshot.to_path("/a.ts"))
            .is_none());
        assert!(Rc::ptr_eq(
            &created_snapshot.project_collection.get_project(&first_id).expect("first project"),
            &first_project
        ));

        let (opened_snapshot, err) = session.clone_snapshot(
            &ctx,
            &created_snapshot,
            FileChangeSummary::default(),
            Some(&APISnapshotRequest {
                open_files: Some(IndexMap::from_iter([(
                    created_snapshot.to_path("/a.ts"),
                    "/a.ts".to_string(),
                )])),
                ..Default::default()
            }),
        );
        assert!(err.is_none());
        let inferred_project = opened_snapshot
            .project_collection
            .inferred_project()
            .expect("inferred project");
        let (_, ok) = inferred_project.borrow().id().inferred();
        assert!(ok);
        assert_eq!(inferred_project.borrow().config_file_path, Path::default());
        assert_eq!(opened_snapshot.project_collection.language_service_projects().len(), 1);
        assert_eq!(
            opened_snapshot
                .get_language_service_projects_containing_file(&uri("file:///a.ts"))
                .len(),
            1
        );
        assert!(Rc::ptr_eq(
            &opened_snapshot
                .project_collection
                .get_default_project(&opened_snapshot.to_path("/a.ts"))
                .expect("default project"),
            &inferred_project
        ));
        assert!(Rc::ptr_eq(
            &opened_snapshot.project_collection.get_project(&first_id).expect("first project"),
            &first_project
        ));

        assert!(removed_snapshot.project_collection.get_project(&first_id).is_none());
        assert!(Rc::ptr_eq(
            &removed_snapshot.project_collection.get_project(&second_id).expect("second project"),
            &second_project
        ));
        assert_eq!(removed_snapshot.project_collection.synthetic_projects().len(), 1);

        // Go: defer openedSnapshot.Deref(); defer removedSnapshot.Deref();
        // defer createdSnapshot.Deref(); defer session.Close()
        opened_snapshot.deref();
        removed_snapshot.deref();
        created_snapshot.deref();
        session.close();
    }
}

child_test! {
    // Go: snapshot_test.go:123 TestSnapshot/failed API update is not adopted (ts#64204, ts#64319)
    fn failed_api_update_is_not_adopted() {
        let session = setup(files(&[("/a.ts", "export const a = 1;")]));

        let base_snapshot = session.snapshot();
        let (failed_snapshot, err) = session.clone_snapshot(
            &bg(),
            &base_snapshot,
            FileChangeSummary::default(),
            Some(&APISnapshotRequest {
                remove_programs: Some(FxHashSet::from_iter([new_synthetic_project_id(1)])),
                ..Default::default()
            }),
        );

        let err = err.expect("error");
        assert!(err.error().contains("synthetic program not found for removal"), "{}", err.error());
        assert!(Rc::ptr_eq(&session.snapshot(), &base_snapshot));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = session.clone_snapshot(
                &bg(),
                &failed_snapshot,
                FileChangeSummary::default(),
                None,
            );
        }))
        .is_err();
        assert!(panicked);

        // Go: defer failedSnapshot.Deref(); defer session.Close()
        failed_snapshot.deref();
        session.close();
    }
}

child_test! {
    // Go: snapshot_test.go:152 TestSnapshot/failed API update preserves flushed host changes (ts#64204, ts#64319)
    fn failed_api_update_preserves_flushed_host_changes() {
        let session = setup(files(&[("/a.ts", "export const a = 1;")]));

        let base_snapshot = session.snapshot();
        session.pending_file_changes.borrow_mut().push(FileChange {
            kind: FileChangeKind::WATCH_CHANGE,
            uri: uri("file:///a.ts"),
            ..Default::default()
        });
        let result = session.api_update(
            &bg(),
            FileChangeSummary::default(),
            Some(&APISnapshotRequest {
                remove_programs: Some(FxHashSet::from_iter([new_synthetic_project_id(1)])),
                ..Default::default()
            }),
        );

        // Go: failedSnapshot == nil (an error result has no snapshot)
        let Err(err) = result else {
            panic!("expected an error");
        };
        assert!(err.error().contains("synthetic program not found for removal"), "{}", err.error());
        assert!(!Rc::ptr_eq(&session.snapshot(), &base_snapshot));
        session.close();
    }
}

// Go: snapshot_test.go:429 TestProjectIDNarrowing (ts#64319)
#[test]
fn test_project_id_narrowing() {
    let configured = ID("/project/tsconfig.json".to_string());
    let (configured_id, ok) = configured.configured();
    assert!(ok);
    assert_eq!(
        configured_id,
        ConfiguredProjectID(Path::from("/project/tsconfig.json"))
    );
    let (_, ok) = configured.inferred();
    assert!(!ok);
    let (_, ok) = configured.synthetic();
    assert!(!ok);

    let inferred = inferred_project_id().as_id();
    let (inferred_id, ok) = inferred.inferred();
    assert!(ok);
    assert_eq!(inferred_id, inferred_project_id());
    let (_, ok) = inferred.configured();
    assert!(!ok);

    let synthetic = new_synthetic_project_id(1).as_id();
    let (synthetic_id, ok) = synthetic.synthetic();
    assert!(ok);
    assert_eq!(synthetic_id, new_synthetic_project_id(1));
    let (_, ok) = synthetic.configured();
    assert!(!ok);

    let (canonical_synthetic_id, ok) = ID("/dev/null/synthetic/01".to_string()).synthetic();
    assert!(ok);
    assert_eq!(canonical_synthetic_id, new_synthetic_project_id(1));

    let (_, ok) = ID("/dev/null/synthetic/invalid".to_string()).configured();
    assert!(ok);

    let (_, ok) = parse_configured_project_id(&Path::from(INFERRED_PROJECT_NAME.to_string()));
    assert!(!ok);
    let (_, ok) = parse_configured_project_id(&Path::from(new_synthetic_project_id(1).0));
    assert!(!ok);
}

child_test! {
    // Go: snapshot_test.go:52 TestSnapshot/compilerHost gets frozen with snapshot's FS only once
    fn compiler_host_gets_frozen_with_snapshots_fs_only_once() {
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", "{}"),
            ("/home/projects/TS/p1/index.ts", "console.log('Hello, world!');"),
        ]));
        open(&session, "file:///home/projects/TS/p1/index.ts", "console.log('Hello, world!');");
        open(&session, "untitled:Untitled-1", "");
        let snapshot_before = session.snapshot();

        edit(&session, "file:///home/projects/TS/p1/index.ts", 2, (0, 24), (0, 24), "\n");
        let _ = language_service(&session, "file:///home/projects/TS/p1/index.ts");
        let snapshot_after = session.snapshot();

        // Configured project was updated by a clone
        let configured = snapshot_after
            .project_collection
            .configured_project(&path("/home/projects/ts/p1/tsconfig.json"))
            .expect("configured project");
        assert_eq!(configured.borrow().program_update_kind, ProgramUpdateKind::CLONED);
        // Inferred project wasn't updated last snapshot change, so its program update kind is still NewFiles
        let inferred_before = snapshot_before.project_collection.inferred_project().expect("inferred before");
        let inferred_after = snapshot_after.project_collection.inferred_project().expect("inferred after");
        assert!(Rc::ptr_eq(&inferred_before, &inferred_after));
        assert_eq!(inferred_after.borrow().program_update_kind, ProgramUpdateKind::NEW_FILES);
        // host for inferred project should not change
        let host = inferred_after.borrow().host.clone().expect("inferred host");
        let source = host.source_fs.source.borrow().clone();
        assert_eq!(
            Rc::as_ptr(&source) as *const u8,
            Rc::as_ptr(&snapshot_before.fs) as *const u8
        );
    }
}

child_test! {
    // Go: snapshot_test.go:73 TestSnapshot/cached disk files are cleaned up
    fn cached_disk_files_are_cleaned_up() {
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", "{}"),
            ("/home/projects/TS/p1/index.ts", "import { a } from './a'; console.log(a);"),
            ("/home/projects/TS/p1/a.ts", "export const a = 1;"),
            ("/home/projects/TS/p2/tsconfig.json", "{}"),
            ("/home/projects/TS/p2/index.ts", "import { b } from './b'; console.log(b);"),
            ("/home/projects/TS/p2/b.ts", "export const b = 2;"),
        ]));
        open(&session, "file:///home/projects/TS/p1/index.ts", "import { a } from './a'; console.log(a);");
        open(&session, "file:///home/projects/TS/p2/index.ts", "import { b } from './b'; console.log(b);");
        let snapshot_before = session.snapshot();

        // a.ts and b.ts are cached
        assert!(snapshot_before.fs.cache_files.contains_key(&path("/home/projects/ts/p1/a.ts")));
        assert!(snapshot_before.fs.cache_files.contains_key(&path("/home/projects/ts/p2/b.ts")));

        // Close p1's only open file
        close(&session, "file:///home/projects/TS/p1/index.ts");
        // Next open file is unrelated to p1, triggers p1 closing and file cache cleanup
        open(&session, "untitled:Untitled-1", "");
        let snapshot_after = session.snapshot();

        // a.ts is cleaned up, b.ts is still cached
        assert!(!snapshot_after.fs.cache_files.contains_key(&path("/home/projects/ts/p1/a.ts")));
        assert!(snapshot_after.fs.cache_files.contains_key(&path("/home/projects/ts/p2/b.ts")));
    }
}

/// Go `session.UpdateSnapshot(ctx, session.Snapshot().overlays(), SnapshotChange{reason:
/// UpdateReasonIdleCleanDiskCache, cleanFileCache: true})`.
fn clean_idle_without_changes(session: &Rc<Session>) {
    session.update_snapshot_exported(
        &bg(),
        (*session.snapshot().overlays()).clone(),
        SnapshotChange {
            reason: UpdateReason::IDLE_CLEAN_DISK_CACHE,
            clean_file_cache: true,
            ..Default::default()
        },
    );
}

// Go: snapshot_test.go:288 cleanIdle
fn clean_idle(session: &Rc<Session>) {
    session.cancel_scheduled_snapshot_update();
    let (file_changes, overlays, ata_changes, new_config) = session.flush_changes(&bg());
    session.update_snapshot_exported(
        &bg(),
        overlays,
        SnapshotChange {
            reason: UpdateReason::IDLE_CLEAN_DISK_CACHE,
            file_changes,
            ata_changes,
            new_config,
            clean_file_cache: true,
            ..Default::default()
        },
    );
}

fn configured(session: &Rc<Session>, p: &str) -> Option<Rc<RefCell<Project>>> {
    session
        .snapshot()
        .project_collection
        .configured_project(&path(p))
}

fn program_of(project: &Rc<RefCell<Project>>) -> Rc<NewProgram> {
    project.borrow().program.clone().expect("program")
}

child_test! {
    // Go: snapshot_test.go:244 TestSnapshot/idle cleanup releases unused configured projects
    fn idle_cleanup_releases_unused_configured_projects() {
        const URI1: &str = "file:///p1/index.ts";
        const URI2: &str = "file:///p2/index.ts";
        const TEXT1: &str = "export const a = 1;";
        const TEXT2: &str = "export const b = 2;";
        const CONFIG1: &str = "/p1/tsconfig.json";
        const CONFIG2: &str = "/p2/tsconfig.json";
        let session = setup(files(&[
            (CONFIG1, r#"{"extends":"./base.json","files":["index.ts"]}"#),
            ("/p1/base.json", r#"{"compilerOptions":{"noLib":true}}"#),
            ("/p1/index.ts", TEXT1),
            (CONFIG2, r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#),
            ("/p2/index.ts", TEXT2),
        ]));
        open(&session, URI1, TEXT1);
        open(&session, URI2, TEXT2);
        session.wait_for_background_tasks();
        let project1 = configured(&session, CONFIG1).expect("project 1");
        let project2 = configured(&session, CONFIG2).expect("project 2");
        let program1 = program_of(&project1);
        let program2 = program_of(&project2);
        let key1 = parse_cache_key_for_file(&program1.get_source_file("/p1/index.ts").expect("index.ts"));
        assert!(session.parse_cache.has(&key1));

        close(&session, URI1);
        session.wait_for_background_tasks();
        let closed_project1 = configured(&session, CONFIG1).expect("project 1 after the close");
        assert!(same_program(&program_of(&closed_project1), &program1));

        // Reopening during the grace period should reuse the program.
        open(&session, URI1, TEXT1);
        let reopened_project1 = configured(&session, CONFIG1).expect("project 1 opened again");
        assert!(same_program(&program_of(&reopened_project1), &program1));
        close(&session, URI1);
        session.wait_for_background_tasks();

        let retained_snapshot = session.snapshot();
        session.retain_snapshot(&retained_snapshot);
        clean_idle(&session);
        session.wait_for_background_tasks();
        let snapshot = session.snapshot();
        assert!(!has_configured_project(&session, CONFIG1));
        assert!(!has_config(&session, CONFIG1));
        assert!(!snapshot.fs.cache_files.contains_key(&path("/p1/index.ts")));
        let retained_project2 = configured(&session, CONFIG2).expect("project 2 after the cleanup");
        assert!(same_program(&program_of(&retained_project2), &program2));
        assert!(
            session.parse_cache.has(&key1),
            "an in-flight snapshot must keep its source files alive"
        );
        retained_snapshot.deref();
        assert!(!session.parse_cache.has(&key1));
        assert!(!session.extended_config_cache.entries.borrow().contains_key(&path("/p1/base.json")));
        assert_eq!(session.program_counter.len(), 1);

        close(&session, URI2);
        clean_idle(&session);
        session.wait_for_background_tasks();
        assert_eq!(projects_len(&session), 0);
        assert!(!has_config(&session, CONFIG2));
        assert_eq!(session.snapshot().fs.cache_files.len(), 0);
        assert_eq!(session.program_counter.len(), 0);

        session.did_open_file(&bg(), &uri(URI1), 2, TEXT1, &lsproto::LanguageKind::TYPE_SCRIPT);
        assert!(has_configured_project(&session, CONFIG1));
        // Go: t.Cleanup(session.Close)
        session.close();
    }
}

/// Go: snapshot_test.go:325 TestSnapshot/idle cleanup retains API projects and files (the body of the loop)
fn idle_cleanup_retains_api_project(open_project: bool) {
    const CONFIG: &str = "/p1/tsconfig.json";
    let session = setup(files(&[
        (
            CONFIG,
            r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#,
        ),
        ("/p1/index.ts", "export const a = 1;"),
    ]));
    let request = if open_project {
        APISnapshotRequest {
            open_projects: Some(FxHashSet::from_iter([CONFIG.to_string()])),
            ..Default::default()
        }
    } else {
        APISnapshotRequest {
            open_files: Some(IndexMap::from_iter([(
                path("/p1/index.ts"),
                "/p1/index.ts".to_string(),
            )])),
            ..Default::default()
        }
    };
    let snapshot = session
        .api_update(&bg(), FileChangeSummary::default(), Some(&request))
        .unwrap_or_else(|err| panic!("APIUpdate: {}", err.error()));
    snapshot.deref();
    session.wait_for_background_tasks();
    let project = configured(&session, CONFIG).expect("project");
    clean_idle_without_changes(&session);
    assert!(configured(&session, CONFIG).is_some_and(|after| Rc::ptr_eq(&after, &project)));
    session.close();
}

child_test! {
    // Go: snapshot_test.go:328 TestSnapshot/idle cleanup retains API projects and files/openProject=false
    fn idle_cleanup_retains_api_files() {
        idle_cleanup_retains_api_project(false);
    }
}

child_test! {
    // Go: snapshot_test.go:328 TestSnapshot/idle cleanup retains API projects and files/openProject=true
    fn idle_cleanup_retains_api_projects() {
        idle_cleanup_retains_api_project(true);
    }
}

child_test! {
    // Go: snapshot_test.go:360 TestSnapshot/idle cleanup retains referenced projects
    fn idle_cleanup_retains_referenced_projects() {
        const APP_CONFIG: &str = "/app/tsconfig.json";
        const LIB_CONFIG: &str = "/lib/tsconfig.json";
        const APP_TEXT: &str = r#"import { value } from "../lib"; export { value };"#;
        const LIB_TEXT: &str = "export const value = 1;";
        let session = setup(files(&[
            (
                APP_CONFIG,
                r#"{"compilerOptions":{"noLib":true},"files":["index.ts"],"references":[{"path":"../lib"}]}"#,
            ),
            ("/app/index.ts", APP_TEXT),
            (
                LIB_CONFIG,
                r#"{"compilerOptions":{"noLib":true,"composite":true},"files":["index.ts"]}"#,
            ),
            ("/lib/index.ts", LIB_TEXT),
        ]));
        open(&session, "file:///lib/index.ts", LIB_TEXT);
        open(&session, "file:///app/index.ts", APP_TEXT);
        session.wait_for_background_tasks();
        let app_project = configured(&session, APP_CONFIG).expect("app project");
        let lib_project = configured(&session, LIB_CONFIG).expect("lib project");
        close(&session, "file:///lib/index.ts");
        session.wait_for_background_tasks();
        clean_idle_without_changes(&session);
        assert!(configured(&session, APP_CONFIG).is_some_and(|after| Rc::ptr_eq(&after, &app_project)));
        assert!(configured(&session, LIB_CONFIG).is_some_and(|after| Rc::ptr_eq(&after, &lib_project)));
        assert!(has_config(&session, LIB_CONFIG));
        session.close();
    }
}

child_test! {
    // Go: snapshot_test.go:103 TestSnapshot/GetFile returns nil for non-existent files
    fn get_file_returns_nil_for_non_existent_files() {
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", "{}"),
            ("/home/projects/TS/p1/index.ts", "console.log('Hello, world!');"),
        ]));
        open(&session, "file:///home/projects/TS/p1/index.ts", "console.log('Hello, world!');");
        let snapshot = session.snapshot();

        let handle = snapshot.get_file("/home/projects/TS/p1/nonexistent.ts");
        assert!(handle.is_none(), "GetFile should return nil for non-existent file");

        // Test that ReadFile returns false for non-existent file
        let (_, ok) = snapshot.read_file("/home/projects/TS/p1/nonexistent.ts");
        assert!(!ok, "ReadFile should return false for non-existent file");
    }
}

child_test! {
    // Go: snapshot_test.go:121 TestSnapshot/program change loads node_modules dependency and auto-imports includes it
    fn program_change_loads_node_modules_dependency_and_auto_imports_includes_it() {
        let session = setup(files(&[
            (
                "/home/projects/otherproject/tsconfig.json",
                r#"{
				"compilerOptions": {
					"module": "commonjs"
				}
			}"#,
            ),
            ("/home/projects/otherproject/index.ts", ""),
            (
                "/home/projects/node_modules/foo/package.json",
                r#"{
				"types": "index.d.ts",
				"typesVersions": {
					"*": {
						"bar/*": ["dist/*"],
						"exact-match": ["dist/index.d.ts"],
						"foo/*": ["dist/*"],
						"*": ["dist/*"]
					}
				}
			}"#,
            ),
            ("/home/projects/node_modules/foo/nope.d.ts", "export const nope = 0;"),
            ("/home/projects/node_modules/foo/dist/index.d.ts", "export const index = 0;"),
            ("/home/projects/node_modules/foo/dist/blah.d.ts", "export const blah = 0;"),
            ("/home/projects/node_modules/foo/dist/foo/onlyInFooFolder.d.ts", "export const foo = 0;"),
            ("/home/projects/node_modules/foo/dist/subfolder/one.d.ts", "export const one = 0;"),
        ]));
        let other_index_uri = "file:///home/projects/otherproject/index.ts";

        // Open the file
        open(&session, other_index_uri, "");

        // Insert import statement:
        // This will trigger both a program rebuild which will include the node_modules files,
        // and an auto-import collection which should find the exports from those files.
        edit(
            &session,
            other_index_uri,
            2,
            (0, 0),
            (0, 0),
            r#"import {} from "foo/foo/subfolder/one";"#,
        );

        // Now trigger snapshot clone with both program update and auto-imports registry building.
        session
            .get_current_language_service_with_auto_imports(&bg(), &uri(other_index_uri))
            .unwrap_or_else(|err| panic!("{}", err.error()));
        session.close();
    }
}

/// Go `lsproto.TextDocumentContentChangePartialOrWholeDocument{WholeDocument: ...}`.
fn whole(text: &str) -> lsproto::TextDocumentContentChangePartialOrWholeDocument {
    lsproto::TextDocumentContentChangePartialOrWholeDocument {
        partial: None,
        whole_document: Some(lsproto::TextDocumentContentChangeWholeDocument {
            text: text.to_string(),
        }),
    }
}

child_test! {
    // Go: snapshot_test.go:175 TestSnapshot/fallback rebuild with recomputed parse options is safe for later clone
    fn fallback_rebuild_with_recomputed_parse_options_is_safe_for_later_clone() {
        let session = setup(files(&[
            ("/project/node_modules/pkg/index.ts", "export const pkg = 0;"),
            ("/project/src/other.ts", "export const other = 1;"),
        ]));
        let pkg_uri = "file:///project/node_modules/pkg/index.ts";
        let other_uri = "file:///project/src/other.ts";

        open(&session, pkg_uri, "export const pkg = 0;");
        open(&session, other_uri, "export const other = 1;");
        let _ = language_service(&session, pkg_uri);

        // ts#64291: Go `session.fs.WriteFile` (the overlay file system).
        Fs::write_file(
            &*session.fs,
            "/project/node_modules/pkg/package.json",
            r#"{ "type": "module" }"#,
        )
        .unwrap();
        session.did_change_file(
            &bg(),
            &uri(pkg_uri),
            2,
            &[whole(r#"import "./missing"; export const pkg = 1;"#)],
        );
        let _ = language_service(&session, pkg_uri);

        session.did_change_file(&bg(), &uri(other_uri), 2, &[whole("export const other = 2;")]);
        let _ = language_service(&session, other_uri);
    }
}

child_test! {
    // Go: snapshot_test.go:214 TestSnapshot/auto-import snapshot is adopted when session snapshot is unchanged
    fn auto_import_snapshot_is_adopted_when_session_snapshot_is_unchanged() {
        let index_text = "const value = foo;";
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", "{}"),
            ("/home/projects/TS/p1/index.ts", index_text),
            ("/home/projects/TS/p1/foo.ts", "export const foo = 1;"),
        ]));
        let ctx = bg();
        let index_uri = "file:///home/projects/TS/p1/index.ts";

        open(&session, index_uri, index_text);
        let _ = language_service(&session, index_uri);

        let base_snapshot = session.snapshot();
        // ts#64163
        let prepared_snapshot = session.snapshot_host.clone_snapshot_with_auto_imports(
            &ctx,
            &base_snapshot,
            &uri(index_uri),
            None,
        );
        session.try_adopt_snapshot_in_background(&base_snapshot, &prepared_snapshot);

        session.wait_for_background_tasks();
        assert!(Rc::ptr_eq(&session.snapshot(), &prepared_snapshot));

        // Go: defer preparedSnapshot.Deref(); t.Cleanup(session.Close)
        prepared_snapshot.deref();
        session.close();
    }
}

child_test! {
    // Go: snapshot_test.go:238 TestSnapshot/no-op watch change does not rebuild program
    fn no_op_watch_change_does_not_rebuild_program() {
        let index_text = "import { a } from './a'; console.log(a);";
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", "{}"),
            ("/home/projects/TS/p1/index.ts", index_text),
            ("/home/projects/TS/p1/a.ts", "export const a = 1;"),
        ]));
        let index_uri = "file:///home/projects/TS/p1/index.ts";
        let config_path = path("/home/projects/ts/p1/tsconfig.json");
        let configured_program = |session: &Rc<Session>| -> Rc<NewProgram> {
            session
                .snapshot()
                .project_collection
                .configured_project(&config_path)
                .expect("configured project")
                .borrow()
                .program
                .clone()
                .expect("program")
        };

        open(&session, index_uri, index_text);
        let _ = language_service(&session, index_uri);

        let program_before = configured_program(&session);

        // Send a watch change event for a project file whose content on disk is unchanged.
        // This should not invalidate the program or trigger a recheck.
        session.pending_file_changes.borrow_mut().push(FileChange {
            kind: FileChangeKind::WATCH_CHANGE,
            uri: uri("file:///home/projects/TS/p1/a.ts"),
            ..Default::default()
        });
        let _ = language_service(&session, index_uri);

        let program_after = configured_program(&session);
        assert!(
            same_program(&program_before, &program_after),
            "no-op watch change should not rebuild the program"
        );

        // A watch change that reflects an actual content change on disk must still
        // rebuild the program.
        Fs::write_file(&*session.fs, "/home/projects/TS/p1/a.ts", "export const a = 2;").unwrap();
        session.pending_file_changes.borrow_mut().push(FileChange {
            kind: FileChangeKind::WATCH_CHANGE,
            uri: uri("file:///home/projects/TS/p1/a.ts"),
            ..Default::default()
        });
        let _ = language_service(&session, index_uri);

        let program_changed = configured_program(&session);
        assert!(
            !same_program(&program_before, &program_changed),
            "real watch change should rebuild the program"
        );
        session.close();
    }
}

// The memory tests below: one configured project. A body edit of index.ts
// clones the program; an edit that adds an import loads it again.
const P1_INDEX_FILE: &str = "/home/projects/TS/p1/index.ts";
const P1_INDEX_URI: &str = "file:///home/projects/TS/p1/index.ts";
const P1_INDEX_TEXT: &str = "import { a } from './a';\nexport const x = a + 1;";

fn p1_files() -> FileMap {
    files(&[
        ("/home/projects/TS/p1/tsconfig.json", "{}"),
        (P1_INDEX_FILE, P1_INDEX_TEXT),
        ("/home/projects/TS/p1/a.ts", "export const a = 1;"),
        ("/home/projects/TS/p1/b.ts", "export const b = 1;"),
    ])
}

/// Replaces the `1` of `P1_INDEX_TEXT` (a body edit) and loads the program.
fn p1_body_edit(session: &Rc<Session>, version: i32, digit: &str) {
    edit(session, P1_INDEX_URI, version, (1, 21), (1, 22), digit);
    let _ = language_service(session, P1_INDEX_URI);
}

/// Adds an import to index.ts (a new program load) and loads the program.
fn p1_import_edit(session: &Rc<Session>, version: i32) {
    edit(
        session,
        P1_INDEX_URI,
        version,
        (0, 0),
        (0, 0),
        "import { b } from './b';\n",
    );
    let _ = language_service(session, P1_INDEX_URI);
}

/// The number of module resolutions that the resolver of `p`'s load keeps.
fn cached_resolutions(p: &NewProgram) -> usize {
    p.resolver
        .as_ref()
        .expect("program resolver")
        .as_default_resolver()
        .expect("a default resolver")
        .caches
        .module_resolution_cache
        .cache
        .borrow()
        .len()
}

/// The compiler host and the program update kind of the p1 project in the
/// current snapshot.
fn p1_host(session: &Rc<Session>) -> (Rc<CompilerHost>, ProgramUpdateKind) {
    let project = session
        .snapshot()
        .project_collection
        .configured_project(&path("/home/projects/ts/p1/tsconfig.json"))
        .expect("configured project");
    let project = project.borrow();
    (
        project.host.clone().expect("project host"),
        project.program_update_kind,
    )
}

/// True when `host` dropped its data (`compiler::CompilerHost::release`).
/// Until then a frozen host keeps the config registry, and a tracking host
/// its seen files.
fn is_released(host: &CompilerHost) -> bool {
    host.config_file_registry.borrow().is_none() && host.source_fs.seen_files.borrow().is_none()
}

child_test! {
    // PORT: no Go counterpart (Go has no parse workers). Only the first
    // program load of a project lets parse workers parse ahead
    // (`compiler::CompilerHost::prefetch_parses`). A later load gets its
    // files from the parse cache, which uses a worker parse only on a miss,
    // so the workers would parse the whole program again for nothing.
    fn only_first_program_load_of_project_prefetches_parses() {
        let session = setup(p1_files());
        open(&session, P1_INDEX_URI, P1_INDEX_TEXT);
        let _ = language_service(&session, P1_INDEX_URI);
        let (first, _) = p1_host(&session);
        assert!(compiler::CompilerHost::prefetch_parses(&*first));

        // Adding an import loads the program again (no clone).
        p1_import_edit(&session, 2);
        let (second, kind) = p1_host(&session);
        assert!(!Rc::ptr_eq(&first, &second));
        assert_ne!(kind, ProgramUpdateKind::CLONED);
        assert!(!compiler::CompilerHost::prefetch_parses(&*second));
    }
}

child_test! {
    // PORT: no Go counterpart. Only the bind of a file tells that it is a
    // CommonJS module. Go's parse cache binds each file, the port does not
    // (`compiler::CompilerHost::binds_files`). Without a bind of the new
    // version, each edit of such a file loaded the whole program again.
    fn edit_of_common_js_file_clones_the_program() {
        let uri = "file:///home/projects/TS/p1/index.js";
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", r#"{"compilerOptions": {"allowJs": true}}"#),
            ("/home/projects/TS/p1/index.js", "exports.x = 1;"),
        ]));
        open_kind(&session, uri, "exports.x = 1;", lsproto::LanguageKind::JAVA_SCRIPT);
        let _ = language_service(&session, uri);
        edit(&session, uri, 2, (0, 12), (0, 13), "2");
        let _ = language_service(&session, uri);
        assert_eq!(p1_host(&session).1, ProgramUpdateKind::CLONED);
    }
}

child_test! {
    // PORT: no Go counterpart (Go's GC frees a host and a resolver with
    // their last program). A host drops its data when no live program uses
    // it (`ls_program::release_now`). A clone shares the processed files of
    // the program it was cloned from (Go `UpdateProgram`), and their
    // resolver reads the first host's file system, so that host and the
    // resolver's caches stay until the last clone is released. The test
    // holds the `Rc` of the second program after its release, as a stale Go
    // holder would; its host still drops its data.
    fn released_program_hosts_drop_their_data() {
        let session = setup(p1_files());
        open(&session, P1_INDEX_URI, P1_INDEX_TEXT);
        let _ = language_service(&session, P1_INDEX_URI);
        let (h1, _) = p1_host(&session);

        p1_body_edit(&session, 2, "2");
        let (h2, kind) = p1_host(&session);
        let p2 = program(&session, P1_INDEX_URI);
        assert_eq!(kind, ProgramUpdateKind::CLONED);
        p1_body_edit(&session, 3, "3");
        let (h3, kind) = p1_host(&session);
        assert_eq!(kind, ProgramUpdateKind::CLONED);

        // The first two programs are released. The first host stays for the
        // second clone; the first clone's own host goes.
        assert!(!is_released(&h1));
        assert!(is_released(&h2));
        assert!(!is_released(&h3));
        // A released program still finds its files by name (Go
        // `GetSourceFile` reads the host's case sensitivity).
        assert!(has_file(&p2, "/home/projects/TS/p1/a.ts"));
        // The second clone still uses the first load's resolver.
        assert!(cached_resolutions(&p2) > 0);

        // Adding an import loads the program again. The last clone is
        // released, and with it the first host and the first load's
        // resolver caches.
        p1_import_edit(&session, 4);
        let (h4, kind) = p1_host(&session);
        assert_ne!(kind, ProgramUpdateKind::CLONED);
        assert!(is_released(&h1));
        assert!(is_released(&h3));
        assert!(!is_released(&h4));
        assert_eq!(cached_resolutions(&p2), 0);
        assert!(cached_resolutions(&program(&session, P1_INDEX_URI)) > 0);
    }
}

child_test! {
    // PORT: no Go counterpart. The snapshot file system that a released
    // program's host kept (overlays, the disk file map, cachedvfs results)
    // is freed with the host's data, as Go frees it with the host.
    fn released_program_host_frees_its_snapshot_fs() {
        let session = setup(p1_files());
        open(&session, P1_INDEX_URI, P1_INDEX_TEXT);
        let _ = language_service(&session, P1_INDEX_URI);
        p1_body_edit(&session, 2, "2");
        let (h2, _) = p1_host(&session);
        let fs2: Weak<dyn FileSource> = Rc::downgrade(&*h2.source_fs.source.borrow());

        // The next edit releases the program of `h2`. The background tasks
        // of the snapshot changes hold the old snapshots until they run.
        p1_body_edit(&session, 3, "3");
        session.wait_for_background_tasks();
        assert!(is_released(&h2));
        assert!(fs2.upgrade().is_none());
    }
}

/// Adds an empty line after the last line of the file `uri` nine times, and
/// runs `read` on each new program. Only the first edits may add memory: the
/// memory of two dead versions waits.
fn check_edits_add_no_memory(
    session: &Rc<Session>,
    uri: &str,
    text: &str,
    read: impl Fn(&NewProgram),
) {
    let end = (text.lines().count() as u32, 0);
    let live: Vec<usize> = (2..=10)
        .map(|version| {
            edit(session, uri, version, end, end, "\n");
            // They hold the old snapshot until they run.
            session.wait_for_background_tasks();
            read(&program(session, uri));
            live_bytes()
        })
        .collect();
    assert!(live[3..].iter().all(|&bytes| bytes == live[3]), "{live:?}");
}

/// The declaration diagnostics of `P1_INDEX_FILE`.
fn declaration_diagnostics(p: &NewProgram) -> Vec<Diagnostic> {
    let file = p.get_source_file(P1_INDEX_FILE).expect("a program file");
    ls_program::get_declaration_diagnostics(p, &with_request_id(&bg()), file.root)
}

child_test! {
    // PORT: no Go counterpart (the GC frees the nodes). A released program
    // version frees the synthetic nodes that the dispatch thread made for
    // it. Declaration diagnostics make node builder nodes for each version.
    fn released_program_frees_its_synthetic_nodes() {
        let props: String = (0..80).map(|i| format!("p{i}: {i}, ")).collect();
        let text = format!(
            "function make() {{ return {{ {props}}}; }}\n\
             export const lsMix0 = make();\n\
             export const lsMix1 = class {{ private p = 12; }};\n"
        );
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", r#"{ "compilerOptions": { "declaration": true } }"#),
            (P1_INDEX_FILE, text.as_str()),
        ]));
        open(&session, P1_INDEX_URI, &text);
        // An edit after the last line keeps the positions.
        let diagnostics = |p: &NewProgram| {
            let all = declaration_diagnostics(p).into_iter();
            all.map(|d| (d.code, d.pos, d.end)).collect::<Vec<_>>()
        };
        let first = diagnostics(&program(&session, P1_INDEX_URI));
        // TS4094: the private member of the exported class expression.
        assert!(first.iter().any(|&(code, _, _)| code == 4094), "{first:?}");
        check_edits_add_no_memory(&session, P1_INDEX_URI, &text, |p| {
            assert_eq!(diagnostics(p), first);
        });
    }
}

child_test! {
    // PORT: no Go counterpart (the GC frees the nodes). The declaration
    // transform makes new nodes around the parsed nodes that it keeps, and
    // those go with their program version.
    fn dead_file_versions_free_their_alias_slots() {
        let members: String = (0..80).map(|i| format!("  m{i}(a: string, b: number): void;\n")).collect();
        let text = format!("export interface I {{\n{members}}}\n");
        let session = setup(files(&[
            ("/home/projects/TS/p1/tsconfig.json", r#"{ "compilerOptions": { "declaration": true } }"#),
            (P1_INDEX_FILE, text.as_str()),
        ]));
        open(&session, P1_INDEX_URI, &text);
        check_edits_add_no_memory(&session, P1_INDEX_URI, &text, |p| {
            assert!(declaration_diagnostics(p).is_empty());
        });
    }
}

child_test! {
    // PORT: no Go counterpart (the GC frees the nodes). The nodes of a lazy
    // JSDoc parse are in the memory of their file version.
    fn dead_file_versions_free_their_lazy_jsdoc() {
        let text: String = (0..40)
            .map(|i| format!("/**\n * Doc {i}.\n * @param a The a.\n */\nexport function f{i}(a: string) {{}}\n"))
            .collect();
        let session = setup(files(&[("/home/projects/TS/p1/tsconfig.json", "{}"), (P1_INDEX_FILE, text.as_str())]));
        open(&session, P1_INDEX_URI, &text);
        check_edits_add_no_memory(&session, P1_INDEX_URI, &text, |p| {
            let root = p.get_source_file(P1_INDEX_FILE).expect("a program file").root;
            let _program = ls_program::enter(p);
            let docs: usize = root.statements().iter().map(|s| s.js_doc(root).len()).sum();
            assert_eq!(docs, 40, "each function has one JSDoc comment");
        });
    }
}
