//! Port of Go `internal/api/session_snapshot_filesystem_test.go` and
//! `internal/api/session_snapshot_filesystem_changes_test.go` (ts#64679): a
//! new snapshot that takes the request file system of another one.
//!
//! PORT: a Go subtest of a table is one turn of a loop here. Go compares
//! programs and files by pointer; the port uses `Rc::ptr_eq` and
//! `Arc::ptr_eq`.

use std::rc::Rc;
use std::sync::Arc;

use ts_goport::api::requestfilesystem::{Kind, RequestFileSystem, RequestSymlink};
use ts_goport::api::{
    self, CreateSnapshotParams, CreateSnapshotResponse, EnsurePrograms, FileNotifications,
    GetCompletionsAtPositionParams, GetCurrentLanguageServerSnapshotParams,
    LanguageServerSnapshotChanges, ProjectFileChanges, ReconfigureSnapshotProgramParams,
    SnapshotChanges, SnapshotID, SnapshotRequestChangesParams, UpdateSnapshotParams,
};
use ts_goport::frontend::compiler::NewProgram;
use ts_goport::gostd::GoError;
use ts_goport::gostd::errors;
use ts_goport::lsp::lsproto;
use ts_goport::options::{CompilerOptions, Tristate};
use ts_goport::project::{self, ProgramUpdateKind};

use super::api_util::{doc, nil_error, no_lib, program_params, project_program, snapshot_of};
use super::projecttestutil::{self, files};
use super::requestfilesystem_test::{
    directories, files as request_files, listing, removed, request, symlinks,
};
use super::util::{bg, path, uri};

const CONFIG: &str = "/tsconfig.json";

/// A project session on `entries` and its API session.
struct Api {
    project_session: Rc<project::Session>,
    session: Rc<api::Session>,
}

impl Api {
    fn new(entries: &[(&str, &str)]) -> Self {
        let (project_session, _) = projecttestutil::setup(files(entries));
        let session = api::new_lsp_session(project_session.clone(), None);
        Self {
            project_session,
            session,
        }
    }

    fn try_create(&self, changes: CreateSnapshotParams) -> Result<CreateSnapshotResponse, GoError> {
        self.session.handle_create_snapshot(&bg(), &changes)
    }

    fn create(&self, changes: CreateSnapshotParams) -> CreateSnapshotResponse {
        nil_error(self.try_create(changes))
    }

    fn try_update(
        &self,
        snapshot: SnapshotID,
        changes: Option<CreateSnapshotParams>,
    ) -> Result<CreateSnapshotResponse, GoError> {
        let params = UpdateSnapshotParams { snapshot, changes };
        self.session.handle_update_snapshot(&bg(), &params)
    }

    fn update(
        &self,
        snapshot: SnapshotID,
        changes: CreateSnapshotParams,
    ) -> CreateSnapshotResponse {
        nil_error(self.try_update(snapshot, Some(changes)))
    }

    /// Go `handleGetCurrentLanguageServerSnapshot` that opens `projects`.
    fn current(&self, projects: &[&str]) -> CreateSnapshotResponse {
        let changes = (!projects.is_empty()).then(|| LanguageServerSnapshotChanges {
            snapshot_request_changes_params: open_projects(projects)
                .snapshot_request_changes_params,
        });
        nil_error(self.session.handle_get_current_language_server_snapshot(
            &bg(),
            &GetCurrentLanguageServerSnapshotParams {
                changes,
                ..Default::default()
            },
        ))
    }

    fn snapshot(&self, response: &CreateSnapshotResponse) -> Rc<project::Snapshot> {
        snapshot_of(&self.session, response.snapshot)
    }

    /// Go `snapshot.ProjectCollection.GetProject("/tsconfig.json").GetProgram()`.
    fn program(&self, response: &CreateSnapshotResponse) -> Rc<NewProgram> {
        project_program(&self.snapshot(response), CONFIG)
    }

    fn ref_count(&self, response: &CreateSnapshotResponse) -> i32 {
        self.session.snapshots.borrow()[&response.snapshot]
            .ref_count
            .get()
    }

    fn open(&self, u: &str, content: &str) {
        let language = lsproto::LanguageKind::TYPE_SCRIPT;
        self.project_session
            .did_open_file(&bg(), &uri(u), 1, content, &language);
    }

    fn change(&self, u: &str, content: &str) {
        let whole = lsproto::TextDocumentContentChangeWholeDocument {
            text: content.to_string(),
        };
        self.project_session.did_change_file(
            &bg(),
            &uri(u),
            2,
            &[lsproto::TextDocumentContentChangePartialOrWholeDocument {
                partial: None,
                whole_document: Some(whole),
            }],
        );
    }

    fn close(self) {
        self.session.close();
        self.project_session.close();
    }
}

/// Go `&CreateSnapshotParams{OpenProjects: {{FileName: name}...}}`.
fn open_projects(names: &[&str]) -> CreateSnapshotParams {
    changes(SnapshotRequestChangesParams {
        open_projects: names.iter().map(|name| doc(name)).collect(),
        ..Default::default()
    })
}

fn changes(changes: SnapshotRequestChangesParams) -> CreateSnapshotParams {
    CreateSnapshotParams {
        snapshot_request_changes_params: changes,
        ..Default::default()
    }
}

/// Go `EnsurePrograms: &EnsurePrograms{All: true}`.
fn ensure_all() -> CreateSnapshotParams {
    changes(SnapshotRequestChangesParams {
        ensure_programs: Some(EnsurePrograms {
            all: true,
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// `params` with `FileSystem: fileSystem`.
fn on(params: CreateSnapshotParams, file_system: RequestFileSystem) -> CreateSnapshotParams {
    CreateSnapshotParams {
        file_system: Some(file_system),
        ..params
    }
}

/// Go `requestfilesystem.RequestFileSystem{Kind: kind, Files: files}`.
fn with_files(kind: Kind, entries: &[(&str, &str)]) -> RequestFileSystem {
    RequestFileSystem {
        files: request_files(entries),
        ..request(kind)
    }
}

/// Go `requestfilesystem.RequestFileSystem{Kind: KindSnapshot, Snapshot: id}`.
fn of_snapshot(source: &CreateSnapshotResponse) -> RequestFileSystem {
    RequestFileSystem {
        snapshot: source.snapshot.0,
        ..request(Kind::SNAPSHOT)
    }
}

/// Go `content, ok := snapshot.ReadFile(name)`: `None` is not ok.
fn read(snapshot: &project::Snapshot, name: &str) -> Option<String> {
    let (content, ok) = snapshot.read_file(name);
    ok.then_some(content)
}

/// Go `program.GetSourceFile(name).Text()`.
fn text_in(program: &NewProgram, name: &str) -> String {
    let file = program.get_source_file(name);
    file.unwrap_or_else(|| panic!("no {name}"))
        .text()
        .to_string()
}

/// Go `assert.ErrorIs(t, err, ErrClientError)`.
fn client_error<T>(result: Result<T, GoError>, name: &str) {
    let err = result.err().unwrap_or_else(|| panic!("{name}: no error"));
    assert!(
        errors::is(&err, &api::ERR_CLIENT_ERROR),
        "{name}: {}",
        err.error()
    );
}

child_test! {
    // Go: session_snapshot_filesystem_test.go:15 TestSnapshotFileSystem
    fn snapshot_file_system() {
        let api = Api::new(&[
            (CONFIG, r#"{ "compilerOptions": { "noLib": true }, "files": ["index.ts", "extra.ts"] }"#),
            ("/index.ts", "export const value = 1;"),
        ]);
        api.open("file:///index.ts", "export const value = 1;");
        let original = api.current(&[CONFIG]);
        let extras = api.update(
            original.snapshot,
            on(
                Default::default(),
                RequestFileSystem {
                    removed_paths: removed(&["/removed"]),
                    symlinks: symlinks(&[("/alias.ts", "/index.ts", false)]),
                    ..with_files(Kind::LAYER, &[("/extra.ts", "export const extra = true;")])
                },
            ),
        );
        let extras = api.update(
            extras.snapshot,
            on(
                Default::default(),
                with_files(Kind::LAYER, &[("/second.ts", "second")]),
            ),
        );
        api.change("file:///index.ts", "export const value = 2;");
        let new_original = api.current(&[]);
        let target = api.update(
            new_original.snapshot,
            on(
                Default::default(),
                with_files(
                    Kind::LAYER,
                    &[
                        ("/extra.ts", "target extra"),
                        ("/target.ts", "target"),
                        ("/removed/nested.ts", "removed"),
                    ],
                ),
            ),
        );
        let rebased = api.update(target.snapshot, on(ensure_all(), of_snapshot(&extras)));
        assert!(rebased.snapshot != extras.snapshot && rebased.snapshot != target.snapshot);
        let snapshot = api.snapshot(&rebased);
        for (name, expected) in [
            ("/extra.ts", "export const extra = true;"),
            ("/second.ts", "second"),
            ("/target.ts", "target"),
            ("/index.ts", "export const value = 2;"),
            ("/alias.ts", "export const value = 2;"),
        ] {
            assert_eq!(read(&snapshot, name).as_deref(), Some(expected), "{name}");
        }
        assert_eq!(read(&snapshot, "/removed/nested.ts"), None);
        let program = api.program(&rebased);
        assert_eq!(text_in(&program, "/extra.ts"), "export const extra = true;");
        assert_eq!(text_in(&program, "/index.ts"), "export const value = 2;");
        assert_eq!(
            read(&api.snapshot(&extras), "/index.ts").as_deref(),
            Some("export const value = 1;")
        );
        assert_eq!(
            read(&api.snapshot(&target), "/extra.ts").as_deref(),
            Some("target extra")
        );
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_test.go:104 TestSnapshotFileSystemKinds
    fn snapshot_file_system_kinds() {
        const KINDS: [Option<Kind>; 3] = [None, Some(Kind::LAYER), Some(Kind::FULL)];
        for source_kind in KINDS {
            for target_kind in KINDS {
                let name = format!("{source_kind:?}/{target_kind:?}");
                let api = Api::new(&[("/host.ts", "host")]);
                let source = api.create(CreateSnapshotParams {
                    file_system: source_kind.clone().map(|kind| {
                        with_files(kind, &[("/source.ts", "source"), ("/shared.ts", "source")])
                    }),
                    ..Default::default()
                });
                let target = api.create(CreateSnapshotParams {
                    file_system: target_kind.clone().map(|kind| {
                        with_files(kind, &[("/target.ts", "target"), ("/shared.ts", "target")])
                    }),
                    ..Default::default()
                });
                let rebased =
                    api.update(target.snapshot, on(Default::default(), of_snapshot(&source)));
                assert!(rebased.snapshot != source.snapshot && rebased.snapshot != target.snapshot);
                nil_error(api.session.release_snapshot(source.snapshot));
                nil_error(api.session.release_snapshot(target.snapshot));
                let snapshot = api.snapshot(&rebased);
                let full_source = source_kind == Some(Kind::FULL);
                let expected = |has: bool, content: &str| has.then(|| content.to_string());
                assert_eq!(
                    read(&snapshot, "/source.ts"),
                    expected(source_kind.is_some(), "source"),
                    "{name}"
                );
                assert_eq!(
                    read(&snapshot, "/target.ts"),
                    expected(!full_source && target_kind.is_some(), "target"),
                    "{name}"
                );
                assert_eq!(
                    read(&snapshot, "/host.ts").is_some(),
                    !full_source && target_kind != Some(Kind::FULL),
                    "{name}"
                );
                let shared = match (&source_kind, &target_kind) {
                    (Some(_), _) => Some("source"),
                    (None, Some(_)) => Some("target"),
                    (None, None) => None,
                };
                assert_eq!(read(&snapshot, "/shared.ts").as_deref(), shared, "{name}");
                api.close();
            }
        }
    }
}

child_test! {
    // Go: session_snapshot_filesystem_test.go:169 TestSnapshotFileSystemRejectsInactiveSnapshots
    fn snapshot_file_system_rejects_inactive_snapshots() {
        let api = Api::new(&[]);
        let snapshot = api.create(Default::default());
        let unknown = || RequestFileSystem {
            snapshot: 999,
            ..request(Kind::SNAPSHOT)
        };
        let update = |id, file_system| {
            api.try_update(id, Some(on(Default::default(), file_system)))
        };
        client_error(update(snapshot.snapshot, unknown()), "unknown source");
        client_error(update(SnapshotID(999), of_snapshot(&snapshot)), "unknown target");
        assert_eq!(api.ref_count(&snapshot), 1);
        let rebased = nil_error(update(snapshot.snapshot, of_snapshot(&snapshot)));
        assert_ne!(rebased.snapshot, snapshot.snapshot);
        assert_eq!(api.ref_count(&snapshot), 1);
        nil_error(api.session.release_snapshot(snapshot.snapshot));
        client_error(update(rebased.snapshot, of_snapshot(&snapshot)), "released source");
        client_error(update(snapshot.snapshot, of_snapshot(&rebased)), "released target");
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_test.go:209 TestCreateSnapshotWithSnapshotFileSystem
    fn create_snapshot_with_snapshot_file_system() {
        for kind in [Kind::LAYER, Kind::FULL] {
            let api = Api::new(&[("/host.ts", "host")]);
            let source = api.create(on(
                Default::default(),
                with_files(
                    Kind::LAYER,
                    &[
                        ("/source.ts", "source"),
                        ("/shared.ts", "source"),
                        ("/removed/nested.ts", "removed"),
                    ],
                ),
            ));
            let cloned = api.create(on(Default::default(), of_snapshot(&source)));
            assert_ne!(cloned.snapshot, source.snapshot);
            assert_eq!(
                read(&api.snapshot(&cloned), "/source.ts").as_deref(),
                Some("source")
            );
            let created = api.create(on(
                Default::default(),
                RequestFileSystem {
                    file_system: Some(Box::new(RequestFileSystem {
                        directories: directories(vec![("/listed", listing(&["entry.ts"], &[]))]),
                        symlinks: symlinks(&[("/alias.ts", "/shared.ts", false)]),
                        removed_paths: removed(&["/removed"]),
                        ..with_files(
                            kind.clone(),
                            &[("/extra.ts", "extra"), ("/shared.ts", "extra")],
                        )
                    })),
                    ..of_snapshot(&source)
                },
            ));
            assert_ne!(created.snapshot, source.snapshot);
            nil_error(api.session.release_snapshot(source.snapshot));
            let snapshot = api.snapshot(&created);
            for name in ["/extra.ts", "/shared.ts", "/alias.ts"] {
                assert_eq!(read(&snapshot, name).as_deref(), Some("extra"), "{name}");
            }
            let layer = kind == Kind::LAYER;
            assert_eq!(read(&snapshot, "/source.ts").is_some(), layer);
            assert_eq!(read(&snapshot, "/host.ts").is_some(), layer);
            assert_eq!(read(&snapshot, "/removed/nested.ts"), None);
            assert!(snapshot.file_system().directory_exists("/listed"));
            api.close();
        }
    }
}

child_test! {
    // Go: session_snapshot_filesystem_test.go:267 TestSnapshotFileSystemRejectsInvalidDescriptors
    fn snapshot_file_system_rejects_invalid_descriptors() {
        let api = Api::new(&[]);
        let source = api.create(Default::default());
        let released = api.create(Default::default());
        nil_error(api.session.release_snapshot(released.snapshot));
        let invalid = || request(Kind("invalid".into()));
        let on_snapshot = |file_system: RequestFileSystem| RequestFileSystem {
            file_system: Some(Box::new(file_system)),
            ..of_snapshot(&source)
        };
        for (name, file_system) in [
            ("invalid kind", invalid()),
            ("zero snapshot", request(Kind::SNAPSHOT)),
            (
                "unknown snapshot",
                RequestFileSystem {
                    snapshot: 999,
                    ..request(Kind::SNAPSHOT)
                },
            ),
            ("released snapshot", of_snapshot(&released)),
            (
                "snapshot on layer",
                RequestFileSystem {
                    kind: Kind::LAYER,
                    ..of_snapshot(&source)
                },
            ),
            (
                "nested filesystem on full",
                RequestFileSystem {
                    file_system: Some(Box::new(request(Kind::LAYER))),
                    ..request(Kind::FULL)
                },
            ),
            ("nested snapshot", on_snapshot(of_snapshot(&source))),
            ("invalid nested kind", on_snapshot(invalid())),
            (
                "unnested entries",
                RequestFileSystem {
                    files: request_files(&[("/extra.ts", "extra")]),
                    ..of_snapshot(&source)
                },
            ),
        ] {
            let params = on(Default::default(), file_system);
            client_error(api.try_create(params.clone()), name);
            client_error(api.try_update(source.snapshot, Some(params)), name);
            assert_eq!(api.ref_count(&source), 1);
        }
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:20 TestSnapshotFileSystemMatchingTombstonesRemoveInheritedFiles
    fn snapshot_file_system_matching_tombstones_remove_inherited_files() {
        for kind in [Kind::LAYER, Kind::FULL] {
            let api = Api::new(&[]);
            let source = api.create(on(
                Default::default(),
                RequestFileSystem {
                    removed_paths: removed(&["/removed"]),
                    ..request(Kind::LAYER)
                },
            ));
            let target = api.create(on(
                open_projects(&[CONFIG]),
                RequestFileSystem {
                    removed_paths: removed(&["/removed"]),
                    ..with_files(
                        kind,
                        &[
                            (CONFIG, r#"{"compilerOptions":{"noLib":true},"include":["**/*.ts"]}"#),
                            ("/index.ts", "export {};"),
                            ("/removed/keep.ts", "export const keep = true;"),
                            ("/removed/nested/keep.ts", "export const nested = true;"),
                        ],
                    )
                },
            ));
            let target_program = api.program(&target);
            assert!(target_program.get_source_file("/removed/keep.ts").is_some());
            let itself = api.update(target.snapshot, on(ensure_all(), of_snapshot(&target)));
            assert!(Rc::ptr_eq(&api.program(&itself), &target_program));

            let rebased = api.update(target.snapshot, on(ensure_all(), of_snapshot(&source)));
            let snapshot = api.snapshot(&rebased);
            let program = api.program(&rebased);
            for name in ["/removed/keep.ts", "/removed/nested/keep.ts"] {
                assert!(!snapshot.file_system().file_exists(name));
                assert!(snapshot.get_file(name).is_none());
                assert!(program.get_source_file(name).is_none());
                assert!(target_program.get_source_file(name).is_some());
            }
            api.close();
        }
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:81 TestSnapshotFullFileSystemRemovesUnlistedFiles
    fn snapshot_full_file_system_removes_unlisted_files() {
        let api = Api::new(&[]);
        let config = (
            CONFIG,
            r#"{"compilerOptions":{"noLib":true},"files":["index.ts","hidden.ts"]}"#,
        );
        let index = ("/index.ts", "export {};");
        let source = api.create(on(Default::default(), with_files(Kind::FULL, &[config, index])));
        let target = api.create(on(
            open_projects(&[CONFIG]),
            RequestFileSystem {
                directories: directories(vec![("/", listing(&["index.ts", "tsconfig.json"], &[]))]),
                ..with_files(
                    Kind::FULL,
                    &[config, index, ("/hidden.ts", "export const hidden = true;")],
                )
            },
        ));
        assert!(api.snapshot(&target).get_file("/hidden.ts").is_some());
        let rebased = api.update(target.snapshot, on(ensure_all(), of_snapshot(&source)));
        let snapshot = api.snapshot(&rebased);
        assert!(!snapshot.file_system().file_exists("/hidden.ts"));
        assert!(snapshot.get_file("/hidden.ts").is_none());
        assert!(api.program(&rebased).get_source_file("/hidden.ts").is_none());
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:128 TestSnapshotFileSystemComparesTargetSnapshotContents
    fn snapshot_file_system_compares_target_snapshot_contents() {
        const OLD: &str = "export const value = 1;";
        const NEW: &str = "export const value = 2;";
        for (editor, layered_target) in [(false, false), (false, true), (true, false), (true, true)]
        {
            let api = Api::new(&[
                (CONFIG, r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#),
                ("/index.ts", OLD),
            ]);
            let expected = if editor { OLD } else { NEW };
            if editor {
                api.open("file:///index.ts", NEW);
            }
            let mut target = api.current(&[CONFIG]);
            if layered_target {
                target = api.update(target.snapshot, on(ensure_all(), request(Kind::LAYER)));
            }
            assert_ne!(text_in(&api.program(&target), "/index.ts"), expected);
            if !editor {
                assert!(api.session.fs().write_file("/index.ts", NEW).is_ok());
            }
            let source = api.create(on(
                Default::default(),
                with_files(Kind::LAYER, &[("/index.ts", expected)]),
            ));
            let rebased = api.update(target.snapshot, on(ensure_all(), of_snapshot(&source)));
            let snapshot = api.snapshot(&rebased);
            assert_eq!(read(&snapshot, "/index.ts").as_deref(), Some(expected));
            assert_eq!(text_in(&api.program(&rebased), "/index.ts"), expected);
            assert_eq!(update_kind(&snapshot), ProgramUpdateKind::CLONED);
            api.close();
        }
    }
}

/// Go `snapshot.ProjectCollection.GetProject("/tsconfig.json").ProgramUpdateKind`.
fn update_kind(snapshot: &project::Snapshot) -> ProgramUpdateKind {
    let id = project::ID(CONFIG.to_string());
    let project = snapshot.project_collection.get_project(&id);
    let kind = project.expect("the project").borrow().program_update_kind;
    kind
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:195 TestSnapshotFileSystemUnchangedListingPreservesIncrementalState
    fn snapshot_file_system_unchanged_listing_preserves_incremental_state() {
        let api = Api::new(&[]);
        let listings = || directories(vec![("/", listing(&["index.ts", "tsconfig.json"], &[]))]);
        let target = api.create(on(
            open_projects(&[CONFIG]),
            RequestFileSystem {
                directories: listings(),
                ..with_files(
                    Kind::FULL,
                    &[
                        (
                            CONFIG,
                            r#"{"compilerOptions":{"noLib":true},"files":["index.ts","hidden.ts"]}"#,
                        ),
                        ("/index.ts", "export const value = 1;"),
                        ("/hidden.ts", "export const hidden = true;"),
                    ],
                )
            },
        ));
        let target_program = api.program(&target);
        let source = api.create(on(
            Default::default(),
            RequestFileSystem {
                directories: listings(),
                ..with_files(Kind::LAYER, &[("/index.ts", "export const value = 2;")])
            },
        ));
        let rebased = api.update(target.snapshot, on(ensure_all(), of_snapshot(&source)));
        assert_eq!(update_kind(&api.snapshot(&rebased)), ProgramUpdateKind::CLONED);
        let program = api.program(&rebased);
        assert_eq!(text_in(&program, "/index.ts"), "export const value = 2;");
        assert!(Arc::ptr_eq(
            &program.get_source_file("/hidden.ts").unwrap(),
            &target_program.get_source_file("/hidden.ts").unwrap()
        ));
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:248 TestSnapshotFileSystemGeneratedFilesAreRelativeToTarget
    fn snapshot_file_system_generated_files_are_relative_to_target() {
        const COUNT: usize = 200;
        const OTHER: &str = "/other/tsconfig.json";
        for target_has_generated_files in [false, true] {
            let api = Api::new(&[
                (CONFIG, r#"{"compilerOptions":{"noLib":true},"include":["*.ts"]}"#),
                ("/index.ts", "export const value = 1;"),
                (OTHER, r#"{"compilerOptions":{"noLib":true},"files":["index.ts"]}"#),
                ("/other/index.ts", "export {};"),
            ]);
            api.open("file:///index.ts", "export const value = 1;");
            let base = api.current(&[CONFIG, OTHER]);
            let layer = RequestFileSystem {
                files: (0..COUNT)
                    .map(|i| (format!("/file{i}.ngtypecheck.ts"), "export {};".to_string()))
                    .collect(),
                ..request(Kind::LAYER)
            };
            let source = api.update(base.snapshot, on(ensure_all(), layer.clone()));
            api.change("file:///index.ts", "export const value = 2;");
            let mut target = api.current(&[]);
            if target_has_generated_files {
                target = api.update(target.snapshot, on(ensure_all(), layer));
            }
            let unrelated = project_program(&api.snapshot(&target), OTHER);
            let rebased = api.update(
                target.snapshot,
                on(
                    ensure_all(),
                    RequestFileSystem {
                        file_system: Some(Box::new(with_files(
                            Kind::LAYER,
                            &[("/index.ts", "export const value = 3;")],
                        ))),
                        ..of_snapshot(&source)
                    },
                ),
            );
            let snapshot = api.snapshot(&rebased);
            let expected_kind = if target_has_generated_files {
                ProgramUpdateKind::CLONED
            } else {
                ProgramUpdateKind::NEW_FILES
            };
            assert_eq!(update_kind(&snapshot), expected_kind);
            let program = api.program(&rebased);
            assert_eq!(program.source_files().len(), COUNT + 1);
            assert_eq!(text_in(&program, "/index.ts"), "export const value = 3;");
            assert!(Rc::ptr_eq(&project_program(&snapshot, OTHER), &unrelated));
            let mut expected = SnapshotChanges::default();
            expected.changed_projects.insert(
                project::ID(CONFIG.to_string()),
                ProjectFileChanges {
                    changed_files: vec![path("/index.ts")],
                    ..Default::default()
                },
            );
            assert_eq!(rebased.changes, Some(expected));
            api.close();
        }
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:329 TestSnapshotFileSystemPreservesFullInvalidation
    fn snapshot_file_system_preserves_full_invalidation() {
        const NEW: &str = "export const value = 2;";
        let api = Api::new(&[("/index.ts", "export const value = 1;")]);
        let base = api.create(changes(SnapshotRequestChangesParams {
            create_programs: Some(vec![Some(program_params(&["/index.ts"], no_lib()))]),
            ..Default::default()
        }));
        let target = nil_error(api.try_update(base.snapshot, None));
        assert!(api.session.fs().write_file("/index.ts", NEW).is_ok());
        let invalidate = CreateSnapshotParams {
            file_notifications: Some(FileNotifications {
                invalidate_all: true,
                ..Default::default()
            }),
            ..ensure_all()
        };
        let text_of = |response: &CreateSnapshotResponse| {
            let sd = nil_error(api.session.get_snapshot_data(response.snapshot));
            text_in(&*nil_error(sd.get_program(response.projects[0].handle)), "/index.ts")
        };
        assert_eq!(text_of(&api.update(base.snapshot, invalidate.clone())), NEW);
        for target in [&base, &target] {
            let rebased = api.update(target.snapshot, on(invalidate.clone(), of_snapshot(&base)));
            assert_eq!(text_of(&rebased), NEW);
        }
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:368 TestSnapshotFileSystemRefreshesDependencyAutoImports
    fn snapshot_file_system_refreshes_dependency_auto_imports() {
        const FILE_NAME: &str = "/home/project/index.ts";
        const DEPENDENCY: &str = "/home/project/node_modules/my-pkg/index.d.ts";
        let api = Api::new(&[
            ("/home/project/tsconfig.json", r#"{ "compilerOptions": { "noLib": true } }"#),
            (FILE_NAME, "package"),
            ("/home/project/package.json", r#"{"dependencies":{"my-pkg":"1.0.0"}}"#),
            (
                "/home/project/node_modules/my-pkg/package.json",
                r#"{"name":"my-pkg","version":"1.0.0","types":"index.d.ts"}"#,
            ),
            (DEPENDENCY, "export declare const packageOld: number;"),
        ]);
        let prepare = |params: CreateSnapshotParams| CreateSnapshotParams {
            prepare_auto_imports: Some(doc(FILE_NAME)),
            ..params
        };
        let names = |response: &CreateSnapshotResponse| -> Vec<String> {
            let project = api
                .snapshot(response)
                .get_default_project(&uri("file:///home/project/index.ts"))
                .expect("the default project");
            let project = project.borrow().handle();
            let completions = nil_error(api.session.handle_get_completions_at_position(
                &bg(),
                &GetCompletionsAtPositionParams {
                    snapshot: response.snapshot,
                    project,
                    file: doc(FILE_NAME),
                    position: 7,
                    include_symbol: true,
                    ..Default::default()
                },
            ));
            let entries = completions.expect("completions").entries;
            entries.into_iter().map(|entry| entry.name).collect()
        };
        let has = |names: &[String], name: &str| names.iter().any(|entry| entry == name);

        let target = api.create(prepare(open_projects(&["/home/project/tsconfig.json"])));
        assert!(has(&names(&target), "packageOld"));
        let source = api.update(
            target.snapshot,
            on(
                prepare(Default::default()),
                with_files(
                    Kind::LAYER,
                    &[(DEPENDENCY, "export declare const packageNew: number;")],
                ),
            ),
        );
        assert!(has(&names(&source), "packageNew"));
        let rebased = api.update(
            target.snapshot,
            on(prepare(Default::default()), of_snapshot(&source)),
        );
        let names = names(&rebased);
        assert!(has(&names, "packageNew"));
        assert!(!has(&names, "packageOld"));
        api.close();
    }
}

child_test! {
    // Go: session_snapshot_filesystem_changes_test.go:437 TestSelfSnapshotFileSystemMatchesUpdateProgramState
    fn self_snapshot_file_system_matches_update_program_state() {
        const INDEX: (&str, &str) = ("/index.ts", "export const value = 1;");
        const OTHER: (&str, &str) = ("/other.ts", "export const other = true;");
        for base_kind in [None, Some(Kind::LAYER), Some(Kind::FULL)] {
            let api = Api::new(&[INDEX, OTHER]);
            let mut params = changes(SnapshotRequestChangesParams {
                create_programs: Some(vec![Some(program_params(&["/index.ts"], no_lib()))]),
                ..Default::default()
            });
            params.file_system = base_kind.map(|kind| RequestFileSystem {
                directories: directories(vec![(
                    "/",
                    listing(&["index.ts", "other.ts"], &["masked"]),
                )]),
                symlinks: symlinks(&[("/alias.ts", "/index.ts", false)]),
                removed_paths: removed(&["/masked"]),
                ..with_files(
                    kind,
                    &[INDEX, OTHER, ("/masked/keep.ts", "export const keep = true;")],
                )
            });
            let base = api.create(params);
            let operation = base.operation.as_ref().expect("an operation");
            let program_id = operation.created_programs.as_ref().unwrap()[0].clone();
            let edited = || with_files(Kind::LAYER, &[("/index.ts", "export const value = 2;")]);
            for (name, params) in [
                ("no changes", Default::default()),
                ("dirty program", on(Default::default(), edited())),
                ("ensured program", on(ensure_all(), edited())),
                (
                    "total replacement",
                    on(
                        ensure_all(),
                        with_files(Kind::FULL, &[("/index.ts", "export const value = 3;")]),
                    ),
                ),
                (
                    "listing and symlink",
                    on(
                        Default::default(),
                        RequestFileSystem {
                            directories: directories(vec![("/", listing(&["index.ts"], &[]))]),
                            symlinks: [(
                                "/alias.ts".to_string(),
                                RequestSymlink {
                                    target: "/other.ts".to_string(),
                                    ..Default::default()
                                },
                            )]
                            .into_iter()
                            .collect(),
                            ..request(Kind::LAYER)
                        },
                    ),
                ),
                (
                    "create and open",
                    changes(SnapshotRequestChangesParams {
                        create_programs: Some(vec![Some(program_params(&["/other.ts"], no_lib()))]),
                        open_files: Some(vec![doc("/index.ts")]),
                        ..Default::default()
                    }),
                ),
                (
                    "reconfigure",
                    changes(SnapshotRequestChangesParams {
                        reconfigure_programs: vec![Some(ReconfigureSnapshotProgramParams {
                            id: program_id.clone(),
                            root_files: vec![doc("/other.ts")],
                            compiler_options: CompilerOptions {
                                strict: Tristate::True,
                                ..no_lib()
                            },
                            ..Default::default()
                        })],
                        ..Default::default()
                    }),
                ),
                (
                    "remove",
                    changes(SnapshotRequestChangesParams {
                        remove_programs: vec![program_id.clone()],
                        ..Default::default()
                    }),
                ),
            ] {
                let mut updated = api.update(base.snapshot, params.clone());
                let on_itself = RequestFileSystem {
                    file_system: params.file_system.clone().map(Box::new),
                    ..of_snapshot(&base)
                };
                let mut rebased = api.update(base.snapshot, on(params, on_itself));
                // Projects created independently have distinct lifetime handles.
                for project in updated.projects.iter_mut().chain(&mut rebased.projects) {
                    project.handle = Default::default();
                }
                assert_eq!(rebased.projects, updated.projects, "{name}");
                assert_eq!(rebased.changes, updated.changes, "{name}");
                assert_eq!(rebased.operation, updated.operation, "{name}");
                assert_eq!(api.ref_count(&base), 1);
            }
            api.close();
        }
    }
}
